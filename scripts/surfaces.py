#!/usr/bin/env python3
"""F15 rows 13 and 22: every mounted surface belongs to a family, and every family is owned.

The defect this exists for already shipped once: `/home` was served as a fabricated
snapshot for weeks because the page contracts kept their own list of routes, that list
never mentioned the page, and every gate passed while the live home invented forty games.
The lesson is not "write a better list" - it is that the inventory must be read from the
place that mounts the routes.

So the declared inventory is `PublicSurface::ALL` and `AdminSurface::ALL` in
`crates/decay-web/src/routes/surfaces.rs`, parsed from the `path()` arms. The static pages
(`PAGES` in `pages.rs`) are added as a second listener, because a person visiting
`/about` reaches Pages, not the origin. `docs/gates/routes.tsv` then has one row per
surface, and the check joins **both** ways:

- a surface with no row is unclassified and fails;
- a row naming a surface that no longer exists fails, so a rename cannot leave a stale row
  behind that quietly keeps passing;
- a row whose `path` disagrees with the registry fails, so the table cannot describe a
  different route than the one that is mounted.

The `fixture` column is **derived from the surface-state register**, not authored here. It used
to say `pending:F12` on 71 of the 81 rows while `docs/gates/surface-states.tsv` held 240 captures
proving those same surfaces — one table claiming the evidence did not exist and another holding
it. The column now names the file that proves the surface: its most informative capture, or the
register itself when the surface is static by nature, and `--write` refreshes it. A second
hand-written copy of that fact would drift the same way; a derived one cannot.

Usage:
  python scripts/surfaces.py
  python scripts/surfaces.py --write          # refresh the fixture column from the register
  python scripts/surfaces.py --table docs/gates/routes.tsv
"""

from __future__ import annotations

import argparse
import csv
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TABLE = ROOT / "docs" / "gates" / "routes.tsv"
SURFACES = ROOT / "crates" / "decay-web" / "src" / "routes" / "surfaces.rs"
PAGES = ROOT / "crates" / "decay-web" / "src" / "pages.rs"
SCRIPTS = ROOT / "scripts"
REGISTER = ROOT / "docs" / "gates" / "surface-states.tsv"

GATE_KINDS = ("check_pages", "layout_contract", "axe", "keyboard_walk", "perf_lane", "visual_diff")
# The five lanes live in one script, so a row names the lane after the script: `browser_gate:axe`.
BROWSER_KINDS = ("keyboard_walk", "axe", "layout_contract", "perf_lane", "visual_diff")
# Most informative first: a capture of the full account says more than a capture of an empty one.
STATE_ORDER = ("full", "one", "empty", "refused", "unauthorised", "error")


def read(path: Path) -> list[dict[str, str]]:
    with path.open(newline="", encoding="utf-8") as stream:
        return [{k: (v or "") for k, v in row.items()} for row in csv.DictReader(stream, delimiter="\t")]


