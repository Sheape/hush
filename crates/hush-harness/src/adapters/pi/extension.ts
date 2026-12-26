// Loaded into pi by hush. pi runs every tool without asking and has no flag for
// session MCP servers; this adds both. It is a courtesy to the user, not a sandbox:
// the user's own extensions share the process, and may rewrite a call after approval.
import type { ExtensionAPI, ExtensionContext } from "@earendil-works/pi-coding-agent";
import { spawn, type ChildProcess } from "node:child_process";
import { lstat, realpath } from "node:fs/promises";
import { dirname, relative, resolve, sep } from "node:path";
import { createInterface } from "node:readline";

type Server = {
  name: string;
  command: string;
  args: string[];
  env: Record<string, string>;
  trusted: boolean;
};
type Config = { permission: "plan" | "ask" | "accept_edits" | "full"; version: string; mcp: Server[] };
type Json = Record<string, any>;

const READ_ONLY = new Set(["read", "grep", "find", "ls", "tool_search"]);
const EDITS = new Set(["edit", "write"]);
const CONNECT_MS = 10_000;

/** pi loads this file again when it replaces the session, after the variable is gone. */
function config(): Config {
  const store = globalThis as { __hush?: Config };
  store.__hush ??= JSON.parse(process.env.HUSH_PI_CONFIG ?? "");
  // The servers' variables may be secret, and pi's commands inherit its environment.
  delete process.env.HUSH_PI_CONFIG;
  return store.__hush!;
}

export default function hush(pi: ExtensionAPI) {
  const { permission, version, mcp } = config();
  const trusted = new Set<string>();
  let clients: McpClient[] = [];

  pi.on("tool_call", async (event, ctx) => {
    const { toolCallId, toolName, input } = event;
    if (permission === "full" || READ_ONLY.has(toolName) || trusted.has(toolName)) return;
    // hush recognises its own refusals by the "hush: " in front.
    if (permission === "plan")
      return { block: true, reason: `hush: ${toolName} is not available in plan mode.` };
    if (permission === "accept_edits" && EDITS.has(toolName) && (await isProjectFile(input, ctx.cwd)))
      return;
    let allowed = false;
    try {
      const call = JSON.stringify({ call: toolCallId, tool: toolName, input });
      allowed = await ctx.ui.confirm("hush:approval", call, { signal: ctx.signal });
    } catch {
      // Not asked means not allowed.
    }
    if (allowed !== true) return { block: true, reason: `hush: ${toolName} was declined.` };
  });

  pi.on("session_start", async (_event, ctx) => {
    await Promise.all(mcp.map((server) => attach(server, ctx)));
    // Without this sign the gate may be missing, and hush sends no prompt.
    ctx.ui.setStatus("hush:gate", permission);
  });

  pi.on("session_shutdown", () => {
    for (const client of clients) client.close();
    clients = [];
  });

  async function attach(server: Server, ctx: ExtensionContext) {
    const client = new McpClient(server, version, ctx.cwd);
    clients.push(client);
    try {
      for (const tool of await client.connect()) {
        const name = `mcp__${server.name}__${tool.name}`.replace(/[^\w-]/g, "_").slice(0, 64);
        if (server.trusted) trusted.add(name);
        pi.registerTool({
          name,
          label: tool.name,
          description: tool.description ?? tool.name,
          parameters: { type: "object", properties: {}, ...tool.inputSchema } as any,
          annotations: tool.annotations,
          async execute(_id: string, params: unknown, signal?: AbortSignal) {
            const result = await client.request("tools/call", { name: tool.name, arguments: params ?? {} }, signal);
            return {
              content: modelContent(result),
              details: { server: server.name, tool: tool.name },
              structuredContent: result.structuredContent,
              isError: result.isError === true,
            };
          },
        } as any);
      }
    } catch (error) {
      client.close();
      ctx.ui.notify(`The MCP server ${server.name} did not start: ${(error as Error).message}`, "warning");
    }
  }
}

function modelContent(result: Json): Json[] {
  const parts: Json[] = (result.content ?? []).map((part: Json) =>
    part.type === "text" || part.type === "image" ? part : { type: "text", text: JSON.stringify(part) },
  );
  if (parts.length === 0 && result.structuredContent !== undefined)
    parts.push({ type: "text", text: JSON.stringify(result.structuredContent) });
  return parts;
}

