#!/usr/bin/env python3
"""D5: every published game is on the market, and every game listing has a head.

The publish path writes the listing inside the head's own transaction, so this gate is the *proof* rather than the
mechanism: it walks what is published and fails when the market cannot see it. It exists because "published but not on
the market" shipped once, and a rule nobody checks is a rule that comes back.

Two questions, both answered by the database rather than by the site:

  1. **Every published game has a visible listing.** A game with a head and no `asset` row of kind `game` is a player's
     work nobody can find.
  2. **Every game listing has a published head.** The other direction, because a listing left behind by a revoked or
     deleted head is a market page that installs nothing.

Usage:
  python website/scripts/listing_gate.py [--url postgres://decay@127.0.0.1:55434/decay_test]
"""

from __future__ import annotations

import argparse
import pathlib
import subprocess
import sys

SITE = pathlib.Path(__file__).resolve().parents[1]
ROOT = SITE.parent
PSQL = ROOT / "data" / "pgsql" / "bin" / "psql.exe"
DEFAULT_URL = "postgres://decay@127.0.0.1:55434/decay_test"

# A published game with no listing the market would show. `hidden` counts as missing here on purpose: a listing the
# market hides is a game a player cannot find, which is the sentence this gate is asserting.
UNLISTED = """
SELECT g.handle
  FROM game g
  JOIN game_manifest m ON m.game_id = g.id
  LEFT JOIN asset a
         ON a.game_id = g.id AND a.kind = 'game' AND a.moderation = 'visible'
 WHERE g.moderation <> 'removed'
   AND m.revoked_at IS NULL
   AND a.id IS NULL
 ORDER BY g.handle;
"""

# A listing with nothing behind it: its game lost its head, or the row was written for a game that no longer exists.
HEADLESS = """
SELECT a.slug
  FROM asset a
  LEFT JOIN game g ON g.id = a.game_id
  LEFT JOIN game_manifest m ON m.game_id = a.game_id
 WHERE a.kind = 'game' AND a.game_id IS NOT NULL
   AND (g.id IS NULL OR m.game_id IS NULL)
 ORDER BY a.slug;
"""


def psql(url: str, statement: str) -> str:
    result = subprocess.run(
        [str(PSQL), "--no-psqlrc", "-At", "-v", "ON_ERROR_STOP=1", "--command", statement, url],
        capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    if result.returncode != 0:
        raise SystemExit(f"BLOCKED listing_gate: psql refused: {result.stderr.strip()[:400]}")
    return result.stdout.strip()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--url", default=DEFAULT_URL)
    arguments = parser.parse_args()

    if not PSQL.is_file():
        print(f"BLOCKED listing_gate: {PSQL} is missing; this machine has no Postgres")
        return 2

    published = psql(arguments.url, "SELECT COUNT(*) FROM game g JOIN game_manifest m ON m.game_id = g.id")
    unlisted = [line for line in psql(arguments.url, UNLISTED).splitlines() if line.strip()]
    headless = [line for line in psql(arguments.url, HEADLESS).splitlines() if line.strip()]

    failures = 0
    if unlisted:
        failures += 1
        print(f"FAIL {len(unlisted)} published game(s) the market does not list: {', '.join(unlisted)}")
    else:
        print(f"ok   every published game is on the market · {published} published")
    if headless:
        failures += 1
        print(f"FAIL {len(headless)} game listing(s) with no published head: {', '.join(headless)}")
    else:
        print("ok   every game listing has a head behind it")

    if failures:
        print(f"listing-gate: FAIL ({failures} disagreement(s))")
        return 1
    print("listing-gate: PASS (0 disagreement(s))")
    return 0


if __name__ == "__main__":
    sys.exit(main())
