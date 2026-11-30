#!/usr/bin/env python3
"""I8's lane: the database goes away under a running origin, and the live `/status` says so within five minutes.

The plan's sentence is "Stop Postgres -> `/status` says `database: down` within 5 minutes while `/games` still answers
200; restore -> `database: up`". Three facts about this machine decide how that is staged, and all three are measured
rather than assumed:

- `decayorigin` (the Windows service) **depends on** `decaypgtest`, so the SCM refuses to stop the database while the
  service runs (`ControlService FAILED 1051`). Stopping the origin too would make the status read `origin: down`, which
  is a different outage and not the one this lane is about.
- `AppState::build` connects at boot, so an origin cannot be started against a dead database. It has to be started
  against a live one and then lose it, which is what a database outage looks like from the process's side.
- PostgreSQL's service takes a *smart* shutdown: with a client session open it stays in `STOP_PENDING` for as long as
  that session lives, and a stop issued through the SCM is not deterministic at a five-minute cron's cadence.

So the drill runs the origin as a console process (`decay-web serve`, the entry point its own error message names)
against a TCP proxy this script owns. The proxy forwards to the real cluster; **closing it is the outage** - every
database connection the origin holds dies, and new ones are refused - and reopening it is the recovery. The cluster is
never stopped, no service is reconfigured, and the outage lasts exactly as long as this script says.

The answer must come from the **deployed five-minute cron** writing `decay-public/health/latest.json`: this script never
calls `/run`, because a forced check would prove only that the object can be written.

`finally` reopens the proxy, stops the console origin and starts the service again, whatever happened - a drill that
leaves the product's origin down is worse than a red drill.

Usage:
  python website/scripts/status_outage_drill.py
  python website/scripts/status_outage_drill.py --limit 330 --dry-run
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import pathlib
import re
import socket
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request
from urllib.parse import urlparse

SITE = pathlib.Path(__file__).resolve().parents[1]
ROOT = SITE.parent
ORIGIN_BINARY = SITE / "target" / "release" / "decay-web.exe"
CONFIG = ROOT / "data" / "config" / "production.toml"
ENV_FILE = ROOT / "data" / "env" / "decay.env"
ORIGIN_LOG = ROOT / "tmp" / "status-outage-origin.log"
PROGRESS = ROOT / "tmp" / "status-outage-progress.log"
STATUS_JSON = "https://d8.ie/status.json"
STATUS_PAGE = "https://d8.ie/status"
GAMES = "https://d8.ie/games"
# The origin accepts only its configured host, so a loopback probe without `Host: d8.ie` is a 400 rather than an
# answer. The tunnel always points at 127.0.0.1:8080, so `origin.d8.ie` measures the same process without its policy.
ORIGIN_URL = "https://origin.d8.ie"
USER_AGENT = "Mozilla/5.0 (compatible; decay-status-drill/1)"
ORIGIN_SERVICE = "decayorigin"

disagreements = 0


def log_line(line: str) -> None:
    """stdout is what the lane log keeps; the progress file is what a watcher can read while it runs."""
    print(line, flush=True)
    try:
        with PROGRESS.open("a", encoding="utf-8") as sink:
            sink.write(line + "\n")
    except OSError:
        pass


def agree(condition: bool, sentence: str) -> None:
    global disagreements
    if condition:
        log_line(f"ok   {sentence}")
    else:
        disagreements += 1
        log_line(f"FAIL {sentence}")


def get(url: str, timeout: float = 20.0) -> tuple[int, bytes, str]:
    request = urllib.request.Request(url, headers={"user-agent": USER_AGENT, "accept": "*/*"})
    try:
        with urllib.request.urlopen(request, timeout=timeout) as response:
            return response.status, response.read(), response.headers.get("content-type") or ""
    except urllib.error.HTTPError as error:
        return error.code, error.read(), (error.headers or {}).get("content-type") or ""
    except (urllib.error.URLError, OSError):
        return 0, b"", ""


def status_object() -> dict | None:
    code, body, _ = get(STATUS_JSON)
    if code != 200:
        return None
    try:
        parsed = json.loads(body or b"null")
    except json.JSONDecodeError:
        return None
    return parsed if isinstance(parsed, dict) else None


def database_state(state: dict | None) -> str:
    if not state:
        return "unreachable"
    return (state.get("database") or {}).get("state") or "missing"


def sc(command: str, name: str) -> tuple[int, str]:
    result = subprocess.run(["sc", command, name], capture_output=True, text=True, check=False)
    return result.returncode, (result.stdout + result.stderr).strip()


def wait_until(predicate, limit: float, step: float = 3.0):
    started = time.monotonic()
    while True:
        value = predicate()
        if value:
            return True, time.monotonic() - started, value
        if time.monotonic() - started >= limit:
            return False, time.monotonic() - started, value
        time.sleep(step)


class Proxy:
    """A TCP forwarder whose lifetime is the database's, for one origin. `stop()` is the outage."""

    def __init__(self, target: tuple[str, int], port: int | None = None) -> None:
        self.target = target
        self.port = port or free_port(8180)
        self.listen: socket.socket | None = None
        self.running = False
        self.connections: list[socket.socket] = []

    def start(self) -> None:
        self.listen = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self.listen.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.listen.bind(("127.0.0.1", self.port))
        self.listen.listen(64)
        self.running = True
        threading.Thread(target=self._accept, daemon=True).start()

    def _accept(self) -> None:
        while self.running and self.listen is not None:
            try:
                client, _ = self.listen.accept()
            except OSError:
                return
            try:
                upstream = socket.create_connection(self.target, timeout=10)
            except OSError:
                client.close()
                continue
            self.connections.extend([client, upstream])
            for source, sink in ((client, upstream), (upstream, client)):
                threading.Thread(target=self._splice, args=(source, sink), daemon=True).start()

    @staticmethod
    def _splice(source: socket.socket, sink: socket.socket) -> None:
        try:
            while True:
                chunk = source.recv(65536)
                if not chunk:
                    break
                sink.sendall(chunk)
        except OSError:
            pass
        finally:
            for side in (source, sink):
                try:
                    side.close()
                except OSError:
                    pass

    def stop(self) -> None:
        self.running = False
        if self.listen is not None:
            try:
                self.listen.close()
            except OSError:
                pass
            self.listen = None
        # Closing the sockets the origin holds is what makes this an outage rather than a pause: a pool that kept its
        # connection would go on answering.
        for connection in self.connections:
            try:
                connection.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
            try:
                connection.close()
            except OSError:
                pass
        self.connections.clear()