def write_table(path: Path, rows: list[dict[str, str]]) -> None:
    """Rewrite the table in place, column order preserved, so a refresh is the only change."""
    header = list(rows[0].keys())
    with path.open("w", newline="", encoding="utf-8") as stream:
        writer = csv.DictWriter(stream, fieldnames=header, delimiter="\t", lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


def register() -> dict[tuple[str, str], list[dict[str, str]]]:
    """The state register, keyed by listener and path. Imported rather than re-parsed."""
    sys.path.insert(0, str(SCRIPTS))
    import surface_states  # the register's own reader, not a second copy of its rules

    out: dict[tuple[str, str], list[dict[str, str]]] = {}
    for row in surface_states.existing().values():
        out.setdefault((row.get("listener", ""), row.get("path", "")), []).append(row)
    return out


def proof(states: list[dict[str, str]]) -> str:
    """The capture that proves this surface, or the register itself when it has no capture.

    A surface whose six states are all `static` or `by-design` has no rendered document to point
    at — its reason is the evidence — so the register file is the artifact.
    """
    sys.path.insert(0, str(SCRIPTS))
    import surface_states

    captured = sorted(
        (row for row in states if row.get("status") == "captured"),
        key=lambda row: STATE_ORDER.index(row["state"])
        if row.get("state") in STATE_ORDER
        else len(STATE_ORDER),
    )
    for row in captured:
        try:
            target = surface_states.capture_file_for(row, row.get("state", ""))
        except (KeyError, OSError):
            continue
        if target.is_file():
            return target.relative_to(ROOT).as_posix()
    return ""


def registry() -> list[tuple[str, str, str]]:
    """(listener, variant, path) for every mounted surface, read from the Rust registry."""
    text = SURFACES.read_text(encoding="utf-8", errors="replace")
    if "impl AdminSurface" not in text:
        raise SystemExit("FAIL surfaces: surfaces.rs no longer declares AdminSurface")
    blocks = {
        "origin": text.split("impl PublicSurface", 1)[1].split("impl AdminSurface", 1)[0],
        "admin": text.split("impl AdminSurface", 1)[1],
    }
    found: list[tuple[str, str, str]] = []
    for listener, block in blocks.items():
        for variant, path in re.findall(r'Self::(\w+)\s*=>\s*"([^"]+)"', block):
            found.append((listener, variant, path))
    if len(found) < 60:
        raise SystemExit(f"FAIL surfaces: parsed only {len(found)} surface path(s); the registry shape changed")
    return found


def static_pages() -> list[tuple[str, str, str]]:
    text = PAGES.read_text(encoding="utf-8", errors="replace")
    pages = []
    for path in re.findall(r'path:\s*"([^"]+)"', text):
        route = "/" + path[: -len("index.html")] if path.endswith("index.html") else "/" + path
        variant = "Index" if path == "home/index.html" else path
        pages.append(("pages", variant, route))
    return pages


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--table", default=str(TABLE))
    parser.add_argument("--write", action="store_true",
                        help="refresh the fixture column from the surface-state register")
    args = parser.parse_args(argv)

    table = Path(args.table)
    if not table.is_absolute():
        table = ROOT / table
    if not table.is_file():
        print(f"FAIL surfaces: {table.relative_to(ROOT).as_posix()} is missing")
        return 1

    rows = read(table)
    declared = registry() + static_pages()
    keyed = {(row["listener"].strip(), row["variant"].strip()): row for row in rows}
    states = register()
    derived: list[str] = []

    problems: list[str] = []
    families: dict[str, list[str]] = {}
    classes: dict[str, int] = {}
    pending: list[str] = []

    seen: set[tuple[str, str]] = set()
    for listener, variant, path in declared:
        key = (listener, variant)
        row = keyed.get(key)
        if row is None:
            problems.append(f"{listener} {variant} ({path}): no row - unclassified")
            continue
        if row["path"].strip() != path:
            problems.append(f"{listener} {variant}: table says {row['path'].strip()}, registry mounts {path}")
        families.setdefault(row["family"].strip(), []).append(variant)
        classes[row["class"].strip()] = classes.get(row["class"].strip(), 0) + 1
        if row["fixture"].strip().startswith("pending:"):
            pending.append(row["fixture"].strip())
        seen.add(key)

    for row in rows:
        key = (row["listener"].strip(), row["variant"].strip())
        if key not in seen:
            problems.append(f"{key[0]} {key[1]}: row names a surface the registry does not mount")
            continue
        if not row["owner"].strip():
            problems.append(f"{key[0]} {key[1]}: no owner")
        gates = [gate.strip() for gate in row["gates"].split(",") if gate.strip()]
        if not gates:
            problems.append(f"{key[0]} {key[1]}: no gate")
        for gate in gates:
            script, _, lane = gate.partition(":")
            if lane and lane not in BROWSER_KINDS:
                problems.append(f"{key[0]} {key[1]}: {gate!r} names no lane of browser_gate.py")
            if not (SCRIPTS / f"{script}.py").is_file() and not (SCRIPTS / f"{script}.js").is_file():
                problems.append(f"{key[0]} {key[1]}: gate {gate!r} has no script in scripts/")

        # The fixture column is the register's answer, so a `pending:` claim next to a capture is
        # a contradiction rather than an absence. That is the defect this join exists for.
        evidence = states.get((key[0], row["path"].strip()), [])
        expected = proof(evidence) or (
            REGISTER.relative_to(ROOT).as_posix() if evidence else ""
        )
        fixture = row["fixture"].strip()
        if args.write and expected:
            if fixture != expected:
                derived.append(f"{key[0]} {key[1]}")
            row["fixture"] = expected
        elif expected and fixture != expected:
            problems.append(
                f"{key[0]} {key[1]}: fixture says {fixture!r}, but the register proves it with "
                f"{expected!r}; run `python scripts/surfaces.py --write`"
            )
        elif not fixture.startswith("pending:") and not (ROOT / fixture).is_file():
            problems.append(f"{key[0]} {key[1]}: fixture {fixture} does not exist")
        if not row["class"].strip():
            problems.append(f"{key[0]} {key[1]}: no class")

    present = {kind for kind in GATE_KINDS if any(kind in row["gates"] for row in rows)}
    missing = [kind for kind in GATE_KINDS if kind not in present]
    # Presence is not coverage. One surface named by a lane made the kind "present", which read as
    # if the lane judged the site rather than one page of it, so the count is printed per lane.
    coverage = {
        kind: sum(1 for row in rows if f"browser_gate:{kind}" in row["gates"] or kind in row["gates"])
        for kind in BROWSER_KINDS
    }

    print(f"surfaces: {len(declared)} mounted surface(s), {len(families)} famil(ies), {len(rows)} row(s)")
    for family, members in sorted(families.items()):
        print(f"  {family:<12} {len(members):>2}")
    if pending:
        print(f"  pending fixtures: {len(pending)}")
    print(f"  fixtures: {sum(1 for row in rows if not row['fixture'].strip().startswith('pending:'))}"
          f" derived, {len(pending)} pending")
    print("  browser lanes: " + ", ".join(
        f"{kind} {coverage[kind]}/{len(rows)}" for kind in BROWSER_KINDS
    ))
    print("  classes: " + ", ".join(f"{name} {count}" for name, count in sorted(classes.items())))

    if args.write:
        if problems:
            print(f"FAIL surfaces: {len(problems)} problem(s); the table was not rewritten")
            for problem in problems[:15]:
                print(f"  {problem}")
            return 1
        write_table(table, rows)
        print(f"surfaces: rewrote the fixture column on {len(derived)} row(s) of "
              f"{table.relative_to(ROOT).as_posix()}")
        return 0

    if problems:
        print(f"FAIL surfaces: {len(problems)} problem(s)")
        for problem in problems[:15]:
            print(f"  {problem}")
        if len(problems) > 15:
            print(f"  ... and {len(problems) - 15} more")
        return 1

    print(
        f"PASS surfaces: {len(declared)} surface(s) each in one family with an owner and a class; "
        f"{len(present)} of {len(GATE_KINDS)} gate kinds present"
        + (f" (absent: {', '.join(missing)})" if missing else "")
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main(__import__("sys").argv[1:]))
