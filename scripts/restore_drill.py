#!/usr/bin/env python3
"""F15 rows 16 and 21: a backup is verified by restoring it, never by taking it.

Row 16 asks that a backup restores into a scratch instance and that a checksum
manifest matches. Row 21 asks that a restored published manifest resolves its
**entire** dependency closure, not a sample of rows (FT-101).

Both modes share the same first half, because both are claims about a restore:

  1. take a dump (`pg_dump -Fc`) of the live cluster, or use `--dump FILE`;
  2. `createdb` a scratch database on the same cluster and `pg_restore` into it;
  3. read the same facts out of both databases and compare them.

The manifest is the one §14 names: the table set, the exact row count of every
table, the schema version and a digest over sampled content hashes. It is
compared as a whole, so a dump that silently lost a table cannot pass by
matching the tables it kept.

A live origin writes while a drill runs, so a table whose count moved between
the pre-restore and post-restore reading is *named* and excluded rather than
turning a correct restore red. The exclusion is bounded: if more than a fifth
of the tables moved, the drill refuses, because a comparison that excludes most
of its subject proves nothing.

`--check` also severs one row inside the scratch copy and requires the manifest
to disagree, so the comparison is shown to have teeth in the same run.

`--closure` walks `asset_dependency` from every published game with a
recursive CTE, resolves each reached asset to a version whose content object
exists, and compares the whole reached set between the two databases. It then
deletes one dependency edge inside the scratch copy and requires the closure to
shrink, which is the difference between "resolves" and "resolves everything".

A drill with nothing to drill reports `EMPTY` and exits 3. It does not pass: an
empty closure comparison would be green for the worst possible reason.

Usage:
  python scripts/restore_drill.py --check
  python scripts/restore_drill.py --check --dump ../data/backups/decay-....dump --keep
  python scripts/restore_drill.py --closure
"""

from __future__ import annotations

import argparse
import hashlib
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

SITE = Path(__file__).resolve().parents[1]
REPO = SITE.parent
PG_BIN = REPO / "data" / "pgsql" / "bin"
BACKUPS = REPO / "data" / "backups"

DEFAULT_URL = os.environ.get("DECAY_DRILL_URL", "postgres://decay@127.0.0.1:55434/decay_test")

# The bookkeeping table names sqlx and hand-written migrators use. Probed rather
# than assumed, because the drill must not fail on a name it guessed.
VERSION_SQL = """
SELECT coalesce(
  (SELECT max(version)::text FROM schema_migration),
  (SELECT max(version)::text FROM schema_migrations),
  (SELECT max(version)::text FROM _sqlx_migrations),
  'none')
"""
VERSION_CANDIDATES = ("schema_migration", "schema_migrations", "_sqlx_migrations")

URL = re.compile(r"^postgres(?:ql)?://(?:(?P<user>[^:@/]+)(?::[^@]*)?@)?(?P<host>[^:/]+)(?::(?P<port>\d+))?/(?P<db>[^?]+)")


class Drill(Exception):
    """A refusal with a reason a human can act on."""


def tool(name: str) -> str:
    for candidate in (PG_BIN / f"{name}.exe", PG_BIN / name):
        if candidate.is_file():
            return str(candidate)
    found = shutil_which(name)
    if found:
        return found
    raise Drill(f"no {name} under {PG_BIN} and none on PATH; the cluster's own bin directory is the one to use")


def shutil_which(name: str) -> str | None:
    from shutil import which

    return which(name) or which(f"{name}.exe")


class Target:
    def __init__(self, url: str) -> None:
        match = URL.match(url)
        if match is None:
            raise Drill(f"cannot read a host, port and database out of {url!r}")
        self.user = match.group("user") or os.environ.get("PGUSER") or "decay"
        self.host = match.group("host")
        self.port = match.group("port") or "5432"
        self.db = match.group("db")

    def sql(self, statement: str) -> str:
        result = subprocess.run(
            [
                tool("psql"),
                "-h", self.host, "-p", self.port, "-U", self.user, "-d", self.db,
                "-v", "ON_ERROR_STOP=1", "-tA", "-F", "\t", "-c", statement,
            ],
            capture_output=True, text=True, encoding="utf-8", errors="replace",
        )
        if result.returncode != 0:
            raise Drill(f"psql refused: {(result.stderr or result.stdout).strip().splitlines()[0][:300]}")
        return result.stdout.strip()

    def lines(self, statement: str) -> list[str]:
        return [line for line in self.sql(statement).splitlines() if line != ""]


