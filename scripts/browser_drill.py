"""Run the whole browser drill: origin, fixture, five lanes, teardown.

Every piece of this existed and none of it was runnable in one command. The lane scripts each
assume a live origin on a known port, and the signed-in lanes need a seeded account whose cookie
has to be produced first — so the drill was an operator ritual that left two windows open when it
went wrong. This does the whole sequence and always tears down, including when a lane fails.

    python scripts/browser_drill.py                # verify
    python scripts/browser_drill.py --record        # re-record the visual baselines
    python scripts/browser_drill.py --keep-origin   # leave it up for a look

The origin it starts is a development one, on a free port, against the fixture database. Nothing
here touches the production configuration.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
GATE = ROOT / "scripts" / "browser_gate.py"
SEED = ROOT / "scripts" / "seed_fixture.py"
BINARY = ROOT / "target" / "debug" / "decay-web.exe"
CONFIG = ROOT.parent / "data" / "config" / "production.toml"
ENV_FILE = ROOT.parent / "data" / "env" / "decay.env"
FIXTURE_URL = "postgres://decay@127.0.0.1:55434/decay_fixture_states"
HOST = "d8.ie"
LANES = ["--keyboard", "--axe", "--perf", "--visual", "--layout"]


def free_port(start: int) -> int:
    for port in range(start, start + 40):
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as probe:
            try:
                probe.bind(("127.0.0.1", port))
            except OSError:
                continue
        return port
    raise SystemExit(f"FAIL browser_drill: no free port in {start}..{start + 40}")


def env_for(port: int, admin: int) -> dict[str, str]:
    env = dict(os.environ)
    if ENV_FILE.is_file():
        # The origin reads the same env file production does, then the drill overrides the parts
        # that must not be shared: database, bind addresses and environment.
        for line in ENV_FILE.read_text(encoding="utf-8").splitlines():
            line = line.strip()
            if not line or line.startswith("#") or "=" not in line:
                continue
            key, value = line.split("=", 1)
            env.setdefault(key.strip(), value.strip().strip('"').strip("'"))
    env.pop("DECAY_EDGE_HMAC_KEY", None)  # a dev origin is reached directly, without the edge
    env.update({
        "DECAY_DATABASE_URL": FIXTURE_URL,
        "DECAY_SERVER_BIND": f"127.0.0.1:{port}",
        "DECAY_ADMIN_BIND": f"127.0.0.1:{admin}",
        "DECAY_ENVIRONMENT": "development",
    })
    return env


def wait_ready(port: int, timeout: float) -> bool:
    deadline = time.time() + timeout
    while time.time() < deadline:
        try:
            request = urllib.request.Request(f"http://127.0.0.1:{port}/home", headers={"Host": HOST})
            with urllib.request.urlopen(request, timeout=2) as response:
                if response.status == 200:
                    return True
        except (urllib.error.URLError, OSError):
            time.sleep(0.3)
    return False


def stop(process: subprocess.Popen) -> None:
    """Kill the origin and its children.

    `Popen.terminate()` on Windows kills only the launcher and leaves the listener holding the
    port, which is exactly how a drill restarts into "address already in use".
    """
    if process.poll() is not None:
        return
    if os.name == "nt":
        subprocess.run(["taskkill", "/PID", str(process.pid), "/T", "/F"],
                       capture_output=True, check=False)
    else:
        process.terminate()
    try:
        process.wait(timeout=10)
    except subprocess.TimeoutExpired:
        process.kill()


def seed(state: str) -> str:
    result = subprocess.run([sys.executable, str(SEED), "--url", FIXTURE_URL,
                             "--state", state, "--force"],
                            capture_output=True, text=True)
    if result.returncode != 0:
        raise SystemExit(f"FAIL browser_drill: seeding {state} failed: {result.stderr.strip()[:300]}")
    return json.loads(result.stdout)["cookie"]


def gate(base: str, cookie: str | None, record: bool, register_state: str) -> int:
    """Five lanes over one page set, driven from the register.

    The lane lists used to be hand-written for three lanes and curated for the other two, so the
    drill's claim was "20 pages across five lanes" while perf and visual actually judged thirteen.
    Every lane now takes its pages from the register for this state — 8 anonymous, 12 signed-in —
    and perf and visual key their recorded rows by an `auth_` prefix because `/home` with a session
    is a different document from `/home` without one.
    """
    command = [sys.executable, str(GATE), *LANES, "--from-register", register_state,
               "--base", base, "--host", HOST]
    if cookie:
        command += ["--cookie", cookie]
    if record:
        command.append("--record")
    return subprocess.run(command, text=True).returncode


def clean() -> None:
    subprocess.run([sys.executable, str(SEED), "--url", FIXTURE_URL, "--clean", "--force"],
                   capture_output=True, text=True)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--record", action="store_true", help="re-record the visual baselines")
    parser.add_argument("--keep-origin", action="store_true", help="leave the dev origin running")
    parser.add_argument("--start-port", type=int, default=8099)
    parser.add_argument("--timeout", type=float, default=45.0)
    args = parser.parse_args(argv)

    if not BINARY.is_file():
        print(f"FAIL browser_drill: {BINARY.relative_to(ROOT)} is missing; run `cargo build -p decay-web`")
        return 2
    if not CONFIG.is_file():
        print(f"FAIL browser_drill: config {CONFIG} is missing")
        return 2

    port = free_port(args.start_port)
    admin = free_port(port + 100)
    base = f"http://127.0.0.1:{port}"
    log_dir = Path(tempfile.mkdtemp(prefix="decay-drill-"))
    log_path = log_dir / "origin.log"
    print(f"browser_drill: origin on {base} (admin {admin}), fixture {FIXTURE_URL.split('/')[-1]}")

    with log_path.open("wb") as log:
        origin = subprocess.Popen([str(BINARY), "--config", str(CONFIG), "serve"],
                                  cwd=str(ROOT), env=env_for(port, admin),
                                  stdout=log, stderr=subprocess.STDOUT)
        try:
            if not wait_ready(port, args.timeout):
                print("FAIL browser_drill: origin did not answer /home in time")
                print(log_path.read_text(encoding="utf-8", errors="replace")[-1200:])
                return 1
            results: list[tuple[str, int]] = []

            # Anonymous first: it must pass with no fixture at all, which is the property that
            # makes these lanes meaningful on a machine where nothing has been seeded.
            clean()
            print("browser_drill: anonymous set")
            results.append(("anonymous", gate(base, None, args.record, "unauthorised")))

            cookie = seed("one")
            print("browser_drill: signed-in set")
            results.append(("signed-in", gate(base, cookie, args.record, "one")))

            failed = [name for name, code in results if code != 0]
            if failed:
                print(f"FAIL browser_drill: {', '.join(failed)} lane set failed")
                return 1
            print("PASS browser_drill: 20 pages across five lanes (8 anonymous, 12 signed-in)")
        finally:
            if args.keep_origin:
                print(f"browser_drill: origin left running on {base} (pid {origin.pid}); log {log_path}")
            else:
                stop(origin)
                clean()
                shutil.rmtree(log_dir, ignore_errors=True)
                print("browser_drill: origin stopped, fixture cleaned")


if __name__ == "__main__":
    raise SystemExit(main())
