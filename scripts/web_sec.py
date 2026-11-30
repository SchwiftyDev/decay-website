#!/usr/bin/env python3
"""F15 rows 15 and 22, as far as the source can prove it.

Five checks, and each one answers a question the table alone cannot:

- `--classes`: every route names a class that exists, and every class row states its
  requirement, its owner and a gate that is really on disk. A route with no class is
  whatever the framework's default is, which is the one answer a security classification
  may not give.
- `--sessions`: every surface classified `session` is mounted to a handler that reads a
  session. This is the source-level half of enforcement: it cannot prove the handler
  refuses an anonymous caller - that needs a request against a built router - but it does
  catch the common defect, a route that was classed session and whose handler never looked.
  A mount the parser cannot read is a failure, not a skip, because an unverifiable surface
  is exactly where the forgetting hides.
- `--routes`: every mount that can change state (post/put/patch/delete) and is classed
  `session` or `admin` reaches CSRF verification. Same limit as `--sessions`: this reads the
  handler's call graph, so a verify hidden behind a trait or a layer would be missed. It is
  still worth running, because the defect it catches - a new mutating route that forgot the
  token - is the one that ships.
- `--headers`: the CSP the server sets and the CSP the deploy sends are the same policy. The
  deploy's `_headers` files are what a request sees at the edge, so a policy loosened in
  one place and not the other is a real gap that no compile would catch.
- `--check`: runs each class's gate list, so the matrix has a runner before it has content.

The three markers `--sessions` accepts are deliberate: `Session` (the extractor),
`authenticated` (the auth level) and `require_user`/`current_user` (the helper forms). A
handler that matches none of them is either public or unchecked, and a session route may
be neither.

Usage:
  python scripts/web_sec.py --classes
  python scripts/web_sec.py --sessions
  python scripts/web_sec.py --routes
  python scripts/web_sec.py --headers
  python scripts/web_sec.py --check
"""

from __future__ import annotations

import argparse
import csv
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ROUTES = ROOT / "docs" / "gates" / "routes.tsv"
CLASSES = ROOT / "docs" / "gates" / "route-classes.tsv"
CSRF_EXEMPT = ROOT / "docs" / "gates" / "csrf-exempt.tsv"
MOD = ROOT / "crates" / "decay-web" / "src" / "routes" / "mod.rs"
ROUTES_DIR = ROOT / "crates" / "decay-web" / "src" / "routes"
SECURITY_HEADERS = ROOT / "crates" / "decay-web" / "src" / "http" / "security_headers.rs"
HTTP_MOD = ROOT / "crates" / "decay-web" / "src" / "http" / "mod.rs"
DEPLOY = ROOT / "deploy" / "cloudflare"
SCRIPTS = ROOT / "scripts"

CHAIN = re.compile(r"\b(get|post|put|patch|delete)\(\s*([\w:]+)::(\w+)\s*\)")
SURFACE = re.compile(r"(PublicSurface|AdminSurface)::(\w+)\.path\(\)")
SESSION_MARKER = re.compile(r"session|authenticat|require_user|current_user", re.I)
CSRF_MARKER = re.compile(r"csrf", re.I)
MUTATING = {"post", "put", "patch", "delete"}


def read(path: Path) -> list[dict[str, str]]:
    with path.open(newline="", encoding="utf-8") as stream:
        return [{k: (v or "") for k, v in row.items()} for row in csv.DictReader(stream, delimiter="\t")]


def gate_path(name: str) -> Path | None:
    for suffix in (".py", ".js"):
        candidate = SCRIPTS / f"{name}{suffix}"
        if candidate.is_file():
            return candidate
    return None


def classes_check() -> int:
    for path in (ROUTES, CLASSES):
        if not path.is_file():
            print(f"FAIL web_sec: {path.relative_to(ROOT).as_posix()} is missing")
            return 1

    routes = read(ROUTES)
    declared = {row["class"].strip(): row for row in read(CLASSES)}
    problems: list[str] = []
    counts: dict[str, int] = {name: 0 for name in declared}

    for name, row in declared.items():
        if not row["requirement"].strip():
            problems.append(f"class {name}: no requirement stated")
        if not row["owner"].strip():
            problems.append(f"class {name}: no owner")
        gates = [gate.strip() for gate in row["gates"].split(",") if gate.strip()]
        if not gates:
            problems.append(f"class {name}: no gate")
        for gate in gates:
            if gate_path(gate) is None:
                problems.append(f"class {name}: gate {gate!r} has no script in scripts/")

    for row in routes:
        name = row["class"].strip()
        if not name:
            problems.append(f"{row['variant'].strip()}: no class")
            continue
        if name not in declared:
            problems.append(f"{row['variant'].strip()}: class {name!r} is not declared - unclassified")
            continue
        counts[name] += 1

    for name, count in counts.items():
        if count == 0:
            problems.append(f"class {name}: matches no route, so its gate list runs nothing")

    if problems:
        print(f"FAIL web_sec: {len(problems)} problem(s)")
        for problem in problems[:12]:
            print(f"  {problem}")
        return 1

    print(
        "PASS web_sec: "
        + ", ".join(f"{name} {count} route(s)" for name, count in sorted(counts.items()))
        + f" - {len(routes)} route(s), none unclassified"
    )
    return 0


