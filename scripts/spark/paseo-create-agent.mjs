#!/usr/bin/env node
// Shared local daemon connection for discovery, slice settings and idle creation.
// Create a Paseo agent without sending an initial prompt (the `paseo run` CLI
// requires `<prompt>`, while the daemon's `createAgent` accepts no prompt and
// starts the agent idle). Reads a JSON payload from stdin and prints
// `{"agentId":"..."}` on stdout.
import { readFileSync, realpathSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const input = JSON.parse(readFileSync(0, "utf8"));
const paseoHome = input.paseoHome;
const paseoBin = realpathSync(input.paseoBin);
const nodeEntry = resolve(dirname(paseoBin), "../node_modules/@getpaseo/client/dist/node/index.js");
const { createHostClient } = await import(pathToFileURL(nodeEntry).href);

const pidInfo = JSON.parse(readFileSync(join(paseoHome, "paseo.pid"), "utf8"));
const listen = pidInfo?.listen;
if (typeof listen !== "string" || !listen) {
  throw new Error(`paseo.pid at ${paseoHome} has no listen address`);
}

let password;
try {
  const cfg = JSON.parse(readFileSync(join(paseoHome, "config.json"), "utf8"));
  if (typeof cfg?.password === "string" && cfg.password) password = cfg.password;
} catch {
  // no config or no password
}

const client = createHostClient(listen, {
  clientId: `verify-hub-${process.pid}-${Date.now()}`,
  clientType: "cli",
  ...(password ? { password } : {}),
});

try {
  await client.connect();
  if (input.action) {
    const { catalog, validate, sliceSettings, summary } = await import("./paseo-models.mjs");
    const operation = { catalog, validate, sliceSettings, summary }[input.action];
    console.log(JSON.stringify((await operation(client, input)) ?? null));
  } else {
    const agent = await client.createAgent({
      provider: input.provider || "omp",
      cwd: input.cwd,
      workspaceId: input.workspaceId,
      title: input.title,
      ...(input.model ? { model: input.model } : {}),
      ...(input.thinking ? { thinkingOptionId: input.thinking } : {}),
      ...(input.env && Object.keys(input.env).length ? { env: input.env } : {}),
      ...(input.labels && Object.keys(input.labels).length ? { labels: input.labels } : {}),
    });
    process.stdout.write(`${JSON.stringify({ agentId: agent.id })}\n`);
  }
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
} finally {
  await client.close().catch(() => {});
}
