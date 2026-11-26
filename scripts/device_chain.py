#!/usr/bin/env python3
"""Mint a real editor device chain through the product's own flow.

The `/v1/editor/*` surfaces were recorded as "static: needs a real device chain", which is honest
but not evidence. This walks the flow the editor walks, over HTTP, with nothing but a fixture
session:

1. `POST /v1/editor/device` starts an authorization and returns a device code and an eight
   character user code.
2. `GET /auth/device?user_code=...` renders the approval form for a signed-in browser; the CSRF
   token comes out of that page, not out of thin air.
3. `POST /auth/device` approves the code with the session and that token.
4. `POST /v1/editor/device/token` exchanges the device code once for a refresh chain.

It prints one JSON object: the codes it used and the refresh token the chain holds. Nothing else
goes to stdout, so a caller can pipe it. The token is a live credential for a fixture account, so
it is printed to the caller and never written to `docs/`.

    python scripts/device_chain.py --url postgres://.../decay_fixture_states \
        --base http://127.0.0.1:8099 --host d8.ie --state one
"""

from __future__ import annotations

import argparse
import http.cookies
import json
import re
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent


def seed(url: str, state: str) -> str:
    result = subprocess.run([sys.executable, str(HERE / "seed_fixture.py"), "--url", url, "--state", state],
                            capture_output=True, text=True, encoding="utf-8", errors="replace")
    if result.returncode != 0:
        raise SystemExit(f"seed failed: {(result.stderr or result.stdout).strip()[:300]}")
    return json.loads(result.stdout.strip().splitlines()[-1])["cookie"]


def request(base: str, host: str | None, path: str, *, method: str = "GET", body: bytes | None = None,
            headers: dict[str, str] | None = None) -> tuple[int, dict[str, str], bytes]:
    merged = {"User-Agent": "decay-device-chain/1"}
    if host:
        merged["Host"] = host
    merged.update(headers or {})
    if body is not None:
        merged.setdefault("Content-Type", "application/json")
    call = urllib.request.Request(base.rstrip("/") + path, data=body, headers=merged, method=method)
    try:
        with urllib.request.urlopen(call, timeout=30) as response:
            return response.status, dict(response.headers.items()), response.read()
    except urllib.error.HTTPError as error:
        return error.code, dict(error.headers.items()) if error.headers else {}, error.read()


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--url", required=True)
    parser.add_argument("--base", default="http://127.0.0.1:8099")
    parser.add_argument("--host", default="d8.ie")
    parser.add_argument("--state", default="one")
    parser.add_argument("--cookie", default=None, help="use an existing session instead of seeding")
    parser.add_argument("--no-poll", action="store_true",
                        help="approve and stop: print the device code, so the token exchange can be captured as pending/approved")
    args = parser.parse_args()

    cookie = args.cookie or seed(args.url, args.state)

    status, _, raw = request(args.base, args.host, "/v1/editor/device", method="POST",
                             body=json.dumps({"name": "surface-drill", "platform": "windows"}).encode())
    if status != 200:
        raise SystemExit(f"start answered {status}: {raw[:200]!r}")
    started = json.loads(raw)
    device_code, user_code = started["device_code"], started["user_code"]

    # The approval page is the only issuer of the CSRF token, and it also sets the double-submit
    # cookie the form relies on. Both come back from this one request.
    jar = f"__Host-decay_session={cookie}"
    status, headers, page = request(args.base, args.host, f"/auth/device?user_code={user_code}",
                                    headers={"Cookie": jar})
    if status != 200:
        raise SystemExit(f"approval page answered {status}: {page[:200]!r}")
    match = re.search(rb'name="csrf_token" value="([^"]+)"', page)
    if not match:
        raise SystemExit("approval page carried no csrf token")
    csrf = match.group(1).decode()
    parsed = http.cookies.SimpleCookie()
    parsed.load(headers.get("Set-Cookie", ""))
    for name, morsel in parsed.items():
        jar += f"; {name}={morsel.value}"

    form = urllib.parse.urlencode({"csrf_token": csrf, "user_code": user_code}).encode()
    status, _, approved = request(args.base, args.host, "/auth/device", method="POST", body=form,
                                  headers={"Cookie": jar,
                                           "Content-Type": "application/x-www-form-urlencoded"})
    if status != 200:
        raise SystemExit(f"approval answered {status}: {approved[:200]!r}")

    if args.no_poll:
        print(json.dumps({"device_code": device_code, "user_code": user_code, "account": None, "handle": None}))
        return 0

    status, _, raw = request(args.base, args.host, "/v1/editor/device/token", method="POST",
                             body=json.dumps({"device_code": device_code}).encode())
    if status != 200:
        raise SystemExit(f"token answered {status}: {raw[:200]!r}")
    chain = json.loads(raw)

    # The session that approved the chain is part of the answer: a launch code minted from a different
    # account is refused by name at `/v1/play/exchange` (403 mismatch), which is correct behaviour and
    # would quietly look like a broken capture to anyone who did not know the two must match.
    print(json.dumps({
        "device_code": device_code,
        "user_code": user_code,
        "refresh_token": chain["refresh_token"],
        "chain": chain["chain"],
        "account": chain["account"],
        "handle": chain.get("handle"),
        "cookie": cookie,
    }))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
