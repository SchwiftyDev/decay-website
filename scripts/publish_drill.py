#!/usr/bin/env python3
"""The editor's publish against a real site: one loop, two processes, three hops.

The plan recorded this as the one claim proven twice and never joined: the editor's sender was driven against an
in-process mirror (`build.bat p12endpoint`), and the site's routes were driven in-process (`cargo test -p decay-web
--test routes`), and nothing put the two on opposite ends of a socket. This is that socket.

What it does, and why each step has to be real:

1. A scratch database with the site's 22 migrations, so `game_manifest` is the table the product would have.
2. A fixture account with one game (`fixture-own-one`), because a publish needs a name to hang a head on.
3. A device chain minted through `/v1/editor/device` + `/auth/device`, because that refresh token is the credential
   the editor actually holds - a token inserted into the database would prove the store, not the flow.
4. `decay-publishsite`: cooks a bundle manifest, signs it with a key it generates, starts the product's mirror
   endpoint, and calls `http_publish` with the site configured. Every byte on the wire is the editor's own code.
5. The site's public read of the head, compared with the manifest the editor says it published.

The verdict is the site's answer, not the tool's exit code: a head that the editor believes it wrote and the site
does not serve is the failure this drill exists to catch.

    python scripts/publish_drill.py
    python scripts/publish_drill.py --url postgres://decay@127.0.0.1:55435/decay_fixture_publish --keep

Exit codes: 0 pass, 1 fail, 2 blocked (a binary or a database this machine does not have).
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import socket
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

SITE = Path(__file__).resolve().parents[1]
ROOT = SITE.parent
BINARY = SITE / "target" / "debug" / "decay-web.exe"
TOOL = ROOT / "decay" / "build" / "decay-publishsite" / "decay-publishsite.exe"
PSQL = ROOT / "data" / "pgsql" / "bin" / "psql.exe"
POSTGRES = SITE / "scripts" / "local_postgres.sh"
SEED = SITE / "scripts" / "seed_fixture.py"
DEVICE = SITE / "scripts" / "device_chain.py"
DEFAULT_URL = "postgres://decay@127.0.0.1:55435/decay_fixture_publish"
MIRROR_TOKEN = "publish-drill-mirror"
# 43 base64url characters: the shape `LocalKey` is written in, and the one the publish ticket is MAC'd under.
PUBLISH_KEY = "A" * 43


def free_port(start: int) -> int:
    for port in range(start, start + 40):
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as probe:
            try:
                probe.bind(("127.0.0.1", port))
            except OSError:
                continue
        return port
    raise SystemExit(f"FAIL publish_drill: no free port in {start}..{start + 40}")


def clean_env() -> dict[str, str]:
    """The origin's environment, with none of the editor's DECAY_* variables in it.

    `Settings::apply_env` refuses an unknown `DECAY_*` name, so a shell configured for the editor (`DECAY_PUBLISH_SITE`
    and friends) would make the site refuse to boot - a drill that fails because the machine is set up for the other
    half of the product. The site gets exactly the allowlist it declares.
    """
    return {key: value for key, value in os.environ.items() if not key.startswith("DECAY_")}


def psql(url: str, statement: str) -> str:
    result = subprocess.run(
        [str(PSQL), "--no-psqlrc", "-At", "-v", "ON_ERROR_STOP=1", "--command", statement, url],
        capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    if result.returncode != 0:
        raise SystemExit(f"FAIL publish_drill: psql refused: {result.stderr.strip()[:400]}")
    return result.stdout.strip()


def ensure_database(url: str) -> None:
    """The scratch cluster and the drill's database, both created on demand."""
    if not PSQL.is_file():
        raise SystemExit(f"BLOCKED publish_drill: {PSQL} is missing; this machine has no Postgres")
    try:
        psql(url, "SELECT 1")
        return
    except SystemExit:
        pass
    # The cluster itself: `local_postgres.sh` starts and registers it, and is idempotent.
    subprocess.run(["bash", str(POSTGRES)], capture_output=True, text=True)
    try:
        psql(url, "SELECT 1")
        return
    except SystemExit:
        pass
    # The database: connect to the cluster's maintenance database and create it.
    parts = url.rsplit("/", 1)
    if len(parts) != 2:
        raise SystemExit(f"BLOCKED publish_drill: {url!r} is not a postgres:// url")
    maintenance = parts[0] + "/postgres"
    name = parts[1]
    psql(maintenance, f'CREATE DATABASE "{name}"')
    psql(url, "SELECT 1")


def config_for(dsn: str) -> str:
    """The development configuration, pointed at the drill's database and making its own keys."""
    text = (SITE / "config" / "development.toml").read_text(encoding="utf-8")
    static_dir = str((SITE / "static").resolve()).replace("\\", "/")
    text = text.replace('url = ""', f'url = "{dsn}"')
    text = text.replace('static_dir = "static"', f'static_dir = "{static_dir}"')
    # A dev origin is reached directly, so the edge is off rather than "required" with no key, and the publish ticket
    # exists because a key does. Both are web-local secrets, which is why a constant is honest here.
    text = text.replace(
        "[security]\n",
        f'[security]\nedge_mode = "off"\npublish_hmac_key = "{PUBLISH_KEY}"\n',
    )
    return text


