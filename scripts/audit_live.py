"""Crawl d8.ie from the known seeds and report every same-origin target that is not 200.

A redirect is a state to report, never a hop to follow: `/auth/discord/start` answers 303 to discord.com, and
following it made an earlier version of this audit read Discord's own bundles as if they were ours.
"""

import re
import sys
import urllib.error
import urllib.parse
import urllib.request

BASE = "https://d8.ie"
UA = {
    "User-Agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 "
    "(KHTML, like Gecko) Chrome/124.0 Safari/537.36"
}
SEEDS = [
    "/", "/home", "/about", "/news", "/help", "/privacy", "/terms", "/cookies",
    "/login", "/signup", "/catalog", "/search", "/search?q=body", "/character",
    "/friends", "/settings", "/experiences", "/users/1/decay",
    "/auth/discord/start", "/404-page-that-does-not-exist",
]
LINK = re.compile(rb'(?:href|src|action)="([^"#]+)"')
STATIC = {"css", "js", "png", "jpg", "svg", "ico", "glb", "webmanifest", "json", "txt"}


class NoRedirect(urllib.request.HTTPRedirectHandler):
    """Answer every 3xx as its own response."""

    def redirect_request(self, *_args, **_kwargs):
        return None


OPENER = urllib.request.build_opener(NoRedirect)


def fetch(path):
    request = urllib.request.Request(BASE + path, headers=UA)
    try:
        with OPENER.open(request, timeout=20) as response:
            return response.status, response.headers.get("Location", ""), response.read()
    except urllib.error.HTTPError as error:
        return error.code, error.headers.get("Location", ""), error.read()
    except Exception:  # noqa: BLE001
        return None, "", b""


def main():
    status = {}
    location = {}
    source = {}
    queue = list(SEEDS)
    while queue:
        path = queue.pop(0)
        if path in status:
            continue
        code, target, body = fetch(path)
        status[path] = code
        location[path] = target
        if code != 200 or path.rsplit(".", 1)[-1].lower() in STATIC:
            continue
        for raw in LINK.findall(body):
            link = urllib.parse.urlparse(raw.decode("utf-8", "replace"))
            if link.scheme or link.netloc:
                continue
            candidate = link.path + (("?" + link.query) if link.query else "")
            if not candidate.startswith("/") or len(status) > 900:
                continue
            source.setdefault(candidate, path)
            if candidate not in status:
                queue.append(candidate)
    print(f"{len(status)} internal targets")
    for path, code in sorted(status.items()):
        if code == 200:
            continue
        redirect = f" -> {location[path]}" if location.get(path) else ""
        print(f"  {code}{redirect} {path}   <- {source.get(path, '(seed)')}")


if __name__ == "__main__":
    sys.exit(main())
