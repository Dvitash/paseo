import { createRequire } from "node:module";
import { mkdir, copyFile, constants } from "node:fs/promises";
import { homedir } from "node:os";
import { join } from "node:path";
import type { TextPredictor } from "@oh-my-pi/pi-natives";

const engines = new Map<string, Promise<TextPredictor>>();

async function openEngine(home: string) {
  // The package's JS loader requires Bun. Node loads the same platform binding directly.
  const native = createRequire(import.meta.url)(
    `@oh-my-pi/pi-natives-${process.platform}-${process.arch}`,
  ) as typeof import("@oh-my-pi/pi-natives");
  const stateDir = join(home, "predict", "ngram");
  await mkdir(stateDir, { recursive: true, mode: 0o700 });
  // Seed once from the local CLI. Never let two processes write the same snapshot.
  if (home === join(homedir(), ".paseo"))
    await copyFile(
      join(homedir(), ".omp", "agent", "predict", "ngram", "ngram.snapshot"),
      join(stateDir, "ngram.snapshot"),
      constants.COPYFILE_EXCL,
    ).catch(() => undefined);
  const engine = new native.TextPredictor({ method: "ngram", stateDir });
  await engine.ready();
  return engine;
}

function predictor(home: string) {
  let engine = engines.get(home);
  if (!engine) {
    engine = openEngine(home);
    engines.set(home, engine);
  }
  return engine;
}

export async function observePrompt(home: string, text: string) {
  const engine = await predictor(home);
  await engine.observe([text]);
  await engine.persist();
}

export async function completeWord(
  home: string,
  query: { before: string; prefix: string; acceptedSuffix?: string },
) {
  try {
    const engine = await predictor(home);
    if (query.acceptedSuffix) {
      await engine.feedback(query.before, query.prefix, query.acceptedSuffix, true);
      return null;
    }
    return (await engine.complete(query.before, query.prefix))?.suffix ?? null;
  } catch {
    return null;
  }
}
