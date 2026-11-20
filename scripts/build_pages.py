"""Build the remaining product pages from the real Home document.

Every page keeps Home's own header, rail and footer byte for byte, so the
chrome cannot drift. Only the <title>, the main landmark's content and the
rail/topbar current-item markers change.
"""

import re
from pathlib import Path

EDGE = Path("deploy/cloudflare/edge")
TEMPLATE = (EDGE / "home/index.html").read_text(encoding="utf-8")
MAIN = re.compile(r'<main id="main"[^>]*>.*?</main>', re.S)

def page(title: str, content: str, rail: str | None = None, nav: str | None = None, busy: bool = False, extra: str = "") -> str:
    text = TEMPLATE

    home_title = "<title>Home · Decay</title>"
    assert text.count(home_title) == 1, "template title moved"
    text = text.replace(home_title, f"<title>{title} · Decay</title>")

    assert text.count("</head>") == 1, "template head moved"
    text = text.replace("</head>", f'<link rel="stylesheet" href="/focused.css">\n{extra}</head>')

    broken = "\ufffd 2026 Decay. All rights reserved."
    if broken in text:
        assert text.count(broken) == 1, "footer glyph is ambiguous"
        text = text.replace(broken, "\u00a9 2026 Decay. All rights reserved.")

    if rail and rail != "/home":
        assert text.count('href="/home" aria-current="page"') == 1, "rail home marker moved"
        text = text.replace('href="/home" aria-current="page"', 'href="/home" aria-current="false"')
        text = text.replace(f'href="{rail}" aria-current="false"', f'href="{rail}" aria-current="page"')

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
    assert text.count("<main") == 1, f"{title}: more than one main"
    assert text.count("<h1") == 1, f"{title}: expected one h1"
    return text


def write(path: str, content: str) -> None:
    target = EDGE / path
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(content, encoding="utf-8", newline="")
    print(f"wrote {path}")


def page_head(kicker: str, title: str, lede: str, actions: str = "") -> str:
    action_markup = f'<div class="page-actions">{actions}</div>' if actions else ""
    return f"""<header class="page-head">
<div>
<p class="page-kicker">{kicker}</p>
<h1 class="page-title">{title}</h1>
<p class="page-lede">{lede}</p>
</div>
{action_markup}
</header>
"""


def tabs(items, active: str) -> str:
    links = []
    for label, href in items:
        mark = ' aria-current="page"' if label == active else ""
        links.append(f'<a href="{href}"{mark}>{label}</a>')
    return '<nav class="tabs" aria-label="Sections">' + "".join(links) + "</nav>\n"


def empty_panel(title: str, copy: str, href: str | None = None, label: str | None = None) -> str:
    action = f'<a class="button" href="{href}">{label}</a>' if href and label else ""
    return f"""<section class="empty-panel">
<h2>{title}</h2>
<p>{copy}</p>
{action}
</section>
"""


def skeleton_cards(count: int) -> str:
    card = """<article class="person-card" aria-label="Loading person">
<span class="person-card__avatar" aria-hidden="true"></span>
<div class="person-card__copy">
<span class="sk-line sk-line--name" aria-hidden="true"></span>
<span class="sk-line sk-line--meta" aria-hidden="true"></span>
</div>
<div class="person-card__actions" aria-hidden="true">
<span class="sk-button"></span>
<span class="sk-button"></span>
</div>
</article>"""
    return '<p class="visually-hidden">Loading people.</p>\n<div class="people-grid">' + card * count + "</div>\n"


def field_row(label: str, value: str, action: str = "") -> str:
    return f"""<div class="field-row">
<div>
<span class="field-label">{label}</span>
<span class="field-value">{value}</span>
</div>
{action}
</div>
"""


EDIT = '<button class="button" type="button" disabled>Edit</button>'

# ---------- Friends ----------

FRIEND_TABS = [
    ("Friends", "/friends/"),
    ("Following", "/friends/following/"),
    ("Followers", "/friends/followers/"),
    ("Requests", "/friends/requests/"),
]

