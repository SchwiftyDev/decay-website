"""Build the whole edge tree from one chrome definition.

The player rail, top bar and footer are rendered from the markup captured in
scripts/templates/home.html, so no page can drift from Home's chrome. Pages
that would fetch data show the skeleton language Home uses. /design is the one
page with its own rail, built from the same components.

scripts/templates/*.html are snapshots of the Rust-rendered documents. This
script owns the static edge tree: copying a fresh Rust render into the template
folder and rebuilding is the whole update path.
"""

import html
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
EDGE = ROOT / "deploy" / "cloudflare" / "edge"
TEMPLATES = ROOT / "scripts" / "templates"
BRAND = ROOT / "static" / "brand"

HOME = (TEMPLATES / "home.html").read_text(encoding="utf-8")
EXCHANGE = (TEMPLATES / "exchange.html").read_text(encoding="utf-8")
CHARACTER = (TEMPLATES / "character.html").read_text(encoding="utf-8")

MAIN = re.compile(r'<main id="main"[^>]*>.*?</main>', re.S)
CAROUSEL_SCRIPT = re.compile(r'<script src="/assets/[0-9a-f]+/carousel\.js"[^>]*></script>')
CAROUSEL_HOOKS = (
    "data-carousel",
    "data-friends-list",
    "data-profile-bio",
    "data-profile-select",
    "data-recommended-list",
    "data-search",
)

BANNED_PHRASES = ("in this build", "is invented", "rather than", "deliberately", "seamless", "elevate")
RETIRED = ("experience", "creator", "connection")
WRITTEN: set[str] = set()


def take(pattern: str, text: str, label: str) -> str:
    found = re.search(pattern, text, re.S)
    assert found, f"{label}: anchor missing"
    return found.group(0)


BRAND_HTML = take(r'<a class="brand".*?</a>', HOME, "brand")
GEAR_SVG = take(r'<svg class="icon-button__icon".*?</svg>', HOME, "gear")
HEAD_HTML = take(r"<head>.*?</head>", HOME, "head")
CAROUSEL_TAG = take(
    r'<script src="/assets/[0-9a-f]+/carousel\.js"[^>]*></script>',
    HOME,
    "carousel script",
)
RAIL_HTML = take(r'<aside class="rail".*?</aside>', HOME, "rail")
RAIL_FOOTER = take(r'<footer class="rail__footer">.*?</footer>', RAIL_HTML, "rail footer")
RECENT_CARD = take(r'<div class="recent">.*?</div>', RAIL_HTML, "recent card")
TOGGLE_ICON = take(r'<svg class="rail__toggle-icon".*?</svg>', RAIL_HTML, "toggle icon")
HEADING_ARROW = take(r'<svg class="rail__heading-icon".*?</svg>', RAIL_HTML, "heading arrow")



ICON_ALIASES = {"/friends": "/connections"}
DESIGN_ICONS = {
    "projects": '<svg class="rail__link-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false"><g class="icon__fill"><path d="M3.5 7a2 2 0 0 1 2-2h3.8a2 2 0 0 1 1.5.7l1.1 1.3h6.6a2 2 0 0 1 2 2v8.5a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z"/></g><path d="M3.5 7a2 2 0 0 1 2-2h3.8a2 2 0 0 1 1.5.7l1.1 1.3h6.6a2 2 0 0 1 2 2v8.5a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z"/></svg>',
    "assets": '<svg class="rail__link-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false"><g class="icon__fill"><path d="M12 3.5l8.5 4.5-8.5 4.5L3.5 8z"/></g><path d="M12 3.5l8.5 4.5-8.5 4.5L3.5 8z"/><path d="M3.5 12l8.5 4.5 8.5-4.5M3.5 16l8.5 4.5 8.5-4.5"/></svg>',
    "publish": '<svg class="rail__link-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false"><g class="icon__fill"><path d="M4 14.5V18a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-3.5z"/></g><path d="M4 14.5V18a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-3.5z"/><path d="M12 14V4M7.5 8.5L12 4l4.5 4.5"/></svg>',
    "insights": '<svg class="rail__link-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false"><g class="icon__fill"><path d="M8 15l3.5-4.5 3 2.5 4.5-6V18H8z"/></g><path d="M4 4.5v13.5a2 2 0 0 0 2 2h13.5"/><path d="M8 15l3.5-4.5 3 2.5 4.5-6"/></svg>',
}


def rail_icon(href: str) -> str:
    if href in DESIGN_ICONS:
        return DESIGN_ICONS[href]
    for candidate in (href, ICON_ALIASES.get(href)):
        if not candidate:
            continue
        found = re.search(
            r'<a class="rail__link" href="' + re.escape(candidate) + r'"[^>]*>\s*(<svg class="rail__link-icon".*?</svg>)',
            RAIL_HTML,
            re.S,
        )
        if found:
            return found.group(1)
    raise AssertionError(f"no rail icon for {href}")


def rail_item(label: str, target: str, icon_href: str, active: str | None) -> str:
    mark = ' aria-current="page"' if active == target else ' aria-current="false"'
    return (
        f'<li><a class="rail__link" href="{target}"{mark}>{rail_icon(icon_href)}'
        f'<span class="rail__link-label">{label}</span></a></li>'
    )


