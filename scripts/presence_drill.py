#!/usr/bin/env python3
"""The shard's presence producer against a real site: one socket, two languages, one signature.

`p9gate` proves the batch is the shape `PutBody` deserialises and that the signature binds all five facts; the site's
own tests prove the verifier refuses everything it should. Neither can prove the two ends agree about the *keyed hash*,
because a golden computed in Rust only proves Rust agrees with itself and one computed in C++ proves the same about C++.
This drill is where the two meet: `decay-presencesmoke` builds and signs a batch with `presence_writer.h`, posts it with
`platform::http_perform`, and a real `decay-web` verifies it with `http::shard::ShardSigner`.

What has to be real for the verdict to mean anything:

1. A scratch database with the site's migrations and one consumed launch row per player, because the site refuses a
   claim only a consumed launch can authorise - and the account is *derived* from that row rather than sent by the shard.
2. The site served by its own binary with `DECAY_PRESENCE_KEY`, so the verifier is the product's.
3. The shard's half compiled from the same header the shard links (`build.bat presencesmoke`).

Then the four facts the plan's item 9 names:

   * a signed batch is accepted, and the row it writes belongs to the launch's account;
   * a clean leave removes that row rather than waiting for the TTL;
   * a batch signed with another key is refused, which is what makes the first fact mean the signature was checked.

    python scripts/presence_drill.py
    python scripts/presence_drill.py --url postgres://decay@127.0.0.1:55435/decay_fixture_presence --keep

Exit codes: 0 pass, 1 fail, 2 blocked (a binary or a database this machine does not have).
"""

from __future__ import annotations

import argparse
import base64
import os
import shutil
import socket
import subprocess
import sys
import time
import urllib.error
import urllib.request
import uuid
from pathlib import Path

SITE = Path(__file__).resolve().parents[1]
ROOT = SITE.parent
BINARY = SITE / "target" / "debug" / "decay-web.exe"
TOOL = ROOT / "decay" / "build" / "decay-presencesmoke" / "decay-presencesmoke.exe"
PSQL = ROOT / "data" / "pgsql" / "bin" / "psql.exe"
POSTGRES = SITE / "scripts" / "local_postgres.sh"
DEFAULT_URL = "postgres://decay@127.0.0.1:55435/decay_fixture_presence"
# 43 base64url characters: the shape `LocalKey` is written in. The shard holds the same 32 bytes as hex, which is the
# spelling `DECAY_PRESENCE_KEY_HEX` names; this constant is both ends' source.
PRESENCE_KEY = "B" * 42 + "A"
OTHER_KEY = "C" * 42 + "A"


def key_hex(encoded: str) -> str:
    """The 32 bytes a `LocalKey` decodes to, as the lower-case hex the shard's environment takes."""
    return base64.urlsafe_b64decode(encoded + "=").hex()


def free_port(start: int) -> int:
    for port in range(start, start + 40):
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as probe:
            try:
                probe.bind(("127.0.0.1", port))
            except OSError:
                continue
        return port
    raise SystemExit(f"FAIL presence_drill: no free port in {start}..{start + 40}")


def clean_env() -> dict[str, str]:
    """The origin's environment with none of the editor's `DECAY_*` names in it.

    `Settings::apply_env` refuses an unknown `DECAY_*` variable, so a shell configured for another half of the product
    would make the site refuse to boot. The site gets exactly the allowlist it declares.
    """
    return {key: value for key, value in os.environ.items() if not key.startswith("DECAY_")}