FRIEND_COPY = {
    "Friends": ("People", "Your friends load here. Names, presence and actions appear only after the account service returns data."),
    "Following": ("People", "Creators you follow load here. Nothing is invented while the account service is unavailable."),
    "Followers": ("People", "People who follow you load here. Names stay hidden until the account service answers."),
    "Requests": ("People", "Incoming requests load here. Each request shows who sent it and what it is attached to before you accept."),
}


def friends_page(tab: str) -> str:
    kicker, lede = FRIEND_COPY[tab]
    action = (
        '<button class="button" type="button" disabled>Ignore all</button>'
        if tab == "Requests"
        else '<button class="button" type="button" disabled>Add friend</button>'
    )
    body = page_head(kicker, tab, lede, action)
    body += tabs(FRIEND_TABS, tab)
    body += """<div class="toolbar">
<form class="page-search" role="search" action="/friends/" method="get">
<label class="visually-hidden" for="friend-search">Search people</label>
<input id="friend-search" type="search" name="q" placeholder="Search people" autocomplete="off" spellcheck="false">
</form>
<p class="toolbar__status">Loading</p>
</div>
"""
    body += skeleton_cards(6)
    return page(tab, body, busy=True)


for _tab in ("Friends", "Following", "Followers", "Requests"):
    slug = "" if _tab == "Friends" else _tab.lower() + "/"
    write(f"friends/{slug}index.html", friends_page(_tab))


# ---------- Settings ----------

SETTINGS = [
    (
        "account",
        "Account",
        "No signed-in account is attached to this build.",
        [
            ("Display name", "Not connected", True),
            ("Username", "Not connected", True),
            ("Email address", "Not connected", True),
            ("Phone number", "Not connected", False),
        ],
    ),
    (
        "security",
        "Security",
        "Sign-in is not connected, so passwords, passkeys and recovery are unavailable.",
        [
            ("Password", "Not connected", False),
            ("Passkeys", "None added", False),
            ("Two-step verification", "Not configured", False),
        ],
    ),
    (
        "privacy",
        "Privacy and content",
        "Profile and search visibility become configurable when account truth exists.",
        [
            ("Profile visibility", "Not configured", False),
            ("Search visibility", "Not configured", False),
            ("Who can send requests", "Not configured", False),
        ],
    ),
    (
        "notifications",
        "Notifications",
        "No notification channel is connected.",
        [
            ("Email notifications", "Not configured", False),
            ("Product updates", "Not configured", False),
        ],
    ),
    (
        "billing",
        "Billing",
        "Purchases, balances and payouts are not open in this build, so there is nothing to bill.",
        [
            ("Payment methods", "None", False),
            ("Subscriptions", "None", False),
            ("Payout account", "Not connected", False),
        ],
    ),
    (
        "sessions",
        "Sessions",
        "A signed-in session will appear here; this browser holds no account session.",
        [
            ("Active sessions", "None", False),
            ("Current device", "This browser", False),
        ],
    ),
    (
        "appearance",
        "Appearance",
        "The product is dark by design while the platform is in development.",
        [
            ("Theme", "Dark (fixed)", False),
            ("Motion", "Follows system", False),
        ],
    ),
]

settings_body = page_head(
    "Account",
    "Settings",
    "Account truth is not connected in this build. Each row shows where a real value will appear; none is invented.",
)
settings_body += '<fieldset class="settings-switch"><legend class="settings-legend">Settings sections</legend>'
settings_body += '<nav class="settings-nav" aria-label="Settings sections">'
for index, (slug, label, _, _) in enumerate(SETTINGS):
    checked = " checked" if index == 0 else ""
    settings_body += (
        f'<label class="settings-option"><input class="settings-radio" type="radio" '
        f'name="settings-section" id="settings-{slug}"{checked}><span>{label}</span></label>'
    )
settings_body += '</nav><div class="settings-panels">'
for slug, label, note, rows in SETTINGS:
    settings_body += f'<section class="settings-section" id="settings-panel-{slug}"><h2>{label}</h2><p class="settings-note">{note}</p>'
    for row_label, value, editable in rows:
        settings_body += field_row(row_label, value, EDIT if editable else "")
    settings_body += "</section>"