def render_rail(active: str | None = None) -> str:
    primary = "".join(
        (
            rail_item("Home", "/home", "/home", active),
            rail_item("Profile", "/users/1/moon", "/users/1/moon", active),
        )
    )
    you = "".join(
        (
            rail_item("Your character", "/character", "/character", active),
            rail_item("Fandoms", "/fandoms", "/fandoms", active),
            rail_item("Your games", "/games", "/games", active),
        )
    )
    discover = "".join(
        (
            rail_item("Popular", "/discover/popular", "/discover/popular", active),
            rail_item("Trending", "/discover/trending", "/discover/trending", active),
            rail_item("Promising", "/discover/promising", "/discover/promising", active),
            rail_item("Recommended", "/discover/recommended", "/discover/recommended", active),
        )
    )
    friends_card = (
        '<div class="recent"><span class="recent__art" aria-hidden="true">'
        + rail_icon("/users/1/moon").replace('class="rail__link-icon"', 'class="recent__icon"')
        + '</span><span class="recent__copy"><span class="recent__title">No friends</span>'
        '<span class="recent__body">People you add will collect here.</span></span></div>'
    )
    friends_heading = (
        '<h2 class="rail__heading rail__heading--action" id="rail-friends-heading">'
        '<a class="rail__heading-link" href="/friends"><span>Friends</span>'
        '<span class="rail-badge" aria-hidden="true">99+</span>'
        '<span class="visually-hidden">99 or more pending friend requests</span>'
        + HEADING_ARROW
        + "</a></h2>"
    )
    heading = (
        '<h2 class="rail__heading rail__heading--action" id="{id}">'
        '<a class="rail__heading-link" href="{href}"><span>{label}</span>' + HEADING_ARROW + "</a></h2>"
    )
    return (
        '<aside class="rail" aria-label="Decay navigation"><details class="rail__details">'
        f'<summary class="rail__toggle"><span>Browse</span>{TOGGLE_ICON}</summary><div class="rail__body">'
        '<nav class="rail__nav" aria-label="Decay navigation">'
        f'<ul class="rail__list">{primary}</ul>'
        '<section class="rail__section" aria-labelledby="rail-yours-heading">'
        '<h2 class="rail__heading" id="rail-yours-heading"><span>You</span></h2>'
        f'<ul class="rail__list">{you}</ul></section>'
        '<section class="rail__section" aria-labelledby="rail-friends-heading">'
        + friends_heading
        + friends_card
        + "</section>"
        '<section class="rail__section" aria-labelledby="rail-recent-heading">'
        + heading.format(id="rail-recent-heading", href="/recent", label="Recent")
        + RECENT_CARD
        + "</section>"
        '<section class="rail__section" aria-labelledby="rail-explore-heading">'
        '<h2 class="rail__heading" id="rail-explore-heading"><span>Discover</span></h2>'
        f'<ul class="rail__list">{discover}</ul></section></nav>'
        f'<ul class="rail__list rail__list--tail">{rail_item("Disputes", "/disputes", "/disputes", active)}</ul>'
        f"{RAIL_FOOTER}</div></details></aside>"
    )


REPLACEMENTS = (
    ("untitled-experience", "untitled"),
    ("Loading experience", "Loading game"),
    ("Search experiences and creators", "Search games and people"),
    ("Experiences run elsewhere", "Games run elsewhere"),
    ('href="/store">Buy Debucks', 'href="/shop">Buy Debucks'),
)


def apply_common(doc: str) -> str:
    for old, new in REPLACEMENTS:
        doc = doc.replace(old, new)
    return doc


def refresh_chrome(doc: str) -> str:
    found = re.search(r'<a class="rail__link" href="([^"]+)" aria-current="page"', doc)
    active = found.group(1) if found else None
    doc, count = re.subn(r'<aside class="rail".*?</aside>', lambda _: render_rail(active), doc, flags=re.S)
    assert count == 1, "rail anchor missing"
    doc = apply_common(doc)
    if "/focused.css" not in doc:
        doc = doc.replace("</head>", '<link rel="stylesheet" href="/focused.css">\n</head>')
    return doc


def assert_clean(doc: str, label: str) -> None:
    text = re.sub(r"<[^>]+>", " ", doc)
    text = re.sub(r"\s+", " ", text).lower()
    for phrase in BANNED_PHRASES:
        assert phrase not in text, f"{label}: copy still says {phrase!r}"
    for word in RETIRED:
        assert word not in text, f"{label}: retired word {word!r}"


def sync_scripts(doc: str) -> str:
    """Ship a script exactly to the pages that have one of its hooks.

    This runs on the final document, after market/character code has added
    its drag rails and after the Rust-sourced pages have been read, so it
    both adds a missing script and removes one the page never uses.
    """
    if any(hook in doc for hook in CAROUSEL_HOOKS):
        if not CAROUSEL_SCRIPT.search(doc):
            doc = doc.replace("</head>", CAROUSEL_TAG + "\n</head>")
    else:
        doc = CAROUSEL_SCRIPT.sub("", doc)
    if "data-drag=" in doc:
        if "/drag.js" not in doc:
            doc = doc.replace("</head>", '<script src="/drag.js" defer=""></script>\n</head>')
    else:
        doc = re.sub(r'<script src="/drag\.js"[^>]*></script>\n?', "", doc)
    return doc


PROFILE_PROMPTS = (
    ("profile-display-name-input", "profile-display-name-prompt-title"),
    ("profile-username-input", "profile-username-prompt-title"),
)


def harden_accessibility(doc: str) -> str:
    """Correct names and states that the static snapshots cannot carry."""
    # These pages are a finished static shell, not a region still updating;
    # a permanent aria-busy only makes assistive tech wait forever.
    doc = doc.replace(' aria-busy="true"', "")
    for input_id, title_id in PROFILE_PROMPTS:
        doc = re.sub(
            rf'(id="{input_id}")(?![^>]*aria-labelledby)',
            rf'\1 aria-labelledby="{title_id}"',
            doc,
        )
    return doc


def write(path: str, content: str, strict: bool = True) -> None:
    content = sync_scripts(content)
    content = harden_accessibility(content)
    if strict:
        assert_clean(content, path)
    assert content.count("<h1") == 1, f"{path}: expected one h1"
    assert content.count("<main") == 1, f"{path}: expected one main"
    target = EDGE / path
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(content, encoding="utf-8", newline="")
    WRITTEN.add(path)
    print(f"wrote {path}")


def page_head(title: str, actions: str = "") -> str:
    action = f'<div class="page-actions">{actions}</div>' if actions else ""
    return (
        f'<header class="page-head"><div><h1 class="page-title">{title}</h1></div>{action}</header>\n'
    )


def page(title: str, content: str, rail: str | None = None, nav: str | None = None, busy: bool = False) -> str:
    text = HOME_DOC
    assert text.count("<title>Home · Decay</title>") == 1, "template title moved"
    text = text.replace("<title>Home · Decay</title>", f"<title>{title} · Decay</title>")

    if rail:
        old = '<a class="rail__link" href="/home" aria-current="page"'
        assert text.count(old) == 1, "rail home marker moved"
        text = text.replace(old, '<a class="rail__link" href="/home" aria-current="false"')
        mark = f'<a class="rail__link" href="{rail}" aria-current="false"'
        assert text.count(mark) == 1, f"rail item {rail} missing"
        text = text.replace(mark, f'<a class="rail__link" href="{rail}" aria-current="page"')

    if nav:
        mark = f'class="primary__link" href="/{nav}"'
        assert text.count(mark) == 1, f"primary link {nav} moved"
        text = text.replace(mark, mark + ' aria-current="page"')

    busy_attr = ' aria-busy="true"' if busy else ""
    main = (
        f'<main id="main" class="main" tabindex="-1"{busy_attr}>'
        '<div class="main__inner"><div class="subpage">'
        f"{content}"
        "</div></div></main>"
    )
    text, replaced = MAIN.subn(main, text)
    assert replaced == 1, f"{title}: main landmark not replaced"
    return text


