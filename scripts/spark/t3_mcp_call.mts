#!/usr/bin/env node
// Calls one T3 Code MCP tool as this machine's owner through the same short-lived MCP session
// `t3 thread` signs in with (revoked on exit), for the tools the t3 CLI has no command for.
// Reads one JSON request on stdin and prints one JSON line:
//   {"ok": true, "result": <structuredContent>} or {"ok": false, "error": {"code", "message"}}.
// Request: {tool, args, baseDir?, timeoutMs?, cwd?, files?}, or {calls: [{tool, args}], ...}
//   calls run in one session; result is one {ok, result} or {ok: false, error} per call, so
//   one call failing leaves the others' results intact.
//   cwd   resolves the project as `t3 thread start <path>` does and binds the thread to that
//         folder: the project root, or an existing git worktree of the project.
//   files are uploaded in this session and passed as `args.attachments`.
// Imports T3's own CLI code from a source checkout matching the running server:
// $T3CODE_SRC, else ~/Projects/t3code (run with Node 22.18+ for type stripping).
import { createRequire } from "node:module";
import { readFile, realpath, stat } from "node:fs/promises";
import { basename, extname, isAbsolute, join, relative } from "node:path";
import { pathToFileURL } from "node:url";

interface Call {
  tool: string;
  args?: Record<string, unknown>;
}
interface Request {
  tool?: string;
  args?: Record<string, unknown>;
  calls?: Call[];
  baseDir?: string;
  timeoutMs?: number;
  cwd?: string;
  files?: string[];
}
interface Failure {
  code: string;
  message: string;
}

const IMAGE_TYPES: Record<string, string> = {
  ".gif": "image/gif",
  ".jpeg": "image/jpeg",
  ".jpg": "image/jpeg",
  ".png": "image/png",
  ".webp": "image/webp",
};
const FILE_TYPES: Record<string, string> = {
  ".json": "application/json",
  ".log": "text/plain",
  ".md": "text/markdown",
  ".mp4": "video/mp4",
  ".pdf": "application/pdf",
  ".txt": "text/plain",
};

class CallFailed extends Error {
  readonly failure: Failure;
  constructor(failure: Failure) {
    super(failure.message);
    this.failure = failure;
  }
}

const print = (value: unknown) => process.stdout.write(`${JSON.stringify(value)}\n`);

async function readStdin() {
  const chunks: Buffer[] = [];
  for await (const chunk of process.stdin) chunks.push(chunk as Buffer);
  return Buffer.concat(chunks).toString("utf8");
}