settings_body += "</div></fieldset>\n"
write("settings/index.html", page("Settings", settings_body))


# ---------- Disputes ----------

DISPUTE_ART = """<div class="dispute-art" aria-hidden="true">
<svg viewBox="0 0 240 180" fill="none" xmlns="http://www.w3.org/2000/svg">
<rect x="18" y="42" width="132" height="94" rx="12" fill="currentColor" opacity="0.08"/>
<rect x="18" y="42" width="132" height="94" rx="12" stroke="currentColor" stroke-opacity="0.45"/>
<rect x="34" y="60" width="76" height="7" rx="3.5" fill="currentColor" opacity="0.5"/>
<rect x="34" y="78" width="100" height="5" rx="2.5" fill="currentColor" opacity="0.25"/>
<rect x="34" y="92" width="84" height="5" rx="2.5" fill="currentColor" opacity="0.25"/>
<rect x="34" y="108" width="46" height="14" rx="7" fill="currentColor" opacity="0.3"/>
<circle cx="166" cy="70" r="40" stroke="currentColor" stroke-opacity="0.75" stroke-width="8"/>
<circle cx="166" cy="70" r="15" fill="currentColor" opacity="0.18"/>
<path d="m195 100 24 24" stroke="currentColor" stroke-opacity="0.75" stroke-width="8" stroke-linecap="round"/>
<circle cx="166" cy="70" r="4" fill="currentColor" opacity="0.85"/>
</svg>
</div>
"""

dispute_body = page_head(
    "Trust and safety",
    "Reports and disputes",
    "A report is a request for review, not a removal. This build has no reports in review, so the table stays empty.",
    '<a class="button" href="/help">Review policy</a>',
)
dispute_body += f"""<section class="dispute-hero">
<div>
<h2>Nothing needs a decision right now.</h2>
<p>A report stays attached to the content it describes and moves through review. If the creator deletes that content, the report closes without a public decision.</p>
<ul>
<li>Content is not removed automatically when it is reported.</li>
<li>Age restrictions are applied only after review.</li>
<li>Every decision records its reason and its appeal path.</li>
</ul>
</div>
{DISPUTE_ART}
</section>
<div class="steps">
<div class="step"><strong>Report</strong><span>Choose the content and the reason.</span></div>
<div class="step"><strong>Review</strong><span>A moderator checks context against policy.</span></div>
<div class="step"><strong>Decision</strong><span>The outcome and appeal path are recorded.</span></div>
</div>
"""
dispute_body += tabs(
    [("All", "/disputes/"), ("Open", "/disputes/?status=open"), ("Resolved", "/disputes/?status=resolved")],
    "All",
)
dispute_body += """<div class="table" role="table" aria-label="Reports">
<div class="table__head" role="row"><span role="columnheader">Type</span><span role="columnheader">Content</span><span role="columnheader">Reason</span><span role="columnheader">Status</span></div>
<div class="table__empty" role="row">No reports in this view.</div>
</div>
"""
write("disputes/index.html", page("Reports and disputes", dispute_body, rail="/disputes"))


# ---------- Store ----------

store_body = page_head(
    "Marketplace",
    "Store",
    "The catalogue and checkout are not connected. The Store shows its empty state rather than invented listings.",
    '<a class="button" href="/exchange">Open the Exchange</a>',
)
store_body += tabs(
    [("Featured", "/store/"), ("Characters", "/store/?category=characters"), ("Items", "/store/?category=items"), ("Plugins", "/store/?category=plugins")],
    "Featured",
)
store_body += empty_panel(
    "No items are available.",
    "A listing appears here only after the catalogue and checkout are connected.",
    "/exchange",
    "Browse the Exchange",
)
write("store/index.html", page("Store", store_body, nav="store"))


# ---------- Search ----------

