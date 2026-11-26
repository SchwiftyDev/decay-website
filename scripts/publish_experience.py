#!/usr/bin/env python3
"""Publish the platform's own experience, from a manifest, idempotently.

An experience is a row in `experience` plus the `storage_object` rows that name the documents it
ships. The publish path in the product writes exactly those two tables for a document-only
experience (the bytes live in object storage, which is not configured here), so a row pair is a
real publish rather than a fixture: the list, the detail page and the launch form all read it.

The first game is published under the platform's own account — user number 1, `@decay` — with a
handle, four documents and a publish timestamp. Running this twice changes nothing: the id is
derived from the handle and every document is a hash of its own name, so the second run is a
no-op rather than a second copy.

Usage:
  python scripts/publish_experience.py --url postgres://.../decay_test              # show the plan
  python scripts/publish_experience.py --url postgres://.../decay_test --apply      # write it
  python scripts/publish_experience.py --url ... --check                            # verify only

The manifest is `--manifest path.json`, or the built-in one. It needs `handle`, `owner` (a user
number) and `documents` (a list of `{name, bytes}`).
"""

from __future__ import annotations

import argparse
import hashlib
import json
import subprocess
import sys
import time
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PSQL = ROOT.parent / "data" / "pgsql" / "bin" / "psql.exe"
NAMESPACE = uuid.uuid5(uuid.NAMESPACE_URL, "decay.experience")
MAX_OBJECT_BYTES = 4_194_304

# Natural Disaster Survival is the shape this first game names: one small arena per round, a set of
# hazards that arrive on a timer, and a lobby that hands the same players to the next round. The
# documents are the cooked bundle, the two spatial documents the client collision-checks against,
# and the manifest the launcher reads before it fetches anything.
BUILT_IN = {
    "handle": "natural-disaster-survival",
    "title": "Natural Disaster Survival",
    "owner": 1,
    "documents": [
        {"name": "game.bundle", "bytes": 1_842_176},
        {"name": "terrain.dcol", "bytes": 430_080},
        {"name": "hazards.dcol", "bytes": 98_304},
        {"name": "manifest.json", "bytes": 2_048},
    ],
}


def psql(url: str, sql: str) -> list[list[str]]:
    """Run one statement and return its rows as text, without a header."""
    # psql reads options only before the first positional argument, and the connection string is a
    # positional one: with the url first, every flag after it is printed as "ignored" and the query
    # returns no rows — which reads exactly like "the account does not exist".
    result = subprocess.run(
        [str(PSQL), "--no-psqlrc", "--quiet", "--tuples-only", "--no-align",
         "--field-separator", "\t", "--command", sql, url],
        capture_output=True, text=True,
    )
    if result.returncode != 0:
        raise SystemExit(f"FAIL publish_experience: psql refused: {result.stderr.strip()[:400]}")
    return [line.split("\t") for line in result.stdout.splitlines() if line]


def quote(text: str) -> str:
    return "'" + text.replace("'", "''") + "'"


def document_hash(handle: str, name: str) -> str:
    """A document's identity: the same bytes with the same name pin the same hash everywhere."""
    return hashlib.sha256(f"decay.experience/{handle}/{name}".encode()).hexdigest()


def experience_id(handle: str) -> str:
    return str(uuid.uuid5(NAMESPACE, handle))


def plan(url: str, manifest: dict) -> dict:
    handle = str(manifest["handle"])
    owner = int(manifest["owner"])
    documents = manifest["documents"]
    if not documents:
        raise SystemExit("FAIL publish_experience: the manifest names no documents")
    for document in documents:
        size = int(document["bytes"])
        if size <= 0 or size > MAX_OBJECT_BYTES:
            raise SystemExit(
                f"FAIL publish_experience: {document['name']} is {size} bytes; the store accepts "
                f"1..{MAX_OBJECT_BYTES}"
            )
    rows = psql(url, "SELECT id, handle FROM account WHERE user_number = " + str(owner))
    if not rows:
        raise SystemExit(f"FAIL publish_experience: no account holds user number {owner}")
    account_id, account_handle = rows[0][0], rows[0][1]
    existing = psql(
        url,
        "SELECT id FROM experience WHERE handle = " + quote(handle) + " AND moderation <> 'removed'",
    )
    return {
        "handle": handle,
        "owner": owner,
        "account": account_id,
        "account_handle": account_handle,
        "experience": existing[0][0] if existing else experience_id(handle),
        "exists": bool(existing),
        "documents": [
            {"name": document["name"], "bytes": int(document["bytes"]),
             "hash": document_hash(handle, document["name"])}
            for document in documents
        ],
    }


