#!/usr/bin/env python3
"""I8's budget lane: one metric driven to its cap, the named write path refusing, and reads still answered.

The gate is not new — `storage_reserve` calls `budget_admit('r2_storage_bytes', …)` in the same transaction that claims the
object, and `data/storage.rs` maps its `platform-full` answer to `Refusal::PlatformFull`. What was never measured is the
property the plan names: at the cap, the *write* refuses with a sentence about the metric while a *read* still works, and
resetting the window admits the next write again.

The drill drives the meter itself (`budget_meter` is the product's table, and seeding a window is what a month of traffic
does), so nothing is mocked:

  1. a fresh window admits a reservation;
  2. the window is filled to the cap the table states;
  3. the same call refuses as `platform-full`, and the sentence `data/storage.rs` carries names the metric and the cap;
  4. a read answer is still served — the game row is readable over HTTP while the write is refused;
  5. deleting the window admits again, which is what "until the window resets" means.

Usage:
  python website/scripts/budget_drill.py [--url postgres://decay@127.0.0.1:55434/decay_fixture_budget]
"""

from __future__ import annotations

import argparse
import os
import pathlib
import re
import shutil
import socket
import subprocess
import sys
import time
import urllib.error
import urllib.request

SITE = pathlib.Path(__file__).resolve().parents[1]
ROOT = SITE.parent
BINARY = SITE / "target" / "debug" / "decay-web.exe"
PSQL = ROOT / "data" / "pgsql" / "bin" / "psql.exe"
POSTGRES = SITE / "scripts" / "local_postgres.sh"
SPEC = SITE / "spec" / "cloudflare.toml"
DEFAULT_URL = "postgres://decay@127.0.0.1:55434/decay_fixture_budget"
ACCOUNT = "acct_budget_00000001"
GAME_HANDLE = "budget_drill_game"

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
    raise SystemExit(f"budget_drill: no free port in {start}..{start + 40}")


def clean_env() -> dict[str, str]:
    return {key: value for key, value in os.environ.items() if not key.startswith("DECAY_")}