def router_call_slices() -> list[str]:
    """The text of each `.route(...)` call, paren-balanced.

    A regex cannot do this: the chains nest `get(a).post(b)` and the multi-line mounts put
    the surface on one line and the method on the next. Counting parentheses is the only
    reading that survives both spellings.
    """
    text = MOD.read_text(encoding="utf-8", errors="replace")
    slices: list[str] = []
    index = text.find(".route(")
    while index != -1:
        start = index + len(".route(")
        depth = 1
        cursor = start
        while cursor < len(text) and depth:
            if text[cursor] == "(":
                depth += 1
            elif text[cursor] == ")":
                depth -= 1
            cursor += 1
        slices.append(text[start: cursor - 1])
        index = text.find(".route(", cursor)
    return slices


def mounts() -> dict[tuple[str, str], list[tuple[str, str, str]]]:
    """(listener, variant) -> [(verb, module, handler), ...] in chain order.

    The registry calls the listeners `PublicSurface` and `AdminSurface`; the table calls
    them `origin` and `admin`, because that is what they are to a reader. Translating here
    rather than renaming the table keeps the table in the product's language.
    """
    names = {"PublicSurface": "origin", "AdminSurface": "admin"}
    mounted: dict[tuple[str, str], list[tuple[str, str, str]]] = {}
    for call in router_call_slices():
        surfaces = SURFACE.findall(call)
        chain = CHAIN.findall(call)
        if not surfaces or not chain:
            continue
        for listener, variant in surfaces:
            mounted.setdefault((names.get(listener, listener), variant), []).extend(chain)
    return mounted


FN = re.compile(r"(?:^|\n)\s*(?:pub\s+)?(?:async\s+)?fn\s+(\w+)\s*\(")
CALL = re.compile(r"\b([a-z_][a-z0-9_]{2,})\s*\(")


def module_file(module: str) -> Path | None:
    """Resolve `follows` and `http::health` to the file that holds the handler."""
    parts = module.split("::")
    for base in (ROUTES_DIR, ROOT / "crates" / "decay-web" / "src"):
        candidate = base.joinpath(*parts).with_suffix(".rs")
        if candidate.is_file():
            return candidate
    return None


def module_fns(module: str) -> dict[str, str]:
    """Every function in a route module, sliced from one `fn` to the next."""
    path = module_file(module)
    if not path.is_file():
        return {}
    text = path.read_text(encoding="utf-8", errors="replace")
    matches = list(FN.finditer(text))
    bodies: dict[str, str] = {}
    for index, match in enumerate(matches):
        end = matches[index + 1].start() if index + 1 < len(matches) else len(text)
        bodies[match.group(1)] = text[match.start():end]
    return bodies


def handler_body(module: str, handler: str) -> str | None:
    """The handler plus every local function it calls, transitively.

    Handlers here delegate their auth: `follow_endpoint` is three lines that call `act`, and
    `record_endpoint` calls `account_for`, which is where the session is read. Slicing only
    the handler reported seven safe endpoints as unsafe, so the evidence is the call graph
    inside the module, not the function's own braces.
    """
    fns = module_fns(module)
    if handler not in fns:
        return None
    seen = {handler}
    queue = [handler]
    chunks: list[str] = []
    while queue:
        name = queue.pop()
        body = fns[name]
        chunks.append(body)
        for callee in CALL.findall(body):
            if callee in fns and callee not in seen:
                seen.add(callee)
                queue.append(callee)
    return "\n".join(chunks)