# ---------- Account state ----------
# The edge tree is static, so this is the signed-out face of the shell: the two ways in, in the place the Exchange link
# and the gear menu sit for a signed-in player. One definition, swept over every finished document.

ACCOUNT_CHIP = (
    '<div class="topbar__account">'
    '<a class="topbar__link" href="/login">Sign in</a>'
    '<a class="topbar__link topbar__link--cta" href="/signup">Sign up</a>'
    "</div>"
)

EXCHANGE_LINK = '<a class="topbar__link" href="/exchange">The Exchange</a>'


def cut_settings_menu(text: str) -> str:
    """Remove the gear and its popover, keeping the document balanced."""
    marker = '<div class="settings-menu">'
    at = text.index(marker)
    depth = 1
    i = at + len(marker)
    while depth:
        open_at = text.find("<div", i)
        close_at = text.find("</div>", i)
        if close_at == -1:
            raise AssertionError("settings menu is not closed")
        if open_at != -1 and open_at < close_at:
            depth += 1
            i = open_at + 4
        else:
            depth -= 1
            i = close_at + 6
    return text[:at] + text[i:]


# ---------- Home ----------

FRIENDS_CONTROLS = (
    '<div class="carousel__controls friends__controls">'
    '<button class="carousel__arrow" type="button" data-drag-previous=""'
    ' aria-label="Previous friends" aria-controls="friends-list">'
    '<svg class="carousel__arrow-icon" viewBox="0 0 256 256" fill="currentColor" aria-hidden="true" focusable="false">'
    '<path d="M224,128a8,8,0,0,1-8,8H59.31l58.35,58.34a8,8,0,0,1-11.32,11.32l-72-72a8,8,0,0,1,0-11.32l72-72a8,8,0,0,1,11.32,11.32L59.31,120H216A8,8,0,0,1,224,128Z">'
    "</path></svg></button>"
    '<button class="carousel__arrow" type="button" data-drag-next=""'
    ' aria-label="Next friends" aria-controls="friends-list">'
    '<svg class="carousel__arrow-icon" viewBox="0 0 256 256" fill="currentColor" aria-hidden="true" focusable="false">'
    '<path d="M221.66,133.66l-72,72a8,8,0,0,1-11.32-11.32L196.69,136H40a8,8,0,0,1,0-16H196.69L138.34,61.66a8,8,0,0,1,11.32-11.32l72,72A8,8,0,0,1,221.66,133.66Z">'
    "</path></svg></button></div>"
)

SEARCH_ICON = (
    '<svg class="search__icon" viewBox="0 0 256 256" fill="currentColor" '
    'aria-hidden="true" focusable="false"><path d="M229.66,218.34l-50.07-50.06a88.11,88.11,0,1,0-11.31,11.31l50.06,50.07a8,8,0,0,0,11.32-11.32ZM40,112a72,72,0,1,1,72,72A72.08,72.08,0,0,1,40,112Z">'
    "</path></svg>"
)
SEARCH_CLEAR_ICON = (
    '<svg class="search__clear-icon" viewBox="0 0 256 256" fill="currentColor" '
    'aria-hidden="true" focusable="false"><path d="M205.66,194.34a8,8,0,0,1-11.32,11.32L128,139.31,61.66,205.66a8,8,0,0,1-11.32-11.32L116.69,128,50.34,61.66a8,8,0,0,1,11.32-11.32L128,116.69l66.34-66.35a8,8,0,0,1,11.32,11.32L139.31,128Z">'
    "</path></svg>"
)


def page_search(action: str, input_id: str, label: str, placeholder: str, wide: bool = False) -> str:
    classes = "search page-search page-search--wide" if wide else "search page-search"
    return (
        f'<form class="{classes}" role="search" action="{action}" method="get" data-search="">'
        f'<label class="visually-hidden" for="{input_id}">{label}</label>'
        '<button class="search__submit" type="submit" aria-label="Search">'
        + SEARCH_ICON
        + '</button>'
        f'<input class="search__input" id="{input_id}" type="search" name="q" '
        f'placeholder="{placeholder}" autocomplete="off" spellcheck="false">'
        '<button class="search__clear" type="button" aria-label="Clear search" data-search-clear="">'
        + SEARCH_CLEAR_ICON
        + "</button></form>"
    )


FRIENDS_BLOCK = take(r'<section class="friends".*?</section>', HOME, "home friends section")
FRIENDS_SECTION, request_items = re.subn(
    r'<li class="friends__item" data-friends-request="">.*?</li>', "", FRIENDS_BLOCK, flags=re.S
)
assert request_items == 1, "home requests card moved"
FRIENDS_SECTION, name_labels = re.subn(
    r'<span class="friend__name"[^>]*>.*?</span>', "", FRIENDS_SECTION, flags=re.S
)
assert name_labels == 14, f"home friend labels moved ({name_labels})"
FRIENDS_SECTION, friends_badge = re.subn(
    r'(<h2 class="section-heading" id="friends-heading"><a class="section-heading__link" href="/friends"><span>Friends</span>)',
    r'\1<span class="rail-badge" aria-hidden="true">99+</span>'
    '<span class="visually-hidden">99 or more pending friend requests</span>',
    FRIENDS_SECTION,
    count=1,
)
assert friends_badge == 1, "home friends heading moved"
FRIENDS_RAIL = FRIENDS_SECTION.replace(
    '<ul class="friends__list" data-friends-list="">',
    '<div class="friends__rail"><ul class="friends__list" data-friends-list="" id="friends-list" data-drag-rail="" tabindex="0" aria-label="Friends">',
)
assert FRIENDS_RAIL != FRIENDS_SECTION, "friends list anchor missing"
assert FRIENDS_RAIL.count("</ul>") == 1, "friends list has more than one list"
FRIENDS_RAIL = FRIENDS_RAIL.replace("</ul>", "</ul></div>")
FRIENDS_RAIL, friends_root = re.subn(
    r'(<section class="friends" aria-labelledby="friends-heading")>',
    r'\1 data-drag="y">',
    FRIENDS_RAIL,
)
assert friends_root == 1, "friends section anchor missing"
# The step arrows live in the section header so the mobile row shares the
# carousels' heading-left, arrows-right header. On the desktop column CSS
# pins the pair into the gutter left of the list, under the heading.
assert FRIENDS_RAIL.count("</h2></div>") == 1, "friends header anchor missing"
FRIENDS_RAIL = FRIENDS_RAIL.replace(
    "</h2></div>", "</h2>" + FRIENDS_CONTROLS + "</div>"
)