search_body = page_head(
    "Catalogue",
    "Search",
    "Search has no index behind it in this build. The field is real; the result source is not.",
)
search_body += """<form class="page-search page-search--wide" role="search" action="/search" method="get">
<label class="visually-hidden" for="page-search">Search Decay</label>
<input id="page-search" type="search" name="q" placeholder="Search experiences and creators" autocomplete="off" spellcheck="false">
<button class="button button--primary" type="submit">Search</button>
</form>
"""
search_body += empty_panel(
    "No results yet.",
    "Results will appear when the catalogue is connected. Until then, browse the listings that exist.",
    "/listings",
    "Browse Listings",
)
write("search/index.html", page("Search", search_body))


# ---------- Games ----------

games_body = page_head(
    "Creator",
    "Your games",
    "Projects live in the Creator workspace. No project is open in this build.",
    '<a class="button" href="/design">Open Creator</a>',
)
games_body += tabs([("All", "/games/"), ("Drafts", "/games/?tab=drafts"), ("Published", "/games/?tab=published")], "All")
games_body += empty_panel(
    "No projects yet.",
    "Create a project in the Creator workspace and it will appear here.",
    "/design",
    "Open Creator",
)
write("games/index.html", page("Your games", games_body, rail="/games", nav="design"))


# ---------- Connections ----------

connections_body = page_head(
    "People",
    "Connections",
    "Following and followers load here. Names appear only after the account service returns data.",
)
connections_body += tabs(
    [("Following", "/connections/?tab=following"), ("Followers", "/connections/?tab=followers")],
    "Following",
)
connections_body += skeleton_cards(6)
write("connections/index.html", page("Connections", connections_body, rail="/connections", busy=True))


# ---------- Fandoms ----------

fandoms_body = page_head(
    "Discovery",
    "Fandoms",
    "Communities you follow and their updates appear here once the catalogue exists.",
)
fandoms_body += empty_panel(
    "No fandoms followed yet.",
    "A fandom appears when you follow it from a listing.",
    "/listings",
    "Browse Listings",
)
write("fandoms/index.html", page("Fandoms", fandoms_body, rail="/fandoms"))


# ---------- Transactions ----------

transactions_body = page_head(
    "Wallet",
    "Transactions",
    "Balances and history are not connected, so no amount is shown.",
)
transactions_body += """<div class="table" role="table" aria-label="Transactions">
<div class="table__head" role="row"><span role="columnheader">Date</span><span role="columnheader">Description</span><span role="columnheader">Amount</span><span role="columnheader">Status</span></div>
<div class="table__empty" role="row">No transactions yet.</div>
</div>
"""
write("transactions/index.html", page("Transactions", transactions_body))


# ---------- About ----------

about_body = page_head(
    "Platform",
    "About Decay",
    "Decay is a real-time platform for creating, publishing and playing experiences. This site is its public product surface.",
)
about_body += """<div class="about-grid">
<article class="legal-copy">
<h2>The product</h2>
<p>Decay is built around experiences, characters and a shared exchange. The website is a client of platform truth, not a second source of truth for identity, builds, balances, inventory or running sessions.</p>
<h2>This build</h2>
<p>Accounts, creation tools, the catalogue and payments are not connected. Loading shapes and empty states are deliberate: they show where data will appear without pretending that data exists.</p>
<h2>Not here yet</h2>
<ul>
<li>No installer or download.</li>
<li>No public account creation.</li>
<li>No purchase, payout or persistent transaction.</li>
<li>No invented catalogue, player counts or customer claims.</li>
</ul>
<h2>How pages are built</h2>
<p>Every page is a static document served with the same header, sidebar and footer. There is no client framework, no external font or script host, and no third-party request behind any page.</p>
</article>
<aside class="about-note">
<h2>Status</h2>
<dl>
<dt>Build</dt><dd>Private</dd>
<dt>Accounts</dt><dd>Not connected</dd>
<dt>Catalogue</dt><dd>Preview only</dd>
<dt>Payments</dt><dd>Not connected</dd>
<dt>Creator</dt><dd>Workspace preview</dd>
</dl>
<a class="button" href="/privacy">Privacy</a>
<a class="button" href="/terms">Terms</a>
</aside>
</div>
"""
write("about/index.html", page("About Decay", about_body))