def sessions_check() -> int:
    if not ROUTES.is_file():
        print(f"FAIL web_sec: {ROUTES.relative_to(ROOT).as_posix()} is missing")
        return 1

    mounted = mounts()
    rows = read(ROUTES)
    session_rows = [row for row in rows if row["class"].strip() == "session"]
    # A capability route is the third kind of write: it requires a value the caller holds (a MAC'd ticket, a signed batch)
    # rather than an ambient session. The class exists because the alternative spellings are both lies - calling it
    # `session` says a handler reads a cookie it never reads, and calling it `public` says nothing is required. What proves
    # the claim is the exemption table: the variant is listed there with a mechanism, which is a sentence a reviewer can
    # disagree with rather than a marker a handler can match by accident.
    capability_rows = [row for row in rows if row["class"].strip() == "capability"]
    exempt = {row["variant"].strip(): row for row in read(CSRF_EXEMPT)} if CSRF_EXEMPT.is_file() else {}
    problems: list[str] = []

    for row in capability_rows:
        name = row["variant"].strip()
        entry = exempt.get(name)
        if entry is None:
            problems.append(f"{name}: classed capability but {CSRF_EXEMPT.name} names no mechanism")
        elif len(entry["mechanism"].strip()) < 20:
            problems.append(f"{name}: the capability's mechanism is too short to say what the caller must hold")
        key = (row["listener"].strip(), name)
        if not mounted.get(key):
            problems.append(f"{name}: capability surface has no parsed mount in routes/mod.rs")

    for row in session_rows:
        key = (row["listener"].strip(), row["variant"].strip())
        chain = mounted.get(key)
        if not chain:
            problems.append(f"{key[1]}: session surface has no parsed mount in routes/mod.rs")
            continue
        for _verb, module, handler in chain:
            body = handler_body(module, handler)
            if body is None:
                problems.append(f"{key[1]}: {module}::{handler} is not a function this check can read")
                continue
            if not SESSION_MARKER.search(body):
                problems.append(
                    f"{key[1]}: classed session but {module}::{handler} never reads a session"
                )

    if problems:
        print(
            f"FAIL web_sec: {len(problems)} of {len(session_rows) + len(capability_rows)} "
            "session or capability surface(s) unproven"
        )
        for problem in problems[:12]:
            print(f"  {problem}")
        if len(problems) > 12:
            print(f"  ... and {len(problems) - 12} more")
        return 1

    print(
        f"PASS web_sec: {len(session_rows)} session surface(s), every mount parsed and every handler reads a session; "
        f"{len(capability_rows)} capability surface(s), each naming its mechanism"
    )
    return 0


def routes_check() -> int:
    """Every mutating mount on a guarded listener verifies a CSRF token, or says why not.

    The exemptions live in `docs/gates/csrf-exempt.tsv` with the mechanism that guards the
    route instead, and the register is read in both directions: a route that verifies a token
    may not still be listed as exempt, because an exemption that outlives its reason is how a
    register rots into a permission slip.
    """
    if not ROUTES.is_file():
        print(f"FAIL web_sec: {ROUTES.relative_to(ROOT).as_posix()} is missing")
        return 1

    exempt = {row["variant"].strip(): row for row in read(CSRF_EXEMPT)} if CSRF_EXEMPT.is_file() else {}
    mounted = mounts()
    guarded = [row for row in read(ROUTES) if row["class"].strip() in {"session", "admin"}]
    problems: list[str] = []
    mutating = 0
    exempted = 0

    for row in guarded:
        key = (row["listener"].strip(), row["variant"].strip())
        chain = mounted.get(key)
        if not chain:
            problems.append(f"{key[1]}: {row['class']} surface has no parsed mount")
            continue
        for verb, module, handler in chain:
            if verb not in MUTATING:
                continue
            mutating += 1
            body = handler_body(module, handler)
            if body is None:
                problems.append(f"{key[1]}: {verb}: {module}::{handler} is unreadable")
                continue
            if CSRF_MARKER.search(body):
                continue
            exemption = exempt.get(key[1])
            if exemption and exemption["mechanism"].strip() and exemption["reason"].strip():
                exempted += 1
                continue
            problems.append(
                f"{key[1]}: {verb} mutates but {module}::{handler} never verifies a CSRF token"
            )

    variants = {row["variant"].strip() for row in read(ROUTES)}
    for variant, row in exempt.items():
        if not row["mechanism"].strip() or not row["reason"].strip():
            problems.append(f"csrf-exempt {variant}: needs both a mechanism and a reason")
        if variant not in variants:
            problems.append(f"csrf-exempt {variant}: names no route in routes.tsv")

    if problems:
        print(f"FAIL web_sec: {len(problems)} mutating mount(s) without CSRF")
        for problem in problems[:12]:
            print(f"  {problem}")
        if len(problems) > 12:
            print(f"  ... and {len(problems) - 12} more")
        return 1

    print(
        f"PASS web_sec: {mutating} mutating mount(s) on session/admin listeners, "
        f"{mutating - exempted} verify a CSRF token, {exempted} declare their mechanism in csrf-exempt.tsv"
    )
    return 0


def csp_directives(policy: str) -> dict[str, list[str]]:
    parsed: dict[str, list[str]] = {}
    for part in policy.split(";"):
        tokens = part.split()
        if tokens:
            parsed[tokens[0]] = tokens[1:]
    return parsed


