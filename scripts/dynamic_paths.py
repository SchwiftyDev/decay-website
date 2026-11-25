"""The origin's dynamic prefixes, read from the one place that declares them.

`http::edge::DYNAMIC_PREFIXES` decides what the origin refuses, what the Worker proxies, what the zone routes must
cover and which links a static page may leave unresolved. Four scripts need that list. A second copy is how `/home`
shipped as a fabricated snapshot for weeks: the page contracts had their own list, it never mentioned the page, and
every gate passed while the live home invented forty games.
"""

from __future__ import annotations

import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
EDGE_RS = ROOT / "crates" / "decay-web" / "src" / "http" / "edge.rs"


def dynamic_prefixes(source: Path = EDGE_RS) -> list[str]:
    """The paths the origin answers itself, in source order."""
    text = source.read_text(encoding="utf-8")
    try:
        block = text.split("pub const DYNAMIC_PREFIXES", 1)[1].split("];", 1)[0]
    except IndexError as error:
        raise SystemExit(f"{source}: DYNAMIC_PREFIXES not found") from error
    prefixes = re.findall(r'"([^"]+)"', block)
    if not prefixes:
        raise SystemExit(f"{source}: DYNAMIC_PREFIXES is empty")
    return prefixes


def owns(prefixes: list[str], path: str) -> bool:
    """Whether the origin owns a path: one page, or itself and everything under it.

    Must agree with `is_dynamic` in Rust and its copy in the Worker. The root is one page: as a plain prefix it would
    own every path the site serves.
    """
    for prefix in prefixes:
        if prefix == "/":
            if path == "/":
                return True
        elif prefix.endswith("/"):
            if path == prefix[:-1] or path.startswith(prefix):
                return True
        elif path == prefix or path.startswith(prefix + "/"):
            return True
    return False
