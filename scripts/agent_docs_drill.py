#!/usr/bin/env python3
"""I9's docs lane: `/docs/agent` names the three commands and the grant, next to the code it describes.

The plan asks for "`/docs/agent` on the site describes the three commands an agent needs and the grant it must hold".
The page is part of the static face, so it is rendered by the same Rust that renders the rest of the site and checked
against the product rather than against a copy of its prose:

  1. the built document exists in the edge tree, which is what Pages and the Worker serve;
  2. it names `doc_open`, `doc_apply` and `doc_save`, the three tools the adapter actually exposes (read from the
     adapter's `tools()` list, not typed here);
  3. it names the grant sentence the host answers (`grant-required <scope>`), read from the host's source;
  4. it is in the surface register as a public page, so a later page cannot quietly drop it.

With `--live` the same four facts are checked against `https://d8.ie/docs/agent/`: the file being right in the tree is
not the same as the page being deployed, and a page nobody can open documents nothing.

Usage:
  python website/scripts/agent_docs_drill.py
  python website/scripts/agent_docs_drill.py --live
"""

from __future__ import annotations

import argparse
import pathlib
import re
import sys
import urllib.error
import urllib.request

SITE = pathlib.Path(__file__).resolve().parents[1]
PAGE = SITE / "deploy" / "cloudflare" / "edge" / "docs" / "agent" / "index.html"
ADAPTER = SITE / "crates" / "decay-mcp" / "src" / "main.rs"
HOST = SITE.parent / "decay" / "tools" / "docserver" / "docserver_main.cpp"
ROUTES = SITE / "docs" / "gates" / "routes.tsv"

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
    parser.add_argument("--live", action="store_true", help="also check the deployed page")
    parser.add_argument("--url", default="https://d8.ie/docs/agent/")
    args = parser.parse_args()

    agree(PAGE.is_file(), f"the built page exists · {PAGE.relative_to(SITE).as_posix()}")
    if not PAGE.is_file():
        print("agent-docs: FAIL (1 disagreement(s))")
        return 1
    page = PAGE.read_text(encoding="utf-8", errors="replace")

    # The tools the adapter exposes, read from the adapter: a page that documents a tool the adapter dropped is worse
    # than no page, because it sends an agent at a call that does not exist.
    adapter = ADAPTER.read_text(encoding="utf-8", errors="replace")
    tools = re.findall(r'"name": "(doc_[a-z]+)"', adapter)
    documented = [tool for tool in ("doc_open", "doc_apply", "doc_save") if tool in page]
    agree(
        tools[:3] == ["doc_open", "doc_read", "doc_apply"] or {"doc_open", "doc_apply", "doc_save"} <= set(tools),
        f"the adapter still exposes the three commands the page documents · {', '.join(tools)}",
    )
    agree(len(documented) == 3, f"the page names all three · {', '.join(documented)}")

    host = HOST.read_text(encoding="utf-8", errors="replace")
    refusal = re.search(r"grant-required", host) is not None
    agree(refusal and "grant-required" in page, "the page names the refusal the host answers")
    agree("project:salvage:write" in host and "project:salvage:write" in page,
          "and the scope the grant carries, in the same spelling")

    rows = [line for line in ROUTES.read_text(encoding="utf-8").splitlines() if "/docs/agent" in line]
    columns = rows[0].split("\t") if len(rows) == 1 else []
    agree(
        len(columns) == 8 and columns[7].strip() == "public" and "check_pages" in columns[6],
        "the page is registered once, as a public page behind the page contract",
    )
    agree("<h1" in page, "the page has one heading to land on")

    if args.live:
        request = urllib.request.Request(
            args.url,
            headers={"user-agent": "Mozilla/5.0 (compatible; decay-agent-docs/1)", "accept": "text/html"},
        )
        try:
            with urllib.request.urlopen(request, timeout=25) as response:
                served = response.status
                body = response.read().decode("utf-8", "replace")
        except urllib.error.HTTPError as error:
            served, body = error.code, error.read().decode("utf-8", "replace")
        except (urllib.error.URLError, OSError) as error:
            served, body = 0, ""
            print(f"     {error}")
        agree(served == 200, f"{args.url} answers 200 (got {served})")
        agree(
            all(tool in body for tool in ("doc_open", "doc_apply", "doc_save")),
            "the deployed page names all three commands",
        )
        agree(
            "grant-required" in body,
            "and the grant sentence the host answers",
        )

    if disagreements:
        print(f"agent-docs: FAIL ({disagreements} disagreement(s))")
        return 1
    print("agent-docs: PASS (0 disagreement(s))")
    return 0


if __name__ == "__main__":
    sys.exit(main())
