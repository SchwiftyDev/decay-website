#!/usr/bin/env python3
"""Two clients, one gateway, one shard and a real site: the presence ledger's closing drill.

The unit lanes prove each half. `presence_drill.py` proves the shard's signed batch is what the site's verifier
accepts. What none of them prove is the path the product actually takes: a *ticket* minted by a gateway from a
placement request that carried a launch claim, presented on a handshake the shard's `join_ticket_gate` admits, with
the seat then written to the site as a presence row. That is four processes and two languages, and it is the only
arrangement in which "the shard writes presence for the seat it admitted" is a fact rather than a reading of the code.

Two clients are needed because the question is about *departures*, and the two kinds differ:

  * a clean close sends `PacketType::Disconnect`, so the shard emits `PeerLeft` at once and the next flush removes the
    row - one player fewer inside one flush interval;
  * a killed client sends nothing, so the seat lives until the session's idle timeout and the row goes with it.

Both are observed in the site's own `presence` table, which is what a player's count is computed from.

What has to be real for the verdict to mean anything:

1. `decay-web` with the site's migrations, two accounts, and one *consumed* launch row per player - the claim is only
   authorised by a consumed launch, and the account is derived from that row rather than sent by the shard.
2. `decayserver --role=gateway` with an issuer seed and the auth pubkey, so it mints a ticket and verifies device tokens.
3. A shard (`--role=world`) that announces itself, requires tickets, verifies tokens, and has `DECAY_PRESENCE_ORIGIN`
   and `DECAY_PRESENCE_KEY_HEX` set.
4. Two `decayjoinclient` processes, each with its own device key, token and join file carrying the launch claim.

    python scripts/presence_join_drill.py
    python scripts/presence_join_drill.py --url postgres://decay@127.0.0.1:55435/decay_fixture_presence --keep

Exit codes: 0 pass, 1 fail, 2 blocked (a binary or a database this machine does not have).
"""

from __future__ import annotations

import argparse
import os
import shutil
import socket
import subprocess
import sys
import time
import uuid
from pathlib import Path

SITE = Path(__file__).resolve().parents[1]
ROOT = SITE.parent
sys.path.insert(0, str(Path(__file__).resolve().parent))

# The presence drill's helpers, not a second copy of them: one spelling of the site's environment, one `psql`, one
# launch seeding rule, one `stop`, and one presence key that both ends of the signature are given.
import presence_drill as pd  # noqa: E402

SERVER = ROOT / "decay" / "build" / "bin" / "server" / "debug" / "decayserver.exe"
MINT = ROOT / "decay" / "build" / "tools" / "tokenmint" / "tokenmint.exe"
CLIENT = ROOT / "decay" / "build" / "tools" / "joinclient" / "decayjoinclient.exe"
BUILD_DIGEST = "2" * 64
EXPERIENCE_ID = 77
SHARD_ID = 5


def lan_address() -> str | None:
    """This machine's non-loopback IPv4 address.

    The announcer refuses a loopback address, because a listing nobody can reach is the failure a player cannot
    diagnose. Connecting a UDP socket sends nothing; it only asks the routing table which local address a packet would
    leave from.
    """
    probe = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    try:
        probe.connect(("10.255.255.255", 1))
        address = probe.getsockname()[0]
    except OSError:
        return None
    finally:
        probe.close()
    return None if address.startswith("127.") else address


def run(argv: list[str], **kwargs) -> subprocess.CompletedProcess:
    return subprocess.run(argv, capture_output=True, text=True, encoding="utf-8", errors="replace", **kwargs)


def keypair(tmp: Path, name: str) -> tuple[str, str]:
    """One Ed25519 keypair from the product's own helper: (public hex, private hex)."""
    public = tmp / f"{name}.pub"
    private = tmp / f"{name}.priv"
    result = run([str(MINT), "keygen", str(public), str(private)])
    if result.returncode != 0:
        raise SystemExit(f"FAIL presence_join_drill: tokenmint could not draw the {name} key: "
                         f"{(result.stderr or result.stdout).strip()[:200]}")
    return public.read_text(encoding="utf-8").strip(), private.read_text(encoding="utf-8").strip()


