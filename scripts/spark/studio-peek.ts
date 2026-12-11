// One viewport screenshot of a worktree's running Studio, for `verify peek`.
//
//   bun spark/studio-peek.ts WORKTREE OUT.png
//
// Finds the worktree's attested Studio with omp-workflow-tools' ensure_worktree_studio in
// status mode (it never launches one), then asks the robloxstudio MCP server for a PNG of that
// instance's viewport. Prints one JSON line: {ok: true, path, instance_id} or
// {ok: false, reason, message}; reason "no_studio" when the worktree has no ready Studio.

import { writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { join } from "node:path";

const TOOLS =
  process.env.VERIFY_STUDIO_TOOLS ||
  join(homedir(), "Projects", "omp-workflow-tools", "studio_workflows");

const say = (o: Record<string, unknown>, code: number): never => {
  console.log(JSON.stringify(o));
  process.exit(code);
};

const [worktree, out] = process.argv.slice(2);
if (!worktree || !out)
  say({ ok: false, reason: "usage", message: "usage: studio-peek.ts WORKTREE OUT.png" }, 2);

// Imported at run time: the folder lives in another repository and VERIFY_STUDIO_TOOLS may move it.
const { McpClient } = await import(join(TOOLS, "core.ts"));
const { ensureReadyStudio } = await import(join(TOOLS, "ensure.ts"));

const mcp = new McpClient();
const deadline = Date.now() + 40_000;
let report: {
  status: string;
  instance_id?: string;
  diagnostics?: Array<{ code: string; message: string; severity: string }>;
};
try {
  report = await ensureReadyStudio(
    { worktree, action: "status" },
    { mcp, deadline, progress() {} },
  );
} catch (e) {
  say(
    { ok: false, reason: "status_failed", message: e instanceof Error ? e.message : String(e) },
    1,
  );
}
if (report!.status !== "ready" || !report!.instance_id) {
  const why =
    (report!.diagnostics ?? []).find((d) => d.severity === "error") ?? report!.diagnostics?.[0];
  say(
    {
      ok: false,
      reason: "no_studio",
      message: "No Studio running for this worktree" + (why ? ` (${why.code})` : ""),
    },
    1,
  );
}
try {
  const shot = await mcp.call(
    "capture_screenshot",
    { format: "png", instance_id: report!.instance_id },
    { timeout_ms: 30_000 },
  );
  const image = shot.content?.find(
    (p: { type: string; data?: string }) => p.type === "image" && p.data,
  );
  if (!image?.data)
    say({ ok: false, reason: "no_image", message: "capture_screenshot returned no image" }, 1);
  await writeFile(out, Buffer.from(image.data, "base64"));
} catch (e) {
  say(
    { ok: false, reason: "capture_failed", message: e instanceof Error ? e.message : String(e) },
    1,
  );
}
say({ ok: true, path: out, instance_id: report!.instance_id }, 0);