home = HOME
home, count = re.subn(r'<aside class="rail".*?</aside>', lambda _: render_rail("/home"), home, flags=re.S)
assert count == 1, "home rail"
assert home.count(FRIENDS_BLOCK) == 1, "home friends section moved"
home = home.replace(FRIENDS_BLOCK, FRIENDS_RAIL)
home, count = re.subn(r'<h1 class="home-title">Home</h1>', '<h1 class="visually-hidden">Home</h1>', home)
assert count == 1, "home title"
home = apply_common(home)
home = home.replace("</head>", '<link rel="stylesheet" href="/focused.css">\n</head>')
if "/drag.js" not in home:
    home = home.replace("</head>", '<script src="/drag.js" defer=""></script>\n</head>')
HOME_DOC = home
write("home/index.html", HOME_DOC)
# The root entry point is Home; never leave a stale copy of it at /.
write("index.html", HOME_DOC)

# ---------- Skeletons ----------

SK_VALUE = '<span class="sk-line sk-line--value" aria-hidden="true"></span>'
SK_LABEL = '<span class="sk-line sk-line--label" aria-hidden="true"></span>'


def skeleton_people(count: int) -> str:
    card = (
        '<article class="person-card" aria-label="Loading person">'
        '<span class="person-card__avatar" aria-hidden="true"></span>'
        '<div class="person-card__copy">'
        '<span class="sk-line sk-line--name" aria-hidden="true"></span>'
        '<span class="sk-line sk-line--meta" aria-hidden="true"></span>'
        "</div>"
        '<div class="person-card__actions" aria-hidden="true">'
        '<span class="sk-button"></span><span class="sk-button"></span>'
        "</div></article>"
    )
    return (
        '<p class="visually-hidden">Loading people.</p>\n'
        '<div class="people-grid">' + card * count + "</div>\n"
    )


def skeleton_cards(count: int) -> str:
    card = (
        '<li><article class="game-card" aria-hidden="true">'
        '<div class="game-card__art"></div>'
        '<div class="game-card__body">'
        '<span class="sk-line sk-line--title"></span>'
        '<span class="sk-line sk-line--meta"></span>'
        "</div></article></li>"
    )
    return '<p class="visually-hidden">Loading results.</p>\n<ul class="card-grid">' + card * count + "</ul>\n"


def skeleton_table(rows: int = 4) -> str:
    row = (
        '<div class="table__row" aria-hidden="true">'
        '<span class="sk-line sk-line--short"></span><span class="sk-line"></span>'
        '<span class="sk-line sk-line--short"></span><span class="sk-line sk-line--short"></span>'
        "</div>"
    )
    return row * rows


def skeleton_feed(rows: int = 3) -> str:
    row = (
        '<div class="feed__row" aria-hidden="true">'
        '<span class="sk-line sk-line--title"></span><span class="sk-line sk-line--meta"></span>'
        "</div>"
    )
    return '<p class="visually-hidden">Loading posts.</p>\n<div class="feed">' + row * rows + "</div>\n"


# ---------- Friends ----------

FRIEND_TABS = (
    ("Friends", "/friends/"),
    ("Following", "/friends/following/"),
    ("Followers", "/friends/followers/"),
    ("Requests", "/friends/requests/"),
)


def friends_page(tab: str) -> str:
    action = (
        '<button class="button" type="button" disabled>Ignore all</button>'
        if tab == "Requests"
        else '<button class="button" type="button" disabled>Add friend</button>'
    )
    body = page_head(tab, action)
    links = "".join(
        f'<a href="{href}"{" aria-current=\"page\"" if label == tab else ""}>{label}</a>'
        for label, href in FRIEND_TABS
    )
    body += f'<nav class="tabs" aria-label="Sections">{links}</nav>\n'
    body += (
        '<div class="toolbar">'
        + page_search("/friends/", "friend-search", "Search people", "Search people")
        + '<p class="toolbar__status">Loading</p></div>\n'
    )
    body += skeleton_people(6)
    return page(tab, body, busy=True)


for tab, href in FRIEND_TABS:
    write(href.strip("/") + "/index.html", friends_page(tab))


# ---------- Settings ----------

SETTINGS = (
    ("account", "Account", ("Display name", "Username", "Email address", "Phone number")),
    ("security", "Security", ("Password", "Passkeys", "Two-step verification")),
    ("privacy", "Privacy and content", ("Profile visibility", "Search visibility", "Who can send requests")),
    ("notifications", "Notifications", ("Email notifications", "Product updates")),
    ("billing", "Billing", ("Payment methods", "Subscriptions", "Payouts")),
    ("sessions", "Sessions", ("Active sessions", "Current device")),
    ("appearance", "Appearance", ("Theme", "Motion")),
)

settings = page_head("Settings")
settings += '<fieldset class="settings-switch"><legend class="settings-legend">Settings sections</legend>'
settings += '<nav class="settings-nav" aria-label="Settings sections">'
for index, (slug, label, _rows) in enumerate(SETTINGS):
    checked = " checked" if index == 0 else ""
    settings += (
        f'<label class="settings-option"><input class="settings-radio" type="radio" '
        f'name="settings-section" id="settings-{slug}"{checked}><span>{label}</span></label>'
    )
settings += '</nav><div class="settings-panels">'
for slug, label, rows in SETTINGS:
    settings += f'<section class="settings-section" id="settings-panel-{slug}"><h2>{label}</h2>'
    for row in rows:
        settings += (
            '<div class="field-row"><div>'
            f'<span class="field-label">{row}</span><span class="field-value">{SK_VALUE}</span>'
            "</div></div>\n"
        )
    settings += "</section>"
settings += "</div></fieldset>\n"
write("settings/index.html", page("Settings", settings, busy=True))


# ---------- Disputes ----------

dispute_art = (BRAND / "dispute-art.svg").read_text(encoding="utf-8").strip()
disputes = page_head("Reports and disputes")
disputes += f"""<section class="dispute-hero">
<div>
<h2>Reviewed before anything is removed.</h2>
<p>If the designer deletes the reported content, the report closes with no decision.</p>
</div>
<div class="dispute-art" aria-hidden="true">{dispute_art}</div>
</section>
<div class="steps">
<div class="step"><strong>Report</strong><span>Pick the content and a reason.</span></div>
<div class="step"><strong>Review</strong><span>A moderator checks it against policy.</span></div>
<div class="step"><strong>Decision</strong><span>Outcome and appeal are recorded.</span></div>
</div>
<div class="table" role="table" aria-label="Reports">
<div class="table__head" role="row"><span role="columnheader">Type</span><span role="columnheader">Content</span><span role="columnheader">Reason</span><span role="columnheader">Status</span></div>
{skeleton_table(4)}
</div>
"""
write("disputes/index.html", page("Reports and disputes", disputes, rail="/disputes", busy=True))


# ---------- Search ----------

