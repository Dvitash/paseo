import { randomUUID } from "node:crypto";
import { mkdir, realpath, stat, writeFile } from "node:fs/promises";
import { basename, extname, join } from "node:path";
import { z } from "zod";
import { act, readNotes, readPrChecks, refreshGameIcons, writeNotes } from "./server/board";
import { HOME, run, verify } from "./server/exec";
import { allowedPath } from "./server/media";
import { desktopPreferences } from "./server/preferences";
import * as schema from "./shared/rpc";
import { boardStream, updateOwners } from "./t3-feed.mts";
import { historyList, historyRead } from "./t3-history";

const desktop = "t3code://app";
const host = process.env.VERIFY_HOST;
const owner = process.env.VERIFY_LOGIN;
const spark = process.env.VERIFY_T3_ORIGIN;
const repoName = z
  .string()
  .min(1)
  .max(180)
  .regex(/^[\p{L}\d_][\p{L}\d_. -]*$/u);
const project = z.object({ repo: repoName });
const t3 = join(HOME, ".local/bin/t3");

// Serve rewrites the identity headers on the tailnet-only HTTPS listener. Do not
// expose the loopback listener on the LAN or allow a public Funnel here.
export function authorize(req: Request) {
  if (
    !host ||
    !owner ||
    req.headers.get("host") !== host ||
    req.headers.get("tailscale-user-login") !== owner
  )
    return false;
  const origin = req.headers.get("origin");
  if (origin !== null) return origin === desktop;
  // Nightly's stripDesktopOriginHeaders removes the desktop Origin and Fetch
  // Metadata on main-frame requests, including preflights. Tailscale authenticates
  // the owner above. Never treat an ordinary browser or a subframe as that client.
  const destination = req.headers.get("sec-fetch-dest");
  const native = /\bT3CodeNightly\/[\w.-]+ .*Electron\//u.test(req.headers.get("user-agent") ?? "");
  if (
    native &&
    !destination &&
    !req.headers.has("sec-fetch-site") &&
    !req.headers.has("sec-fetch-mode")
  )
    return true;
  if (req.method !== "GET" || new URL(req.url).pathname !== "/media") return false;
  return (
    destination === "document" ||
    (native && ["image", "video", "audio"].includes(destination ?? ""))
  );
}

async function register(path: string) {
  const result = await run(t3, ["project", "add", path, "--title", basename(path)]);
  if (result.code && !/already exists/.test(result.stderr))
    throw new Error(result.stderr.trim() || "Could not register project");
}

async function upload(input: unknown) {
  const { name, base64 } = z
    .object({
      name: z.string().min(1).max(255),
      base64: z
        .string()
        .min(1)
        .max(24 * 1024 * 1024),
    })
    .parse(input);
  const bytes = Buffer.from(base64, "base64");
  if (bytes.toString("base64") !== base64) throw new Error("Invalid attachment");
  const directory = join(process.env.PASEO_HOME ?? join(HOME, ".paseo"), "uploads", randomUUID());
  await mkdir(directory, { recursive: true, mode: 0o700 });
  const path = join(directory, basename(name).replace(/[^\p{L}\d ._-]/gu, "_"));
  await writeFile(path, bytes, { flag: "wx", mode: 0o600 });
  return { path };
}

