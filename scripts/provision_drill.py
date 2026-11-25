"""Provision a throwaway signed-in account on a Decay database, and the session cookie for it.

Signup on d8.ie is Discord-only, so no script can create an account through the site; this writes the two rows the
Discord callback writes - an `account` row and a `web_session` row whose hash is sha256 of the token the cookie
carries - so the signed-in pages can be drilled. The session is `recently_authenticated`, which is what the danger
zone's erasure requires; an `authenticated` session is redirected to sign in again there instead.

Every row it creates is named `drill*` and `--clean` removes them:

    python scripts/provision_drill.py            # {"handle": ..., "cookie": ..., "pseudonym": ...}
    python scripts/provision_drill.py --clean    # delete every drill account and its sessions
"""

import hashlib
import json
import secrets
import subprocess
import sys
import time
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PSQL = ROOT.parent / "data" / "pgsql" / "bin" / "psql.exe"
CONFIG = ROOT.parent / "data" / "config" / "production.toml"


def dsn():
    for line in CONFIG.read_text(encoding="utf-8").splitlines():
        if line.startswith("url"):
            return line.split('"')[1]
    raise SystemExit("production.toml has no database url")


def sql(statement):
    result = subprocess.run(
        [str(PSQL), "-d", dsn(), "-At", "-v", "ON_ERROR_STOP=1", "-c", statement],
        capture_output=True,
        text=True,
    )
    if result.returncode != 0:
        raise SystemExit(result.stderr.strip() or "psql failed")
    return result.stdout.strip()


def main():
    if "--clean" in sys.argv:
        print(sql("DELETE FROM web_session WHERE subject_pseudonym LIKE 'drill%'"))
        print(sql("DELETE FROM account WHERE handle LIKE 'drill%'"))
        return 0

    # The session clock is Unix seconds, and a pseudonym may only carry ASCII letters, digits, `_` and `-`: a colon
    # here makes every page answer 503 with "stored pseudonym invalid" instead of signing the viewer in.
    now = int(time.time())
    handle = "drill" + secrets.token_hex(3)
    pseudonym = "drill_" + secrets.token_hex(8)
    token = secrets.token_urlsafe(32)
    account = str(uuid.uuid4())
    key = secrets.randbits(62) + 1
    digest = hashlib.sha256(token.encode()).hexdigest()
    sql(
        "INSERT INTO account (id, pseudonym, handle, role, state, created_at, user_number, "
        f"account_key, display_name) VALUES ('{account}', '{pseudonym}', '{handle}', 'player', "
        f"'active', {now}, nextval('account_user_number_seq'), {key}, 'Drill')"
    )
    sql(
        "INSERT INTO web_session (session_hash, subject_pseudonym, auth_level, amr, issued_at, expires_at) "
        f"VALUES (decode('{digest}', 'hex'), '{pseudonym}', 'recently_authenticated', ARRAY['drill'], "
        f"{now}, {now + 3600})"
    )
    print(json.dumps({"handle": handle, "cookie": token, "pseudonym": pseudonym}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
