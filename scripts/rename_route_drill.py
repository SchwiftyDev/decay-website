#!/usr/bin/env python3
"""I7's creator rename, end to end: the dashboard's own form moves the public address.

`rename_drill.py` measures the reader half (an all-digit segment resolves as the game number after the handle moves).
This one measures the writer: a signed-in owner loads the dashboard, posts the rename form, and the game answers to the
new handle while the number keeps resolving - or is refused for the three reasons the route names:

  1. the dashboard renders the rename form with the current handle in it;
  2. the POST answers 303, the new dashboard answers 200, and the old handle is a 404 for the owner;
  3. the game's number still resolves to the same published head (a saved link survives the rename);
  4. a handle another live game holds is refused with `taken` (409) and the address does not move;
  5. a malformed handle is refused with `invalid` (400), a stranger gets the 404, and a POST without the token is 403.

A session is a row in `web_session` and the CSRF token is read off the page, so nothing here reimplements a key.

Usage:
  python website/scripts/rename_route_drill.py [--url postgres://decay@127.0.0.1:55434/decay_fixture_rename_route]
"""

from __future__ import annotations

import argparse
import hashlib
import os
import pathlib
import re
import secrets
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
DEFAULT_URL = "postgres://decay@127.0.0.1:55434/decay_fixture_rename_route"
ACCOUNT = "acct_rename_route_01"
STRANGER = "acct_rename_route_02"
RIVAL = "acct_rename_route_03"
HANDLE = "rename-route-game"
RENAMED = "rename-route-moved"
RIVAL_HANDLE = "rename-route-taken"
COOKIE = "__Host-decay_session"
HEAD = "a" * 64
DOCUMENT = "c" * 64
SIGNER = "d" * 64
SIGNATURE = "e" * 128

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
    raise SystemExit(f"rename_route_drill: no free port in {start}..{start + 40}")


def clean_env() -> dict[str, str]:
    return {key: value for key, value in os.environ.items() if not key.startswith("DECAY_")}


