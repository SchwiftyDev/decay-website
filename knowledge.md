# Field notes

Only the things that are not obvious from reading the tree: environment traps, browser checks,
and decisions made while implementing the shell. If a line here could be derived by opening the
file it describes, it does not belong here.

Append to this file in the same change that pays for the fact.

---

## Product surface, not marketing

The 2026-11-20 direction change: the public site is a platform, not an engine advertisement. `/`
and `/home` serve the product Home; Listings, Exchange, Character, profiles and discovery are
product pages. The build writes both paths from one home document, so `/` cannot drift from
`/home`. Do not reintroduce `/engine`, `/download`, `/press` or `/security`, and do not
replace the rail shell with hero copy, an engine brief or a press kit.

The Pages edge was captured from the running `target/debug/decay-web.exe`. The server refuses a
static tree over 512 KiB, so run it against a curated `tmp/app-static` containing the stylesheet,
tokens, carousel and required fonts, then copy the content-hashed `/assets/...` URLs from the
rendered pages and generated font CSS. `product-theme.css` is the only hand-written layer over the
captured stylesheet.

Generic preview cards and empty states are intentional. They must not be presented as real
published experiences, balances or player counts.

---

## Toolchain and local server

**`cargo` is on PATH through `C:\Users\kenny\.cargo\bin`.** The rustup proxy files `cargo.exe`
and `rustc.exe` live there; `cargo --version` and `rustc --version` report 1.94.1. The website's
`rust-toolchain.toml` selects stable GNU for this project, while rustup's default is MSVC. The
`.bat` wrappers still prepend the GNU toolchain, MinGW, and Cargo paths for their child process;
prefer `test.bat` / `check.bat` for the full suite.

**`cargo run -p xtask -- budget` currently checks nothing.** `crates/xtask/src/main.rs` is a stub
whose `main` is empty, so the command exits successfully with no output. That is not evidence the
palette, type scale, gradients, shadows, or byte budgets pass. Check `spec/budgets.toml` and the
relevant CSS by search until the budget tool is implemented. A zero-exit xtask command is the
easiest false green in this repository.

**The server resolves `static/` relative to the process working directory.** Run it from the
repository root (`E:\Projects\idk\website`). Starting the executable from another directory fails
asset loading during `AppState::build`, before either listener opens. `serve-local.bat` and
`host-dev.bat` already `cd` to the repository root.

**Static assets are loaded once at startup and URLs contain a BLAKE3 hash.** A running server keeps
serving the old bytes and old `/assets/<hash>/...` URL after an edit. Restart `decay-web` before
checking CSS, then read the new stylesheet URL from the HTML:

```powershell
Get-Process decay-web -ErrorAction SilentlyContinue | Stop-Process
.\host.bat
(Invoke-WebRequest http://127.0.0.1:8080/).Content |
  Select-String -Pattern '/assets/[a-f0-9]{64}/site.css' -AllMatches
```

The asset endpoint sends `Cache-Control: public, max-age=31536000, immutable`, so a browser will
not revalidate the old URL. Never judge a styling change against an old asset hash.

**The font CSS files are generated in memory; they are not files under `static/`.** `assets.rs`
builds `roboto.css`, `builder-sans.css`, and `bio-fonts.css` from files in `static/fonts/`. If a
font file is missing, the generated stylesheet is still present but omits that `@font-face`, so
startup succeeds and the page uses the fallback stack. Do not add generated CSS to `static/` to
"fix" this. The bio families are Inter, IBM Plex Sans, Space Grotesk, Source Serif 4, Lora,
Atkinson Hyperlegible, and JetBrains Mono; Atkinson has separate 400 and 700 files, the rest are
variable 400-700. Their OFL texts are in `static/licenses/`.

**The asset store rejects unknown extensions and symlinks.** CSS, images, fonts, and one budgeted
first-party JavaScript island (`carousel.js`, at most 10 KiB) are allowed. The per-asset,
JavaScript, and whole-tree byte limits are enforced during startup, so an oversized asset fails
the server rather than a later check. The minified script is currently 9258 bytes, leaving
982 bytes of JavaScript headroom; the whole static tree is about 492 KB of the 512 KiB limit.
The edge tree is checked in; the legacy page generator is retired, so the
pages that ship are the files under `deploy/cloudflare/edge/`. `check_pages.py` rejects a page
whose markup needs a script its head never loaded, or a script loaded without a hook
(`data-carousel`, `data-friends-list`, `data-profile-bio`, `data-profile-select`,
`data-recommended-list`, `data-search`, `data-drag`).
Edit the readable source at `crates/decay-web/scripts/carousel.js`, not `static/carousel.js`, then
regenerate it from the website directory with `npx terser crates/decay-web/scripts/carousel.js --compress --mangle
--format comments=false -o static/carousel.js`. The served file keeps a source-path header comment.

**`host-dev.bat` watches `crates/`, `config/`, and `static/`.** Changes outside those trees do not
trigger a rebuild. `cargo-watch` restarts the server but does not make the old content-hashed
asset URL valid; a browser refresh after the restart is still required.

**The public site is 8080 and admin is 9000.** A bind failure on 8080 usually means an orphaned
`decay-web` process is still running. Stop it before starting another server; otherwise screenshots
can silently target the stale process.

**Local Postgres runs as a Windows service, not from an elevated shell.** PostgreSQL refuses to run
from an administrator token (`Execution of PostgreSQL by a user with administrative permissions is
not permitted`), and a `pg_ctl`-started server dies with its children when the tool that started it
is cleaned up. `bash scripts/local_postgres.sh` downloads the official portable Windows build into
`tmp/edb/`, initialises `tmp/pgtestdata/`, and registers a loopback-only service (`decaypglocal`,
port 55435, user `decay`, database `decay_test`); `--stop` unregisters it. The integration tests skip
unless `TEST_POSTGRES_URL` is set, and that name deliberately has no `DECAY_` prefix because the
configuration layer rejects any unknown `DECAY_` variable.

**The machine's real cluster lives in `E:\Projects\idk\data`, not in the checkout.** `pgdata/`,
the portable `pgsql/` binaries, the origin's `config/production.toml` and `env/decay.env`, the tunnel
token, `backups/` and `logs/` all sit there, and `data/data.bat` starts and stops the service, the
tunnel and `decay-web`. Nothing under `website/tmp/` holds user data any more, so `git clean -xdf`
cannot take the accounts with it. The cluster is the only copy: `data.bat backup` writes into
`data/backups/`, and that still has to be copied off the machine to count as a backup.

**`SUM(bigint)` returns `NUMERIC` in Postgres.** sqlx fails at decode time with `mismatched types;
Rust type i64 ... is not compatible with SQL type NUMERIC`, not at SQL time. Ledger sums cast to
`BIGINT` explicitly; keep the cast when adding aggregates, or the Postgres test will catch it.

## Verification

**Use Chrome DevTools Protocol against the live page for computed-style and layout checks.** The
local Chrome exposes `http://localhost:9222/json/list`. Pick the `page` target whose URL starts with
`http://127.0.0.1:8080`, connect to its `webSocketDebuggerUrl`, and use `Runtime.evaluate`,
`Page.captureScreenshot`, and `Emulation.setDeviceMetricsOverride`. Waiting for
`document.fonts.ready` plus two animation frames avoids screenshots taken with fallback metrics.

Check at least `390`, `768`, `1024`, and `1440` CSS pixels. Confirm `scrollWidth <= clientWidth` at
each width; responsive screenshots alone can hide a one-pixel horizontal overflow. For styling
changes, assert computed values for type size, line height, colors, topbar height, rail width, tap
target height, and active weight rather than relying on the image.

