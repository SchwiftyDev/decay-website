#!/usr/bin/env python3
"""I8's origin half: the site says whether it can serve, and liveness does not depend on the database.

The plan's status item has two halves. The Worker (or the map's live object) is one; the origin's own answer is the other,
and it is the half this drill can measure without touching production: `/healthz` is "this process can answer" and
`/readyz` is "and its database answers too". A site whose liveness followed its database would be restarted by a supervisor
during a database outage, which is the one incident where restarting it cannot help.

The database is made unreachable **for this origin only**, through a TCP proxy the drill owns: the origin's DSN points at
the proxy, the proxy forwards to the real cluster, and closing it is a database outage that no other process on the machine
notices. Opening it again is the recovery, and the pool reconnects through the same address because sqlx retries a dead
connection rather than pinning one.

  up        /healthz 200 `ok`, /readyz 200 `ready`
  cut       /healthz 200 `ok`, /readyz 503 `not ready`
  restored  /readyz 200 `ready` again

Usage:
  python website/scripts/status_drill.py [--url postgres://decay@127.0.0.1:55434/decay_test]
"""

from __future__ import annotations

import argparse
import os
import pathlib
import shutil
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
BINARY = SITE / "target" / "debug" / "decay-web.exe"
DEFAULT_URL = "postgres://decay@127.0.0.1:55434/decay_test"

disagreements = 0


def agree(condition: bool, sentence: str) -> None:
    global disagreements
    if condition:
        print(f"ok   {sentence}")
    else:
        disagreements += 1
        print(f"FAIL {sentence}")


def free_port(start: int) -> int:
    for port in range(start, start + 40):
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as probe:
            try:
                probe.bind(("127.0.0.1", port))
            except OSError:
                continue
        return port
    raise SystemExit(f"status_drill: no free port in {start}..{start + 40}")


def clean_env() -> dict[str, str]:
    return {key: value for key, value in os.environ.items() if not key.startswith("DECAY_")}


def split_dsn(url: str) -> tuple[str, int, str]:
    """`postgres://user@host:port/db` to (host, port, db), which is all this drill needs to stand in front of it."""
    parsed = urlparse(url)
    return parsed.hostname or "127.0.0.1", parsed.port or 5432, (parsed.path or "/decay").lstrip("/")


class Proxy:
    """A TCP forwarder whose lifetime is the database's, for one origin."""

    def __init__(self, target_host: str, target_port: int) -> None:
        self.target = (target_host, target_port)
        self.port = free_port(8180)
        self.listen: socket.socket | None = None
        self.running = False
        self.thread: threading.Thread | None = None
        self.connections: list[socket.socket] = []

    def start(self) -> None:
        self.listen = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self.listen.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.listen.bind(("127.0.0.1", self.port))
        self.listen.listen(64)
        self.running = True
        self.thread = threading.Thread(target=self._accept, daemon=True)
        self.thread.start()

    def _accept(self) -> None:
        assert self.listen is not None
        while self.running:
            try:
                client, _ = self.listen.accept()
            except OSError:
                return
            self.connections.append(client)
            upstream = socket.create_connection(self.target, timeout=10)
            self.connections.append(upstream)
            threading.Thread(target=self._splice, args=(client, upstream), daemon=True).start()
            threading.Thread(target=self._splice, args=(upstream, client), daemon=True).start()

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
        for connection in self.connections:
            try:
                connection.close()
            except OSError:
                pass
        self.connections.clear()


def request(base: str, host: str, path: str) -> tuple[int, str]:
    headers = {"Host": host, "User-Agent": "decay-status-drill/1"}
    try:
        with urllib.request.urlopen(urllib.request.Request(base + path, headers=headers), timeout=10) as response:
            return response.status, response.read().decode("utf-8", "replace").strip()
    except urllib.error.HTTPError as error:
        return error.code, error.read().decode("utf-8", "replace").strip()


def wait_for(base: str, host: str, path: str, timeout: float) -> tuple[int, str]:
    deadline = time.time() + timeout
    last = (0, "")
    while time.time() < deadline:
        try:
            last = request(base, host, path)
            if last[0] != 0:
                return last
        except OSError:
            pass
        time.sleep(0.25)
    return last


