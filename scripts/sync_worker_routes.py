#!/usr/bin/env python3
"""Check or add the zone routes for the origin's dynamic prefixes.

`wrangler deploy` uploads the Worker, but the patterns that send a path to it
are zone configuration, not deployment files. A prefix that is not routed falls
through to Pages and answers its 404, which is how `/catalog` shipped broken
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
import re
import sys
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
EDGE = ROOT / "crates" / "decay-web" / "src" / "http" / "edge.rs"
ZONE = "d8.ie"
SCRIPT = "decay-router"
API = "https://api.cloudflare.com/client/v4"


def dynamic_prefixes() -> list[str]:
    """The paths the origin answers itself, in source order."""
    text = EDGE.read_text(encoding="utf-8")
    try:
        block = text.split("pub const DYNAMIC_PREFIXES", 1)[1].split("];", 1)[0]
    except IndexError as error:
        raise SystemExit(f"{EDGE}: DYNAMIC_PREFIXES not found") from error
    prefixes = re.findall(r'"([^"]+)"', block)
    if not prefixes:
        raise SystemExit(f"{EDGE}: DYNAMIC_PREFIXES is empty")
    return prefixes


def route_pattern(prefix: str) -> str:
    """The zone route for one dynamic prefix.

    The root is an exact pattern. `d8.ie/*` would send every path to the Worker, and the static tree behind Pages
    would stop answering.
    """
    return f"{ZONE}/" if prefix == "/" else f"{ZONE}{prefix}*"


def covered(prefix: str, existing: set[str]) -> bool:
    """Whether a route already sends this prefix to the Worker."""
    if prefix == "/":
        return f"{ZONE}/" in existing or f"{ZONE}/*" in existing
    return any(route.startswith(f"{ZONE}{prefix}") for route in existing)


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