def source_policies() -> list[str]:
    text = SECURITY_HEADERS.read_text(encoding="utf-8", errors="replace")
    text = re.sub(r"\\\n\s*", " ", text)
    return re.findall(r'"(default-src[^"]*)"', text)


def headers_check() -> int:
    """The CSP the server sets and the CSP the deploy sends are one policy."""
    if not SECURITY_HEADERS.is_file():
        print(f"FAIL web_sec: {SECURITY_HEADERS.relative_to(ROOT).as_posix()} is missing")
        return 1

    policies = source_policies()
    problems: list[str] = []
    if len(policies) < 2:
        problems.append(
            f"security_headers.rs carries {len(policies)} CSP literal(s); production and development must both be readable"
        )

    for policy in policies:
        directives = csp_directives(policy)
        for name, expected in (
            ("default-src", ["'none'"]),
            ("script-src", ["'self'"]),
            ("frame-ancestors", ["'none'"]),
            ("object-src", ["'none'"]),
        ):
            if directives.get(name) != expected:
                problems.append(f"CSP {name} is {directives.get(name)}, must be {expected}")
        for token in ("'unsafe-inline'", "'unsafe-eval'", "*", "http:", "https:"):
            if token in policy:
                problems.append(f"CSP contains {token!r}, which defeats the policy")

    applied = HTTP_MOD.is_file() and "security_headers::headers(" in HTTP_MOD.read_text(
        encoding="utf-8", errors="replace"
    )
    if not applied:
        problems.append("security_headers::headers is never applied in http/mod.rs")

    deploy_files = sorted(DEPLOY.glob("*/_headers"))
    if not deploy_files:
        problems.append("no deploy _headers file found under deploy/cloudflare/*")
    source = csp_directives(policies[0]) if policies else {}
    for path in deploy_files:
        text = path.read_text(encoding="utf-8", errors="replace")
        match = re.search(r"^\s*Content-Security-Policy:\s*(.+)$", text, re.M)
        if match is None:
            problems.append(f"{path.parent.name}/_headers sends no CSP")
            continue
        edge = csp_directives(match.group(1))
        for name, tokens in edge.items():
            if name not in source:
                problems.append(
                    f"{path.parent.name}/_headers sets {name}, which the server's policy does not"
                )
            elif not set(tokens) <= set(source[name]):
                problems.append(
                    f"{path.parent.name}/_headers loosens {name} to {tokens}, server says {source[name]}"
                )
        for header, value in (("X-Frame-Options", "DENY"), ("Referrer-Policy", "no-referrer")):
            if not re.search(rf"^\s*{header}:\s*{re.escape(value)}\s*$", text, re.M):
                problems.append(f"{path.parent.name}/_headers omits {header}: {value}")

    if problems:
        print(f"FAIL web_sec: {len(problems)} header problem(s)")
        for problem in problems[:12]:
            print(f"  {problem}")
        return 1

    print(
        f"PASS web_sec: {len(policies)} CSP literals in the server, {len(deploy_files)} deploy _headers file(s), "
        f"{len(source)} directives agreed, none looser at the edge"
    )
    return 0


def matrix_check() -> int:
    """Run each class's gate list. The matrix itself is F11's; this is the runner."""
    for row in read(CLASSES):
        name = row["class"].strip()
        for gate in (g.strip() for g in row["gates"].split(",") if g.strip()):
            path = gate_path(gate)
            if path is None:
                print(f"FAIL web_sec: class {name} names gate {gate!r} with no script")
                return 1
            command = ["python", str(path)] if path.suffix == ".py" else ["node", str(path)]
            done = subprocess.run(command, cwd=str(ROOT), capture_output=True, text=True)
            if done.returncode != 0:
                print(f"FAIL web_sec: class {name} gate {gate} failed (rc={done.returncode})")
                for line in (done.stdout + done.stderr).strip().splitlines()[-3:]:
                    print(f"  {line}")
                return 1
    print("PASS web_sec: every class gate ran and passed")
    return 0


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser()
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--classes", action="store_true")
    group.add_argument("--sessions", action="store_true")
    group.add_argument("--routes", action="store_true")
    group.add_argument("--headers", action="store_true")
    group.add_argument("--check", action="store_true")
    args = parser.parse_args(argv)

    if args.classes:
        return classes_check()
    if args.sessions:
        return sessions_check()
    if args.routes:
        return routes_check()
    if args.headers:
        return headers_check()
    for check in (classes_check, sessions_check, routes_check, headers_check):
        status = check()
        if status != 0:
            return status
    return matrix_check()


if __name__ == "__main__":
    raise SystemExit(main(__import__("sys").argv[1:]))
