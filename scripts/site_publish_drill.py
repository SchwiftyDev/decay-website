#!/usr/bin/env python3
"""I6's second half: a change to the product reaches the edge without a person, inside the promised minute.

The site publishes its pages from a loop beside the origin (`site_publish::run`). This drill changes one row that a
public page names — the owner's display name, which the game page prints — and waits for the public page to show it,
then restores the row and waits for the page to stop showing it. It measures the seconds each direction took, so a
"within sixty seconds" claim is a number rather than a hope.

It changes production data, so it restores the exact value in a `finally` even when a probe fails. The row it touches
is a display name, not an identity: no address, ticket, session or head moves.

    python website/scripts/site_publish_drill.py
    python website/scripts/site_publish_drill.py --game 1 --timeout 240
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

SITE = Path(__file__).resolve().parents[1]
ROOT = SITE.parent
PSQL = ROOT / "data" / "pgsql" / "bin" / "psql.exe"
URL = "postgres://decay@127.0.0.1:55434/decay_test"
MARKER = "Decay Render Drill"
HEADERS = {"user-agent": "Mozilla/5.0 (decay site publish drill)", "cache-control": "no-cache"}

failures = 0


def agree(condition: bool, sentence: str) -> None:
    global failures
    if condition:
        print(f"ok   {sentence}")
    else:
        failures += 1
        print(f"FAIL {sentence}")


def psql(statement: str) -> str:
    result = subprocess.run(
        [str(PSQL), "--no-psqlrc", "-At", "-v", "ON_ERROR_STOP=1", "--command", statement, URL],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    if result.returncode != 0:
        raise SystemExit(f"site-publish drill: psql refused: {result.stderr.strip()[:400]}")
    return result.stdout.strip()


def owner(game: int) -> tuple[str, str]:
    row = psql(
        "SELECT g.account_id || '|' || coalesce(a.display_name, '') "
        f"FROM game g JOIN account a ON a.id = g.account_id WHERE g.game_number = {game}"
    )
    if not row:
        raise SystemExit(f"site-publish drill: game {game} has no owner")
    account, display = row.split("|", 1)
    return account, display


def page(path: str) -> str:
    request = urllib.request.Request(f"https://d8.ie{path}", headers=HEADERS)
    try:
        with urllib.request.urlopen(request, timeout=20) as response:
            return response.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as error:
        return error.read().decode("utf-8", "replace")
    except Exception as error:  # noqa: BLE001 - the failure is the answer
        print(f"note the page could not be read: {error}")
        return ""


def wait_for(path: str, present: bool, timeout: float) -> float | None:
    started = time.monotonic()
    while time.monotonic() - started < timeout:
        body = page(path)
        if (MARKER in body) == present:
            return time.monotonic() - started
        time.sleep(3)
    return None


def quote(value: str) -> str:
    return "'" + value.replace("'", "''") + "'"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--game", type=int, default=1)
    parser.add_argument("--timeout", type=float, default=240.0)
    arguments = parser.parse_args()

    if not PSQL.is_file():
        print(f"site-publish: FAIL ({PSQL} is missing)")
        return 1
    account, original = owner(arguments.game)
    handle = psql(f"SELECT handle FROM game WHERE game_number = {arguments.game}")
    path = f"/games/{arguments.game}/{handle}/"
    print(f"game {arguments.game} · {path} · owner display name {original!r}")

    try:
        psql(f"UPDATE account SET display_name = {quote(MARKER)} WHERE id = {quote(account)}")
        appeared = wait_for(path, True, arguments.timeout)
        agree(appeared is not None, f"the change reached {path} in {appeared if appeared is None else f'{appeared:.0f}s'}")
    finally:
        psql(f"UPDATE account SET display_name = {quote(original)} WHERE id = {quote(account)}")

    left = wait_for(path, False, arguments.timeout)
    agree(left is not None, f"the restore left the page in {left if left is None else f'{left:.0f}s'}")

    if failures:
        print(f"site-publish: FAIL ({failures} disagreement(s))")
        return 1
    print("site-publish: PASS (0 disagreement(s))")
    return 0


if __name__ == "__main__":
    sys.exit(main())