# ---------- News ----------

news_body = page_head(
    "Updates",
    "News",
    "Product notes appear here when there is something real to publish.",
)
news_body += empty_panel(
    "No posts yet.",
    "There is no editorial feed to keep current in this build, so nothing is backdated or invented.",
    "/about",
    "Read About Decay",
)
write("news/index.html", page("News", news_body))


# ---------- Help ----------

help_body = page_head(
    "Support",
    "Help",
    "Short paths into the surfaces that exist. No help article is invented.",
)
help_body += """<div class="help-grid">
<a class="help-card" href="/design"><h2>Start a project</h2><p>Open the Creator workspace and see the project, asset and publishing states.</p></a>
<a class="help-card" href="/disputes"><h2>Reports and disputes</h2><p>Understand what happens after content is reported, and how a decision is appealed.</p></a>
<a class="help-card" href="/settings"><h2>Account and settings</h2><p>See where account, privacy and session controls will live.</p></a>
<a class="help-card" href="/about"><h2>About this build</h2><p>What is connected, what is not, and why the empty states exist.</p></a>
</div>
"""
write("help/index.html", page("Help", help_body))


# ---------- Legal ----------

privacy_body = page_head("Legal", "Privacy", "This build keeps the data boundary small on purpose.")
privacy_body += """<article class="legal-copy">
<h2>What this site does</h2>
<p>These pages are static files. They do not set cookies, load third-party scripts, or create an account session.</p>
<h2>Delivery</h2>
<p>Cloudflare Pages delivers the files and may record standard request metadata for security and operations. No analytics, session replay or advertising script is attached.</p>
<h2>Data you enter</h2>
<p>A search field submits a query to the page. There is no search index or account service behind it in this build, so the query is not stored.</p>
<h2>Contact</h2>
<p>No contact channel is published while the product is private. Do not send personal data through the site.</p>
</article>
"""
write("privacy/index.html", page("Privacy", privacy_body))

terms_body = page_head("Legal", "Terms", "This build is for evaluation, not production use.")
terms_body += """<article class="legal-copy">
<h2>Evaluation build</h2>
<p>Decay is under development. The website may change or be unavailable without notice.</p>
<h2>No transactions</h2>
<p>No purchase, subscription, payout or balance is offered or guaranteed. Do not rely on this site for financial records.</p>
<h2>No availability commitment</h2>
<p>Running experiences are separate from this static surface. This site does not promise that any experience, account or catalogue entry remains available.</p>
<h2>Content</h2>
<p>Do not submit personal data, payment details, or content you do not have the rights to use.</p>
</article>
"""
write("terms/index.html", page("Terms", terms_body))

cookies_body = page_head("Legal", "Cookies", "This site does not set cookies.")
cookies_body += """<article class="legal-copy">
<h2>No banner is needed</h2>
<p>There are no analytics, advertising or preference cookies on these pages. The site does not create an account session, so there is nothing to consent to or withdraw.</p>
<h2>Delivery logs</h2>
<p>The CDN may record request metadata for security and operations. That is not a browser cookie and is not used to profile you on this site.</p>
</article>
"""
write("cookies/index.html", page("Cookies", cookies_body))


# ---------- Experience detail (loading) ----------

game_body = page_head(
    "Experience",
    "Loading experience",
    "The listing is loading. No title, creator, player count or build is invented while the catalogue is unavailable.",
)
game_body += """<nav class="breadcrumb" aria-label="Breadcrumb"><a href="/listings">Listings</a><span aria-hidden="true">/</span><span>Loading experience</span></nav>
<div class="detail-grid">
<div>
<div class="game-card__art detail-cover" aria-hidden="true"></div>
<span class="sk-line sk-line--name" aria-hidden="true"></span>
<span class="sk-line sk-line--meta" aria-hidden="true"></span>
</div>
<aside class="detail-panel">
<p class="detail-status">Loading</p>
<button class="button button--primary" type="button" disabled>Play</button>
<p class="field-value">The experience is not loaded in this build, so nothing is playable here.</p>
<a class="button" href="/listings">Back to Listings</a>
</aside>
</div>
"""
write("games/1/untitled-experience/index.html", page("Loading experience", game_body, busy=True))