def request(base: str, host: str, path: str) -> tuple[int, bytes]:
    headers = {"Host": host, "User-Agent": "decay-publish-drill/1"}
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


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--url", default=DEFAULT_URL)
    parser.add_argument("--keep", action="store_true", help="leave the origin running")
    parser.add_argument("--start-port", type=int, default=8140)
    parser.add_argument("--timeout", type=float, default=60.0)
    args = parser.parse_args(argv)

    if not BINARY.is_file():
        print(f"BLOCKED publish_drill: {BINARY.relative_to(ROOT)} is missing. Run: cd website && cargo build -p decay-web")
        return 2
    if not TOOL.is_file():
        print(f"BLOCKED publish_drill: {TOOL.relative_to(ROOT)} is missing. Run: cd decay && build.bat publishsite debug")
        return 2

    ensure_database(args.url)
    port = free_port(args.start_port)
    admin = free_port(port + 120)
    base = f"http://127.0.0.1:{port}"
    host = f"127.0.0.1:{port}"
    tmp = SITE / "tmp" / "publish_drill"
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
        "DECAY_PUBLISH_KEY": PUBLISH_KEY,
        "DECAY_STATIC_DIR": str((SITE / "static").resolve()),
    })

    print(f"publish_drill: database {args.url.rsplit('/', 1)[-1]}, origin {base}")
    migrated = subprocess.run([str(BINARY), "--config", str(config_path), "migrate"], cwd=str(SITE), env=env,
                              capture_output=True, text=True)
    if migrated.returncode != 0:
        print(f"FAIL publish_drill: migrations did not apply: {(migrated.stderr or migrated.stdout).strip()[:400]}")
        return 1

    with log_path.open("wb") as log:
        origin = subprocess.Popen([str(BINARY), "--config", str(config_path), "serve"], cwd=str(SITE), env=env,
                                  stdout=log, stderr=subprocess.STDOUT)
        try:
            if not wait_ready(base, host, args.timeout):
                print("FAIL publish_drill: the origin did not answer /home in time")
                print(log_path.read_text(encoding="utf-8", errors="replace")[-1200:])
                return 1

            seeded = subprocess.run([sys.executable, str(SEED), "--url", args.url, "--state", "one", "--force"],
                                    capture_output=True, text=True)
            if seeded.returncode != 0:
                print(f"FAIL publish_drill: the fixture did not seed: {(seeded.stderr or seeded.stdout)[-400:]}")
                return 1
            fixture = json.loads(seeded.stdout.strip().splitlines()[-1])
            handle = "fixture-own-one"
            cookie = fixture["cookie"]

            chain = subprocess.run(
                [sys.executable, str(DEVICE), "--url", args.url, "--base", base, "--host", host, "--cookie", cookie],
                capture_output=True, text=True)
            if chain.returncode != 0:
                print(f"FAIL publish_drill: the device chain was not minted: {(chain.stderr or chain.stdout)[-400:]}")
                return 1
            refresh = json.loads(chain.stdout.strip().splitlines()[-1])["refresh_token"]
            print(f"publish_drill: fixture @{fixture['handle']} owns {handle}; the editor holds its device token")

            work = tmp / "work"
            document = ROOT / "decay" / "assets" / "scenes" / "game_start.cbscene"
            published = subprocess.run(
                [str(TOOL), base, handle, refresh, MIRROR_TOKEN, str(work), str(document)],
                cwd=str(ROOT / "decay"), capture_output=True, text=True)
            print("\n".join(line for line in published.stdout.splitlines() if line.strip()))
            if published.stderr.strip():
                print(published.stderr.strip()[-800:])
            if published.returncode != 0:
                print("FAIL publish_drill: the editor did not commit a head")
                return 1

            head_line = next((line for line in published.stdout.splitlines()
                              if line.startswith("[editorsite] manifest ")), "")
            manifest = head_line.split(" ", 2)[-1].strip()
            signer_line = next((line for line in published.stdout.splitlines()
                                if line.startswith("[editorsite] signer ")), "")
            signer = signer_line.split(" ", 2)[-1].strip()
            if len(manifest) != 64 or len(signer) != 64:
                print("FAIL publish_drill: the tool did not report the manifest and signer it published")
                return 1

            code, body = request(base, host, f"/v1/games/{handle}/manifest")
            if code != 200:
                print(f"FAIL publish_drill: the site does not serve the head ({code}): {body[:300]!r}")
                return 1
            served = json.loads(body)
            if served.get("manifest") != manifest:
                print(f"FAIL publish_drill: the site serves {served.get('manifest')}, the editor wrote {manifest}")
                return 1
            if served.get("signer") != signer:
                print(f"FAIL publish_drill: the site recorded signer {served.get('signer')}, the editor used {signer}")
                return 1
            print(f"[drill] PASS publish: the editor committed head {manifest[:16]}... for {handle}")
            print(f"[drill] PASS publish: the site's public read serves the same head and signer {signer[:16]}...")
            print("[drill] PASS publish: 2/2 - committed, served")
            return 0
        finally:
            if args.keep:
                print(f"publish_drill: origin left running on {base}")
            else:
                stop(origin)


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
