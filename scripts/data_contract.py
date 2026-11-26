#!/usr/bin/env python3
"""The `/data` contract: the machine's cluster, config and env against the code that reads them.

Nothing in the tree checked the three files an operator actually edits —
`data/config/production.toml`, `data/env/decay.env` and the migration directory —
against the binary that consumes them. Each has a failure mode that only shows at
startup, in production, after a restart:

- a TOML key the structs do not know (`deny_unknown_fields`) refuses to boot;
- a `DECAY_*` variable outside the allowlist refuses to boot, and a platform
  signing key named like one is refused by deliberate policy;
- a migration file newer than `_sqlx_migrations` means the schema the code
  expects is not the schema the database has.

The strongest check is not a re-implementation of those rules: it is the binary
itself. `decay-web check` loads the real config, applies the real allowlist and
runs every network-free invariant, then exits. This lane runs that command with
the real env file loaded, and proves the check can fail by running it again with
one unknown `DECAY_*` key injected into the child's environment.

No value is ever printed. The env file is read for its key names and parsed into
the child's environment only; a failure quotes the binary's own message, which
names keys and never contents.

Usage:
  python scripts/data_contract.py --check
  python scripts/data_contract.py --check --binary ../website/target/debug/decay-web.exe
"""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
from pathlib import Path

SITE = Path(__file__).resolve().parents[1]
REPO = SITE.parent
DATA = REPO / "data"
DEFAULT_CONFIG = DATA / "config" / "production.toml"
DEFAULT_ENV = DATA / "env" / "decay.env"
MIGRATIONS = SITE / "migrations"
CONFIG_RS = SITE / "crates" / "decay-web" / "src" / "config.rs"
PG_BIN = DATA / "pgsql" / "bin"

ALLOWED_BLOCK = re.compile(r"const ALLOWED:\s*&\[&str\]\s*=\s*&\[(.*?)\];", re.S)
ALLOWED_KEY = re.compile(r'"([A-Z][A-Z0-9_]*)"')
ENV_LINE = re.compile(r"^\s*(?:export\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.*)$")
URL = re.compile(r"^postgres(?:ql)?://(?:(?P<user>[^:@/]+)(?::[^@]*)?@)?(?P<host>[^:/]+)(?::(?P<port>\d+))?/(?P<db>[^?]+)")
MIGRATION_FILE = re.compile(r"^(\d{4})_.*\.sql$")


class Contract(Exception):
    pass


def env_keys(path: Path) -> tuple[list[str], dict[str, str]]:
    if not path.is_file():
        raise Contract(f"{path} is missing; the origin cannot start without it")
    keys: list[str] = []
    values: dict[str, str] = {}
    for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        match = ENV_LINE.match(line)
        if match is None:
            continue
        key, value = match.group(1), match.group(2).strip().strip('"').strip("'")
        keys.append(key)
        values[key] = value
    if not keys:
        raise Contract(f"{path} declares no keys at all")
    return keys, values


def allowlist() -> list[str]:
    text = CONFIG_RS.read_text(encoding="utf-8", errors="replace")
    match = ALLOWED_BLOCK.search(text)
    if match is None:
        raise Contract(f"{CONFIG_RS.relative_to(REPO).as_posix()} no longer declares the environment allowlist")
    keys = ALLOWED_KEY.findall(match.group(1))
    if not keys:
        raise Contract("the environment allowlist parsed to zero keys")
    return keys


def binary(explicit: str | None) -> Path:
    if explicit:
        path = Path(explicit)
        if not path.is_absolute():
            path = SITE / path
        if not path.is_file():
            raise Contract(f"{path} is not a file")
        return path
    for candidate in ("release", "debug"):
        path = SITE / "target" / candidate / "decay-web.exe"
        if path.is_file():
            return path
    raise Contract("no decay-web binary under website/target; build one with `cargo build -p decay-web`")


