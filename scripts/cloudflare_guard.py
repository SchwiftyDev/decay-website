#!/usr/bin/env python3
"""Zero-spend Cloudflare guard for the Decay website.

Local checks are deterministic and need no credentials. The Cloudflare check
proves that the account still has the three expected R2 buckets, that every
bucket is empty, that public r2.dev access is disabled, that the retention rules
exist and that no subscription has a positive fixed price.

Run the deploy wrapper, not `wrangler pages deploy` directly.
"""

from __future__ import annotations

import argparse
import os
import re
import shutil
import subprocess
import sys
import tomllib
import urllib.parse
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
EDGE = ROOT / "deploy" / "cloudflare" / "edge"
CONFIG = ROOT / "spec" / "cloudflare.toml"
ROUTES = ROOT / "deploy" / "cloudflare" / "routes.toml"
API = "https://api.cloudflare.com/client/v4"

BANNED = (
    "being rebuilt",
    "under construction",
    "coming soon",
    "pre-launch",
    "lorem ipsum",
    "todo",
    "tbd",
    "r2.dev",
)

REQUIRED_LIFECYCLE = {
    "decay-public": ("smoke-1d", "tmp-7d"),
    "decay-private": ("quarantine-7d", "exports-7d", "shards-30d"),
    "decay-backups": ("postgres-30d", "config-90d", "audit-90d"),
}


REQUIRED_METRICS = (
    "r2_storage_bytes",
    "r2_class_a_operations",
    "r2_class_b_operations",
    "worker_requests_per_day",
    "kv_reads_per_day",
    "kv_writes_per_day",
    "d1_reads_per_day",
    "d1_writes_per_day",
    "d1_storage_bytes",
    "pages_builds_per_month",
)

TIER_KEYS = ("warn", "restrict", "block")


class GuardError(RuntimeError):
    """A gate refused."""


def load_toml(path: Path) -> dict:
    with path.open("rb") as handle:
        return tomllib.load(handle)


def fail(message: str) -> None:
    raise GuardError(message)


def check_links(page: Path, text: str) -> None:
    for raw in re.findall(r'\s(?:href|src)="([^"]+)"', text):
        if raw.startswith(("#", "mailto:", "tel:")):
            if raw.startswith("#") and raw != "#":
                if f'id="{raw[1:]}"' not in text:
                    fail(f"{page}: missing fragment {raw}")
            continue
        parsed = urllib.parse.urlsplit(raw)
        if parsed.scheme or parsed.netloc:
            fail(f"{page}: external reference {raw}")
        target_path = urllib.parse.unquote(parsed.path)
        # The origin owns these paths (see http::edge::DYNAMIC_PREFIXES); the static tree never holds them, so a
        # link to one is not a dead link.
        if target_path.rstrip("/") in ("/login", "/signup", "/signout", "/settings") or target_path.startswith(
            ("/auth/", "/v1/", "/admin/", "/static/", "/users/")
        ):
            continue
        if target_path.startswith("/"):
            target = EDGE / target_path.lstrip("/")
        else:
            target = page.parent / target_path
        if target_path == "" or target_path.endswith("/"):
            target = target / "index.html"
        elif target.is_dir():
            target = target / "index.html"
        try:
            target.resolve().relative_to(EDGE.resolve())
        except ValueError:
            fail(f"{page}: link escapes the edge tree: {raw}")
        if not target.is_file():
            fail(f"{page}: dead link {raw} -> {target.relative_to(ROOT)}")
        if parsed.fragment and target.suffix == ".html":
            target_text = target.read_text(encoding="utf-8")
            if f'id="{parsed.fragment}"' not in target_text:
                fail(f"{page}: missing fragment {raw}")


def budget_plan() -> dict[str, dict[str, int]]:
    """Resolve every free-tier line into absolute warn/restrict/block caps.

    Fractions live in one place, so lifting a limit is an edit to
    `spec/cloudflare.toml` rather than a change to the site or the guard.
    """
    spec = load_toml(CONFIG)
    free = spec.get("free_tier")
    if not free:
        fail("cloudflare.toml has no [free_tier] table")
    tiers = spec.get("tiers") or {}
    defaults = {key: tiers.get(key) for key in TIER_KEYS}
    if any(value is None for value in defaults.values()):
        fail("cloudflare.toml [tiers] needs warn, restrict and block")
    plan: dict[str, dict[str, int]] = {}
    for metric in REQUIRED_METRICS:
        if metric not in free:
            fail(f"cloudflare.toml has no free_tier.{metric}")
        limit = int(free[metric])
        if limit <= 0:
            fail(f"free_tier.{metric} is {limit}; a line must be positive")
        override = tiers.get(metric) or {}
        if not isinstance(override, dict):
            fail(f"tiers.{metric} must be a table of warn/restrict/block")
        fractions = {**defaults, **override}
        values = [float(fractions[key]) for key in TIER_KEYS]
        if not 0.0 < values[0] < values[1] < values[2] < 1.0:
            fail(f"{metric} tiers are {values}; they must ascend and stay below 1.0")
        plan[metric] = {"limit": limit, **{key: int(limit * value) for key, value in zip(TIER_KEYS, values)}}
    return plan


