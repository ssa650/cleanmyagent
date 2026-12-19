#!/usr/bin/env python3
"""Synthetic Codex app-server fixture for CleanMyAgent tests.

Speaks newline-delimited JSON-RPC over stdio using only disposable fixture data.
"""
import json
import os
import sys
import time


def log_call(method, params):
    path = os.environ.get("FAKE_CODEX_LOG")
    if not path:
        return
    try:
        with open(path, "a", encoding="utf-8") as handle:
            handle.write(json.dumps({"method": method, "params": params}) + "\n")
    except OSError:
        pass


def load_config():
    path = os.environ.get("FAKE_CODEX_CONFIG")
    if not path:
        config_dir = os.environ.get("FAKE_CODEX_CONFIG_DIR")
        if config_dir:
            home = os.environ.get("CODEX_HOME", "")
            candidate = os.path.join(config_dir, os.path.basename(home.rstrip("/")) + ".json")
            if os.path.exists(candidate):
                path = candidate
    if not path:
        return {"threads": []}
    with open(path, "r", encoding="utf-8") as handle:
        return json.load(handle)


def send(message):
    sys.stdout.write(json.dumps(message) + "\n")
    sys.stdout.flush()


def thread_summary(thread):
    keys = [
        "id",
        "name",
        "preview",
        "cwd",
        "createdAt",
        "updatedAt",
        "status",
        "path",
        "archived",
        "ephemeral",
        "cliVersion",
        "modelProvider",
        "projectId",
        "source",
    ]
    out = {key: thread[key] for key in keys if key in thread}
    out.pop("archived", None)
    return out


def paginate(items, offset, page_size):
    page = items[offset : offset + page_size]
    return page