async function main() {
  const request = JSON.parse(await readStdin()) as Request;
  const calls = request.calls;
  const named = (entry: Call) => typeof entry?.tool === "string" && entry.tool.length > 0;
  if (
    calls === undefined ? !named(request as Call) : !Array.isArray(calls) || !calls.every(named)
  ) {
    throw new CallFailed({ code: "usage", message: "Every call needs a tool name." });
  }
  const label = calls === undefined ? request.tool : `${calls.length} calls`;
  const source = process.env.T3CODE_SRC || join(process.env.HOME ?? "", "Projects/t3code");
  const server = join(source, "apps/server");
  const resolve = createRequire(join(server, "package.json")).resolve;
  const load = (path: string) => import(pathToFileURL(path).href);
  const [
    Effect,
    Layer,
    Option,
    Cli,
    NodeServices,
    NodeCrypto,
    FetchHttpClient,
    Net,
    Thread,
    Bridge,
  ] = await Promise.all([
    load(resolve("effect/Effect")),
    load(resolve("effect/Layer")),
    load(resolve("effect/Option")),
    load(resolve("effect/cli")),
    load(resolve("@effect/platform-node/NodeServices")),
    load(resolve("@effect/platform-node/NodeCrypto")),
    load(resolve("effect/http/FetchHttpClient")),
    load(join(source, "packages/shared/src/Net.ts")),
    load(join(server, "src/cli/thread.ts")),
    load(join(server, "src/mcp/AcpMcpStdioBridge.ts")),
  ]);

  // The CLI's wrapper keeps only a failure's message; the raw session keeps its code.
  let session: { call: (tool: string, args: unknown) => unknown } | undefined;
  const connect = (options: unknown) =>
    Effect.tap(Bridge.mcpToolSession(options), (opened: typeof session) =>
      Effect.sync(() => {
        session = opened;
      }),
    );
  const call = (tool: string, args: Record<string, unknown>) =>
    Effect.flatMap(
      Effect.mapError(
        session!.call(tool, args),
        (cause: { rpcError?: { code: number; message: string }; message?: string }) =>
          new CallFailed({
            code: cause.rpcError === undefined ? "unreachable" : `rpc_${cause.rpcError.code}`,
            message: cause.rpcError?.message ?? cause.message ?? String(cause),
          }),
      ),
      (raw: { isError?: boolean; structuredContent?: unknown; content?: { text?: string }[] }) => {
        if (raw?.isError !== true) return Effect.succeed(raw?.structuredContent ?? null);
        const text = raw.content?.find((part) => typeof part.text === "string")?.text ?? "";
        let failure: Failure = { code: "tool_failed", message: text || `${tool} failed.` };
        try {
          const parsed = JSON.parse(text);
          if (typeof parsed?.code === "string" && typeof parsed?.message === "string") {
            failure = { code: parsed.code, message: parsed.message };
          }
        } catch {}
        return Effect.fail(new CallFailed(failure));
      },
    );

  const upload = (path: string) =>
    Effect.gen(function* () {
      const bytes = yield* Effect.promise(() => readFile(path));
      const name = basename(path);
      const extension = extname(name).toLowerCase();
      const image = IMAGE_TYPES[extension];
      const type = image === undefined ? "file" : "image";
      const mimeType = image ?? FILE_TYPES[extension] ?? "application/octet-stream";
      const described = { type, name, mimeType, sizeBytes: bytes.byteLength };
      const prepared = (yield* call("t3_attachment_prepare_upload", { upload: described })) as {
        attachmentId: string;
        uploadUrl?: string;
      };
      if (prepared.uploadUrl === undefined) {
        return yield* Effect.fail(
          new CallFailed({ code: "upload_failed", message: "The server gave no upload URL." }),
        );
      }
      const response = yield* Effect.promise(() =>
        fetch(prepared.uploadUrl!, { method: "POST", body: bytes }),
      );
      if (!response.ok) {
        const detail = yield* Effect.promise(() => response.text());
        return yield* Effect.fail(
          new CallFailed({
            code: "upload_failed",
            message: `Uploading ${name} failed (${response.status}): ${detail.trim()}`,
          }),
        );
      }
      const { type: _type, ...rest } = described;
      return { type, id: prepared.attachmentId, ...rest };
    });

  const bindWorkspace = (tools: unknown, cwd: string, args: Record<string, unknown>) =>
    Effect.gen(function* () {
      const folder = yield* Effect.promise(() => realpath(cwd));
      const project = (yield* Thread.resolveProject(tools, folder)) as {
        id: string;
        workspaceRoot: string;
      };
      const root = yield* Effect.promise(() =>
        realpath(project.workspaceRoot).catch(() => project.workspaceRoot),
      );
      const inside = relative(root, folder);
      const atRoot = inside === "" || (!inside.startsWith("..") && !isAbsolute(inside));
      args.projectId = project.id;
      args.workspaceStrategy = atRoot
        ? { type: "root" }
        : { type: "existing_worktree", worktreePath: folder };
    });

  const failureOf = (error: unknown): Failure =>
    error instanceof CallFailed
      ? error.failure
      : { code: "error", message: error instanceof Error ? error.message : String(error) };
  const batch = (entries: Call[]) =>
    Effect.forEach(
      entries,
      (entry) =>
        Effect.match(call(entry.tool, { ...entry.args }), {
          onSuccess: (result: unknown) => ({ ok: true, result }),
          onFailure: (error: unknown) => ({ ok: false, error: failureOf(error) }),
        }),
      { concurrency: 8 },
    );

  const run = (tools: unknown) =>
    Effect.gen(function* () {
      if (calls !== undefined) return yield* batch(calls);
      const args = { ...request.args };
      if (request.cwd !== undefined) yield* bindWorkspace(tools, request.cwd, args);
      if (request.files !== undefined && request.files.length > 0) {
        for (const path of request.files) {
          const info = yield* Effect.promise(() => stat(path).catch(() => null));
          if (info === null || !info.isFile()) {
            return yield* Effect.fail(
              new CallFailed({ code: "usage", message: `${path} is not a file.` }),
            );
          }
        }
        args.attachments = yield* Effect.forEach(request.files, upload);
      }
      return yield* call(request.tool!, args);
    });

  const program = Thread.withThreadTools(
    {
      baseDir: request.baseDir ? Option.some(request.baseDir) : Option.none(),
      json: true,
      clientLabel: "verify t3 adapter",
    },
    run,
  ).pipe(
    Effect.provideService(Thread.ThreadToolSessionConnector, connect),
    Effect.provideService(Cli.GlobalFlag.LogLevel, Option.none()),
    Effect.timeoutOrElse({
      duration: request.timeoutMs ?? 60_000,
      orElse: () =>
        Effect.fail(
          new CallFailed({
            code: "timeout",
            message: `${label} took longer than ${request.timeoutMs ?? 60_000} ms.`,
          }),
        ),
    }),
    Effect.provide(
      Layer.mergeAll(NodeServices.layer, NodeCrypto.layer, Net.layer, FetchHttpClient.layer),
    ),
  );
  return Effect.runPromise(program);
}

main().then(
  (result) => print({ ok: true, result }),
  (error: unknown) => {
    const tag =
      typeof error === "object" && error !== null && "_tag" in error ? error._tag : undefined;
    const failure: Failure =
      error instanceof CallFailed
        ? error.failure
        : {
            code: typeof tag === "string" ? tag : "error",
            message: error instanceof Error ? error.message : String(error),
          };
    print({ ok: false, error: failure });
    process.exitCode = 1;
  },
);