def check_local() -> None:
    config = load_toml(CONFIG)["static_tree"]
    routes = load_toml(ROUTES)["routes"]
    files = sorted(p for p in EDGE.rglob("*") if p.is_file())
    total = sum(p.stat().st_size for p in files)
    largest = max(files, key=lambda p: p.stat().st_size)
    if len(files) > int(config["max_files"]):
        fail(f"edge tree has {len(files)} files, cap {config['max_files']}")
    if total > int(config["max_total_bytes"]):
        fail(f"edge tree has {total} bytes, cap {config['max_total_bytes']}")
    if largest.stat().st_size > int(config["max_file_bytes"]):
        fail(f"{largest} is {largest.stat().st_size} bytes, cap {config['max_file_bytes']}")

    paths = set()
    for route in routes:
        path = route["path"]
        target = EDGE / route["file"]
        if path in paths:
            fail(f"duplicate route {path}")
        paths.add(path)
        if not target.is_file():
            fail(f"route {path} points at missing {route['file']}")
        if route.get("index") is not False:
            fail(f"route {path} is indexable during private development")
        if route.get("shell") != "public":
            fail(f"route {path} does not use the public shell")

    for page in sorted(EDGE.rglob("*.html")):
        text = page.read_text(encoding="utf-8")
        lower = text.lower()
        if not lower.startswith("<!doctype html>"):
            fail(f"{page}: missing doctype")
        if '<meta name="robots" content="noindex, nofollow">' not in text:
            fail(f"{page}: missing noindex")
        if '<main id="main"' not in text:
            fail(f"{page}: missing main landmark")
        if text.count("<h1") != 1:
            fail(f"{page}: expected exactly one h1")
        if re.search(r"<iframe\b", lower):
            fail(f"{page}: iframe")
        if re.search(r"\son[a-z]+\s*=", lower):
            fail(f"{page}: inline event handler")
        if "javascript:" in lower:
            fail(f"{page}: javascript URL")
        if re.search(r"\sstyle\s*=", lower):
            fail(f"{page}: inline style")
        for word in BANNED:
            if word in lower:
                fail(f"{page}: banned string {word!r}")
        check_links(page, text)

    for css_path in sorted(EDGE.rglob("*.css")):
        css = css_path.read_text(encoding="utf-8")
        css_lower = css.lower()
        if "@import" in css_lower or "url(http" in css_lower:
            fail(f"{css_path}: imports or references an external resource")
        if css.count("{") != css.count("}"):
            fail(f"{css_path}: unbalanced braces")

    headers = (EDGE / "_headers").read_text(encoding="utf-8").lower()
    for required in (
        "content-security-policy",
        "default-src 'none'",
        "style-src 'self'",
        "img-src 'self' data:",
        "font-src 'self'",
        "script-src 'self'",
        "form-action 'self'",
        "frame-ancestors 'none'",
        "x-frame-options: deny",
        "x-content-type-options: nosniff",
        "referrer-policy: no-referrer",
    ):
        if required not in headers:
            fail(f"_headers missing {required}")
    if "disallow: /" not in (EDGE / "robots.txt").read_text(encoding="utf-8").lower():
        fail("robots.txt is not disallowing the private site")

    plan = budget_plan()
    for metric, caps in plan.items():
        print(
            f"budget: {metric} line {caps['limit']:,} "
            f"warn {caps['warn']:,} restrict {caps['restrict']:,} block {caps['block']:,}"
        )
    ceiling = (load_toml(CONFIG).get("zero_spend") or {}).get("monthly_ceiling_usd")
    if ceiling is None:
        fail("cloudflare.toml [zero_spend] has no monthly_ceiling_usd")
    print(f"budget: total ceiling {int(ceiling)} USD/month; Cloudflare subscriptions must stay at 0")
    print(
        f"local: {len(files)} files, {total} bytes, largest {largest.stat().st_size} bytes; "
        f"{len(routes)} routes; no dead links; no external references"
    )


