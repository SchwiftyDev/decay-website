#!/usr/bin/env python3
"""I7's account surface after sign-in: export, sign-out everywhere, refuse a wrong erase, erase.

The plan's lane starts at sign-up. This product's only sign-in is Discord OAuth, which needs a person to approve a
consent screen, so a drill cannot take that step. Everything after it is a route with a session, and a session is a row
in `web_session` — the same row a sign-in writes. This drill seeds that row, exercises the product's own routes, and
prints what each answered. It does not claim to have tested sign-up; it claims the surface behind it.

The run creates its own database, migrates it, creates one account and one game, then erases the account through the
product. Nothing outside `decay_fixture_i7` is touched.

    python website/scripts/account_lifecycle_drill.py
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
DEFAULT_URL = "postgres://decay@127.0.0.1:55434/decay_fixture_i7"
COOKIE = "__Host-decay_session"
ACCOUNT = "acct_account_lifecycle_01"
HANDLE = "accountlane"
GAME = "lane-game"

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
    raise SystemExit(f"account drill: no free port in {start}..{start + 40}")


def clean_env() -> dict[str, str]:
    return {key: value for key, value in os.environ.items() if not key.startswith("DECAY_")}


def psql(url: str, statement: str) -> str:
    result = subprocess.run(
        [str(PSQL), "--no-psqlrc", "-At", "-v", "ON_ERROR_STOP=1", "--command", statement, url],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    if result.returncode != 0:
        raise SystemExit(f"account drill: psql refused: {result.stderr.strip()[:400]}")
    return result.stdout.strip()


def ensure_database(url: str) -> None:
    if not PSQL.is_file():
        raise SystemExit(f"account drill: {PSQL} is missing")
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
    return text.replace('url = ""', f'url = "{dsn}"').replace(
        'static_dir = "static"', f'static_dir = "{static_dir}"'
    )


class NoRedirect(urllib.request.HTTPRedirectHandler):
    """A redirect is the product's answer; following it would replace a 303 with whatever the target says."""

    def redirect_request(self, request, fp, code, msg, headers, newurl):  # noqa: ANN001 - urllib's shape
        return None


OPENER = urllib.request.build_opener(NoRedirect)


def call(
    base: str, host: str, path: str, token: str | None = None, form: dict[str, str] | None = None
) -> tuple[int, dict[str, str], str]:
    headers = {"Host": host, "User-Agent": "decay-account-lifecycle-drill/1"}
    if token:
        headers["Cookie"] = f"{COOKIE}={token}"
    data = None
    if form is not None:
        data = urllib.parse.urlencode(form).encode("ascii")
        headers["Content-Type"] = "application/x-www-form-urlencoded"
    request = urllib.request.Request(base + path, data=data, headers=headers)
    try:
        with OPENER.open(request, timeout=20) as response:
            return response.status, {k.lower(): v for k, v in response.headers.items()}, response.read().decode(
                "utf-8", "replace"
            )
    except urllib.error.HTTPError as error:
        return error.code, {k.lower(): v for k, v in error.headers.items()}, error.read().decode(
            "utf-8", "replace"
        )


def session_for(url: str, pseudonym: str, now: int) -> str:
    token = secrets.token_urlsafe(32)[:43]
    digest = hashlib.sha256(token.encode("ascii")).hexdigest()
    psql(
        url,
        f"""
        INSERT INTO web_session (session_hash, subject_pseudonym, auth_level, amr, issued_at, expires_at, revoked_at)
        VALUES (decode('{digest}', 'hex'), '{pseudonym}', 'recently_authenticated', ARRAY['discord'], {now},
                {now + 3600}, NULL);
        """,
    )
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