**The rendered shell is the quickest way to verify the final asset URL and breakpoint behavior.**
The home page at `/home` is the primary mounted page; `/users/{number}/{handle}` renders a profile from
the account row, `/character` mounts the customization shell, `/catalog` lists published assets and
`/exchange` permanently redirects there, and `/recommended-feed` no longer exists. The bare `/`
permanently redirects to `/home`, and all home links use the canonical path. Other trailing-slash
paths permanently redirect to their no-slash form with the query string preserved; unknown paths
fall through to the styled 404 with no active rail item. Use a real
account's `/users/{number}/{handle}` to verify the profile page and active Profile state, `/character`
for the active Character state, `/catalog` and `/catalog?sort=recent` to verify the asset list, and
`/nope` to test the no-selection state.

**The home-page test has a 100,000-byte limit and rejects script tags, inline handlers, and
third-party URLs.** It also rejects `href="#"`. Keep new navigation hrefs real, even while the
destination is an unmounted product surface.

## Styling decisions

**The visual system uses one restrained page gradient.** `--gradient-page` is an achromatic
top-to-bottom wash built only from `--color-text` mixed into `--color-canvas`; it reaches the
canvas color by the first viewport so long pages settle into solid black. `--texture-noise` is a
faint tiled SVG noise layer over that wash, present to dither the ramp and prevent visible
banding. The topbar repeats both layers so its edge aligns with the page at rest. `body` owns the
page background; the rail and main surface are transparent. The only other gradient is
`--glint-band`, a wide, low-contrast cool loading wash on empty media placeholders. It is
clipped by the game-card art frame, friend avatar, profile banner, or profile avatar and positioned
from the registered `--glint-position` property. A single 2s `glint-clock` animation on `html` drives that shared
value, so every placeholder—including offscreen cards and later infinite-feed batches—sweeps in
lockstep. The pass takes 1.5s, then holds fully outside the field for 0.5s before repeating. The
gradient is one continuous multi-stop ramp with transparent endpoints, no secondary band, and no
hard stop. Each overlay is twice the size of its placeholder, and the shared pass moves it fully
offscreen at both ends, so the ramp edges never stop inside a card. Only `:empty` placeholders
glint: any child content, including the Friend Requests user-plus icon, is complete and gets no
loading overlay. It remains a straight diagonal wash even inside the circular avatars; do not
replace it with a radial mask or a radial highlight. There are no decorative box shadows or
glows. Surface
changes, borders, weight, and spacing still carry the hierarchy. Hover feedback is the 8% text
overlay (`--color-hover`); it does not change text color. Do not add radial/mesh gradients or
extra color stops outside the palette tokens.

**The palette and type scale are hard budgets.** `spec/budgets.toml` allows 8 palette colors and
6 type sizes. The seven base literals are canvas `#0a0b0c`, cool surface `#141619`, text
`#f2f4f5`, muted `#a9b0b6`, border `#2b2f34`, control border `#747d86`, and
notification/destructive red `#b34b4b`. The blue bias stays between 2 and 18 RGB points in the
neutral ramp: enough to make the grays feel cool and deliberate, not enough to read as blue-gray.
`--color-accent` is a derived 92% text / 8% muted mix, and `--color-subtle` is a 75% muted / 25%
canvas mix, so neither spends another literal. `--color-focus` still aliases text so a focus ring
stays visible on an accent-filled control. Do not introduce raw hex values or arbitrary
`font-size` values; add additional literals only with a reviewed budget change.

**Red is the one chromatic role.** `--color-red` (`#b34b4b`) marks pending counts and destructive
actions: the friends `99+` badge, the rail badge, and the character-slot remove control. The
badges and remove control use text on red at 4.73:1, and the red boundary clears 3:1 against the
surface. The neutral `--color-accent` is for links, selection, section chevrons, carousel-arrow
hover, active tab underlines, and primary buttons. Do not let red become a general link or button
color, and do not add a second chromatic role without a budget review.

**The disputes illustration is the only decorative use of red.** The balance tips toward a
flagged document against a conversation; the flag, hub dot and ambient glow use `#b34b4b`, so
the art belongs to the shell instead of carrying a second blue or purple palette. Do not run it
through a grayscale filter or restore the old blue/violet gradients.

**`--color-border` is for separation, not for control boundaries.** It is intentionally quieter
than 3:1. The search field, exchange filter summaries, page-search inputs and profile-name prompt
use `--color-control-border` (`#747d86`) so their boundaries meet WCAG non-text contrast. Search
and prompt focus switch that border to `--color-accent`; there is no bright outer ring. A new
input or outlined control needs the same contrast treatment, not the decorative border token.

**Empty media frames carry a one-pixel `--color-border` edge.** Without it, the cool surface and
canvas collapse into one another at card and avatar sizes. Game-card art lifts its edge to
`--color-control-border` on hover and keyboard focus. It is a border, not a shadow; the no-glow
rule still holds.

**The text hierarchy is three tiers, not two.** `--color-text` is primary content,
`--color-muted` is supporting copy, icons, section headings, and placeholders, and
`--color-subtle` is reserved for legal/footer text. The search placeholder uses muted, not subtle.
A refactor that collapses muted and subtle regresses the reference-inspired hierarchy.

**UI text is sentence case.** The only uppercase text is the `DECAY` brand and the small eyebrow.
Sidebar section headings are 12px/600 muted sentence case. Do not return to all-caps section
labels or letter-spaced headings; those read as a different product.

**The topbar has equal thirds for its edge columns, and the three primary links share the available
nav width equally.** At 1440px the nav links were 135.5px each. The hover underline spans the full
link and sits on the topbar's bottom edge, with no transition. Do not shrink links to their text or
animate the underline.

**Main content is centered inside the area beside the rail.** Every page wraps its content in
`.main__inner`, capped at `--size-content` (90rem) with auto inline margins. The rail and topbar
stay viewport-anchored; the Favourites, Friends, and Recent sections inherit the same 90rem width
and left/right edges. Center the content block, not individual headings or paragraphs. The wrapper is inside the
main padding, so the available width is reduced before centering.

**The vertical Friends column is a Home-only grid.** `.home-sections:has(> .friends)` owns the
two-column 12rem-plus-content grid; the shared `.home-sections` stays a full-width flex column.
Listings, Recent and every Discover page reuse that wrapper without a friends section, so an
unscoped grid leaves an empty first column and shifts every carousel right.

**The topbar height is 56px and the rail is 248px.** Primary nav and sidebar text is 14px; the
brand, search, “The Exchange”, and currency value are 16px so the header reads slightly larger
than the body UI. Sidebar icons are 22px with a 16px icon-label gap; action controls are 40px
high. At `64rem` the topbar becomes a two-row grid with search and primary nav below; at `56rem`
the rail becomes a `<details>` block. Keep those breakpoints in sync with screenshots. The action
group has one spacing rhythm: “The Exchange” carries no extra end margin, and its own padding
matches the currency trigger's, so text-to-icon gaps measure 24px at 1440 and 20px on mobile.

**A closed mobile rail must stay visible when the viewport returns to desktop.** Current browsers
hide closed `<details>` content through `::details-content { content-visibility: hidden; }`. The
desktop media query overrides that with `content-visibility: visible` and keeps the older
`display: flex` fallback for engines that hide the content child directly. Removing either rule
can leave a permanently blank sidebar. With the details closed on desktop, Chromium's
accessibility tree still exposes the rail links; preserve that when changing the override.

**Active sidebar state is weight plus a filled icon.** `aria-current="page"` and focus/active
switch the label to 700 and lift the icon to `--color-text`; the icon's soft-fill layer uses
text at 20%. There is still no filled row background, color accent, or bar. Hover lifts the icon
and leaves the fill clear. The settings button gets the same fill while its panel is open.

