#!/usr/bin/env python3
"""F12: walk one surface's six states — seed what can be seeded, capture what can be captured.

The fixture recipe was four commands in a document. This is the same walk as one command, so
a surface's states are produced the same way every time, and so the states that have no
recipe yet are named rather than silently missing.

Which states this can produce, and which it cannot:

- `empty`, `one`, `full`: a fixture account with zero, one or twelve friends, its cookie, and
  a capture of the surface as that account sees it.
- `unauthorised`: the same surface with no cookie. That state *is* the redirect to `/login`,
  so the capture records the 3xx and not the login page.
- `refused` and `error` are skipped with a reason: refused needs a POST without a CSRF token,
  which a GET capture cannot express, and error needs a 5xx that nothing here can inject
  without editing the origin. Naming them is the point — a walk that quietly did four of six
  and printed `4/6` would be the round number this lane exists to avoid.

Determinism is measured, not asserted: the walk prints each capture's hash, so a second run
that produces different bytes is visible immediately. `/friends` is deterministic today; a
page that grew a timestamp would show up here rather than in a reviewer's memory.

    python scripts/fixture_walk.py --url postgres://.../decay_fixture_states --base http://127.0.0.1:8099 --host d8.ie
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
SEED = HERE / "seed_fixture.py"
STATES = HERE / "surface_states.py"

SEEDABLE = {"empty": "empty", "one": "one", "full": "full"}

# Each action needs a body the `Form` extractor accepts, or the 422 comes from extraction and
# the CSRF check is never reached. The token is a forgery on purpose: what is being measured
# is that the handler refuses it with 403 rather than redirecting.
POST_BODIES = {
    # The claim form posts the name and a token; a token-only body is a 422 from the extractor and
    # never reaches the CSRF check, which is the mistake this table exists to stop repeating.
    "claim": "csrf_token=forged&handle=nobody",
    "friends/request": "csrf_token=forged&handle=nobody",
    "friends/accept": "csrf_token=forged&account=00000000-0000-0000-0000-000000000000",
    "friends/remove": "csrf_token=forged&account=00000000-0000-0000-0000-000000000000",
    "settings/signout-all": "csrf_token=forged",
    # The field is `asset`, not `id`: a body with the wrong name is a 422 from the extractor and
    # never reaches the CSRF check, which is exactly what happened on the first attempt.
    "market/favourite": "csrf_token=forged&asset=00000000-0000-0000-0000-000000000000",
    # `number`, not `handle` or `id`: FollowForm names the profile's public number.
    "users/follow": "csrf_token=forged&number=1",
    "users/unfollow": "csrf_token=forged&number=1",
    # PresetNameForm carries `name`; the action forms carry only the token and a revision.
    "character/presets": "csrf_token=forged&name=drill",
    # These four answered 422 with a token-only body: the `Form` extractor refused them before the
    # CSRF check ran, so the capture would have recorded a validation refusal as the state. Each
    # field below is the one its struct declares, read from the handler rather than guessed.
    "settings/delete": "csrf_token=forged&confirm=delete",
    "settings/devices/revoke": "csrf_token=forged&chain=fixture-chain",
    "settings/security": ("csrf_token=forged&current_password=old&new_password=new-pass-1"
                          "&confirm_password=new-pass-1"),
    "auth/device": "csrf_token=forged&user_code=AB12CD34",
    "welcome": ("csrf_token=forged&handle=fixturex&display_name=Fixture&birth_month=1"
                "&birth_day=1&birth_year=1990"),
    # `/character` posts the whole look; the body below is the smallest one the extractor accepts.
    "character": ("csrf_token=forged&body=00000000-0000-0000-0000-000000000000@1&height=1700"
                  "&build=1700&skin=1700&expected_revision="),
}


def post_body(action: str) -> str:
    """The body for one action, keyed without the leading slash the walker normalises away.

    The first version looked the body up with `action.lstrip('/')` against keys that kept the
    slash, so every friends action silently fell back to a token-only body, the `Form`
    extractor refused it with 422, and the CSRF check was never reached.
    """
    return POST_BODIES.get(action.strip().lstrip("/"), "csrf_token=forged")
NO_RECIPE = {
    "refused": "needs a POST without a CSRF token; a GET capture cannot express it",
    "error": "needs a 5xx, which nothing here can inject without editing the origin",
}


def run(arguments: list[str]) -> tuple[int, str]:
    result = subprocess.run([sys.executable, *arguments], capture_output=True, text=True,
                            encoding="utf-8", errors="replace")
    output = (result.stdout + result.stderr).strip()
    return result.returncode, output


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--url", required=True)
    parser.add_argument("--surface", default="friends", help="one surface, or a comma-separated list")
    parser.add_argument("--base", default="http://127.0.0.1:8099")
    parser.add_argument("--host", default="d8.ie")
    parser.add_argument("--states", default="empty,one,full,unauthorised",
                        help="which states to walk; a public surface has no unauthorised state")
    parser.add_argument("--clean-each", action="store_true",
                        help="clear the fixtures before each state, so a global surface such as /market can be empty")
    parser.add_argument("--allow-redirect", action="store_true",
                        help="record a 3xx as the answer, for routes that only redirect such as /users/me")
    parser.add_argument("--refused-posts", default="",
                        help="form actions to POST without a CSRF token, comma-separated: their refusal is the state")
    args = parser.parse_args()
    wanted = [state.strip() for state in args.states.split(",") if state.strip()]

    captured: list[tuple[str, str]] = []
    skipped: list[tuple[str, str]] = []
    failures: list[tuple[str, str]] = []

    surfaces = [name.strip() for name in args.surface.split(",") if name.strip()]
    for surface in surfaces:
        for state, fixture in SEEDABLE.items():
            if state not in wanted:
                continue
            if args.clean_each:
                run([str(SEED), "--url", args.url, "--clean"])
            code, output = run([str(SEED), "--url", args.url, "--state", fixture])
            if code != 0:
                failures.append((state, f"seed failed: {output.splitlines()[-1][:120]}"))
                continue
            try:
                cookie = json.loads(output.splitlines()[-1])["cookie"]
            except (json.JSONDecodeError, KeyError, IndexError):
                failures.append((state, f"seed printed no cookie: {output[:120]}"))
                continue
            # `--cookie=value`, not `--cookie value`: a url-safe token can begin with `-`, and
            # argparse then reads it as a flag and dies with "expected one argument".
            capture_args = [str(STATES), "--capture", surface, state, "--base", args.base,
                            "--host", args.host, f"--cookie={cookie}"]
            if args.allow_redirect:
                capture_args.append("--allow-redirect")
            code, output = run(capture_args)
            line = output.splitlines()[-1] if output else "(no output)"
            if code != 0:
                failures.append((state, line[:140]))
                continue
            captured.append((surface, state, line.split("(", 1)[-1].rstrip(")") if "(" in line else line))

        if "unauthorised" in wanted:
            code, output = run([str(STATES), "--capture", surface, "unauthorised", "--base", args.base,
                                "--host", args.host])
            line = output.splitlines()[-1] if output else "(no output)"
            if code == 0:
                captured.append((surface, "unauthorised",
                                 line.split("(", 1)[-1].rstrip(")") if "(" in line else line))
            else:
                failures.append(("unauthorised", line[:140]))

    # `refused` is not a GET state: it is the answer to a POST that carries no CSRF token, so
    # it is produced per form action rather than per page. A success here would mean the form
    # accepted an unauthenticated cross-site request.
    posts = [action.strip() for action in args.refused_posts.split(",") if action.strip()]
    if posts and "refused" in wanted:
        code, output = run([str(SEED), "--url", args.url, "--state", "one"])
        try:
            cookie = json.loads(output.splitlines()[-1])["cookie"] if code == 0 else ""
        except (json.JSONDecodeError, KeyError, IndexError):
            cookie = ""
        if not cookie:
            failures.append(("refused", f"seed failed for the POST walk: {output[:100]}"))
        for action in posts:
            if ":" in action:
                # Git Bash rewrites a leading `/path` into `C:/...` before Python sees it. That
                # produced a capture attempt against a local directory, so it is refused here.
                failures.append(("refused", f"{action} looks like a shell-mangled path, not a route"))
                continue
            code, output = run([str(STATES), "--capture", action, "refused", "--base", args.base,
                                "--host", args.host, f"--cookie={cookie}", "--post",
                                "--body", post_body(action)])
            line = output.splitlines()[-1] if output else "(no output)"
            if code == 0:
                captured.append((action, "refused", line.split("(", 1)[-1].rstrip(")") if "(" in line else line))
            else:
                failures.append(("refused", line[:140]))
    elif "refused" in wanted:
        for state, reason in NO_RECIPE.items():
            if state == "refused":
                skipped.append((state, reason))

    if "error" in wanted:
        for state, reason in NO_RECIPE.items():
            if state == "error":
                skipped.append((state, reason))

    print(f"fixture_walk: {len(surfaces)} surface(s) — {len(captured)} captured, {len(skipped)} without a "
          f"recipe, {len(failures)} failed")
    for surface, state, detail in captured:
        print(f"  captured     {surface:18} {state:14} {detail}")
    for state, reason in skipped:
        print(f"  no recipe    {state:14} {reason}")
    for state, detail in failures:
        print(f"  FAILED       {state:14} {detail}")
    return 1 if failures else 0


if __name__ == "__main__":
    raise SystemExit(main())
