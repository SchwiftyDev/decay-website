#!/usr/bin/env python3
"""I7's rollback lane: the head moves back to a record that already exists, and a stale caller is refused.

The plan says rollback "is a pointer write, because every object of the old head still exists". That sentence is false
unless the old head's *record* exists too — mirrors, signer, signature, build facts — which is what migration 0029's
archive is for and what this drill drives:

  1. two publishes (head A, then head B whose `previous` is A) through `game_manifest`, so the trigger archives both;
  2. `game_manifest_rollback(game, B)` answers `rolled-back` and the head names A again, with A's signature and mirrors;
  3. the objects the old head names are still rows — the rollback released nothing;
  4. a stale caller that still believes B is current answers `conflict`;
  5. a head that replaced nothing answers `no-previous`.

The drill calls the product's SQL, which is the body the route will call; the route itself needs a session and is not
claimed here.

Usage:
  python website/scripts/rollback_drill.py [--url postgres://decay@127.0.0.1:55434/decay_fixture_rollback]
"""

from __future__ import annotations

import argparse
import os
import pathlib
import shutil
import subprocess
import time

SITE = pathlib.Path(__file__).resolve().parents[1]
ROOT = SITE.parent
BINARY = SITE / "target" / "debug" / "decay-web.exe"
PSQL = ROOT / "data" / "pgsql" / "bin" / "psql.exe"
POSTGRES = SITE / "scripts" / "local_postgres.sh"
DEFAULT_URL = "postgres://decay@127.0.0.1:55434/decay_fixture_rollback"
ACCOUNT = "acct_rollback_000001"
GAME_HANDLE = "rollback_drill_game"

disagreements = 0


def agree(condition: bool, sentence: str) -> None:
    global disagreements
    if condition:
        print(f"ok   {sentence}")
    else:
        disagreements += 1
        print(f"FAIL {sentence}")


