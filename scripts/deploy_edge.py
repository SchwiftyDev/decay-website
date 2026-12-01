#!/usr/bin/env python3
"""Render the whole public site from the database and publish it to the edge (I6).

The edge serves pages as content-addressed objects. This is the one command that produces them from the site's own
rows and puts them in `decay-public`:

  1. `decay-web render --site` reads the database and writes the capture: the fallback shells, the copy pages,
     `/market` and the anonymous `/games` list. A game's own page is deliberately not in it: it renders the visitor's
     launch form, and a snapshot of that says "sign in" to a player who is.
  2. The capture is checked here rather than trusted: every object's name is the sha256 of its bytes, every object the
     map names exists, the map is newer than every object, and the nine paths of the offline contract are all in it.
  3. `publish_site.py --no-render --apply` uploads objects first and the map last, prunes stale objects, and reads every
     object back.

`--check` stops after step 2. `--live` also asks `https://d8.ie` for the nine paths and prints the statuses, which is the
lanes' online half.

    python website/scripts/deploy_edge.py --check
    python website/scripts/deploy_edge.py --apply --live
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import subprocess
import sys
import urllib.request
from pathlib import Path

SITE = Path(__file__).resolve().parents[1]
ROOT = SITE.parent
CAPTURE = SITE / "tmp" / "site_capture"
BINARY = SITE / "target" / "debug" / "decay-web.exe"

# The game the site lists, asked for by name because a game page is the origin's: it renders the visitor's session.
GAME_PROBE = "/games/1/natural-disaster-survival"

NINE_PATHS = [
    "/",
    "/home/",
    "/market/",
    "/games/",
    "/about/",
    "/help/",
    "/privacy/",
    "/terms/",
]

failures = 0


def agree(condition: bool, sentence: str) -> None:
    global failures
    if condition:
        print(f"ok   {sentence}")
    else:
        failures += 1
        print(f"FAIL {sentence}")


def load_env(*paths: Path) -> None:
    """Load `KEY=value` and `export KEY=value` rows without a shell, without overriding the caller's environment."""
    for path in paths:
        if not path.is_file():
            continue
        for line in path.read_text(encoding="utf-8").splitlines():
            line = line.strip()
            if not line or line.startswith("#"):
                continue
            if line.startswith("export "):
                line = line[len("export ") :]
            if "=" not in line:
                continue
            name, value = line.split("=", 1)
            name = name.strip()
            value = value.strip().strip('"').strip("'")
            os.environ.setdefault(name, value)


def render() -> bool:
    if not BINARY.is_file():
        print(f"FAIL {BINARY.relative_to(ROOT)} is missing; run: cd website && cargo build -p decay-web --bin decay-web")
        return False
    command = [
        str(BINARY),
        "--config",
        str(ROOT / "data" / "config" / "production.toml"),
        "render",
        "--site",
        "--out",
        str(CAPTURE),
    ]
    completed = subprocess.run(command, cwd=SITE, capture_output=True, text=True, encoding="utf-8")
    if completed.returncode != 0:
        print(completed.stdout)
        print(completed.stderr, file=sys.stderr)
        print(f"FAIL render exited {completed.returncode}")
        return False
    print(f"ok   render · {completed.stdout.strip().splitlines()[-1]}")
    return True


def check_capture() -> bool:
    manifest_path = CAPTURE / "site" / "manifest.json"
    if not manifest_path.is_file():
        print("FAIL the capture has no map")
        return False
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    entries = list(manifest["pages"]) + [manifest["fallback"]]
    paths = {entry["path"] for entry in manifest["pages"]}
    missing = [path for path in NINE_PATHS if path not in paths]
    agree(not missing, f"the map names the nine public paths (missing: {', '.join(missing) or 'none'})")
    # A game's page reads a session, so a captured one is a page that signs the player out of their own game. The
    # capture must not hold one; the edge proxies `/games/...` to the origin, which does.
    game_pages = [path for path in paths if path.startswith("/games/") and path != "/games/"]
    agree(not game_pages, f"no game page is captured (found {len(game_pages)})")

    bad = []
    for entry in entries:
        path = CAPTURE / entry["object"]
        if not path.is_file():
            bad.append(f"{entry['object']} is absent")
            continue
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        if not entry["object"].endswith(f"{digest}.html"):
            bad.append(f"{entry['object']} does not hash to its name")
    agree(not bad, "every object exists and is named by its sha256" + (f": {bad[0]}" if bad else ""))

    objects = [path for path in (CAPTURE / "site").rglob("*") if path.is_file() and path.name != "manifest.json"]
    newest = max((path.stat().st_mtime_ns for path in objects), default=0)
    agree(manifest_path.stat().st_mtime_ns >= newest, "the map is newer than every object it names")
    print(f"map v{manifest['version']} · {len(manifest['pages'])} pages · {len(entries)} objects + fallback")
    return not missing and not bad


def publish() -> bool:
    completed = subprocess.run(
        [sys.executable, str(SITE / "scripts" / "publish_site.py"), "--no-render", "--dir", str(CAPTURE), "--apply"],
        cwd=SITE,
        capture_output=True,
        text=True,
        encoding="utf-8",
    )
    print(completed.stdout.strip())
    if completed.returncode != 0:
        print(completed.stderr, file=sys.stderr)
        return False
    return True


def live() -> bool:
    """The nine paths, the one game page the site lists (answered by the origin), and a made-up one."""
    paths = list(NINE_PATHS)
    # Not from the map: the whole point is that this path is the origin's. A 404 here means the edge is still trying to
    # answer it from a snapshot that no longer exists, which is the failure this lane exists to catch.
    paths.insert(4, GAME_PROBE)
    statuses = {}
    for path in paths + ["/login", "/this-path-does-exist/"]:
        statuses[path] = status_of(f"https://d8.ie{path}")
    for path in paths:
        agree(statuses[path] == 200, f"https://d8.ie{path} · {statuses[path]}")
    agree(statuses["/this-path-does-exist/"] == 404, f"a made-up path · {statuses['/this-path-does-exist/']}")
    print(f"live: {sum(1 for path in paths if statuses[path] == 200)}/{len(paths)} public paths at 200")
    return all(statuses[path] == 200 for path in paths)


def status_of(url: str) -> int | str:
    request = urllib.request.Request(
        url,
        headers={"user-agent": "Mozilla/5.0 (decay deploy edge)"},
        method="GET",
    )
    try:
        with urllib.request.urlopen(request, timeout=15) as response:
            return response.status
    except urllib.error.HTTPError as error:
        return error.code
    except Exception as error:  # noqa: BLE001 - the status is the answer, and a failure to ask is `error`
        return f"error ({error})"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--apply", action="store_true", help="upload the capture instead of checking it")
    parser.add_argument("--check", action="store_true", help="render and check, upload nothing (the default)")
    parser.add_argument("--live", action="store_true", help="ask https://d8.ie for the nine paths afterwards")
    arguments = parser.parse_args()

    load_env(ROOT / "data" / "env" / "decay.env", SITE / ".env.cloudflare")
    if not render():
        print("edge: FAIL")
        return 1
    if not check_capture():
        print("edge: FAIL")
        return 1
    if arguments.apply:
        if not publish():
            print("edge: FAIL")
            return 1
    if arguments.live and not live():
        print("edge: FAIL")
        return 1
    if failures:
        print(f"edge: FAIL ({failures} disagreement(s))")
        return 1
    print("edge: PASS")
    return 0


if __name__ == "__main__":
    sys.exit(main())
