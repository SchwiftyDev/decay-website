#!/usr/bin/env python3
"""I7's rename lane: a game keeps resolving by its number after its handle changes.

The plan's sentence is what a launcher needs, not what a page needs: "renaming one keeps old launchers resolving by id".
A launcher that installed `metropolis` stored the number it read, asks for `/v1/games/7/manifest` after the creator
renamed the game, and has to get the head rather than a 404 - while the page's own spelling moves with the handle.

Driven against a real origin on a free port, with the rows in a fixture database:

  1. the head answers by handle before the rename;
  2. it answers by number before the rename (the launcher's spelling already works);
  3. the handle is changed, as the rename route changes it;
  4. the old handle answers 404 - the name is free and must not point at the game any more;
  5. the new handle answers, and the number answers the same head;
  6. the pre-rename spelling `/v1/experiences/{handle}/manifest` still answers, which is what a shipped editor asks.

Usage:
  python website/scripts/rename_drill.py [--url postgres://decay@127.0.0.1:55434/decay_fixture_rename]
"""

from __future__ import annotations

import argparse
import json
import os
import pathlib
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
DEFAULT_URL = "postgres://decay@127.0.0.1:55434/decay_fixture_rename"
ACCOUNT = "acct_rename_00000001"
HANDLE = "rename_drill_game"
RENAMED = "rename_drill_renamed"
MANIFEST = "a" * 64
DOCUMENT = "b" * 64
SIGNER = "c" * 64
SIGNATURE = "d" * 128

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
    raise SystemExit(f"rename_drill: no free port in {start}..{start + 40}")


def clean_env() -> dict[str, str]:
    return {key: value for key, value in os.environ.items() if not key.startswith("DECAY_")}


def psql(url: str, statement: str) -> str:
    result = subprocess.run(
        [str(PSQL), "--no-psqlrc", "-At", "-v", "ON_ERROR_STOP=1", "--command", statement, url],
        capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    if result.returncode != 0:
        raise SystemExit(f"FAIL rename_drill: psql refused: {result.stderr.strip()[:400]}")
    return result.stdout.strip()


def ensure_database(url: str) -> None:
    if not PSQL.is_file():
        raise SystemExit(f"BLOCKED rename_drill: {PSQL} is missing; this machine has no Postgres")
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


def get(base: str, host: str, path: str) -> tuple[int, dict | None]:
    try:
        with urllib.request.urlopen(
            urllib.request.Request(base + path, headers={"Host": host, "User-Agent": "decay-rename-drill/1"}), timeout=20
        ) as response:
            return response.status, json.loads(response.read() or b"null")
    except urllib.error.HTTPError as error:
        return error.code, None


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
    parser.add_argument("--start-port", type=int, default=8330)
    arguments = parser.parse_args()

    if not BINARY.is_file():
        print(f"FAIL {BINARY.relative_to(ROOT)} is missing; run: cd website && cargo build -p decay-web --bin decay-web")
        print("rename: FAIL (1 disagreement(s))")
        return 1

    ensure_database(arguments.url)
    work = SITE / "tmp" / "rename_drill"
    shutil.rmtree(work, ignore_errors=True)
    work.mkdir(parents=True, exist_ok=True)
    config_path = work / "origin.toml"
    config_path.write_text(config_for(arguments.url), encoding="utf-8")
    environment = clean_env()
    environment.update({"DECAY_CONFIG": str(config_path), "DECAY_DATABASE_URL": arguments.url})
    migrated = subprocess.run([str(BINARY), "--config", str(config_path), "migrate"], cwd=str(SITE), env=environment,
                              capture_output=True, text=True)
    if migrated.returncode != 0:
        print(f"FAIL rename drill: migrations did not apply: {(migrated.stderr or migrated.stdout).strip()[:400]}")
        print("rename: FAIL (1 disagreement(s))")
        return 1

    psql(arguments.url, f"DELETE FROM game WHERE handle IN ('{HANDLE}', '{RENAMED}');"
                        f"DELETE FROM account WHERE pseudonym = '{ACCOUNT}';")
    now = int(time.time())
    psql(arguments.url, f"""
        INSERT INTO account (id, pseudonym, role, state, created_at, account_key)
        SELECT candidate, '{ACCOUNT}', 'player', 'active', {now},
               ('x' || substr(replace(candidate::text, '-', ''), 1, 15))::bit(60)::bigint
        FROM (SELECT gen_random_uuid() AS candidate) new_account;
        INSERT INTO game (id, account_id, handle, created_at)
        SELECT gen_random_uuid(), id, '{HANDLE}', {now} FROM account WHERE pseudonym = '{ACCOUNT}';
    """)
    game = psql(arguments.url, f"SELECT id FROM game WHERE handle = '{HANDLE}'")
    number = psql(arguments.url, f"SELECT game_number FROM game WHERE handle = '{HANDLE}'")
    agree(len(game) == 36 and number.isdigit(), f"a game to rename exists, number {number}")
    psql(arguments.url, f"""
        INSERT INTO game_manifest (game_id, manifest_hash, document_hash, previous_hash, mirrors, signer, signature,
                                   published_at, host, listing, directory, bundle_version, object_count)
        VALUES ('{game}', '{MANIFEST}', '{DOCUMENT}', NULL, '{{https://static.d8.ie}}', '{SIGNER}', '{SIGNATURE}',
                {now}, 'client', 'public', '', 1, 1);
    """)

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
            ready = 0
            for _ in range(120):
                try:
                    ready, _ = get(base, host, f"/v1/games/{HANDLE}/manifest")
                    break
                except OSError:
                    time.sleep(0.25)
            agree(ready == 200, f"the head answers by handle before the rename · {ready}")

            status, body = get(base, host, f"/v1/games/{number}/manifest")
            agree(status == 200 and body is not None and body.get("manifest") == MANIFEST,
                  f"the head answers by number before the rename · {status} {body and body.get('manifest')}")

            alias, _ = get(base, host, f"/v1/experiences/{HANDLE}/manifest")
            agree(alias == 200, f"the pre-rename spelling still answers · {alias}")

            psql(arguments.url, f"UPDATE game SET handle = '{RENAMED}' WHERE id = '{game}'")

            gone, _ = get(base, host, f"/v1/games/{HANDLE}/manifest")
            agree(gone == 404, f"the old handle answers {gone} once the name moves")

            renamed, body_by_name = get(base, host, f"/v1/games/{RENAMED}/manifest")
            by_number, body_by_number = get(base, host, f"/v1/games/{number}/manifest")
            agree(renamed == 200 and by_number == 200,
                  f"both spellings answer after the rename · {renamed} and {by_number}")
            agree(
                body_by_name is not None
                and body_by_number is not None
                and body_by_name.get("manifest") == body_by_number.get("manifest") == MANIFEST
                and body_by_number.get("game") == RENAMED,
                "and the number resolves to the same head, named by the new handle",
            )
        finally:
            stop(origin)

    if disagreements != 0:
        print(f"rename: FAIL ({disagreements} disagreement(s))")
        return 1
    print("rename: PASS (0 disagreement(s))")
    return 0


if __name__ == "__main__":
    sys.exit(main())
