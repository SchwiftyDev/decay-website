#!/usr/bin/env python3
"""I6's offline contract, against the deployed edge: the origin stopped, the site still served.

The promise (`R-DEGRADE`, D47) is checked in one run:

  * the nine public paths answer 200 from R2 while the origin service is stopped: `/`, `/home`, `/market`, `/games`,
    one game page, `/about`, `/help`, `/privacy`, `/terms`;
  * a made-up path answers the fallback shell with 404;
  * `/login` answers 503 with `Retry-After` (never Cloudflare's error page, never a stale signed-in page);
  * `/v1/me` answers 503 JSON;
  * when the origin is started again, `/login` answers 200.

The drill stops and starts the SCM service itself and restores it in a `finally`, so a failed probe does not leave the
site without its origin.

    python website/scripts/edge_offline_drill.py
"""

from __future__ import annotations

import subprocess
import sys
import time
import urllib.error
import urllib.request

BASE = "https://d8.ie"
ORIGIN_PROBE = "https://origin.d8.ie/healthz"
SERVICE = "decayorigin"
HEADERS = {"user-agent": "Mozilla/5.0 (decay offline drill)"}

PUBLIC = [
    "/",
    "/home/",
    "/market/",
    "/games/",
    "/games/1/natural-disaster-survival/",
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


def fetch(path: str, method: str = "GET") -> tuple[int | str, dict[str, str], bytes]:
    request = urllib.request.Request(f"{BASE}{path}", headers=HEADERS, method=method)
    try:
        with urllib.request.urlopen(request, timeout=20) as response:
            return response.status, lower_headers(response.headers), response.read()
    except urllib.error.HTTPError as error:
        return error.code, lower_headers(error.headers), error.read()
    except Exception as error:  # noqa: BLE001 - the failure is the answer
        return f"error ({error})", {}, b""


def lower_headers(headers) -> dict[str, str]:
    """Header names are case-insensitive; the drill compares them that way."""
    return {name.lower(): value for name, value in headers.items()}


def service_state() -> str:
    completed = subprocess.run(["sc", "query", SERVICE], capture_output=True, text=True, encoding="utf-8")
    text = completed.stdout.upper()
    for state in ("STOPPED", "RUNNING", "START_PENDING", "STOP_PENDING"):
        if state in text:
            return state
    return completed.stdout.strip()[:80] or "UNKNOWN"


def service(verb: str) -> None:
    subprocess.run(["sc", verb, SERVICE], capture_output=True, text=True, encoding="utf-8")


def wait_for(predicate, seconds: float, label: str) -> bool:
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if predicate():
            return True
        time.sleep(2)
    print(f"note {label} did not happen within {int(seconds)}s")
    return False


def origin_down() -> bool:
    status, _, _ = fetch(ORIGIN_PROBE.replace(BASE, ""))
    return status != 200 if isinstance(status, int) else True


def probe_offline() -> None:
    for path in PUBLIC:
        status, headers, body = fetch(path)
        agree(status == 200, f"{path} · {status}")
        if status == 200:
            agree(b"<html" in body.lower(), f"{path} served a page, not an empty body")
    status, headers, body = fetch("/no-such-page-here/")
    agree(status == 404, f"a made-up path · {status}")
    agree(b"<html" in body.lower(), "the made-up path served the fallback shell")
    status, headers, _ = fetch("/login")
    agree(status == 503, f"/login · {status}")
    agree(
        headers.get("retry-after") is not None,
        f"/login carries Retry-After · {headers.get('retry-after')}",
    )
    status, headers, body = fetch("/v1/me")
    agree(status == 503, f"/v1/me · {status}")
    agree("json" in headers.get("content-type", ""), f"/v1/me is JSON · {headers.get('content-type')}")
    if b"<html" in body.lower() and b"cloudflare" in body.lower():
        agree(False, "/v1/me served Cloudflare's error page")


def main() -> int:
    if "--skip-service" not in sys.argv:
        print(f"stopping {SERVICE}")
        service("stop")
        wait_for(lambda: service_state() == "STOPPED", 90, "the origin service stopping")
        wait_for(origin_down, 180, "the origin probe failing")
        print(f"origin state: {service_state()}")
    try:
        probe_offline()
        status, _, _ = fetch("/login")
        agree(status == 503, f"the origin is still down when the probes end · /login {status}")
    finally:
        if "--skip-service" not in sys.argv:
            print(f"starting {SERVICE}")
            service("start")
            wait_for(lambda: service_state() == "RUNNING", 90, "the origin service starting")
            recovered = wait_for(
                lambda: isinstance(fetch("/login")[0], int) and fetch("/login")[0] == 200,
                300,
                "/login answering 200 again",
            )
            agree(recovered, "the origin came back and /login answers 200")

    if failures:
        print(f"offline: FAIL ({failures} disagreement(s))")
        return 1
    print("offline: PASS (0 disagreement(s))")
    return 0


if __name__ == "__main__":
    sys.exit(main())