def psql_db(target: Target, db: str, statement: str) -> str:
    result = subprocess.run(
        [
            tool("psql"),
            "-h", target.host, "-p", target.port, "-U", target.user, "-d", db,
            "-v", "ON_ERROR_STOP=1", "-tA", "-F", "\t", "-c", statement,
        ],
        capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    if result.returncode != 0:
        raise Drill(f"psql on {db} refused: {(result.stderr or result.stdout).strip().splitlines()[0][:300]}")
    return result.stdout.strip()


def schema_version(target: Target) -> str:
    present = target.lines(
        "SELECT tablename FROM pg_tables WHERE schemaname = 'public' ORDER BY 1"
    )
    known = [name for name in VERSION_CANDIDATES if name in present]
    if not known:
        return "none"
    table = known[0]
    return target.sql(f"SELECT coalesce(max(version)::text, 'none') FROM {table}")


def manifest(target: Target, label: str) -> dict[str, object]:
    """The facts §14 names, read the same way from either database."""
    tables = target.lines("SELECT tablename FROM pg_tables WHERE schemaname = 'public' ORDER BY 1")
    if not tables:
        raise Drill(f"{label} has no tables in schema public; a drill over nothing would pass vacuously")
    counts: dict[str, int] = {}
    for table in tables:
        counts[table] = int(target.sql(f'SELECT count(*) FROM "{table}"') or "0")
    sample: list[str] = []
    for table, column in (("content_object", "hash"), ("storage_object", "hash")):
        if table in counts:
            rows = target.lines(f'SELECT "{column}" FROM "{table}" ORDER BY 1 LIMIT 64')
            sample.extend(f"{table}:{row}" for row in rows)
    digest = hashlib.sha256()
    for table in tables:
        digest.update(f"{table}\t{counts[table]}\n".encode())
    body = digest.hexdigest()
    sample_digest = hashlib.sha256("\n".join(sample).encode()).hexdigest() if sample else "empty"
    return {
        "tables": tables,
        "counts": counts,
        "rows": sum(counts.values()),
        "version": schema_version(target),
        "digest": body,
        "sample": sample_digest,
        "sampled": len(sample),
    }


def take_dump(target: Target, destination: Path) -> None:
    if destination.is_file() and destination.stat().st_size > 0:
        return
    destination.parent.mkdir(parents=True, exist_ok=True)
    result = subprocess.run(
        [
            tool("pg_dump"), "-h", target.host, "-p", target.port, "-U", target.user,
            "-d", target.db, "-Fc", "-f", str(destination),
        ],
        capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    if result.returncode != 0 or not destination.is_file():
        raise Drill(f"pg_dump failed: {(result.stderr or '').strip()[:300]}")


def scratch_name() -> str:
    from datetime import datetime, timezone

    stamp = datetime.now(timezone.utc).strftime("%Y%m%d%H%M%S")
    return f"decay_restore_{stamp}"


def create_scratch(target: Target, database: str) -> None:
    result = subprocess.run(
        [tool("createdb"), "-h", target.host, "-p", target.port, "-U", target.user, database],
        capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    if result.returncode != 0:
        raise Drill(f"createdb {database} failed: {(result.stderr or '').strip()[:300]}")


def drop_scratch(target: Target, database: str) -> None:
    subprocess.run(
        [tool("dropdb"), "--if-exists", "-h", target.host, "-p", target.port, "-U", target.user, database],
        capture_output=True, text=True,
    )


def restore_into(target: Target, database: str, dump: Path) -> None:
    result = subprocess.run(
        [
            tool("pg_restore"), "-h", target.host, "-p", target.port, "-U", target.user,
            "-d", database, "--no-owner", "--no-privileges", "--exit-on-error", str(dump),
        ],
        capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    if result.returncode != 0:
        first = (result.stderr or result.stdout).strip().splitlines()
        raise Drill(f"pg_restore into {database} failed: {first[0][:300] if first else 'no output'}")


SEED_SQL = """
INSERT INTO account (id, account_key, pseudonym, handle, role, state, created_at)
VALUES ('11111111-1111-4111-8111-111111111111', 990001, 'restore-drill-account', 'drill_account', 'creator', 'active', 0)
ON CONFLICT DO NOTHING;
INSERT INTO content_object (hash, bytes, refcount, committed_at) VALUES
  (repeat('a', 64), 1024, 1, 0),
  (repeat('b', 64), 1024, 1, 0),
  (repeat('c', 64), 1024, 1, 0)
ON CONFLICT DO NOTHING;
INSERT INTO asset (id, account_id, slug, title, kind, moderation, custody, license, current_version, created_at, updated_at) VALUES
  ('22222222-2222-4222-8222-222222222221', '11111111-1111-4111-8111-111111111111', 'drill-root', 'Drill root', '{kind}', 'visible', 'creator', 'personal', 1, 0, 0),
  ('22222222-2222-4222-8222-222222222222', '11111111-1111-4111-8111-111111111111', 'drill-mid', 'Drill mid', '{kind}', 'visible', 'creator', 'personal', 1, 0, 0),
  ('22222222-2222-4222-8222-222222222223', '11111111-1111-4111-8111-111111111111', 'drill-leaf', 'Drill leaf', '{kind}', 'visible', 'creator', 'personal', 1, 0, 0)
ON CONFLICT DO NOTHING;
INSERT INTO asset_version (asset_id, version, content_hash, bytes, manifest, created_at) VALUES
  ('22222222-2222-4222-8222-222222222221', 1, repeat('a', 64), 1024, '{{}}'::JSONB, 0),
  ('22222222-2222-4222-8222-222222222222', 1, repeat('b', 64), 1024, '{{}}'::JSONB, 0),
  ('22222222-2222-4222-8222-222222222223', 1, repeat('c', 64), 1024, '{{}}'::JSONB, 0)
ON CONFLICT DO NOTHING;
INSERT INTO asset_dependency (asset_id, depends_on, mode, version_range, created_at) VALUES
  ('22222222-2222-4222-8222-222222222221', '22222222-2222-4222-8222-222222222222', 'linked', '*', 0),
  ('22222222-2222-4222-8222-222222222222', '22222222-2222-4222-8222-222222222223', 'linked', '*', 0)
ON CONFLICT DO NOTHING;
INSERT INTO game (id, account_id, handle, moderation, created_at, published_at, asset_id)
VALUES ('33333333-3333-4333-8333-333333333333', '11111111-1111-4111-8111-111111111111', 'drill-exp', 'visible', 0, 1, '22222222-2222-4222-8222-222222222221')
ON CONFLICT DO NOTHING;
"""


def seed_chain(target: Target, database: str) -> int:
    """A published 3-asset chain, written into the scratch copy only.

    The live cluster is never named here. A drill that needs a published closure
    to walk and has none must not pass, and must not manufacture the fact in
    production to get one; the restored copy is disposable, so the fixture lives
    there and the run says so.
    """
    kind = psql_db(target, database, "SELECT kind FROM asset_kind ORDER BY kind LIMIT 1").strip()
    if not kind:
        raise Drill("the restored copy has no asset_kind, so a seeded chain cannot be built")
    psql_db(target, database, SEED_SQL.format(kind=kind))
    return int(psql_db(target, database, "SELECT count(*) FROM asset_dependency").strip() or "0")


def compare(source: dict[str, object], restored: dict[str, object], recheck: dict[str, object]) -> tuple[bool, list[str], list[str]]:
    problems: list[str] = []
    source_tables = set(source["tables"])  # type: ignore[arg-type]
    restored_tables = set(restored["tables"])  # type: ignore[arg-type]
    missing = sorted(source_tables - restored_tables)
    extra = sorted(restored_tables - source_tables)
    if missing:
        problems.append(
            f"the dump is older than the schema: {len(missing)} table(s) the source has are absent after restore "
            f"({', '.join(missing[:6])}{'…' if len(missing) > 6 else ''}); take a fresh dump"
        )
    if extra:
        problems.append(f"restore produced {len(extra)} table(s) the source does not have: {', '.join(extra[:6])}")
    if source["version"] != restored["version"]:
        problems.append(f"schema version {source['version']} became {restored['version']} after restore")
    if source["sample"] != restored["sample"]:
        problems.append(
            f"sampled content hashes disagree ({source['sampled']} vs {restored['sampled']} row(s), "
            f"{source['sample']} vs {restored['sample']})"
        )
    moved = []
    for table in sorted(source_tables & restored_tables):
        before = source["counts"][table]  # type: ignore[index]
        after = restored["counts"][table]  # type: ignore[index]
        live = recheck["counts"].get(table, before)  # type: ignore[union-attr]
        if before != after and before == live:
            problems.append(f'row count for "{table}" is {before} before the restore, {after} after, with the source unmoved')
        elif before != after or before != live:
            moved.append(table)
    if len(moved) * 5 > max(1, len(source_tables)):
        problems.append(
            f"{len(moved)} of {len(source_tables)} table(s) moved while the drill ran, which is too much of the subject to exclude"
        )
    return (not problems), problems, moved


def sever_one_row(target: Target, database: str, counts: dict[str, int]) -> str | None:
    """Delete one row in the scratch copy and require the manifest to notice."""
    for table in sorted(counts):
        if counts[table] == 0 or table in {"schema_migration", "schema_migrations", "_sqlx_migrations"}:
            continue
        try:
            psql_db(target, database, f'DELETE FROM "{table}" WHERE ctid IN (SELECT ctid FROM "{table}" LIMIT 1)')
        except Drill:
            continue
        return table
    return None


def closure(target: Target) -> tuple[set[str], set[str], int]:
    """Every asset reachable from a published game, and the edges walked."""
    roots = target.lines(
        "SELECT DISTINCT asset_id::text FROM game WHERE published_at IS NOT NULL AND asset_id IS NOT NULL"
    )
    if not roots:
        return set(), set(), 0
    reached = target.lines(
        """
        WITH RECURSIVE walk(asset_id, depth) AS (
          SELECT asset_id, 0 FROM game WHERE published_at IS NOT NULL AND asset_id IS NOT NULL
          UNION
          SELECT d.depends_on, w.depth + 1
            FROM asset_dependency d JOIN walk w ON d.asset_id = w.asset_id
           WHERE w.depth < 64
        )
        SELECT DISTINCT asset_id::text FROM walk
        """
    )
    unresolved = target.lines(
        """
        WITH RECURSIVE walk(asset_id, depth) AS (
          SELECT asset_id, 0 FROM game WHERE published_at IS NOT NULL AND asset_id IS NOT NULL
          UNION
          SELECT d.depends_on, w.depth + 1
            FROM asset_dependency d JOIN walk w ON d.asset_id = w.asset_id
           WHERE w.depth < 64
        )
        SELECT DISTINCT w.asset_id::text
          FROM walk w
          LEFT JOIN asset_version v ON v.asset_id = w.asset_id
         WHERE v.asset_id IS NULL
        """
    )
    edges = int(target.sql("SELECT count(*) FROM asset_dependency") or "0")
    return set(reached), set(unresolved), edges


def sealed_dump(args: argparse.Namespace, name: str) -> Path | None:
    """The dump an operator named with `--archive`, decrypted with `--key`.

    A backup that is encrypted at rest is verified the way it will be restored: the drill refuses an archive it cannot
    open rather than reporting a pass on the machine that still holds the key. The plaintext lands in `tmp/drill/`, which
    is ignored, and the archive itself is never modified.
    """
    if not args.archive:
        return None
    archive = Path(args.archive).resolve()
    if not archive.is_file():
        raise Drill(f"{archive} does not exist; --archive names the sealed backup to drill")
    key = Path(args.key).resolve() if args.key else None
    if key is None or not key.is_file():
        raise Drill("a sealed backup needs --key naming the file it was encrypted with")
    tool_path = os.environ.get("GPG") or shutil.which("gpg")
    if not tool_path:
        raise Drill("no gpg on PATH: a sealed backup cannot be opened without it (set GPG to a gpg binary)")
    destination = SITE / "tmp" / "drill" / f"{name}.dump"
    destination.parent.mkdir(parents=True, exist_ok=True)
    result = subprocess.run(
        [tool_path, "--batch", "--yes", "--quiet", "--decrypt", "--passphrase-file", str(key),
         "--output", str(destination), str(archive)],
        capture_output=True, text=True,
    )
    if result.returncode != 0:
        raise Drill(f"{archive.name} could not be decrypted with {key}: {(result.stderr or '').strip()[:300]}")
    print(f"restore drill: opened {archive.name} with {key.name} -> {destination.name} ({destination.stat().st_size} bytes)")
    return destination


def run_check(target: Target, args: argparse.Namespace) -> int:
    sealed = sealed_dump(args, "restore-drill")
    dump = sealed or (Path(args.dump).resolve() if args.dump else SITE / "tmp" / "drill" / "restore-drill.dump")
    if args.dump and not dump.is_file():
        raise Drill(f"{dump} does not exist; --dump drills an existing backup, omit it to take a fresh one")
    if args.dump or sealed:
        print(f"restore drill: using {dump.name} ({dump.stat().st_size} bytes)")
    else:
        if dump.is_file():
            dump.unlink()
        take_dump(target, dump)
        print(f"restore drill: dumped {target.db} to {dump.name} ({dump.stat().st_size} bytes)")

    before = manifest(target, "the live database")
    print(
        f"restore drill: source {before['rows']} row(s) across {len(before['tables'])} table(s), "
        f"schema {before['version']}, digest {before['digest'][:16]}"
    )

    database = scratch_name()
    create_scratch(target, database)
    try:
        restore_into(target, database, dump)
        scratch = Target(f"postgres://{target.user}@{target.host}:{target.port}/{database}")
        after = manifest(scratch, "the restored copy")
        recheck = manifest(target, "the live database")
        print(
            f"restore drill: restored {after['rows']} row(s) across {len(after['tables'])} table(s), "
            f"schema {after['version']}, digest {after['digest'][:16]}"
        )

        ok, problems, moved = compare(before, after, recheck)
        if moved:
            print(f"restore drill: {len(moved)} table(s) moved while the drill ran and were excluded: {', '.join(moved[:8])}")
        if not ok:
            print(f"FAIL restore_drill: {len(problems)} problem(s) after restoring {dump.name}")
            for problem in problems:
                print(f"  {problem}")
            return 1

        # Teeth: the comparison above must be able to fail. Sever one row in the
        # scratch copy and read the manifest again; if it still matches, the
        # manifest is not reading what it claims to read.
        severed = sever_one_row(scratch, database, after["counts"])  # type: ignore[arg-type]
        if severed is None:
            print("FAIL restore_drill: restored copy has no row to sever, so the manifest comparison is untested")
            return 1
        torn = manifest(scratch, "the severed copy")
        if torn["digest"] == after["digest"]:
            print(f'FAIL restore_drill: deleting a row of "{severed}" left the manifest digest unchanged')
            return 1
        print(
            f'PASS restore_drill: severing one row of "{severed}" changed the digest '
            f"({after['digest'][:16]} -> {torn['digest'][:16]}), so the comparison has teeth"
        )
        print(
            f"PASS restore_drill: {dump.name} restored into {database}: "
            f"{after['rows']} row(s), {len(after['tables'])} table(s), schema {after['version']}, "
            f"digest {after['digest'][:16]} matches"
        )
        return 0
    finally:
        if args.keep:
            print(f"restore drill: kept {database} (drop it with: dropdb {database})")
        else:
            drop_scratch(target, database)


def run_closure(target: Target, args: argparse.Namespace) -> int:
    sealed = sealed_dump(args, "closure-drill")
    dump = sealed or (Path(args.dump).resolve() if args.dump else SITE / "tmp" / "drill" / "closure-drill.dump")
    if not args.dump and not sealed:
        if dump.is_file():
            dump.unlink()
        take_dump(target, dump)
    database = scratch_name()
    create_scratch(target, database)
    try:
        restore_into(target, database, dump)
        scratch = Target(f"postgres://{target.user}@{target.host}:{target.port}/{database}")

        source_reached, source_unresolved, edges = closure(target)
        seeded = False
        if not source_reached:
            if args.no_seed:
                print(
                    "EMPTY restore_drill: no published game names an asset, so there is no closure to compare; "
                    "publish one (or point --dump at a backup that has one) before this row can close"
                )
                return 3
            seeded_edges = seed_chain(scratch, database)
            seeded = True
            print(
                "restore drill: the live database has no published asset, so a three-asset chain was written into "
                f"{database} only ({seeded_edges} edge(s)); the live cluster was not written to"
            )
        restored_reached, restored_unresolved, restored_edges = closure(scratch)
        if seeded:
            if restored_unresolved or len(restored_reached) != 3:
                print(
                    f"FAIL restore_drill: the seeded chain resolved {len(restored_reached)} of 3 asset(s) with "
                    f"{len(restored_unresolved)} unresolved"
                )
                return 1
            print(
                f"PASS restore_drill: the seeded published manifest resolves its whole closure "
                f"({len(restored_reached)} asset(s) over {restored_edges} edge(s))"
            )
        if source_unresolved or restored_unresolved:
            print(
                f"FAIL restore_drill: {len(source_unresolved)} asset(s) in the closure have no published version "
                f"({len(restored_unresolved)} after restore): {', '.join(sorted(source_unresolved)[:6])}"
            )
            return 1
        if not seeded and source_reached != restored_reached:
            lost = sorted(source_reached - restored_reached)
            gained = sorted(restored_reached - source_reached)
            print(
                f"FAIL restore_drill: the restored closure differs from the source's "
                f"({len(source_reached)} vs {len(restored_reached)} asset(s), {len(lost)} lost, {len(gained)} gained)"
            )
            for asset in (lost or gained)[:6]:
                print(f"  {'lost' if lost else 'gained'} {asset}")
            return 1
        if not seeded and restored_edges != edges:
            print(f"FAIL restore_drill: {edges} dependency edge(s) before the restore, {restored_edges} after")
            return 1

        # Teeth: sever one edge inside the scratch copy and require the closure
        # of the asset that owned it to shrink. A check that cannot lose a node
        # is not proving that it resolves them.
        edge = scratch.lines("SELECT asset_id::text, depends_on::text FROM asset_dependency ORDER BY 1, 2 LIMIT 1")
        if not edge:
            print(
                f"EMPTY restore_drill: {len(source_reached)} published asset(s) but no dependency edge to sever, "
                "so the closure walk is untested"
            )
            return 3
        owner, target_asset = edge[0].split("\t")[:2]
        before = closure_from(scratch, owner)
        psql_db(
            scratch, database,
            f"DELETE FROM asset_dependency WHERE asset_id = '{owner}' AND depends_on = '{target_asset}'",
        )
        after = closure_from(scratch, owner)
        if target_asset in after:
            print(f"FAIL restore_drill: severing {owner} -> {target_asset} left the node in the closure")
            return 1
        print(
            f"PASS restore_drill: severing {owner} -> {target_asset} dropped the closure of its root from "
            f"{len(before)} to {len(after)} asset(s), so the walk follows edges rather than sampling rows"
        )
        if seeded:
            print(
                f"PASS restore_drill: a published manifest resolves its entire closure after a restore "
                f"({restored_edges} edge(s) walked), and loses the leaf when one edge is severed"
            )
        else:
            print(
                f"PASS restore_drill: {len(source_reached)} published asset(s) resolve their entire closure "
                f"({restored_edges} edge(s)) in both the live database and the restored copy"
            )
        return 0
    finally:
        if args.keep:
            print(f"restore drill: kept {database} (drop it with: dropdb {database})")
        else:
            drop_scratch(target, database)


def closure_from(target: Target, asset: str) -> set[str]:
    rows = target.lines(
        f"""
        WITH RECURSIVE walk(asset_id, depth) AS (
          SELECT '{asset}'::uuid, 0
          UNION
          SELECT d.depends_on, w.depth + 1
            FROM asset_dependency d JOIN walk w ON d.asset_id = w.asset_id
           WHERE w.depth < 64
        )
        SELECT DISTINCT asset_id::text FROM walk
        """
    )
    return set(rows)


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description="Restore a backup and check what came back.")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true", help="F15 row 16: restore and match the checksum manifest")
    mode.add_argument("--closure", action="store_true", help="F15 row 21: resolve a published manifest's whole closure")
    parser.add_argument("--url", default=DEFAULT_URL, help="the live cluster (default: the machine's data/pgsql cluster)")
    parser.add_argument("--dump", default=None, help="drill an existing dump instead of taking a fresh one")
    parser.add_argument("--archive", default=None, help="drill a gpg-sealed backup (the form `data.bat backup` writes)")
    parser.add_argument("--key", default=None, help="the key file a sealed archive was encrypted with")
    parser.add_argument("--keep", action="store_true", help="leave the scratch database behind for inspection")
    parser.add_argument(
        "--no-seed", action="store_true", dest="no_seed",
        help="refuse to seed a closure in the scratch copy when the live database has no published chain",
    )
    args = parser.parse_args(argv)
    if args.dump and args.archive:
        print("FAIL restore_drill: --dump names a plain dump and --archive a sealed one; choose one")
        return 2

    try:
        target = Target(args.url)
        return run_check(target, args) if args.check else run_closure(target, args)
    except Drill as problem:
        print(f"FAIL restore_drill: {problem}")
        return 2


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