**The search field is a pill with a visible boundary.** Its fill is `--color-surface` and its
border is `--color-control-border`; keyboard focus switches the border to `--color-accent`, with
no outer ring. The visible `<label>` is screen-reader-only and the placeholder repeats "Search".
The topbar, page and Exchange searches share the same `.search` form: a 40px pill, a left icon
submit button, and a red clear button at the right edge that appears only when the field has text.
The clear/Escape/`/` binder in `carousel.js` sits after the carousel IIFE, not inside it, so it
still runs on pages where the Recommended wall returns early. Keep it outside that early return.

**Every dropdown shares one control and panel surface.** Exchange filters, profile selects,
settings, profile actions and the bio font picker use 40px triggers, the site `--radius`, a
`--color-control-border`, one inset top highlight and the same gradient fill. Open triggers switch
the border to `--color-accent` and flip the caret. Panels use the same gradient, a 1px border, 4px
padding and a soft canvas-toned shadow; options are 40px with a hover wash and a check mark when
selected. Exchange filters, profile selects, settings and profile actions keep native Popover
behaviour. The bio-font picker is native `<details>`, so its outside-click/Escape close is the one
piece of dropdown script in `carousel.js`; keep that document-level listener.

**Roboto is the interface family; Builder Sans is used only for the menu balance amount.** Builder
Sans is loaded from a local OTF, not a CDN, and is intentionally not a general second UI font. The
balance's tabular-looking number is the only place it appears. Resist applying Builder Sans to
headings. The additional bio fonts are user content choices only; they must not leak into the
interface, headings, or controls.

**Inline SVG shell icons use the 24px outline sheet in `templates/icons.rs`.** Each has a
`<g class="icon__fill">` soft-fill layer and an outline at 1.6 stroke; active/focused rows set
`--ic-fill`. The design rail's folder, layers, tray and chart glyphs come from the same sheet.
Formatting, arrows, search and close glyphs keep their Phosphor utility geometry.
All icons are decorative (`aria-hidden="true"`, `focusable="false"`) and never create network
requests. An icon-only link must carry its own `aria-label`; a visible icon paired with a label
remains hidden from assistive technology. Do not replace these with an icon font or sprite.

**Brand marks are separate from UI icons.** They live in `static/brand/`; `DefaultPack.svg` is
the engine icon sheet and is not a website source. Use `logo.svg` and `wordmark.svg` inline so they
stay first-party and inherit `currentColor`; never route them through a CDN or icon sprite.

**Targets are at least 40px for primary UI, with 24px permitted only for the dense legal links.**
The 40px standard still applies on mobile; do not collapse the search, topbar actions, or sidebar
rows to text height to fit a narrow viewport. At `30rem` spacing tightens before target height
does.

**Reduced motion is handled globally, and forced colors has an explicit focus override.**
Interactive motion must remain under the 200ms budget and must have a non-motion state. Ambient
loading motion is the deliberate exception: the placeholder glint uses `--duration-glint` and
starts and ends fully outside the clipped field, so the reduced-motion clamp leaves it invisible
rather than flashing. Do not reuse that long duration for hover or navigation feedback. Test both
modes if the interaction changes.

## Content and navigation

**The topbar labels live in `crates/decay-web/i18n/en.toml`; the templates consume key names.**
The catalog link is “Catalog” (`nav.catalog`) and points at `/catalog`. The topbar search form
submits to `/search`, which is mounted to the same catalog query reader as `/catalog?q=`: there is
one search implementation, not a second index. `/exchange` is a permanent redirect to `/catalog`,
not a second storefront, and the old exchange pages are deleted. `/listings` is mounted and says
what it does not have. `/games/{id}` answers a real 404 rather than redirecting
to a placeholder name.

**The user profile is account data, not a placeholder shell.** `/users/{number}/{handle}` reads the
account row, redirects a stale handle to the canonical one, and answers a real 404 for a number that
names no live account. The page shows the chosen display name and handle, real friend, mutual,
follower and following counts from the friendship and follow tables, and a presence line only when
the presence ledger has a live row. Friend, follow and unfollow are CSRF-bound forms; the Message
control is gone because there is no messaging. The Design tab lists the owner's published assets
from the catalog, and an empty tab or profile says so instead of painting a placeholder identity.

**The self-profile bio is a local-only editor state, not a save flow.** User `1` gets an Edit button
that becomes Confirm and reveals a curated font picker plus Bold, Italic, Underline,
Strikethrough, bulleted/numbered lists, and left/center/right alignment. The bio
is a `contenteditable` region that starts read-only with "No bio yet."; entering edit mode hides
the placeholder without focusing the text, and Enter inserts new lines in an otherwise empty
bio. Confirm keeps the formatted text, font, and alignment in the DOM but returns the panel to
read-only; a refresh renders the empty server placeholder again. Paste is forced to plain text,
and an empty bio restores the read placeholder.

Font and alignment are whole-bio choices stored as `data-bio-font` and `data-bio-align`, not
per-selection `execCommand` state. Chrome's alignment commands write inline styles, which the
`style-src 'self'` CSP blocks. Inline formatting commands run with `styleWithCSS` false so they
produce semantic tags (`b`, `i`, `u`, `strike`, `ul`, `ol`) instead. The font picker is a native
`<details>` summary with 8 options; the current label previews the selected face. All fonts are
self-hosted with content-hashed URLs and OFL licenses. Formatting controls use visible
`--color-button` fills; edit mode must not add a border highlight or a toolbar divider. The
toolbar sits above the bordered bio panel so the panel keeps the same size in both modes; the
text area is three lines tall by default and grows one line per line of content instead of
scrolling. The behavior lives before the Recommended early return in `carousel.js`, because
profiles have no Recommended list.

**The self-profile display-name and username pencils exist only while editing.** Each pencil sits
immediately after its text inside a `.profile__field` and is absolutely positioned, so it never
changes the line height or adds a vertical gap between the name and handle. The buttons are hidden
by default and revealed by the `profile--editing` class that `setEditing` toggles on the profile
section alongside the bio toolbar. Each opens a native popover (`profile-display-name-prompt`,
`profile-username-prompt`) sized `min(20rem, 88vmin)` square, centered with `inset: 0; margin:
auto`. Inside, the title sits at the top with its description directly below, the field is
centered in the remaining space, and Cancel/Confirm are pinned to the bottom; there is no separate
field label because the title names it. The field is a searchbar-style pill (canvas fill, border
color shifts on focus, no outline) and all text is center-aligned. Cancel and Confirm both dismiss
via `popovertargetaction="hide"` and do not save yet.

**The self-profile country and age band use a third edit-only pencil on the meta row.** It opens a
same-square options popover (`profile-meta-prompt`) with no text field: two exchange-style
dropdowns backed by visually hidden radios, listing all 195 countries and Roblox's teen/adult
bands (`13–15`, `16–17`, `18–20`, `21+`). Each dropdown menu is its own native popover anchored to
the trigger button, so it draws in the top layer instead of being clipped by the square panel,
never changes the panel's layout, and scrolls internally; the panel itself never scrolls. While
any profile prompt is open, `html` sets `overflow: hidden` so the page behind cannot scroll.
Choosing an option updates that dropdown's value label and closes the menu; the visible profile
meta is not saved, matching the other local-only popovers. Opening a menu focuses its checked
radio and scrolls the visible checked label into view; scrolling the hidden input instead leaves
the last selected option clipped by the panel edge. Typing builds a short-lived prefix buffer that
selects and highlights the first matching option (`u` then `nited K` reaches United Kingdom);
Enter closes the menu.

