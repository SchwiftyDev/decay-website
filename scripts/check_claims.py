#!/usr/bin/env python3
"""Check `plans/evidence/claims.tsv` against the logs it names.

The programme's rule is that no claim is a claim without a log. This is the program that makes the rule true
instead of aspirational: it reads the table, and for every row that says `MEASURED` it insists the log exists,
carries a header, and was taken at the revision this checkout is at.

What it deliberately does not do:

- **It does not fail on `UNMEASURED`.** An unfinished phase is a fact the table should be able to state while the
  gate stays green; the count is printed instead. The phase ledger in `plans/I.md` is what fails a phase.
- **It does not read the log's body.** The assertion under test is the lane's, not this script's; this script only
  proves a log exists for the claim and belongs to this tree.
- **It does not trust a missing repository.** If `website/` or `decay/` cannot be resolved to a commit, a row that
  names that tree is an error rather than a pass, because "the revision could not be checked" is how a stale log
  becomes evidence.

Exit status: 0 when the table is consistent, 1 when it is not. `--quiet` prints only failures and the summary.
"""

from __future__ import annotations

import argparse
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
TABLE = ROOT / "plans" / "evidence" / "claims.tsv"
TREES = ("website", "decay")

STATES = ("MEASURED", "BUILT", "UNMEASURED", "REFUTED")
COLUMNS = ("claim", "phase", "instrument", "log", "state")
HEADER_LINES = 12


def head_of(tree: str) -> str | None:
    try:
        result = subprocess.run(
            ["git", "-C", str(ROOT / tree), "rev-parse", "--short", "HEAD"],
            capture_output=True,
            text=True,
            check=False,
        )
    except OSError:
        return None
    if result.returncode != 0:
        return None
    return result.stdout.strip() or None


def parse_header(path: pathlib.Path) -> dict[str, str]:
    """The `key: value` lines above `--- output ---`, first occurrence wins."""
    header: dict[str, str] = {}
    for index, line in enumerate(path.read_text(encoding="utf-8", errors="replace").splitlines()):
        if index >= HEADER_LINES or line.strip() == "--- output ---":
            break
        key, separator, value = line.partition(":")
        if separator:
            header.setdefault(key.strip(), value.strip())
    return header


def parse_revision(text: str) -> dict[str, str]:
    """`website@aaeea2a decay@d8fa73f dirty` → {"website": "aaeea2a", "decay": "d8fa73f"}."""
    found: dict[str, str] = {}
    for word in text.split():
        if word == "dirty":
            found["dirty"] = "1"
            continue
        tree, separator, sha = word.partition("@")
        if separator and tree in TREES:
            found[tree] = sha
    return found


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--quiet", action="store_true", help="print only failures and the summary")
    arguments = parser.parse_args()

    if not TABLE.is_file():
        print(f"claims: {TABLE} is missing", file=sys.stderr)
        return 1

    heads = {tree: head_of(tree) for tree in TREES}
    failures: list[str] = []
    counts = dict.fromkeys(STATES, 0)
    rows = 0
    seen: set[str] = set()

    for number, line in enumerate(TABLE.read_text(encoding="utf-8").splitlines(), start=1):
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        fields = line.split("\t")
        if len(fields) != len(COLUMNS):
            failures.append(f"line {number}: {len(fields)} columns, expected {len(COLUMNS)}")
            continue
        claim, phase, instrument, log, state = (field.strip() for field in fields)
        rows += 1
        if claim in seen:
            failures.append(f"{claim}: named twice")
            continue
        seen.add(claim)
        if state not in STATES:
            failures.append(f"{claim}: unknown state {state!r}")
            continue
        counts[state] += 1
        if not instrument or instrument in {"-", "none"}:
            failures.append(f"{claim}: no instrument")
        if state != "MEASURED":
            continue
        path = ROOT / log
        if not log or not path.is_file():
            failures.append(f"{claim}: MEASURED but {log or 'no log'} does not exist")
            continue
        header = parse_header(path)
        if "phase" not in header:
            failures.append(f"{claim}: {log} has no `phase:` header")
            continue
        if header["phase"] != phase:
            failures.append(f"{claim}: {log} says phase {header['phase']}, the row says {phase}")
            continue
        revision = header.get("revision", "")
        if not revision:
            failures.append(f"{claim}: {log} has no `revision:` header")
            continue
        recorded = parse_revision(revision)
        for tree, sha in recorded.items():
            if tree == "dirty":
                continue
            current = heads.get(tree)
            if current is None:
                failures.append(f"{claim}: {tree} has no commit to compare against")
                continue
            if sha != current:
                failures.append(
                    f"{claim}: {log} is stale — {tree}@{sha}, the checkout is {tree}@{current}"
                )

    for failure in failures:
        print(f"claims: FAIL {failure}", file=sys.stderr)
    if not arguments.quiet:
        for state in STATES:
            print(f"  {state:<10} {counts[state]}")
    unmeasured = counts["UNMEASURED"]
    if failures:
        print(f"claims: {rows} rows, {len(failures)} error(s)", file=sys.stderr)
        return 1
    print(f"claims: {rows} rows, {unmeasured} unmeasured")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
