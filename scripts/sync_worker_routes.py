#!/usr/bin/env python3
"""Check or add the zone routes for the origin's dynamic prefixes.

`wrangler deploy` uploads the Worker, but the patterns that send a path to it
are zone configuration, not deployment files. A prefix that is not routed falls
through to Pages and answers its 404, which is how `/market` shipped broken
once. The canonical list is `http::edge::DYNAMIC_PREFIXES`, so this script reads
that file rather than keeping a second copy that can drift.

    python scripts/sync_worker_routes.py --check
    python scripts/sync_worker_routes.py --apply

`--check` changes nothing and exits non-zero when a prefix is unrouted.
`--apply` creates the missing `d8.ie<prefix>*` routes on `decay-router`; it
never deletes a route, because static and redirect patterns can share the zone.

Requires `CLOUDFLARE_API_TOKEN`; `--apply` requires Workers Routes edit access.
"""

from __future__ import annotations

import argparse
import json
import os
import sys
import urllib.error
import urllib.request
from pathlib import Path

from dynamic_paths import dynamic_prefixes

ROOT = Path(__file__).resolve().parents[1]
ZONE = "d8.ie"
SCRIPT = "decay-router"
API = "https://api.cloudflare.com/client/v4"


def route_pattern(prefix: str) -> str:
    """The zone route for one dynamic prefix.

    The root is an exact pattern. `d8.ie/*` would send every path to the Worker, and the static tree behind Pages
    would stop answering.
    """
    return f"{ZONE}/" if prefix == "/" else f"{ZONE}{prefix}*"


def covered(prefix: str, existing: set[str]) -> bool:
    """Whether a route already sends this prefix to the Worker.

    Both shapes the zone holds are accepted: the canonical `d8.ie/admin/*` and the broader `d8.ie/admin*`, which
    Cloudflare matches on `/admin` and `/admin/...` alike. The account carries the broader form for the directory
    prefixes because that is what the earlier `--apply` created; refusing it would deploy-block on a difference that
    does not change which requests reach the Worker.
    """
    if prefix == "/":
        return f"{ZONE}/" in existing or f"{ZONE}/*" in existing
    stem = f"{ZONE}{prefix}"
    broader = f"{ZONE}{prefix.rstrip('/')}*"
    return any(route == broader or route.startswith(stem) for route in existing)


def call(method: str, path: str, payload: dict | None = None) -> object:
    token = os.environ.get("CLOUDFLARE_API_TOKEN")
    if not token:
        raise SystemExit("CLOUDFLARE_API_TOKEN is not set")
    body = json.dumps(payload).encode() if payload is not None else None
    request = urllib.request.Request(
        API + path,
        data=body,
        method=method,
        headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"},
    )
    try:
        with urllib.request.urlopen(request, timeout=30) as response:
            answer = json.load(response)
    except urllib.error.HTTPError as error:
        detail = error.read().decode(errors="replace")
        raise SystemExit(f"cloudflare {method} {path}: {error.code} {detail[:400]}") from error
    except OSError as error:
        raise SystemExit(f"cloudflare {method} {path}: {error}") from error
    if not answer.get("success"):
        raise SystemExit(f"cloudflare {method} {path}: {json.dumps(answer)[:400]}")
    return answer["result"]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--check", action="store_true", help="report missing routes, write nothing")
    action.add_argument("--apply", action="store_true", help="create the missing routes")
    arguments = parser.parse_args()

    zones = call("GET", f"/zones?name={ZONE}")
    if not isinstance(zones, list) or not zones:
        raise SystemExit(f"zone {ZONE} was not found")
    zone = zones[0]["id"]
    routes = call("GET", f"/zones/{zone}/workers/routes")
    existing = {route["pattern"] for route in routes}
    prefixes = dynamic_prefixes()
    missing = sorted(route_pattern(prefix) for prefix in prefixes if not covered(prefix, existing))

    if not missing:
        print(f"worker routes: {len(prefixes)} dynamic prefixes covered on {SCRIPT}")
        return 0
    if arguments.check:
        print(f"worker routes: {len(missing)} missing on {SCRIPT}")
        for pattern in missing:
            print(f"  {pattern}")
        return 1
    for pattern in missing:
        call("POST", f"/zones/{zone}/workers/routes", {"pattern": pattern, "script": SCRIPT})
        print(f"added {pattern}")
    print(f"worker routes: {len(missing)} added, {len(prefixes)} dynamic prefixes covered")
    return 0


if __name__ == "__main__":
    sys.exit(main())