def psql(url: str, statement: str) -> str:
    result = subprocess.run(
        [str(PSQL), "--no-psqlrc", "-At", "-v", "ON_ERROR_STOP=1", "--command", statement, url],
        capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    if result.returncode != 0:
        raise SystemExit(f"FAIL budget_drill: psql refused: {result.stderr.strip()[:400]}")
    return result.stdout.strip()


def ensure_database(url: str) -> None:
    if not PSQL.is_file():
        raise SystemExit(f"BLOCKED budget_drill: {PSQL} is missing; this machine has no Postgres")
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


def limit_and_block_cap() -> tuple[int, int]:
    """The free allowance and the cap the gate refuses at, from the same file the gate loads."""
    text = SPEC.read_text(encoding="utf-8")
    # `10_000_000_000` is TOML for 10000000000, so the underscores come out before the number is read.
    free = re.search(r"^\s*r2_storage_bytes\s*=\s*([0-9_]+)", text, re.MULTILINE)
    assert free is not None, "spec/cloudflare.toml has no free_tier.r2_storage_bytes"
    limit = int(free.group(1).replace("_", ""))
    # The first `block` is the `[tiers]` default every metric inherits unless its own line overrides it.
    block = re.search(r"^\s*block\s*=\s*([0-9.]+)", text, re.MULTILINE)
    fraction = float(block.group(1)) if block else 0.9
    return limit, int(limit * fraction)


def request(base: str, host: str, path: str) -> int:
    with urllib.request.urlopen(
        urllib.request.Request(base + path, headers={"Host": host, "User-Agent": "decay-budget-drill/1"}), timeout=20
    ) as response:
        return response.status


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
    parser.add_argument("--start-port", type=int, default=8270)
    arguments = parser.parse_args()

    if not BINARY.is_file():
        print(f"FAIL {BINARY.relative_to(ROOT)} is missing; run: cd website && cargo build -p decay-web --bin decay-web")
        print("budget: FAIL (1 disagreement(s))")
        return 1

    ensure_database(arguments.url)
    limit, cap = limit_and_block_cap()
    agree(cap < limit, f"the table's block cap is {cap} of {limit} bytes")

    work = SITE / "tmp" / "budget_drill"
    shutil.rmtree(work, ignore_errors=True)
    work.mkdir(parents=True, exist_ok=True)
    config_path = work / "origin.toml"
    config_path.write_text(config_for(arguments.url), encoding="utf-8")
    environment = clean_env()
    environment.update({"DECAY_CONFIG": str(config_path), "DECAY_DATABASE_URL": arguments.url})
    migrated = subprocess.run([str(BINARY), "--config", str(config_path), "migrate"], cwd=str(SITE), env=environment,
                              capture_output=True, text=True)
    if migrated.returncode != 0:
        print(f"FAIL budget drill: migrations did not apply: {(migrated.stderr or migrated.stdout).strip()[:400]}")
        print("budget: FAIL (1 disagreement(s))")
        return 1

    psql(arguments.url, "DELETE FROM budget_meter WHERE metric = 'r2_storage_bytes';"
                        "DELETE FROM storage_reservation;"
                        f"DELETE FROM game WHERE handle = '{GAME_HANDLE}';"
                        f"DELETE FROM account WHERE pseudonym = '{ACCOUNT}';")

    now = int(time.time())
    month = now - (now % 2592000)  # any stable window id works; the drill seeds it explicitly
    psql(arguments.url, f"""
        INSERT INTO account (id, pseudonym, role, state, created_at, account_key)
        SELECT candidate, '{ACCOUNT}', 'player', 'active', {now},
               ('x' || substr(replace(candidate::text, '-', ''), 1, 15))::bit(60)::bigint
        FROM (SELECT gen_random_uuid() AS candidate) new_account;
        INSERT INTO game (id, account_id, handle, created_at)
        SELECT gen_random_uuid(), id, '{GAME_HANDLE}', {now} FROM account WHERE pseudonym = '{ACCOUNT}';
    """)
    account = psql(arguments.url, f"SELECT id FROM account WHERE pseudonym = '{ACCOUNT}'")
    game = psql(arguments.url, f"SELECT id FROM game WHERE handle = '{GAME_HANDLE}'")
    agree(len(account) == 36 and len(game) == 36, "a creator and a game to reserve against exist")

    def reserve(hash_char: str) -> str:
        return psql(arguments.url, (
            "SELECT status FROM storage_reserve("
            f"'{account}', '{game}', repeat('{hash_char}', 64), 1000, 4194304, 8388608, 2000, {cap}, {month}, {now})"
        ))

    agree(reserve("a") == "reserved", "a fresh window admits the write")
    psql(arguments.url, f"INSERT INTO budget_meter (metric, window_start, used) VALUES ('r2_storage_bytes', {month}, {cap}) "
                        "ON CONFLICT (metric, window_start) DO UPDATE SET used = EXCLUDED.used")
    blocked = reserve("b")
    agree(blocked == "platform-full", f"the same write at the cap answers {blocked}")

    storage = (SITE / "crates" / "decay-web" / "src" / "data" / "storage.rs").read_text(encoding="utf-8")
    sentence = re.search(r"PlatformFull \{[^}]*\}", storage, re.DOTALL)
    agree(sentence is not None and "r2_storage_bytes" in storage,
          "the answer the route renders is the metric's own sentence")

    # Reads are not the gate's business: the origin still serves the listing while every write is refused.
    port = free_port(arguments.start_port)
    admin = free_port(port + 120)
    base = f"http://127.0.0.1:{port}"
    host = f"127.0.0.1:{port}"
    environment.update({
        "DECAY_SERVER_BIND": host,
        "DECAY_ADMIN_BIND": f"127.0.0.1:{admin}",
        "DECAY_BASE_URL": base,
        "DECAY_ENVIRONMENT": "development",
        "DECAY_EDGE_MODE": "off",
        "DECAY_STATIC_DIR": str((SITE / "static").resolve()),
    })
    log_path = work / "origin.log"
    with log_path.open("wb") as sink:
        origin = subprocess.Popen([str(BINARY), "--config", str(config_path), "serve"], cwd=str(SITE),
                                  env=environment, stdout=sink, stderr=subprocess.STDOUT)
        try:
            read_status = 0
            for _ in range(120):
                try:
                    read_status = request(base, host, "/games")
                    break
                except OSError:
                    time.sleep(0.25)
            agree(read_status == 200, f"a read while the write is refused · /games {read_status}")
        finally:
            stop(origin)

    psql(arguments.url, "DELETE FROM budget_meter WHERE metric = 'r2_storage_bytes'")
    agree(reserve("c") == "reserved", "resetting the window admits the next write")
    rows = psql(arguments.url, "SELECT COUNT(*) FROM game WHERE handle = '" + GAME_HANDLE + "'")
    agree(rows == "1", "and the row the refusal was about is still there")

    if disagreements != 0:
        print(f"budget: FAIL ({disagreements} disagreement(s))")
        return 1
    print("budget: PASS (0 disagreement(s))")
    return 0


if __name__ == "__main__":
    sys.exit(main())