search = page_head("Search")
search += (
    page_search("/search", "page-search", "Search Decay", "Search games and people", wide=True)
    + "\n"
)
search += skeleton_cards(8)
write("search/index.html", page("Search", search, busy=True))


# ---------- Library-style surfaces ----------

write("games/index.html", page("Your games", page_head("Your games") + skeleton_cards(6), rail="/games", nav="design", busy=True))
write(
    "fandoms/index.html",
    page("Fandoms", page_head("Fandoms") + skeleton_cards(8), rail="/fandoms", busy=True),
)
write(
    "transactions/index.html",
    page(
        "Transactions",
        page_head("Transactions")
        + '<div class="table" role="table" aria-label="Transactions">'
        '<div class="table__head" role="row"><span role="columnheader">Date</span><span role="columnheader">Description</span>'
        '<span role="columnheader">Amount</span><span role="columnheader">Status</span></div>'
        + skeleton_table(4)
        + "</div>\n",
        busy=True,
    ),
)


# ---------- About ----------

about = page_head("About Decay")
about += """<div class="about-grid">
<article class="legal-copy">
<h2>The product</h2>
<p>Games, characters and a shared exchange. This site is a client of platform state, not a second copy of it.</p>
<h2>Right now</h2>
<p>Accounts, creation, the catalogue and payments are off, so the pages are empty.</p>
</article>
<aside class="about-note">
<h2>Status</h2>
<dl>
<dt>Build</dt><dd>Private</dd>
<dt>Accounts</dt><dd>Off</dd>
<dt>Catalogue</dt><dd>Preview</dd>
<dt>Payments</dt><dd>Off</dd>
<dt>Design</dt><dd>Preview</dd>
</dl>
<a class="button" href="/privacy">Privacy</a>
<a class="button" href="/terms">Terms</a>
</aside>
</div>
"""
write("about/index.html", page("About Decay", about))


# ---------- News, help, legal ----------

write("news/index.html", page("News", page_head("News") + skeleton_feed(3), busy=True))

help_body = page_head("Help")
help_body += """<div class="help-grid">
<a class="help-card" href="/design"><h2>Start a project</h2><p>Projects, assets and publishing.</p></a>
<a class="help-card" href="/disputes"><h2>Reports and disputes</h2><p>What a report does, and what it does not.</p></a>
<a class="help-card" href="/settings"><h2>Account and settings</h2><p>Where account controls live.</p></a>
<a class="help-card" href="/about"><h2>What is connected</h2><p>What works, and what is off.</p></a>
</div>
"""
write("help/index.html", page("Help", help_body))


LEGAL_PARTS = {
    "THE SERVICE",
    "USING DECAY",
    "OUR RELATIONSHIP",
    "OTHER RIGHTS AND OBLIGATIONS",
    "THE BASICS",
    "THE DATA",
    "WHERE DATA GOES",
    "YOUR RIGHTS",
    "HOUSEKEEPING",
}


def legal_inline(text: str) -> str:
    escaped = html.escape(text)
    return escaped.replace("[OPENS LATER]", '<span class="legal-tag">Opens later</span>')


def legal_page(slug: str, heading: str) -> str:
    source = (ROOT / "content" / "legal" / f"{slug}.txt").read_text(encoding="utf-8")
    lines = source.splitlines()

    meta = []
    index = 1
    while index < len(lines):
        line = lines[index].strip()
        if line.startswith(("Version ", "Effective date:", "Last updated:")):
            meta.append(line)
            index += 1
            continue
        if not line:
            index += 1
            if meta:
                break
            continue
        break

    body: list[str] = []
    toc: list[tuple[str, str]] = []
    in_list = False
    skip_toc = False

    def close_list() -> None:
        nonlocal in_list
        if in_list:
            body.append("</ul>")
            in_list = False

    for raw in lines[index:]:
        line = raw.strip()
        if not line:
            continue
        if line == "TABLE OF CONTENTS":
            skip_toc = True
            continue
        if skip_toc:
            if line in LEGAL_PARTS:
                skip_toc = False
            else:
                continue
        if line in LEGAL_PARTS:
            close_list()
            body.append(f'<h2 class="legal-part">{legal_inline(line.title())}</h2>')
            continue
        numbered = re.match(r"^(\d+)\.\s+(.*)$", line)
        if numbered:
            close_list()
            anchor = f"section-{numbered.group(1)}"
            tag = ' <span class="legal-tag">Opens later</span>' if "[OPENS LATER]" in numbered.group(2) else ""
            label = numbered.group(2).replace("[OPENS LATER]", "").strip()
            body.append(f'<h2 id="{anchor}">{html.escape(label)}{tag}</h2>')
            toc.append((anchor, label))
            continue
        if re.match(r"^[a-z]\.\s", line):
            close_list()
            body.append(f"<h3>{legal_inline(line)}</h3>")
            continue
        if line.startswith("- "):
            if not in_list:
                body.append('<ul class="legal-list">')
                in_list = True
            body.append(f"<li>{legal_inline(line[2:])}</li>")
            continue
        close_list()
        if line.startswith("[DRAFTING NOTE"):
            body.append(f'<p class="legal-note">{legal_inline(line)}</p>')
            continue
        block = ' class="legal-caps"' if line.isupper() else ""
        body.append(f"<p{block}>{legal_inline(line)}</p>")

    close_list()
    meta_html = "".join(f"<span>{html.escape(item)}</span>" for item in meta)
    toc_html = ""
    if toc:
        items = "".join(f'<li><a href="#{anchor}">{html.escape(label)}</a></li>' for anchor, label in toc)
        toc_html = f'<nav class="legal-toc" aria-label="Sections"><ol>{items}</ol></nav>'
    content = page_head(heading) + (
        '<article class="legal-copy legal-doc">'
        f'<p class="legal-meta">{meta_html}</p>{toc_html}'
        + "".join(body)
        + "</article>"
    )
    return page(heading, content)


write("terms/index.html", legal_page("terms", "Terms"), strict=False)
write("privacy/index.html", legal_page("privacy", "Privacy"), strict=False)
write("cookies/index.html", legal_page("cookies", "Cookies"), strict=False)


# ---------- Game detail ----------

game = page_head("Game")
game += """<div class="detail-grid">
<div>
<div class="game-card__art detail-cover" aria-hidden="true"></div>
<span class="sk-line sk-line--title" aria-hidden="true"></span>
<span class="sk-line sk-line--meta" aria-hidden="true"></span>
</div>
<aside class="detail-panel">
<button class="button button--primary" type="button" disabled>Play</button>
<span class="sk-line sk-line--name" aria-hidden="true"></span>
<span class="sk-line sk-line--meta" aria-hidden="true"></span>
</aside>
</div>
"""
write("games/1/untitled/index.html", page("Game", game, busy=True))