**The character editor at `/character` is a server-rendered form.** It reads the signed-in
account's saved look and writes it back with a CSRF field, an `expected_revision` for conflict
detection, a body selector, a fit field per declared channel, and a tint field per channel. A
signed-out reader gets a sign-in link instead of the form. A signed-in page also mounts one external
WebGL2 module, `avatar.js`, which draws the selected BodyA/BodyB preview bundle from
`/static/models`; it is hidden on narrow viewports and when `saveData` is set, and it adds no WASM,
inline script or third-party request. The form remains the editor of record, the wardrobe picker is
still absent, and fit/tint values are saved without deforming the preview. Do not describe a
three-column shell or loading tiles that do not exist.

**The exchange shell is deleted; `/exchange` permanently redirects to `/catalog`.**
The six category pages, the forty-eight empty tiles, the eight filter popovers and the
generated edge pages are gone, along with their route entries, because the catalog is the
one place assets are listed. The topbar link is `nav.catalog` and points at `/catalog`.

**The settings menu uses the native Popover API, not JavaScript.** Signed in, the topbar shows the Catalog link and the gear, never the person's name and never a separate sign-out link: a name is not a destination, and a sign-out link beside the gear is a second control for something the menu already holds. The button has `aria-label="Settings"` and `popovertarget="settings-menu"`. The right-aligned panel starts with the account's name as a muted label, then four 40px rows in this order: "Debucks" -> `/transactions`, "Buy Debucks" -> `/store`, "Settings" -> `/settings`, and "Sign out" -> `/signout`. `/signout` answers a GET by ending the session immediately; there is no confirmation page. This gives click/keyboard toggling, outside-click light dismissal, and Escape dismissal without script. Anchor positioning places the panel under the gear where supported, with a fixed top-right fallback. Do not replace this with `<details>` (no light dismissal) or add JavaScript just for dismissal.

**The home carousel is progressively enhanced.** Favourites sits above Friends and Recent below
Friends; both are native horizontal scroll-snap lists of real catalog cards, and a rail with
nothing to show is one sentence rather than a card that points nowhere. The Favourites heading
links to `/discover/favourites`, and Recent to `/catalog?sort=recent`, each with a trailing
right arrow like the sidebar. `static/carousel.js` adds mouse/pen drag, click suppression, and
arrow paging; touch scrolling, keyboard scrolling, and every link work without it. Keep the
`[data-carousel]` hooks and `carousel`/`catalog__card` classes generic for future rails. The
`[data-drag]` rails re-read their row/column axis from a `ResizeObserver`, because the friends
and market lists switch orientation without a reload. Both axes share the carousels' release
physics: speed over the last 100ms projects 150ms ahead before snapping, so a vertical flick does
not stop dead at the next row. Do not add autoplay, looping, inline handlers, or another script
without revisiting the 10 KiB asset budget.

**`/listings` is a permanent redirect to `/catalog`.** The eight empty rails were a second,
game-shaped catalogue that no longer exists. The path and every `/discovery/{section}` wall answer
with a 301 to the one real list, and the origin no longer renders a listings template at all.

**The home Recommended section is gone.** It rendered a heading and an empty sentence for a game
catalog that does not exist, so the home page now ends at the real Recent asset rail.
`/discover/recommended`, `/discover/popular`, `/discover/trending`, `/discover/promising` and every
`/discovery/{section}` URL are permanent redirects to `/catalog`. If a real recommendation source
lands, render it through the catalog card shape rather than restoring a game wall.

**Discover and recent resolve to real pages or redirects.** `/discover/favourites` is the
signed-in account's saved assets, newest first, with a signed-out sentence and an empty sentence;
saving and unsaving is a CSRF-bound form on the asset page. `/recent` permanently redirects to
`/catalog?sort=recent`, and every other `/discover/*` or `/discovery/*` path redirects to
`/catalog`. The rail's Discover section now offers Favourites only; there is no Popular, Trending,
Promising or Recommended row pointing at a wall that renders nothing.

**Game cards put the tier at the far right of the title row.** The five tiers are Legacy, Light,
Standard, Heavy, and Extreme, cycled across the placeholder cards in that order. The muted 12px
tier mirrors the right-aligned player count in the metadata row and has a screen-reader-only
“Tier:” prefix. Keep the names externalized rather than using per-tier colors. Art frames and
friend avatars are borderless; do not reintroduce decorative borders or hover border-color
transitions. Keep the `:focus-visible` outlines for keyboard users.

**The desktop friends column pins its bottom cut while it sticks.** Above `64rem`,
`.home-sections > .friends` is a 12rem sticky column capped to the viewport. Its normal top is
`--space-7` below the sticky offset, so a scroll-driven `friends-reveal` animation grows
`max-block-size` by `--space-6` over the first 32px of page scroll. That growth exactly matches the
rise into the sticky offset: the bottom edge stays at the same y while a little more of the next
avatar is revealed. Keep the normal and animated caps in step; a fixed height brings back the jump.
The row layout at `64rem` and below has no cap or animation.

**The home friends strip is real rows, capped at 14, and non-scrolling.** It server-renders the
signed-in account's accepted friends from the friendship table, or one sentence when there are
none and another when nobody is signed in; a pending request is only a link to `/friends/requests`.
There are no blank-avatar placeholders, no invented “Display Name”, and no fake user-plus control.
Items use a fixed 0.75rem gap and the same `clamp(3rem, 8vw, 6rem)` starting width as their avatar
circles. `static/carousel.js` measures how many fit on one row, hides the rest, then lets the
visible items grow equally so their outer edge matches the Recent section exactly. The no-JS
fallback wraps. Below `56rem` it uses a larger 5rem minimum per item, so phones show fewer, bigger
friends. Do not turn it into a carousel or hide labels.

**Sidebar highlighting is exact-path matching.** The helpers compare `current_path == Some("/...")`.
Unknown paths therefore produce no active item, and nested product paths would not inherit their
parent. If nested routes are added, change the matcher deliberately and add a test for both the
parent and the unknown-path case.

**The mounted surfaces are the product, not a shell.** `config/development.toml` has
`features.surfaces = []`, but the public router mounts the home page, the browsable catalog and
asset pages, a profile page backed by account rows, the character form, friends and favourites,
settings, the signed-in account APIs, the eight empty game rails, the five empty discovery walls,
canonical user/game redirects, probes, assets, robots and the 404 fallback. `/exchange` is a
permanent redirect to `/catalog`. A styled 404 with no current rail item is the expected result for
an unmounted path; add the surface to `PublicSurface` and mount it rather than special-casing the
404.

## Reference material

**The design extracts live in `C:\Users\kenny\Documents\design-extract-output`.** They contain
Roblox, YouTube, and partial Epic Games material: tokens, CSS variables, layout notes, motion
samples, and screenshots. Treat them as reference for hierarchy and density, not as assets to
copy. Brand marks, custom artwork, and proprietary fonts from those sites stay out of this tree.

**The Epic Games extraction is incomplete.** `store.epicgames.com` returned a Cloudflare challenge
during capture. Do not cite missing Epic values as if they were measured; rerun capture if that
part of the reference is needed. Roblox and YouTube extracts are complete enough to compare
spacing and type behavior.

**`Decay Website Directives for a Perfect Website.md` is the product constraint, not a mood
board.** It is the source of the accessibility, budget, and restraint rules above. Read it before
proposing visual expansion, and read `spec/budgets.toml` before adding tokens, assets, or new
client-side behavior.

## Deployment

