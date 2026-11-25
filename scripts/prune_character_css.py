"""Prune the dead character-shell rules and append the studio rules.

The editor once rendered a five-tab shell and `site.css` still carries that shell's rules. Nothing
in `crates/decay-web/src` names those classes any more, and one of them - `.character__slot`, which
sized a round slot to 4.5rem - was still matching the wardrobe rows the form renders today, squeezing
every worn piece's select into 72 px. Dead CSS is not "in reserve": it is a collision.

This removes every rule whose selectors are all dead (leaving mixed selector lists intact), then
appends the rules the studio needs. Run it from the repository root:

    python scripts/prune_character_css.py
"""

import re
import sys

PATH = "static/site.css"

DEAD = {
    "character",
    "character__slots",
    "character__slot-list",
    "character__slot",
    "character__slot-select",
    "character__slot-art",
    "character__slot-remove",
    "character__slot-remove-icon",
    "character__preview",
    "character__stage",
    "character__catalog",
    "character__tabs",
    "character__tab",
    "character__items",
    "character__item",
    "character__item-art",
    "character__item-label",
}


def tokens(selector):
    return re.findall(r"\.([A-Za-z0-9_-]+)", selector)


def is_dead(selector):
    found = tokens(selector)
    return bool(found) and all(name in DEAD for name in found)


def parse(text):
    """Split into (pending text, header, body) blocks plus a trailing text."""
    items = []
    pending = []
    index = 0
    while index < len(text):
        if text[index] != "{":
            pending.append(text[index])
            index += 1
            continue
        header = "".join(pending)
        pending = []
        depth = 1
        cursor = index + 1
        while cursor < len(text) and depth:
            if text[cursor] == "{":
                depth += 1
            elif text[cursor] == "}":
                depth -= 1
            cursor += 1
        items.append((header, text[index + 1 : cursor - 1]))
        index = cursor
    return items, "".join(pending)


def filter_header(header):
    lines = header.splitlines(keepends=True)
    kept = []
    for line in lines:
        stripped = line.strip()
        if not stripped or stripped.startswith("/*") or stripped.startswith("*"):
            kept.append(line)
            continue
        if is_dead(stripped.rstrip(",")):
            continue
        kept.append(line)
    selector_lines = [
        i for i, line in enumerate(kept) if line.strip() and not line.strip().startswith("/*")
    ]
    if not selector_lines:
        return ""
    for i in selector_lines[:-1]:
        kept[i] = kept[i].rstrip("\r\n").rstrip().rstrip(",") + ","
    last = selector_lines[-1]
    kept[last] = kept[last].rstrip("\r\n").rstrip().rstrip(",")
    return "".join(kept)


def render(items, counter):
    out = []
    for header, body in items:
        text = header
        stripped = text.lstrip()
        if stripped.startswith("@"):
            inner_items, inner_tail = parse(body)
            inner, dropped = render(inner_items, counter)
            if not inner.strip():
                counter["media"] += 1
                continue
            # Keep the at-rule preamble: comments above it are still true of what is left inside.
            out.append(text + "{" + inner + inner_tail + "}")
            continue
        filtered = filter_header(text)
        if not filtered.strip():
            counter["rules"] += 1
            continue
        out.append(filtered + "{" + body + "}")
    return "".join(out), counter


APPEND = """
/* ------------------------------------------------------------------------------------------------
 * The studio, and one instrument row per channel (docs/design/product-surface.md).
 *
 * The stage is the only image on the page. Beside it sits the record, and each worn channel is a
 * row that names its piece and shows the two numbers it carries: the adjustment, in physical units,
 * and the side, which is also the mirror. An empty channel collapses to its select, because a
 * control that cannot change anything is noise. Only tokens may name a colour, a space or a size.
 * ---------------------------------------------------------------------------------------------- */

.character__studio {
  display: grid;
  gap: var(--space-5);
  align-items: start;
  margin-block-start: var(--space-5);
}

.character__studio .character__viewer,
.character__studio .character__form {
  margin-block: 0;
}

@media (min-width: 60rem) {
  .character__studio {
    grid-template-columns: minmax(18rem, 24rem) minmax(0, 1fr);
  }

  .character__studio .character__viewer {
    position: sticky;
    inset-block-start: var(--space-4);
  }
}

.character__piece {
  display: grid;
  gap: var(--space-2);
  align-content: start;
  padding: var(--space-3);
  border: var(--border-width) solid var(--color-border);
  border-radius: var(--radius);
  background: var(--color-canvas);
}

.character__form .character__piece-name {
  color: var(--color-muted);
  font-size: var(--text-xs);
  font-weight: 600;
  letter-spacing: 0.06em;
  text-transform: uppercase;
}

.character__piece-controls {
  display: grid;
  grid-template-columns: minmax(0, 1fr) 6.5rem;
  gap: var(--space-3);
}

.character__piece-field {
  display: grid;
  gap: var(--space-1);
  min-inline-size: 0;
}

.character__form .character__side {
  inline-size: 100%;
}

.character__form .character__piece-controls label {
  margin-block-start: var(--space-1);
}

/* The catalogue's own stage: the same width the editor gives it, so a piece and a person are shown
 * at the same scale on both pages. */
.asset__preview {
  max-inline-size: 24rem;
  margin-inline: auto;
  margin-block-end: var(--space-4);
}

@media (min-width: 60rem) {
  .asset__preview {
    margin-inline: 0;
  }
}
"""


MARKER = "The studio, and one instrument row per channel"


def main():
    files = sys.argv[1:] or [PATH]
    for name in files:
        prune(name, append=name == PATH)
    return 0


def prune(name, append):
    with open(name, encoding="utf-8", newline="") as handle:
        text = handle.read()
    before = len(text)
    items, tail = parse(text)
    counter = {"rules": 0, "media": 0}
    rendered, counter = render(items, counter)
    css = rendered + tail
    if css.count("{") != css.count("}"):
        print("the pruned stylesheet has unbalanced braces; not writing")
        return 1
    if append and (".catalog__card" not in css or ".game-card" not in css):
        print("the prune removed rules it does not own; not writing")
        return 1
    if not css.strip():
        print("the prune emptied the stylesheet; not writing")
        return 1
    if append and MARKER not in css:
        css = css.rstrip() + "\r\n" + "\r\n".join(APPEND.strip("\n").split("\n")) + "\r\n"
    with open(name, "w", encoding="utf-8", newline="") as handle:
        handle.write(css)
    print(
        f"{name}: removed {counter['rules']} dead rules and {counter['media']} empty media blocks; "
        f"{before} -> {len(css)} bytes"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