# ---------- Shop ----------

shop = page_head("Shop")
packages = "".join(
    '<li><article class="package">'
    '<div class="package__art" aria-hidden="true"></div>'
    '<span class="sk-line package__amount" aria-hidden="true"></span>'
    '<span class="sk-line sk-line--short" aria-hidden="true"></span>'
    '<button class="button" type="button" disabled>Continue</button>'
    "</article></li>"
    for _ in range(3)
)
shop += f'<p class="visually-hidden">Loading packages.</p>\n<ul class="package-grid">{packages}</ul>\n'
write("shop/index.html", page("Shop", shop, busy=True))


# ---------- 404 ----------

art_404 = (BRAND / "404-art.svg").read_text(encoding="utf-8").strip()
assert art_404.startswith("<svg"), "404 art is not an svg"
not_found = f"""<div class="not-found">
<div>
<h1 class="page-title">Uhm, this is awkward…</h1>
<p>This page never existed, or it moved somewhere else.</p>
<a class="button" href="/home">Back to Decay</a>
</div>
<div class="not-found__art" aria-hidden="true">{art_404}</div>
</div>
"""
write("404.html", page("Page not found", not_found))


# ---------- Donations ----------

# The two returns from a donation: the payment provider sends the browser back to one of these, so each is a
# single sentence and one way on. Both reuse the 404 block, because that is this site's one shape for "a
# sentence and a button", and neither adds a class or a script the rest of the tree does not already carry.
thanks_art = (BRAND / "donate-thanks-art.svg").read_text(encoding="utf-8").strip()
assert thanks_art.startswith("<svg"), "thanks art is not an svg"
donation_thanks = f"""<div class="not-found">
<div>
<h1 class="page-title">Thank you for supporting Decay</h1>
<p>Your contribution keeps the platform being built, and nothing else is needed from you.</p>
<a class="button" href="/home">Back to Decay</a>
</div>
<div class="not-found__art" aria-hidden="true">{thanks_art}</div>
</div>
"""
write("donate/thanks/index.html", page("Thank you", donation_thanks))

cancelled_art = (BRAND / "donate-cancelled-art.svg").read_text(encoding="utf-8").strip()
assert cancelled_art.startswith("<svg"), "cancelled art is not an svg"
donation_cancelled = f"""<div class="not-found">
<div>
<h1 class="page-title">Funding cancelled</h1>
<p>Your payment was cancelled and nothing was charged. You can try again whenever you like, or go <a href="/home">back to Decay</a>.</p>
<a class="button" href="/shop">Try again</a>
</div>
<div class="not-found__art" aria-hidden="true">{cancelled_art}</div>
</div>
"""
write("donate/cancelled/index.html", page("Funding cancelled", donation_cancelled))


# ---------- Market: exchange and store ----------

EXCHANGE_CATEGORIES = (
    ("", "Assets"),
    ("items", "Items"),
    ("character", "Character"),
    ("plugins", "Plugins"),
    ("games", "Games"),
    ("jobs", "Jobs"),
)
STORE_CATEGORIES = (
    ("hats", "Hats"),
    ("shirts", "Shirts"),
    ("body", "Body"),
    ("animations", "Animations"),
    ("profile", "Profile"),
)


def market_page(template, *, heading, title, categories, active, href_base, action, section) -> str:
    doc = refresh_chrome(template)
    links = "".join(
        '<li class="exchange__category-item"><a class="exchange__category" href="'
        + href_base
        + (slug + "/" if slug else "")
        + '" aria-current="'
        + ("page" if slug == active else "false")
        + '">'
        + label
        + "</a></li>"
        for slug, label in categories
    )
    sidebar = (
        f'<aside class="exchange__sidebar" aria-label="{section} categories" data-drag="y">'
        f'<nav aria-label="{section} categories"><ul class="exchange__categories" data-drag-rail="" tabindex="0">'
        + links
        + "</ul></nav></aside>"
    )
    doc, count = re.subn(r'<aside class="exchange__sidebar".*?</aside>', sidebar, doc, flags=re.S)
    assert count == 1, "exchange sidebar"

    h1 = f'<h1 class="page-title exchange__heading" id="exchange-title">{heading}</h1>'
    doc, count = re.subn(r'<h1 class="visually-hidden">The Exchange</h1>', h1, doc)
    assert count == 1, "exchange heading"

    # The toolbar is a 2x5 grid: the selected tab's name fills the first
    # column's top cell and the search its bottom cell, so both align with
    # the eight filters in the other four columns. The page title stays with
    # the surface, so it does not change as tabs do.
    search = take(r'<form class="search exchange__search".*?</form>', doc, "exchange search")
    doc, count = re.subn(r'<form class="search exchange__search".*?</form>', "", doc, flags=re.S)
    assert count == 1, "exchange search removal"
    tab = dict(categories).get(active) if active is not None else None
    tab_title = f'<h2 class="exchange__title">{tab}</h2>' if tab else ""
    doc, count = re.subn(
        r'<h2 class="exchange__title" id="exchange-title">[^<]*</h2>',
        f'<div class="exchange__search-group">{tab_title}{search}</div>',
        doc,
    )
    assert count == 1, "exchange search group"

    # Eight visually identical "Filter" buttons need distinct names; the
    # generated suffix is the only thing that tells them apart to a screen
    # reader. The matching menu carries the same name.
    for index in range(8):
        label = f"Filter {index + 1} of 8"
        doc, count = re.subn(
            rf'(<button class="exchange-filter__summary" type="button" popovertarget="exchange-filter-menu-{index}" aria-controls="exchange-filter-menu-{index}")>',
            lambda match, label=label: match.group(1) + f' aria-label="{label}">',
            doc,
        )
        assert count == 1, f"filter button {index}"
        doc, count = re.subn(
            rf'(<div class="exchange-filter__menu" id="exchange-filter-menu-{index}"[^>]*aria-label=")Filter(")',
            lambda match, label=label: match.group(1) + label + match.group(2),
            doc,
        )
        assert count == 1, f"filter menu {index}"

    doc = doc.replace(
        '<section class="exchange__main" aria-labelledby="exchange-title">',
        '<section class="exchange__main" aria-labelledby="exchange-title" data-drag="y">',
    )
    doc = doc.replace(
        '<div class="exchange__items" tabindex="0"',
        '<div class="exchange__items" data-drag-rail="" tabindex="0"',
    )
    doc, count = re.subn(
        r'<span class="exchange__item-label">Item name</span>',
        '<span class="exchange__item-label sk-line sk-line--label" aria-hidden="true"></span>',
        doc,
    )
    assert count > 0, "exchange item labels"
    doc = doc.replace(
        '<main id="main" class="main" tabindex="-1">',
        '<main id="main" class="main" tabindex="-1" aria-busy="true">',
    )
    doc = doc.replace("<title>The Exchange · Decay</title>", f"<title>{title}</title>")
    doc = doc.replace('name="category" value="assets"', f'name="category" value="{active or ""}"')
    doc = doc.replace('aria-label="Exchange categories"', f'aria-label="{section} categories"')
    doc = doc.replace('aria-label="Exchange listings"', f'aria-label="{section} listings"')
    doc = doc.replace('action="/exchange"', f'action="{action}"')
    doc = doc.replace(">Search the Exchange<", f">Search the {section.lower()}<")
    assert_clean(doc, title)
    return doc


