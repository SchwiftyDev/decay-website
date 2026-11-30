#!/usr/bin/env python3
"""I6's local lane: the artifact the edge serves, and the Worker's answer when a publish is incomplete.

The plan's lane wants nine public paths served from the map with the origin stopped. That half needs the deployed Worker;
what can be measured on this machine is everything the answer depends on:

  1. **The capture.** `decay-web render --market=empty` writes content-addressed objects and the map last. Every object's
     file name must be the sha256 of its bytes, and the map's mtime must not be older than any object it names - a map
     written first would point at bytes a killed render never wrote.
  2. **The Worker against the real capture.** The Worker's own drills read `DECAY_CAPTURE`, the directory this drill just
     rendered, so "a dead tunnel keeps `/` and `/home` and answers 503 for account paths" is a statement about the
     artifact rather than about a fixture.
  3. **The falsifier.** A map entry that names an object the bucket does not hold must serve the fallback shell with the
     page's status and `x-decay-missing`, never a blank body. That case is a test in the Worker's suite, so the drill
     fails if it disappears.

Usage:
  python website/scripts/edge_drill.py
"""

from __future__ import annotations

import argparse
import hashlib
import json
import pathlib
import shutil
import subprocess
import sys

SITE = pathlib.Path(__file__).resolve().parents[1]
ROOT = SITE.parent
BINARY = SITE / "target" / "debug" / "decay-web.exe"
WORKER = SITE / "deploy" / "cloudflare" / "worker"

disagreements = 0


def agree(condition: bool, sentence: str) -> None:
    global disagreements
    if condition:
        print(f"ok   {sentence}")
    else:
        disagreements += 1
        print(f"FAIL {sentence}")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--out", type=pathlib.Path, default=SITE / "tmp" / "i6_capture")
    arguments = parser.parse_args()

    if not BINARY.is_file():
        print(f"FAIL {BINARY.relative_to(ROOT)} is missing; run: cd website && cargo build -p decay-web --bin decay-web")
        print("edge: FAIL (1 disagreement(s))")
        return 1
    if not (WORKER / "test" / "index.test.js").is_file():
        print("FAIL the Worker's tests are missing")
        print("edge: FAIL (1 disagreement(s))")
        return 1

    shutil.rmtree(arguments.out, ignore_errors=True)
    rendered = subprocess.run([str(BINARY), "render", "--market=empty", "--out", str(arguments.out)],
                              cwd=str(SITE), capture_output=True, text=True, encoding="utf-8")
    agree(rendered.returncode == 0, f"render · {rendered.stdout.strip().splitlines()[-1] if rendered.stdout.strip() else rendered.stderr.strip()[:200]}")
    if rendered.returncode != 0:
        print(f"edge: FAIL ({disagreements} disagreement(s))")
        return 1

    site = arguments.out / "site"
    manifest_path = site / "manifest.json"
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    agree(manifest.get("version") == 1, f"the map is version 1 ({manifest.get('capture')} capture, {len(manifest['pages'])} page(s))")

    # Content addressing: a name that is not the hash of its bytes is a capture nobody can verify.
    objects = [entry for entry in site.rglob("*") if entry.is_file() and entry.name != "manifest.json"]
    mismatched = []
    for path in objects:
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        # `site/home/<sha256>.html`: the hash is the stem, and the extension is the one the Worker serves.
        if path.stem != digest:
            mismatched.append(path.relative_to(site).as_posix())
    agree(bool(objects) and not mismatched, f"every object's name is its sha256 ({len(objects)} object(s))")

    # The commit protocol: the map is the only mutable pointer and it is written last.
    newest_object = max((path.stat().st_mtime_ns for path in objects), default=0)
    agree(manifest_path.stat().st_mtime_ns >= newest_object, "the map is newer than every object it names")

    # Every object the map names exists, which is what a complete render means.
    named = [manifest["fallback"]["object"]] + [page["object"] for page in manifest["pages"]]
    missing = [key for key in named if not (arguments.out / key).is_file()]
    agree(not missing, f"the map's {len(named)} object(s) all exist")

    environment = {key: value for key, value in __import__("os").environ.items()}
    environment["DECAY_CAPTURE"] = str(arguments.out.resolve())
    tests = subprocess.run(["node", "--test", "test/index.test.js", "test/degrade.drill.test.js", "test/status.test.js"],
                           cwd=str(WORKER), capture_output=True, text=True, encoding="utf-8", env=environment)
    text = tests.stdout + tests.stderr
    agree(tests.returncode == 0, "the Worker's tests pass against the capture")
    counts = {line.split()[1]: line.split()[2] for line in text.splitlines()
              if line.startswith("# ") and len(line.split()) == 3 and line.split()[1] in ("tests", "pass", "fail")}
    agree(counts.get("fail") == "0", f"# tests {counts.get('tests', '?')} · # pass {counts.get('pass', '?')} · # fail {counts.get('fail', '?')}")
    agree("a map entry naming an absent object" in text and "ok" in text,
          "the missing-object falsifier is one of them")
    # The drift guard: the pathway exists in the source, not only in the test's fixture.
    source = (WORKER / "src" / "index.js").read_text(encoding="utf-8")
    agree("x-decay-missing" in source, "the Worker names the missing object in its answer")

    if disagreements != 0:
        print(f"edge: FAIL ({disagreements} disagreement(s))")
        if tests.returncode != 0:
            print(text[-1200:])
        return 1
    print("edge: PASS (0 disagreement(s))")
    return 0


if __name__ == "__main__":
    sys.exit(main())
