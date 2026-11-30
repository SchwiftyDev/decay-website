#!/usr/bin/env python3
"""I2's origin lane: a ticket, a reservation, the bytes, and a head that names them.

`publish_drill.py` measures the worker on its own - it is the process that holds the token and it is proved against
real R2. This is the other half: the product's own path, with the worker behind the origin.

1. `POST /v1/publish/ticket` with a fixture session - the ticket an editor's device chain would ask for;
2. `POST /v1/upload/reserve` - four objects, each claimed against the game's ceiling before a byte moves;
3. `PUT /v1/publish/objects/{hash}` once per reservation, with the ticket and the reservation id, so the origin checks
   the ticket, the claim, the declared length, streams the bytes to the worker, and commits the claim only after the
   worker stored an object whose digest is its name;
4. `POST /v1/publish/manifest` - the head moves only if every object the manifest names is present under its hash,
   and (when this deployment holds the release key) the manifest's own signature verifies against it;
5. the head is read back anonymously, and every object is fetched from `static.d8.ie` and compared byte for byte.

The manifest is a real one: a 40-byte format-8 header, an entry table over three blobs, and an Ed25519 signature over
everything before `signatureOffset`, made with `data/secrets/release-seed.txt`. A fixture that uploaded random bytes
under a hash would prove the transport and nothing about a publish.

Modes:
  --mode upload    the lane (default)
  --mode corrupt   one byte flipped: `422 hash-mismatch`, and the claim comes back (0 charged bytes)
  --mode oversize  a body over the reservation: `413 max-bytes=<reserved>`, and the claim comes back
  --mode tamper    a manifest whose signature does not verify: `422 signature-refused`, head unchanged

The site under test is started by this script against the fixture database, on 127.0.0.1:8097, so it does not touch
the live origin. The worker is started if it is not already answering. Both are stopped afterwards, and the objects
this drill wrote are deleted from R2.

    python website/scripts/publish_origin_drill.py --mode upload
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import os
import pathlib
import random
import re
import socket
import struct
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

SITE = pathlib.Path(__file__).resolve().parents[1]
ROOT = SITE.parent
sys.path.insert(0, str(SITE / "scripts"))

MAGIC = 0x4D434244
FORMAT = 8
HEADER = 40
ENTRY_BYTES = 64 * 1024
PSQL = ROOT / "data" / "pgsql" / "bin" / "psql.exe"
CAMPAIGN = "fixture-own-one"
DRILL_DATABASE = "decay_fixture_i2"
COOKIE = "__Host-decay_session"


def env_file(path: pathlib.Path) -> dict[str, str]:
    values: dict[str, str] = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if line and not line.startswith("#") and "=" in line:
            name, _, value = line.partition("=")
            values[name.strip()] = value.strip()
    return values


def psql(url: str, statement: str) -> str:
    result = subprocess.run(
        [str(PSQL), "-d", url, "-At", "-v", "ON_ERROR_STOP=1", "-c", statement],
        capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    if result.returncode != 0:
        raise SystemExit(f"psql refused: {(result.stderr or result.stdout).strip()[:400]}")
    return result.stdout.strip()


def http(base: str, path: str, *, method: str = "GET", body: bytes | None = None,
         headers: dict[str, str] | None = None) -> tuple[int, dict[str, object], bytes, dict[str, str]]:
    merged = {"user-agent": "decay-origin-drill/1"}
    merged.update(headers or {})
    request = urllib.request.Request(base.rstrip("/") + path, data=body, method=method, headers=merged)
    try:
        with urllib.request.urlopen(request, timeout=120) as response:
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


def ensure_schema(url: str) -> None:
    """Create the drill database and apply the migrations, so the lane starts from a cold machine.

    The name is fixed and its guard is the seeder's: a database whose name does not say `fixture` is never written to
    by this script, because a typo in `--url` must not put a drill's accounts into the live cluster.
    """
    name = url.rsplit("/", 1)[-1].split("?")[0]
    if not re.fullmatch(r"[a-z0-9_]+", name):
        raise SystemExit(f"FAIL {name!r} is not a database this drill can create")
    admin = url.rsplit("/", 1)[0] + "/postgres"
    exists = psql(admin, f"SELECT count(*) FROM pg_database WHERE datname = '{name}'")
    if exists != "1":
        psql(admin, f"CREATE DATABASE {name}")
    # Always: `migrate` is idempotent and this is the one place a new migration reaches the drill's database.
    binary = SITE / "target" / "debug" / "decay-web.exe"
    if not binary.exists():
        raise SystemExit(f"FAIL the origin is not built, so the drill database cannot be migrated: {binary}")
    environment = dict(os.environ)
    environment.update({
        "DECAY_CONFIG": str(ROOT / "data" / "config" / "production.toml"),
        "DECAY_DATABASE_URL": url,
        "DECAY_ENVIRONMENT": "development",
        "DECAY_EDGE_MODE": "off",
    })
    result = subprocess.run(
        [str(binary), "--config", environment["DECAY_CONFIG"], "migrate"],
        env=environment, capture_output=True, text=True, cwd=str(SITE),
    )
    if result.returncode != 0:
        raise SystemExit(f"FAIL the drill database could not be migrated: {(result.stderr or result.stdout)[-800:]}")


def last_line(output: str) -> str:
    lines = [line for line in output.splitlines() if line.strip()]
    return lines[-1] if lines else "(no output)"


def wait_port(host: str, port: int, seconds: float = 30) -> bool:
    deadline = time.time() + seconds
    while time.time() < deadline:
        try:
            with socket.create_connection((host, port), timeout=1):
                return True
        except OSError:
            time.sleep(0.25)
    return False


def manifest_bytes(entries: list[tuple[str, bytes]], sign_seed: bytes) -> bytes:
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey  # noqa: PLC0415

    body = bytearray(HEADER)
    struct.pack_into("<IIII", body, 0, MAGIC, FORMAT, 1, len(entries))
    total = 0
    for path, payload in entries:
        len_bytes = path.encode()
        body += struct.pack("<H", len(len_bytes))
        body += struct.pack("<Q", len(payload))
        body += hashlib.sha256(payload).digest()
        body += len_bytes
        total += len(payload)
    struct.pack_into("<Q", body, 16, total)
    struct.pack_into("<Q", body, 24, 0)  # aggregateHash: the site does not fold the entry list
    offset = len(body)
    struct.pack_into("<I", body, 32, offset)
    struct.pack_into("<I", body, 36, 0)
    key = Ed25519PrivateKey.from_private_bytes(sign_seed)
    signature = key.sign(bytes(body))
    return bytes(body) + signature


def read_manifest_table(raw: bytes) -> list[dict[str, object]]:
    """The entry table, walked the way `data/manifest.rs` walks it."""
    count = struct.unpack_from("<I", raw, 12)[0]
    cursor = HEADER
    table = []
    for _ in range(count):
        path_len = struct.unpack_from("<H", raw, cursor)[0]
        size = struct.unpack_from("<Q", raw, cursor + 2)[0]
        digest = raw[cursor + 10:cursor + 42]
        path = raw[cursor + 42:cursor + 42 + path_len].decode()
        table.append({"path": path, "bytes": size, "hash": digest.hex()})
        cursor += 42 + path_len
    return table


def parse_manifest_objects(raw: bytes) -> list[str]:
    """The entry hashes, walked the way `data/manifest.rs` walks them."""
    count = struct.unpack_from("<I", raw, 12)[0]
    cursor = HEADER
    out = []
    for _ in range(count):
        path_len = struct.unpack_from("<H", raw, cursor)[0]
        digest = raw[cursor + 10:cursor + 42]
        out.append(digest.hex())
        cursor += 42 + path_len
    return out


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--mode", choices=["upload", "corrupt", "oversize", "tamper", "install"],
                        default="upload")
    parser.add_argument("--bundle", default=None,
                        help="a cooked bundle directory; published instead of the synthetic fixture")
    parser.add_argument("--launcher", default=str((ROOT / "decay" / "build" / "bin" / "launcher" /
                                                   "release" / "decaylauncher.exe")))
    parser.add_argument("--url", default=f"postgres://decay@127.0.0.1:55434/{DRILL_DATABASE}")
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=8097)
    parser.add_argument("--worker", default="http://127.0.0.1:9003")
    parser.add_argument("--mirror", default="https://static.d8.ie")
    parser.add_argument("--game", default=CAMPAIGN)
    parser.add_argument("--keep", action="store_true", help="leave the objects in the bucket and the server running")
    parser.add_argument("--supervise-worker", action="store_true",
                        help="start the worker through the origin (security.publish_worker_command) and prove it is restarted")
    arguments = parser.parse_args()

    origin = f"http://{arguments.host}:{arguments.port}"
    values = env_file(SITE / ".env.cloudflare")
    from r2_client import R2  # noqa: PLC0415

    store = R2(values["R2_ENDPOINT"], values["R2_ACCESS_KEY_ID"], values["R2_SECRET_ACCESS_KEY"])

    seed_path = ROOT / "data" / "secrets" / "release-seed.txt"
    seed_hex = seed_path.read_text(encoding="utf-8").strip()
    seed = bytes.fromhex(seed_hex)
    from cryptography.hazmat.primitives import serialization  # noqa: PLC0415
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey  # noqa: PLC0415

    anchor = Ed25519PrivateKey.from_private_bytes(seed).public_key().public_bytes(
        serialization.Encoding.Raw, serialization.PublicFormat.Raw
    ).hex()

    ensure_schema(arguments.url)

    import seed_fixture  # noqa: PLC0415

    fixture = seed_fixture.seed(arguments.url, "one")
    cookie = fixture["cookie"]
    game = arguments.game or str(fixture["game"])

    workers: list[subprocess.Popen[bytes]] = []
    servers: list[subprocess.Popen[bytes]] = []
    uploaded: list[str] = []
    disagreements: list[str] = []

    def agree(condition: bool, sentence: str) -> None:
        if condition:
            print(f"ok   {sentence}")
        else:
            disagreements.append(sentence)
            print(f"FAIL {sentence}")

    try:
        worker_exe = SITE / "target" / "debug" / "decay-publish-worker.exe"
        worker_env = ROOT / "data" / "env" / "r2-publish.env"
        if arguments.supervise_worker:
            # The origin starts it, so a worker already on the port would be a worker nobody supervises and the kill
            # below would prove nothing.
            if wait_port("127.0.0.1", 9003, 1):
                # A worker left by a killed origin. It answers the off switch the origin itself uses to reclaim the port,
                # so a lane that meets one cleans up rather than failing on it.
                http("http://127.0.0.1:9003", "/shutdown", method="POST", body=b"")
                deadline = time.time() + 10
                while time.time() < deadline and wait_port("127.0.0.1", 9003, 0.2):
                    time.sleep(0.2)
                if wait_port("127.0.0.1", 9003, 0.5):
                    raise SystemExit("FAIL port 9003 is held by a worker that will not stop")
            if not worker_exe.exists():
                raise SystemExit(f"FAIL the worker is not built: {worker_exe}")
        elif not wait_port("127.0.0.1", 9003, 1):
            if not worker_exe.exists():
                raise SystemExit(f"FAIL the worker is not built: {worker_exe}")
            workers.append(subprocess.Popen(
                [str(worker_exe), "--port", "9003", "--env", str(worker_env)],
                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            ))
            if not wait_port("127.0.0.1", 9003, 20):
                raise SystemExit("FAIL the worker did not start")

        if not wait_port(arguments.host, arguments.port, 1):
            binary = SITE / "target" / "debug" / "decay-web.exe"
            if not binary.exists():
                raise SystemExit(f"FAIL the origin is not built: {binary}")
            environment = dict(os.environ)
            environment.update({
                "DECAY_CONFIG": str(ROOT / "data" / "config" / "production.toml"),
                "DECAY_DATABASE_URL": arguments.url,
                "DECAY_SERVER_BIND": f"{arguments.host}:{arguments.port}",
                "DECAY_ADMIN_BIND": f"{arguments.host}:{arguments.port + 1000}",
                "DECAY_ENVIRONMENT": "development",
                "DECAY_EDGE_MODE": "off",
                # A fixture key: the drill mints tickets through the product's own endpoint, and this is what that
                # endpoint signs with. It is not a secret and it is not the release seed.
                "DECAY_PUBLISH_KEY": base64.urlsafe_b64encode(
                    hashlib.sha256(b"i2-origin-drill-publish-key").digest()
                ).rstrip(b"=").decode(),
                "DECAY_PUBLISH_WORKER_URL": arguments.worker,
                "DECAY_RELEASE_ANCHOR": anchor,
            })
            if arguments.supervise_worker:
                # Quoted words, the supervisor's own grammar: a path with spaces stays one argv entry and no shell
                # sees the line.
                environment["DECAY_PUBLISH_WORKER_COMMAND"] = (
                    f'"{worker_exe}" --port 9003 --env "{worker_env}"'
                )
            log = open(ROOT / "tmp" / "publish-origin-drill.log", "wb")  # noqa: SIM115 - kept for the server's life
            servers.append(subprocess.Popen(
                [str(binary), "--config", environment["DECAY_CONFIG"]],
                env=environment, stdout=log, stderr=subprocess.STDOUT, cwd=str(SITE),
            ))
            if not wait_port(arguments.host, arguments.port, 40):
                raise SystemExit("FAIL the origin did not start; see tmp/publish-origin-drill.log")
            if arguments.supervise_worker:
                agree(wait_port("127.0.0.1", 9003, 30), "the origin started the worker it supervises")
                before = subprocess.run(["tasklist", "/FI", "IMAGENAME eq decay-publish-worker.exe", "/FO", "CSV", "/NH"],
                                        capture_output=True, text=True).stdout.strip()
                subprocess.run(["taskkill", "/F", "/IM", "decay-publish-worker.exe"],
                               capture_output=True, text=True)
                # The port closes with the process. Waiting for that first is what makes the next wait mean "started
                # again" rather than "was never gone".
                deadline = time.time() + 10
                while time.time() < deadline and wait_port("127.0.0.1", 9003, 0.2):
                    time.sleep(0.2)
                agree(wait_port("127.0.0.1", 9003, 45), "the origin restarted it after a kill")
                log = (ROOT / "tmp" / "publish-origin-drill.log").read_text(encoding="utf-8", errors="replace")
                agree("publish worker exited; restarting" in log,
                      f"the restart is in the origin's log ({before.splitlines()[:1]})")

                # A hard kill of the origin leaves its child running — nothing reaps a killed parent's child. The next
                # origin must adopt that port (the worker's own off switch) rather than spend its life reporting
                # `address in use`.
                servers[-1].kill()
                servers[-1].wait(timeout=10)
                deadline = time.time() + 10
                while time.time() < deadline and wait_port(arguments.host, arguments.port, 0.2):
                    time.sleep(0.2)
                restarted = open(ROOT / "tmp" / "publish-origin-drill.log", "ab")  # noqa: SIM115
                servers.append(subprocess.Popen(
                    [str(binary), "--config", environment["DECAY_CONFIG"]],
                    env=environment, stdout=restarted, stderr=subprocess.STDOUT, cwd=str(SITE),
                ))
                agree(wait_port(arguments.host, arguments.port, 40), "the origin came back after a hard kill")
                agree(wait_port("127.0.0.1", 9003, 30), "and the worker is answering again")
                log = (ROOT / "tmp" / "publish-origin-drill.log").read_text(encoding="utf-8", errors="replace")
                agree("reclaimed a publish worker left behind" in log,
                      "the reclaim of the orphaned worker is in the origin's log")

        headers = {"cookie": f"{COOKIE}={cookie}", "content-type": "application/json"}
        status, ticket_body, _, _ = http(
            origin, "/v1/publish/ticket", method="POST",
            body=json.dumps({"game": game}).encode(), headers=headers,
        )
        agree(status == 200 and "ticket" in ticket_body, f"ticket ok for {game} ({status})")
        if status != 200:
            raise SystemExit("FAIL no ticket; the rest of the lane would be meaningless")
        ticket = str(ticket_body["ticket"])

        rng = random.Random(20261130)
        if arguments.bundle:
            # A real cooked bundle: the manifest is the cooker's, signed with the release seed, and each entry is
            # the file the entry table names. This is what an install fetches, so the lane publishes what it installs.
            root = pathlib.Path(arguments.bundle)
            manifest_object = (root / "manifest.bin").read_bytes()
            table = read_manifest_table(manifest_object)
            if arguments.mode == "tamper":
                forged = bytearray(manifest_object)
                forged[HEADER + 10] ^= 0xFF
                manifest_object = bytes(forged)
            entries = [(row["path"], (root / row["path"]).read_bytes()) for row in table]
            for row, (_, payload) in zip(table, entries):
                if hashlib.sha256(payload).hexdigest() != row["hash"]:
                    raise SystemExit(f"FAIL the bundle on disk disagrees with its manifest at {row['path']}")
        else:
            entries = [
                (f"chunks/zone{index}.bin", rng.randbytes(ENTRY_BYTES))
                for index in range(3)
            ]
            manifest = manifest_bytes(entries, seed)
            if arguments.mode == "tamper":
                # Flip one byte inside the signed region: the entry table says one thing and the key said another.
                forged = bytearray(manifest)
                forged[HEADER + 10] ^= 0xFF
                manifest_object = bytes(forged)
            else:
                manifest_object = manifest

        objects = [(hashlib.sha256(payload).hexdigest(), len(payload)) for _, payload in entries]
        manifest_hash = hashlib.sha256(manifest_object).hexdigest()
        objects.append((manifest_hash, len(manifest_object)))

        status, reserved, _, _ = http(
            origin, "/v1/upload/reserve", method="POST",
            body=json.dumps({"ticket": ticket,
                             "objects": [{"hash": h, "bytes": n} for h, n in objects]}).encode(),
            headers=headers,
        )
        slots = reserved.get("slots", []) if isinstance(reserved, dict) else []
        present = reserved.get("present", []) if isinstance(reserved, dict) else []
        agree(status == 200 and len(slots) + len(present) == len(objects),
              f"reserved {len(slots)} objects ({len(present)} present)")
        if not slots:
            raise SystemExit(f"FAIL nothing was reserved: {reserved}")

        def upload(hash_: str, reservation: str, body: bytes, declared: int | None = None) -> tuple[int, dict]:
            return http(
                origin, f"/v1/publish/objects/{hash_}", method="PUT", body=body,
                headers={
                    "x-decay-ticket": ticket,
                    "x-decay-reservation": reservation,
                    "content-length": str(declared if declared is not None else len(body)),
                    "content-type": "application/octet-stream",
                },
            )[:2]

        payloads = {hashlib.sha256(payload).hexdigest(): payload for _, payload in entries}
        payloads[manifest_hash] = manifest_object

        if arguments.mode == "oversize":
            target = slots[0]
            raw = payloads[target["hash"]]
            status, body = upload(target["hash"], target["reservation"], raw + b"x", declared=len(raw) + 1)
            agree(status == 413 and f"max-bytes={len(raw)}" in str(body.get("sentence")),
                  f"413 {body.get('sentence')}")
        elif arguments.mode == "corrupt":
            target = slots[0]
            raw = bytearray(payloads[target["hash"]])
            raw[0] ^= 0xFF
            status, body = upload(target["hash"], target["reservation"], bytes(raw))
            agree(status == 422 and body.get("error") == "hash-mismatch",
                  f"422 {body.get('error')}: {body.get('sentence')}")
            charged = psql(arguments.url,
                           "SELECT count(*) FROM storage_object WHERE hash = "
                           f"'{target['hash']}'")
            held = psql(arguments.url,
                        "SELECT count(*) FROM storage_reservation WHERE id = "
                        f"'{target['reservation']}' AND released_at IS NULL")
            agree(charged == "0" and held == "0", "the claim came back and nothing was charged")
        else:
            for slot in slots:
                status, body = upload(slot["hash"], slot["reservation"], payloads[slot["hash"]])
                if status == 200:
                    uploaded.append(slot["hash"])
                agree(status == 200 and body.get("bytes") == len(payloads[slot["hash"]]),
                      f"uploaded {slot['hash'][:12]}… ({status} {body.get('error') or 'stored'})")

        if arguments.mode in {"upload", "tamper", "install"}:
            previous = None
            status, head_body, _, _ = http(origin, f"/v1/games/{game}/manifest")
            if status == 200 and isinstance(head_body, dict):
                previous = head_body.get("manifest")
            signature = manifest_object[-64:].hex()
            status, committed, _, _ = http(
                origin, "/v1/publish/manifest", method="POST",
                body=json.dumps({
                    "ticket": ticket,
                    "manifest": {
                        "manifest": manifest_hash,
                        "document": hashlib.sha256(entries[0][1]).hexdigest(),
                        "previous": previous,
                        # A base, not a directory of objects: the launcher joins `objects/<4 hex>/<60 hex>` to it,
                        # so a value ending in `/objects` would ask for `objects/objects/…`.
                        "mirrors": [arguments.mirror],
                        "signer": anchor,
                        "signature": signature,
                    },
                }).encode(),
                headers=headers,
            )
            if arguments.mode == "tamper":
                agree(status == 422 and committed.get("error") == "signature-refused",
                      f"422 {committed.get('error')}: {committed.get('sentence')}")
                status, head_body, _, _ = http(origin, f"/v1/games/{game}/manifest")
                agree(status != 200 or head_body.get("manifest") != manifest_hash,
                      "the head did not move")
            else:
                agree(status == 200 and committed.get("manifest") == manifest_hash,
                      f"committed {manifest_hash[:12]}… objects {committed.get('objects')} ({status} {committed})")

                status, head_body, _, _ = http(origin, f"/v1/games/{game}/manifest")
                agree(status == 200 and head_body.get("manifest") == manifest_hash,
                      "the head reads back anonymously")
                agree(status == 200 and head_body.get("objects") == len(entries),
                      f"the head names {head_body.get('objects')} objects")

                # Every entry, from the mirror, byte for byte, with the immutable cache header.
                for hash_, payload in [(h, payloads[h]) for h, _ in objects]:
                    key = f"objects/{hash_[:4]}/{hash_[4:]}"
                    for attempt in range(6):
                        status, _, served, response_headers = http(
                            arguments.mirror, f"/{key}", headers={"user-agent": "decay-origin-drill/1"})
                        if status == 200:
                            break
                        time.sleep(2)
                    agree(status == 200 and served == payload,
                          f"mirror 200 sha256-match {hash_[:12]}… ({len(served)} bytes)")
                    if hash_ == manifest_hash:
                        cache = next((value for name, value in response_headers.items()
                                      if name.lower() == "cache-control"), "")
                        agree("immutable" in cache, f"cache-control {cache}")

                # One row per content address, not per file: a bundle's five empty blob tables are one object here.
                ledger = psql(arguments.url,
                              "SELECT count(*) FROM storage_object WHERE game_id = "
                              f"(SELECT id FROM game WHERE handle = '{game}')")
                unique = len({hash_ for hash_, _size in objects})
                agree(int(ledger) == unique, f"the ledger holds {ledger} object(s) for the game ({unique} distinct)")

                head_objects = parse_manifest_objects(manifest_object)
                agree(sorted(head_objects) == sorted(h for h, _ in objects[:-1]),
                      "the manifest's entry table is the objects that were uploaded")

                if arguments.mode == "install":
                    # The launcher's own path, against the site that just published: a cold root fetches every
                    # object, the same root fetches none, a missing object is refused by hash, and restoring it
                    # makes the install succeed. Each is a line the launcher prints, not a file this script wrote.
                    launcher = pathlib.Path(arguments.launcher)
                    build_text = f"{int.from_bytes(manifest_object[8:12], 'little'):016x}"
                    total = len(entries)

                    def install(target: pathlib.Path) -> tuple[int, str]:
                        result = subprocess.run(
                            [str(launcher), "install", str(target), f"--game={game}", f"--site={origin}"],
                            capture_output=True, text=True,
                        )
                        return result.returncode, result.stdout + result.stderr

                    cold = pathlib.Path(tempfile.mkdtemp(prefix="decay-install-cold-"))
                    code, output = install(cold)
                    agree(code == 0 and f"installed {build_text} {total}/{total} objects" in output,
                          f"cold install: {last_line(output)}")

                    code, output = install(cold)
                    agree(code == 0 and "(warm)" in output and f"0/{total} objects" in output,
                          f"warm install: {last_line(output)}")

                    victim = entries[0]
                    victim_hash = hashlib.sha256(victim[1]).hexdigest()
                    victim_key = f"objects/{victim_hash[:4]}/{victim_hash[4:]}"
                    store.delete("decay-public", victim_key)
                    broken = pathlib.Path(tempfile.mkdtemp(prefix="decay-install-missing-"))
                    code, output = install(broken)
                    agree(code != 0 and f"missing-object {victim_hash}" in output,
                          f"missing object: {last_line(output)}")

                    store.put("decay-public", victim_key, victim[1], "application/octet-stream")
                    restored = pathlib.Path(tempfile.mkdtemp(prefix="decay-install-restored-"))
                    for _attempt in range(8):
                        code, output = install(restored)
                        if code == 0:
                            break
                        time.sleep(3)
                    agree(code == 0 and f"installed {build_text}" in output,
                          f"restored object: {last_line(output)}")
    finally:
        if not arguments.keep:
            if arguments.supervise_worker:
                # The worker is the origin's child, and the origin was killed rather than asked to stop: nothing here
                # reaped it. The production path reclaims it on the next boot (`POST /shutdown`); a drill that left it
                # running would make the next `--supervise-worker` run fail on a taken port, which is exactly what
                # happened once and is recorded in the I3 result.
                subprocess.run(["taskkill", "/F", "/IM", "decay-publish-worker.exe"],
                               capture_output=True, text=True)
            for hash_ in uploaded:
                store.delete("decay-public", f"objects/{hash_[:4]}/{hash_[4:]}")
            for server in servers:
                server.terminate()
                try:
                    server.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    server.kill()
            for worker in workers:
                worker.terminate()
                try:
                    worker.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    worker.kill()

    print(f"origin: {'PASS' if not disagreements else 'FAIL'} ({len(disagreements)} disagreement(s))")
    return 0 if not disagreements else 1


if __name__ == "__main__":
    raise SystemExit(main())