def free_port(start: int) -> int:
    for port in range(start, start + 60):
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as probe:
            try:
                probe.bind(("127.0.0.1", port))
            except OSError:
                continue
        return port
    raise SystemExit(f"status outage drill: no free port in {start}..{start + 60}")


def cluster() -> tuple[str, int, str, str]:
    """The deployed DSN, as (host, port, user, database). Only the address is replaced by the proxy's."""
    text = CONFIG.read_text(encoding="utf-8")
    match = re.search(r'^url\s*=\s*"(?P<url>postgres://[^"]+)"', text, re.MULTILINE)
    if not match:
        raise SystemExit("status outage drill: production.toml names no database url")
    parsed = urlparse(match.group("url"))
    return (
        parsed.hostname or "127.0.0.1",
        parsed.port or 5432,
        parsed.username or "decay",
        (parsed.path or "/decay").lstrip("/"),
    )


def origin_env(database_url: str) -> dict[str, str]:
    """The service's own environment, with only the database address replaced by the proxy's."""
    env = {key: value for key, value in os.environ.items() if not key.startswith("DECAY_")}
    if ENV_FILE.is_file():
        for line in ENV_FILE.read_text(encoding="utf-8").splitlines():
            line = line.strip()
            if line.startswith("export "):
                line = line[len("export ") :].strip()
            if not line or line.startswith("#") or "=" not in line:
                continue
            key, _, value = line.partition("=")
            env[key.strip()] = value.strip().strip('"').strip("'")
    env["DECAY_DATABASE_URL"] = database_url
    return env


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--origin-service", default=ORIGIN_SERVICE)
    parser.add_argument("--limit", type=float, default=330.0, help="seconds the five-minute cron may take")
    parser.add_argument("--step", type=float, default=15.0)
    parser.add_argument("--dry-run", action="store_true")
    args = parser.parse_args()

    PROGRESS.parent.mkdir(parents=True, exist_ok=True)
    PROGRESS.write_text("", encoding="utf-8")
    agree(ORIGIN_BINARY.is_file(), f"the origin binary exists ({ORIGIN_BINARY.name})")
    host, port, user, database = cluster()
    log_line(f"     cluster {host}:{port}/{database}")
    state = status_object()
    agree(state is not None, "the status object reads before the outage")
    agree(database_state(state) != "down", f"the database starts up ({database_state(state)!r})")
    code, _, _ = get(GAMES)
    agree(code == 200, f"{GAMES} answers 200 before the outage (got {code})")
    checked_before = (state or {}).get("checked_at")
    log_line(f"     the object was written {checked_before}")

    if args.dry_run:
        log_line("dry run: would run the origin behind a proxy, close the proxy, wait for the cron, reopen, restore")
        return 0

    proxy = Proxy((host, port))
    proxy.start()
    dsn = f"postgres://{user}@127.0.0.1:{proxy.port}/{database}"
    log_line(f"     proxy 127.0.0.1:{proxy.port} -> {host}:{port}")

    ORIGIN_LOG.parent.mkdir(parents=True, exist_ok=True)
    log = ORIGIN_LOG.open("w", encoding="utf-8")
    direct: subprocess.Popen | None = None
    origin_stopped = False
    started_at = dt.datetime.now(dt.timezone.utc)
    try:
        log_line(f"     stopping {args.origin_service}")
        code, output = sc("stop", args.origin_service)
        agree(code == 0, f"`sc stop {args.origin_service}` exits 0 ({output.splitlines()[:1]})")
        if code != 0:
            log_line("status outage drill: STOP (the origin service could not be stopped)")
            return 1
        origin_stopped = True
        freed, waited, _ = wait_until(lambda: get(f"{ORIGIN_URL}/healthz")[0] != 200, 90.0, 2.0)
        agree(freed, f"the service's origin stops answering within {waited:.0f} s")

        log_line(f"     running {ORIGIN_BINARY.name} serve against the proxy")
        direct = subprocess.Popen(
            [str(ORIGIN_BINARY), "--config", str(CONFIG), "serve"],
            cwd=str(SITE),
            env=origin_env(dsn),
            stdout=log,
            stderr=subprocess.STDOUT,
        )
        healthy, waited, _ = wait_until(lambda: get(f"{ORIGIN_URL}/healthz")[0] == 200, 90.0, 2.0)
        agree(healthy, f"the console origin answers /healthz 200 within {waited:.0f} s")
        ready = get(f"{ORIGIN_URL}/readyz")
        agree(ready[0] == 200, f"and it is ready through the proxy first (HTTP {ready[0]})")

        log_line("     closing the proxy: the database goes away")
        proxy.stop()
        cut_at = dt.datetime.now(dt.timezone.utc)
        unready, waited, _ = wait_until(lambda: get(f"{ORIGIN_URL}/readyz")[0] == 503, 120.0, 2.0)
        agree(unready, f"the origin reports not-ready within {waited:.0f} s of the connection closing")

        met, seconds, latest = wait_until(
            lambda: status_object() if database_state(status_object()) == "down" else None,
            args.limit,
            args.step,
        )
        agree(met, f"the deployed cron publishes database down within {seconds:.0f} s (limit {args.limit:.0f} s)")
        if met and isinstance(latest, dict):
            agree(
                latest.get("checked_at") != checked_before,
                "the object that says so is a new check, not the one from before the outage",
            )
            agree(latest.get("ok") is False, "the site is therefore not ok")
            agree(
                (latest.get("origin") or {}).get("state") == "up",
                f"while the origin itself is still up ({(latest.get('origin') or {}).get('state')!r})",
            )

        page_code, page_body, page_type = get(STATUS_PAGE)
        page = page_body.decode("utf-8", "replace")
        agree(page_code == 200 and "text/html" in page_type, "the status page still answers with HTML")
        agree("Decay status: attention" in page, "the page reads 'Decay status: attention'")

        games_code, games_body, _ = get(GAMES)
        cloudflare_page = games_code >= 520 and games_code <= 530 or b"cloudflare" in games_body.lower()
        agree(
            not cloudflare_page,
            f"{GAMES} is answered by the origin while the database is down (HTTP {games_code}, not a Cloudflare page)",
        )
        outage = (dt.datetime.now(dt.timezone.utc) - cut_at).total_seconds()
        log_line(f"     the outage lasted {outage:.0f} s")
    finally:
        if not proxy.running:
            log_line("     reopening the proxy")
            proxy = Proxy((host, port), proxy.port)
            proxy.start()
        if direct is not None and direct.poll() is None:
            log_line("     stopping the console origin")
            direct.terminate()
            try:
                direct.wait(timeout=30)
            except subprocess.TimeoutExpired:
                direct.kill()
        if origin_stopped:
            freed, _, _ = wait_until(lambda: get(f"{ORIGIN_URL}/healthz")[0] != 200, 90.0, 2.0)
            agree(freed, "the console origin stops answering before the service starts")
            log_line(f"     starting {args.origin_service}")
            code, output = sc("start", args.origin_service)
            agree(code == 0, f"`sc start {args.origin_service}` exits 0 ({output.splitlines()[:1]})")
        log.close()
        elapsed = (dt.datetime.now(dt.timezone.utc) - started_at).total_seconds()
        log_line(f"     the run lasted {elapsed:.0f} s")

    healthy, waited, _ = wait_until(lambda: get(f"{ORIGIN_URL}/readyz")[0] == 200, 240.0, 5.0)
    agree(healthy, f"the restored origin reports ready within {waited:.0f} s")

    met, seconds, recovered = wait_until(
        lambda: (status_object() if database_state(status_object()) == "up" else None),
        args.limit,
        args.step,
    )
    agree(met, f"the deployed cron publishes database up within {seconds:.0f} s")
    if met and isinstance(recovered, dict):
        agree(recovered.get("checked_at") != checked_before, "the recovery is a newer check than the pre-outage object")

    if disagreements:
        log_line(f"status outage drill: FAIL ({disagreements} disagreement(s))")
        return 1
    log_line("status outage drill: PASS (0 disagreement(s))")
    return 0


if __name__ == "__main__":
    sys.exit(main())
