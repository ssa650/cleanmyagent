#!/usr/bin/env python3
"""Synthetic OpenCode V2 CLI fixture for CleanMyAgent tests.

Models session list, documented session.message.list API calls, official session
export/import, and V2 import collision/readback behavior using a disposable JSON state.
"""
import json
import os
import sys
import time


def log_call(args):
    path = os.environ.get("FAKE_OPENCODE_LOG")
    if not path:
        return
    with open(path, "a", encoding="utf-8") as handle:
        handle.write(
            json.dumps({"cwd": os.getcwd(), "args": args, "args_joined": " ".join(args)}) + "\n"
        )


def load_json(path, default):
    if not path or not os.path.exists(path):
        return default
    with open(path, "r", encoding="utf-8") as handle:
        return json.load(handle)


def save_state(path, state):
    tmp = f"{path}.tmp-{os.getpid()}"
    with open(tmp, "w", encoding="utf-8") as handle:
        json.dump(state, handle)
    os.replace(tmp, path)


def emit(value):
    sys.stdout.write(json.dumps(value) + "\n")
    sys.stdout.flush()


def die(message, code=1):
    sys.stderr.write(message + "\n")
    raise SystemExit(code)


def config():
    return load_json(os.environ.get("FAKE_OPENCODE_CONFIG"), {})


def state_path():
    return os.environ.get("FAKE_OPENCODE_STATE")


def state():
    return load_json(state_path(), {"sessions": []})


def canonical(path):
    return os.path.realpath(path) if path else path


def parse_params(args):
    params = {}
    index = 0
    while index < len(args):
        if args[index] == "--param" and index + 1 < len(args):
            key, _, value = args[index + 1].partition("=")
            params[key] = value
            index += 2
        else:
            index += 1
    return params


def session_metadata(entry):
    info = entry.get("info", {})
    location = info.get("location", {})
    payload = {
        "id": info.get("id"),
        "title": info.get("title", ""),
        "updated": info.get("time", {}).get("updated", 0),
        "created": info.get("time", {}).get("created", 0),
        "projectId": info.get("projectID", ""),
        "directory": location.get("directory", ""),
    }
    if info.get("archived"):
        payload["archived"] = True
    return payload


