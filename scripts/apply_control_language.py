"""Make the house's field treatment the one control language, by element.

`.textfield` already had the design the reference sketches: a gradient edge drawn with
`background-clip: padding-box/border-box`, a fill two steps above the canvas, a brightening edge on
hover and a brighter one on focus. It was applied by class, so a `<select>` in the editor and the
catalogue looked like a different product, and the edges were literal hexes rather than tokens.

This retokenises those hexes and puts the same treatment on the elements themselves - `select` and
every typed input - so a page cannot opt out by forgetting a class. It also adds the two pieces the
editor needs from the reference: a segmented group for an exclusive choice of three, and a dock.

    python scripts/apply_control_language.py
"""

import re
import sys

SITE = "static/site.css"
TOKENS = "static/tokens.css"

FILL_TOP = "var(--color-field-fill-top)"
FILL_BOTTOM = "var(--color-field-fill-bottom)"
FILL_TOP_HOVER = "var(--color-field-fill-top-hover)"
FILL_BOTTOM_HOVER = "var(--color-field-fill-bottom-hover)"
FILL_TOP_FOCUS = "var(--color-field-fill-top-focus)"
FILL_BOTTOM_FOCUS = "var(--color-field-fill-bottom-focus)"

TYPED = (
    'select,\ninput[type="text"],\ninput[type="number"],\ninput[type="search"],\n'
    'input[type="email"],\ninput[type="password"]'
)


def stack(fill_top, fill_bottom, edge_top, edge_bottom, chevron):
    layers = []
    if chevron:
        layers.append(
            "linear-gradient(45deg, transparent 50%, var(--color-muted) 50%)\n"
            "      calc(100% - 1.05rem) 1.15rem / 5px 5px no-repeat"
        )
        layers.append(
            "linear-gradient(135deg, var(--color-muted) 50%, transparent 50%)\n"
            "      calc(100% - 0.7rem) 1.15rem / 5px 5px no-repeat"
        )
    layers.append(f"linear-gradient({fill_top}, {fill_bottom}) padding-box")
    layers.append(f"linear-gradient({edge_top}, {edge_bottom}) border-box")
    return ",\n    ".join(layers)


CONTROL = """
/* ---- One control, by element ------------------------------------------------------------------------------------
 * A select is not a different object from a typed field. The editor's wardrobe, the catalogue's filters and the
 * sign-in card show the same fill, the same gradient edge and the same two steps of brightening, because the rule is
 * on the element and a page cannot forget to ask for it. The chevron is two gradients rather than an SVG, so no
 * literal colour and no extra element ride along with it. */
%(typed)s {
  block-size: var(--control-block-size);
  inline-size: 100%%;
  min-inline-size: 0;
  padding-inline: var(--space-3);
  border: var(--border-width) solid transparent;
  border-radius: var(--radius);
  background:
    %(base)s;
  color: var(--color-text);
  font: inherit;
  font-size: var(--text-md);
}

select {
  padding-inline-end: var(--space-7);
  -webkit-appearance: none;
  appearance: none;
  cursor: pointer;
  background:
    %(base_chevron)s;
}

select option {
  background: var(--color-surface);
  color: var(--color-text);
}

%(typed)s:hover {
  background:
    %(hover)s;
}

select:hover {
  background:
    %(hover_chevron)s;
}

%(typed)s:focus {
  outline: none;
  background:
    %(focus)s;
}

select:focus {
  background:
    %(focus_chevron)s;
}

%(typed)s:focus-visible {
  outline: var(--border-width-strong) solid var(--color-focus);
  outline-offset: 2px;
}

%(typed)s:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}

/* The search pill owns its own inner input; the element rule must not give it a second fill or a height of its own. */
.search .search__input {
  block-size: auto;
  padding-inline: var(--space-2) calc(var(--size-tap) + var(--space-1));
  border: 0;
  background: transparent;
}
""" % {
    "typed": TYPED,
    "base": stack(FILL_TOP, FILL_BOTTOM, "var(--color-field-edge-top)", "var(--color-field-edge-bottom)", False),
    "base_chevron": stack(FILL_TOP, FILL_BOTTOM, "var(--color-field-edge-top)", "var(--color-field-edge-bottom)", True),
    "hover": stack(FILL_TOP_HOVER, FILL_BOTTOM_HOVER, "var(--color-field-edge-hover)", "var(--color-field-edge-hover)", False),
    "hover_chevron": stack(FILL_TOP_HOVER, FILL_BOTTOM_HOVER, "var(--color-field-edge-hover)", "var(--color-field-edge-hover)", True),
    "focus": stack(FILL_TOP_FOCUS, FILL_BOTTOM_FOCUS, "var(--color-field-edge-focus)", "var(--color-field-edge-focus)", False),
    "focus_chevron": stack(FILL_TOP_FOCUS, FILL_BOTTOM_FOCUS, "var(--color-field-edge-focus)", "var(--color-field-edge-focus)", True),
}