async function rpc(method: string, input: unknown) {
  switch (method) {
    case "spark.pair": {
      if (!spark) throw new Error("No T3 server configured");
      const pair = await run(t3, [
        "auth",
        "pairing",
        "create",
        "--label",
        "Projects desktop",
        "--ttl",
        "1m",
        "--json",
        "--base-url",
        spark,
      ]);
      if (pair.code) throw new Error("Spark could not issue a pairing code");
      return { url: z.string().url().parse(JSON.parse(pair.stdout).pairUrl) };
    }
    case "project.add": {
      const raw = z.object({ path: z.string().min(1) }).parse(input).path;
      const path = await realpath(raw.replace(/^~\//u, `${HOME}/`));
      const resolved = JSON.parse(await verify(null, ["resolve", path]))[path];
      if (!resolved?.path) throw new Error("Select an existing Git checkout on Spark.");
      repoName.parse(resolved.repo);
      await register(resolved.path);
      await verify(null, ["--cwd", resolved.path, "init"], { poke: true });
      return { repo: resolved.repo };
    }
    case "project.new": {
      const name = z.object({ name: z.string().trim().min(1).max(128) }).parse(input).name;
      const created = JSON.parse(
        await verify(null, ["new-project", "--json", "--", name], { poke: true }),
      );
      await register(created.path);
      return { repo: created.repo };
    }
    case "history.list":
      return historyList(input);
    case "history.read":
      return historyRead(input);
    case "board.act": {
      const { repo } = project.parse(input);
      const op = z.object({ action: z.object({ op: z.string() }) }).parse(input).action.op;
      let result;
      if (op === "hub-side") {
        const hub = JSON.parse(
          await verify(repo, ["hub", "--side", "--dock", "--json"], {
            poke: true,
            timeoutMs: 120000,
          }),
        );
        result = { pane: hub.pane, message: "" };
      } else {
        result = await act(schema.boardAct.input.parse(input));
      }
      void updateOwners();
      return result;
    }
    case "board.game-icons":
      return refreshGameIcons();
    case "desktop.read": {
      const { promise, resolve } = Promise.withResolvers<schema.DesktopSettings>();
      const unsubscribe = desktopPreferences.subscribe(resolve);
      return promise.finally(unsubscribe);
    }
    case "desktop.update":
      return desktopPreferences.update(schema.desktopUpdate.input.parse(input));
    case "notes.read":
      return readNotes(project.parse(input));
    case "notes.write":
      project.parse(input);
      return writeNotes(schema.notesWrite.input.parse(input));
    case "pr.checks": {
      const args = schema.prChecks.input.parse(input);
      if (!/^https:\/\/github\.com\/[\w.-]+\/[\w.-]+\/pull\/\d+\/?$/u.test(args.url))
        throw new Error("Expected a GitHub pull request");
      return readPrChecks(args);
    }
    case "media.upload":
      return upload(input);
    default:
      throw new Error("Unknown board operation");
  }
}

const mediaTypes = new Set([
  ".png",
  ".webp",
  ".jpg",
  ".jpeg",
  ".gif",
  ".mp3",
  ".ogg",
  ".wav",
  ".mp4",
  ".webm",
  ".mov",
  ".m4a",
  ".flac",
  ".opus",
]);
const cors = {
  "Access-Control-Allow-Origin": desktop,
  "Access-Control-Allow-Headers": "content-type,range",
  "Access-Control-Allow-Methods": "GET, POST, OPTIONS",
  "Cache-Control": "no-store",
  "X-Content-Type-Options": "nosniff",
};
export async function handle(req: Request) {
  if (!authorize(req)) return new Response("Forbidden", { status: 403 });
  const url = new URL(req.url);
  try {
    if (req.method === "OPTIONS") return new Response(null, { status: 204, headers: cors });
    if (req.method === "GET" && url.pathname === "/boards") {
      const focus = url.searchParams.get("focus") || null;
      if (focus) repoName.parse(focus);
      return new Response(boardStream(focus, req.signal), {
        headers: { ...cors, "Content-Type": "text/event-stream", "X-Accel-Buffering": "no" },
      });
    }
    if (req.method === "GET" && url.pathname === "/media") {
      const path = await allowedPath(url.searchParams.get("path") ?? "");
      if (!mediaTypes.has(extname(path).toLowerCase()) || !(await stat(path)).isFile())
        throw new Error("Invalid media");
      return new Response(Bun.file(path), {
        headers: { ...cors, "Cache-Control": "private, max-age=30" },
      });
    }
    if (
      req.method === "POST" &&
      req.headers.get("content-type") === "application/json" &&
      url.pathname.startsWith("/rpc/")
    ) {
      const data = await rpc(url.pathname.slice(5), await req.json());
      return Response.json(data, { headers: cors });
    }
    return new Response("Not found", { status: 404, headers: cors });
  } catch (error) {
    let msg = "Request failed";
    if (error instanceof z.ZodError) msg = "Invalid request";
    else if (error instanceof Error) msg = error.message;
    return new Response(msg.slice(0, 800), { status: 400, headers: cors });
  }
}

if (import.meta.main) {
  if (!host || !owner || !spark || process.env.VERIFY_BACKEND !== "t3")
    throw new Error("Incomplete Verify configuration");
  Bun.serve({
    hostname: "127.0.0.1",
    port: Number(process.env.VERIFY_PORT ?? 18774),
    maxRequestBodySize: 26 * 1024 * 1024,
    idleTimeout: 60,
    fetch(req, server) {
      if (req.method === "GET" && new URL(req.url).pathname === "/boards") server.timeout(req, 0);
      else server.timeout(req, 150);
      return handle(req);
    },
  });
}