**Cloudflare is the edge, not the application origin.** The zone `d8.ie` is active, the apex and
`www` are Pages custom domains, and the **dynamic prefixes are Worker routes** on `decay-router`
(`scripts/sync_worker_routes.py --apply`, 21 patterns) so signed requests reach the origin while the
static tree stays on Pages. `ORIGIN_SECRET` equals `DECAY_EDGE_HMAC_KEY`; `origin.d8.ie` refuses an
unsigned request with 404, so the Worker is the only way in. A stopped origin is R-DEGRADE's answer,
not Cloudflare's: `/login` is a 503 and `/`/`/home` are the copy shells from `decay-public`.
Workers cannot run the Axum binary; Cloudflare Containers would need Docker and a paid plan.

**`d8.ie/status` is the outside view.** `decay-watch` (cron every fifteen minutes) probes
`origin.d8.ie/healthz` and the newest dump's age and writes `decay-public/health/latest.json`. It
records an outage; it does not alert anyone, because the free plan has no HTTP health-check product
and no notification on a Worker's own probe.

**R2 is enabled and split by trust boundary.** `decay-public` holds the rendered capture, release
and docs assets and the monitor's health record; `decay-private` is reserved for user media,
uploads, exports and shard census snapshots and holds nothing; `decay-backups` holds the encrypted
Postgres dump. All three are Standard storage and `r2.dev`
public access is disabled. The S3 credentials have completed a real PUT/GET/DELETE round-trip in
every bucket, so the endpoint and keys are proven, not assumed.

**R2 is not a live shard registry.** The shard directory is platform presence with a seconds-long
TTL; `decay-private/shards/` is only the 30-day export of census snapshots. Do not make a shard
heartbeat depend on R2, and do not make the website a shard dependency.

**R2 has a free allowance, not a hard cap.** The subscription is `R2 Paid` at a `$0` fixed price.
Stay inside 10 GB-month Standard storage, 1M Class A operations and 10M Class B operations. Do not
enable Infrequent Access (no free tier, 30-day minimum), versioning or replication while the
account must remain at zero. R2 has no spending limit; lifecycle rules and a pre-upload quota check
are the guardrails.

**R2 holds the rendered site and the sealed dump, never user media.** `scripts/publish_site.py`
renders, checks `[zero_spend.bucket_caps]`, PUTs the content-addressed objects, writes
`site/manifest.json` last, then prunes stale `site/` keys and reads the manifest back
byte-for-byte. `data.bat backup` uploads the encrypted archive to `decay-backups/postgres/` through
its own bucket-scoped key (`data/env/r2-backup.env`); `decay-private` stays at zero. The guard
enforces a per-bucket cap instead of "every bucket is empty".

That dump is a **second** copy, not the off-account copy `R-ONLY-COPY` owes: the same vendor serves
these bytes and the edge. The key is not write-only, because R2's finest bucket scope is "Object
Read & Write" - what it buys is that it cannot see the site's buckets, the zone or the Workers.

**Cloudflare credentials live in `website/.env.cloudflare`, which is ignored and restricted to the
current Windows account with `icacls`.** The website binary does not read that file. Never copy its
values into `AGENTS.md`, source, logs or a committed config. The token was shared in a chat transcript, so rotate it after the deployment is
stable and update only the ignored file.

**Ship with `ship.bat`; never build over a running origin.** `target/debug/decay-web.exe` is a hardlink to
`target/debug/deps/decay_web-<hash>.exe`, and the running process holds it open, so `cargo build -p decay-web`
fails after about seven seconds with `failed to remove file ... Access is denied`. `ship.bat` copies the current
binary to `tmp/ship/`, stops only the origin (then `data.bat start` skips the running database and tunnel),
rebuilds, restarts and puts the copy back if the build fails. It never uses a second target directory: a cold
`target/test-run` rebuild is the five-minute build, and that directory exists only for tests that must run while
the origin holds `target/debug`. `ship.bat static` publishes the checked-in edge tree through
`deploy_pages.sh`; no page generator runs in that path. `ship.bat status` compares live bytes with the tree,
because a stale Pages deployment still answers 200.

**Pages overrides `Cache-Control` on every static file.** `_headers` gets 60 seconds on HTML, but Cloudflare Pages
serves each asset with `public, max-age=14400` (four hours) no matter what the file says, so an unversioned
`/site.css`, `/focused.css` or `/viewer.js` keeps the previous deploy's bytes in browsers and at the edge. A deploy
then looks half-applied: the old stylesheet hides a settings tab, the old `viewer.js` leaves a signed-in visitor with
the signed-out bar. The checked-in edge documents carry `?v=<sha8>` on those URLs, and the origin serves
`focused.css` and `product-theme.css` from the content-addressed asset store, so a deploy changes the URL. When a
shared stylesheet or script changes, update its `static/` source, the edge copy, and the `?v=` in every document that
loads it; `check_pages.py` fails a copy that differs from its source.

**A refresh chain only says "signed out" when something presents it.** `POST /v1/editor/device/refresh` is that
place: it rotates the chain and answers 401 once the chain is revoked, reused or past its 90 days. Without it the
editor had no path to learn that "sign out everywhere" or erasure had happened. `DeviceFlow::revoke_all` also spends
every code the account approved but never collected - otherwise the editor's next poll would have minted a fresh
chain for an approval that was supposed to die with the sign-out. The settings list and `/v1/me` count only live
chains, so an expired one is not reported as a signed-in editor.

**The account export is one query and one attachment.** `/settings/export` is a GET on the signed-in session that
returns `decay-export-<user_number>-v1.json` with `Content-Disposition: attachment`, `no-store` and `nosniff`, and a
303 to `/login` when there is no session, so it needs no CSRF token. `data/export.rs` builds the document in a single
parameterized `jsonb_build_object` read, so no table is queried through string arithmetic and the parts cannot
disagree about which account they describe. It carries only what the account owns: the account row, identities, the
avatar look with every retained revision, presets, published assets with versions and dependencies, favourites,
friendship and follow edges in both directions, experiences, storage objects and reservations, and browser sessions
and desktop chains by their public fields. Credential hashes, session hashes, recovery-code hashes, device request
codes, audit rows and the budget/idempotency tables are deliberately absent, and
`an_account_export_carries_owned_rows_and_no_credentials` asserts those strings never appear in the document. The
other person in a social edge is named by handle and number, never by internal id. `EXPORT_VERSION` is part of the
envelope so a reader can refuse a version it does not know. Asset bytes stay in the content store: a version carries
its content hash, size and manifest rather than a copy of the file.

**Erasure is one delete, and a drill proves the cascades.** `Accounts::erase` removes `web_session` rows first, because
`subject_pseudonym` is text rather than a reference, then deletes the `account` row; every other owned row leaves
through `ON DELETE CASCADE`. `f23_erasing_an_account_leaves_no_owned_rows_and_no_orphans` populates every
account-owned table through the real schema, erases, and then asks the catalogue itself for each single-column foreign
key pointing at `account`, asserting no row still names the id. It finishes by checking every foreign key in the
schema for orphans, so a table added later without a delete rule fails the drill instead of leaking. The one exception
was `user_number_redirect`, whose reference was `NO ACTION`, which made erasure fail outright for any account that had
ever moved number; `0019_erasure_integrity.sql` gives it the cascade the rest already had. Content-addressed rows are
released rather than deleted: deleting the last reference to an `avatar_look` sets `reclaim_after` seven days out, and
a look another account still wears keeps it at `NULL`. `audit_log` rows stay, because the chain is append-only and
carries no account foreign key; the caller appends one entry naming the pseudonym instead.