def main():
    args = sys.argv[1:]
    log_call(args)
    cfg = config()

    if args == ["--version"] or args[:1] == ["--version"]:
        sys.stdout.write(cfg.get("version", "opencode v2.6.4") + "\n")
        return

    # Terminal launcher invocation: `opencode --session <fresh-id> [--server URL]` (interactive TUI).
    if "--session" in args or "-s" in args:
        return

    if args and args[0] == "session" and len(args) >= 2 and "--help" in args:
        sub = args[1]
        if sub == "list":
            text = "USAGE\n  opencode session list [flags]\nFLAGS\n  --format choice\n"
            if not cfg.get("help_no_max_count"):
                text += "  --max-count, -n integer\n"
            sys.stdout.write(text)
            return
        if sub == "export":
            text = "USAGE\n  opencode session export [flags] [<session>]\nFLAGS\n"
            if not cfg.get("help_no_export_sanitize"):
                text += "  --sanitize\n"
            sys.stdout.write(text)
            return
        if sub == "import":
            text = "USAGE\n  opencode session import [flags] <file>\nFLAGS\n"
            if not cfg.get("help_no_import_directory"):
                text += "  --directory string\n"
            sys.stdout.write(text)
            return

    if args[:2] == ["api", "session.message.list"]:
        if cfg.get("api_unsupported"):
            die("unknown operation: session.message.list")
        if cfg.get("message_list_fail"):
            die("mock OpenCode server error")
        params = parse_params(args[2:])
        session_id = params.get("sessionID", "")
        entries = state().get("sessions", [])
        session = next((s for s in entries if s.get("info", {}).get("id") == session_id), None)
        if session is None:
            die(f"HTTP 404: session not found: {session_id}")
        cursor = params.get("cursor")
        if cursor is not None and "order" in params:
            die("InvalidCursorError: Cursor cannot be combined with order")
        if cursor is None:
            order = params.get("order", "asc")
        else:
            order = "asc" if cursor.startswith("cur:") else "desc"
        messages = session.get("messages", [])
        if order == "desc":
            messages = list(reversed(messages))
        offset = 0
        if cursor and cursor.startswith("cur:"):
            try:
                offset = int(cursor.split(":", 1)[1])
            except ValueError:
                offset = 0
        requested_limit = 100
        try:
            requested_limit = int(params.get("limit", "100"))
        except ValueError:
            requested_limit = 100
        page_size = max(1, min(requested_limit, int(cfg.get("page_size", 100))))
        page = messages[offset : offset + page_size]
        if not page:
            emit({"data": [], "cursor": {"previous": None, "next": None}})
            return
        next_cursor = f"cur:{offset + len(page)}"
        emit({"data": page, "cursor": {"previous": None, "next": next_cursor}})
        return

    if args[:2] == ["session", "list"]:
        if cfg.get("list_fail"):
            die("session list failed")
        direction = canonical(os.getcwd())
        max_count = None
        if "--max-count" in args:
            try:
                max_count = int(args[args.index("--max-count") + 1])
            except (ValueError, IndexError):
                max_count = None
        entries = []
        for entry in state().get("sessions", []):
            directory = entry.get("info", {}).get("location", {}).get("directory", "")
            if cfg.get("ignore_project_scope") or canonical(directory) == direction:
                entries.append(session_metadata(entry))
        entries.extend(cfg.get("extra_sessions", []))
        entries.sort(key=lambda item: (item.get("updated", 0), item.get("id", "")), reverse=True)
        cap = cfg.get("max_count")
        if max_count is not None:
            cap = max_count if cap is None else min(cap, max_count)
        elif cap is None:
            cap = 100
        entries = entries[:cap]
        sys.stdout.write(json.dumps(entries, indent=2) + "\n")
        return

    if args[:2] == ["session", "export"]:
        if cfg.get("export_unsupported"):
            die("unknown command 'export'")
        if len(args) < 3:
            die("usage: opencode session export <id>")
        session_id = args[2]
        sanitize = "--sanitize" in args
        session = next(
            (s for s in state().get("sessions", []) if s.get("info", {}).get("id") == session_id),
            None,
        )
        if session is None:
            die(f"HTTP 404: Session not found: {session_id}")
        if not sanitize:
            sys.stdout.write(json.dumps(session, indent=2) + "\n")
            return
        info = dict(session.get("info", {}))
        info["title"] = f"[redacted:session-title:{session_id}]"
        info["location"] = {"directory": f"/[redacted:session-directory:{session_id}]"}
        messages = []
        for message in session.get("messages", []):
            copy = json.loads(json.dumps(message))
            if copy.get("type") == "user":
                copy["text"] = f"[redacted:text:{copy.get('id')}]"
            elif copy.get("type") == "assistant":
                for block in copy.get("content", []):
                    if block.get("type") == "text":
                        block["text"] = f"[redacted:text:{copy.get('id')}]"
            elif copy.get("type") == "compaction":
                copy["summary"] = f"[redacted:text:{copy.get('id')}]"
            messages.append(copy)
        emit({"info": info, "messages": messages})
        return

    if args[:2] == ["session", "import"]:
        if cfg.get("fail_import"):
            die("import exploded")
        if len(args) < 3:
            die("usage: opencode session import <file> --directory <dir>")
        file_path = args[2]
        directory = canonical(os.getcwd())
        if "--directory" in args:
            directory = canonical(args[args.index("--directory") + 1])
        try:
            with open(file_path, "r", encoding="utf-8") as handle:
                payload = json.load(handle)
        except Exception as error:
            die(f"invalid import JSON: {error}")
        if not isinstance(payload.get("info"), dict) or not isinstance(payload.get("messages"), list):
            die("invalid import format: expected info and messages")
        info = payload["info"]
        messages = payload["messages"]
        session_id = info.get("id")
        if not isinstance(session_id, str) or not session_id.startswith("ses"):
            die("invalid session id")
        for index, message in enumerate(messages):
            if not isinstance(message, dict) or not str(message.get("id", "")).startswith("msg_"):
                die(f"Missing key at messages[{index}].id")
            if message.get("type") == "user":
                if "text" not in message:
                    die(f"Missing key at messages[{index}].text")
            elif message.get("type") == "assistant":
                for key in ["agent", "model", "content", "time"]:
                    if key not in message:
                        die(f"Missing key at messages[{index}].{key}")
                if "completed" not in message.get("time", {}) or "finish" not in message:
                    die(f"Invalid assistant message at messages[{index}]")
            else:
                die(f"Unsupported message type at messages[{index}]")
        current = state()
        existing_sessions = {s.get("info", {}).get("id") for s in current.get("sessions", [])}
        existing_messages = {
            m.get("id")
            for s in current.get("sessions", [])
            for m in s.get("messages", [])
        }
        if session_id in existing_sessions:
            sys.stdout.write("Session already exists\n")
            return
        for message in messages:
            if message.get("id") in existing_messages:
                sys.stdout.write("Session already exists\n")
                return
        stored_info = json.loads(json.dumps(info))
        stored_info["projectID"] = "mock-project"
        stored_info["location"] = {"directory": directory}
        stored_info.setdefault("time", {})["updated"] = int(time.time() * 1000)
        stored_messages = json.loads(json.dumps(messages))
        if cfg.get("drop_assistant_on_import"):
            stored_messages = [m for m in stored_messages if m.get("type") != "assistant"]
        if cfg.get("corrupt_readback"):
            for message in stored_messages:
                if message.get("type") == "assistant":
                    for block in message.get("content", []):
                        if block.get("type") == "text":
                            block["text"] = "CORRUPTED READBACK"
                    break
        current.setdefault("sessions", []).append({"info": stored_info, "messages": stored_messages})
        save_state(state_path(), current)
        sys.stdout.write(f"Imported session: {session_id}\n")
        return

    die(f"unexpected args: {args}")


if __name__ == "__main__":
    main()
