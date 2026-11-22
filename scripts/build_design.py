#!/usr/bin/env python3
"""Build the standalone design host from the design page the site generator writes.

Design lives at design.d8.ie, not under d8.ie, so its document must not assume the main site's paths. Links that
belong to the main product become absolute; its own styles, scripts, fonts and icons are copied beside it; and the
viewer scripts are dropped because the account session is host-only on d8.ie.
"""

from __future__ import annotations

import hashlib
import re
import shutil
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
EDGE = ROOT / "deploy" / "cloudflare" / "edge"
OUT = ROOT / "deploy" / "cloudflare" / "design"
MAIN = "https://d8.ie"

ASSET_FILES = {
    "site.css",
    "focused.css",
    "design.css",
    "product-theme.css",
    "tokens.css",
    "roboto.css",
    "builder-sans.css",
    "bio-fonts.css",
    "favicon.svg",
    "drag.js",
}

IDENTITY_CSS = """
/* ---- design.d8.ie -----------------------------------------------------------------------------------
 * Design has its own host, so it gets its own signal colour: a cool mint against the product's black, used only
 * on this surface. The rest of the page keeps the shared tokens, so the two hosts still feel related. */

body.design-site {
  --design-accent: #5fe3d2;
  --design-accent-soft: color-mix(in srgb, var(--design-accent) 16%, transparent);
  background:
    radial-gradient(70rem 34rem at 50% -14%, color-mix(in srgb, var(--design-accent) 12%, transparent), transparent 64%),
    var(--color-canvas);
}

body.design-site .design-topbar {
  border-block-end: var(--border-width) solid color-mix(in srgb, var(--design-accent) 18%, var(--color-border));
  background: color-mix(in srgb, var(--color-canvas) 86%, transparent);
  backdrop-filter: blur(12px);
}

body.design-site .design-topbar__product {
  padding: 0.2rem 0.5rem;
  border: var(--border-width) solid color-mix(in srgb, var(--design-accent) 38%, transparent);
  border-radius: 999px;
  background: var(--design-accent-soft);
  color: var(--design-accent);
  font-size: var(--text-xs);
  font-weight: 700;
  letter-spacing: 0.1em;
  text-transform: uppercase;
}

body.design-site .design-head .page-title {
  letter-spacing: -0.03em;
}

body.design-site .design-hero {
  border-color: color-mix(in srgb, var(--design-accent) 24%, var(--color-border));
  background:
    radial-gradient(90% 120% at 0% 0%, color-mix(in srgb, var(--design-accent) 10%, transparent), transparent 58%),
    var(--color-surface);
  box-shadow: inset 0 1px 0 color-mix(in srgb, var(--design-accent) 20%, transparent);
}

body.design-site .design-rail .rail__link[aria-current="page"] {
  color: var(--design-accent);
}

body.design-site .design-learn__link:hover {
  border-color: color-mix(in srgb, var(--design-accent) 45%, var(--color-border));
  color: var(--design-accent);
}

body.design-site .button--primary {
  border-color: transparent;
  background: linear-gradient(135deg, #9cf7ec, var(--design-accent));
  color: #07120f;
}
"""


def own_asset(path: str) -> bool:
    return path.lstrip("/") in ASSET_FILES or path.startswith(("/fonts/", "/assets/"))


def build() -> None:
    source = EDGE / "design" / "index.html"
    if not source.is_file():
        raise SystemExit("run scripts/build_pages.py first: design page is missing")
    text = source.read_text(encoding="utf-8")

    # The account session belongs to d8.ie and is host-only; these scripts would ask the design host for it.
    text = re.sub(r'\s*<script src="/viewer(?:-hint)?\.js[^"]*"[^>]*></script>', "", text)

    def rewrite(match: re.Match[str]) -> str:
        attribute, url = match.group(1), match.group(2)
        if url.startswith(("#", "mailto:", "tel:", "data:")):
            return match.group(0)
        if not url.startswith("/"):
            return match.group(0)
        path = url.split("?", 1)[0]
        if own_asset(path):
            return match.group(0)
        if path in ("/design", "/design/"):
            return f'{attribute}="/"'
        return f'{attribute}="{MAIN}{url}"'

    text = re.sub(r'\b(href|action)="([^"]*)"', rewrite, text)
    # The shared chrome also emits a legacy .ico link for the apex. Design ships the SVG favicon above; the cross-host
    # .ico would only be blocked by img-src 'self'.
    text = re.sub(r'<link rel="icon" href="https://d8\.ie/favicon\.ico"[^>]*>', "", text)
    if 'class="design-site"' not in text:
        text = text.replace("<body", '<body class="design-site"', 1)

    if OUT.exists():
        shutil.rmtree(OUT)
    OUT.mkdir(parents=True)

    for name in ASSET_FILES | {"_headers"}:
        asset = EDGE / name
        if asset.is_file():
            shutil.copy2(asset, OUT / name)

    fonts = EDGE / "fonts"
    if fonts.is_dir():
        shutil.copytree(fonts, OUT / "fonts")

    def copy_asset(relative: str) -> None:
        asset = EDGE / "assets" / relative
        if not asset.is_file():
            return
        target = OUT / "assets" / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(asset, target)

    for relative in set(re.findall(r'(?:href|src)="/assets/([^"?]+)', text)):
        copy_asset(relative)

    # The font face sheets name their files by absolute asset path, so the CSS has to be read to find them.
    for stylesheet in OUT.rglob("*.css"):
        for relative in set(re.findall(r'url\(["\']?/assets/([^"\')]+)', stylesheet.read_text(encoding="utf-8"))):
            copy_asset(relative)

    design_css = OUT / "design.css"
    design_css.write_text(design_css.read_text(encoding="utf-8") + IDENTITY_CSS, encoding="utf-8")
    digest = hashlib.sha256(design_css.read_bytes()).hexdigest()[:8]
    text = re.sub(r"/design\.css(?:\?v=[0-9a-f]+)?", f"/design.css?v={digest}", text)

    (OUT / "index.html").write_text(text, encoding="utf-8", newline="")
    print(f"design host built: {len(text)} bytes, {digest} design.css")


if __name__ == "__main__":
    build()
