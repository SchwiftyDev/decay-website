#!/usr/bin/env python3
"""F15 row 11's register: every surface, its six states, and what is actually captured.

Row 11 asks that each surface is captured in its six states — empty, one item, full,
error, refused, unauthorised — and that the capture is compared rather than eyeballed.

The honest position today is that most of those states cannot be produced: 71 of the 81
surfaces carry `pending:F12` fixtures, so there is no account, no catalogue row and no
refusal to drive them with. What this file does is make that position countable and
refusable rather than a sentence in a document:

  docs/gates/surface-states.tsv             one row per surface per state, with a status,
                                            the HTTP code, a hash and a reason
  docs/gates/captures/<slug>/<state>.html   the captured body, when one exists

A `captured` row is a claim, and the claim is checked three ways: the file must exist, its
sha256 must equal the row's, and its HTTP code must be one the state allows. The last rule
exists because the first real capture this lane took recorded a 404 "request refused: not
signed by the edge" page as the empty state of `/home` and reported a green row — a capture
of the refusal page is not a capture of the surface.

A `pending` or `static` row must carry a reason, and a status outside the three the
register defines is refused rather than treated as pending.

`--capture` is the only writer of a capture, and it refuses without a live origin: the
point of a capture is that it came from something that rendered. `--forget` is the way back,
for a capture that turned out to record the wrong thing.

The static documents are recorded as `static` with a reason: the built edge file *is* the
fixture, and data states do not apply to a page that has no data. That is a different
status from `pending`, on purpose — one is "nothing to vary", the other is "not built yet".

Usage:
  python scripts/surface_states.py --write
  python scripts/surface_states.py --check
  python scripts/surface_states.py --capture home empty --base https://d8.ie --host d8.ie
  python scripts/surface_states.py --forget home empty
"""

from __future__ import annotations

import argparse
import hashlib
import re
import time
from urllib.parse import urlsplit
import sys
import urllib.error
import urllib.request
from pathlib import Path

SITE = Path(__file__).resolve().parents[1]
ROUTES = SITE / "docs" / "gates" / "routes.tsv"
REGISTER = SITE / "docs" / "gates" / "surface-states.tsv"
CAPTURES = SITE / "docs" / "gates" / "captures"

STATES = ["empty", "one", "full", "error", "refused", "unauthorised"]
# `listener` is part of the identity, not decoration. The origin and the admin listener both
# serve `/healthz` and `/readyz` under the same surface name, so a register keyed by path and
# surface wrote 486 rows that read back as 474: twelve rows collapsed silently and the counts
# disagreed with the file. The listener is what makes the row unique.
COLUMNS = ["listener", "path", "surface", "family", "class", "state", "status", "http", "sha256", "reason"]

# What each state looks like when it is real. A refusal page can be a perfectly successful
# HTTP exchange, which is why the expected code depends on the state rather than on "2xx".
EXPECTED = {
    "empty": (200,),
    "one": (200,),
    "full": (200,),
    "error": (500, 502, 503),
    "refused": (403, 409),
    "unauthorised": (401, 403, 302, 303),
}

STATIC_ROOT = "deploy/cloudflare/edge"


# The one part of a rendered page that is not a function of its data: every form carries a
# fresh CSRF token, so two captures of the same account in the same state differ in exactly
# that value and nothing else (measured: 19,700 bytes both times, one differing attribute).
# Hashing the raw body would make every recapture a new hash and impossible to compare, and
# would write a live session token into `docs/` besides. The token is masked before the
# capture is written or hashed; everything else is stored as rendered.
CSRF_VALUE = re.compile(rb'(name="csrf_token" value=")[^"]*(")')
# The second: `/settings/export` stamps the moment it was generated, so two exports of identical
# data differed by one integer and the capture changed on every refresh. It is the export's own
# clock, not the account's data, and it is masked for the same reason the token is.
EXPORTED_AT = re.compile(rb'("(?:exported_at|expires_at|issued_at)": )\d+')
# Every document links its stylesheets by content hash, so a one-line CSS edit changed all 240
# captures at once and nothing in them was actually different. The hash identifies bytes that
# `check_pages.py` already pins; the capture is evidence of the document's structure.
ASSET_HASH = re.compile(rb'/static/[0-9a-f]{64}/')


