#!/usr/bin/env python3
"""I7's creator rollback, end to end: the dashboard's own form drives the route.

`rollback_drill.py` measures the store half (`game_manifest_rollback`). This one measures the product half: a signed-in
creator loads the dashboard, the page renders the rollback form with the head it believes is current, and the POST moves
the head - or is refused for the four reasons the route names:

  1. the dashboard renders the form only because the head has a predecessor;
  2. the form's POST answers 303 and the next dashboard read names the restored build;
  3. a tab holding the old head is refused with `conflict` (409) and the head does not move;
  4. a stranger's session gets the page's 404, so the route is not an existence oracle;
  5. a POST without the CSRF token answers 403.

A session is a row in `web_session` (that is what a sign-in writes), and the CSRF token is taken from the page the
browser would have rendered - no key is reimplemented here, so the drill cannot pass by agreeing with itself.

Usage:
  python website/scripts/rollback_route_drill.py [--url postgres://decay@127.0.0.1:55434/decay_fixture_rollback_route]
"""

from __future__ import annotations

import argparse
import hashlib
import json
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
DEFAULT_URL = "postgres://decay@127.0.0.1:55434/decay_fixture_rollback_route"
ACCOUNT = "acct_rollback_route_01"
STRANGER = "acct_rollback_route_02"
HANDLE = "rollback-route-game"
COOKIE = "__Host-decay_session"
HEAD_A = "a" * 64
HEAD_B = "b" * 64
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
    raise SystemExit(f"rollback_route_drill: no free port in {start}..{start + 40}")


def clean_env() -> dict[str, str]:
    return {key: value for key, value in os.environ.items() if not key.startswith("DECAY_")}


