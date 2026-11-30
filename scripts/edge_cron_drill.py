#!/usr/bin/env python3
"""I8's deployed half: the monitor that writes the status object exists on the account and fires without a person.

`status_cron.log` measures the Worker's own code (the thresholds, the object, `/status.json`, `/run`). This drill measures
the **account**: whether `decay-watch` carries its trigger, whether the object `https://d8.ie/status.json` serves was
written by that trigger rather than by this drill, and whether the page names the three facts the plan asks for.

The ordering is what makes it a measurement rather than a self-fulfilling one:

1. Read `/status.json` **before** doing anything. Its `checked_at` is stamped by whoever wrote it last.
2. Ask the account for the triggers: the monitor's quarter hour, and the router's absence of one (the router used to fold
   a second five-minute probe into `status/edge.json`, which the zone routed around - one monitor now).
3. Require the pre-existing object to be younger than one cron period plus slack: a trigger that never fired would leave
   the object from an earlier manual run, and the age fails the drill.
4. Only then `POST /run` with the `RUN_KEY` from `data/env/watch.env` and require a newer `checked_at`, so the forced path
   is measured too (it is what proves the probe's inputs, not the trigger).

The API token is read from the environment, or from `website/.env.cloudflare` when the environment has none - the file
`decay-provision derive` writes. Values are never printed.

Usage:
  python website/scripts/edge_cron_drill.py                  # the deployed contract
  python website/scripts/edge_cron_drill.py --max-age 1100   # how old the cron's own write may be
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import pathlib
import sys
import urllib.error
import urllib.request

SITE = pathlib.Path(__file__).resolve().parents[1]
ROOT = SITE.parent
ENV_FILE = SITE / ".env.cloudflare"
WATCH_ENV = ROOT / "data" / "env" / "watch.env"
STATUS_JSON = "https://d8.ie/status.json"
STATUS_PAGE = "https://d8.ie/status"
RUN_URL = "https://d8.ie/run"
# Cloudflare refuses a request with no browser-ish user agent (403, not 401: the edge answers before the Worker sees it).
USER_AGENT = "Mozilla/5.0 (compatible; decay-edge-drill/1)"

disagreements = 0


def agree(condition: bool, sentence: str) -> None:
    global disagreements
    if condition:
        print(f"ok   {sentence}")
    else:
        disagreements += 1
        print(f"FAIL {sentence}")


def parse_env(path: pathlib.Path) -> dict[str, str]:
    """`KEY=value` lines, comments and blanks skipped. The shell scripts source the same file."""
    values: dict[str, str] = {}
    if not path.is_file():
        return values
    for line in path.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        key, _, value = line.partition("=")
        key = key.strip()
        if key.startswith("export "):
            key = key[len("export ") :].strip()
        values[key] = value.strip().strip('"').strip("'")
    return values


def get(url: str, token: str | None = None, timeout: float = 25.0, headers: dict | None = None) -> tuple[int, bytes, dict]:
    request = urllib.request.Request(url, headers={"user-agent": USER_AGENT, "accept": "application/json"})
    if token:
        request.add_header("authorization", f"Bearer {token}")
    for key, value in (headers or {}).items():
        request.add_header(key, value)
    try:
        with urllib.request.urlopen(request, timeout=timeout) as response:
            return response.status, response.read(), dict(response.headers)
    except urllib.error.HTTPError as error:
        return error.code, error.read(), dict(error.headers or {})


def header(headers: dict, name: str) -> str:
    """urllib preserves the server's casing, so a lookup is a case-fold, not a dictionary hit."""
    lowered = name.lower()
    for key, value in headers.items():
        if key.lower() == lowered:
            return value
    return ""


def as_json(body: bytes):
    try:
        return json.loads(body or b"null")
    except json.JSONDecodeError:
        return None


def age_seconds(stamp) -> float | None:
    if not isinstance(stamp, str):
        return None
    try:
        parsed = dt.datetime.fromisoformat(stamp.replace("Z", "+00:00"))
    except ValueError:
        return None
    now = dt.datetime.now(dt.timezone.utc)
    return max(0.0, (now - parsed).total_seconds())


