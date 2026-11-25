"""Read the stylesheets the way the cascade does, and fail on the defects that render silently.

Three classes of mistake have already shipped here:

* a custom property that is used and never defined - the declaration is invalid at computed-value time, so the control
  keeps its browser default and nothing in a test notices;
* a selector written as `a, b, c:hover`, where the state reaches only the last member of the list, so hover, focus and
  disabled states apply to one field and look correct in review;
* a selector list with an empty member - `/* note */,.home-sections{...}` - which the browser throws away whole, so a
  rule that is present, reviewed and measured in the file styles nothing at all. Twenty of those had shipped before
  anything noticed, because the page still contained the markup and still passed its string checks.

None is visible in a diff and none fails a page check. This audits the stylesheets directly: undefined tokens, lopsided
selector lists, malformed selector lists and unbalanced blocks are hard failures, and the structural counts are printed
so a change that adds duplication is at least visible.

Usage:
    python scripts/audit_css.py [--strict] [file ...]
"""

from __future__ import annotations

import collections
import re
import sys

FILES = [
    "static/tokens.css",
    "static/site.css",
    "static/focused.css",
    "static/product-theme.css",
]

STATE = re.compile(r":\s*(?:hover|focus|focus-visible|active|disabled)\b")
COMMENT = re.compile(r"/\*.*?\*/", re.DOTALL)


def strip_comments(text: str) -> str:
    """The stylesheets as the browser tokenises them: a comment ends a token, and its commas are not selectors."""
    return COMMENT.sub("", text)


def lopsided(selector: str) -> bool:
    """A selector list whose state reaches only its last member.

    `a, b, c:hover` styles the hover state of `c` alone. It is the shape that made a control look finished while its
    hover and focus never applied to the fields that were supposed to share the treatment.
    """
    parts = [part.strip() for part in selector.split(",") if part.strip()]
    if len(parts) < 2:
        return False
    states = [bool(STATE.search(part)) for part in parts]
    return states[-1] and not any(states[:-1])


def malformed(selector: str) -> bool:
    """A selector list the browser drops whole.

    An empty member - leading comma, doubled comma, trailing comma - makes the entire list invalid, so the rule is
    thrown away without a console message. A stray `;` in the prelude is the same story for a different typo.
    """
    if ";" in selector:
        return True
    return any(not part.strip() for part in selector.split(","))


def rules(text: str):
    """Every rule body, recursing into at-rules."""
    out = []
    i = 0
    start = 0
    while True:
        brace = text.find("{", i)
        if brace < 0:
            break
        depth = 1
        j = brace + 1
        while j < len(text) and depth:
            if text[j] == "{":
                depth += 1
            elif text[j] == "}":
                depth -= 1
            j += 1
        selector = text[start:brace].strip()
        body = text[brace + 1 : j - 1]
        if selector.startswith("@"):
            out.extend(rules(body))
        else:
            out.append((selector, body))
        i = j
        start = j
    return out


def main(argv):
    strict = "--strict" in argv
    paths = [arg for arg in argv if not arg.startswith("--")] or FILES
    defined = set()
    used = set()
    counts = collections.Counter()
    totals = {}
    broken = []
    unbalanced = []

    for path in paths:
        text = strip_comments(open(path, encoding="utf-8", newline="").read())
        opened = text.count("{")
        closed = text.count("}")
        if opened != closed:
            unbalanced.append((path, opened, closed))
        parsed = rules(text)
        totals[path] = (len(parsed), len(text))
        defined.update(re.findall(r"(--[A-Za-z0-9-]+)\s*:", text))
        used.update(re.findall(r"var\(\s*(--[A-Za-z0-9-]+)", text))
        for selector, _ in parsed:
            if malformed(selector):
                broken.append((path, " ".join(selector.split())[:100]))
            for part in selector.split(","):
                if part.strip():
                    counts[part.strip()] += 1

    undefined = sorted(used - defined)
    duplicates = [(selector, n) for selector, n in counts.items() if n > 1]
    lopsided_lists = [selector for selector in counts if lopsided(selector)]

    for path, (count, size) in totals.items():
        print(f"{path:28} {count:4} rules {size:7} bytes")
    print(f"\nundefined tokens: {len(undefined)}")
    for name in undefined:
        print(f"  {name}")
    print(f"malformed selector lists: {len(broken)}")
    for path, selector in broken[:20]:
        print(f"  {path}: {selector}")
    print(f"unbalanced blocks: {len(unbalanced)}")
    for path, opened, closed in unbalanced:
        print(f"  {path}: {opened} opened, {closed} closed")
    print(f"selectors declared more than once: {len(duplicates)}")
    for selector, n in sorted(duplicates, key=lambda pair: -pair[1])[:15]:
        print(f"  {n}x {selector}")
    print(f"selector lists where the state reaches one member: {len(lopsided_lists)}")
    for selector in lopsided_lists[:10]:
        print(f"  {' '.join(selector.split())}")

    if undefined:
        print("\nFAIL: a used custom property is never defined")
        return 1
    if broken:
        print("\nFAIL: a selector list has an empty member, so the browser drops the whole rule")
        return 1
    if unbalanced:
        print("\nFAIL: a stylesheet has an unbalanced block")
        return 1
    if lopsided_lists:
        print("\nFAIL: a state pseudo-class applies to one member of a selector list")
        return 1
    if strict and duplicates:
        print("\nFAIL: selectors are declared more than once")
        return 1
    print("\nOK")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
