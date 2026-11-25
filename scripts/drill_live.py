"""Walk the live signed-in journey and report every step that fails.

Signup is Discord-only, so this drill does not create the account: `scripts/provision_drill.py` writes the rows the
Discord callback writes, and the first thing the drill meets is the product's own gate - a half-made account can only
reach `/welcome` until it has a display name and a birth date. From there it is the product's surface, driven the way
a browser drives it: the editor, the wardrobe, the record API, the profile, settings and erasure.

    python scripts/drill_live.py            # create, walk and erase a throwaway account
    python scripts/drill_live.py --keep     # leave it, and print the handle and cookie
"""

import json
import os
import re
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request

BASE = "https://d8.ie"
UA = (
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 "
    "(KHTML, like Gecko) Chrome/124.0 Safari/537.36"
)
BODY_A = "a490f43d-da33-5de0-b034-77db16c78a71@1"
TEE = "706a3366-26a6-58ac-9dd7-b823c28b5a15@1"
BEANIE = "1ae51ad4-7c0b-59ba-be2e-3b2f9ced740f@1"


def provision():
    result = subprocess.run(
        [sys.executable, "scripts/provision_drill.py"],
        capture_output=True,
        text=True,
        check=True,
    )
    return json.loads(result.stdout)


def main():
    if os.environ.get("DRILL_COOKIE"):
        handle = os.environ["DRILL_HANDLE"]
        cookie = os.environ["DRILL_COOKIE"]
    else:
        made = provision()
        handle, cookie = made["handle"], made["cookie"]

    steps = []

    def request(path, form=None):
        data = urllib.parse.urlencode(form).encode() if form is not None else None
        req = urllib.request.Request(BASE + path, data=data, headers={"User-Agent": UA})
        req.add_header("Cookie", f"__Host-decay_session={cookie}")
        if data is not None:
            req.add_header("Content-Type", "application/x-www-form-urlencoded")
        try:
            with urllib.request.urlopen(req, timeout=30) as response:
                return response.status, response.geturl(), response.read().decode("utf-8", "replace")
        except urllib.error.HTTPError as error:
            return error.code, BASE + path, error.read().decode("utf-8", "replace")

    def step(name, ok, detail=""):
        steps.append((name, ok))
        print(f"  {'ok  ' if ok else 'FAIL'} {name}{(' - ' + detail) if detail else ''}")

    def csrf(html):
        found = re.search(r'name="csrf_token" value="([^"]+)"', html)
        return found.group(1) if found else None

    status, url, page = request("/home")
    step("home is reachable", status == 200, f"{status} {url}")

    status, url, page = request("/welcome")
    if status == 200:
        token = csrf(page)
        status, url, page = request(
            "/welcome",
            {
                "csrf_token": token or "",
                "handle": handle,
                "display_name": "Drill Account",
                "birth_month": "1",
                "birth_day": "1",
                "birth_year": "1990",
            },
        )
        step("profile step completes and stops gating", status == 200 and "/welcome" not in url, f"{status} {url}")

    status, url, page = request("/character")
    token = csrf(page)
    step("character page", status == 200 and token is not None, f"{status} {url}")
    step("wardrobe slot rendered", 'name="slot.shirt"' in page)
    step("shipped garment offered", "Plain Tee" in page)

    status, url, page = request(
        "/character",
        {
            "csrf_token": token or "",
            "expected_revision": "0",
            "body": BODY_A,
            "fit.height": "1020",
            "fit.torso": "980",
            "tint.skin": "#e0b090",
            "slot.shirt": TEE,
            "slot.hat": BEANIE,
            "adjust.hat": "0,10,0,0,30,0,1050",
        },
    )
    step("save the look", status == 200 and "Saved" in page, f"{status} {url}")

    status, url, page = request("/character")
    step(
        "the look is worn on reload",
        status == 200 and "1020" in page and f'value="{TEE}" selected' in page,
        f"{status}",
    )
    step(
        "the preview is told which pieces to draw",
        "models/wardrobe/tee_a.glb" in page and "models/wardrobe/beanie_a.glb" in page,
    )
    step(
        "a worn piece can be put on one side",
        status == 200 and 'name="side.hat"' in page,
    )

    status, url, body = request("/v1/character")
    try:
        look = json.loads(body).get("look") if status == 200 else None
    except json.JSONDecodeError:
        look = None
    slots = (look or {}).get("slots", {})
    shirt = slots.get("shirt", [])
    step(
        "the record carries the garment",
        bool(shirt) and shirt[0]["asset"] == TEE.split("@")[0],
        f"{status} slots={sorted(slots)}",
    )
    hat = slots.get("hat", [])
    adjust = (hat[0].get("adjust") if hat else None) or {}
    step(
        "the record carries the adjustment",
        adjust.get("t_mm") == [0, 10, 0]
        and adjust.get("r_mdeg") == [0, 30, 0]
        and adjust.get("s_permille") == 1050,
        f"{adjust}",
    )

    status, url, page = request("/character")
    token = csrf(page)
    # A second save that really changes the bytes: the history only keeps looks, so a save of what is already worn would
    # leave nothing to go back to.
    status, url, page = request(
        "/character",
        {
            "csrf_token": token or "",
            "expected_revision": "",
            "body": BODY_A,
            "fit.height": "1020",
            "fit.torso": "980",
            "tint.skin": "#e0b090",
            "slot.shirt": TEE,
            "slot.hat": "",
        },
    )
    step("a second look is saved", status == 200 and "Saved" in page, f"{status}")

    status, url, page = request("/character")
    token = csrf(page)
    previous = re.search(r'action="/character/revisions/(\d+)/restore"', page)
    step("an earlier look offers a restore", previous is not None)
    if previous:
        status, url, page = request(
            f"/character/revisions/{previous.group(1)}/restore",
            {"csrf_token": token or "", "expected_revision": ""},
        )
        step(
            "an earlier look is restored",
            status == 200
            and "Saved" in page
            and f'value="{BEANIE}" selected' in page,
            f"{status}",
        )

    token = csrf(page) or token
    status, url, page = request(
        "/character/presets", {"csrf_token": token or "", "name": "Drill Look"}
    )
    step("a look is named", status == 200 and "Drill Look" in page, f"{status}")
    found = re.search(r'action="/character/presets/([0-9a-f-]+)/apply"', page)
    step("the named look offers a way to wear it", found is not None)
    if found:
        preset = found.group(1)
        token = csrf(page) or token
        status, url, page = request(
            f"/character/presets/{preset}/apply",
            {"csrf_token": token or "", "expected_revision": ""},
        )
        step("the named look is worn", status == 200 and "Saved" in page, f"{status}")
        token = csrf(page) or token
        status, url, page = request(
            f"/character/presets/{preset}/delete",
            {"csrf_token": token or "", "expected_revision": ""},
        )
        step("the named look is deleted", status == 200 and "Drill Look" not in page, f"{status}")

    tee = TEE.split("@")[0]
    status, url, page = request(f"/catalog/{tee}")
    token = csrf(page)
    step(
        "the catalogue offers to wear a shipped garment",
        status == 200 and f'action="/catalog/{tee}/wear"' in page,
        f"{status}",
    )
    step(
        "the catalogue page draws the garment it describes",
        status == 200 and "models/wardrobe/tee_a.glb" in page and 'class="asset__preview"' in page,
    )
    step(
        "the drawn look offers a poster",
        status == 200 and 'data-poster hidden' in page,
    )
    status, url, page = request(f"/catalog/{tee}/wear", {"csrf_token": token or ""})
    step(
        "wearing from the catalogue saves the look",
        status == 200 and "Saved" in page and f'value="{TEE}" selected' in page,
        f"{status} {url}",
    )

    status, url, page = request(f"/catalog/{tee}")
    step(
        "the catalogue knows the piece is worn",
        status == 200 and "You are wearing this in Shirt." in page,
        f"{status}",
    )

    status, url, page = request("/users/me")
    step("profile resolves", status == 200 and handle in page, f"{status} {url}")
    step(
        "the profile draws the worn garments",
        "models/wardrobe/tee_a.glb" in page,
    )

    status, url, page = request("/catalog")
    step("catalog renders", status == 200, f"{status}")

    status, url, page = request("/friends")
    step("friends page", status == 200, f"{status}")

    status, url, page = request("/settings")
    token = csrf(page) or token
    step("settings page", status == 200, f"{status}")

    if "--keep" not in sys.argv:
        # The danger zone asks for the word, not the handle: `confirm` must read "delete".
        status, url, page = request("/settings/delete", {"csrf_token": token or "", "confirm": "delete"})
        step("account erased", status == 200 and "drill" not in url, f"{status}")
        status, url, page = request("/users/me")
        step("erased account is signed out", status == 200 and "Sign in" in page, f"{status}")
    else:
        print(f"  kept: handle={handle} cookie={cookie}")

    failed = [name for name, ok in steps if not ok]
    print(f"{len(steps) - len(failed)}/{len(steps)} steps passed")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