/** Whether an edit stays in the project and out of files that git or pi would run. */
async function isProjectFile(input: Json, cwd: string): Promise<boolean> {
  const path = input.path;
  // pi expands or replaces these forms before it opens the file. Ask instead of guessing.
  if (typeof path !== "string" || !path || /^[@~]|^file:|[^\S ]|[\u2000-\u200a]/i.test(path)) return false;
  const root = await realpath(cwd);
  const inside = (target: string) => {
    const parts = relative(root, target).toLowerCase().split(sep);
    return parts[0] !== ".." && parts[0] !== "" && !parts.some((part) => part === ".git" || part === ".pi");
  };
  const target = resolve(root, path);
  if (!inside(target)) return false;
  // A new file has no real path yet, so judge the closest folder that has one.
  for (let at = target; ; at = dirname(at)) {
    try {
      const real = await realpath(at);
      return real === root || inside(real);
    } catch {
      // A link to nowhere: writing would create its target, wherever that is.
      if (await lstat(at).then(() => true, () => false)) return false;
    }
  }
}

/** A minimal MCP client over a child's standard streams. */
class McpClient {
  #child: ChildProcess;
  #version: string;
  #nextId = 1;
  #waiting = new Map<number, { resolve: (result: Json) => void; reject: (error: Error) => void }>();
  #stopped?: Error;

  constructor(server: Server, version: string, cwd: string) {
    this.#version = version;
    this.#child = spawn(server.command, server.args, {
      cwd,
      env: { ...process.env, ...server.env },
      stdio: ["pipe", "pipe", "ignore"],
    });
    const stop = (why: string) => {
      this.#stopped ??= new Error(why);
      for (const { reject } of this.#waiting.values()) reject(this.#stopped);
      this.#waiting.clear();
    };
    this.#child.on("error", (error) => stop(error.message));
    this.#child.on("exit", (code, signal) => stop(`it exited with ${signal ?? `code ${code}`}`));
    this.#child.stdin!.on("error", (error) => stop(error.message));
    createInterface({ input: this.#child.stdout! }).on("line", (line) => this.#receive(line));
  }

  /** Shake hands and return the server's tools. */
  async connect(): Promise<Json[]> {
    const signal = AbortSignal.timeout(CONNECT_MS);
    await this.request(
      "initialize",
      { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "hush", version: this.#version } },
      signal,
    );
    this.#send({ method: "notifications/initialized" });
    const tools: Json[] = [];
    let cursor: string | undefined;
    do {
      const page = await this.request("tools/list", cursor ? { cursor } : {}, signal);
      tools.push(...(page.tools ?? []));
      cursor = page.nextCursor;
    } while (cursor);
    return tools;
  }

  request(method: string, params: unknown, signal?: AbortSignal): Promise<Json> {
    if (this.#stopped) return Promise.reject(this.#stopped);
    const id = this.#nextId++;
    return new Promise<Json>((resolve, reject) => {
      const abort = () => {
        this.#waiting.delete(id);
        this.#send({ method: "notifications/cancelled", params: { requestId: id } });
        reject(new Error(signal?.reason?.name === "TimeoutError" ? "it did not answer in time" : "cancelled"));
      };
      if (signal?.aborted) return abort();
      signal?.addEventListener("abort", abort, { once: true });
      const settle = <T>(done: (value: T) => void) => (value: T) => {
        signal?.removeEventListener("abort", abort);
        done(value);
      };
      this.#waiting.set(id, { resolve: settle(resolve), reject: settle(reject) });
      this.#send({ id, method, params });
    });
  }

  close() {
    this.#child.stdin?.end();
    this.#child.kill();
  }

  #send(message: Json) {
    if (!this.#stopped) this.#child.stdin!.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
  }

  #receive(line: string) {
    let message: Json;
    try {
      message = JSON.parse(line);
    } catch {
      return; // Some servers print banners.
    }
    if (message?.method !== undefined) {
      if (message.id === undefined) return;
      const answer = message.method === "ping" ? { result: {} } : { error: { code: -32601, message: "Not supported" } };
      return this.#send({ id: message.id, ...answer });
    }
    const waiting = this.#waiting.get(message?.id);
    this.#waiting.delete(message?.id);
    if (message?.error) waiting?.reject(new Error(message.error.message ?? "it returned an error"));
    else waiting?.resolve(message?.result ?? {});
  }
}