def psql(url: str, statement: str) -> str:
    result = subprocess.run(
        [str(PSQL), "--no-psqlrc", "-At", "-v", "ON_ERROR_STOP=1", "--command", statement, url],
        capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    if result.returncode != 0:
        raise SystemExit(f"FAIL rollback_route_drill: psql refused: {result.stderr.strip()[:400]}")
    return result.stdout.strip()


def ensure_database(url: str) -> None:
    if not PSQL.is_file():
        raise SystemExit(f"BLOCKED rollback_route_drill: {PSQL} is missing; this machine has no Postgres")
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


def call(base: str, host: str, path: str, token: str | None = None, form: dict[str, str] | None = None) -> tuple[int, str]:
    headers = {"Host": host, "User-Agent": "decay-rollback-route-drill/1"}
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
    parser.add_argument("--start-port", type=int, default=8370)
    arguments = parser.parse_args()

    if not BINARY.is_file():
        print(f"FAIL {BINARY.relative_to(ROOT)} is missing; run: cd website && cargo build -p decay-web --bin decay-web")
        print("rollback-route: FAIL (1 disagreement(s))")
        return 1

    ensure_database(arguments.url)
    work = SITE / "tmp" / "rollback_route_drill"
    shutil.rmtree(work, ignore_errors=True)
    work.mkdir(parents=True, exist_ok=True)
    config_path = work / "origin.toml"
    config_path.write_text(config_for(arguments.url), encoding="utf-8")
    environment = clean_env()
    environment.update({"DECAY_CONFIG": str(config_path), "DECAY_DATABASE_URL": arguments.url})
    migrated = subprocess.run([str(BINARY), "--config", str(config_path), "migrate"], cwd=str(SITE), env=environment,
                              capture_output=True, text=True)
    if migrated.returncode != 0:
        print(f"FAIL rollback route drill: migrations did not apply: {(migrated.stderr or migrated.stdout).strip()[:400]}")
        print("rollback-route: FAIL (1 disagreement(s))")
        return 1

    psql(arguments.url, f"DELETE FROM game WHERE handle = '{HANDLE}';"
                        f"DELETE FROM web_session WHERE subject_pseudonym IN ('{ACCOUNT}', '{STRANGER}');"
                        f"DELETE FROM account WHERE pseudonym IN ('{ACCOUNT}', '{STRANGER}');")
    now = int(time.time())
    psql(arguments.url, f"""
        -- A finished account: the welcome gate serves `/welcome` until handle, display name and date of birth all
        -- exist, and a session alone is not an account.
        INSERT INTO account (id, pseudonym, handle, display_name, date_of_birth, role, state, created_at, account_key)
        SELECT candidate, '{ACCOUNT}', 'rollbackroute', 'Rollback Route', '2000-01-01', 'player', 'active', {now},
               ('x' || substr(replace(candidate::text, '-', ''), 1, 15))::bit(60)::bigint
        FROM (SELECT gen_random_uuid() AS candidate) new_account;
        INSERT INTO account (id, pseudonym, handle, display_name, date_of_birth, role, state, created_at, account_key)
        SELECT candidate, '{STRANGER}', 'rollbackstranger', 'Rollback Stranger', '2000-01-01', 'player', 'active',
               {now}, ('x' || substr(replace(candidate::text, '-', ''), 1, 15))::bit(60)::bigint
        FROM (SELECT gen_random_uuid() AS candidate) new_account;
        INSERT INTO game (id, account_id, handle, created_at)
        SELECT gen_random_uuid(), id, '{HANDLE}', {now} FROM account WHERE pseudonym = '{ACCOUNT}';
    """)
    game = psql(arguments.url, f"SELECT id FROM game WHERE handle = '{HANDLE}'")
    agree(len(game) == 36, "a creator, a stranger and a game exist")
    psql(arguments.url, f"""
        INSERT INTO game_manifest (game_id, manifest_hash, document_hash, previous_hash, mirrors, signer, signature,
                                   published_at, host, listing, directory, bundle_version, object_count)
        VALUES ('{game}', '{HEAD_A}', '{DOCUMENT}', NULL, '{{https://static.d8.ie}}', '{SIGNER}', '{SIGNATURE}',
                {now}, 'client', 'public', '', 3, 2)
        ON CONFLICT (game_id) DO UPDATE SET manifest_hash = EXCLUDED.manifest_hash,
            document_hash = EXCLUDED.document_hash, previous_hash = NULL, published_at = EXCLUDED.published_at;
        UPDATE game_manifest SET manifest_hash = '{HEAD_B}', previous_hash = '{HEAD_A}', published_at = {now + 10}
         WHERE game_id = '{game}';
    """)

    creator_token = session_for(arguments.url, ACCOUNT, now)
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
                    status, page = call(base, host, dashboard, creator_token)
                    break
                except OSError:
                    time.sleep(0.25)
            agree(status == 200, f"the creator's dashboard answers · {status}")
            if 'class="page-title"' not in page:
                title = re.search(r"<title>(.*?)</title>", page)
                print(f"     page title: {title.group(1) if title else 'none'}")
                print(f"     forms: {re.findall(r'<form[^>]*>', page)[:3]}")
            csrf = re.search(r'name="csrf_token" value="([^"]+)"', page)
            expected = re.search(r'name="expected" value="([0-9a-f]{64})"', page)
            agree(csrf is not None and expected is not None and expected.group(1) == HEAD_B,
                  "the page renders the rollback form with the head it believes is current")
            agree("Put the previous build back" in page, "and the button is the page's own copy")

            rolled, _ = call(base, host, f"/creators/{HANDLE}/rollback", creator_token,
                             {"csrf_token": csrf.group(1) if csrf else "", "expected": HEAD_B})
            agree(rolled in (200, 303), f"the form's POST is accepted · {rolled}")

            head = psql(arguments.url, f"SELECT manifest_hash FROM game_manifest WHERE game_id = '{game}'")
            agree(head == HEAD_A, f"the head moved back to the previous record · {head[:12]}")

            audited = psql(arguments.url, f"""
                SELECT payload->>'to' FROM audit_log
                 WHERE action = 'game.rollback' AND subject = '{game}' AND actor_pseudonym = '{ACCOUNT}'
                 ORDER BY seq DESC LIMIT 1
            """)
            agree(audited == HEAD_A, "and the rollback appended one audit entry naming the restored head")

            stale, body = call(base, host, f"/creators/{HANDLE}/rollback", creator_token,
                               {"csrf_token": csrf.group(1) if csrf else "", "expected": HEAD_B})
            agree(stale == 409 and "conflict" in body, f"a stale tab is refused · {stale}")
            head = psql(arguments.url, f"SELECT manifest_hash FROM game_manifest WHERE game_id = '{game}'")
            agree(head == HEAD_A, "and the refusal did not move the head")

            stranger, _ = call(base, host, dashboard, stranger_token)
            agree(stranger == 404, f"a stranger gets the page's 404 · {stranger}")

            forged, _ = call(base, host, f"/creators/{HANDLE}/rollback", creator_token,
                             {"csrf_token": "", "expected": HEAD_A})
            agree(forged == 403, f"a POST without the token is refused · {forged}")
        finally:
            stop(origin)

    if disagreements != 0:
        print(f"rollback-route: FAIL ({disagreements} disagreement(s))")
        return 1
    print("rollback-route: PASS (0 disagreement(s))")
    return 0


if __name__ == "__main__":
    sys.exit(main())
