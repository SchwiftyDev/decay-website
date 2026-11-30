#!/usr/bin/env python3
"""I2's lane: bytes on the wire, through the worker that holds the token, read back from the mirror.

The drill proves five things and names each:

- the worker accepts an object whose bytes hash to its name (`uploaded N`);
- the same object is refused when one byte changes (`422 hash-mismatch`);
- an object over the cap is refused with the number (`413 max-bytes=...`);
- every object it accepted is present in R2 and served by `static.d8.ie` byte for byte (`mirror 200 sha256-match`);
- the object carries `cache-control: public, max-age=31536000, immutable`, which is what makes a repeated install a
  cache hit rather than a second Class B operation.

It cleans up after itself: the objects it wrote are deleted through the same credentials the deploy scripts use. A
drill that leaves bytes in the bucket is a drill that changes what it measures.

Usage:
  python website/scripts/publish_drill.py --worker http://127.0.0.1:9003 --bytes 1048576
"""

from __future__ import annotations

import argparse
import hashlib
import json
import pathlib
import random
import sys
import urllib.error
import urllib.request

SITE = pathlib.Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SITE / "scripts"))

CAP = 4 * 1024 * 1024


def env_file(path: pathlib.Path) -> dict[str, str]:
    values: dict[str, str] = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if line and not line.startswith("#") and "=" in line:
            name, _, value = line.partition("=")
            values[name.strip()] = value.strip()
    return values


def call(request: urllib.request.Request) -> tuple[int, dict[str, object]]:
    try:
        with urllib.request.urlopen(request, timeout=60) as response:
            body = response.read()
            try:
                return response.status, json.loads(body)
            except json.JSONDecodeError:
                return response.status, {"body": body.decode("utf-8", "replace")}
    except urllib.error.HTTPError as error:
        body = error.read()
        try:
            return error.code, json.loads(body)
        except json.JSONDecodeError:
            return error.code, {"body": body.decode("utf-8", "replace")}


def mirror_get(url: str) -> tuple[int, bytes, str]:
    request = urllib.request.Request(url)
    # Cloudflare answers `error code: 1010` to urllib's default agent on the R2 custom domain. The launcher sends its own
    # name; the drill does the same, because a client that refuses to say who it is is a client the edge is right to
    # treat as a scanner.
    request.add_header("user-agent", "decay-publish-drill/1")
    try:
        with urllib.request.urlopen(request, timeout=60) as response:
            return response.status, response.read(), response.headers.get("cache-control", "")
    except urllib.error.HTTPError as error:
        return error.code, error.read(), ""


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--worker", default="http://127.0.0.1:9003")
    parser.add_argument("--mirror", default="https://static.d8.ie")
    parser.add_argument("--bytes", type=int, default=1024 * 1024, help="fixture size")
    parser.add_argument("--keep", action="store_true", help="leave the objects in the bucket")
    arguments = parser.parse_args()

    values = env_file(SITE / ".env.cloudflare")
    from r2_client import R2  # noqa: PLC0415 - the deploy scripts' own signer, not a second one

    store = R2(
        values["R2_ENDPOINT"],
        values["R2_ACCESS_KEY_ID"],
        values["R2_SECRET_ACCESS_KEY"],
    )

    fixture = random.Random(20261130).randbytes(arguments.bytes)
    digest = hashlib.sha256(fixture).hexdigest()
    uploaded: list[str] = []
    failures = 0

    try:
        code, body = call(
            urllib.request.Request(
                f"{arguments.worker}/objects/{digest}",
                data=fixture,
                method="PUT",
                headers={
                    "content-length": str(len(fixture)),
                    "x-decay-allowed-bytes": str(CAP),
                    "content-type": "application/octet-stream",
                },
            )
        )
        if code == 200 and body.get("stored") is True and body.get("bytes") == len(fixture):
            uploaded.append(digest)
            print(f"ok   uploaded {len(fixture)} bytes as {digest[:12]}… ({body.get('key')})")
        else:
            failures += 1
            print(f"FAIL upload answered {code}: {body}")

        # The same bytes again: content addressing means this is the same object, and the answer says `stored: false`.
        code, body = call(
            urllib.request.Request(
                f"{arguments.worker}/objects/{digest}",
                data=fixture,
                method="PUT",
                headers={"content-length": str(len(fixture)), "x-decay-allowed-bytes": str(CAP)},
            )
        )
        if code == 200 and body.get("stored") is False and body.get("present") is True:
            print("ok   second upload is present, not stored (dedupe is the name)")
        else:
            failures += 1
            print(f"FAIL second upload answered {code}: {body}")

        corrupt = bytearray(fixture)
        corrupt[0] ^= 0xFF
        code, body = call(
            urllib.request.Request(
                f"{arguments.worker}/objects/{digest}",
                data=bytes(corrupt),
                method="PUT",
                headers={"content-length": str(len(corrupt)), "x-decay-allowed-bytes": str(CAP)},
            )
        )
        if code == 422 and body.get("error") == "hash-mismatch" and digest in str(body.get("sentence")):
            print("ok   422 hash-mismatch names the expected digest")
        else:
            failures += 1
            print(f"FAIL corrupted upload answered {code}: {body}")

        code, body = call(
            urllib.request.Request(
                f"{arguments.worker}/objects/{hashlib.sha256(b'x').hexdigest()}",
                data=b"x",
                method="PUT",
                headers={"content-length": "1", "x-decay-allowed-bytes": "0"},
            )
        )
        if code == 413 and "max-bytes=0" in str(body.get("sentence")):
            print(f"ok   413 {body.get('sentence')}")
        else:
            failures += 1
            print(f"FAIL oversize upload answered {code}: {body}")

        key = f"objects/{digest[:4]}/{digest[4:]}"
        code, payload = store.get("decay-public", key) if uploaded else (0, b"")
        if code == 200 and payload == fixture:
            print(f"ok   r2 holds the object byte for byte ({len(payload)} bytes)")
        else:
            failures += 1
            print(f"FAIL r2 read answered {code}")

        status, served, cache = (0, b"", "")
        for attempt in range(6):
            status, served, cache = mirror_get(f"{arguments.mirror}/{key}")
            if status == 200:
                break
            # A new object is visible through the custom domain within seconds; R2's own edge has to learn it first.
            import time

            time.sleep(5)
        if status == 200 and served == fixture:
            print(f"ok   mirror 200 sha256-match ({len(served)} bytes)")
        else:
            failures += 1
            print(f"FAIL mirror answered {status} after retries")
        if "immutable" in cache and "max-age=31536000" in cache:
            print(f"ok   cache-control {cache}")
        else:
            failures += 1
            print(f"FAIL cache-control is {cache!r}")
    finally:
        if not arguments.keep:
            for hash_ in uploaded:
                deleted = store.delete("decay-public", f"objects/{hash_[:4]}/{hash_[4:]}")
                print(f"ok   deleted {hash_[:12]}… ({deleted})")

    print(f"drill: {'PASS' if failures == 0 else 'FAIL'} ({failures} disagreement(s))")
    return 0 if failures == 0 else 1


if __name__ == "__main__":
    raise SystemExit(main())