def run_check(binary_path: Path, config: Path, env: dict[str, str]) -> tuple[int, str]:
    child_env = {key: value for key, value in os.environ.items() if not key.startswith("DECAY_")}
    child_env.update(env)
    result = subprocess.run(
        [str(binary_path), "--config", str(config), "check"],
        cwd=str(SITE), env=child_env, capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    return result.returncode, (result.stdout + result.stderr).strip()


def database_url(values: dict[str, str], config: Path) -> str:
    """The env file may override the URL; otherwise `[database] url` in the TOML owns it.

    The value is never printed, only parsed, because it may carry a password.
    """
    for key in ("DECAY_DATABASE_URL", "DATABASE_URL"):
        if values.get(key):
            return values[key]
    try:
        import tomllib

        with config.open("rb") as stream:
            document = tomllib.load(stream)
    except (OSError, ValueError) as problem:
        raise Contract(f"cannot read {config.name} as TOML: {problem}") from problem
    url = (document.get("database") or {}).get("url")
    if not isinstance(url, str) or not url:
        raise Contract("neither the env file nor the TOML names a database URL, so migration parity cannot be read")
    return url


def applied_migrations(values: dict[str, str], config: Path) -> int:
    url = database_url(values, config)
    match = URL.match(url)
    if match is None:
        raise Contract("the database URL in the env file is not a postgres:// URL")
    psql = PG_BIN / "psql.exe"
    if not psql.is_file():
        raise Contract(f"{psql} is missing; the drill reads migration state with the cluster's own client")
    result = subprocess.run(
        [
            str(psql), "-h", match.group("host"), "-p", match.group("port") or "5432",
            "-U", match.group("user") or "decay", "-d", match.group("db"),
            "-tA", "-c", "SELECT coalesce(max(version), 0) FROM _sqlx_migrations",
        ],
        capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    if result.returncode != 0:
        raise Contract(
            "cannot read _sqlx_migrations: " + (result.stderr or result.stdout).strip().splitlines()[0][:200]
        )
    return int(result.stdout.strip() or "0")


def newest_backup() -> Path | None:
    folder = DATA / "backups"
    if not folder.is_dir():
        return None
    dumps = sorted(folder.glob("*.dump"), key=lambda p: (p.stat().st_mtime, p.name))
    return dumps[-1] if dumps else None


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description="Check the /data files against the code that reads them.")
    parser.add_argument("--check", action="store_true", required=True)
    parser.add_argument("--config", default=str(DEFAULT_CONFIG))
    parser.add_argument("--env", default=str(DEFAULT_ENV))
    parser.add_argument("--binary", default=None)
    args = parser.parse_args(argv)

    try:
        config = Path(args.config)
        keys, values = env_keys(Path(args.env))
        allowed = allowlist()

        unknown = [key for key in keys if key.startswith("DECAY_") and key not in allowed]
        if unknown:
            print(f"FAIL data_contract: {len(unknown)} env key(s) the origin refuses at startup")
            for key in unknown:
                print(f"  {key} is not in config.rs's allowlist; the origin exits with 'unknown environment variable'")
            return 1

        binary_path = binary(args.binary)

        # Teeth first: the same command with one unknown key must refuse. If it
        # does not, the clean run below proves nothing about the allowlist.
        torn = dict(values)
        torn["DECAY_DRILL_UNKNOWN_KEY"] = "1"
        rc, output = run_check(binary_path, config, torn)
        if rc == 0 or "unknown environment variable" not in output:
            print(
                "FAIL data_contract: injecting DECAY_DRILL_UNKNOWN_KEY did not make the origin refuse, "
                f"so the allowlist check is untested (rc={rc})"
            )
            first = output.splitlines()[0] if output else "no output"
            print(f"  the binary said: {first[:200]}")
            return 1
        print("PASS data_contract: an injected unknown DECAY_ key is refused by name, so the allowlist has teeth")

        rc, output = run_check(binary_path, config, values)
        if rc != 0 or "configuration ok" not in output:
            print(f"FAIL data_contract: {config} did not validate (rc={rc})")
            for line in output.splitlines()[:6]:
                print(f"  {line[:240]}")
            return 1

        files = sorted(MIGRATIONS.glob("*.sql"))
        numbers = []
        for path in files:
            match = MIGRATION_FILE.match(path.name)
            if match is None:
                print(f"FAIL data_contract: {path.name} is not NNNN_name.sql, so its order is guesswork")
                return 1
            numbers.append(int(match.group(1)))
        if numbers != list(range(1, len(numbers) + 1)):
            print(f"FAIL data_contract: migration numbers are not 1..{len(numbers)} ({numbers})")
            return 1
        applied = applied_migrations(values, config)
        if applied != len(numbers):
            print(
                f"FAIL data_contract: {len(numbers)} migration file(s) exist but _sqlx_migrations is at {applied}; "
                "the database schema is not the one this tree expects"
            )
            return 1

        dump = newest_backup()
        if dump is None:
            print("FAIL data_contract: data/backups holds no .dump; recovery has nothing to restore")
            return 1

        print(
            f"PASS data_contract: {Path(args.config).name} validates with {len(values)} env key(s) "
            f"(all inside the {len(allowed)}-key allowlist), {applied} of {len(numbers)} migration(s) applied, "
            f"newest backup {dump.name} ({dump.stat().st_size} bytes)"
        )
        return 0
    except Contract as problem:
        print(f"FAIL data_contract: {problem}")
        return 2


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