def normalise(body: bytes) -> bytes:
    # `expires_at` is in the same family: a session has to expire in the future, so its expiry is a
    # function of when the fixture was seeded, not of the account. Masking it is what makes the
    # export capture stable across seeds; the account's own timestamps are fixed data and stay.
    body = EXPORTED_AT.sub(rb"\1<clock>", CSRF_VALUE.sub(rb"\1<csrf>\2", body))
    return ASSET_HASH.sub(b"/static/<hash>/", body)


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    """A 3xx is the answer, not a signpost.

    The unauthorised state *is* the redirect to `/login`, so following it recorded a login
    page's 200 as the surface's own page and reported a green row — the same mistake, one
    level up, as recording the edge's 404 refusal as `/home`'s empty state. Returning None
    here makes urllib raise `HTTPError` for the 3xx, which the caller already treats as a
    response with a code and a body.
    """

    def redirect_request(self, req, fp, code, msg, headers, newurl):  # noqa: ANN001 - urllib's signature
        return None


def slug(path: str) -> str:
    text = re.sub(r"[^a-z0-9]+", "_", path.strip("/").lower()).strip("_")
    return text or "root"


def capture_file_for(route: dict[str, str], state: str) -> Path:
    """Where a capture lives: one directory per path, plus the listener when two serve it.

    `/healthz` and `/readyz` are served by the origin *and* the admin listener under the same
    path, so keying the file by path alone gave 158 captured rows and 156 files: two rows
    pointed at the same file and the two counts could never agree. The listener is part of the
    row's identity, so it is part of the file's too — but only where it is needed, so the common
    case keeps the plain directory name.
    """
    name = slug(route["path"])
    listeners = {row.get("listener", "") for row in routes() if row["path"] == route["path"]}
    if len(listeners) > 1:
        name = f"{name}__{route.get('listener') or 'origin'}"
    return CAPTURES / name / f"{state}.html"


def routes() -> list[dict[str, str]]:
    lines = [line for line in ROUTES.read_text(encoding="utf-8").splitlines() if line.strip()]
    header = lines[0].split("\t")
    return [dict(zip(header, line.split("\t"))) for line in lines[1:]]


def existing() -> dict[tuple[str, str, str, str], dict[str, str]]:
    """Keyed by listener, path, surface and state.

    Two rounds of collapsing found this key. Keying on the path alone lost three paths that
    appear under two listener variants (486 rows read back as 468); keying on path and
    surface still lost twelve, because the origin and the admin listener serve the same
    `/healthz` and `/readyz` under the same surface name. Rows written before the listener
    column existed are resolved through the route manifest when exactly one listener serves
    that path and surface, so adding the column did not discard any capture.
    """
    if not REGISTER.is_file():
        return {}
    lines = [line for line in REGISTER.read_text(encoding="utf-8").splitlines() if line.strip()]
    header = lines[0].split("\t")
    listeners: dict[tuple[str, str], list[str]] = {}
    for route in routes():
        listeners.setdefault((route["path"], route.get("variant", "")), []).append(route.get("listener", ""))
    out: dict[tuple[str, str, str, str], dict[str, str]] = {}
    for line in lines[1:]:
        cells = line.split("\t")
        row = dict(zip(header, cells))
        listener = row.get("listener", "")
        if not listener:
            candidates = listeners.get((row.get("path", ""), row.get("surface", "")), [])
            listener = candidates[0] if len(candidates) == 1 else ""
        out[(listener, row.get("path", ""), row.get("surface", ""), row.get("state", ""))] = row
    return out


def status_for(route: dict[str, str]) -> tuple[str, str]:
    fixture = route.get("fixture", "")
    if fixture.startswith(STATIC_ROOT):
        return "static", "the built edge document is the fixture; a page with no data has no data states"
    if fixture.startswith("pending:"):
        return "pending", f"fixture pending ({fixture}); the state cannot be produced yet"
    return "pending", f"fixture {fixture} exists but no capture has been taken"


def write() -> int:
    known = existing()
    lines = ["\t".join(COLUMNS)]
    counts: dict[str, int] = {}
    for route in routes():
        for state in STATES:
            # Recomputed per state, not per route. Computing it once let the first
            # `captured` state propagate down the column, and a regenerated register
            # claimed 54 captures for 28 files: the claim was the previous state's.
            status, reason = status_for(route)
            row = known.get((route.get("listener", ""), route["path"], route.get("variant", ""), state))
            # A capture already taken wins over a regenerated guess: regenerating the
            # register must never erase evidence.
            if row is not None and row.get("status") == "captured" and row.get("sha256"):
                status, reason = "captured", row.get("reason", "")
            elif row is not None and row.get("status") == "by-design" and row.get("http"):
                status, reason = "by-design", row.get("reason", "")
            # A static claim recorded with `--static` carries a reason the manifest cannot hold:
            # `fixture` must name a path, and the audits refuse anything else. Preserving it here is
            # what lets the register say "this state cannot exist, and here is why" without erasing
            # it on the next `--write`.
            elif row is not None and row.get("status") == "static" and row.get("reason"):
                status, reason = "static", row.get("reason", "")
            counts[status] = counts.get(status, 0) + 1
            lines.append("\t".join([
                route.get("listener", ""), route["path"], route.get("variant", ""), route.get("family", ""),
                route.get("class", ""),
                state, status, row.get("http", "") if status in {"captured", "by-design"} else "",
                row.get("sha256", "") if status == "captured" else "", reason,
            ]))
    REGISTER.write_text("\n".join(lines) + "\n", encoding="utf-8")
    summary = ", ".join(f"{name} {count}" for name, count in sorted(counts.items()))
    print(f"surface_states: wrote {len(lines) - 1} row(s) for {len(routes())} surface(s) — {summary}")
    return 0