def psql(url: str, statement: str) -> str:
    result = subprocess.run(
        [str(PSQL), "--no-psqlrc", "-At", "-F", "|", "-v", "ON_ERROR_STOP=1", "--command", statement, url],
        capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    if result.returncode != 0:
        raise SystemExit(f"FAIL rollback_drill: psql refused: {result.stderr.strip()[:400]}")
    return result.stdout.strip()


def ensure_database(url: str) -> None:
    if not PSQL.is_file():
        raise SystemExit(f"BLOCKED rollback_drill: {PSQL} is missing; this machine has no Postgres")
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
    return text


def hex64(byte: str) -> str:
    return byte * 64


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--url", default=DEFAULT_URL)
    arguments = parser.parse_args()

    if not BINARY.is_file():
        print(f"FAIL {BINARY.relative_to(ROOT)} is missing; run: cd website && cargo build -p decay-web --bin decay-web")
        print("rollback: FAIL (1 disagreement(s))")
        return 1

    ensure_database(arguments.url)
    work = SITE / "tmp" / "rollback_drill"
    shutil.rmtree(work, ignore_errors=True)
    work.mkdir(parents=True, exist_ok=True)
    config_path = work / "origin.toml"
    config_path.write_text(config_for(arguments.url), encoding="utf-8")
    environment = {key: value for key, value in os.environ.items() if not key.startswith("DECAY_")}
    environment.update({"DECAY_CONFIG": str(config_path), "DECAY_DATABASE_URL": arguments.url})
    migrated = subprocess.run([str(BINARY), "--config", str(config_path), "migrate"], cwd=str(SITE), env=environment,
                              capture_output=True, text=True)
    if migrated.returncode != 0:
        print(f"FAIL rollback drill: migrations did not apply: {(migrated.stderr or migrated.stdout).strip()[:400]}")
        print("rollback: FAIL (1 disagreement(s))")
        return 1

    psql(arguments.url, f"DELETE FROM game WHERE handle = '{GAME_HANDLE}';"
                        f"DELETE FROM account WHERE pseudonym = '{ACCOUNT}';")
    now = int(time.time())
    psql(arguments.url, f"""
        INSERT INTO account (id, pseudonym, role, state, created_at, account_key)
        SELECT candidate, '{ACCOUNT}', 'player', 'active', {now},
               ('x' || substr(replace(candidate::text, '-', ''), 1, 15))::bit(60)::bigint
        FROM (SELECT gen_random_uuid() AS candidate) new_account;
        INSERT INTO game (id, account_id, handle, created_at)
        SELECT gen_random_uuid(), id, '{GAME_HANDLE}', {now} FROM account WHERE pseudonym = '{ACCOUNT}';
    """)
    game = psql(arguments.url, f"SELECT id FROM game WHERE handle = '{GAME_HANDLE}'")
    agree(len(game) == 36, "a game to roll back exists")

    head_a, head_b = hex64("a"), hex64("b")
    document = hex64("c")
    mirrors = "'{https://static.d8.ie}'"
    signer = hex64("d")
    signature = "e" * 128
    # Head A: the first publish, nothing before it.
    psql(arguments.url, f"""
        INSERT INTO game_manifest (game_id, manifest_hash, document_hash, previous_hash, mirrors, signer, signature,
                                   published_at, host, listing, directory, bundle_version, object_count)
        VALUES ('{game}', '{head_a}', '{document}', NULL, {mirrors}, '{signer}', '{signature}', {now},
                'client', 'public', '', 3, 2);
    """)
    # Head B: a publish whose `previous` is A, which is what makes A reachable.
    psql(arguments.url, f"""
        UPDATE game_manifest
           SET manifest_hash = '{head_b}', previous_hash = '{head_a}', published_at = {now + 10}
         WHERE game_id = '{game}';
    """)
    # The publish path appends every head it moves to the history; this fixture writes the two rows it would have, so
    # the rollback's own append is counted against a real starting point rather than against zero.
    psql(arguments.url, f"""
        INSERT INTO game_manifest_history (game_id, manifest_hash, document_hash, published_at)
        VALUES ('{game}', '{head_a}', '{document}', {now}), ('{game}', '{head_b}', '{document}', {now + 10});
    """)
    archived = psql(arguments.url, f"SELECT COUNT(*) FROM game_manifest_archive WHERE game_id = '{game}'")
    agree(archived == "2", f"both heads are archived with their facts ({archived} row(s))")

    # The objects the old head names, which must survive the rollback untouched.
    psql(arguments.url, f"""
        INSERT INTO storage_object (game_id, hash, bytes, refcount, committed_at)
        VALUES ('{game}', '{head_a}', 4096, 1, {now})
        ON CONFLICT (game_id, hash) DO NOTHING;
    """)

    rolled = psql(arguments.url, f"SELECT status, manifest FROM game_manifest_rollback('{game}', '{head_b}', {now + 20})")
    agree(rolled == f"rolled-back|{head_a}", f"rollback · {rolled}")

    head = psql(arguments.url, "SELECT manifest_hash, previous_hash, signature, mirrors[1], bundle_version "
                               f"FROM game_manifest WHERE game_id = '{game}'")
    agree(head == f"{head_a}||{signature}|https://static.d8.ie|3", f"the head is A again, with A's own record · {head}")

    objects = psql(arguments.url, f"SELECT COUNT(*) FROM storage_object WHERE game_id = '{game}' AND hash = '{head_a}'")
    agree(objects == "1", "the old head's object is still there")

    stale = psql(arguments.url, f"SELECT status, manifest FROM game_manifest_rollback('{game}', '{head_b}', {now + 30})")
    agree(stale == f"conflict|{head_a}", f"a stale caller is refused · {stale}")

    first = psql(arguments.url, f"SELECT status FROM game_manifest_rollback('{game}', '{head_a}', {now + 40})")
    agree(first == "no-previous", f"a head that replaced nothing · {first}")

    history = psql(arguments.url, f"SELECT COUNT(*) FROM game_manifest_history WHERE game_id = '{game}'")
    agree(history == "3", f"the rollback appended to the history ({history} row(s)): two publishes and the rollback")

    if disagreements != 0:
        print(f"rollback: FAIL ({disagreements} disagreement(s))")
        return 1
    print("rollback: PASS (0 disagreement(s))")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
