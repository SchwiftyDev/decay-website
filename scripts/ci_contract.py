#!/usr/bin/env python3
"""The local half of plan row L7: the CI workflow is pinned, and it runs the gate that exists.

Row L7 asks that `gate.bat` passes on `windows-latest` from a clean checkout with pinned tools.
A workflow file nobody can check is a sentence, so this lane reads `.github/workflows/*.yml` and
refuses the four ways that sentence stops being true:

  - an action pinned to a branch (`@main`, `@master`, `@latest`) instead of a release or a commit;
  - a `toolchain:` that disagrees with the version the gate was verified against, or one that is
    not an exact version at all;
  - a job without `runs-on` or `timeout-minutes`, so a hung runner bills for six hours;
  - a `run:` step that names a script this tree does not have, or that never runs the gate.

`rust-toolchain.toml` must declare the pieces the gate uses (`rustfmt`, `clippy`), because a
workflow that pins a compiler without the tools `check.bat` calls fails on the runner instead of
here. Python is pinned the same way, from the workflow's own `python-version`.

Usage:
  python scripts/ci_contract.py            # check
  python scripts/ci_contract.py --list     # print what each workflow runs
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
WORKFLOWS = ROOT / ".github" / "workflows"
TOOLCHAIN = ROOT / "rust-toolchain.toml"
GATE = "check.bat"

# A release tag, a version tag, or a full commit. `@v4` is a release; `@main` is a moving target and
# is refused, because a green run has to name the code that produced it.
PINNED_ACTION = re.compile(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+@(v\d+(\.\d+)*|\d+(\.\d+)*|[0-9a-f]{40})$")
BRANCHES = {"main", "master", "head", "latest", "stable", "beta", "nightly"}
EXACT_VERSION = re.compile(r"^\d+\.\d+(\.\d+)?$")
REPO_PATH = re.compile(r"\b((?:scripts|tools|deploy|static)/[A-Za-z0-9_./-]+|check\.bat|build\.bat)\b")


def workflows() -> list[Path]:
    return sorted(WORKFLOWS.glob("*.yml")) + sorted(WORKFLOWS.glob("*.yaml"))


def load(path: Path) -> dict:
    try:
        import yaml  # the tree already needs it for nothing else; a missing yaml is a missing lane
    except ImportError:  # pragma: no cover - the gate runs where PyYAML is installed
        raise SystemExit("FAIL ci_contract: PyYAML is not installed, so the workflow cannot be read")
    return yaml.safe_load(path.read_text(encoding="utf-8")) or {}


def trigger(workflow: dict) -> object:
    # PyYAML reads the bare key `on:` as the boolean True, which is the one yaml trap in this file.
    return workflow.get("on", workflow.get(True))


def needs_pin(path: Path, workflow: dict) -> list[str]:
    """The version the gate was verified against. Declared once, compared everywhere."""
    declared = str((workflow.get("env") or {}).get("RUSTC_VERSION", "")).strip()
    if not declared:
        return [f"{path.name}: no `env: RUSTC_VERSION`, so nothing says which compiler this gate means"]
    if not EXACT_VERSION.match(declared):
        return [f"{path.name}: RUSTC_VERSION {declared!r} is not an exact version"]
    return []


def check_toolchain(problems: list[str]) -> str:
    if not TOOLCHAIN.is_file():
        problems.append("rust-toolchain.toml is missing; the gate's tools are then whatever the machine has")
        return ""
    text = TOOLCHAIN.read_text(encoding="utf-8")
    channel = re.search(r'^channel\s*=\s*"([^"]+)"', text, re.MULTILINE)
    components = re.search(r"^components\s*=\s*\[([^\]]*)\]", text, re.MULTILINE)
    if not channel:
        problems.append("rust-toolchain.toml declares no channel")
        return ""
    named = set(re.findall(r'"([^"]+)"', components.group(1))) if components else set()
    for tool in ("rustfmt", "clippy"):
        if tool not in named:
            problems.append(f"rust-toolchain.toml does not declare {tool}, which check.bat runs")
    return channel.group(1)


def check_workflow(path: Path, gate_channel: str) -> list[str]:
    problems: list[str] = []
    workflow = load(path)
    if not trigger(workflow):
        problems.append(f"{path.name}: no trigger, so it never runs")
    if workflow.get("permissions") is None:
        problems.append(f"{path.name}: no `permissions:` block; a token with default rights is not pinned")
    problems += needs_pin(path, workflow)

    pins: set[str] = set()
    ran_gate = False
    for name, job in (workflow.get("jobs") or {}).items():
        if job.get("runs-on") is None:
            problems.append(f"{path.name}: job {name} has no runs-on")
        if job.get("timeout-minutes") is None:
            problems.append(f"{path.name}: job {name} has no timeout-minutes; a hung runner bills for hours")
        for step in job.get("steps") or []:
            uses = step.get("uses")
            if uses:
                if not PINNED_ACTION.match(str(uses)):
                    problems.append(
                        f"{path.name}: step {step.get('name', uses)!r} uses {uses}, which is a branch or an "
                        "unversioned action; pin a release tag or a commit"
                    )
                else:
                    pins.add(str(uses).split("@", 1)[1])
            toolchain = (step.get("with") or {}).get("toolchain")
            if toolchain:
                if not EXACT_VERSION.match(str(toolchain)):
                    problems.append(f"{path.name}: toolchain {toolchain!r} is not an exact version")
                elif gate_channel and str(toolchain) != str(workflow.get("env", {}).get("RUSTC_VERSION", "")):
                    problems.append(
                        f"{path.name}: toolchain {toolchain} disagrees with RUSTC_VERSION "
                        f"{workflow.get('env', {}).get('RUSTC_VERSION')}"
                    )
            python_version = (step.get("with") or {}).get("python-version")
            if python_version and not EXACT_VERSION.match(str(python_version)):
                problems.append(f"{path.name}: python-version {python_version!r} is not an exact version")
            for line in str(step.get("run", "")).splitlines():
                if GATE in line:
                    ran_gate = True
                for relative in REPO_PATH.findall(line):
                    if not (ROOT / relative).exists():
                        problems.append(f"{path.name}: step runs {relative}, which this tree does not have")
    if not ran_gate:
        problems.append(f"{path.name}: no step runs {GATE}, so the workflow proves something else")
    return problems


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--list", action="store_true", help="print the workflows and what they run")
    args = parser.parse_args(argv)

    files = workflows()
    if not files:
        print("FAIL ci_contract: .github/workflows holds no workflow, so row L7 has no lane")
        return 1
    problems: list[str] = []
    channel = check_toolchain(problems)
    for path in files:
        problems += check_workflow(path, channel)
        if args.list:
            workflow = load(path)
            for name, job in (workflow.get("jobs") or {}).items():
                for step in job.get("steps") or []:
                    what = step.get("uses") or str(step.get("run", "")).strip().splitlines()[0]
                    print(f"{path.name}: {name}: {step.get('name', '')}: {what}")

    if problems:
        print(f"FAIL ci_contract: {len(problems)} problem(s) in {len(files)} workflow(s)")
        for problem in problems:
            print(f"  {problem}")
        return 1
    # The workflow's own pin is the one that matters: it is what the runner installs, whether the
    # development machine happens to say `stable`.
    pinned = {
        str((load(path).get("env") or {}).get("RUSTC_VERSION", "")) for path in files
    }
    print(
        f"PASS ci_contract: {len(files)} workflow(s) pinned, each runs {GATE}, and every path they "
        f"name exists (rust {', '.join(sorted(pinned))}; local channel {channel or 'unset'})"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