**Retention runs on a timer, not on a page view.** `maintenance.rs` holds one bounded pass (`sweep_once`) and the loop
`serve` starts beside the listeners, every `SWEEP_INTERVAL` (30 minutes), on the same shutdown signal. The pass
deletes only rows whose window has already closed, so a second run in the same second removes nothing: looks, stored
objects and content objects past their seven day grace that nothing still names, plus browser sessions that expired or
were revoked, device codes and launch codes that lapsed, and presence heartbeats whose TTL passed. It reports the
counts in one log line and as `decay_retention_swept_total`. Every window is in Unix seconds, which is why
`0020_content_window_units.sql` exists: 0019's release trigger wrote milliseconds, so a released content object would
never have come due. A sweep error is logged and retried on the next tick rather than stopping the loop. The pass
returns immediately when no database is configured, because the in-memory stores keep no windows.

**A new product page is not live until the edge knows about it.** `http://edge::DYNAMIC_PREFIXES` is the canonical list
of paths the origin answers, and three copies of it have to move together: the Worker's own list in
`deploy/cloudflare/worker/src/index.js`, and the link allowlists in `scripts/check_pages.py` and
`scripts/cloudflare_guard.py`. Miss the Worker copy and the path silently renders the static 404 shell, because the
Worker serves any path the manifest does not name from its fallback; miss the zone route and the request never reaches
the Worker at all, which is how `/catalog` once shipped returning 404 while the origin answered 200. `sync_worker_routes.py
--check` compares the zone's routes with the canonical list, and `--apply` creates the missing `d8.ie<prefix>*`
patterns; both need `CLOUDFLARE_API_TOKEN`, and the Worker itself is uploaded separately from the Pages deployment that
`ship.bat` runs.

**A static page must not paint the account chip it cannot know.** Pages documents ship the signed-out chip, so a
signed-in visitor used to see "Sign in" on every navigation and watch it swap. `viewer-hint.js` reads the readable
`decay_viewer` hint before the body paints and sets `data-viewer="pending"`, which hides the chip; `viewer.js` reveals
it when `/v1/me` answers, or after three seconds so a dead origin leaves the honest signed-out chip instead of an empty
slot. The hint script is inserted before the chip in every checked-in edge document and must stay versioned; a
signed-out visitor has no hint, so nothing is hidden and no request is made.

**Profiles are the account, not a shell.** `/users/{number}/{handle}` is rendered from the `account` row, with the
number assigned by `0011_user_number.sql` in creation order and never re-used; `/users/{number}` and a stale handle
redirect to the canonical URL, and `/users/me` reads the number from the session. The origin rail and the static rail
now describe the same thing - same sections, same order, no `open` attribute, Profile always `/users/me` - because two
rail definitions were how Home and a profile ended up with different sidebars.

**A garment is a region of the body, not a model of its own.** `decay/tools/avatar/cook_wardrobe.py` builds each of the
five launch garments from `BodyA`'s own faces: the region is a predicate over body space, the piece is those faces
pushed out along the vertex normal by 6-10 mm, and it carries the body's skin weights and UVs. The same *vertex index
set* is then used for `BodyB`, so the two fitted files are one garment with correspondence rather than two things that
happen to look similar, and the cooker refuses a body whose vertex count differs because identity correspondence is
the only mapping it can defend. `assets/catalog/garments.txt` pins the id, channel, both files, both hashes and both
byte counts, and `cli::FIRST_PARTY_GARMENTS` carries the same numbers, so the engine, the cooker and the website
cannot disagree about what the wardrobe contains.

**The wardrobe is written by `seed-catalog`, not by the flush.** `decay-web seed-catalog` writes the eight
`wear_channel` rows (they mirror `data::avatar::CHANNELS`, so a channel a look may name is a channel the catalogue can
describe), the `body` and `wearable` kinds, the two bodies and the five garments, every statement `ON CONFLICT DO
NOTHING` so a second run writes nothing. It also creates the platform account when the database has none, with the
same id, pseudonym, handle, role and key `schema-flush --apply` writes, but it never closes an account and never moves
one out of number 1. Production had no platform row, so `/users/1/decay` was a 404 and every garment insert failed on
`asset_account_id_fkey`; the seed now says which case it found and what it wrote.

**The wardrobe form is the saved record, one select per channel.** `/character` renders a `slot.<channel>` select for
every channel that ships an item, posting `uuid@version`. `apply_form` accepts a pin only when `first_party_garments()`
names that id in that channel, and the refusal says which rule broke: "names an item the platform does not ship", or
"which is worn in hat". An empty value takes the item off, and a channel with no shipped item is absent rather than an
empty select, because a control whose only answer is "nothing" teaches the visitor that the wardrobe is empty when it
is the channel that is. DT-13 is why the form offers the shipped five and not a catalogue query: first-party catalog
only at launch, and a creator's mesh is a later ratified lane.

**Two traps this slice hit.** The page contract compares `static/site.css` with its deployed copy byte for byte, so a
stylesheet edit has to be copied to `deploy/cloudflare/edge/site.css` before `check_pages.py` passes. And
`clippy::too_many_lines` at 100 lines applies to the `maud` page functions: the fix is to lift a fieldset into its own
function (`fit_fieldset`, `wardrobe_fieldset`), never an allow.

**The catalog can put a garment on.** Its pages listed the platform's own garments and then dead-ended: a person could
read the facts and nothing else. `POST /catalog/{id}/wear` turns a shipped garment's page into the shortest route to
wearing it - one click, no trip to the editor first. It is an ordinary look save carrying the revision it just read,
retried once on a conflict, so a click here cannot silently overwrite an edit in another tab; two conflicts send the
person to the editor, which shows the current look. The form appears only when the asset's id is one of
`first_party_garments()` and somebody is signed in, so the button never names something the platform cannot wear.

**A worn piece can be adjusted.** The record has always carried `Adjust` (offsets in millimetres, rotations in
millidegrees, scale in per-mille, bounded at ±250 mm, ±180° and 0.5×–2×), and nothing has ever set one. Each worn row
on `/character` now has an `adjust.<channel>` field taking `tx,ty,tz,rx,ry,rz,scale`; the server refuses one without a
piece, refuses an axis past its bound by name (`adjust.shirt offset[1]`), and stores nothing for a neutral value, so a
record only carries an adjustment somebody actually made. The island bakes the transform into the garment's vertices
about the piece's own centroid, so a rotated hat turns on the head instead of swinging around the body origin. The
script budget rose to 15.5 KiB and both the code constant and `spec/budgets.toml` say so.

**A profile draws the person.** The island existed only on the editor, so everyone else saw a banner and a name. `AvatarStage`
now carries exactly what the island needs - the body, the bodies it can switch between, and the worn garment previews
per side - and one `avatar_stage` helper renders it on both `/character` and `/users/{id}/{handle}`. The editor builds it
from its wardrobe rows, the profile from `AvatarStore::load`; an account with no look gets no empty canvas, and a store
that cannot answer logs and shows no viewer rather than failing the page. The chosen garment previews come from the
`avatar_stage_for` path, which matches pins against the first-party list, so a look can only ever draw garments the
platform ships.

**A look can be gone back to.** The store has always trimmed five revisions per account and nothing read them. `POST
/character/revisions/{revision}/restore` does, through `AvatarStore::revision_look` (a decode in memory, an
`avatar_revision`/`avatar_look` join in Postgres), and restores by *saving* the old bytes as a new revision rather than
rewinding the counter - the history stays append-only, so one page's `expected_revision` can never be true again, and a
stale tab conflicts exactly as it does for a normal save. The editor lists every retained revision but the active one,
newest first, because restoring what is already worn would only add a revision of the same bytes. The registry is 66
surfaces now.

