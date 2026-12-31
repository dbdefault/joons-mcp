#!/usr/bin/env python3
"""Build all or selected JOONS 3.0 MCP modules from the integrated suite."""

import argparse
import json
import pathlib
import subprocess
import sys


def main() -> int:
    root = pathlib.Path(__file__).resolve().parent.parent
    manifest = json.loads((root / "modules.json").read_text(encoding="utf-8"))
    modules = manifest["modules"]

    parser = argparse.ArgumentParser(description="Build JOONS 3.0 MCP modules")
    parser.add_argument("--list", action="store_true", help="List available modules and exit")
    parser.add_argument("--only", nargs="+", help="Build only the specified module names")
    parser.add_argument("--test", action="store_true", help="Run cargo test instead of cargo build --release")
    parser.add_argument("--offline", action="store_true", help="Pass --offline to cargo")
    args = parser.parse_args()

    if args.list:
        for m in modules:
            print(f"{m['name']:16s} [{m['category']:9s}] {m['tag']} - {m['summary']}")
        return 0

    selected = modules
    if args.only:
        wanted = set(args.only)
        selected = [m for m in modules if m["name"] in wanted]
        missing = wanted - {m["name"] for m in selected}
        if missing:
            print(f"Unknown modules: {sorted(missing)}", file=sys.stderr)
            return 2

    cmd = ["cargo", "test" if args.test else "build"]
    if not args.test:
        cmd.append("--release")
    cmd.append("--locked")
    if args.offline:
        cmd.append("--offline")

    import os
    failed = []
    for m in selected:
        mod_dir = root / m["path"]
        mod_env = os.environ.copy()
        tag = m.get("tag", "")
        source_rev = m.get("source_rev", "")
        if not source_rev and "-" in tag:
            cand = tag.split("-", 1)[1]
            if len(cand) >= 7 and all(c in "0123456789abcdefABCDEF" for c in cand):
                source_rev = cand
        if source_rev:
            mod_env["JOONS_BUILD_SHA"] = source_rev
        print(f"=== {m['name']} ({' '.join(cmd)}) ===", flush=True)
        res = subprocess.run(cmd, cwd=mod_dir, env=mod_env)
        if res.returncode != 0:
            failed.append(m["name"])

    if failed:
        print(f"FAILED: {failed}", file=sys.stderr)
        return 1
    print(f"OK: {len(selected)} module(s) succeeded.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
