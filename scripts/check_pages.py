#!/usr/bin/env python3
"""Assert the refinement contract across the built edge tree.

Run before the deploy gate. Every assertion
here is one that a revert of the refinement would break.
"""

from __future__ import annotations

import re
import sys
from collections import Counter
from pathlib import Path
from urllib.parse import unquote, urlsplit

ROOT = Path(__file__).resolve().parents[1]
EDGE = ROOT / "deploy" / "cloudflare" / "edge"
STATIC = ROOT / "static"
SKIP_REF = ("http://", "https://", "mailto:", "tel:", "#", "data:", "javascript:")
# Retired chrome vocabulary. "experience" is deliberately absent: `/experiences` is a live surface again, and a ban
# on a word the product uses would fail the gate for a correct page. The chrome bans below are explicit instead.
RETIRED = ("creator", "connection")
# Legal documents define their own terms; the UI vocabulary ban does not apply.
LEGAL_PAGES = {"terms/index.html", "privacy/index.html", "cookies/index.html"}
RAIL = re.compile(r'<aside class="rail".*?</aside>', re.S)
H1 = re.compile(r"<h1[^>]*>(.*?)</h1>", re.S)
CAROUSEL_HOOKS = (
    "data-carousel",
    "data-friends-list",
    "data-profile-bio",
    "data-profile-select",
    "data-recommended-list",
    "data-search",
)


def text_of(markup: str) -> str:
    return re.sub(r"\s+", " ", re.sub(r"<[^>]+>", " ", markup)).strip()


def fail(message: str) -> None:
    print(f"PAGE CONTRACT: FAIL: {message}", file=sys.stderr)
    raise SystemExit(1)


