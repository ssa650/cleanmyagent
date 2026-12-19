/**
 * CleanMyAgent sidecar for Claude Code sessions.
 *
 * Claude Code transcript listing, reading, and deletion are exposed by Anthropic's official
 * Agent SDK. The Rust CLI invokes this helper so it never edits transcript files itself.
 * History reads use listSessions() + getSessionInfo() + getSessionMessages() only; the helper
 * never calls query() and never invokes `claude --resume`. `delete` calls the SDK's
 * deleteSession(); it never invokes `claude rm`, which keeps the transcript. Deletion is local
 * to this computer only.
 */
import * as sdk from "@anthropic-ai/claude-agent-sdk";

type Failure = { ok: false; code: "UNSUPPORTED" | "BAD_ARGS" | "NOT_FOUND" | "FAILED"; error: string };

const PAGE_SIZE = 200;
const MAX_PAGES = 100;

function emit(value: unknown): void {
  process.stdout.write(`${JSON.stringify(value)}\n`);
}

function fail(code: Failure["code"], error: string): never {
  emit({ ok: false, code, error });
  process.exit(1);
}

function errorMessage(error: unknown): string {
  if (error instanceof Error) return error.message;
  return String(error);
}

function looksUnsupported(message: string): boolean {
  return /not a function|not supported|unsupported|does not export/i.test(message);
}

function looksNotFound(message: string): boolean {
  return /not found|no such file|enoent/i.test(message);
}

function parseFlag(args: string[], flag: string): string | undefined {
  const index = args.indexOf(flag);
  if (index === -1) return undefined;
  const value = args[index + 1];
  return value && !value.startsWith("--") ? value : undefined;
}

function parseBoolFlag(args: string[], flag: string, fallback: boolean): boolean {
  const index = args.indexOf(flag);
  if (index === -1) return fallback;
  const value = args[index + 1];
  if (value === "true") return true;
  if (value === "false") return false;
  return fallback;
}

type ListOptions = {
  limit: number;
  offset: number;
  dir?: string;
  includeWorktrees?: boolean;
};

type SessionMessageOptions = {
  dir: string;
  limit: number;
  offset: number;
  includeSystemMessages: boolean;
};