EXTRA = """
/* A choice of exactly three is a segmented group, not a menu: the options are visible, the current one is filled, and
 * the whole control is one tab stop. The radio stays in the tree, so the choice works with JavaScript off. */
.character__form .segmented {
  display: flex;
  flex-wrap: wrap;
  gap: 2px;
  margin-block-start: var(--space-1);
  padding: 3px;
  border: var(--border-width) solid var(--color-border);
  border-radius: var(--radius);
  background: var(--color-canvas);
}

.character__form .segmented__option {
  position: relative;
  flex: 1 1 0;
  min-inline-size: 0;
}

.character__form .segmented__option input {
  position: absolute;
  opacity: 0;
  pointer-events: none;
}

.character__form .segmented__option span {
  display: grid;
  place-items: center;
  min-block-size: calc(var(--size-tap) - 8px);
  padding-inline: var(--space-2);
  border-radius: calc(var(--radius) - 3px);
  color: var(--color-muted);
  font-size: var(--text-sm);
  font-weight: 600;
  text-align: center;
  cursor: pointer;
}

.character__form .segmented__option:hover span {
  color: var(--color-text);
}

.character__form .segmented__option input:checked + span {
  background: var(--color-hover);
  color: var(--color-text);
}

.character__form .segmented__option input:focus-visible + span {
  outline: var(--border-width-strong) solid var(--color-focus);
  outline-offset: 2px;
}

/* The dock: the record's revision on the left, the one action on the right, held at the foot of the form. */
.character__dock {
  position: sticky;
  inset-block-end: 0;
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-3);
  margin-block-start: var(--space-2);
  padding-block: var(--space-3) var(--space-1);
  border-block-start: var(--border-width) solid var(--color-border);
  background: var(--color-surface);
}

.character__dock-note {
  margin: 0;
  color: var(--color-muted);
  font-size: var(--text-sm);
  font-variant-numeric: tabular-nums;
}
"""

TOKEN_BLOCK = """
  /* Field controls: the fill and edge every select and typed input shares. The edge brightens in two
     steps, hover then focus, and a refusal uses the danger pair. */
  --control-block-size: 2.625rem;
  --color-field-fill-top: color-mix(in srgb, var(--color-text) 7%, var(--color-canvas));
  --color-field-fill-bottom: color-mix(in srgb, var(--color-text) 4%, var(--color-canvas));
  --color-field-fill-top-hover: color-mix(in srgb, var(--color-text) 8%, var(--color-canvas));
  --color-field-fill-bottom-hover: color-mix(in srgb, var(--color-text) 5%, var(--color-canvas));
  --color-field-fill-top-focus: color-mix(in srgb, var(--color-text) 9%, var(--color-canvas));
  --color-field-fill-bottom-focus: color-mix(in srgb, var(--color-text) 5%, var(--color-canvas));
  --color-field-edge-top: #4b4d53;
  --color-field-edge-bottom: #2d2e33;
  --color-field-edge-hover: #55575e;
  --color-field-edge-focus: #7a7c85;
  --color-danger-edge: #c9605f;
  --color-danger-text: #e57372;
"""