# ---------- 404 ----------

not_found = page_head("Error 404", "Page not found", "The page you followed does not exist.")
not_found += empty_panel(
    "Nothing here.",
    "Return to the product Home or browse the listings that exist.",
    "/home",
    "Back to Home",
)
write("404.html", page("Page not found", not_found))


# ---------- Design: its own creator shell ----------

BRAND_HTML = re.search(r'<a class="brand".*?</a>', TEMPLATE, re.S)
assert BRAND_HTML is not None, "brand block missing from the Home document"
BRAND_HTML = BRAND_HTML.group(0)

SEARCH_HTML = re.search(r'<form class="search".*?</form>', TEMPLATE, re.S).group(0)
GEAR_SVG = re.search(r'<svg class="icon-button__icon".*?</svg>', TEMPLATE, re.S).group(0)
RAIL_HTML = re.search(r'<aside class="rail".*?</aside>', TEMPLATE, re.S).group(0)
HEAD_HTML = re.search(r'<head>.*?</head>', TEMPLATE, re.S).group(0)


def rail_icon(href: str) -> str:
    block = re.search(r'<a class="rail__link" href="' + re.escape(href) + r'"[^>]*>.*?</a>', RAIL_HTML, re.S)
    assert block is not None, f"no rail icon for {href}"
    return re.search(r'<svg class="rail__link-icon".*?</svg>', block.group(0), re.S).group(0)


def rail_item(label: str, target: str, icon_href: str, current: bool = False) -> str:
    mark = ' aria-current="page"' if current else ""
    return (
        f'<li><a class="rail__link" href="{target}"{mark}>{rail_icon(icon_href)}'
        f'<span class="rail__link-label">{label}</span></a></li>'
    )


gear_rail_icon = GEAR_SVG.replace("icon-button__icon", "rail__link-icon", 1)

creator_head = HEAD_HTML.replace("<title>Home · Decay</title>", "<title>Creator · Decay</title>")
assert creator_head != HEAD_HTML, "creator title not set"
creator_head = creator_head.replace(
    "</head>",
    '<link rel="stylesheet" href="/focused.css">\n<link rel="stylesheet" href="/creator.css">\n</head>',
)

creator_topbar = f"""<header class="topbar creator-topbar">
<div class="topbar__inner">
<div class="topbar__lead">{BRAND_HTML}<span class="creator-topbar__rule" aria-hidden="true"></span><span class="creator-topbar__product">Creator</span><span class="creator-topbar__project">No project selected</span></div>
{SEARCH_HTML}
<div class="topbar__actions"><a class="topbar__link" href="/home">Back to Decay</a><a class="icon-button" href="/settings" aria-label="Account settings">{GEAR_SVG}</a></div>
</div>
</header>"""

creator_rail = f"""<aside class="rail creator-rail" aria-label="Creator navigation">
<details class="rail__details" open="">
<summary class="rail__toggle"><span>Creator</span></summary>
<div class="rail__body">
<nav class="rail__nav" aria-label="Creator">
<section class="rail__section">
<h2 class="rail__heading"><span>Workspace</span></h2>
<ul class="rail__list">
{rail_item("Home", "#creator-home", "/home", True)}
{rail_item("Projects", "#creator-projects", "/games")}
{rail_item("Assets", "#creator-assets", "/character")}
{rail_item("Publish", "#creator-publish", "/discover/promising")}
</ul>
</section>
<section class="rail__section">
<h2 class="rail__heading"><span>Grow</span></h2>
<ul class="rail__list">
{rail_item("Insights", "#creator-insights", "/discover/popular")}
{rail_item("Team", "#creator-team", "/connections")}
</ul>
</section>
</nav>
<ul class="rail__list rail__list--tail">
<li><a class="rail__link" href="#creator-settings">{gear_rail_icon}<span class="rail__link-label">Workspace settings</span></a></li>
</ul>
<p class="rail__copyright">Creator is where projects, assets and publishing live.</p>
</div>
</details>
</aside>"""