def check() -> int:
    known = existing()
    if not known:
        print("FAIL surface_states: docs/gates/surface-states.tsv is missing; run --write")
        return 1
    problems: list[str] = []
    for route in routes():
        for state in STATES:
            row = known.get((route.get("listener", ""), route["path"], route.get("variant", ""), state))
            if row is None:
                problems.append(f"{route['path']} has no {state!r} row")
                continue
            status = row.get("status", "")
            # A status outside the three the register defines is refused rather than treated
            # as "not captured yet": a typo in the column or a renamed value would otherwise
            # leave every row silently pending, which reads like progress.
            if status not in {"captured", "pending", "static", "by-design"}:
                problems.append(
                    f"{route['path']} {state} has status {status!r}, which is not captured, pending, static or by-design"
                )
                continue
            if status == "captured":
                capture_file = capture_file_for(route, state)
                if not capture_file.is_file():
                    problems.append(
                        f"{route['path']} claims a captured {state} with no file at {capture_file.relative_to(SITE)}"
                    )
                    continue
                digest = hashlib.sha256(capture_file.read_bytes()).hexdigest()
                if digest != row.get("sha256"):
                    problems.append(
                        f"{route['path']} {state} capture hash {digest[:12]} is not the recorded {row.get('sha256', '')[:12]}"
                    )
                code = row.get("http", "")
                # A recorded 3xx with a Location is an answer, not a failure: `/users/me` exists
                # only to move the viewer to their profile, so every state of it is a 308. It is
                # accepted here only when the Location was recorded with it, which separates a
                # deliberate redirect capture from a redirect followed by accident.
                redirect_capture = (
                    code.isdigit() and 300 <= int(code) < 400 and "-> " in row.get("reason", "")
                )
                # `/character` and `/discover/favourites` answer an anonymous visitor with a page that
                # offers sign-in, at 200, rather than a redirect or a 401. That page *is* the state, and
                # the reason written by `--anonymous-page` says so. The check still holds both ways: a
                # surface that later starts refusing (3xx/401) fails against the recorded 200, and a
                # 200 whose reason no longer says "anonymous page" fails too, so the exemption cannot
                # be borrowed by a capture that merely happened to answer 200.
                anonymous_capture = (
                    state == "unauthorised" and code == "200"
                    and "anonymous page" in row.get("reason", "")
                )
                # The same rule for an open surface: 200 is its answer, the row says so, and the
                # sentence is what carries the exemption.
                open_capture = (
                    state == "unauthorised" and code == "200"
                    and "open surface" in row.get("reason", "")
                )
                if not code.isdigit() or (
                    int(code) not in EXPECTED[state] and not redirect_capture and not anonymous_capture
                    and not open_capture
                ):
                    problems.append(
                        f"{route['path']} {state} is recorded at HTTP {code or '?'}, "
                        f"but this state answers {EXPECTED[state]}"
                    )
            elif status == "by-design":
                # `by-design` is a claim that this surface has no data state to produce: it is not a
                # page. The claim carries the HTTP code that was measured, and `--probe` re-measures
                # it, so implementing the surface fails this row instead of leaving a stale label.
                if not row.get("http", "").isdigit():
                    problems.append(
                        f"{route['path']} {state} is by-design with no measured HTTP code; a claim without a code is an excuse"
                    )
                if not row.get("reason"):
                    problems.append(f"{route['path']} {state} is by-design with no reason")
            elif not row.get("reason"):
                problems.append(f"{route['path']} {state} is {status or 'unstated'} with no reason")
            elif status == "static" and row.get("reason", "").startswith("fixture pending"):
                # A row that says "pending" while claiming `static` is the exact mismatch this file
                # exists to catch: the manifest changed and the register still describes the old state.
                problems.append(f"{route['path']} {state} is static but its reason still says pending")

    # One file per captured row, no exceptions. Two rows sharing a file (the two listeners that
    # serve `/healthz`) read as 158 captures for 156 files, a discrepancy that no per-row check can
    # see because each row's own file exists and hashes correctly.
    files = list(CAPTURES.rglob("*.html")) if CAPTURES.is_dir() else []
    captured_rows = sum(1 for row in known.values() if row.get("status") == "captured")
    if len(files) != captured_rows:
        problems.append(
            f"{len(files)} capture file(s) for {captured_rows} captured row(s): every row has one file and no file "
            "belongs to two rows"
        )

    captured = sum(1 for row in known.values() if row.get("status") == "captured")
    pending = sum(1 for row in known.values() if row.get("status") == "pending")
    static = sum(1 for row in known.values() if row.get("status") == "static")
    designed = sum(1 for row in known.values() if row.get("status") == "by-design")
    surfaces = len(routes())
    if problems:
        print(f"FAIL surface_states: {len(problems)} problem(s) across {surfaces} surface(s)")
        for problem in problems[:20]:
            print(f"  {problem}")
        return 1
    print(
        f"PASS surface_states: {surfaces} surface(s) x {len(STATES)} state(s) = {surfaces * len(STATES)} row(s); "
        f"{captured} captured, {static} static-by-nature, {designed} by-design, {pending} pending the F12 fixtures"
    )
    return 0


