#!/usr/bin/env python3
"""Report what d8.ie is actually serving, and fail when it is stale.

`ship.bat` runs this after a deploy. A static page that is still the previous
deployment answers 200 like the new one, so the check compares the SHA-256 of
the live bytes with `deploy/cloudflare/edge`; only a hash match proves the
upload landed. The origin check asks the local listener directly and the public
hostname through the tunnel, which also proves the Worker is still signing
dynamic requests.

Read-only: no cookies, no credentials, nothing written.

    python scripts/ship_status.py [all|origin|static]
"""

from __future__ import annotations

import hashlib
import sys
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
EDGE = ROOT / "deploy" / "cloudflare" / "edge"
SITE = "https://d8.ie"
LOCAL = "http://127.0.0.1:8080"
STATIC = ("about/index.html", "viewer.js", "viewer-hint.js", "site.css")

failures: list[str] = []


class NoRedirect(urllib.request.HTTPRedirectHandler):
    """A redirect is an answer here, not something to follow."""

    def redirect_request(self, *args, **kwargs):  # noqa: D102 - stdlib hook
        return None


OPENER = urllib.request.build_opener(NoRedirect)
# Cloudflare refuses a bare `Python-urllib/3.x` with 403, so the check says who it is.
OPENER.addheaders = [
    ("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"),
    ("Accept", "*/*"),
]


def status(url: str, host: str | None = None) -> tuple[int | None, str]:
    headers = {"Host": host} if host else {}
    request = urllib.request.Request(url, headers=headers)
    try:
        with OPENER.open(request, timeout=15) as response:
            return response.status, response.headers.get("Location", "")
    except urllib.error.HTTPError as error:
        return error.code, error.headers.get("Location", "")
    except OSError as error:
        return None, str(error)


def status_and_headers(url: str) -> tuple[int | None, object]:
    try:
        with OPENER.open(urllib.request.Request(url), timeout=15) as response:
            return response.status, response.headers
    except urllib.error.HTTPError as error:
        return error.code, error.headers
    except OSError:
        return None, {}


def fetch(url: str) -> bytes | None:
    try:
        with OPENER.open(urllib.request.Request(url), timeout=20) as response:
            return response.read()
    except (OSError, urllib.error.HTTPError) as error:
        print(f"        {url}: {error}")
        return None


def ok(label: str, detail: str) -> None:
    print(f"  ok    {label:<8}  {detail}")


def fail(label: str, detail: str) -> None:
    failures.append(detail)
    print(f"  FAIL  {label:<8}  {detail}")


def check_origin() -> None:
    # `/healthz`, not `/home`: the home page is dynamic, and the origin refuses an unsigned request to a dynamic path
    # with a 404 by design - asking it for `/home` would report a healthy process as a failed one.
    code, _ = status(f"{LOCAL}/healthz", host="d8.ie")
    if code == 200:
        ok("origin", "127.0.0.1:8080 /healthz 200")
    else:
        fail("origin", f"127.0.0.1:8080 /healthz {code or 'no answer'}")

    code, location = status(f"{SITE}/login")
    if code == 200:
        ok("public", "/login 200")
    else:
        fail("public", f"/login {code or 'no answer'}")

    # `/home` is the account's page: only the origin can render it, and only the anonymous answer is cacheable. A
    # 200 with this policy proves both the zone route and the Worker's copy of the dynamic list are current.
    code, headers = status_and_headers(f"{SITE}/home")
    cache = headers.get("Cache-Control", "")
    if code == 200 and cache == "public, max-age=60, must-revalidate":
        ok("public", "/home 200 from the origin, cacheable for a minute")
    elif code == 200:
        fail("public", f"/home 200 with cache-control {cache!r} - the edge is serving a snapshot")
    else:
        fail("public", f"/home {code or 'no answer'}")

    code, location = status(f"{SITE}/settings")
    if code in (303, 307, 308) and "/login" in location:
        ok("public", f"/settings {code} -> /login")
    elif code == 200:
        ok("public", "/settings 200 (signed in)")
    else:
        fail("public", f"/settings {code or 'no answer'} {location}")


def live_url(path: str) -> str:
    return f"{SITE}/{path.replace('/index.html', '/')}"


def check_static() -> None:
    for path in STATIC:
        with_bytes = (EDGE / path).read_bytes()
        expected = hashlib.sha256(with_bytes).hexdigest()
        live = fetch(live_url(path))
        if live is None:
            fail("static", f"{path}: not served")
        elif hashlib.sha256(live).hexdigest() != expected:
            fail("static", f"{path}: live bytes differ from the tree ({len(live)} vs {len(with_bytes)} bytes)")
        else:
            ok("static", f"{path} matches ({len(live)} bytes)")


def main() -> int:
    mode = sys.argv[1] if len(sys.argv) > 1 else "all"
    if mode not in ("all", "origin", "static"):
        print(f"usage: ship_status.py [all|origin|static], not {mode!r}", file=sys.stderr)
        return 2

    print(f"  live check: {SITE} ({mode})")
    if mode in ("all", "origin"):
        check_origin()
    if mode in ("all", "static"):
        check_static()

    if failures:
        print(f"  {len(failures)} check(s) failed")
        return 1
    print("  every check passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
