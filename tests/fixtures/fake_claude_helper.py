#!/usr/bin/env python3
"""Synthetic Claude Agent SDK helper fixture for CleanMyAgent tests.

Mirrors the JSON envelope of sidecar/claude_sessions.ts using only fixture data.
"""
import json
import os
import sys


def emit(value):
    sys.stdout.write(json.dumps(value) + "\n")
    sys.stdout.flush()


def fail(code, message):
    emit({"ok": False, "code": code, "error": message})
    raise SystemExit(1)


def log_call(args):
    path = os.environ.get("FAKE_CLAUDE_LOG")
    if not path:
        return
    with open(path, "a", encoding="utf-8") as handle:
        handle.write(
            json.dumps(
                {
                    "claude_config_dir": os.environ.get("CLAUDE_CONFIG_DIR"),
                    "args": args,
                    "args_joined": " ".join(args),
                }
            )
            + "\n"
        )


def load_config():
    path = os.environ.get("FAKE_CLAUDE_CONFIG")
    if not path:
        return {"sessions": []}
    with open(path, "r", encoding="utf-8") as handle:
        return json.load(handle)


def parse_flag(args, flag):
    if flag not in args:
        return None
    index = args.index(flag)
    if index + 1 >= len(args):
        return None
    value = args[index + 1]
    return None if value.startswith("--") else value


def main():
    args = sys.argv[1:]
    log_call(args)
    config = load_config()
    command = args[0] if args else ""

    if command == "list":
        if config.get("list_code") == "UNSUPPORTED":
            fail("UNSUPPORTED", "listSessions is not a function")
        if config.get("list_code") == "FAILED":
            fail("FAILED", "mock list failure")
        directory = parse_flag(args, "--dir")
        include_worktrees = parse_flag(args, "--include-worktrees") == "true"
        sessions = list(config.get("sessions", []))
        if config.get("leak_outside"):
            sessions.append(
                {
                    "sessionId": "leaked-outside-session",
                    "summary": "Outside project leaked by mocked helper",
                    "cwd": "/tmp/cma-outside-root",
                    "lastModified": 1797336300000,
                }
            )
        if directory is not None:
            directory = os.path.realpath(directory)
            selected = []
            for session in sessions:
                cwd = session.get("cwd")
                if not cwd:
                    continue
                cwd_real = os.path.realpath(cwd)
                if cwd_real == directory:
                    selected.append(session)
                elif include_worktrees and session.get("worktree_root") and os.path.realpath(session["worktree_root"]) == directory:
                    selected.append(session)
            sessions = selected
        complete = config.get("list_complete", True)
        emit(
            {
                "ok": True,
                "sessions": sessions,
                "deleteSupported": True,
                "complete": complete,
                "truncated": not complete,
                "pages": config.get("list_pages", 1),
                "dir": directory,
                "includeWorktrees": include_worktrees if directory is not None else None,
            }
        )
        return

    if command == "read":
        session_id = parse_flag(args, "--id")
        directory = parse_flag(args, "--dir")
        if not session_id or not directory:
            fail("BAD_ARGS", "read requires --id and --dir")
        entry = config.get("read", {}).get(session_id, {})
        if entry.get("code") == "UNSUPPORTED":
            fail("UNSUPPORTED", "getSessionMessages is not a function")
        if entry.get("code") == "NOT_FOUND":
            fail("NOT_FOUND", f"session {session_id} not found")
        if entry.get("code") == "FAILED":
            fail("FAILED", "mock read failed")
        session_info = entry.get("info")
        if session_info is None:
            session_info = next(
                (s for s in config.get("sessions", []) if s.get("sessionId") == session_id),
                {"sessionId": session_id, "cwd": directory},
            )
        messages = entry.get("messages", [])
        complete = entry.get("complete", True)
        emit(
            {
                "ok": True,
                "sessionId": session_id,
                "info": session_info,
                "messages": messages,
                "complete": complete,
                "truncated": not complete,
                "pages": entry.get("pages", 1),
                "messageCount": len(messages),
            }
        )
        return

    if command == "delete":
        emit({"ok": True})
        return

    fail("BAD_ARGS", "unsupported command")


if __name__ == "__main__":
    main()