def rewrite(known: dict[tuple[str, str, str], dict[str, str]]) -> None:
    lines = ["\t".join(COLUMNS)]
    for route in routes():
        for state in STATES:
            row = known.get((route.get("listener", ""), route["path"], route.get("variant", ""), state))
            if row is None:
                continue
            lines.append("\t".join(row.get(column, "") for column in COLUMNS))
    REGISTER.write_text("\n".join(lines) + "\n", encoding="utf-8")


def capture(path: str, state: str, base: str, cookie: str | None, host: str | None = None,
            method: str = "GET", allow_redirect: bool = False, body_text: str = "",
            listener: str | None = None, request_path: str | None = None,
            json_body: bool = False, anonymous_page: bool = False, open_surface: bool = False,
            quiet: bool = False) -> int:
    if state not in STATES:
        print(f"FAIL surface_states: {state!r} is not one of {', '.join(STATES)}")
        return 2
    # A caller's shell may turn `/home` into a Windows path before this ever runs (Git Bash
    # rewrites a leading-slash argument), so both `home` and `/home` are accepted and the
    # script owns the slash. `--host` exists because the origin routes by Host and answers
    # 404 to a request that names the wrong one.
    path = "/" + path.strip().lstrip(".").lstrip("/")
    # A parameterised surface is registered as `/users/{id}` and requested as `/users/7`, so the
    # register keeps one row per surface while the request carries a real value. The substitution
    # is written into the row's reason, because a capture whose subject is invisible is a capture
    # nobody can repeat: `/users/7` and `/users/4412` may be different pages.
    send_path = "/" + request_path.strip().lstrip(".").lstrip("/") if request_path else path
    # A Git Bash argument starting with `/` is rewritten into a Windows path before this runs, and
    # `--request-path "/users/$num"` with an empty `$num` becomes `/E:/SystemJunctions/.../users/`.
    # That request 308s, so it captured a *redirect* and filed it under a surface whose states are
    # pages: a wrong-subject capture that passes every check. Refused, not recorded.
    if re.match(r"^[A-Za-z]:[\\/]", send_path) or "SystemJunctions" in send_path:
        print(
            f"FAIL surface_states: {send_path!r} is a local Windows path, not a request path — the shell "
            "rewrote the argument; export MSYS_NO_PATHCONV=1 and pass the concrete value"
        )
        return 2
    headers = {"User-Agent": "decay-surface-states/1"}
    if host:
        headers["Host"] = host
    # `--post` sends a POST carrying no CSRF token, which is how the refused state is
    # produced: the form action has to refuse before it touches a row, and that refusal is
    # the state. A POST that succeeded here would be a CSRF hole, not a capture.
    data = None
    if json_body:
        # The `/v1/*` surface is a JSON API: a form body is refused by the extractor with 415, which
        # is neither a refusal of credentials nor a page. `--json` sends `{}` (or `--body`) with the
        # content type the handlers declare, so the 401 that comes back is the authentication check
        # and not the extractor's.
        data = (body_text or "{}").encode()
        headers["Content-Type"] = "application/json"
    elif method == "POST":
        # A well-formed body matters: a malformed one is refused by the `Form` extractor with
        # 422 before the handler runs, so the CSRF check would never be reached and the capture
        # would record a validation refusal as a CSRF refusal.
        data = (body_text or "csrf_token=forged").encode()
        headers["Content-Type"] = "application/x-www-form-urlencoded"
    elif method in {"PUT", "PATCH", "DELETE"}:
        # `/v1/presence` is a signed shard batch; with no shard key configured it refuses before read
        # (503), and that refusal is the surface's error state in this lane.
        data = (body_text or "csrf_token=forged").encode()
        headers["Content-Type"] = "application/x-www-form-urlencoded"
    request = urllib.request.Request(base.rstrip("/") + send_path, data=data, headers=headers, method=method)
    if cookie:
        request.add_header("Cookie", f"__Host-decay_session={cookie}")
    opener = urllib.request.build_opener(_NoRedirect)
    location = ""
    try:
        with opener.open(request, timeout=30) as response:
            body = response.read()
            status = response.status
            location = response.headers.get("Location", "") or ""
    except urllib.error.HTTPError as error:
        body = error.read()
        status = error.code
        location = (error.headers.get("Location", "") if error.headers else "") or ""
    except OSError as problem:
        print(f"FAIL surface_states: {base} did not answer for {send_path}: {problem}")
        return 2

    # A canonical redirect is a real answer for a route that exists only to move the viewer:
    # `/users/me` is a 308 to the account's own profile. Recorded as the 3xx it is, with its
    # Location, rather than following the hop and filing another surface's page under this
    # route's name.
    redirect = 300 <= status < 400
    # A few surfaces answer an anonymous visitor with a *page* that offers sign-in rather than a
    # redirect or a 401: `/character` and `/discover/favourites` both render at 200. Their
    # unauthorised state is that page, and without this flag it could never be recorded, which is
    # how a real state becomes a permanently "pending" one. The flag is per-capture and the reason
    # it writes says so, so a 200 here cannot be mistaken for a page that needed a session.
    anonymous_ok = anonymous_page and state == "unauthorised" and status == 200
    # `--open` is the other half of the same problem: a surface with no authentication at all — an
    # asset, `/robots.txt`, the catalogue, the health endpoints — answers an anonymous request with
    # its normal 200. That is not a refusal to record and not a sign-in page either, so without a
    # flag its unauthorised row can only ever be "pending". The reason says which one it is, and
    # `--check` requires the sentence, so a 200 cannot drift into the exemption by accident.
    open_ok = open_surface and state == "unauthorised" and status == 200
    if status not in EXPECTED[state] and not (allow_redirect and redirect) and not anonymous_ok and not open_ok:
        if not quiet:
            print(
                f"FAIL surface_states: {send_path} ({path}) {state} answered HTTP {status}, but this state answers "
                f"{EXPECTED[state]}{' (or a 3xx with --allow-redirect)' if allow_redirect else ''}; "
                "nothing was recorded"
            )
        return 1

    body = normalise(body)
    digest = hashlib.sha256(body).hexdigest()
    matches = [
        route for route in routes()
        if route["path"] == path and (listener is None or route.get("listener") == listener)
    ]
    if len(matches) > 1:
        print(
            f"FAIL surface_states: {path} is served by {len(matches)} listeners "
            f"({', '.join(route.get('listener', '?') for route in matches)}); pass --listener to pick one"
        )
        return 2
    if not matches:
        # Every capture must belong to a route. An unmatched path used to be written anyway and then
        # silently dropped by the next `--write`, so three captures of `/discovery/section` (a path no
        # route serves; the route is `/discovery/{section}`) vanished without a word.
        print(f"FAIL surface_states: no route serves {path}" + (f" on the {listener} listener" if listener else ""))
        return 2
    route = matches[0] if matches else {}
    target = capture_file_for(route, state)
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_bytes(body)
    surface = route.get("variant", "")
    listener = route.get("listener", "")
    known = existing()
    row = known.get((listener, path, surface, state), {})
    known[(listener, path, surface, state)] = {
        "listener": listener, "path": path, "surface": row.get("surface", surface),
        "family": row.get("family", route.get("family", "")),
        "class": row.get("class", route.get("class", "")), "state": state, "status": "captured",
        "http": str(status),
        "sha256": digest,
        # The method is part of the evidence: a POST-only surface captured with GET answers 405, and
        # a refresh that replays the URL alone cannot know which one produced the document. Recording
        # it is what makes `--refresh-fixtures` able to replay these rows later.
        "reason": f"captured from {base}{send_path} at HTTP {status}"
        + (f" via {method}" if method != "GET" else "")
        + (" (anonymous page: offers sign-in instead of refusing)" if anonymous_ok else "")
        + (" (open surface: no authentication, so an anonymous request is the normal page)" if open_ok else "")
        + (f" (registered {path})" if send_path != path else "")
        + (f" -> {location}" if location else ""),
    }
    rewrite(known)
    print(f"surface_states: captured {path} {state} via {send_path} at HTTP {status} "
          f"({len(body)} bytes, {digest[:12]}, csrf masked)")
    return 0