def csrf_of(page: str) -> str | None:
    found = re.search(r'name="csrf_token" value="([^"]+)"', page)
    return found.group(1) if found else None


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--url", default=DEFAULT_URL)
    parser.add_argument("--start-port", type=int, default=8490)
    arguments = parser.parse_args()

    if not BINARY.is_file():
        print(f"account: FAIL ({BINARY.relative_to(ROOT)} is missing; run: cd website && cargo build -p decay-web --bin decay-web)")
        return 1
    ensure_database(arguments.url)
    work = SITE / "tmp" / "account_lifecycle_drill"
    shutil.rmtree(work, ignore_errors=True)
    work.mkdir(parents=True, exist_ok=True)
    config_path = work / "origin.toml"
    config_path.write_text(config_for(arguments.url), encoding="utf-8")
    environment = clean_env()
    environment.update({"DECAY_CONFIG": str(config_path), "DECAY_DATABASE_URL": arguments.url})
    migrated = subprocess.run(
        [str(BINARY), "--config", str(config_path), "migrate"],
        cwd=str(SITE),
        env=environment,
        capture_output=True,
        text=True,
    )
    if migrated.returncode != 0:
        print(f"account: FAIL (migrations did not apply: {(migrated.stderr or migrated.stdout).strip()[:300]})")
        return 1

    psql(
        arguments.url,
        f"DELETE FROM game WHERE handle = '{GAME}';"
        f"DELETE FROM web_session WHERE subject_pseudonym = '{ACCOUNT}';"
        f"DELETE FROM account WHERE pseudonym = '{ACCOUNT}';",
    )
    now = int(time.time())
    psql(
        arguments.url,
        f"""
        INSERT INTO account (id, pseudonym, handle, display_name, date_of_birth, role, state, created_at, account_key)
        SELECT candidate, '{ACCOUNT}', '{HANDLE}', 'Account Lane', '2000-01-01', 'player', 'active', {now},
               ('x' || substr(replace(candidate::text, '-', ''), 1, 15))::bit(60)::bigint
        FROM (SELECT gen_random_uuid() AS candidate) new_account;
        INSERT INTO game (id, account_id, handle, created_at)
        SELECT gen_random_uuid(), id, '{GAME}', {now} FROM account WHERE pseudonym = '{ACCOUNT}';
        """,
    )
    game = psql(arguments.url, f"SELECT game_number FROM game WHERE handle = '{GAME}'")
    agree(bool(game), "a disposable account and one game exist")

    port = free_port(arguments.start_port)
    admin = free_port(port + 120)
    base = f"http://127.0.0.1:{port}"
    host = f"127.0.0.1:{port}"
    origin = subprocess.Popen(
        [str(BINARY), "--config", str(config_path), "serve"],
        cwd=str(SITE),
        env={**environment, "DECAY_SERVER_BIND": f"127.0.0.1:{port}", "DECAY_ADMIN_BIND": f"127.0.0.1:{admin}"},
        stdout=(work / "origin.log").open("wb"),
        stderr=subprocess.STDOUT,
    )
    try:
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            try:
                status, _, _ = call(base, host, "/login")
                if status == 200:
                    break
            except Exception:  # noqa: BLE001 - the loop is the wait
                pass
            time.sleep(0.5)
        else:
            print("account: FAIL (the origin did not answer /login)")
            return 1

        token = session_for(arguments.url, ACCOUNT, now)
        status, _, page = call(base, host, "/settings", token)
        agree(status == 200, f"the settings page answers with a session · {status}")
        agree(HANDLE in page, "the page names the account")
        csrf = csrf_of(page)
        agree(csrf is not None, "the page carries a CSRF token")

        status, headers, body = call(base, host, "/settings/export", token)
        exported = status == 200
        if exported:
            try:
                document = json.loads(body)
                exported = document.get("account", {}).get("handle") == HANDLE or HANDLE in body
            except json.JSONDecodeError:
                exported = False
        agree(exported, f"the export is one JSON document naming the account · {status}")

        # A Discord account has no password credential, so the password page is a dead end and says so by returning to
        # the settings tab. An account with a credential gets the form; this drill's account is Discord-shaped.
        status, headers, security = call(base, host, "/settings/security", token)
        agree(
            status in (302, 303) and headers.get("location", "").endswith("/settings"),
            f"a credential-less account is sent back from the password page · {status} {headers.get('location')}",
        )

        # A wrong confirmation is a refusal, and a refusal must not erase: the account still exists afterwards.
        status, _, _ = call(base, host, "/settings/delete", token, {"csrf_token": csrf or "", "confirm": "not delete"})
        agree(status in (400, 422), f"a wrong erase confirmation is refused · {status}")
        agree(
            psql(arguments.url, f"SELECT count(*) FROM account WHERE pseudonym = '{ACCOUNT}'") == "1",
            "the refusal erased nothing",
        )

        # A POST without the token is refused even with the right word.
        status, _, _ = call(base, host, "/settings/delete", token, {"csrf_token": "", "confirm": "delete"})
        agree(status == 403, f"a POST without the token is refused · {status}")

        status, headers, _ = call(base, host, "/settings/signout-all", token, {"csrf_token": csrf or ""})
        agree(status in (200, 303), f"sign out everywhere is accepted · {status}")
        agree(
            psql(
                arguments.url,
                f"SELECT count(*) FROM web_session WHERE subject_pseudonym = '{ACCOUNT}' AND revoked_at IS NULL",
            )
            == "0",
            "every session for the account is revoked",
        )
        status, headers, _ = call(base, host, "/settings", token)
        agree(
            status in (302, 303) and headers.get("location", "").endswith("/login"),
            f"the revoked session is sent to sign in · {status} {headers.get('location')}",
        )

        # A fresh session, then the erase the product offers.
        second = session_for(arguments.url, ACCOUNT, int(time.time()))
        status, _, page = call(base, host, "/settings", second)
        csrf = csrf_of(page) if status == 200 else None
        status, headers, _ = call(
            base, host, "/settings/delete", second, {"csrf_token": csrf or "", "confirm": "DELETE"}
        )
        agree(status in (200, 303), f"the erase is accepted · {status}")
        agree(
            psql(arguments.url, f"SELECT count(*) FROM account WHERE pseudonym = '{ACCOUNT}'") == "0",
            "the account row is gone",
        )
        agree(
            psql(arguments.url, f"SELECT count(*) FROM web_session WHERE subject_pseudonym = '{ACCOUNT}'") == "0",
            "the account's sessions are gone",
        )
        status, headers, _ = call(base, host, "/settings", second)
        agree(
            status in (302, 303), f"the erased account's session cannot read settings · {status}"
        )
        status, _, _ = call(base, host, f"/games/{game}/{GAME}")
        agree(status == 404, f"the erased account's game page is gone · {status}")
        status, _, _ = call(base, host, "/settings/export", second)
        agree(status in (302, 303), f"the erased account's export is refused · {status}")

        status, _, page = call(base, host, "/login")
        agree(status == 200 and "Discord" in page, "the public sign-in page still answers")
    finally:
        stop(origin)
        psql(
            arguments.url,
            f"DELETE FROM game WHERE handle = '{GAME}';"
            f"DELETE FROM web_session WHERE subject_pseudonym = '{ACCOUNT}';"
            f"DELETE FROM account WHERE pseudonym = '{ACCOUNT}';",
        )

    if disagreements:
        print(f"account: FAIL ({disagreements} disagreement(s))")
        return 1
    print("account: PASS (0 disagreement(s))")
    return 0


if __name__ == "__main__":
    sys.exit(main())
