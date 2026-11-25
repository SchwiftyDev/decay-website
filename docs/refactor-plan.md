# The consistency refactor

Status: in progress — slice 1 (CSS integrity gate) implemented with this file.
Scope: `website/` only. No stack change, no rewrite of the renderer.

## The problem this fixes

Five defects shipped from this tree in one session. They were not random and they were not speed problems:

| Defect | Where it lived | What the checks looked at |
| --- | --- | --- |
| 20 rules silently dropped | CSS parser: a selector list starting with `,` | that the CSS text contained the rule |
| The sidebar invisible | computed layout: `details` without `open` has height 0 | that `rail__link` existed in the HTML |
| "Catalog" floating mid-bar | computed layout: `flex: 1 1 0` stretched one link | that `.primary` existed |
| Rails unstyled | the markup/CSS seam: `ul.catalog__grid` emitted, `.carousel__rail` styled | that a rail element existed |
| Garments under a games heading | one type for two kinds: `CatalogCard` | nothing |

Every one of them passed `check_pages.py`. That is the defect: the repository has a **string contract** for pages and no **behaviour contract** for design. Review cannot catch a rule the browser threw away, and a screenshot only catches what that viewport at that scroll position happened to show.

The second defect is drift by construction. `crates/decay-web/src/templates/mod.rs` is 5,017 lines that type class names as string literals, while `static/site.css` (3,462), `static/focused.css` (2,083), `static/product-theme.css` (98) and `static/tokens.css` (127) declare them independently. Nothing connects the two halves, so a page can be complete, pass every check, and have no design at all.

## Principles

1. **A design fact is a test.** If "the rail is visible" matters, something must assert it on a rendered page. Presence in HTML is not evidence.
2. **One name, one place.** A class name exists in exactly one Rust constant and one stylesheet rule, and the two are checked against each other.
3. **Fail at the seam, not in production.** The gate fails on the boundary — markup vs stylesheet, stylesheet vs parser, page vs computed layout — because that is where the bugs are.
4. **No new dependency.** Chrome and `puppeteer-core` are already installed and already driving screenshots; the checks reuse them.
5. **Performance is a check, not a virtue.** Every bytes budget already enforced by `xtask budget` stays enforced; this refactor must not spend JS to buy consistency.
6. **The reference is a file, not a memory.** Layout comes from `tmp/qa/*.png`, the supplied reference HTML, and git history (`943e1cd`, `b743437`). Never from recollection.

## Target architecture

### Layers, in order

```
tokens.css     values only: colour, space, type, size, motion
     ↓
base/site.css  primitives and layout: topbar, rail, workspace, grid, cards
     ↓
focused.css    surface composition: home, profile, catalog, character
     ↓
product-theme  one short theme pass; may only override tokens and spacing
```

Rules: no layer defines a value another layer already owns; `focused.css` may not invent a colour; `product-theme.css` may not introduce a new selector family.

### The class contract

`crates/decay-web/src/ui.rs` (new) is the single owner of class names:

```rust
pub const RAIL: &str = "rail";
pub const RAIL_LINK: &str = "rail__link";
pub const CAROUSEL_RAIL: &str = "carousel__rail";
// ...
```

Components take them from there (`ui::carousel(...)`, `ui::rail(...)`, `ui::card(kind)`), so a template can no longer invent `catalog__grid` where the stylesheet expects `carousel__rail`.

`scripts/class_contract.py` (new) then asserts, both directions:
- every class the templates emit has a rule that mentions it;
- every class that has a rule is emitted by some template (or is listed as legacy in `spec/class-contract.toml`).

A missing rule becomes a failing check instead of an invisible page.

### Template modules

`templates/mod.rs` splits by surface, keeping the existing public function names so routes do not change:

```
templates/mod.rs        layout, document, shell, re-exports
templates/home.rs       support card, asset rail, friends column
templates/catalog.rs    catalog list, item page, card body
templates/profile.rs    header, stats, tabs, design panel
templates/character.rs  editor, stage, wardrobe
templates/account.rs    settings, welcome, auth pages
```