**A look can be named and worn again.** `POST /character/presets` snapshots the *stored* look rather than the posted
form, so a half-typed edit can never be captured; `POST /character/presets/{id}/apply` reads the preset's look through
`AvatarStore::preset_look` and saves it with the revision the page rendered, so two tabs produce the same 409 the
editor does instead of a lost edit; `POST /character/presets/{id}/delete` removes the pointer. A preset stores a hash,
never a copy, so both stores implement `preset_look` as a read: memory decodes the shared look row, Postgres joins
`avatar_preset` to `avatar_look`. Ten per account, private by default, and a full list is a refusal that names the cap
rather than replacing something. The three routes joined the registry (`mounted_surfaces` 65) and the budget moved
with them.

**The island draws the wardrobe it offers.** `decay/tools/avatar/export_wardrobe_preview.py` writes one decimated,
unskinned preview per piece per body into `static/models/wardrobe/` (10 files, 306 KB), reusing the cooker's region
predicates and builder so a preview cannot disagree with the piece it previews. `AssetUrls::wardrobe_previews` maps
`<slug>_<a|b>` to an immutable URL, the page emits `data-garments-a`/`data-garments-b` as space-separated URLs for the
worn pieces, and `avatar.js` parses each bundle with the same GLB reader it uses for the body and pushes the garment
primitives into the body's draw list - they share the body's space, so they share its centring and scale, and a slot
change reloads immediately instead of waiting for a save. A garment with no preview bundle is simply left out of the
attribute, so a deployment that lacks the files draws the body alone. `static_total_bytes` is now 2 MiB (measured
1,262,645) because ten preview bundles do not fit in one; `single_asset_bytes` is unchanged and the largest piece is
153,788.

**The signed-in journey is drilled against production, not assumed.** `scripts/drill_live.py` walks the deployed
surface with a real session and erases what it made: the `/welcome` gate, `/home`, the editor and its wardrobe, a save,
the reload, `/v1/character`, the profile, the catalog, friends, settings and erasure - fourteen steps, all green on
2026-11-25. `scripts/provision_drill.py` writes the account and session rows the Discord callback would write, because
signup is Discord-only; it uses `recently_authenticated` because erasure refuses a merely `authenticated` session with
a redirect to sign in again, and `--clean` removes every row it made. `scripts/audit_live.py` is the other half: it
crawls the public tree and prints every same-origin target that is not 200, reporting a redirect rather than following
it, because following `/auth/discord/start` once made the audit read Discord's own bundles as if they were ours.

**Four things the drill taught that the code did not say out loud.** Signup answers `405` to a posted handle and
password by design - Discord is the only way in - so no script can create an account through the site. A fresh
account is pinned to `/welcome` until it has a display name and a birth date, which is why `/character` redirected
there before the row was complete. The danger zone's confirmation is the literal word `delete`, not the handle, and a
wrong value re-renders settings with `400` rather than deleting anything. And a session pseudonym may carry only
ASCII letters, digits, `_` and `-`: a hand-written row with a colon makes every page answer `503` with "stored
pseudonym invalid" instead of signing the viewer in, which is a 5xx caused entirely by the row.

**What the live site still gets wrong.** The signed-out home page served by Pages still carries a fabricated
Favourites carousel (five invented games), a forty-card Recommended wall and placeholder friend avatars linking to
`/users/2/star`, which 404s. The honest rails exist in the origin template and in the renderer; the checked-in Pages
tree predates them and only `deploy_pages.sh` can replace it, which needs `CLOUDFLARE_API_TOKEN`. Until that credential
exists the live static home stays dishonest, and `/experiences` stays a 404 because the Worker's copy of the dynamic
prefixes has not been deployed either.

**A garment shows itself before anyone wears it.** The five shipped garments are catalogue rows with facts and
versions, so the only way to learn what one looked like was to sign in, wear it and open the editor. `AssetView.preview`
now carries an `AvatarStage` built by `preview_of` through the same `avatar_stage_for` helper the editor and profiles
use: the one piece on the platform's first body, with no store read behind it, so a signed-out reader sees it and a
deployment that lacks a preview bundle renders no stage rather than an empty canvas. The asset page is the third caller
of the island, and the live drill checks that page carries the piece (twenty-seven steps).

**The look saves itself as a picture.** The island could draw a look but nothing could take it away. The viewer now
carries a `Save poster` button, hidden until a frame exists, and `avatar.js` draws once more and reads that frame back
with `canvas.toBlob` - the read-back is why the context asks for `preserveDrawingBuffer`, which a browser otherwise
clears after compositing. Nothing in this project renders images on the server, so a poster is the only honest image of
a look: it is exactly the pixels the reader had. The button lives in `avatar_stage`, so the editor, a profile and a
catalogue page all offer it, and a deployment without the island shows no button rather than a dead one.
`javascript_bytes` moved to 17,408 (measured 16,490) and the whole-script total to 40,960, which is 279 bytes of
headroom: the next script change has to pay for itself.

**A piece can be on one side, and moving it mirrors it.** `Side` and `Look::mirror` have existed since the canonical
bytes were written, and nothing on the site could reach either: `apply_slot` built every piece with `Side::Both`, so no
look was ever a pair. Each worn row now posts `side.<channel>` (`both`/`l`/`r`, refused by name when it is neither),
and the save mirrors the adjustment when the choice crosses the body's own plane - `t_mm[0]` and `r_mdeg[1..2]` negate,
`t_mm[1..2]`, the twist and the scale do not - which is the same rule `Look::mirror` applies to a stored piece. The
side select therefore *is* the mirror control: there is no separate action, and a person who edits the numbers and
the side in one submit gets their numbers mirrored rather than silently kept in the old frame. The live drill is
twenty-nine steps.

**The surface is a studio, and its CSS had been fighting it.** The editor became a settings form while `site.css`,
`focused.css` and `product-theme.css` still carried the five-tab shell's rules; `.character__slot` sized a round slot
to 4.5rem, so each wardrobe row the form rendered was 72 px wide inside a 12rem grid column - the controls were there
and unusable. Dead CSS is a collision, not a reserve. `scripts/prune_character_css.py` drops any rule whose selectors
are all dead (a mixed list keeps its live selectors), which removed 32 rules and two empty media blocks and left no
`character__slot` reference anywhere. The page is a two-column studio now: the stage sticks beside the record, and each
channel is one instrument row carrying the adjustment and the side under the piece's name - and only when something is
worn. `docs/design/product-surface.md` states the theory: the body is the only image, every control is a field the
server reads, adjustments are physical units, the side is the mirror, bodies are bases with declared channels, and the
store states facts before it asks for anything. The public stylesheet is byte-identical to the local one (75,358
bytes) and the drill is still twenty-nine steps.

**The store knows what you are wearing.** A garment's page used to offer "Wear this" whether or not the piece was
already on the reader's look, and never named the channel it belongs to. `worn_here` answers both from the record -
`first_party_garments()` for the channel, `AvatarStore::load` for whether the account already wears the piece there
and whether its placement is adjusted - so a signed-out reader is told "Worn in Shirt" and a signed-in one "You are
wearing this in Shirt." It is the same look the editor renders, which is why the line cannot disagree with
`/character`, and a read that fails says nothing rather than guessing. The drill checks it right after wearing the tee
from the catalogue (thirty steps).