def forget(path: str, state: str) -> int:
    path = "/" + path.strip().lstrip(".").lstrip("/")
    matches = [route for route in routes() if route["path"] == path]
    surface = matches[0].get("variant", "") if matches else ""
    listener = matches[0].get("listener", "") if matches else ""
    known = existing()
    key = (listener, path, surface, state)
    if key not in known:
        print(f"FAIL surface_states: {path} {state} is not in the register")
        return 2
    target = CAPTURES / slug(path) / f"{state}.html"
    if target.is_file():
        target.unlink()
    known[key].update({"status": "pending", "http": "", "sha256": "", "reason": "forgotten; recapture"})
    rewrite(known)
    print(f"surface_states: forgot {path} {state}")
    return 0


def by_design(path: str, reason: str, code: str, listener: str | None = None) -> int:
    """Record a surface that is not a page, with the code that proves it.

    `/games/{id}` has no page until the catalogue serves games (D10) and answers the site's own 404
    deliberately. Calling that `pending` forever is the same lie as calling a refusal page a
    capture; calling it `captured` at 404 fails the state's expected code. So it gets its own
    status, its measured code, and `--probe` to re-measure.
    """
    path = "/" + path.strip().lstrip(".").lstrip("/")
    if not code.isdigit() or not reason.strip():
        print("FAIL surface_states: --by-design needs both --http CODE and --reason")
        return 2
    matches = [
        route for route in routes()
        if route["path"] == path and (listener is None or route.get("listener") == listener)
    ]
    if len(matches) != 1:
        print(f"FAIL surface_states: {len(matches)} route(s) serve {path}; by-design needs exactly one")
        return 2
    route = matches[0]
    known = existing()
    for state in STATES:
        key = (route.get("listener", ""), path, route.get("variant", ""), state)
        row = known.get(key, {})
        known[key] = {
            "listener": route.get("listener", ""), "path": path, "surface": row.get("surface", route.get("variant", "")),
            "family": route.get("family", ""), "class": route.get("class", ""), "state": state,
            "status": "by-design", "http": code, "sha256": "", "reason": reason.strip(),
        }
    rewrite(known)
    print(f"surface_states: {path} is by-design in {len(STATES)} state(s), measured at HTTP {code}")
    return 0