def sign(tmp: Path, issuer_private: Path, user: int, client_public: Path, out_name: str) -> str:
    out = tmp / out_name
    result = run([str(MINT), "sign", str(issuer_private), str(user), "3600", str(client_public), str(out)])
    if result.returncode != 0:
        raise SystemExit(f"FAIL presence_join_drill: tokenmint could not sign {out_name}: "
                         f"{(result.stderr or result.stdout).strip()[:200]}")
    return out.read_text(encoding="utf-8").strip()


def wait_for(predicate, timeout: float, interval: float = 0.5) -> bool:
    deadline = time.time() + timeout
    while time.time() < deadline:
        if predicate():
            return True
        time.sleep(interval)
    return False


def logged(path: Path, needle: str) -> bool:
    try:
        return needle in path.read_text(encoding="utf-8", errors="replace")
    except OSError:
        return False


def start_client(tmp: Path, name: str, join: Path, account: str, log: Path, die: bool) -> subprocess.Popen:
    """One client holding a seat until its exit file appears.

    `die` is the difference the drill is about: a clean close sends `PacketType::Disconnect`, a `--die` client exits
    without one and its seat then lives to the shard's idle timeout.
    """
    env = pd.clean_env()
    env["DECAY_ACCOUNT_STORE"] = str(account)
    command = [str(CLIENT), str(join), "--seconds", "0", "--exit-file", str(tmp / f"{name}.quit")]
    if die:
        command.append("--die")
    handle = log.open("wb")
    process = subprocess.Popen(command, stdout=handle, stderr=subprocess.STDOUT, env=env)
    handle.close()
    return process


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--url", default=pd.DEFAULT_URL)
    parser.add_argument("--keep", action="store_true", help="leave the site running")
    parser.add_argument("--start-port", type=int, default=8300)
    parser.add_argument("--timeout", type=float, default=90.0)
    parser.add_argument("--depart-timeout", type=float, default=60.0)
    args = parser.parse_args(argv)

    for binary, build in ((SERVER, "server"), (MINT, "tokenmint"), (CLIENT, "joinclient"), (pd.BINARY, "decay-web")):
        if not binary.is_file():
            hint = ("cd website && cargo build -p decay-web --bin decay-web" if build == "decay-web"
                    else f"cd decay && build.bat {build} debug")
            print(f"BLOCKED presence_join_drill: {binary} is missing. Run: {hint}")
            return 2

    lan = lan_address()
    if lan is None:
        print("BLOCKED presence_join_drill: this machine has no non-loopback IPv4 address, and a shard that "
              "announces a loopback address is refused at boot")
        return 2

    pd.ensure_database(args.url)
    site_port = pd.free_port(args.start_port)
    admin = pd.free_port(site_port + 120)
    gateway_port = pd.free_port(site_port + 200)
    shard_port = pd.free_port(site_port + 260)
    base = f"http://127.0.0.1:{site_port}"
    host = f"127.0.0.1:{site_port}"

    tmp = SITE / "tmp" / "presence_join_drill"
    shutil.rmtree(tmp, ignore_errors=True)
    tmp.mkdir(parents=True, exist_ok=True)
    config_path = tmp / "origin.toml"
    config_path.write_text(pd.config_for(args.url), encoding="utf-8")

    env = pd.clean_env()
    env.update({
        "DECAY_CONFIG": str(config_path),
        "DECAY_DATABASE_URL": args.url,
        "DECAY_SERVER_BIND": host,
        "DECAY_ADMIN_BIND": f"127.0.0.1:{admin}",
        "DECAY_BASE_URL": base,
        "DECAY_ENVIRONMENT": "development",
        "DECAY_EDGE_MODE": "off",
        "DECAY_PRESENCE_KEY": pd.PRESENCE_KEY,
        "DECAY_STATIC_DIR": str((SITE / "static").resolve()),
    })

    pd.psql(args.url, "SELECT 1")
    migrated = run([str(pd.BINARY), "--config", str(config_path), "migrate"], cwd=str(SITE), env=env)
    if migrated.returncode != 0:
        print(f"FAIL presence_join_drill: migrations did not apply: {(migrated.stderr or migrated.stdout).strip()[:400]}")
        return 1
    pd.psql(args.url, "DELETE FROM presence; DELETE FROM launch_code; DELETE FROM account WHERE pseudonym LIKE "
                      "'acct_presence_%';")

    game = str(uuid.uuid4())
    now = int(time.time())
    moon, sun = "acct_presence_00000001", "acct_presence_00000002"
    moon_jti = pd.seed_launch(args.url, moon, game, base, now)
    sun_jti = pd.seed_launch(args.url, sun, game, base, now)
    claim = uuid.UUID(game).bytes.hex()

    # Five identities, drawn fresh every run: the placement issuer (device tokens), the gateway's ticket issuer, the
    # shard's host key, and one device per client. Nothing here is a fixture a developer could have replaced.
    placement_pub, placement_priv = keypair(tmp, "placement")
    gateway_pub, gateway_priv = keypair(tmp, "gateway")
    host_pub, host_priv = keypair(tmp, "host")
    moon_pub, moon_priv = keypair(tmp, "device1")
    sun_pub, sun_priv = keypair(tmp, "device2")
    placement_key = tmp / "placement.priv"
    moon_token = sign(tmp, placement_key, 9, tmp / "device1.pub", "device1.token")
    sun_token = sign(tmp, placement_key, 10, tmp / "device2.pub", "device2.token")
    host_token = sign(tmp, placement_key, 7, tmp / "host.pub", "host.token")

    # The announcer parses exactly sixty-four hex characters, so the file is the seed and no newline.
    (tmp / "shard_host.key").write_text(host_priv[:64], encoding="utf-8")
    (tmp / "device1.account").write_text(f"v=1\naccount={moon}\nrefresh=drill\nclientkey={moon_priv[:64]}\n",
                                         encoding="utf-8")
    (tmp / "device2.account").write_text(f"v=1\naccount={sun}\nrefresh=drill\nclientkey={sun_priv[:64]}\n",
                                         encoding="utf-8")

    for name, jti, token in (("moon", moon_jti, moon_token), ("sun", sun_jti, sun_token)):
        (tmp / f"{name}.join").write_text(
            "decay-join 2\n"
            f"build={BUILD_DIGEST}\n"
            f"game=presence\n"
            f"gateway=127.0.0.1:{gateway_port}\n"
            f"launch={uuid.UUID(jti).bytes.hex()}\n"
            f"shard={SHARD_ID}\n"
            f"site-game={claim}\n"
            f"token={token}\n",
            encoding="utf-8",
        )

    shard_config = tmp / "shard.cfg"
    shard_config.write_text(
        f"listenPort = {shard_port}\n"
        "listenAddress = 0.0.0.0\n"
        "maxPlayers = 8\n"
        "tickHz = 30\n"
        f"shardIndex = {SHARD_ID}\n"
        f"game = {EXPERIENCE_ID}\n"
        "gameName = presence\n"
        "region = local\n"
        f"publicAddress = {lan}\n"
        f"publicPort = {shard_port}\n"
        f"gateway = 127.0.0.1:{gateway_port}\n"
        f"hostKey = {tmp / 'shard_host.key'}\n"
        f"gatewayToken = {host_token}\n"
        f"build = {BUILD_DIGEST}\n"
        f"joinTicketPubkey = {gateway_pub}\n"
        "ticketRequired = true\n"
        "runSeconds = 300\n",
        encoding="utf-8",
    )

    gateway_env = pd.clean_env()
    gateway_env.update({
        "DECAY_GATEWAY_PORT": str(gateway_port),
        "DECAY_GATEWAY_EXPERIENCE": "presence",
        "DECAY_GATEWAY_EXPERIENCE_ID": str(EXPERIENCE_ID),
        "DECAY_GATEWAY_ISSUER_SEED_HEX": gateway_priv[:64],
        "DECAY_GATEWAY_AUTH_PUBKEY_HEX": placement_pub,
    })
    shard_env = pd.clean_env()
    shard_env.update({
        "DECAY_SERVER_CONFIG": str(shard_config),
        "DECAY_SERVER_AUTH_PUBKEY_HEX": placement_pub,
        # The report: the same 32 bytes the site holds as `DECAY_PRESENCE_KEY`, in the hex form this end reads.
        "DECAY_PRESENCE_ORIGIN": base,
        "DECAY_PRESENCE_KEY_HEX": pd.key_hex(pd.PRESENCE_KEY),
        "DECAY_PRESENCE_REGION": "local",
    })

    print(f"presence_join_drill: site {base}, gateway 127.0.0.1:{gateway_port}, shard {lan}:{shard_port}, "
          f"game {game}")

    origin = shard = gateway = None
    clients: list[subprocess.Popen] = []
    try:
        origin_log = (tmp / "origin.log").open("wb")
        origin = subprocess.Popen([str(pd.BINARY), "--config", str(config_path), "serve"], cwd=str(SITE), env=env,
                                  stdout=origin_log, stderr=subprocess.STDOUT)
        origin_log.close()
        if not pd.wait_ready(base, host, args.timeout):
            print("FAIL presence_join_drill: the origin did not answer /home in time")
            print((tmp / "origin.log").read_text(encoding="utf-8", errors="replace")[-1200:])
            return 1

        gateway_log = tmp / "gateway.log"
        gateway = subprocess.Popen([str(SERVER), "--role=gateway"], env=gateway_env,
                                   stdout=gateway_log.open("wb"), stderr=subprocess.STDOUT)
        if not wait_for(lambda: logged(gateway_log, "placing for 'presence'"), 30.0):
            print("FAIL presence_join_drill: the gateway did not come up")
            print(gateway_log.read_text(encoding="utf-8", errors="replace")[-1200:])
            return 1

        shard_log = tmp / "shard.log"
        shard = subprocess.Popen([str(SERVER), "--no-save"], env=shard_env,
                                 stdout=shard_log.open("wb"), stderr=subprocess.STDOUT)
        if not wait_for(lambda: logged(shard_log, f"[announce] connected to 127.0.0.1:{gateway_port}"), 60.0):
            print("FAIL presence_join_drill: the shard never announced itself to the gateway")
            print(shard_log.read_text(encoding="utf-8", errors="replace")[-1600:])
            return 1
        if not logged(shard_log, "[server] presence: on"):
            print("FAIL presence_join_drill: the shard did not turn presence on")
            print(shard_log.read_text(encoding="utf-8", errors="replace")[-1600:])
            return 1
        if not wait_for(lambda: logged(gateway_log, "1 live shard"), 30.0):
            print("FAIL presence_join_drill: the gateway never indexed the shard")
            print(gateway_log.read_text(encoding="utf-8", errors="replace")[-1200:])
            return 1
        print("[drill] PASS presence_join: the shard announced itself, and the gateway indexed it")

        for name, account, die in (("moon", "device1.account", False), ("sun", "device2.account", True)):
            clients.append(start_client(tmp, name, tmp / f"{name}.join", tmp / account, tmp / f"{name}.log", die))

        def established(name: str) -> bool:
            return logged(tmp / f"{name}.log", "[joinclient] established:")

        # Placement is answered once, and a gateway that has just indexed the shard answers `ready` immediately; a
        # client that raced the index would exit with `no seat`, which the log then shows rather than hiding.
        for name in ("moon", "sun"):
            if not wait_for(lambda: established(name), args.timeout + 30):
                print(f"FAIL presence_join_drill: {name} never seated a session")
                print((tmp / f"{name}.log").read_text(encoding="utf-8", errors="replace")[-1200:])
                print(shard_log.read_text(encoding="utf-8", errors="replace")[-1600:])
                return 1
        print("[drill] PASS presence_join: both clients were placed and admitted with a minted ticket")

        if not wait_for(lambda: pd.rows_for(args.url, moon) == 1 and pd.rows_for(args.url, sun) == 1,
                        args.timeout):
            print(f"FAIL presence_join_drill: the site does not show two players "
                  f"(moon={pd.rows_for(args.url, moon)}, sun={pd.rows_for(args.url, sun)})")
            print(shard_log.read_text(encoding="utf-8", errors="replace")[-2000:])
            return 1
        print("[drill] PASS presence_join: the site shows both seats, each on the launch's own account")

        # ---- the clean close ---------------------------------------------------------------------------------
        (tmp / "moon.quit").write_text("close\n", encoding="utf-8")
        closed_at = time.time()
        if not wait_for(lambda: pd.rows_for(args.url, moon) == 0, args.depart_timeout):
            print("FAIL presence_join_drill: a clean close did not remove the row")
            print(shard_log.read_text(encoding="utf-8", errors="replace")[-2000:])
            return 1
        clean_seconds = time.time() - closed_at
        if pd.rows_for(args.url, sun) != 1:
            print("FAIL presence_join_drill: the clean close removed the *other* player's row")
            return 1
        if clients[0].poll() != 0:
            print(f"FAIL presence_join_drill: the clean close exited {clients[0].poll()}")
            return 1
        if not logged(tmp / "moon.log", "[joinclient] clean leave: sent Disconnect"):
            print("FAIL presence_join_drill: the clean close did not say it sent a Disconnect")
            return 1
        print(f"[drill] PASS presence_join: a clean close is one player fewer in {clean_seconds:.1f} s, "
              f"and the other still stands")

        # ---- the kill ----------------------------------------------------------------------------------------
        (tmp / "sun.quit").write_text("kill\n", encoding="utf-8")
        killed_at = time.time()
        # A killed client is the *absence* of a message, so the proof that this half is a kill rather than a close is that
        # the shard still holds the peer a few seconds later. It only learns otherwise from the session's idle timeout.
        time.sleep(3.0)
        peers = 0
        for line in shard_log.read_text(encoding="utf-8", errors="replace").splitlines():
            marker = "peers="
            at = line.find(marker)
            if at >= 0:
                tail = line[at + len(marker):].split()[0] if line[at + len(marker):].strip() else ""
                if tail.isdigit():
                    peers = int(tail)
        if peers < 1:
            print("FAIL presence_join_drill: the shard dropped the killed client at once, so this is not the idle timeout")
            return 1
        if pd.rows_for(args.url, sun) != 1:
            print("FAIL presence_join_drill: the killed client's row was removed before the shard noticed the loss")
            return 1
        if not wait_for(lambda: pd.rows_for(args.url, sun) == 0, args.depart_timeout):
            print("FAIL presence_join_drill: a killed client's row never went away")
            print(shard_log.read_text(encoding="utf-8", errors="replace")[-2000:])
            return 1
        kill_seconds = time.time() - killed_at
        if not logged(tmp / "sun.log", "[joinclient] die: leaving without a Disconnect packet"):
            print("FAIL presence_join_drill: the killed client sent a Disconnect")
            return 1
        print(f"[drill] PASS presence_join: a killed client is one player fewer in {kill_seconds:.1f} s "
              f"(the shard held the seat 3 s after the kill, so the idle timeout was what ended it)")
        print("[drill] PASS presence_join: 5/5 - announced, placed, seated twice, clean close, kill")
        return 0
    finally:
        for process in clients:
            if process.poll() is None:
                subprocess.run(["taskkill", "/PID", str(process.pid), "/F"], capture_output=True, check=False)
        for process in (shard, gateway):
            if process is not None:
                pd.stop(process)
        if origin is not None:
            if args.keep:
                print(f"presence_join_drill: site left running on {base}")
            else:
                pd.stop(origin)
        else:
            pass


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