Each module owns its markup and nothing else; shared pieces live in `ui.rs`. Target: no file over ~1,200 lines, and no surface importing another surface's component.

### The data model

`CatalogCard` currently renders garments and games through one shape, which is how a beanie reached a games rail. Replace it with an explicit kind:

```rust
pub enum AssetKind { Body, Wearable, Hair, Experience }
```

Rails filter by kind, so a games rail is unable to render a garment. The catalog, the home rails and the character wardrobe all read the same typed source.

## The gates

Four checks, each at a different level. All run from `check.bat`.

1. **`scripts/audit_css.py` — the parser.** Fails on a selector list with an empty or leading member (the exact defect that dropped 20 rules), unbalanced braces, an undefined custom property, and a state pseudo-class that reaches only one member of a list. *(Implemented in slice 1.)*
2. **`scripts/class_contract.py` — the seam.** Template-emitted classes ↔ stylesheet selectors, both directions.
3. **`scripts/layout_contract.js` — the rendering.** Headless Chrome over the real surfaces at 1440 and 390:
   - `.rail` height > 200px, ≥ 8 visible links, no `display: none` on `.rail__details`
   - no topbar child wider than its grid column
   - friends column left of the carousels at 1440, same column at 390
   - every `.carousel__rail` has children and, above four cards, `scrollWidth > clientWidth`
   - no element containing text has height 0
   - `document.scrollingElement.scrollWidth` equals `clientWidth`
   - each arrow has a non-zero hit box on its own side of the heading
4. **`scripts/visual_diff.py` — the picture.** Region hashes against `tmp/qa/*.png` and the accepted references, tolerant on antialiasing, exact on geometry. A human accepts a change by updating the stored region, never by waving it through.

## Phases

### Phase 0 — stop the bleeding *(done with this file)*
- [x] `audit_css.py` fails on malformed selector lists and unbalanced braces.
- [x] wired into `check.bat`.
- Acceptance: revert one comma artificially, the gate fails naming file and selector.

### Phase 1 — the seam
- [ ] `ui.rs` with class constants; templates migrated surface by surface, starting with the rail and the carousel.
- [ ] `class_contract.py` + `spec/class-contract.toml` for the legacy remainder.
- Acceptance: renaming a class in CSS without the template fails the gate; deleting a rule fails the gate.

### Phase 2 — the rendering
- [ ] `layout_contract.js` with the assertions above, one module per surface, run in `check.bat`.
- [ ] `docs/design/reference/` holds the reference screenshots the checks diff against.
- Acceptance: the `details`-closed and `flex:1 1 0` regressions fail the gate before a deploy.

### Phase 3 — the split
- [ ] `templates/mod.rs` divided into the modules above, no behaviour change, `check_pages.py` untouched and green.

### Phase 4 — the data model
- [ ] `AssetKind` replaces the untyped card; games rails can only hold games.
- [ ] Migration only if a column is required; otherwise a read-side join.

### Phase 5 — the surfaces, in this order
1. **Home chrome restored to the reference**: Listings / Store / Design in the topbar, the gear, Fandoms, the Friends group with its badge, Discover, the up/down arrows above the friends heading, the Recommended rail. Every restored slot points at a route that exists; a slot with no honest content says so in a sentence rather than inventing data.
2. **Profile** on the supplied reference: banner, overlapping avatar with the state dot, name + badge art, handle, country/joined chips, numbers over labels, About from stored `bio`, Favourites with "See all". Storage first: `0021` adds `bio`, `country`, `presence_state` and the matching inventory rows.
3. **Catalog**: category rail, shelves with arrows, item chips.
4. **Character**: the same panel and card language on the editor.

## Non-goals

- No framework, no build step for CSS, no CSS-in-Rust, no utility-class library.
- No JS beyond what the budgets already allow; drag and carousel stay the existing small scripts.
- No pixel-perfect copy of the reference where the product has no honest data to fill it.

## How to run the gate

```
node --check static/avatar.js
cargo fmt --all
cmd //c check.bat
cargo test -p decay-web --lib
python scripts/audit_css.py
python scripts/check_pages.py
node scripts/layout_contract.js
cargo run -q -p xtask -- budget
```
