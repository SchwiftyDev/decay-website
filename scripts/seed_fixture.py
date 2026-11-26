#!/usr/bin/env python3
"""F12 fixtures: the data a surface's states need, on a scratch database.

Row 11's register says 413 surface states are pending because the fixtures do not exist.
This is the first half of what they need: a deterministic account with zero, one or twelve
friends, follows and experiences, plus the session cookie that renders it.

What it refuses, and why that is the important part:

- it writes only to a database whose name contains `fixture`, unless `--force` says
  otherwise. The machine's cluster holds real accounts; a seeder pointed at `decay_test` by
  a typo would add twelve fake friends to it. The check is on the database name, which is
  the one thing a wrong `--url` cannot fake.
- `--clean` removes exactly the rows it made, by the `fixture` handle prefix.

The three states are the ones §13 names for the home and friends surfaces: `empty`,
`one` (one friend, one follow, one experience) and `full` (twelve of each).

    python scripts/seed_fixture.py --url postgres://decay@127.0.0.1:55434/decay_fixture_states --state one
    python scripts/seed_fixture.py --url ... --clean

It prints one JSON object: the subject's handle and pseudonym, the session cookie, and the
ids it created. Nothing else goes to stdout, so a caller can pipe it.
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import re
import secrets
import subprocess
import sys
import time
import uuid
from pathlib import Path
from urllib.parse import urlsplit

REPO = Path(__file__).resolve().parents[2]
PSQL = REPO / "data" / "pgsql" / "bin" / "psql.exe"

COUNTS = {"empty": 0, "one": 1, "full": 12}
PREFIX = "fixture"
# Every id, handle and token is derived from this namespace and the state name, so a re-seed
# produces the *same* rows. Visual baselines of signed-in pages are only comparable if the
# fixture's identity does not move underneath them.
NS = uuid.UUID("6f1d4c62-9c2b-5a0e-8b7a-2d3f4e5a6b7c")
NUMBERS = {"empty": 900000, "one": 900100, "full": 900200}


def det(*parts: object) -> uuid.UUID:
    return uuid.uuid5(NS, ":".join(str(part) for part in parts))


def psql(url: str, statement: str) -> str:
    result = subprocess.run(
        [str(PSQL), "-d", url, "-At", "-v", "ON_ERROR_STOP=1", "-c", statement],
        capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    if result.returncode != 0:
        raise SystemExit((result.stderr or result.stdout).strip()[:500])
    return result.stdout.strip()


def quote(text: str) -> str:
    return "'" + text.replace("'", "''") + "'"


# The data clock is fixed so a page that says "joined …" renders the same words on every seed;
# the session clock stays real, because an expired session is a broken fixture.
DATA_EPOCH = 1767225600  # 2026-01-01T00:00:00Z


def make_account(url: str, state: str, role: str, index: int, number: int, now: int, created: int) -> dict[str, str]:
    account = str(det(state, role, index, "account"))
    # Handles are alphanumeric only and bounded in length (`account_handle_check`); underscores in
    # a handle failed the insert rather than the format being a preference.
    handle = f"{PREFIX}{state}{role}{index}{str(det(state, role, index, 'handle'))[:6]}"
    pseudonym = f"{PREFIX}_{str(det(state, role, index, 'pseudonym')).replace('-', '')[:16]}"
    # The token's shape is the product's, not ours: `SessionToken::parse` accepts a 32-byte
    # base64url string, so a 64-character hex digest is refused and the session reads as absent.
    token = base64.urlsafe_b64encode(
        hashlib.sha256(f"cookie:{state}:{role}:{index}".encode()).digest()
    ).rstrip(b"=").decode()
    digest = hashlib.sha256(token.encode()).hexdigest()
    key = int(hashlib.sha256(f"key:{state}:{role}:{index}".encode()).hexdigest()[:15], 16) or 1
    # `date_of_birth` is not decoration: an account without one is held at `/welcome`, so a
    # fixture that omits it renders the gate rather than the surface. `provision_drill.py`
    # gets away with omitting it because the drill's first step is to fill it in.
    psql(
        url,
        "INSERT INTO account (id, pseudonym, handle, role, state, created_at, user_number, account_key, "
        "display_name, date_of_birth) "
        f"VALUES ('{account}', {quote(pseudonym)}, {quote(handle)}, 'player', 'active', {created}, "
        f"{number}, {key}, 'Fixture', '1990-01-01') ON CONFLICT (id) DO NOTHING",
    )
    # `user_number` is derived too, so the profile URL a capture or a screenshot records does not
    # change between seeds. The band is high enough to leave real accounts alone.
    psql(url, f"UPDATE account SET user_number = {number} WHERE id = '{account}' AND user_number <> {number}")
    psql(
        url,
        "INSERT INTO web_session (session_hash, subject_pseudonym, auth_level, amr, issued_at, expires_at) "
        f"VALUES (decode('{digest}', 'hex'), {quote(pseudonym)}, 'recently_authenticated', "
        f"ARRAY['fixture'], {now}, {now + 3600}) "
        # Every column, not just the expiry. `session_hash` is a function of the token, which is a
        # function of the state, so the conflict row is this seed's own session — and when the
        # pseudonym derivation changed, updating only the expiry left the session pointing at a
        # pseudonym no account had. The product has no foreign key here, so nothing complained: the
         # page just answered 303 as if nobody were signed in.
        # `revoked_at` as well: a session row outlives the account (there is no foreign key), so a
        # row left revoked by an earlier sign-out kept its revocation while the conflict update only
        # moved the expiry, and every page answered 303 as if nobody were signed in. Measured:
        # `revoked_at = 1795663444` on a session issued minutes later.
        "ON CONFLICT (session_hash) DO UPDATE SET expires_at = EXCLUDED.expires_at, "
        "subject_pseudonym = EXCLUDED.subject_pseudonym, issued_at = EXCLUDED.issued_at, "
        "revoked_at = NULL",
    )
    return {"account": account, "handle": handle, "pseudonym": pseudonym, "cookie": token}


def seed(url: str, state: str) -> dict[str, object]:
    now = int(time.time())
    count = COUNTS[state]
    base = NUMBERS[state]
    # Reset this state's rows first: the ids are deterministic, so re-seeding the same state is
    # meant to reproduce it, not to stack a second copy beside the first.
    # Versions before assets, assets before accounts. The other order leaves the asset behind on
    # its owner's foreign key, so the account delete fails, the old rows survive and a re-seed dies
    # on `account_user_number_key` — which is exactly how a second `full` seed used to fail.
    psql(url, "DELETE FROM asset_version WHERE asset_id IN (SELECT id FROM asset WHERE account_id IN "
              f"(SELECT id FROM account WHERE handle LIKE '{PREFIX}{state}%'))")
    psql(url, "DELETE FROM asset WHERE account_id IN (SELECT id FROM account WHERE handle LIKE "
              f"'{PREFIX}{state}%')")
    psql(url, f"DELETE FROM account WHERE handle LIKE '{PREFIX}{state}%'")
    created = DATA_EPOCH + COUNTS[state]
    # One counter for every account this state creates. Per-category formulas (friends at 10+10i,
    # askers at 60+10i) silently overlapped once the friend count reached six, and the state could
    # not seed itself. A counter cannot hand out the same number twice.
    next_number = base + 10
    subject = make_account(url, state, "s", 0, base + 1, now, created)
    # One asset, owned by the subject, with a version. `/catalog/{id}` reads the `asset` table and
    # nothing else — the five first-party garments in `cli.rs` are not rows — so without this the
    # page is a 404 in every state and there is nothing to capture. The hash is derived rather than
    # random so a recapture compares equal.
    asset = str(det(state, "asset"))
    content_hash = hashlib.sha256(f"fixture-asset:{state}".encode()).hexdigest()
    # `asset.kind` is a foreign key into `asset_kind`, and a migrated database has none: the real
    # kinds arrive with the catalogue. Inserting the asset without this fails on the constraint,
    # which is how this seeder came to return an error instead of a fixture.
    psql(
        url,
        "INSERT INTO asset_kind (kind, capabilities, manifest_schema, validation_profile, runtime_policy, "
        f"created_at) VALUES ('model', ARRAY['wearable'], 'manifest/v1', 'default', 'runtime/v1', {created}) "
        "ON CONFLICT (kind) DO NOTHING",
    )
    psql(
        url,
        "INSERT INTO asset (id, account_id, slug, title, kind, moderation, custody, price_debucks, "
        "license, current_version, created_at, updated_at) "
        f"VALUES ('{asset}', '{subject['account']}', {quote('fixture-asset-' + state)}, "
        f"'Fixture Asset', 'model', 'visible', 'creator', NULL, 'personal', 1, {created}, {created})",
    )
    # The version's hash is a foreign key into `content_object`, which models the content-addressed
    # store: a hash with no object is a version pointing at bytes that were never committed.
    psql(
        url,
        "INSERT INTO content_object (hash, bytes, refcount, committed_at) "
        f"VALUES ('{content_hash}', 4096, 1, {created}) ON CONFLICT (hash) DO NOTHING",
    )
    psql(
        url,
        "INSERT INTO asset_version (asset_id, version, content_hash, bytes, manifest, created_at) "
        f"VALUES ('{asset}', 1, '{content_hash}', 4096, '{{}}', {created})",
    )
    friends: list[dict[str, str]] = []
    pending = 0
    # The subject's own experience, outside the friend loop. Inside it, a zero-friend account had
    # none, so `/experiences/{handle}` — the page a `one`-shaped fixture is addressed by — was a 404
    # in the `empty` state and the capture had nothing to request.
    psql(
        url,
        "INSERT INTO experience (id, account_id, handle, moderation, created_at, published_at) "
        f"VALUES ('{det(state, 'own-experience')}', '{subject['account']}', "
        f"{quote('fixture-own-' + state)}, 'visible', {created}, {created})",
    )
    for index in range(count):
        friend = make_account(url, state, "f", index, next_number, now + index, created + index)
        next_number += 10
        friends.append(friend)
        psql(
            url,
            "INSERT INTO friendship (requester, addressee, state, created_at, updated_at) "
            f"VALUES ('{subject['account']}', '{friend['account']}', 'accepted', {created}, {created})",
        )
        psql(
            url,
            "INSERT INTO follow (follower, followed, created_at) "
            f"VALUES ('{subject['account']}', '{friend['account']}', {created})",
        )
        psql(
            url,
            "INSERT INTO experience (id, account_id, handle, moderation, created_at, published_at) "
            f"VALUES ('{det(state, 'exp', index)}', '{friend['account']}', "
            f"{quote('fixture-exp-' + state + '-' + str(index))}, 'visible', {created}, {created})",
        )
        # And an incoming request, unaccepted, so `/friends/requests` has something to show.
        asker = make_account(url, state, "p", index, next_number, now + 100 + index, created + 100 + index)
        next_number += 10
        psql(
            url,
            "INSERT INTO friendship (requester, addressee, state, created_at, updated_at) "
            f"VALUES ('{asker['account']}', '{subject['account']}', 'pending', {created}, {created})",
        )
        pending += 1
    return {
        "state": state,
        "handle": subject["handle"],
        # Needed by anything that addresses the subject by URL: `/users/{id}/{username}` wants the
        # number, and the register's refresh substitutes it for whatever the last capture used.
        "number": psql(url, f"SELECT user_number FROM account WHERE id = '{subject['account']}'"),
        "pseudonym": subject["pseudonym"],
        "cookie": subject["cookie"],
        "account": subject["account"],
        "friends": len(friends),
        "pending": pending,
        # One, not `count`: the subject's experience is created once, outside the friend loop, so the
        # `empty` state still has a page to address at `/experiences/{handle}`.
        "own_experiences": 1,
        "asset": asset,
        "asset_hash": content_hash,
        # The experience a creator dashboard is addressed by: `/creators/{handle}/analytics` resolves
        # the handle through the `experience` row, not the account, so an account handle is a 404.
        "experience": psql(
            url,
            "SELECT handle FROM experience WHERE account_id = "
            f"'{subject['account']}' ORDER BY created_at DESC LIMIT 1",
        ),
    }


def clean(url: str) -> dict[str, object]:
    # Accounts cascade to friendship, follow, experience and web_session, so deleting the
    # rows by prefix is enough; the count is reported so a caller can see it happened.
    # Assets are owned by the fixture account but the FK is not declared with a cascade, so they
    # are removed by owner first; the version rows go with them.
    psql(url, "DELETE FROM asset_version WHERE asset_id IN (SELECT id FROM asset WHERE account_id IN "
              f"(SELECT id FROM account WHERE handle LIKE '{PREFIX}%'))")
    psql(url, "DELETE FROM asset WHERE account_id IN (SELECT id FROM account WHERE handle LIKE "
              f"'{PREFIX}%')")
    removed = psql(url, f"WITH gone AS (DELETE FROM account WHERE handle LIKE '{PREFIX}%' RETURNING 1) "
                        "SELECT count(*) FROM gone")
    return {"removed_accounts": int(removed or "0")}


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--url", required=True)
    parser.add_argument("--state", choices=sorted(COUNTS), default="one")
    parser.add_argument("--clean", action="store_true")
    parser.add_argument("--force", action="store_true", help="allow a database whose name does not say fixture")
    args = parser.parse_args()

    # The database name is the path, not the first thing after the scheme: a regex on the raw
    # string reads `decay@127.0.0.1:55434` as the name, which is how this guard passed a url it
    # should have questioned.
    database = urlsplit(args.url).path.lstrip("/").split("?")[0]
    if "fixture" not in database and not args.force:
        print(
            f"FAIL seed_fixture: {database!r} is not a fixture database; a seeder pointed at a real one adds fake "
            "friends to it. Pass --force only when that is what you mean.",
            file=sys.stderr,
        )
        return 2

    if args.clean:
        print(json.dumps(clean(args.url)))
        return 0

    print(json.dumps(seed(args.url, args.state)))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