creator_main = """<main id="main" class="main" tabindex="-1"><div class="main__inner">
<div class="creator-head" id="creator-home">
<p class="page-kicker">Workspace</p>
<h1 class="page-title">Creator home</h1>
<p class="page-lede">Projects, assets and publishing in the creator shell. Nothing is invented while the editor, asset and catalogue services are unavailable.</p>
<div class="page-actions"><button class="button button--primary" type="button" disabled>New project</button></div>
</div>
<div class="creator-grid">
<div>
<section class="creator-hero">
<div class="creator-panel creator-hero__copy">
<h2>Start with a project</h2>
<p>A project holds the build, its assets and its publishing history. Create one when the editor service is connected; until then the workspace stays empty.</p>
<div class="creator-actions"><button class="button" type="button" disabled>Open editor</button></div>
</div>
<div class="creator-panel">
<h2>Publishing checklist</h2>
<p>Every project passes the same three gates before it reaches the catalogue.</p>
<ul class="creator-checklist">
<li class="creator-check">Create the project</li>
<li class="creator-check">Test the build in a session</li>
<li class="creator-check">Publish to the catalogue</li>
</ul>
</div>
</section>
<section class="creator-section" id="creator-projects">
<div class="creator-section__head"><h2>Projects</h2><span class="creator-section__meta">0 projects</span></div>
<div class="creator-empty">No project selected. New and recent projects appear here.</div>
</section>
<section class="creator-section" id="creator-assets">
<div class="creator-section__head"><h2>Assets</h2><span class="creator-section__meta">0 assets</span></div>
<div class="creator-empty">No assets uploaded. Models, images and audio appear here once the asset service is connected.</div>
</section>
<section class="creator-section" id="creator-publish">
<div class="creator-section__head"><h2>Publishing</h2><span class="creator-section__meta">Idle</span></div>
<div class="creator-empty">No project is ready to publish. A build appears after it passes its test session.</div>
</section>
<section class="creator-section" id="creator-insights">
<div class="creator-section__head"><h2>Insights</h2><span class="creator-section__meta">No data</span></div>
<div class="creator-empty">No project data yet. Retention and session metrics appear after a build is live. <a class="creator-learn__link" href="/games">Open your games</a></div>
</section>
<section class="creator-section" id="creator-team">
<div class="creator-section__head"><h2>Team</h2><span class="creator-section__meta">1 seat</span></div>
<div class="creator-empty">No collaborators. Project roles appear here when a project is open.</div>
</section>
<section class="creator-section" id="creator-settings">
<div class="creator-section__head"><h2>Workspace settings</h2><span class="creator-section__meta">Not configured</span></div>
<div class="creator-empty">Workspace settings are not configured. <a class="creator-learn__link" href="/settings">Open account settings</a></div>
</section>
</div>
<aside class="creator-updates">
<h2>Updates</h2>
<div class="creator-update"><p>No creator updates yet. Notes appear here when there is something real to publish.</p></div>
<h2>Learn</h2>
<div class="creator-learn">
<a class="creator-learn__link" href="/help">How this build works</a>
<a class="creator-learn__link" href="/about">About Decay</a>
</div>
</aside>
</div>
</div></main>"""

CREATOR_DOC = f"""<!doctype html>
<html lang="en" dir="ltr">
{creator_head}
<body>
<a class="skip-link" href="#main">Skip to content</a>
{creator_topbar}
<div class="workspace">
{creator_rail}
{creator_main}
</div>
</body>
</html>
"""

assert CREATOR_DOC.count("<main") == 1
assert CREATOR_DOC.count("<h1") == 1
write("design/index.html", CREATOR_DOC)
print("all pages built from the Home shell")