def patch_site(text):
    counts = {}

    def sub(pattern, replacement, label):
        nonlocal text
        text, n = re.subn(pattern, replacement, text, flags=re.S)
        counts[label] = n

    # The hex edges become tokens; the fills stay where they are, already derived with color-mix.
    sub(r"linear-gradient\(#4b4d53, #2d2e33\) border-box",
        "linear-gradient(var(--color-field-edge-top), var(--color-field-edge-bottom)) border-box", "edge base")
    sub(r"linear-gradient\(#55575e, #55575e\) border-box",
        "linear-gradient(var(--color-field-edge-hover), var(--color-field-edge-hover)) border-box", "edge hover")
    sub(r"linear-gradient\(#7a7c85, #7a7c85\) border-box",
        "linear-gradient(var(--color-field-edge-focus), var(--color-field-edge-focus)) border-box", "edge focus")
    sub(r"linear-gradient\(#c9605f, #c9605f\) border-box",
        "linear-gradient(var(--color-danger-edge), var(--color-danger-edge)) border-box", "edge danger")
    sub(r"color: #e57372;", "color: var(--color-danger-text);", "danger text")

    # The editor's controls keep their layout and lose their appearance: the element rule owns that now.
    sub(r"\.character__form select,\.character__form input\{[^}]*\}",
        ".character__form select,\n.character__form input:not([type=\"radio\"]){\n"
        "  display: block;\n"
        "  inline-size: 100%;\n"
        "  margin-block-start: var(--space-1);\n"
        "}", "character controls")
    sub(r"\.character__form select:focus-visible,\.character__form input:focus-visible\{[^}]*\}",
        "/* The element rule's focus-visible outline is the one ring; the editor does not add a second. */",
        "character focus")
    sub(r"\.character__form \.character__side\s*\{[^}]*\}",
        ".character__form .character__piece-label{\n"
        "  display: block;\n"
        "  color: var(--color-muted);\n"
        "  font-size: var(--text-xs);\n"
        "  font-weight: 600;\n"
        "  letter-spacing: 0.06em;\n"
        "  text-transform: uppercase;\n"
        "}", "piece label")
    sub(r"(\.character__piece-controls \{[^}]*?grid-template-columns: )minmax\(0, 1fr\) 6\.5rem",
        r"\1minmax(0, 1fr) minmax(9rem, 11rem)",
        "piece controls")
    return text, counts


def main():
    tokens = open(TOKENS, encoding="utf-8", newline="").read()
    if "--color-field-edge-top" in tokens:
        print("tokens already carry the field block")
    else:
        anchor = "  --duration-glint: 2s;\n}"
        if anchor not in tokens:
            print("the token block anchor is missing; not writing")
            return 1
        tokens = tokens.replace(anchor, "  --duration-glint: 2s;\n" + TOKEN_BLOCK + "}")
        open(TOKENS, "w", encoding="utf-8", newline="").write(tokens)

    site = open(SITE, encoding="utf-8", newline="").read()
    if "One control, by element" in site:
        print("site.css already carries the control language; nothing to do")
        return 1
    site, counts = patch_site(site)
    required = {"character controls", "character focus", "piece label", "edge base"}
    for label, n in counts.items():
        if n == 0 and label in required:
            print(f"no match for {label}; not writing")
            return 1
        if n == 0:
            print(f"no match for {label}; skipped")
    datefield = site.find("/* A typed date is three fields in one well")
    if datefield < 0:
        print("the date field section is missing; not writing")
        return 1
    site = site[:datefield] + CONTROL.strip() + "\n\n" + site[datefield:]
    site = site.rstrip() + "\n" + EXTRA
    if site.count("{") != site.count("}"):
        print("unbalanced braces after the patch; not writing")
        return 1
    open(SITE, "w", encoding="utf-8", newline="").write(site)
    print(f"control language applied; {len(site)} bytes of site.css, {len(tokens)} of tokens.css")
    return 0


if __name__ == "__main__":
    sys.exit(main())