def static_state(path: str, state: str, reason: str, listener: str | None = None) -> int:
    """Record one state as static-by-nature, with the reason it cannot exist.

    Per state, not per surface: `/friends` has data states and no CSRF refusal, while
    `/friends/request` has a refusal and no page. A manifest column cannot say both, and a
    surface-wide label would erase the captures that exist.
    """
    path = "/" + path.strip().lstrip(".").lstrip("/")
    if state not in STATES:
        print(f"FAIL surface_states: {state!r} is not one of {', '.join(STATES)}")
        return 2
    matches = [route for route in routes()
               if route["path"] == path and (listener is None or route.get("listener") == listener)]
    if len(matches) != 1:
        print(f"FAIL surface_states: {path} matches {len(matches)} route(s); pass --listener" if matches
              else f"FAIL surface_states: no route serves {path}")
        return 2
    route = matches[0]
    known = existing()
    key = (route.get("listener", ""), path, route.get("variant", ""), state)
    row = known.get(key, {})
    if row.get("status") == "captured":
        print(f"FAIL surface_states: {path} {state} is captured; a static claim cannot replace evidence")
        return 1
    known[key] = {
        "listener": route.get("listener", ""), "path": path,
        "surface": row.get("surface", route.get("variant", "")), "family": route.get("family", ""),
        "class": route.get("class", ""), "state": state, "status": "static",
        "http": "", "sha256": "", "reason": reason.strip(),
    }
    rewrite(known)
    print(f"surface_states: {path} {state} is static-by-nature: {reason.strip()[:70]}")
    return 0


DATA_STATES = ("empty", "one", "full")


def _replay(row: dict[str, str], state: str, base: str, host: str | None, cookie: str | None,
            fixture: dict[str, object] | None) -> bool:
    """Re-take one capture by replaying what its row records. True when it was re-taken."""
    sent = re.search(r"captured from (\S+)", row.get("reason", ""))
    requested = urlsplit(sent.group(1)).path if sent else row["path"]
    if "{" in row["path"]:
        if fixture is None:
            # No seed, so no concrete address to substitute; the recorded URL is the request.
            pass
        elif row["path"].startswith("/catalog/"):
            requested = row["path"].replace("{id}", str(fixture["asset"]))
        elif row["path"].startswith("/users/"):
            requested = (row["path"].replace("{id}", str(fixture["number"]))
                         .replace("{username}", str(fixture["handle"])))
        elif row["path"].startswith("/experiences/") or row["path"].startswith("/creators/"):
            requested = row["path"].replace("{handle}", str(fixture["experience"]))
        else:
            return False
    # The row records the code it answers, not how its state was induced. A refusal needs a forged
    # CSRF token, a JSON endpoint a JSON body, and older rows recorded neither, so the plausible
    # shapes are tried in order and the first that reproduces the recorded code is kept.
    method = re.search(r" via ([A-Z]+)", row.get("reason", ""))
    recorded = row.get("http", "")
    shapes = [{"method": method.group(1) if method else "GET"}]
    if state == "refused" or recorded.startswith(("400", "403", "409", "422")):
        shapes.append({"method": "POST", "body_text": ""})
    if row["path"].startswith("/v1/"):
        shapes.append({"method": "POST", "json_body": True})
    for index, shape in enumerate(shapes):
        code = capture(
            row["path"], state, base, cookie, host,
            allow_redirect=recorded.startswith("3"),
            listener=row.get("listener") or None,
            request_path=requested if requested != row["path"] else None,
            anonymous_page="anonymous page" in row.get("reason", ""),
            open_surface="open surface" in row.get("reason", ""),
            quiet=index > 0,
            **{k: v for k, v in shape.items() if k != "body_text"},
            body_text=shape.get("body_text", ""),
        )
        if code == 0:
            return True
    return False


