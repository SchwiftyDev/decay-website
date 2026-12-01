#!/usr/bin/env python3
"""Ship a document-only game: a signed bundle, the head that names it, and the install that follows.

A game whose content is one node document and the Luau it links is not a cooked asset tree. The cooker's manifest
carries cooked tables and puts the source files into its own content-addressed store, so an install from that manifest
would deliver no document at all. This tool builds the manifest a document-only game needs: one entry per file the
game opens at boot, hashed with SHA-256 (the hash `POST /v1/publish/objects/{hash}` and the site's own manifest reader
both speak), and signed with the release key a launcher already trusts.

The publish lane is the product's own, unchanged:

  1. `POST /v1/publish/ticket` with a browser session, naming the game the caller owns;
  2. `POST /v1/upload/reserve`, one claim per object, charged against that game's ledger before a byte moves;
  3. `PUT /v1/publish/objects/{hash}`, once per reservation, which the origin streams to the publish worker;
  4. `POST /v1/publish/manifest`, the compare-and-swap that moves the name -> manifest hash mapping, accepted only when
     every entry the signed manifest names is both stored for this game and present under its hash;
  5. the head read back anonymously, which is exactly what a launcher's install fetches.

Verbs:

    python website/scripts/ship_game.py bundle  --project decay/projects/natural_disaster_survival --out tmp/ship
    python website/scripts/ship_game.py publish --bundle tmp/ship --game natural-disaster-survival \\
                                                --origin https://d8.ie --mirror https://static.d8.ie
    python website/scripts/ship_game.py install --root %LOCALAPPDATA%/Decay --game natural-disaster-survival

The session cookie is read from `DECAY_SHIP_COOKIE`, never from an argument: a cookie on a command line is in the
process table and in the shell's history.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import pathlib
import struct
import subprocess
import sys
import time
import urllib.error
import urllib.request

SITE = pathlib.Path(__file__).resolve().parents[1]
ROOT = SITE.parent
SEED = ROOT / "data" / "secrets" / "release-seed.txt"
MIRROR = "https://static.d8.ie"
COOKIE = "__Host-decay_session"

MAGIC = 0x4D434244
FORMAT = 8
HEADER = 40


# ---------------------------------------------------------------------------------------------------------------
# The manifest, byte for byte the shape `crates/decay-web/src/data/manifest.rs` reads.
# ---------------------------------------------------------------------------------------------------------------


def next_build(bundle: pathlib.Path) -> int:
    """One past the build this directory holds, so a republish moves the version the client gate reads."""
    manifest = bundle / "manifest.bin"
    if not manifest.is_file():
        return 1
    return struct.unpack_from("<I", manifest.read_bytes(), 8)[0] + 1


def read_manifest(raw: bytes) -> list[dict[str, object]]:
    count = struct.unpack_from("<I", raw, 12)[0]
    cursor = HEADER
    table = []
    for _ in range(count):
        path_len = struct.unpack_from("<H", raw, cursor)[0]
        size = struct.unpack_from("<Q", raw, cursor + 2)[0]
        digest = raw[cursor + 10 : cursor + 42]
        path = raw[cursor + 42 : cursor + 42 + path_len].decode("utf-8")
        table.append({"path": path, "bytes": size, "hash": digest.hex()})
        cursor += 42 + path_len
    return table


def anchor_hex(seed: bytes) -> str:
    from cryptography.hazmat.primitives import serialization  # noqa: PLC0415
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey  # noqa: PLC0415

    return (
        Ed25519PrivateKey.from_private_bytes(seed)
        .public_key()
        .public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw)
        .hex()
    )


# ---------------------------------------------------------------------------------------------------------------
# HTTP, in one place.
# ---------------------------------------------------------------------------------------------------------------


def http(base: str, path: str, *, method: str = "GET", body: bytes | None = None,
         headers: dict[str, str] | None = None) -> tuple[int, dict, bytes, dict[str, str]]:
    merged = {"user-agent": "decay-ship/1"}
    merged.update(headers or {})
    request = urllib.request.Request(base.rstrip("/") + path, data=body, method=method, headers=merged)
    try:
        with urllib.request.urlopen(request, timeout=180) as response:
            raw = response.read()
            try:
                parsed = json.loads(raw)
            except (json.JSONDecodeError, UnicodeDecodeError):
                parsed = {"body": raw.decode("utf-8", "replace")}
            return response.status, parsed, raw, dict(response.headers.items())
    except urllib.error.HTTPError as error:
        raw = error.read()
        try:
            parsed = json.loads(raw)
        except (json.JSONDecodeError, UnicodeDecodeError):
            parsed = {"body": raw.decode("utf-8", "replace")}
        return error.code, parsed, raw, dict(error.headers.items()) if error.headers else {}


def agree(condition: bool, sentence: str, failures: list[str]) -> None:
    print(f"{'ok  ' if condition else 'FAIL'} {sentence}")
    if not condition:
        failures.append(sentence)


# ---------------------------------------------------------------------------------------------------------------
# Verbs
# ---------------------------------------------------------------------------------------------------------------


def verb_bundle(arguments: argparse.Namespace) -> int:
    """Hand the bundle to the cooker, which is the only thing that writes a manifest in this product.

    A document-only game is one node document and the module it links. Nothing about either is cooked - they are copied
    and hashed - so the whole of this verb is finding them and naming them to `decaycooker --include`. The manifest's
    declaration, target, chunk and method blocks are the cooker's, the aggregate is the one its own verifier re-folds,
    and the signature is over bytes it produced; a tool that wrote those blocks itself would be a second implementation
    of a format with one reader.
    """
    import re  # noqa: PLC0415 - one pattern, used here and nowhere else

    project = pathlib.Path(arguments.project).resolve()
    out = pathlib.Path(arguments.out).resolve()
    document = project / (arguments.document or f"{project.name}.cbnodes")
    if not document.is_file():
        print(f"[ship] refused: {document} is not there", file=sys.stderr)
        return 1

    # The rules are whatever the document says it runs, resolved beside it: the document is the authority on what it
    # needs, and a second list here would be the one that goes stale.
    text = document.read_text(encoding="utf-8", errors="replace")
    links = re.findall(r"^field Script link (\S+)$", text, re.MULTILINE)
    includes = [(document, "document.cbnodes")]
    for link in links:
        source = (document.parent / link).resolve()
        if not source.is_file():
            print(f"[ship] refused: the document links {link}, which is not beside it ({source})", file=sys.stderr)
            return 1
        includes.append((source, link))

    cooker = pathlib.Path(arguments.cooker)
    if not cooker.is_file():
        print(f"[ship] refused: the cooker is not built at {cooker} - `build.bat cooker release`",
              file=sys.stderr)
        return 1

    build = arguments.build or next_build(out)
    scratch = out.parent / "cook-input"
    empty_assets = scratch / "assets"
    declaration = scratch / "bundle.decl"
    empty_assets.mkdir(parents=True, exist_ok=True)
    # The laws the bundle declares. A document-only game still declares the engine it runs on, and the launcher refuses
    # a bundle that declares no tier: "that names no engine".
    declaration.parent.mkdir(parents=True, exist_ok=True)
    declaration.write_text("physics_backend=jolt\nmax_tick_rate=20\ncache_budget_mb=1024\n", encoding="utf-8")

    command = [
        str(cooker),
        f"--assets={empty_assets}",
        f"--out={out}",
        f"--bundle-version={build}",
        f"--sign-key={SEED}",
        f"--declaration={declaration}",
    ]
    for source, name in includes:
        command.append(f"--include={source}={name}")

    print(f"[ship] cooking build {build}: {', '.join(name for _, name in includes)}")
    result = subprocess.run(command, capture_output=True, text=True)
    for line in (result.stdout + result.stderr).splitlines():
        if any(word in line for word in ("include", "emit-manifest", "verify-manifest", "sign-manifest", "refused")):
            print(f"       {line.strip()}")
    if result.returncode != 0:
        print(f"[ship] refused: the cooker exited {result.returncode}", file=sys.stderr)
        return 1

    manifest = (out / "manifest.bin").read_bytes()
    entries = read_manifest(manifest)
    document_hash = hashlib.sha256((out / "document.cbnodes").read_bytes()).hexdigest()
    print(f"[ship] {out}: {len(entries)} entries, {sum(int(row['bytes']) for row in entries)} B, "
          f"manifest {hashlib.sha256(manifest).hexdigest()[:12]}…")
    print(f"[ship] document {document_hash[:14]}… is the entry the launcher boots")
    for row in entries:
        on_disk = hashlib.sha256((out / str(row["path"])).read_bytes()).hexdigest()
        if on_disk != row["hash"]:
            print(f"[ship] refused: {row['path']} on disk disagrees with its own manifest", file=sys.stderr)
            return 1
    return 0


def verb_publish(arguments: argparse.Namespace) -> int:
    cookie = os.environ.get("DECAY_SHIP_COOKIE", "").strip()
    if not cookie:
        print("[ship] refused: DECAY_SHIP_COOKIE is not set. Sign in, copy the session cookie, and export it.",
              file=sys.stderr)
        return 1

    bundle = pathlib.Path(arguments.bundle).resolve()
    manifest_object = (bundle / "manifest.bin").read_bytes()
    table = read_manifest(manifest_object)
    entries = [(str(row["path"]), (bundle / str(row["path"])).read_bytes()) for row in table]
    for row, (_, payload) in zip(table, entries):
        if hashlib.sha256(payload).hexdigest() != row["hash"]:
            print(f"[ship] refused: {row['path']} in the bundle disagrees with its manifest", file=sys.stderr)
            return 1

    origin = arguments.origin.rstrip("/")
    headers = {"cookie": f"{COOKIE}={cookie}", "content-type": "application/json"}
    failures: list[str] = []

    status, ticket_body, _, _ = http(
        origin, "/v1/publish/ticket", method="POST",
        body=json.dumps({"game": arguments.game}).encode(), headers=headers,
    )
    if status != 200 or "ticket" not in ticket_body:
        print(f"[ship] refused at the ticket: {status} {ticket_body}", file=sys.stderr)
        return 1
    ticket = str(ticket_body["ticket"])
    print(f"ok   ticket for {arguments.game}")

    objects = [(str(row["hash"]), len(payload)) for row, (_, payload) in zip(table, entries)]
    objects.append((hashlib.sha256(manifest_object).hexdigest(), len(manifest_object)))
    status, reserved, _, _ = http(
        origin, "/v1/upload/reserve", method="POST",
        body=json.dumps({"ticket": ticket,
                         "objects": [{"hash": h, "bytes": n} for h, n in objects]}).encode(),
        headers=headers,
    )
    if status != 200:
        print(f"[ship] refused at the reservation: {status} {reserved}", file=sys.stderr)
        return 1
    slots = reserved.get("slots", [])
    present = reserved.get("present", [])
    agree(len(slots) + len(present) == len(objects),
          f"reserved {len(slots)} object(s), {len(present)} already stored", failures)

    payloads = {str(row["hash"]): payload for row, (_, payload) in zip(table, entries)}
    payloads[hashlib.sha256(manifest_object).hexdigest()] = manifest_object
    for slot in slots:
        hash_ = str(slot["hash"])
        payload = payloads[hash_]
        status, body, _, _ = http(
            origin, f"/v1/publish/objects/{hash_}", method="PUT", body=payload,
            headers={
                "x-decay-ticket": ticket,
                "x-decay-reservation": str(slot["reservation"]),
                "content-length": str(len(payload)),
                "content-type": "application/octet-stream",
            },
        )
        agree(status == 200 and body.get("bytes") == len(payload),
              f"uploaded {hash_[:12]}… ({len(payload)} B, {status} {body.get('error') or 'stored'})", failures)
        if status != 200:
            break
    if failures:
        return 1

    previous = None
    status, head_body, _, _ = http(origin, f"/v1/games/{arguments.game}/manifest")
    if status == 200 and isinstance(head_body, dict):
        previous = head_body.get("manifest")

    manifest_hash = hashlib.sha256(manifest_object).hexdigest()
    document_hash = hashlib.sha256(entries[0][1]).hexdigest()
    signing_seed = bytes.fromhex(SEED.read_text(encoding="utf-8").strip())
    status, committed, _, _ = http(
        origin, "/v1/publish/manifest", method="POST",
        body=json.dumps({
            "ticket": ticket,
            "manifest": {
                "manifest": manifest_hash,
                "document": document_hash,
                "previous": previous,
                # A base, not a directory of objects: the launcher joins `objects/<4 hex>/<60 hex>` to it.
                "mirrors": [arguments.mirror],
                "signer": anchor_hex(signing_seed),
                "signature": manifest_object[-64:].hex(),
            },
        }).encode(),
        headers=headers,
    )
    if status != 200 or committed.get("manifest") != manifest_hash:
        print(f"[ship] refused at the head: {status} {committed}", file=sys.stderr)
        return 1
    print(f"ok   head {manifest_hash[:12]}… names {committed.get('objects')} object(s)")

    status, head_body, _, _ = http(origin, f"/v1/games/{arguments.game}/manifest")
    agree(status == 200 and head_body.get("manifest") == manifest_hash,
          f"the head reads back anonymously ({status})", failures)
    agree(status == 200 and head_body.get("document") == document_hash,
          f"the head names the document {document_hash[:12]}…", failures)

    # The bytes, from the mirror the launcher will fetch them from, compared to what was signed.
    if arguments.skip_mirror_check:
        print("     mirror check skipped")
    else:
        for hash_, payload in payloads.items():
            key = f"objects/{hash_[:4]}/{hash_[4:]}"
            for attempt in range(6):
                status, _, served, _ = http(arguments.mirror, f"/{key}")
                if status == 200:
                    break
                time.sleep(2)
            agree(status == 200 and served == payload,
                  f"mirror serves {hash_[:12]}… byte for byte ({len(served)} B)", failures)

    return 0 if not failures else 1


def verb_install(arguments: argparse.Namespace) -> int:
    launcher = pathlib.Path(arguments.launcher).resolve()
    if not launcher.is_file():
        print(f"[ship] refused: {launcher} is not a launcher", file=sys.stderr)
        return 1
    result = subprocess.run(
        [str(launcher), "install", str(pathlib.Path(arguments.root).resolve()), f"--game={arguments.game}",
         f"--site={arguments.origin}"],
        capture_output=True, text=True,
    )
    output = (result.stdout + result.stderr).strip()
    print(output)
    return result.returncode


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    verbs = parser.add_subparsers(dest="verb", required=True)

    bundle = verbs.add_parser("bundle", help="build a signed bundle from a project directory")
    bundle.add_argument("--project", required=True)
    bundle.add_argument("--out", required=True)
    bundle.add_argument("--document", default=None, help="the document's file name inside the project")
    bundle.add_argument("--build", type=int, default=None, help="the bundle version; default is one past --out's own")
    bundle.add_argument("--cooker", default=str(ROOT / "decay" / "build" / "bin" / "cooker" / "release" /
                                               "decaycooker.exe"),
                        help="the cooker to run")
    bundle.set_defaults(run=verb_bundle)

    publish = verbs.add_parser("publish", help="ticket, objects, head - the product's own lane")
    publish.add_argument("--bundle", required=True)
    publish.add_argument("--game", required=True, help="the game handle or id the head belongs to")
    publish.add_argument("--origin", default="https://d8.ie")
    publish.add_argument("--mirror", default=MIRROR)
    publish.add_argument("--skip-mirror-check", action="store_true")
    publish.set_defaults(run=verb_publish)

    install = verbs.add_parser("install", help="install the published head through the launcher")
    install.add_argument("--root", required=True)
    install.add_argument("--game", required=True)
    install.add_argument("--origin", default="https://d8.ie")
    install.add_argument("--launcher", default=str(ROOT / "decay" / "build" / "bin" / "launcher" / "release" /
                                                   "decaylauncher.exe"))
    install.set_defaults(run=verb_install)

    arguments = parser.parse_args()
    return arguments.run(arguments)


if __name__ == "__main__":
    raise SystemExit(main())