async function main(): Promise<void> {
  const [command, ...rest] = process.argv.slice(2);

  if (command === "list") {
    const listSessions = (sdk as Record<string, unknown>).listSessions;
    const deleteSession = (sdk as Record<string, unknown>).deleteSession;
    if (typeof listSessions !== "function") {
      fail("UNSUPPORTED", "This @anthropic-ai/claude-agent-sdk version does not export listSessions().");
    }
    const dir = parseFlag(rest, "--dir");
    const includeWorktrees = parseBoolFlag(rest, "--include-worktrees", false);
    try {
      const lister = listSessions as (options: ListOptions) => Promise<unknown[]>;
      const sessions: unknown[] = [];
      const seen = new Set<string>();
      let pages = 0;
      let complete = true;
      let truncated = false;
      for (let page = 0; page < MAX_PAGES; page += 1) {
        const options: ListOptions = { limit: PAGE_SIZE, offset: page * PAGE_SIZE };
        if (dir) {
          options.dir = dir;
          // Worktree scope is explicit: the reader passes `--include-worktrees false` by
          // default so recall stays inside the source repository.
          options.includeWorktrees = includeWorktrees;
        }
        const batch = await lister(options);
        pages += 1;
        if (!Array.isArray(batch)) {
          fail("FAILED", "listSessions() did not return an array.");
        }
        let added = 0;
        for (const entry of batch) {
          const id = (entry as { sessionId?: unknown } | null)?.sessionId;
          if (typeof id === "string" && !seen.has(id)) {
            seen.add(id);
            sessions.push(entry);
            added += 1;
          }
        }
        if (batch.length < PAGE_SIZE) {
          break;
        }
        if (added === 0) {
          complete = false;
          truncated = true;
          break;
        }
        if (page === MAX_PAGES - 1) {
          complete = false;
          truncated = true;
        }
      }
      emit({
        ok: true,
        sessions,
        deleteSupported: typeof deleteSession === "function",
        complete,
        truncated,
        pages,
        dir: dir ?? null,
        includeWorktrees: dir ? includeWorktrees : null,
      });
    } catch (error) {
      const message = errorMessage(error);
      fail(looksUnsupported(message) ? "UNSUPPORTED" : "FAILED", message);
    }
    return;
  }

  if (command === "read") {
    const id = parseFlag(rest, "--id");
    const dir = parseFlag(rest, "--dir");
    if (!id || !dir) {
      fail("BAD_ARGS", "read requires --id <session-id> and --dir <source-project-dir>.");
    }
    const getSessionMessages = (sdk as Record<string, unknown>).getSessionMessages;
    if (typeof getSessionMessages !== "function") {
      fail(
        "UNSUPPORTED",
        "This @anthropic-ai/claude-agent-sdk version does not export getSessionMessages().",
      );
    }
    const getSessionInfo = (sdk as Record<string, unknown>).getSessionInfo;
    try {
      let info: unknown = null;
      if (typeof getSessionInfo === "function") {
        info =
          (await (getSessionInfo as (sessionId: string, options: { dir?: string }) => Promise<unknown>)(
            id,
            { dir },
          )) ?? null;
        if (!info) {
          fail("NOT_FOUND", `Session ${id} was not found in project directory ${dir}.`);
        }
      }
      const reader = getSessionMessages as (
        sessionId: string,
        options: SessionMessageOptions,
      ) => Promise<unknown[]>;
      const messages: unknown[] = [];
      const seen = new Set<string>();
      let pages = 0;
      let complete = true;
      let truncated = false;
      for (let page = 0; page < MAX_PAGES; page += 1) {
        const batch = await reader(id, {
          dir,
          limit: PAGE_SIZE,
          offset: page * PAGE_SIZE,
          includeSystemMessages: true,
        });
        pages += 1;
        if (!Array.isArray(batch)) {
          fail("FAILED", "getSessionMessages() did not return an array.");
        }
        let added = 0;
        for (const message of batch) {
          const entry = message as { uuid?: unknown } | null;
          const key =
            entry && typeof entry.uuid === "string" && entry.uuid
              ? entry.uuid
              : JSON.stringify(message);
          if (!seen.has(key)) {
            seen.add(key);
            messages.push(message);
            added += 1;
          }
        }
        if (batch.length < PAGE_SIZE) {
          break;
        }
        if (added === 0) {
          complete = false;
          truncated = true;
          break;
        }
        if (page === MAX_PAGES - 1) {
          complete = false;
          truncated = true;
        }
      }
      emit({
        ok: true,
        sessionId: id,
        info,
        messages,
        complete,
        truncated,
        pages,
        messageCount: messages.length,
      });
    } catch (error) {
      const message = errorMessage(error);
      const code = looksUnsupported(message)
        ? "UNSUPPORTED"
        : looksNotFound(message)
          ? "NOT_FOUND"
          : "FAILED";
      fail(code, message);
    }
    return;
  }

  if (command === "delete") {
    const id = parseFlag(rest, "--id");
    const dir = parseFlag(rest, "--dir");
    if (!id) fail("BAD_ARGS", "delete requires --id <session-id>.");
    const deleteSession = (sdk as Record<string, unknown>).deleteSession;
    if (typeof deleteSession !== "function") {
      fail("UNSUPPORTED", "This @anthropic-ai/claude-agent-sdk version does not export deleteSession().");
    }
    try {
      await (deleteSession as (sessionId: string, options?: { dir?: string }) => Promise<void>)(
        id,
        dir ? { dir } : undefined,
      );
      emit({ ok: true });
    } catch (error) {
      const message = errorMessage(error);
      const code = looksUnsupported(message) ? "UNSUPPORTED" : looksNotFound(message) ? "NOT_FOUND" : "FAILED";
      fail(code, message);
    }
    return;
  }

  fail(
    "BAD_ARGS",
    "Usage: cma-claude-sessions <list [--dir DIR] [--include-worktrees true|false] | read --id ID --dir DIR | delete --id ID [--dir DIR]>",
  );
}

main().catch((error) => {
  fail(looksUnsupported(errorMessage(error)) ? "UNSUPPORTED" : "FAILED", errorMessage(error));
});