**One control, by element.** The house already had the treatment the reference sketches in `.textfield` - a fill two
steps above the canvas and an edge drawn as a two-stop gradient with `background-clip: padding-box/border-box` - but it
was applied by class and its edges were literal hexes, so a `<select>` in the editor looked like a different product
from the sign-in card. `scripts/apply_control_language.py` moved the edge colours into tokens (`--color-field-edge-*`,
`--color-danger-*`) and put the treatment on `select` and every typed input as element rules, with the chevron drawn
from two gradients so no literal colour rides along; the search pill's inner input is the one documented opt-out. The
editor's own control colours are deleted, the side choice is a segmented radio group (one tab stop, works without
JavaScript) instead of a menu, and the save sits in a dock beside the revision it writes. `site.css` is 81,634 bytes
and `docs/design/product-surface.md` carries the control-language section.

**Two halves, one stylesheet.** `ship.bat` says it plainly: the edge tree is checked in and no generator runs there. So
`/decay` is a Rust app and a hand-kept static copy of the same pages, and the copy is where a design change silently
fails to arrive. The tokens were the visible case - every static page linked `/assets/<frozen hash>/tokens.css`, so the
control tokens added for `site.css` did not exist on the other half and a `<select>` there kept its browser default
while the identical markup on `/catalog` looked finished. All eleven static pages now link `/tokens.css` by name, the
file is copied from `static/` by `deploy_pages.sh` before the gate, and `/profile` joined `DYNAMIC_PREFIXES` so the
short name reaches the origin instead of falling through to the static 404.

**The hash is a cache key, not an existence requirement.** A page rendered before a restart names the previous
generation's hash, and the store used to answer that with a 404 - an open tab lost its stylesheet exactly when a deploy
landed, which reads as "it shipped but looks unstyled". `AssetStore::lookup_any` resolves by path and the handler marks a
stale-hash answer `no-cache`, so the next navigation picks up the current hash.

**States are written per selector.** `a, b, c:hover` styles only `c`. `scripts/audit_css.py` now fails on that shape and
on a `var(--x)` that is never defined - the two defects that render silently, found in `site.css` on the same pass.

## The static face is rendered, not authored
`decay-web pages` writes `deploy/cloudflare/edge/` from the fragments under `pages/` plus the app's own
`topbar`, `rail` and `mobile_footer`. The tree used to carry eleven hand-kept copies of that chrome, so a change to
the rail reached the app and none of the pages — that is how the two halves grew different top bars while every gate
passed. One command now renders all of them, and `deploy_pages.sh` runs it before the gate.

The same command exports the asset store under `/assets/<hash>/` and prunes generations the store no longer has, so a
hashed URL in a page always exists at that hash. A hand-copied subset drifted a generation behind the document naming
it; the mirror cannot.

## A nav entry must be a page
`/fandoms` and `/disputes` were rail links whose only implementation was a `_redirects` bounce to `/home`; `/store`
and `/design` were top-bar links that redirected to `/catalog` or off the site entirely. They are gone from the
chrome, and the redirects stay for old URLs. A control that does not lead where it says is worse than no control.

## The home page is the account's page
`/home` painted forty invented experiences with "0 playing" and a "99+ friend requests" badge, while the origin's
own home said one honest sentence per empty rail. Nothing in the gate could see the difference: every link resolved,
every heading was right. The fragment is gone and `pages::write` renders `templates::home_body` with an empty view,
so the static copy is the page the origin serves a reader who is not signed in - by construction, not by upkeep.

`/home` and `/` are in `DYNAMIC_PREFIXES` for the same reason `/catalog` is: the page reads the friendship table and
the saved assets. The root gets an exact `d8.ie/` zone route; `d8.ie/*` would take the whole static tree off the
air. `sync_worker_routes.py` knows the difference, and `ship_status.py` now proves the live `/home` came from the
origin by its cache policy instead of comparing the snapshot's bytes.

The cache policy is per request. A home page rendered for a session cookie is `no-store` and never `public`: it
carries that account's friends and favourites, and a shared cache on the edge is shared with strangers. Presence of
the cookie decides, not its validity, because validation needs the database and a stale cookie still means the
reader expects their own page.

## The machine panel is a verb, not a window
`decay-origin panel` serves the operator page on `http://127.0.0.1:9002/`; `data\panel.bat` (or
`data.bat panel`) elevates and starts it. It is a verb of the service host because the thing that starts the origin
cannot be the origin: a stop requested from inside the process it stops is answered by a closing socket. That crate
already owns the SCM conversation (`install`, `uninstall`, `status`, `run`), so the lifecycle verbs live there and
`decay-web` keeps having no opinion about Windows services.

Loopback is not the whole guard. A page on any site can POST a form to `127.0.0.1` without reading the answer, and a
domain whose DNS was rebound to loopback can read one. The panel therefore checks the `Host` header on every request
(a rebinding page fails with 421) and requires the per-run token on every action (a cross-site form cannot read it),
and it rejects a POST whose `Origin` is present and is not the panel. The token is not a password and the port is not
a secret: the page is for the person at this machine, and it is never exposed by the tunnel.

Service actions follow `data.bat`'s order - database, tunnel, origin for start; the reverse for stop - and wait for
the target state with a per-service budget, because `sc start` returns before the origin has bound and "started"
would be a lie for the next twenty seconds. The backup button runs `data.bat backup` instead of reimplementing it:
the dump format, the key, the retention count and the R2 upload are that script's, and a second implementation would
drift the first time either changed.

## The live deployment's facts are in `../data`, not in this checkout

Every credential this project uses is entered once in `../data/config/providers.toml` and derived from there:
`.env.cloudflare` (the deploy scripts), `../data/env/r2-publish.env` (the publish worker),
`../data/env/tunnel.token`, and the `[auth.discord]` block edited into `../data/config/production.toml`.
`../data/README.md` is the full description of the three Windows services, their ports, the operator page, backups and
restore. Derived files are not hand-edited: the next `providers derive` overwrites them. Cloudflare's own state is
reconciled from `deploy/cloudflare/topology.toml` by `decay-provision plan|apply`.

A session that cannot find a token or a service name is usually one `ls ../data` away from both.

## The live cluster is `decay_test`, and it needs the migrations this build embeds

The origin service reads `../data/config/production.toml`, which points at `postgres://decay@127.0.0.1:55434/decay_test`
(service `decaypgtest`). A build whose schema has moved ahead of that cluster does not fail loudly: the route answers
503 and the log names the missing column. Measured 2026-11-30: `/v1/games/1/manifest` answered `503` with
`column "bundle_version" does not exist` until the embedded migrations were applied.

`python tools/migrate_live.py` is the one command (it parses `../data/env/decay.env` name by name, because one value is a
command line and sourcing the file splits it). `data.bat restart` also applies migrations before starting the origin,
so a fresh deploy goes through that path.

## A 404 from the head is a statement, not an outage

`/v1/games/<n>/manifest` answers `404 {"cause":"this game has no published head"}` for a game that exists but has never
had a manifest committed. The launcher distinguishes that from an unreachable site: `no-head` when the site answered
404, `offline` only when nothing answered. Reporting it as `offline` sent a person to check a working connection.

## Two places a new public route must be written twice

`PublicSurface::ALL` is a fixed-length array (`[Self; 75]`) with an explicit count and a test that compares
`ALL.len()` against a literal; adding a variant without bumping both is a compile error and a test failure that name
each other. `docs/gates/routes.tsv` is kept by hand beside the register, and `scripts/surfaces.py` joins the two both
ways - a mounted surface with no row fails as unclassified, and a row naming a surface that no longer exists fails too.
Neither `check.bat` nor `test.bat` runs that script, so a new route passes both and fails the gate only when someone
runs it; `scripts/surface_states.py --check` wants six state rows per surface in the same way.

Neither is generated. Adding a surface means editing the enum, the `ALL` array (and its count), the path match, the
handler's `.route(...)` call, and the `routes.tsv` row.
