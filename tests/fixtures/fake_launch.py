#!/usr/bin/env python3
"""Mock official agent CLI used only to verify explicit fresh-chat launch behavior."""
import json
import os
import sys


def main():
    kind = os.environ.get("FAKE_LAUNCH_KIND", "unknown")
    stdin_text = ""
    if not sys.stdin.isatty():
        stdin_text = sys.stdin.read()
    record = {
        "kind": kind,
        "argv": sys.argv[1:],
        "cwd": os.getcwd(),
        "stdin": stdin_text,
    }
    path = os.environ.get("FAKE_LAUNCH_LOG")
    if path:
        with open(path, "a", encoding="utf-8") as handle:
            handle.write(json.dumps(record) + "\n")
    sys.stdout.write(f"fake {kind} launch completed\n")
    code = os.environ.get("FAKE_LAUNCH_EXIT")
    if code:
        raise SystemExit(int(code))


if __name__ == "__main__":
    main()