def refresh(base: str, host: str | None, url: str, states: tuple[str, ...] | None = None,
            rounds: int = 3) -> int:
    """Re-capture the register's data states from a fresh deterministic seed.

    A capture is evidence only if someone can take it again, and these now can: the fixture's ids
    are derived from its state, and each document's stylesheet hashes are masked, so a CSS change no
    longer stales all 240 at once. Rows that fail a round are retried, because the origin rate-limits
    a burst and a 429 is the limiter working rather than the page.
    """
    import seed_fixture  # a sibling script; imported here so the register works without a database

    wanted = tuple(states or DATA_STATES)
    rows = existing()
    by_state: dict[str, list[dict[str, str]]] = {}
    for row in rows.values():
        if row.get("state") in wanted and row.get("status") == "captured"                 and capture_file_for(row, row["state"]).is_file():
            by_state.setdefault(row["state"], []).append(row)
    for state in wanted:
        mine = sorted(by_state.get(state, []), key=lambda item: item["path"])
        if not mine:
            continue
        seed_fixture.clean(url)
        fixture = seed_fixture.seed(url, state)
        cookie = str(fixture["cookie"])
        pending = mine
        done = 0
        for round_index in range(rounds):
            if not pending:
                break
            print(f"surface_states: {state} round {round_index + 1}: {len(pending)} of {len(mine)} to re-take")
            still: list[dict[str, str]] = []
            for row in pending:
                time.sleep(0.4)  # the origin rate-limits a burst; 429 is the limiter, not the row
                if _replay(row, state, base, host, cookie, fixture):
                    done += 1
                else:
                    still.append(row)
            pending = still
            if pending:
                time.sleep(5)
        if pending:
            print(f"surface_states: {state}: {done} re-taken, {len(pending)} still not replayable: "
                  + ", ".join(sorted({row['path'] for row in pending})))
    return 0


def renormalise() -> int:
    """Apply the current masking rules to captures already on disk.

    A new mask is only useful for captures taken after it exists, and the ones already recorded
    carry the old form — every one of them embeds the stylesheet hash of the day it was taken. This
    rewrites the stored bytes through `normalise()` and re-records their hashes. It changes no
    request and fabricates nothing: it removes values the mask exists to remove, and is idempotent.
    """
    known = existing()
    changed = 0
    for key, row in known.items():
        if row.get("status") != "captured":
            continue
        target = capture_file_for(row, row.get("state", ""))
        if not target.is_file():
            continue
        before = target.read_bytes()
        after = normalise(before)
        if after == before:
            continue
        target.write_bytes(after)
        row["sha256"] = hashlib.sha256(after).hexdigest()
        changed += 1
    rewrite(known)
    print(f"surface_states: renormalised {changed} of {sum(1 for row in known.values() if row.get('status') == 'captured')} capture(s)")
    return 0