def schedules(token: str, account: str, script: str) -> list[str] | None:
    url = f"https://api.cloudflare.com/client/v4/accounts/{account}/workers/scripts/{script}/schedules"
    status, body, _ = get(url, token)
    parsed = as_json(body)
    if status != 200 or not isinstance(parsed, dict):
        return None
    result = parsed.get("result") or {}
    return [entry.get("cron") for entry in result.get("schedules") or []]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--status-json", default=STATUS_JSON)
    parser.add_argument("--status-page", default=STATUS_PAGE)
    parser.add_argument("--run-url", default=RUN_URL)
    parser.add_argument(
        "--max-age",
        type=float,
        default=660.0,
        help="seconds the cron's own write may be old (five-minute period plus slack),"
    )
    args = parser.parse_args()

    # 1. The object before this drill touches anything.
    status, body, headers = get(args.status_json)
    agree(status == 200, f"{args.status_json} answers 200 (got {status})")
    agree(
        header(headers, "content-type").startswith("application/json"),
        "the status object is served as JSON",
    )
    agree(
        header(headers, "cache-control").startswith("no-store"),
        "the status object is not cached (a stale status is a false one)",
    )
    before = as_json(body)
    previous_checked = None
    if isinstance(before, dict):
        agree(before.get("version") == 1, "the object carries version 1")
        origin = before.get("origin") or {}
        database = before.get("database") or {}
        agree(origin.get("state") in {"up", "down", "unknown"}, f"it names the origin's state ({origin.get('state')!r})")
        agree(
            database.get("state") in {"up", "down", "unknown"},
            f"it names the database's state ({database.get('state')!r})",
        )
        backup = before.get("backup") or {}
        agree("age_hours" in backup, "it names the newest backup's age")
        previous_checked = before.get("checked_at")
        agree(age_seconds(previous_checked) is not None, "its check time parses")
    else:
        agree(False, "the status object parses as a JSON object")

    # 2. The account's own record of the triggers.
    values = parse_env(ENV_FILE)
    token = (values.get("CLOUDFLARE_API_TOKEN") or "").strip()
    account = (values.get("CLOUDFLARE_ACCOUNT_ID") or "").strip()
    if not token or not account:
        agree(False, "a CLOUDFLARE_API_TOKEN and CLOUDFLARE_ACCOUNT_ID are available (.env.cloudflare)")
        print("edge cron drill: STOP (no credential)")
        return 1
    watch = schedules(token, account, "decay-watch")
    router = schedules(token, account, "decay-router")
    agree(watch == ["*/5 * * * *"], f"decay-watch is triggered every five minutes ({watch})")
    agree(router == [], f"decay-router carries no trigger, so there is one status writer ({router})")

    # 3. The object was written by that trigger, not by this drill: it predates the forced run below.
    previous_age = age_seconds(previous_checked)
    if previous_age is not None:
        agree(
            previous_age <= args.max_age,
            f"the object is {previous_age:.0f} s old, younger than one {args.max_age:.0f} s period",
        )

    # 4. The forced check, which proves the probe's inputs rather than the trigger.
    run_key = (parse_env(WATCH_ENV).get("RUN_KEY") or "").strip()
    agree(bool(run_key), "data/env/watch.env names the run key")
    if not run_key:
        print("edge cron drill: STOP (no run key)")
        return 1
    run_status, run_body, _ = get(args.run_url, headers={"x-decay-run": run_key})
    agree(run_status == 200, f"{args.run_url} with the run key answers 200 (got {run_status})")
    forced = as_json(run_body)
    if isinstance(forced, dict):
        agree(age_seconds(forced.get("checked_at")) is not None, "the forced check answers a stamped object")
        agree(
            previous_checked is None or (forced.get("checked_at") or "") >= previous_checked,
            "the forced check advances the object's check time",
        )
        agree(
            (forced.get("origin") or {}).get("state") in {"up", "down", "unknown"},
            f"the forced check records the origin ({(forced.get('origin') or {}).get('state')!r})",
        )
        agree(
            (forced.get("database") or {}).get("state") in {"up", "down", "unknown"},
            f"and its database ({(forced.get('database') or {}).get('state')!r})",
        )
    else:
        agree(False, "the forced check answers JSON")

    # 5. The page a person reads is the same record.
    page_status, page_body, page_headers = get(args.status_page)
    page = page_body.decode("utf-8", "replace")
    agree(page_status == 200, f"{args.status_page} answers 200 (got {page_status})")
    agree("text/html" in header(page_headers, "content-type"), "the status page is HTML")
    agree("<dt>Origin</dt>" in page, "the page names the origin")
    agree("<dt>Database</dt>" in page, "the page names the database")
    agree("<dt>Newest backup</dt>" in page, "the page names the newest backup")
    agree("five-minute cadence" in page, "the page states the cadence it is written at")

    if disagreements:
        print(f"edge cron drill: FAIL ({disagreements} disagreement(s))")
        return 1
    print("edge cron drill: PASS (0 disagreement(s))")
    return 0


if __name__ == "__main__":
    sys.exit(main())
