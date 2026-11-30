#!/usr/bin/env python3
"""Put one sealed database backup in `decay-backups`, the bucket that leaves this disk.

Item 0b: a dump on the machine it backs up is not a backup. `data.bat backup` writes
`decay-<stamp>.dump.gpg`, encrypted with `data/env/backup.key`, and this script deposits that
ciphertext at `postgres/<name>` so losing `data/` does not lose the accounts. It uploads the
archive and never the key: the bucket holds bytes nobody can read without `backup.key`, which
lives somewhere else on purpose.

The credential is its own R2 token (`data/env/r2-backup.env`, `decay-backup-writer`): one
permission, `Workers R2 Storage Bucket Item Write`, scoped to this one bucket. Measured
2026-11-30: a token CANNOT be made write-only. R2's finest bucket scope is "Object Read &
Write", which also lists and deletes, so `decay-backup-writer` can read this bucket too. What it
buys is blast radius: it cannot see `decay-public`, `decay-private`, the buckets' lifecycle
rules, the zone or the Worker. Restores read the local `backups/` copies;
`cloudflare_guard.py --cloudflare` reports the newest remote object and its age.

    python scripts/upload_backup.py ../data/backups/decay-20261130-030000.dump.gpg
    python scripts/upload_backup.py <file> --dry-run

Exit 1 with a sentence on any refusal. `data.bat backup` treats that as a warning rather than a
failed backup: the local archive is still valid, it is just the only copy.
"""

from __future__ import annotations

import argparse
import os
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))

from r2_client import R2  # noqa: E402

BUCKET = "decay-backups"
PREFIX = "postgres/"
DEFAULT_ENV = ROOT.parent / "data" / "env" / "r2-backup.env"
REQUIRED = ("R2_BACKUP_ENDPOINT", "R2_BACKUP_ACCESS_KEY_ID", "R2_BACKUP_SECRET_ACCESS_KEY")


def credentials() -> dict[str, str]:
    """The write-only key, from the environment or the deployment's own env file."""
    values = {name: os.environ.get(name) for name in REQUIRED}
    if any(not value for value in values.values()) and DEFAULT_ENV.is_file():
        for line in DEFAULT_ENV.read_text(encoding="utf-8").splitlines():
            line = line.strip()
            if not line or line.startswith("#") or "=" not in line:
                continue
            name, _, value = line.partition("=")
            name = name.removeprefix("export ").strip()
            if name in REQUIRED and not values.get(name):
                values[name] = value.strip().strip('"')
    missing = [name for name, value in values.items() if not value]
    if missing:
        raise SystemExit(
            f"upload_backup: {', '.join(missing)} is not set and {DEFAULT_ENV} does not name it"
        )
    return values  # type: ignore[return-value]


def main() -> int:
    parser = argparse.ArgumentParser(description="Upload one sealed backup into decay-backups.")
    parser.add_argument("archive", help="the .dump.gpg archive data.bat backup wrote")
    parser.add_argument("--dry-run", action="store_true", help="print the target key and stop")
    args = parser.parse_args()

    archive = Path(args.archive).resolve()
    if not archive.is_file():
        raise SystemExit(f"upload_backup: {archive} does not exist")
    if archive.suffix != ".gpg":
        raise SystemExit(
            f"upload_backup: {archive.name} is not a sealed archive; a plaintext dump of every "
            "account is never uploaded"
        )
    key = PREFIX + archive.name
    size = archive.stat().st_size
    if args.dry_run:
        print(f"upload_backup: would PUT {key} ({size} bytes) to {BUCKET}")
        return 0

    values = credentials()
    r2 = R2(values["R2_BACKUP_ENDPOINT"], values["R2_BACKUP_ACCESS_KEY_ID"], values["R2_BACKUP_SECRET_ACCESS_KEY"])
    status = r2.put(BUCKET, key, archive.read_bytes(), content_type="application/octet-stream")
    if status not in (200, 201):
        raise SystemExit(f"upload_backup: PUT {key} returned HTTP {status}")
    print(f"upload_backup: {key} ({size} bytes) is in {BUCKET}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
