#!/usr/bin/env python3
"""F15 row 11, the part that does not need a browser: a contract over the captured pages.

Every state in `docs/gates/surface-states.tsv` that was captured is a real response
from the origin, saved under `docs/gates/captures/<slug>/<state>.html`. That makes the
captures a corpus of the pages the product actually serves — forty-odd documents, in
data states that no static analysis of a template could reach — and the accessibility
and layout rules that hold for a page can be asserted over them without a browser.

This is deliberately **not** `check_pages.py`. That gate reads the built edge tree and
asserts the refinement contract of the static pages; it cannot see `/friends` with
twelve rows in it, because that document does not exist on disk. This gate reads only
what the origin answered, so a template change that drops a heading or an `alt` fails
here even though the static tree is untouched.

It is also deliberately a *subset* of row 11: `axe`, `keyboard_walk`, `perf_lane` and
`visual_diff` need a browser and are named as outstanding in the plan rather than
implied by a green line here.

What is checked, per captured HTML state:

- a doctype and `<html lang>`, so a screen reader is told the language;
- exactly one `<meta name="viewport">`, so the page is not zoom-locked;
- exactly one `<h1>` with text, which is the page's accessible title;
- exactly one `<main>` landmark (or `role="main"`), so skip-to-content has a target;
- every `<img>` carries `alt` (empty is legal and means decorative; absent is not);
- every form control has an accessible name: `aria-label`, `aria-labelledby`, an
  associated `<label for>`, or a wrapping `<label>`;
- every link has discernible text: its own text, an `aria-label`, or a titled image;
- no duplicate `id`, and every `aria-labelledby`/`describedby`/`controls` resolves;
- no inline `on*=` handler, which cannot be audited and bypasses the CSP;
- no positive `tabindex`, which silently reorders the tab sequence.

Usage:
  python scripts/page_contract.py
  python scripts/page_contract.py --captures docs/gates/captures --json
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CAPTURES = ROOT / "docs" / "gates" / "captures"

HTML = re.compile(r"<html\b", re.I)
H1 = re.compile(r"<h1\b[^>]*>", re.I)
MAIN = re.compile(r"<main\b", re.I)
ROLE_MAIN = re.compile(r'role\s*=\s*["\']main["\']', re.I)
VIEWPORT = re.compile(r'<meta\b[^>]*name\s*=\s*["\']viewport["\'][^>]*>', re.I)
LANG = re.compile(r'<html\b[^>]*\blang\s*=\s*["\']([^"\']+)["\']', re.I)
IMAGE = re.compile(r"<img\b[^>]*>", re.I)
FORM_CONTROL = re.compile(r"<(?:input|select|textarea)\b[^>]*>", re.I)
ANCHOR = re.compile(r"<a\b([^>]*)>(.*?)</a>", re.I | re.S)
ID = re.compile(r'\bid\s*=\s*["\']([^"\']+)["\']')
ARIA_REF = re.compile(r'aria-(?:labelledby|describedby|controls)\s*=\s*["\']([^"\']+)["\']', re.I)
INLINE_HANDLER = re.compile(r"\son(?:click|dblclick|change|input|submit|load|error|key\w+|mouse\w+|focus|blur)\s*=", re.I)
TABINDEX = re.compile(r'tabindex\s*=\s*["\'](-?\d+)["\']', re.I)
TAG_TEXT = re.compile(r"<[^>]+>")


def text_of(markup: str) -> str:
    return re.sub(r"\s+", " ", TAG_TEXT.sub(" ", markup)).strip()


def is_html(markup: str) -> bool:
    """A captured state can be JSON, plain text, or empty. Only documents are contracted."""
    return bool(HTML.search(markup[:2048]))


def labelled(markup: str, tag: str, start: int) -> bool:
    """The same naming rule the static page contract uses, applied to a live response."""
    if re.search(r'aria-label\s*=\s*["\'][^"\']+["\']', tag, re.I):
        return True
    if re.search(r'aria-labelledby\s*=\s*["\'][^"\']+["\']', tag, re.I):
        return True
    found = re.search(r'\bid\s*=\s*["\']([^"\']+)["\']', tag)
    if found and re.search(rf'<label\b[^>]*\bfor\s*=\s*["\']{re.escape(found.group(1))}["\']', markup, re.I):
        return True
    opened = markup.rfind("<label", 0, start)
    closed = markup.rfind("</label>", 0, start)
    return opened > closed


def check(markup: str) -> list[str]:
    problems: list[str] = []

    if not markup.lstrip().lower().startswith("<!doctype html"):
        problems.append("no <!doctype html>")
    if not LANG.search(markup):
        problems.append("<html> has no lang")

    viewports = len(VIEWPORT.findall(markup))
    if viewports != 1:
        problems.append(f"{viewports} viewport meta tag(s), expected 1")

    headings = H1.findall(markup)
    if len(headings) != 1:
        problems.append(f"{len(headings)} <h1> element(s), expected 1")
    else:
        closing = markup.find("</h1>", markup.find(headings[0]))
        body = markup[markup.find(">", markup.find(headings[0])) + 1 : closing] if closing != -1 else ""
        if not text_of(body) and "visually-hidden" not in headings[0]:
            problems.append("<h1> has no text")

    landmarks = len(MAIN.findall(markup)) + len(ROLE_MAIN.findall(markup))
    if landmarks != 1:
        problems.append(f"{landmarks} main landmark(s), expected 1")

    for tag in IMAGE.findall(markup):
        if not re.search(r"\balt\s*=", tag, re.I):
            problems.append(f"img without alt: {tag[:70]}")
            break

    for match in FORM_CONTROL.finditer(markup):
        tag = match.group(0)
        if re.search(r'type\s*=\s*["\']hidden["\']', tag, re.I):
            continue
        if not labelled(markup, tag, match.start()):
            problems.append(f"form control with no accessible name: {tag[:70]}")
            break

    for attributes, content in ANCHOR.findall(markup):
        if re.search(r"\bhref\s*=", attributes, re.I) is None:
            continue
        labelled_by_attr = re.search(r'aria-label\s*=\s*["\'][^"\']+["\']', attributes, re.I)
        image_alt = re.search(r'<img\b[^>]*\balt\s*=\s*["\'][^"\']+["\']', content, re.I)
        if not text_of(content) and not labelled_by_attr and not image_alt:
            problems.append(f"link with no discernible text: <a{attributes[:60]}>")
            break

    ids = ID.findall(markup)
    repeated = [name for name, count in Counter(ids).items() if count > 1]
    if repeated:
        problems.append(f"duplicate id {repeated[0]!r}")

    known = set(ids)
    for attribute in ARIA_REF.findall(markup):
        for target in attribute.split():
            if target not in known:
                problems.append(f"aria reference {target!r} has no target")
                break

    handler = INLINE_HANDLER.search(markup)
    if handler:
        problems.append(f"inline handler {handler.group(0).strip()!r} cannot be audited")

    for value in TABINDEX.findall(markup):
        if int(value) > 0:
            problems.append(f"positive tabindex {value} reorders the tab sequence")
            break

    return problems


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--captures", default=str(CAPTURES))
    parser.add_argument("--json", action="store_true")
    parser.add_argument("--limit", type=int, default=12, help="problems printed before eliding")
    args = parser.parse_args(argv)

    root = Path(args.captures)
    if not root.is_absolute():
        root = ROOT / root
    if not root.is_dir():
        print(f"FAIL page_contract: {root} is not a directory")
        return 1

    files = sorted(root.rglob("*.html"))
    if not files:
        print("FAIL page_contract: no captures to check; the register has nothing to read")
        return 1

    checked = 0
    skipped: list[str] = []
    failures: dict[str, list[str]] = {}
    empty = 0
    for path in files:
        relative = path.relative_to(root).as_posix()
        markup = path.read_text(encoding="utf-8", errors="replace")
        if not markup.strip():
            empty += 1
            continue
        if not is_html(markup):
            skipped.append(relative)
            continue
        checked += 1
        problems = check(markup)
        if problems:
            failures[relative] = problems

    if args.json:
        print(json.dumps({
            "checked": checked,
            "skipped": len(skipped),
            "empty": empty,
            "failures": failures,
        }, indent=2, sort_keys=True))
    else:
        print(f"page_contract: {checked} document(s), {len(skipped)} non-HTML capture(s), {empty} empty capture(s)")
        for relative, problems in sorted(failures.items()):
            for problem in problems[:3]:
                print(f"  {relative}: {problem}")

    if failures:
        total = sum(len(problems) for problems in failures.values())
        print(f"FAIL page_contract: {total} problem(s) across {len(failures)} document(s)")
        for relative, problems in list(sorted(failures.items()))[: args.limit]:
            print(f"  {relative}: {problems[0]}")
        return 1

    print(
        f"PASS page_contract: {checked} captured document(s) each carry one h1, one main landmark, a language, "
        f"a viewport, named controls, alt text, resolvable aria references and no inline handlers"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