def psql(url: str, statement: str) -> str:
    result = subprocess.run(
        [str(PSQL), "--no-psqlrc", "-At", "-v", "ON_ERROR_STOP=1", "--command", statement, url],
        capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    if result.returncode != 0:
        raise SystemExit(f"FAIL rename_route_drill: psql refused: {result.stderr.strip()[:400]}")
    return result.stdout.strip()


def ensure_database(url: str) -> None:
    if not PSQL.is_file():
        raise SystemExit(f"BLOCKED rename_route_drill: {PSQL} is missing; this machine has no Postgres")
    try:
        psql(url, "SELECT 1")
        return
    except SystemExit:
        pass
    subprocess.run(["bash", str(POSTGRES)], capture_output=True, text=True)
    head, name = url.rsplit("/", 1)
    psql(head + "/postgres", f'CREATE DATABASE "{name}"')
    psql(url, "SELECT 1")


def config_for(dsn: str) -> str:
    text = (SITE / "config" / "development.toml").read_text(encoding="utf-8")
    static_dir = str((SITE / "static").resolve()).replace("\\", "/")
    text = text.replace('url = ""', f'url = "{dsn}"')
    text = text.replace('static_dir = "static"', f'static_dir = "{static_dir}"')
    return text


def call(base: str, host: str, path: str, token: str | None = None, form: dict[str, str] | None = None):
    headers = {"Host": host, "User-Agent": "decay-rename-route-drill/1"}
    if token:
        headers["Cookie"] = f"{COOKIE}={token}"
    data = None
    if form is not None:
        data = urllib.parse.urlencode(form).encode("ascii")
        headers["Content-Type"] = "application/x-www-form-urlencoded"
    request = urllib.request.Request(base + path, data=data, headers=headers)
    try:
        with urllib.request.urlopen(request, timeout=20) as response:
            return response.status, response.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as error:
        return error.code, error.read().decode("utf-8", "replace")


def session_for(url: str, pseudonym: str, now: int) -> str:
    token = secrets.token_urlsafe(32)[:43]
    digest = hashlib.sha256(token.encode("ascii")).hexdigest()
    psql(url, f"""
        INSERT INTO web_session (session_hash, subject_pseudonym, auth_level, amr, issued_at, expires_at, revoked_at)
        VALUES (decode('{digest}', 'hex'), '{pseudonym}', 'recently_authenticated', ARRAY['password'], {now},
                {now + 3600}, NULL);
    """)
    return token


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
    parser.add_argument("--start-port", type=int, default=8410)
    arguments = parser.parse_args()

    if not BINARY.is_file():
        print(f"FAIL {BINARY.relative_to(ROOT)} is missing; run: cd website && cargo build -p decay-web --bin decay-web")
        print("rename-route: FAIL (1 disagreement(s))")
        return 1

    ensure_database(arguments.url)
    work = SITE / "tmp" / "rename_route_drill"
    shutil.rmtree(work, ignore_errors=True)
    work.mkdir(parents=True, exist_ok=True)
    config_path = work / "origin.toml"
    config_path.write_text(config_for(arguments.url), encoding="utf-8")
    environment = clean_env()
    environment.update({"DECAY_CONFIG": str(config_path), "DECAY_DATABASE_URL": arguments.url})
    migrated = subprocess.run([str(BINARY), "--config", str(config_path), "migrate"], cwd=str(SITE), env=environment,
                              capture_output=True, text=True)
    if migrated.returncode != 0:
        print(f"FAIL rename route drill: migrations did not apply: {(migrated.stderr or migrated.stdout).strip()[:400]}")
        print("rename-route: FAIL (1 disagreement(s))")
        return 1

    handles = ", ".join(f"'{handle}'" for handle in (HANDLE, RENAMED, RIVAL_HANDLE))
    psql(arguments.url, f"DELETE FROM game WHERE handle IN ({handles});"
                        f"DELETE FROM web_session WHERE subject_pseudonym IN ('{ACCOUNT}', '{STRANGER}', '{RIVAL}');"
                        f"DELETE FROM account WHERE pseudonym IN ('{ACCOUNT}', '{STRANGER}', '{RIVAL}');")
    now = int(time.time())
    psql(arguments.url, f"""
        INSERT INTO account (id, pseudonym, handle, display_name, date_of_birth, role, state, created_at, account_key)
        SELECT candidate, '{ACCOUNT}', 'renameroute', 'Rename Route', '2000-01-01', 'player', 'active', {now},
               ('x' || substr(replace(candidate::text, '-', ''), 1, 15))::bit(60)::bigint
        FROM (SELECT gen_random_uuid() AS candidate) new_account;
        INSERT INTO account (id, pseudonym, handle, display_name, date_of_birth, role, state, created_at, account_key)
        SELECT candidate, '{STRANGER}', 'renamestranger', 'Rename Stranger', '2000-01-01', 'player', 'active', {now},
               ('x' || substr(replace(candidate::text, '-', ''), 1, 15))::bit(60)::bigint
        FROM (SELECT gen_random_uuid() AS candidate) new_account;
        INSERT INTO account (id, pseudonym, handle, display_name, date_of_birth, role, state, created_at, account_key)
        SELECT candidate, '{RIVAL}', 'renamerival', 'Rename Rival', '2000-01-01', 'player', 'active', {now},
               ('x' || substr(replace(candidate::text, '-', ''), 1, 15))::bit(60)::bigint
        FROM (SELECT gen_random_uuid() AS candidate) new_account;
        INSERT INTO game (id, account_id, handle, created_at)
        SELECT gen_random_uuid(), id, '{HANDLE}', {now} FROM account WHERE pseudonym = '{ACCOUNT}';
        INSERT INTO game (id, account_id, handle, created_at)
        SELECT gen_random_uuid(), id, '{RIVAL_HANDLE}', {now} FROM account WHERE pseudonym = '{RIVAL}';
    """)
    game = psql(arguments.url, f"SELECT id FROM game WHERE handle = '{HANDLE}'")
    number = psql(arguments.url, f"SELECT game_number FROM game WHERE handle = '{HANDLE}'")
    agree(len(game) == 36, "an owner, a stranger, a rival name and a game exist")
    psql(arguments.url, f"""
        INSERT INTO game_manifest (game_id, manifest_hash, document_hash, previous_hash, mirrors, signer, signature,
                                   published_at, host, listing, directory, bundle_version, object_count)
        VALUES ('{game}', '{HEAD}', '{DOCUMENT}', NULL, '{{https://static.d8.ie}}', '{SIGNER}', '{SIGNATURE}',
                {now}, 'client', 'public', '', 3, 2)
        ON CONFLICT (game_id) DO UPDATE SET manifest_hash = EXCLUDED.manifest_hash, previous_hash = NULL;
    """)

    owner_token = session_for(arguments.url, ACCOUNT, now)
    stranger_token = session_for(arguments.url, STRANGER, now)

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
    dashboard = f"/creators/{HANDLE}/analytics"
    log_path = work / "origin.log"
    with log_path.open("wb") as sink:
        origin = subprocess.Popen([str(BINARY), "--config", str(config_path), "serve"], cwd=str(SITE),
                                  env=environment, stdout=sink, stderr=subprocess.STDOUT)
        try:
            status, page = 0, ""
            for _ in range(120):
                try:
                    status, page = call(base, host, dashboard, owner_token)
                    break
                except OSError:
                    time.sleep(0.25)
            agree(status == 200, f"the owner's dashboard answers · {status}")
            csrf = re.search(r'name="csrf_token" value="([^"]+)"', page)
            named = re.search(r'name="handle" value="([^"]*)"', page)
            agree(csrf is not None and named is not None and named.group(1) == HANDLE,
                  "the page renders the rename form with the current handle in it")

            moved, _ = call(base, host, f"/creators/{HANDLE}/rename", owner_token,
                            {"csrf_token": csrf.group(1) if csrf else "", "handle": RENAMED})
            agree(moved == 200, f"the form's POST answers 303 and lands on the new dashboard · {moved}")

            handle_now = psql(arguments.url, f"SELECT handle FROM game WHERE id = '{game}'")
            agree(handle_now == RENAMED, f"the game answers to the new handle · {handle_now}")
            fresh, _ = call(base, host, f"/creators/{RENAMED}/analytics", owner_token)
            old, _ = call(base, host, dashboard, owner_token)
            agree(fresh == 200 and old == 404, f"new dashboard 200, old handle 404 · {fresh}/{old}")

            numbered, body = call(base, host, f"/v1/games/{number}/manifest")
            agree(numbered == 200 and HEAD in body,
                  f"the game number still resolves to the published head · {numbered}")

            taken, refusal = call(base, host, f"/creators/{RENAMED}/rename", owner_token,
                                  {"csrf_token": csrf.group(1) if csrf else "", "handle": RIVAL_HANDLE})
            agree(taken == 409 and "taken" in refusal, f"another game's handle is refused · {taken}")
            agree(psql(arguments.url, f"SELECT handle FROM game WHERE id = '{game}'") == RENAMED,
                  "and the refusal did not move the address")

            invalid, _ = call(base, host, f"/creators/{RENAMED}/rename", owner_token,
                              {"csrf_token": csrf.group(1) if csrf else "", "handle": "No"})
            agree(invalid == 400, f"a malformed handle is refused · {invalid}")

            stranger, _ = call(base, host, dashboard, stranger_token)
            agree(stranger == 404, f"a stranger gets the page's 404 · {stranger}")

            forged, _ = call(base, host, f"/creators/{RENAMED}/rename", owner_token, {"csrf_token": "", "handle": HANDLE})
            agree(forged == 403, f"a POST without the token is refused · {forged}")
        finally:
            stop(origin)

    if disagreements != 0:
        print(f"rename-route: FAIL ({disagreements} disagreement(s))")
        return 1
    print("rename-route: PASS (0 disagreement(s))")
    return 0


if __name__ == "__main__":
    sys.exit(main())
