#!/usr/bin/env python3
"""Publish a rendered capture into R2, which is the edge's page store and nothing else.

`decay-public` is the only bucket this script writes. `decay-private` and
`decay-backups` carry a zero cap in `spec/cloudflare.toml`, so the guard refuses
an object in either: account rows, sessions and dumps stay in
`E:/Projects/idk/data` on the origin machine. A dump held by the same vendor that
serves the edge is not an off-machine copy, which is why none goes here.

Objects are content-addressed, so re-publishing unchanged pages overwrites the
same keys instead of growing the bucket. The manifest is written **last**: a
Worker reading it mid-publish never names an object that is not there yet. Stale
`site/` objects from an older render are pruned after the manifest lands, for the
same reason. A future `releases/` or `docs/` object in the same bucket is not
stale; it simply is not part of this capture.

    python scripts/publish_site.py              # render, check caps, print the plan
    python scripts/publish_site.py --apply      # upload, prune, read the manifest back
    python scripts/publish_site.py --no-render  # publish an existing capture
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))

from cloudflare_guard import GuardError, bucket_caps  # noqa: E402
from r2_client import R2  # noqa: E402

BUCKET = "decay-public"
MANIFEST_KEY = "site/manifest.json"


def client() -> R2:
    endpoint = os.environ.get("R2_ENDPOINT")
    access_key = os.environ.get("R2_ACCESS_KEY_ID")
    secret_key = os.environ.get("R2_SECRET_ACCESS_KEY")
    missing = [
        name
        for name, value in (
            ("R2_ENDPOINT", endpoint),
            ("R2_ACCESS_KEY_ID", access_key),
            ("R2_SECRET_ACCESS_KEY", secret_key),
        )
        if not value
    ]
    if missing:
        raise GuardError(f"missing credentials in the environment: {', '.join(missing)}")
    return R2(endpoint, access_key, secret_key)


def capture_objects(capture: Path) -> tuple[dict[str, Path], dict]:
    manifest = json.loads((capture / MANIFEST_KEY).read_text(encoding="utf-8"))
    objects: dict[str, Path] = {}
    for entry in list(manifest["pages"]) + [manifest["fallback"]]:
        key = entry["object"]
        path = capture / key
        if not path.is_file():
            raise GuardError(f"manifest names {key}, which is not in {capture}")
        objects[key] = path
    return objects, manifest


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dir", default="tmp/capture", help="capture directory")
    parser.add_argument("--apply", action="store_true", help="upload instead of printing the plan")
    parser.add_argument("--render", dest="render", action="store_true", default=True)
    parser.add_argument("--no-render", dest="render", action="store_false")
    parser.add_argument("--no-prune", dest="prune", action="store_false", default=True)
    args = parser.parse_args()

    try:
        capture = (ROOT / args.dir).resolve()
        if args.render:
            completed = subprocess.run(
                [
                    "cargo",
                    "run",
                    "-q",
                    "-p",
                    "decay-web",
                    "--",
                    "render",
                    "--catalogue",
                    "empty",
                    "--out",
                    str(capture),
                ],
                cwd=ROOT,
                check=False,
            )
            if completed.returncode != 0:
                raise GuardError("render failed; nothing was uploaded")

        objects, manifest = capture_objects(capture)
        total = sum(path.stat().st_size for path in objects.values())
        cap = bucket_caps()[BUCKET]
        if len(objects) > cap["objects"]:
            raise GuardError(f"{len(objects)} objects, cap {cap['objects']} for {BUCKET}")
        if total > cap["bytes"]:
            raise GuardError(f"{total} bytes, cap {cap['bytes']} for {BUCKET}")

        print(
            f"capture: {manifest['capture']}, {len(manifest['pages'])} pages + 1 fallback, "
            f"{len(objects)} objects, {total} bytes "
            f"(cap {cap['objects']} objects / {cap['bytes']} bytes)"
        )

        r2 = client()

        if not args.apply:
            print(f"plan: would PUT {len(objects) + 1} objects to {BUCKET}, manifest last")
            print("plan: pass --apply to upload")
            return 0

        for key in sorted(objects):
            status = r2.put(BUCKET, key, objects[key].read_bytes())
            if status not in (200, 201):
                raise GuardError(f"PUT {key} failed with HTTP {status}")
        status = r2.put(BUCKET, MANIFEST_KEY, (capture / MANIFEST_KEY).read_bytes())
        if status not in (200, 201):
            raise GuardError(f"PUT {MANIFEST_KEY} failed with HTTP {status}")
        print(f"uploaded: {len(objects) + 1} objects to {BUCKET}")

        if args.prune:
            live = set(objects) | {MANIFEST_KEY}
            stale = [key for key in r2.keys(BUCKET) if key.startswith("site/") and key not in live]
            for key in stale:
                if r2.delete(BUCKET, key) not in (200, 204):
                    raise GuardError(f"DELETE {key} failed")
            print(f"pruned: {len(stale)} stale objects")

        status, body = r2.get(BUCKET, MANIFEST_KEY)
        if status != 200:
            raise GuardError(f"read back of {MANIFEST_KEY} returned HTTP {status}")
        local = (capture / MANIFEST_KEY).read_bytes()
        if body != local:
            raise GuardError("the manifest read back does not match the rendered manifest")
        print(f"verified: {MANIFEST_KEY} reads back byte-identical ({len(local)} bytes)")

        # Every object, not just the manifest: a Worker serves `bucket.get(key)` directly, so
        # "the bytes are in R2" is only true if each key reads back the bytes it names.
        wrong = []
        for key, path in sorted(objects.items()):
            status, body = r2.get(BUCKET, key)
            if status != 200 or body != path.read_bytes():
                wrong.append(key)
        if wrong:
            raise GuardError(
                f"{len(wrong)} objects did not read back: {', '.join(wrong[:3])}"
            )
        print(f"verified: {len(objects)} objects read back byte-identical")
        return 0
    except GuardError as error:
        print(f"PUBLISH: FAIL: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
