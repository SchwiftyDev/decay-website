#!/usr/bin/env python3
"""Run the database-backed rollback test the way `check.bat` runs cargo.

`cargo test` from the repository root cannot link: the MSVC toolchain lives in the environment
`scripts/env.bat` builds, and check.bat calls it before every cargo command. This wrapper calls the same
file, from the same directory, so the lane log records the test rather than a missing linker.

Usage:
  TEST_POSTGRES_URL=postgres://decay@127.0.0.1:55434/decay_test_rollback \\
      python website/scripts/manifest_rollback_lane.py
"""

from __future__ import annotations

import os
import pathlib
import subprocess
import sys

SITE = pathlib.Path(__file__).resolve().parents[1]


def main() -> int:
    if not os.environ.get("TEST_POSTGRES_URL", "").strip():
        # A skipped database test is not a pass, and this file exists to produce a passing log.
        print("FAIL manifest_rollback_lane: TEST_POSTGRES_URL is unset")
        return 1
    command = f'call "{SITE / "scripts" / "env.bat"}" && cargo test -p decay-web --test manifest_rollback'
    # One string through the shell: `cmd /c` mangles a quoted argument that is passed as its own argv entry.
    result = subprocess.run(
        command,
        shell=True,
        cwd=str(SITE),
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    return result.returncode


if __name__ == "__main__":
    sys.exit(main())
