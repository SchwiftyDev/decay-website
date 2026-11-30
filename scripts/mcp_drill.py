#!/usr/bin/env python3
"""I9's lane: an agent opens a document, reads it, applies ops, saves it, and is refused without the grant.

The chain under test is the product's, not a mock: `decay-mcp` (the stdio adapter) drives `decaydocd` (the headless host
that links the engine's own `node_codec` and `apply_op`), and the grant is a file the host reads on every mutation.

The lane:
  open · read 35 nodes · apply 3 ops · save · publish refused (no grant) · grant · save again
and then the falsifier: revoke the grant and repeat - every mutating call answers `grant-required <scope>` and the
document's hash does not move.

Usage:
  python website/scripts/mcp_drill.py --mcp website/target/debug/decay-mcp.exe \\
      --host decay/build/tools/docserver/decaydocd.exe --document decay/projects/salvage/salvage.cbnodes
"""

from __future__ import annotations

import argparse
import json
import pathlib
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parents[2]
SCOPE = "project:salvage:write"

disagreements = 0


def agree(condition: bool, sentence: str) -> None:
    global disagreements
    if condition:
        print(f"ok   {sentence}")
    else:
        disagreements += 1
        print(f"FAIL {sentence}")


class Session:
    """One MCP session: newline-delimited JSON-RPC on the adapter's stdin/stdout."""

    def __init__(self, command: list[str]) -> None:
        self.process = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                        stderr=subprocess.PIPE, text=True, encoding="utf-8")
        self.next_id = 0

    def call(self, method: str, params: dict | None = None) -> dict:
        self.next_id += 1
        body = {"jsonrpc": "2.0", "id": self.next_id, "method": method}
        if params is not None:
            body["params"] = params
        assert self.process.stdin is not None
        self.process.stdin.write(json.dumps(body) + "\n")
        self.process.stdin.flush()
        assert self.process.stdout is not None
        line = self.process.stdout.readline()
        if not line:
            raise SystemExit(f"decay-mcp stopped answering after {method}: {self.process.stderr.read()[-600:]}")
        return json.loads(line)

    def tool(self, name: str, arguments: dict) -> tuple[bool, str]:
        answer = self.call("tools/call", {"name": name, "arguments": arguments})
        result = answer.get("result") or {}
        text = "\n".join(part.get("text", "") for part in result.get("content", []))
        return bool(result.get("isError")), text

    def close(self) -> None:
        assert self.process.stdin is not None
        self.process.stdin.close()
        self.process.wait(timeout=20)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--mcp", type=pathlib.Path, default=ROOT / "website" / "target" / "debug" / "decay-mcp.exe")
    parser.add_argument("--host", type=pathlib.Path,
                        default=ROOT / "decay" / "build" / "tools" / "docserver" / "decaydocd.exe")
    parser.add_argument("--document", type=pathlib.Path,
                        default=ROOT / "decay" / "projects" / "salvage" / "salvage.cbnodes")
    arguments = parser.parse_args()

    for path in (arguments.mcp, arguments.host, arguments.document):
        if not path.is_file():
            print(f"FAIL {path} is missing; build it first")
            print("mcp: FAIL (1 disagreement(s))")
            return 1

    with tempfile.TemporaryDirectory(prefix="decay-mcp-") as temporary:
        work = pathlib.Path(temporary)
        project = work / "project.cbnodes"
        project.write_bytes(arguments.document.read_bytes())
        saved = work / "saved.cbnodes"
        grant = work / "grant.txt"

        session = Session([str(arguments.mcp), "--host", str(arguments.host), "--grant", str(grant),
                           "--scope", SCOPE])
        hello = session.call("initialize", {"protocolVersion": "2024-11-05", "capabilities": {},
                                           "clientInfo": {"name": "mcp-drill", "version": "1"}})
        agree(hello.get("result", {}).get("serverInfo", {}).get("name") == "decay-mcp",
              "the adapter answers initialize")
        listing = session.call("tools/list")
        names = [tool["name"] for tool in listing.get("result", {}).get("tools", [])]
        agree(names == ["doc_open", "doc_read", "doc_apply", "doc_save", "doc_hash"],
              f"five tools, in order: {', '.join(names)}")

        failed, text = session.tool("doc_open", {"path": str(project)})
        agree(not failed and text.startswith("ok 35"), f"open · {text.strip()}")
        failed, text = session.tool("doc_read", {})
        nodes = [line for line in text.splitlines() if line.startswith("node ")]
        agree(not failed and len(nodes) == 35 and any(line.endswith("Script SalvageRules") for line in nodes),
              f"read · {len(nodes)} nodes, and the rules script is one of them")

        failed, before = session.tool("doc_hash", {})
        agree(not failed, f"hash before · {before.strip()}")

        # The first save is refused: the grant file does not exist yet.
        failed, text = session.tool("doc_apply", {"ops": [
            {"kind": "set", "node": "a11ce00000000000:0000000000000001", "owner": "Node", "field": "name",
             "value": "Salvage"},
        ]})
        agree(failed and f"grant-required {SCOPE}" in text, f"apply without the grant · {text.strip()}")

        grant.write_text(f"{SCOPE}\n", encoding="utf-8")
        failed, text = session.tool("doc_apply", {"ops": [
            {"kind": "set", "node": "a11ce00000000000:0000000000000001", "owner": "Node", "field": "name",
             "value": "Salvage"},
            {"kind": "set", "node": "a11ce00000000000:0000000000000006", "owner": "Node", "field": "name",
             "value": "Crate 1 (salvaged)"},
            {"kind": "set", "node": "a11ce00000000000:0000000000000006", "owner": "Part", "field": "transparency",
             "value": "0.4"},
        ]})
        agree(not failed, f"apply 3 ops with the grant · {text.strip().splitlines()[-1]}")

        failed, text = session.tool("doc_save", {"path": str(saved)})
        agree(not failed and saved.is_file(), f"save · {text.strip()}")
        failed, after = session.tool("doc_hash", {})
        agree(not failed and after != before, f"the document moved · {before.strip()} -> {after.strip()}")

        # A save is the codec's own text: reopening it answers the same hash, and a second save is byte-identical.
        again = work / "again.cbnodes"
        failed, _ = session.tool("doc_save", {"path": str(again)})
        agree(not failed and again.read_bytes() == saved.read_bytes(), "a second save is byte-identical")
        saved_text = saved.read_text(encoding="utf-8")
        agree("Crate 1 (salvaged)" in saved_text and "field Part transparency 0.4" in saved_text,
              "the saved text carries the three edited values")

        # Falsifier: revoke the grant and repeat. Every mutation refuses and the hash stays where the save left it.
        grant.unlink()
        failed, text = session.tool("doc_apply", {"ops": [
            {"kind": "set", "node": "a11ce00000000000:0000000000000001", "owner": "Node", "field": "name",
             "value": "Nope"},
        ]})
        agree(failed and f"grant-required {SCOPE}" in text, f"apply after revoke · {text.strip()}")
        failed, text = session.tool("doc_save", {})
        agree(failed and f"grant-required {SCOPE}" in text, f"save after revoke · {text.strip()}")
        failed, unchanged = session.tool("doc_hash", {})
        agree(not failed and unchanged == after, f"and the document did not move · {unchanged.strip()}")

        session.close()

    if disagreements != 0:
        print(f"mcp: FAIL ({disagreements} disagreement(s))")
        return 1
    print("mcp: PASS (0 disagreement(s))")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