def wait_until(base: str, host: str, path: str, code: int, timeout: float) -> tuple[int, str]:
    deadline = time.time() + timeout
    last = (0, "")
    while time.time() < deadline:
        try:
            last = request(base, host, path)
            if last[0] == code:
                return last
        except OSError:
            pass
        time.sleep(0.25)
    return last


def config_for(dsn: str) -> str:
    text = (SITE / "config" / "development.toml").read_text(encoding="utf-8")
    static_dir = str((SITE / "static").resolve()).replace("\\", "/")
    text = text.replace('url = ""', f'url = "{dsn}"')
    text = text.replace('static_dir = "static"', f'static_dir = "{static_dir}"')
    return text


def stop_process(process: subprocess.Popen) -> None:
    if process.poll() is not None:
        return
    if os.name == "nt":
        subprocess.run(["taskkill", "/PID", str(process.pid), "/T", "/F"], capture_output=True, check=False)
    else:
        process.terminate()
    try:
        process.wait(timeout=10)
    except subprocess.TimeoutExpired:
        process.kill()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--url", default=DEFAULT_URL)
    parser.add_argument("--timeout", type=float, default=30.0)
    arguments = parser.parse_args()

    if not BINARY.is_file():
        print(f"FAIL {BINARY.relative_to(ROOT)} is missing; run: cd website && cargo build -p decay-web --bin decay-web")
        print("status: FAIL (1 disagreement(s))")
        return 1

    host_name, database_port, database_name = split_dsn(arguments.url)
    proxy = Proxy(host_name, database_port)
    proxy.start()
    through_proxy = f"postgres://decay@127.0.0.1:{proxy.port}/{database_name}"

    port = free_port(8210)
    admin = free_port(port + 110)
    base = f"http://127.0.0.1:{port}"
    host = f"127.0.0.1:{port}"
    work = SITE / "tmp" / "status_drill"
    shutil.rmtree(work, ignore_errors=True)
    work.mkdir(parents=True, exist_ok=True)
    config_path = work / "origin.toml"
    config_path.write_text(config_for(through_proxy), encoding="utf-8")
    log_path = work / "origin.log"

    environment = clean_env()
    environment.update({
        "DECAY_CONFIG": str(config_path),
        "DECAY_DATABASE_URL": through_proxy,
        "DECAY_SERVER_BIND": host,
        "DECAY_ADMIN_BIND": f"127.0.0.1:{admin}",
        "DECAY_BASE_URL": base,
        "DECAY_ENVIRONMENT": "development",
        "DECAY_EDGE_MODE": "off",
        "DECAY_STATIC_DIR": str((SITE / "static").resolve()),
    })

    with log_path.open("wb") as sink:
        origin = subprocess.Popen([str(BINARY), "--config", str(config_path), "serve"], cwd=str(SITE),
                                  env=environment, stdout=sink, stderr=subprocess.STDOUT)
        try:
            live = wait_for(base, host, "/healthz", arguments.timeout)
            agree(live == (200, "ok"), f"up · /healthz {live[0]} '{live[1]}'")
            ready = wait_until(base, host, "/readyz", 200, arguments.timeout)
            agree(ready == (200, "ready"), f"up · /readyz {ready[0]} '{ready[1]}'")

            # The cut: the proxy closes and every pooled connection with it. Nothing on the machine is down.
            proxy.stop()
            down = wait_until(base, host, "/readyz", 503, 15.0)
            agree(down[0] == 503, f"cut · /readyz {down[0]} '{down[1]}'")
            still_live = request(base, host, "/healthz")
            agree(still_live == (200, "ok"), f"cut · /healthz still {still_live[0]} '{still_live[1]}'")

            # The recovery: the same address is listening again, and the pool reconnects through it.
            proxy.start()
            recovered = wait_until(base, host, "/readyz", 200, 20.0)
            agree(recovered == (200, "ready"), f"restored · /readyz {recovered[0]} '{recovered[1]}'")
        finally:
            stop_process(origin)
            proxy.stop()

    if disagreements != 0:
        print(f"status: FAIL ({disagreements} disagreement(s))")
        print(log_path.read_text(encoding="utf-8", errors="replace")[-800:])
        return 1
    print("status: PASS (0 disagreement(s))")
    return 0


if __name__ == "__main__":
    sys.exit(main())