def psql(url: str, statement: str) -> str:
    result = subprocess.run(
        [str(PSQL), "--no-psqlrc", "-At", "-v", "ON_ERROR_STOP=1", "--command", statement, url],
        capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    if result.returncode != 0:
        raise SystemExit(f"FAIL presence_drill: psql refused: {result.stderr.strip()[:400]}")
    return result.stdout.strip()


def ensure_database(url: str) -> None:
    if not PSQL.is_file():
        raise SystemExit(f"BLOCKED presence_drill: {PSQL} is missing; this machine has no Postgres")
    try:
        psql(url, "SELECT 1")
        return
    except SystemExit:
        pass
    subprocess.run(["bash", str(POSTGRES)], capture_output=True, text=True)
    try:
        psql(url, "SELECT 1")
        return
    except SystemExit:
        pass
    parts = url.rsplit("/", 1)
    if len(parts) != 2:
        raise SystemExit(f"BLOCKED presence_drill: {url!r} is not a postgres:// url")
    psql(parts[0] + "/postgres", f'CREATE DATABASE "{parts[1]}"')
    psql(url, "SELECT 1")


def config_for(dsn: str) -> str:
    text = (SITE / "config" / "development.toml").read_text(encoding="utf-8")
    static_dir = str((SITE / "static").resolve()).replace("\\", "/")
    text = text.replace('url = ""', f'url = "{dsn}"')
    text = text.replace('static_dir = "static"', f'static_dir = "{static_dir}"')
    # The edge is off (a dev origin is reached directly) and the shard key exists, because a shard key that does not is
    # a site that answers 503 to every batch and proves nothing about the signature.
    text = text.replace(
        "[security]\n",
        f'[security]\nedge_mode = "off"\npresence_hmac_key = "{PRESENCE_KEY}"\n',
    )
    return text


def request(base: str, host: str, path: str) -> tuple[int, bytes]:
    headers = {"Host": host, "User-Agent": "decay-presence-drill/1"}
    try:
        with urllib.request.urlopen(urllib.request.Request(base + path, headers=headers), timeout=30) as response:
            return response.status, response.read()
    except urllib.error.HTTPError as error:
        return error.code, error.read()


def wait_ready(base: str, host: str, timeout: float) -> bool:
    deadline = time.time() + timeout
    while time.time() < deadline:
        try:
            code, _ = request(base, host, "/home")
            if code == 200:
                return True
        except OSError:
            pass
        time.sleep(0.3)
    return False


def stop(process: subprocess.Popen) -> None:
    if process.poll() is not None:
        return
    if os.name == "nt":
        subprocess.run(["taskkill", "/PID", str(process.pid), "/T", "/F"], capture_output=True, check=False)
    else:
        process.terminate()
    try:
        process.wait(timeout=10)
    except subprocess.TimeoutExpired:
        process.kill()


def seed_launch(url: str, account: str, game: str, origin: str, now: int) -> str:
    """One account and one *consumed* launch for it, which is the only thing that authorises a claim.

    The `jti` is the value the site keeps beside the consumed row; the shard's ticket carries it and the batch names it,
    and the account is what the site derives from the row rather than trusts.
    """
    jti = str(uuid.uuid4())
    code_hash = uuid.uuid4().hex + uuid.uuid4().hex  # 32 bytes of distinguishable, unique name
    # `account_key` is the platform's own 60-bit id, derived from the row's UUID by the migration and by every writer
    # (`data/accounts.rs`); the drill derives it the same way rather than inventing a number the product never writes.
    psql(url, f"""
        INSERT INTO account (id, pseudonym, role, state, created_at, account_key)
        SELECT candidate, '{account}', 'player', 'active', {now},
               ('x' || substr(replace(candidate::text, '-', ''), 1, 15))::bit(60)::bigint
        FROM (SELECT gen_random_uuid() AS candidate) new_account;
        INSERT INTO launch_code (code_hash, account_pseudonym, game, origin, jti, created_at, expires_at,
                                 consumed_at, consumed_jti)
        VALUES (decode('{code_hash}', 'hex'), '{account}', '{game}', '{origin}', '{jti}',
                {now}, {now + 60}, {now}, '{jti}');
    """)
    return jti


def rows_for(url: str, account: str) -> int:
    return int(psql(url, f"SELECT COUNT(*) FROM presence WHERE account_pseudonym = '{account}'") or "0")


def run_tool(base: str, key: str, jti: str, game: str, session: str | None = None,
             mode: str = "put") -> tuple[int, str]:
    """One run of the shard's half. `mode` is `put`, `delete` (batch then removal) or `leave` (removal only).

    A removal is scoped to the shard's session, so the two halves of one shard lifetime are given the same `--session`:
    two processes then stand for a shard that stayed up, which is what the clean-leave case is about.
    """
    command = [str(TOOL), base, key_hex(key), jti, game]
    if session is not None:
        command += ["--session", session]
    if mode == "delete":
        command.append("--delete")
    if mode == "leave":
        command.append("--leave-only")
    result = subprocess.run(command, capture_output=True, text=True)
    return result.returncode, (result.stdout + result.stderr).strip()


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--url", default=DEFAULT_URL)
    parser.add_argument("--keep", action="store_true", help="leave the origin running")
    parser.add_argument("--start-port", type=int, default=8170)
    parser.add_argument("--timeout", type=float, default=60.0)
    args = parser.parse_args(argv)

    if not BINARY.is_file():
        print(f"BLOCKED presence_drill: {BINARY.relative_to(ROOT)} is missing. Run: cd website && cargo build -p decay-web --bin decay-web")
        return 2
    if not TOOL.is_file():
        print(f"BLOCKED presence_drill: {TOOL.relative_to(ROOT)} is missing. Run: cd decay && build.bat presencesmoke debug")
        return 2

    ensure_database(args.url)
    port = free_port(args.start_port)
    admin = free_port(port + 120)
    base = f"http://127.0.0.1:{port}"
    host = f"127.0.0.1:{port}"
    tmp = SITE / "tmp" / "presence_drill"
    shutil.rmtree(tmp, ignore_errors=True)
    tmp.mkdir(parents=True, exist_ok=True)
    config_path = tmp / "origin.toml"
    config_path.write_text(config_for(args.url), encoding="utf-8")
    log_path = tmp / "origin.log"

    env = clean_env()
    env.update({
        "DECAY_CONFIG": str(config_path),
        "DECAY_DATABASE_URL": args.url,
        "DECAY_SERVER_BIND": host,
        "DECAY_ADMIN_BIND": f"127.0.0.1:{admin}",
        "DECAY_BASE_URL": base,
        "DECAY_ENVIRONMENT": "development",
        "DECAY_EDGE_MODE": "off",
        "DECAY_PRESENCE_KEY": PRESENCE_KEY,
        "DECAY_STATIC_DIR": str((SITE / "static").resolve()),
    })

    # A scratch database is the drill's, so its presence rows are its own: the fixture truncates both tables rather
    # than leaving rows from an earlier run to satisfy an assertion.
    psql(args.url, "SELECT 1")
    migrated = subprocess.run([str(BINARY), "--config", str(config_path), "migrate"], cwd=str(SITE), env=env,
                              capture_output=True, text=True)
    if migrated.returncode != 0:
        print(f"FAIL presence_drill: migrations did not apply: {(migrated.stderr or migrated.stdout).strip()[:400]}")
        return 1
    psql(args.url, "DELETE FROM presence; DELETE FROM launch_code; DELETE FROM account WHERE pseudonym LIKE 'acct_presence_%';")

    game = str(uuid.uuid4())
    now = int(time.time())
    print(f"presence_drill: database {args.url.rsplit('/', 1)[-1]}, origin {base}, game {game}")

    with log_path.open("wb") as log:
        origin = subprocess.Popen([str(BINARY), "--config", str(config_path), "serve"], cwd=str(SITE), env=env,
                                  stdout=log, stderr=subprocess.STDOUT)
        try:
            if not wait_ready(base, host, args.timeout):
                print("FAIL presence_drill: the origin did not answer /home in time")
                print(log_path.read_text(encoding="utf-8", errors="replace")[-1200:])
                return 1

            moon = "acct_presence_00000001"
            jti = seed_launch(args.url, moon, game, base, now)
            # One shard's lifetime: the batch and the leave that ends it carry the same session, because a removal is
            # scoped to the session the claim was written under.
            shard = str(uuid.uuid4())

            # 1. The shard's bytes, verified by the site's own verifier.
            code, output = run_tool(base, PRESENCE_KEY, jti, game, session=shard)
            print("\n".join(line for line in output.splitlines() if line.strip()))
            if code != 0:
                print("FAIL presence_drill: the origin did not accept the batch the shard signed")
                return 1
            if rows_for(args.url, moon) != 1:
                print("FAIL presence_drill: the batch was accepted and no row names the launch's account")
                return 1
            print("[drill] PASS presence: the shard's signed batch is accepted and the row belongs to the launch's account")

            # 2. The leave, which is the other half of the same claim. The DELETE names the `jti` because a shard never
            #    holds an account name; the site resolves it back through the row the join used.
            code, output = run_tool(base, PRESENCE_KEY, jti, game, session=shard, mode="leave")
            print("\n".join(line for line in output.splitlines() if line.strip()))
            if code != 0:
                print("FAIL presence_drill: the origin did not remove the claim on a clean leave")
                return 1
            if rows_for(args.url, moon) != 0:
                print("FAIL presence_drill: the removal was accepted and the row is still there")
                return 1
            print("[drill] PASS presence: a clean leave removes the row rather than leaving it to the TTL")

            # 3. The signature is the thing being verified, so a batch signed with another key must be refused - and
            #    refused by the *origin*, not by the tool's own validation.
            second = "acct_presence_00000002"
            second_jti = seed_launch(args.url, second, game, base, now)
            code, output = run_tool(base, OTHER_KEY, second_jti, game, session=str(uuid.uuid4()))
            print("\n".join(line for line in output.splitlines() if line.strip()))
            if code == 0:
                print("FAIL presence_drill: a batch signed with another key was accepted")
                return 1
            if "status=401" not in output and "401" not in output:
                print("FAIL presence_drill: the refusal did not come from the origin's verifier")
                return 1
            if rows_for(args.url, second) != 0:
                print("FAIL presence_drill: a refused batch still wrote a row")
                return 1
            print("[drill] PASS presence: a batch signed with another key is refused by the origin (401)")

            # 4. A claim no launch authorises is accepted as a *batch* and refused as a claim, which is the site's
            #    answer rather than the tool's: the signature is right and the fact is missing.
            forged = str(uuid.uuid4())
            code, output = run_tool(base, PRESENCE_KEY, forged, game, session=str(uuid.uuid4()))
            print("\n".join(line for line in output.splitlines() if line.strip()))
            if "refused_unbound" not in output:
                print("FAIL presence_drill: an unbound ticket was not named as refused")
                return 1
            print("[drill] PASS presence: a ticket no launch consumed is refused as unbound")
            print("[drill] PASS presence: 4/4 - accepted, removed, refused by key, refused as unbound")
            return 0
        finally:
            if args.keep:
                print(f"presence_drill: origin left running on {base}")
            else:
                stop(origin)


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