def api_get(path: str) -> object:
    token = os.environ.get("CLOUDFLARE_API_TOKEN")
    if not token:
        fail("CLOUDFLARE_API_TOKEN is not set")
    request = urllib.request.Request(
        API + path,
        headers={"Authorization": f"Bearer {token}", "Accept": "application/json"},
    )
    with urllib.request.urlopen(request, timeout=30) as response:
        payload = __import__("json").loads(response.read())
    if not payload.get("success"):
        errors = payload.get("errors") or []
        fail(f"Cloudflare API {path} failed: {errors}")
    return payload.get("result")


def run_wrangler(*args: str) -> str:
    npx = shutil.which("npx.cmd") or shutil.which("npx")
    if not npx:
        fail("npx is not available; install Node and Wrangler first")
    completed = subprocess.run(
        [npx, "wrangler", *args],
        cwd=ROOT,
        capture_output=True,
        encoding="utf-8",
        errors="replace",
        timeout=120,
        check=False,
    )
    output = (completed.stdout or "") + (completed.stderr or "")
    if completed.returncode != 0:
        fail(f"wrangler {' '.join(args)} failed: {output.strip()}")
    return output


def check_cloudflare() -> None:
    config = load_toml(CONFIG)["zero_spend"]
    blocked_storage = budget_plan()["r2_storage_bytes"]["block"]
    if int(config["r2_max_bytes"]) > blocked_storage:
        fail(
            f"r2_max_bytes is {config['r2_max_bytes']}, above the {blocked_storage}-byte "
            "block tier of the storage line"
        )
    account = os.environ.get("CLOUDFLARE_ACCOUNT_ID")
    if not account:
        fail("CLOUDFLARE_ACCOUNT_ID is not set")

    subscriptions = api_get(f"/accounts/{account}/subscriptions") or []
    for subscription in subscriptions:
        price = float(subscription.get("price") or 0)
        name = (subscription.get("rate_plan") or {}).get("public_name", "unknown")
        if price > 0:
            fail(f"subscription {name} has a positive fixed price: {price}")
        print(f"cloudflare: subscription {name} fixed price {price}")

    unbound = load_toml(CONFIG).get("unbound") or {}
    for name, path in (
        ("kv", f"/accounts/{account}/storage/kv/namespaces"),
        ("d1", f"/accounts/{account}/d1/database"),
        ("queues", f"/accounts/{account}/queues"),
        ("pages_product", f"/accounts/{account}/pages/projects"),
    ):
        if not unbound.get(name):
            continue
        bound = api_get(path) or []
        if isinstance(bound, dict):
            bound = bound.get("queues") or [bound]
        if bound:
            fail(f"{name} is bound on this account; cloudflare.toml [unbound] says it must not be")
        print(f"cloudflare: {name} unbound")

    buckets = api_get(f"/accounts/{account}/r2/buckets") or {}
    names = {bucket["name"] for bucket in buckets.get("buckets", [])}
    expected = set(config["r2_buckets"])
    if names != expected:
        fail(f"R2 buckets are {sorted(names)}, expected {sorted(expected)}")

    for bucket in sorted(expected):
        info = run_wrangler("r2", "bucket", "info", bucket)
        object_match = re.search(r"object_count:\s*(\d+)", info)
        size_match = re.search(r"bucket_size:\s*([0-9.]+)\s*([KMGT]?B)", info)
        if not object_match or not size_match:
            fail(f"could not read object count or size for {bucket}")
        objects = int(object_match.group(1))
        if objects > int(config["r2_max_objects"]):
            fail(f"{bucket} has {objects} objects, cap {config['r2_max_objects']}")
        if size_match.group(1) != "0" or size_match.group(2) != "B":
            fail(f"{bucket} has {size_match.group(0)}, cap {config['r2_max_bytes']} bytes")
        dev_url = run_wrangler("r2", "bucket", "dev-url", "get", bucket)
        if "disabled" not in dev_url.lower():
            fail(f"{bucket} has public r2.dev access enabled")
        lifecycle = run_wrangler("r2", "bucket", "lifecycle", "list", bucket)
        if "Default Multipart Abort Rule" not in lifecycle:
            fail(f"{bucket} is missing the multipart abort rule")
        for rule in REQUIRED_LIFECYCLE[bucket]:
            if rule not in lifecycle:
                fail(f"{bucket} is missing lifecycle rule {rule}")
        print(f"cloudflare: {bucket} objects={objects} size=0 B dev-url=disabled lifecycle=ok")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--local", action="store_true", help="check the static tree")
    parser.add_argument("--cloudflare", action="store_true", help="check the live account")
    args = parser.parse_args()
    if not args.local and not args.cloudflare:
        args.local = True
    try:
        if args.local:
            check_local()
        if args.cloudflare:
            check_cloudflare()
    except GuardError as error:
        print(f"ZERO-SPEND GATE: FAIL: {error}", file=sys.stderr)
        return 1
    print("ZERO-SPEND GATE: PASS")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
