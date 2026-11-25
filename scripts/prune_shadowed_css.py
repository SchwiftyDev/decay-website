"""Remove declarations that a later stylesheet in the cascade overrides anyway.

`tokens.css`, `site.css`, `focused.css` and `product-theme.css` load in that order, so a declaration in `site.css` that
`focused.css` sets again for the same selector, in the same media context, never reaches the page. It is not dead code
in the harmless sense: the duplicate is where a reader looks first, and it is where the previous change is applied to
nothing.

This prunes exactly those declarations and refuses to write unless the effective cascade - last declaration per
(media, selector, property) - is byte-identical before and after. `!important` is respected: an earlier important
declaration is only shadowed by a later important one.

Usage:
    python scripts/prune_shadowed_css.py static/site.css static/focused.css static/product-theme.css [--apply]
"""

from __future__ import annotations

import re
import sys

PROPERTY = re.compile(r"\s*(-{0,2}[A-Za-z][-A-Za-z0-9]*)\s*:")


def normalise(value: str) -> str:
    return " ".join(value.split())


def parse(text: str, lo: int, hi: int, media: str):
    """Every rule between `lo` and `hi`, with absolute spans and its media context."""
    rules = []
    i = lo
    start = lo
    while True:
        brace = text.find("{", i)
        if brace < 0 or brace >= hi:
            break
        depth = 1
        j = brace + 1
        while j < hi and depth:
            if text[j] == "{":
                depth += 1
            elif text[j] == "}":
                depth -= 1
            j += 1
        prelude = text[start:brace]
        bare = prelude.lstrip()
        offset = start + (len(prelude) - len(bare))
        if bare.startswith("@"):
            inner = normalise(prelude) if not media else f"{media} {normalise(prelude)}"
            rules.extend(parse(text, brace + 1, j - 1, inner))
        else:
            rules.append(
                {
                    "media": media,
                    "selector": normalise(prelude),
                    "start": offset,
                    "end": j,
                    "body": (brace + 1, j - 1),
                }
            )
        i = j
        start = j
    return rules


def declarations(text: str, rule):
    body_start, body_end = rule["body"]
    spans = []
    depth = 0
    start = body_start
    for k in range(body_start, body_end):
        ch = text[k]
        if ch in "([":
            depth += 1
        elif ch in ")]":
            depth -= 1
        elif ch == ";" and depth == 0:
            spans.append((start, k + 1))
            start = k + 1
    if text[start:body_end].strip():
        spans.append((start, body_end))
    out = []
    for span_start, span_end in spans:
        segment = text[span_start:span_end]
        match = PROPERTY.match(segment)
        if not match:
            continue
        out.append(
            {
                "start": span_start,
                "end": span_end,
                "property": match.group(1),
                "value": normalise(segment[match.end() :].rstrip(";").strip()),
            }
        )
    return out


def important(value: str) -> bool:
    return value.rstrip().endswith("!important")


def effective(text: str):
    """The declaration that wins per (media, selector, property), in document order."""
    table = {}
    for rule in parse(text, 0, len(text), ""):
        for decl in declarations(text, rule):
            table[(rule["media"], rule["selector"], decl["property"])] = (
                decl["value"],
                important(decl["value"]),
            )
    return table


def main(argv):
    apply = "--apply" in argv
    paths = [arg for arg in argv if not arg.startswith("--")]
    if len(paths) < 2:
        print("usage: prune_shadowed_css.py <target> <later>... [--apply]")
        return 2
    target, later = paths[0], paths[1:]
    text = open(target, encoding="utf-8", newline="").read()

    shadow = {}
    for path in later:
        other = open(path, encoding="utf-8", newline="").read()
        shadow.update(effective(other))

    removed = 0
    removed_rules = 0
    cuts = []
    for rule in parse(text, 0, len(text), ""):
        keep = []
        for decl in declarations(text, rule):
            key = (rule["media"], rule["selector"], decl["property"])
            winner = shadow.get(key)
            if winner and (not important(decl["value"]) or winner[1]):
                removed += 1
                continue
            keep.append(decl)
        if not keep:
            removed_rules += 1
            cuts.append((rule["start"], rule["end"]))
        else:
            for decl in declarations(text, rule):
                key = (rule["media"], rule["selector"], decl["property"])
                winner = shadow.get(key)
                if winner and (not important(decl["value"]) or winner[1]):
                    cuts.append((decl["start"], decl["end"]))

    before = effective(text)
    pruned = text
    for start, end in sorted(cuts, reverse=True):
        pruned = pruned[:start] + pruned[end:]

    if pruned.count("{") != pruned.count("}"):
        print("REFUSED: braces do not balance after pruning")
        return 1

    after = effective(pruned)
    for path in later:
        after.update(effective(open(path, encoding="utf-8", newline="").read()))
    combined_before = dict(before)
    for path in later:
        combined_before.update(effective(open(path, encoding="utf-8", newline="").read()))
    if combined_before != after:
        differing = [key for key in combined_before if combined_before.get(key) != after.get(key)]
        print(f"REFUSED: cascade would change in {len(differing)} places, e.g. {differing[:3]}")
        return 1

    print(
        f"{target}: {removed} declarations shadowed, {removed_rules} empty rules, "
        f"{len(text)} -> {len(pruned)} bytes"
    )
    if apply:
        open(target, "w", encoding="utf-8", newline="").write(pruned)
        print("written")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
