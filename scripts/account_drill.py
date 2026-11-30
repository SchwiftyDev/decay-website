#!/usr/bin/env python3
"""I7's account lane, as far as this machine can reach it: the password path is retired and the lane is blocked.

The plan asks the account lane to start with "sign-up (Discord and the password path)". The product does not have a password
path any more: `routes/mod.rs` registers `/signup` and `/login` as **GET only**, with the reason written beside them —
"Discord is the only way in, so these pages answer GET only: a posted handle and password is refused with 405 instead of
reaching the retired password flow."

This drill proves that sentence against the running origin rather than reading it: it posts a handle and a password to both
paths and requires 405 from each, then checks that the route table still registers no POST for either. That is the evidence
for why every later step of the plan's lane (recovery codes shown once, a second device, rename, publish, rollback, report,
appeal, erase) cannot be driven end to end here: the first step needs a Discord OAuth app and a person to approve it.

It exits 2 (`BLOCKED`) rather than 0, because a blocked lane is not a pass. The rest of the account surface that does not
need a session (export and erase forms' rules) is covered by the crate's own tests.

Usage:
  python website/scripts/account_drill.py
"""

from __future__ import annotations

import argparse
import os
import pathlib
import shutil
import socket
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

SITE = pathlib.Path(__file__).resolve().parents[1]
ROOT = SITE.parent
BINARY = SITE / "target" / "debug" / "decay-web.exe"
PSQL = ROOT / "data" / "pgsql" / "bin" / "psql.exe"
POSTGRES = SITE / "scripts" / "local_postgres.sh"
DEFAULT_URL = "postgres://decay@127.0.0.1:55434/decay_fixture_i7"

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
    raise SystemExit(f"account_drill: no free port in {start}..{start + 40}")


def clean_env() -> dict[str, str]:
    return {key: value for key, value in os.environ.items() if not key.startswith("DECAY_")}


def psql(url: str, statement: str) -> str:
    result = subprocess.run(
        [str(PSQL), "--no-psqlrc", "-At", "-v", "ON_ERROR_STOP=1", "--command", statement, url],
        capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    if result.returncode != 0:
        raise SystemExit(f"FAIL account_drill: psql refused: {result.stderr.strip()[:400]}")
    return result.stdout.strip()


def ensure_database(url: str) -> None:
    if not PSQL.is_file():
        raise SystemExit(f"BLOCKED account_drill: {PSQL} is missing; this machine has no Postgres")
    try:
        psql(url, "SELECT 1")
        return
    except SystemExit:
        pass
    subprocess.run(["bash", str(POSTGRES)], capture_output=True, text=True)
    parts = url.rsplit("/", 1)
    psql(parts[0] + "/postgres", f'CREATE DATABASE "{parts[1]}"')
    psql(url, "SELECT 1")


def config_for(dsn: str) -> str:
    text = (SITE / "config" / "development.toml").read_text(encoding="utf-8")
    static_dir = str((SITE / "static").resolve()).replace("\\", "/")
    text = text.replace('url = ""', f'url = "{dsn}"')
    text = text.replace('static_dir = "static"', f'static_dir = "{static_dir}"')
    text = text.replace("[security]\n", '[security]\nedge_mode = "off"\n')
    return text


def call(base: str, host: str, path: str, method: str = "GET", form: dict[str, str] | None = None) -> int:
    data = urllib.parse.urlencode(form).encode() if form is not None else None
    headers = {"Host": host, "User-Agent": "decay-account-drill/1"}
    if form is not None:
        headers["Content-Type"] = "application/x-www-form-urlencoded"
    request = urllib.request.Request(base + path, data=data, headers=headers, method=method)
    try:
        with urllib.request.urlopen(request, timeout=30) as response:
            return response.status
    except urllib.error.HTTPError as error:
        return error.code


def stop(process: subprocess.Popen) -> None:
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
    parser.add_argument("--start-port", type=int, default=8240)
    parser.add_argument("--timeout", type=float, default=60.0)
    arguments = parser.parse_args()

    if not BINARY.is_file():
        print(f"FAIL {BINARY.relative_to(ROOT)} is missing; run: cd website && cargo build -p decay-web --bin decay-web")
        print("account: FAIL (1 disagreement(s))")
        return 1

    ensure_database(arguments.url)
    port = free_port(arguments.start_port)
    admin = free_port(port + 120)
    base = f"http://127.0.0.1:{port}"
    host = f"127.0.0.1:{port}"
    work = SITE / "tmp" / "account_drill"
    shutil.rmtree(work, ignore_errors=True)
    work.mkdir(parents=True, exist_ok=True)
    config_path = work / "origin.toml"
    config_path.write_text(config_for(arguments.url), encoding="utf-8")
    log_path = work / "origin.log"

    environment = clean_env()
    environment.update({
        "DECAY_CONFIG": str(config_path),
        "DECAY_DATABASE_URL": arguments.url,
        "DECAY_SERVER_BIND": host,
        "DECAY_ADMIN_BIND": f"127.0.0.1:{admin}",
        "DECAY_BASE_URL": base,
        "DECAY_ENVIRONMENT": "development",
        "DECAY_EDGE_MODE": "off",
        "DECAY_STATIC_DIR": str((SITE / "static").resolve()),
    })

    migrated = subprocess.run([str(BINARY), "--config", str(config_path), "migrate"], cwd=str(SITE), env=environment,
                              capture_output=True, text=True)
    if migrated.returncode != 0:
        print(f"FAIL account drill: migrations did not apply: {(migrated.stderr or migrated.stdout).strip()[:400]}")
        print("account: FAIL (1 disagreement(s))")
        return 1

    with log_path.open("wb") as sink:
        origin = subprocess.Popen([str(BINARY), "--config", str(config_path), "serve"], cwd=str(SITE),
                                  env=environment, stdout=sink, stderr=subprocess.STDOUT)
        try:
            ready = False
            for _ in range(int(arguments.timeout / 0.25)):
                try:
                    if call(base, host, "/signup") == 200:
                        ready = True
                        break
                except OSError:
                    pass
                time.sleep(0.25)
            agree(ready, "the origin answers /signup")
            if not ready:
                print(log_path.read_text(encoding="utf-8", errors="replace")[-800:])
                return 1

            agree(call(base, host, "/signup", "POST", {"handle": "acct_i7_drill", "password": "x" * 20}) == 405,
                  "a posted handle and password is refused at /signup with 405")
            agree(call(base, host, "/login", "POST", {"handle": "acct_i7_drill", "password": "x" * 20}) == 405,
                  "a posted handle and password is refused at /login with 405")

            routes = (SITE / "crates" / "decay-web" / "src" / "routes" / "mod.rs").read_text(encoding="utf-8")
            block = routes[routes.find("fn account_routes"):routes.find("fn account_routes") + 1200]
            agree(block.count("get(accounts::") == 2 and "post(accounts::" not in block,
                  "and the route table registers no POST for signup or login")
            agree("retired password flow" in routes, "the source says why: the password flow is retired")
        finally:
            stop(origin)

    if disagreements != 0:
        print(f"account: FAIL ({disagreements} disagreement(s))")
        return 1
    print("account: BLOCKED (password sign-in retired; the lane needs a Discord OAuth app and a person to approve it)")
    return 2


if __name__ == "__main__":
    sys.exit(main())