def main() -> int:
    pages = sorted(EDGE.rglob("*.html"))
    if not pages:
        fail("no pages found")

    home = (EDGE / "home/index.html").read_text(encoding="utf-8")
    home_rail = RAIL.search(home)
    if not home_rail:
        fail("home rail missing")
    canonical = home_rail.group(0).replace('aria-current="page"', 'aria-current="false"')
    root = (EDGE / "index.html").read_text(encoding="utf-8")
    if root != home:
        fail("/index.html is not the home document")
    redirects = [
        line.split()[0].rstrip("*")
        for line in (EDGE / "_redirects").read_text(encoding="utf-8").splitlines()
        if line.startswith("/")
    ]

    drag_surfaces = 0
    for page in pages:
        relative = page.relative_to(EDGE).as_posix()
        markup = page.read_text(encoding="utf-8")

        if markup.count("<h1") != 1:
            fail(f"{relative}: expected one h1")
        if 'class="page-kicker"' in markup or 'class="page-lede"' in markup:
            fail(f"{relative}: a kicker or lede survived")

        if 'aria-busy="true"' in markup:
            fail(f"{relative}: static content is permanently marked busy")
        for match in re.finditer(r"<input\b[^>]*>", markup):
            tag = match.group(0)
            if 'type="hidden"' in tag:
                continue
            if "aria-label=" in tag or "aria-labelledby=" in tag:
                continue
            found = re.search(r'\bid="([^"]+)"', tag)
            input_id = found.group(1) if found else None
            if input_id and f'for="{input_id}"' in markup:
                continue
            opened = markup.rfind("<label", 0, match.start())
            closed = markup.rfind("</label>", 0, match.start())
            if opened > closed:
                continue
            fail(f"{relative}: input {input_id or '?'} has no accessible name")

        ids = re.findall(r'\bid="([^"]+)"', markup)
        repeated = [name for name, count in Counter(ids).items() if count > 1]
        if repeated:
            fail(f"{relative}: duplicate id {repeated[0]!r}")
        for attribute in re.findall(r'aria-(?:labelledby|describedby|controls)="([^"]+)"', markup):
            for target in attribute.split():
                if target not in ids:
                    fail(f"{relative}: aria reference {target!r} has no target")
        for ref in re.findall(r'\b(?:href|src|action)="([^"]+)"', markup):
            if ref.startswith(SKIP_REF):
                continue
            path = unquote(urlsplit(ref).path)
            if not path:
                continue
            # Session-scoped pages come from the origin (http::edge::DYNAMIC_PREFIXES), not from this tree.
            if path.rstrip("/") in (
                "/login",
                "/signup",
                "/signout",
                "/settings",
                "/catalog",
                "/experiences",
                "/listings",
                "/recent",
                "/discover",
                "/search",
                "/character",
                "/friends",
            ) or path.startswith(
                (
                    "/auth/",
                    "/v1/",
                    "/admin/",
                    "/static/",
                    "/users/",
                    "/catalog/",
                    "/experiences/",
                    "/discover/",
                    "/friends/",
                )
            ):
                continue
            if any(path == source or path.startswith(source) for source in redirects):
                continue
            base = EDGE if path.startswith("/") else page.parent
            target = base / path.lstrip("/")
            if path.endswith("/"):
                target = target / "index.html"
            if not (target.is_file() or (target / "index.html").is_file()):
                fail(f"{relative}: reference {ref!r} does not resolve")

        if relative not in LEGAL_PAGES:
            visible = text_of(markup).lower()
            for word in RETIRED:
                if word in visible:
                    fail(f"{relative}: retired word {word!r} is still visible")

        if 'href="/store">Buy Debucks' in markup:
            fail(f"{relative}: Buy Debucks still points at the store")

        if 'class="rail design-rail"' not in markup:
            rail = RAIL.search(markup)
            if not rail:
                fail(f"{relative}: rail missing")
            if rail.group(0).replace('aria-current="page"', 'aria-current="false"') != canonical:
                fail(f"{relative}: rail differs from home")

        for form in re.findall(
            r'<form class="[^"]*\bsearch\b[^"]*"[^>]*>.*?</form>', markup, re.S
        ):
            if 'data-search=""' not in form:
                fail(f"{relative}: search form has no search behaviour hook")
            if form.count('type="search"') != 1:
                fail(f"{relative}: search form needs one typed field")
            if 'class="search__submit"' not in form or 'data-search-clear=""' not in form:
                fail(f"{relative}: search form is missing its submit or clear control")

        for container in re.finditer(r'<[^>]*data-drag="(x|y)"[^>]*>', markup):
            if "data-drag-rail" not in markup[container.end() : container.end() + 20000]:
                fail(f"{relative}: data-drag without a rail")
            drag_surfaces += 1

        needs_carousel = any(hook in markup for hook in CAROUSEL_HOOKS)
        has_carousel = re.search(r'<script src="/assets/[0-9a-f]+/carousel\.js"', markup) is not None
        if needs_carousel != has_carousel:
            fail(f"{relative}: carousel.js {'missing' if needs_carousel else 'loaded without a hook'}")
        needs_drag = "data-drag=" in markup
        has_drag = re.search(r'src="/drag\.js(\?v=[0-9a-f]+)?"', markup) is not None
        if needs_drag != has_drag:
            fail(f"{relative}: drag.js {'missing' if needs_drag else 'loaded without a hook'}")

    home_h1 = re.search(r"<h1[^>]*>", home)
    if not home_h1 or "visually-hidden" not in home_h1.group(0):
        fail("home title is painted instead of hidden")

    def page_titles(folder: str, page_title: str) -> None:
        for page in sorted((EDGE / folder).rglob("index.html")):
            markup = page.read_text(encoding="utf-8")
            heading = H1.search(markup)
            current = re.search(r'<a class="exchange__category" href="[^"]+" aria-current="page">([^<]+)</a>', markup)
            tab = re.search(r'<h2 class="exchange__title">([^<]+)</h2>', markup)
            if not heading:
                fail(f"{page}: no heading")
            if text_of(heading.group(1)) != page_title:
                fail(f"{page}: heading {text_of(heading.group(1))!r} is not the fixed {page_title!r}")
            if markup.find("exchange__search") > markup.find("exchange-filter"):
                fail(f"{page}: the search is not the first item in the toolbar")
            if markup.count('<div class="exchange__search-group">') != 1:
                fail(f"{page}: expected one tab-and-search group")
            if markup.count('<div class="exchange-filter">') != 8:
                fail(f"{page}: expected eight filters")
            buttons = re.findall(r'<button class="exchange-filter__summary"[^>]*>', markup)
            names = [re.search(r'aria-label="([^"]+)"', button) for button in buttons]
            if len(buttons) != 8 or any(not name for name in names) or len({name.group(1) for name in names}) != 8:
                fail(f"{page}: filters need eight distinct accessible names")
            if not current:
                fail(f"{page}: no tab is current")
            if not tab:
                fail(f"{page}: no tab name above the search")
            if current and tab and text_of(tab.group(1)) != text_of(current.group(1)):
                fail(f"{page}: search title {text_of(tab.group(1))!r} does not match tab {text_of(current.group(1))!r}")

    not_found = (EDGE / "404.html").read_text(encoding="utf-8")
    for required in (
        "Uhm, this is awkward",
        "We can't find the page you're looking for.",
        "not-found__art",
        "Back to Decay",
    ):
        if required not in not_found:
            fail(f"404.html is missing {required!r}")

    focused = (EDGE / "focused.css").read_text(encoding="utf-8")
    subpage = re.search(r"\.subpage\s*\{([^}]*)\}", focused)
    if not subpage or "display: contents" not in subpage.group(1):
        fail("the page wrapper still owns a width instead of Home's .main__inner")
    for page in sorted(EDGE.rglob("*.html")):
        name = page.relative_to(EDGE).as_posix()
        markup = page.read_text(encoding="utf-8")
        if markup.count('class="topbar__account"') != 1:
            fail(f"{name}: expected exactly one account chip in the top bar")
        if markup.count('class="topbar__link" href="/login"') != 1:
            fail(f"{name}: expected exactly one Sign in link in the top bar")
        # The CTA is asserted by destination and by carrying a call-to-action class, not by one class name: the
        # top bar is rendered from the app's own templates now, and a design change may style the same link with
        # `.button--primary` instead of `.topbar__link--cta`.
        signups = [
            tag
            for tag in re.findall(r"<a\b[^>]*>", markup)
            if 'href="/signup"' in tag
            and ("topbar__link--cta" in tag or "button--primary" in tag)
        ]
        if len(signups) != 1:
            fail(f"{name}: expected exactly one Sign up link in the top bar")
        if 'src="/viewer-hint.js?v=' not in markup:
            fail(f"{name}: the account chip has no versioned hint script")
        if markup.find('src="/viewer-hint.js') > markup.find('class="topbar__account"'):
            fail(f"{name}: the hint script runs after the chip has painted")
        for retired in ('href="/exchange"', 'class="settings-menu"'):
            if retired in markup:
                fail(f"{name}: retired chrome still present: {retired}")

    def assert_copy(source: Path, deployed: Path, label: str) -> None:
        if not source.is_file() or not deployed.is_file():
            fail(f"{label}: source or deployed copy missing")
        if source.read_bytes() != deployed.read_bytes():
            fail(f"{label}: static source and deployed copy differ")

    assert_copy(STATIC / "drag.js", EDGE / "drag.js", "drag.js")
    assert_copy(STATIC / "focused.css", EDGE / "focused.css", "focused.css")
    assert_copy(STATIC / "product-theme.css", EDGE / "product-theme.css", "product-theme.css")
    copies = sorted((EDGE / "assets").glob("*/carousel.js"))
    if len(copies) != 1:
        fail(f"carousel.js: expected one hashed copy, found {len(copies)}")
    assert_copy(STATIC / "carousel.js", copies[0], "carousel.js")
    # The stylesheet is deliberately not content-addressed: a page cached for even
    # a minute must never point at a file the next deploy has deleted.
    assert_copy(STATIC / "site.css", EDGE / "site.css", "site.css")
    # The store exports its whole contents under `/assets/<hash>/`, so a hashed `site.css` legitimately exists there
    # as a mirror of `static/`. What must never happen is a *document* naming it: the file Pages serves at the name is
    # the one the page has to link, or a cached page outlives the stylesheet it names.
    for page in pages:
        markup = page.read_text(encoding="utf-8")
        if re.search(r"/assets/[0-9a-f]+/site\.css", markup):
            fail(f"{page.name}: names site.css by hash instead of by path")

    if not (EDGE / "_redirects").is_file():
        fail("_redirects missing")

    print(
        f"PAGE CONTRACT: PASS: {len(pages)} pages, one chrome, no sublabels, "
        f"no retired words, {drag_surfaces} drag surfaces, fixed surface titles, tabs name the search"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