for slug, label in EXCHANGE_CATEGORIES:
    doc = market_page(
        EXCHANGE,
        heading="The Exchange",
        title=f"{label} · Exchange · Decay",
        categories=EXCHANGE_CATEGORIES,
        active=slug,
        href_base="/exchange/",
        action="/exchange",
        section="Exchange",
    )
    write("exchange/" + (slug + "/" if slug else "") + "index.html", doc)

# The store root stands in for its first tab (Hats); a market page is never
# tabless, so it has a current category and a tab name above the search.
write(
    "store/index.html",
    market_page(
        EXCHANGE,
        heading="Store",
        title=f"{STORE_CATEGORIES[0][1]} · Store · Decay",
        categories=STORE_CATEGORIES,
        active=STORE_CATEGORIES[0][0],
        href_base="/store/",
        action="/store",
        section="Store",
    ),
)
for slug, label in STORE_CATEGORIES:
    doc = market_page(
        EXCHANGE,
        heading="Store",
        title=f"{label} · Store · Decay",
        categories=STORE_CATEGORIES,
        active=slug,
        href_base="/store/",
        action="/store",
        section="Store",
    )
    write(f"store/{slug}/index.html", doc)


# ---------- Character ----------

character = refresh_chrome(CHARACTER)
character = character.replace(
    '<main id="main" class="main" tabindex="-1">',
    '<main id="main" class="main" tabindex="-1" aria-busy="true">',
)
character = character.replace(
    '<aside class="character__slots" aria-label="Characters">',
    '<aside class="character__slots" aria-label="Characters" data-drag="y">',
)
character = character.replace(
    '<ul class="character__slot-list">',
    '<ul class="character__slot-list" data-drag-rail="" tabindex="0" aria-label="Characters">',
)
character = character.replace(
    '<section class="character__catalog" aria-label="Character parts">',
    '<section class="character__catalog" aria-label="Character parts" data-drag="y">',
)
character = character.replace(
    '<div class="character__items" tabindex="0" aria-label="Character part options">',
    '<div class="character__items" tabindex="0" data-drag-rail="" aria-label="Character part options">',
)
character, count = re.subn(
    r'<span class="character__item-label">Item name</span>',
    '<span class="character__item-label sk-line sk-line--label" aria-hidden="true"></span>',
    character,
)
assert count > 0, "character item labels"
write("character/index.html", character)


# ---------- Design: its own rail, same components ----------

design_head = HEAD_HTML.replace("<title>Home · Decay</title>", "<title>Design · Decay</title>")
design_head = CAROUSEL_SCRIPT.sub('<script src="/drag.js" defer=""></script>', design_head)
design_head = design_head.replace(
    "</head>",
    '<link rel="stylesheet" href="/focused.css">\n<link rel="stylesheet" href="/design.css">\n</head>',
)

gear_rail_icon = GEAR_SVG.replace("icon-button__icon", "rail__link-icon", 1)

design_topbar = (
    '<header class="topbar design-topbar"><div class="topbar__inner"><div class="topbar__lead">'
    + BRAND_HTML
    + '<span class="design-topbar__rule" aria-hidden="true"></span>'
    '<span class="design-topbar__product">Design</span>'
    '<span class="design-topbar__project">No project</span></div>'
    '<div class="topbar__actions"><a class="topbar__link" href="/home">Back to Decay</a>'
    f'<a class="icon-button" href="/settings" aria-label="Account settings">{GEAR_SVG}</a></div>'
    "</div></header>"
)

design_first = "".join(
    (
        rail_item("Home", "#design-home", "/home", "#design-home"),
        rail_item("Projects", "#design-projects", "projects", "#design-home"),
        rail_item("Assets", "#design-assets", "assets", "#design-home"),
        rail_item("Publish", "#design-publish", "publish", "#design-home"),
    )
)
design_grow = "".join(
    (
        rail_item("Insights", "#design-insights", "insights", "#design-home"),
        rail_item("Team", "#design-team", "/friends", "#design-home"),
    )
)

design_rail = (
    '<aside class="rail design-rail" aria-label="Design navigation"><details class="rail__details">'
    f'<summary class="rail__toggle"><span>Design</span>{TOGGLE_ICON}</summary><div class="rail__body">'
    '<nav class="rail__nav" aria-label="Design">'
    f'<ul class="rail__list">{design_first}</ul>'
    '<section class="rail__section"><h2 class="rail__heading"><span>Grow</span></h2>'
    f'<ul class="rail__list">{design_grow}</ul></section></nav>'
    '<ul class="rail__list rail__list--tail"><li><a class="rail__link" href="#design-settings">'
    f'{gear_rail_icon}<span class="rail__link-label">Settings</span></a></li></ul>'
    f"{RAIL_FOOTER}</div></details></aside>"
)


def design_rows(count: int) -> str:
    row = (
        '<div class="design-row"><span class="design-row__icon"></span>'
        '<div class="design-row__copy"><span class="sk-line sk-line--title"></span>'
        '<span class="sk-line sk-line--meta"></span></div></div>'
    )
    return '<div class="design-rows" aria-hidden="true">' + row * count + "</div>"