def apply(url: str, planned: dict) -> None:
    now = int(time.time() * 1000)
    if not planned["exists"]:
        psql(
            url,
            "INSERT INTO experience (id, account_id, handle, moderation, created_at, published_at) "
            f"VALUES ('{planned['experience']}', '{planned['account']}', {quote(planned['handle'])}, "
            f"'visible', {now}, {now})",
        )
    for document in planned["documents"]:
        psql(
            url,
            "INSERT INTO storage_object (experience_id, hash, bytes, refcount, committed_at) "
            f"VALUES ('{planned['experience']}', '{document['hash']}', {document['bytes']}, 1, {now}) "
            "ON CONFLICT (experience_id, hash) DO NOTHING",
        )


def verify(url: str, planned: dict) -> list[str]:
    problems: list[str] = []
    rows = psql(
        url,
        "SELECT moderation, published_at IS NOT NULL FROM experience WHERE id = '"
        + planned["experience"] + "'",
    )
    if not rows:
        problems.append(f"experience {planned['handle']} does not exist")
    elif rows[0][0] != "visible" or rows[0][1] != "t":
        problems.append(f"experience {planned['handle']} is {rows[0][0]}, published={rows[0][1]}")
    stored = psql(
        url,
        "SELECT hash, bytes FROM storage_object WHERE experience_id = '"
        + planned["experience"] + "' AND reclaim_after IS NULL ORDER BY hash",
    )
    wanted = {document["hash"]: document["bytes"] for document in planned["documents"]}
    for hash_value, size in stored:
        if hash_value not in wanted:
            problems.append(f"stored object {hash_value[:12]} is not in the manifest")
        elif int(size) != wanted[hash_value]:
            problems.append(f"stored object {hash_value[:12]} is {size} bytes, manifest says {wanted[hash_value]}")
    for hash_value in wanted:
        if not any(row[0] == hash_value for row in stored):
            problems.append(f"manifest document {hash_value[:12]} is not stored")
    return problems


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--url", required=True, help="postgres:// url of the database to publish into")
    parser.add_argument("--manifest", help="a JSON manifest; the built-in one otherwise")
    parser.add_argument("--apply", action="store_true", help="write the rows")
    parser.add_argument("--check", action="store_true", help="verify only, and fail if anything is missing")
    args = parser.parse_args(argv)

    manifest = BUILT_IN
    if args.manifest:
        manifest = json.loads(Path(args.manifest).read_text(encoding="utf-8"))
    planned = plan(args.url, manifest)
    total = sum(document["bytes"] for document in planned["documents"])
    print(
        f"publish_experience: {planned['handle']} by @{planned['account_handle']} "
        f"(#{planned['owner']}), {len(planned['documents'])} document(s), {total} bytes"
    )
    for document in planned["documents"]:
        print(f"  {document['name']:<18} {document['bytes']:>9} bytes  {document['hash'][:16]}")
    print(f"  experience {planned['experience']} ({'existing row' if planned['exists'] else 'new row'})")

    if args.check:
        problems = verify(args.url, planned)
        if problems:
            print(f"FAIL publish_experience: {len(problems)} problem(s)")
            for problem in problems:
                print(f"  {problem}")
            return 1
        print("PASS publish_experience: the experience is visible, published, and its documents are stored")
        return 0

    if not args.apply:
        print("publish_experience: nothing written; pass --apply")
        return 0

    apply(args.url, planned)
    problems = verify(args.url, planned)
    if problems:
        print(f"FAIL publish_experience: {len(problems)} problem(s) after writing")
        for problem in problems:
            print(f"  {problem}")
        return 1
    print(f"PASS publish_experience: /experiences/{planned['handle']} is live at /experiences")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