def handle(config, message):
    method = message.get("method")
    params = message.get("params") or {}
    msg_id = message.get("id")
    if msg_id is None:
        return None
    log_call(method, params)

    if method == "initialize":
        if config.get("fail_initialize"):
            return {
                "jsonrpc": "2.0",
                "id": msg_id,
                "error": {"code": -32000, "message": "mock initialize refused"},
            }
        result = {
            "userAgent": config.get("user_agent", "cleanmyagent-mock/0.179.0 (Mac OS; arm64)"),
            "platformFamily": "unix",
            "platformOs": "macos",
        }
        if not config.get("omit_codex_home", False):
            reported = config.get("reported_home")
            if reported == "__CODEX_HOME__":
                reported = os.environ.get("CODEX_HOME", "")
            if reported == "__WRONG__":
                reported = "/tmp/not-the-selected-codex-home"
            if reported is None:
                reported = os.path.realpath(os.environ.get("CODEX_HOME", ""))
            result["codexHome"] = reported
        return {"jsonrpc": "2.0", "id": msg_id, "result": result}

    if method == "thread/list":
        archived = bool(params.get("archived", False))
        threads = [
            thread_summary(thread)
            for thread in config.get("threads", [])
            if bool(thread.get("archived", False)) == archived
        ]
        threads.sort(key=lambda t: (t.get("updatedAt", 0), t.get("id", "")), reverse=True)
        page_size = int(config.get("list_page_size", 100))
        cursor = params.get("cursor")
        offset = 0
        if isinstance(cursor, str) and cursor.startswith("list:"):
            try:
                offset = int(cursor.split(":", 1)[1])
            except ValueError:
                offset = 0
        if config.get("list_repeat_cursor"):
            page = paginate(threads, 0, page_size)
            next_cursor = "list:0" if threads else None
        else:
            page = paginate(threads, offset, page_size)
            next_cursor = f"list:{offset + len(page)}" if offset + len(page) < len(threads) else None
        return {"jsonrpc": "2.0", "id": msg_id, "result": {"data": page, "nextCursor": next_cursor}}

    if method == "thread/loaded/list":
        return {"jsonrpc": "2.0", "id": msg_id, "result": {"data": [], "nextCursor": None}}

    if method == "thread/turns/list":
        thread_id = params.get("threadId")
        thread = next((t for t in config.get("threads", []) if t.get("id") == thread_id), None)
        if thread is None:
            return {
                "jsonrpc": "2.0",
                "id": msg_id,
                "error": {"code": -32602, "message": f"thread not found: {thread_id}"},
            }
        if thread.get("turns_method_not_found"):
            return {
                "jsonrpc": "2.0",
                "id": msg_id,
                "error": {"code": -32601, "message": "Method not found"},
            }
        if "itemsView" in params:
            view = params.get("itemsView")
            if thread.get("reject_any_items_view"):
                return {
                    "jsonrpc": "2.0",
                    "id": msg_id,
                    "error": {"code": -32602, "message": "invalid params: unknown field itemsView"},
                }
            if thread.get("reject_full_items") and view == "full":
                return {
                    "jsonrpc": "2.0",
                    "id": msg_id,
                    "error": {
                        "code": -32602,
                        "message": "invalid params: unknown variant `full`, expected `summary`",
                    },
                }
        # Fixture turns are stored chronologically; app-server defaults to newest first.
        ordered = list(reversed(thread.get("turns", [])))
        page_size = int(thread.get("turns_page_size", config.get("turns_page_size", 100)))
        cursor = params.get("cursor")
        offset = 0
        if isinstance(cursor, str) and cursor.startswith("turn:"):
            try:
                offset = int(cursor.split(":", 1)[1])
            except ValueError:
                offset = 0
        page = paginate(ordered, offset, page_size)
        rendered = []
        requested_view = params.get("itemsView")
        for turn in page:
            if thread.get("turns_method_not_found"):
                continue
            out = {
                "id": turn.get("id"),
                "startedAt": turn.get("startedAt"),
                "completedAt": turn.get("completedAt"),
                "status": turn.get("status", "completed"),
            }
            if thread.get("omit_items_view_response"):
                out["items"] = turn.get("items", [])
            elif requested_view == "full" and not thread.get("reject_full_items") and not thread.get("reject_any_items_view"):
                out["itemsView"] = "full"
                out["items"] = turn.get("items", [])
            elif turn.get("itemsView") == "notLoaded" and requested_view is None:
                out["itemsView"] = "notLoaded"
                out["items"] = []
            else:
                out["itemsView"] = "summary"
                # Summary view exposes only a truncated display item; full items must come
                # from thread/items/list. The reader must not treat this as full.
                items = turn.get("items", [])
                out["items"] = items[:1] if items else []
            rendered.append(out)
        if thread.get("repeat_turn_cursor"):
            next_cursor = "turn:0" if ordered else None
        else:
            next_cursor = (
                f"turn:{offset + len(page)}" if offset + len(page) < len(ordered) else None
            )
        return {
            "jsonrpc": "2.0",
            "id": msg_id,
            "result": {"data": rendered, "nextCursor": next_cursor, "backwardsCursor": None},
        }

    if method == "thread/items/list":
        thread_id = params.get("threadId")
        turn_id = params.get("turnId")
        thread = next((t for t in config.get("threads", []) if t.get("id") == thread_id), None)
        if thread is None:
            return {
                "jsonrpc": "2.0",
                "id": msg_id,
                "error": {"code": -32602, "message": f"thread not found: {thread_id}"},
            }
        if thread.get("items_method_not_found"):
            return {
                "jsonrpc": "2.0",
                "id": msg_id,
                "error": {"code": -32601, "message": "Method not found"},
            }
        turn = next((t for t in thread.get("turns", []) if t.get("id") == turn_id), None)
        if turn is None:
            return {
                "jsonrpc": "2.0",
                "id": msg_id,
                "error": {"code": -32602, "message": f"turn not found: {turn_id}"},
            }
        raw_entries = turn.get("items_list", turn.get("items", []))
        entries = []
        base_ms = int((turn.get("startedAt") or 0) * 1000)
        for index, raw in enumerate(raw_entries):
            if isinstance(raw, dict) and "item" in raw:
                entries.append(raw)
            else:
                entries.append(
                    {
                        "turnId": turn_id,
                        "startedAtMs": base_ms + index * 1000,
                        "completedAtMs": base_ms + index * 1000 + 100,
                        "item": raw,
                    }
                )
        page_size = int(thread.get("items_page_size", config.get("items_page_size", 100)))
        cursor = params.get("cursor")
        offset = 0
        if isinstance(cursor, str) and cursor.startswith("item:"):
            try:
                offset = int(cursor.split(":", 1)[1])
            except ValueError:
                offset = 0
        page = paginate(entries, offset, page_size)
        if thread.get("repeat_item_cursor"):
            next_cursor = "item:0" if entries else None
        else:
            next_cursor = f"item:{offset + len(page)}" if offset + len(page) < len(entries) else None
        return {"jsonrpc": "2.0", "id": msg_id, "result": {"data": page, "nextCursor": next_cursor}}

    return {
        "jsonrpc": "2.0",
        "id": msg_id,
        "error": {"code": -32601, "message": f"Method not found: {method}"},
    }


def main():
    config = load_config()
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            message = json.loads(line)
        except json.JSONDecodeError:
            continue
        response = handle(config, message)
        if response is not None:
            send(response)


if __name__ == "__main__":
    main()