bars = "".join('<span class="design-chart__bar"></span>' for _ in range(7))
design_main = f"""<main id="main" class="main" tabindex="-1" aria-busy="true"><div class="main__inner">
<div class="design-head" id="design-home">
<h1 class="page-title">Design</h1>
<div class="page-actions"><button class="button button--primary" type="button" disabled>New project</button></div>
</div>
<div class="design-grid">
<div>
<section class="design-hero">
<div class="design-panel design-hero__copy">
<h2>Start with a project</h2>
<p>A project holds a build, its assets and its publishing history. Create one when the editor is connected.</p>
<div class="design-actions"><button class="button" type="button" disabled>Open editor</button></div>
</div>
<div class="design-panel">
<h2>Before you publish</h2>
<ul class="design-checklist">
<li class="design-check">Create the project</li>
<li class="design-check">Test the build in a session</li>
<li class="design-check">Publish to the catalogue</li>
</ul>
</div>
</section>
<section class="design-section" id="design-projects">
<div class="design-section__head"><h2>Projects</h2></div>
{skeleton_cards(3)}
</section>
<section class="design-section" id="design-assets">
<div class="design-section__head"><h2>Assets</h2></div>
{design_rows(3)}
</section>
<section class="design-section" id="design-publish">
<div class="design-section__head"><h2>Publishing</h2></div>
{design_rows(1)}
</section>
<section class="design-section" id="design-insights">
<div class="design-section__head"><h2>Insights</h2></div>
<div class="design-chart" aria-hidden="true">{bars}</div>
</section>
<section class="design-section" id="design-team">
<div class="design-section__head"><h2>Team</h2></div>
{design_rows(3)}
</section>
<section class="design-section" id="design-settings">
<div class="design-section__head"><h2>Settings</h2></div>
{design_rows(1)}
</section>
</div>
<aside class="design-updates">
<h2>Updates</h2>
<div class="design-updates__list" aria-hidden="true"><span class="sk-line sk-line--title"></span><span class="sk-line sk-line--meta"></span><span class="sk-line sk-line--title"></span><span class="sk-line sk-line--meta"></span></div>
<h2>Learn</h2>
<div class="design-learn">
<a class="design-learn__link" href="/help">How it works</a>
<a class="design-learn__link" href="/about">About Decay</a>
</div>
</aside>
</div>
</div></main>"""

design_doc = (
    '<!doctype html><html lang="en" dir="ltr">'
    + design_head
    + '<body><a class="skip-link" href="#main">Skip to content</a>'
    + design_topbar
    + '<div class="workspace">'
    + design_rail
    + design_main
    + "</div></body></html>"
)
write("design/index.html", design_doc)


# ---------- Chrome for the pages still rendered by Rust ----------

for page_path in sorted(EDGE.rglob("*.html")):
    relative = str(page_path.relative_to(EDGE)).replace("\\", "/")
    if relative in WRITTEN:
        continue
    source = page_path.read_text(encoding="utf-8")
    refreshed = harden_accessibility(sync_scripts(refresh_chrome(source)))
    if refreshed != source:
        assert_clean(refreshed, relative)
        page_path.write_text(refreshed, encoding="utf-8", newline="")
        print(f"refreshed {relative}")

print("all pages built from one chrome definition")


# ---------- Sign in and sign up ----------
# The static face of the two forms the origin owns. Both pages are Settings rows - a labelled field on the
# right of a hairline row - so the column and the type come from the same rules as every other page.

GOOGLE_ROW = (
    '<section class="settings-section">'
    "<h2>Google</h2>"
    '<div class="field-row">'
    '<div><span class="field-label">Continue with Google</span>'
    '<span class="field-value">No password to remember. Your Google account is the way in.</span></div>'
    '<a class="button" href="/auth/google/start">Continue with Google</a>'
    "</div></section>"
)

write(
    "login/index.html",
    page(
        "Sign in",
        page_head("Sign in")
        + '<p class="lede">Welcome back. Sign in with Google, or with the name and password you chose.</p>'
        + GOOGLE_ROW
        + '<section class="settings-section">'
        "<h2>Name and password</h2>"
        + '<form class="auth-form" method="post" action="/login">'
        '<div class="field-row"><label class="field-label" for="signin-handle">Name</label>'
        '<input class="auth-input" id="signin-handle" name="handle" autocomplete="username" required></div>'
        '<div class="field-row"><label class="field-label" for="signin-password">Password</label>'
        '<input class="auth-input" id="signin-password" name="password" type="password"'
        ' autocomplete="current-password" required></div>'
        '<div class="page-actions auth-actions">'
        '<button class="button button--primary" type="submit">Sign in</button></div>'
        "</form></section>"
        + '<p class="auth-foot">Accounts are served by the game origin. These forms and the Google button'
        " open there, on the same paths. No account yet?"
        ' <a href="/signup">Create one</a>.</p>',
    ),
)

write(
    "signup/index.html",
    page(
        "Create an account",
        page_head("Create an account")
        + '<p class="lede">Choose a name and a password, or create an account with Google. '
        "You will get ten recovery codes, shown once.</p>"
        + GOOGLE_ROW
        + '<section class="settings-section">'
        "<h2>Name and password</h2>"
        + '<form class="auth-form" method="post" action="/signup">'
        '<div class="field-row"><label class="field-label" for="signup-handle">Name</label>'
        '<input class="auth-input" id="signup-handle" name="handle" autocomplete="username"'
        ' minlength="3" maxlength="32" required></div>'
        '<div class="field-row"><label class="field-label" for="signup-password">Password</label>'
        '<input class="auth-input" id="signup-password" name="password" type="password"'
        ' autocomplete="new-password" minlength="12" required></div>'
        '<div class="page-actions auth-actions">'
        '<button class="button button--primary" type="submit">Create account</button></div>'
        "</form></section>"
        + '<p class="auth-foot">Accounts are served by the game origin. These forms and the Google button'
        " open there, on the same paths. Already have an account?"
        ' <a href="/login">Sign in</a>.</p>',
    ),
)

write(
    "auth/google/start/index.html",
    page(
        "Google sign-in",
        page_head("Google sign-in")
        + '<p class="lede">Google sign-in is served by the game origin. Until that host answers, '
        "use the name and password form.</p>"
        + '<div class="page-actions"><a class="button" href="/login">Back to sign in</a></div>',
    ),
)

# ---------- One chrome, swept ----------
# The top bar has exactly one account state. This removes every retired control and every copy of the chip, then puts
# one chip back, so a page that was swept twice cannot end up with two Sign in links.

ACCOUNT_CHIP_RE = re.compile(r'<div class="topbar__account">.*?</div>', re.S)


def set_account_state(text: str) -> str:
    text = text.replace(EXCHANGE_LINK, "")
    while '<div class="settings-menu">' in text:
        text = cut_settings_menu(text)
    text = ACCOUNT_CHIP_RE.sub("", text)
    assert '<div class="topbar__actions">' in text, "topbar actions missing"
    return text.replace(
        '<div class="topbar__actions">', '<div class="topbar__actions">' + ACCOUNT_CHIP, 1
    )


for page_file in sorted(EDGE.rglob("*.html")):
    text = page_file.read_text(encoding="utf-8")
    fixed = set_account_state(text)
    if fixed != text:
        page_file.write_text(fixed, encoding="utf-8")
print("account state set once on every page")