def probe(base: str, host: str | None = None, cookie: str | None = None) -> int:
    """Re-measure every `by-design` claim.

    Each claim is one request per surface, not per state: the six states share it. A claim that no
    longer holds — because somebody implemented the page — fails here, which is the point of
    recording a code with it.
    """
    known = existing()
    claims: dict[tuple[str, str], str] = {}
    for (_listener, path, surface, _state), row in known.items():
        if row.get("status") == "by-design":
            claims[(path, surface)] = row.get("http", "")
    if not claims:
        print("surface_states: no by-design claim to re-measure")
        return 0
    problems: list[str] = []
    judged = 0
    for (path, surface), code in sorted(claims.items()):
        headers = {"User-Agent": "decay-surface-states/1"}
        if host:
            headers["Host"] = host
        # A parameterised claim is measured through its most concrete member, which is the one the
        # route can actually serve: `/games/{id}` with a number, since a word is refused by the path
        # extractor before the handler runs.
        concrete = path.replace("{id}", "1").replace("{section}", "favourites") \
                       .replace("{handle}", "x").replace("{revision}", "1") \
                       .replace("{hash}/{*path}", "0" * 64 + "/x").replace("{username}", "x")
        request = urllib.request.Request(base.rstrip("/") + concrete, headers=headers)
        if cookie:
            request.add_header("Cookie", f"__Host-decay_session={cookie}")
        try:
            with urllib.request.build_opener(_NoRedirect).open(request, timeout=30) as response:
                status = response.status
        except urllib.error.HTTPError as error:
            status = error.code
        except OSError as problem:
            problems.append(f"{path} could not be probed: {problem}")
            continue
        judged += 1
        if str(status) != code:
            problems.append(
                f"{surface} ({path}) is recorded by-design at HTTP {code} and now answers {status}; "
                "the surface was implemented, so capture it instead of excusing it"
            )
    if problems:
        print(f"FAIL surface_states: {len(problems)} by-design claim(s) no longer hold")
        for problem in problems:
            print(f"  {problem}")
        return 1
    print(f"PASS surface_states: {judged} by-design claim(s) still answer the code they record")
    return 0


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser()
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true")
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--capture", nargs=2, metavar=("PATH", "STATE"))
    mode.add_argument("--forget", nargs=2, metavar=("PATH", "STATE"))
    mode.add_argument("--static", nargs=3, metavar=("PATH", "STATE", "REASON"),
                      help="record one state as static-by-nature, with the reason it cannot exist")
    mode.add_argument("--by-design", metavar="PATH",
                      help="record a surface that is not a page; needs --http and --reason")
    mode.add_argument("--probe", action="store_true",
                      help="re-measure every by-design claim and fail if one now renders")
    mode.add_argument("--refresh-fixtures", action="store_true", dest="refresh_fixtures",
                      help="re-capture every state that renders fixture rows, from a fresh deterministic seed")
    mode.add_argument("--renormalise", action="store_true", dest="renormalise",
                      help="apply the current masking rules to captures already on disk")
    parser.add_argument("--fixture-url", default="postgres://decay@127.0.0.1:55434/decay_fixture_states")
    parser.add_argument("--base", default="http://127.0.0.1:8080")
    parser.add_argument("--cookie", default=None)
    parser.add_argument("--host", default=None, help="Host header, when the origin routes by name")
    parser.add_argument("--allow-redirect", action="store_true",
                        help="record a 3xx as the answer, for a route that only redirects")
    parser.add_argument("--post", action="store_true",
                        help="POST with no CSRF token; this is how the refused state is produced")
    parser.add_argument("--method", default=None,
                        help="HTTP method when it is neither GET nor POST, e.g. PUT for /v1/presence")
    parser.add_argument("--listener", default=None,
                        help="which listener to record under, for a path both serve such as /healthz")
    parser.add_argument("--reason", default="", help="why a by-design surface has no states")
    parser.add_argument("--http", default="", help="the code a by-design surface answers, measured")
    parser.add_argument("--request-path", default=None,
                        help="the concrete path to request for a parameterised surface, e.g. /users/7 for /users/{id}")
    parser.add_argument("--open", action="store_true", dest="open_surface",
                        help="no authentication at all: an anonymous request answers 200 and that is the state")
    parser.add_argument("--anonymous-page", action="store_true", dest="anonymous_page",
                        help="unauthorised renders a sign-in page at 200 instead of refusing")
    parser.add_argument("--json", action="store_true", dest="json_body",
                        help="send a JSON body (default `{}`) for the /v1 API, not a form")
    parser.add_argument("--body", default="",
                        help="form body for --post; defaults to a forged token, which the handler must refuse")
    args = parser.parse_args(argv)

    if args.write:
        return write()
    if args.check:
        return check()
    if args.forget:
        return forget(*args.forget)
    if args.static:
        return static_state(*args.static, args.listener)
    if args.by_design:
        return by_design(args.by_design, args.reason, args.http, args.listener)
    if args.probe:
        return probe(args.base, args.host, args.cookie)
    if args.refresh_fixtures:
        return refresh(args.base, args.host, args.fixture_url, DATA_STATES)
    if args.renormalise:
        return renormalise()
    path, state = args.capture
    return capture(path, state, args.base, args.cookie, args.host,
                   method=args.method or ("POST" if args.post else "GET"), allow_redirect=args.allow_redirect,
                   body_text=args.body,                                 listener=args.listener, request_path=args.request_path,
                                 json_body=getattr(args, "json_body", False),
                                 anonymous_page=getattr(args, "anonymous_page", False),
                                 open_surface=getattr(args, "open_surface", False))


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
