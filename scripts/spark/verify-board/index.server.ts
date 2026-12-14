import type { PluginServerContext } from "@getpaseo/plugin/server";
import {
  act,
  readDiffMeta,
  readDiffPatch,
  readHistory,
  readNotes,
  readPrChecks,
  refreshGameIcons,
  tendHubs,
  writeNotes,
} from "./server/board";
import { run, VERIFY } from "./server/exec";
import { readAudio, readImage } from "./server/media";
import { readOmpAgentTitles, readOmpDefaultModel } from "./server/omp-meta";
import { desktopPreferences } from "./server/preferences";
import { boardWatcher } from "./server/watch";
import {
  boardAct,
  boardWatch,
  desktopUpdate,
  desktopWatch,
  diffMeta,
  diffPatch,
  gameIcons,
  mediaAudio,
  mediaImage,
  notesRead,
  notesWrite,
  prChecks,
  ompAgentTitles,
  ompDefaultModel,
  ompRouteChat,
  sliceHistory,
} from "./shared/rpc";

export default function contribute(server: PluginServerContext) {
  // A hub switched to native Codex or another provider has no OMP extension.
  server.addHook("agent.open.before", async ({ request }) => {
    const { verify, verify_role: role, verify_repo: repo } = request.labels;
    if (
      request.purpose !== "interactive" ||
      request.provider === "omp" ||
      verify !== "1" ||
      (role !== "hub" && role !== "hub-side") ||
      !repo
    )
      return;
    const instructions = [
      "You orchestrate the verify board for " +
        JSON.stringify(repo) +
        ". Run verify commands from its main checkout.",
      "Use verify hub-digest for current slices. Before selecting settings run verify hub-models (optional --provider ID) for live providers, exact model IDs and per-model thinking levels.",
      "Inspect with verify hub-model SLICE. Add --model ID or --thinking ID to change settings in place.",
      "Changing providers requires --provider ID --model ID --prompt TEXT and starts a turn in the same chat. Respect pauses and approval gates.",
      "Start new slices with verify spawn --slice NAME -- BRIEF. Let Router choose unless the user requests an override.",
      "Honor the exact provider. Verify each result with verify hub-model SLICE. Queued changes are pending.",
      "Paseo owns crash recovery. Never retry, resume, message or replace a stopped or recovering agent to restart it. Only the user may override a stop.",
    ].join("\n");
    return {
      ...request,
      appendSystemPrompt: [...(request.appendSystemPrompt ?? []), instructions],
    };
  });
  server.handle(boardWatch, ({ focus, delta }, { push, signal }) => {
    const stop = boardWatcher.subscribe(push, focus, delta ?? false);
    signal.addEventListener("abort", stop, { once: true });
  });
  server.handle(desktopWatch, (_, { push, signal }) => {
    const stop = desktopPreferences.subscribe((event) => void push(event));
    signal.addEventListener("abort", stop, { once: true });
  });
  server.handle(desktopUpdate, (patch) => desktopPreferences.update(patch));
  server.handle(boardAct, act);
  server.handle(gameIcons, refreshGameIcons);
  server.handle(mediaImage, readImage);
  server.handle(mediaAudio, readAudio);
  server.handle(diffMeta, readDiffMeta);
  server.handle(diffPatch, readDiffPatch);
  server.handle(notesRead, readNotes);
  server.handle(notesWrite, writeNotes);
  server.handle(sliceHistory, readHistory);
  server.handle(prChecks, readPrChecks);
  server.handle(ompRouteChat, async (input) => {
    const result = await run(VERIFY, ["route-chat"], {
      input: JSON.stringify(input),
      timeoutMs: 45_000,
    });
    if (result.code) throw new Error(result.stderr.trim() || "Could not choose a model");
    return JSON.parse(result.stdout);
  });
  server.handle(ompDefaultModel, readOmpDefaultModel);
  server.handle(ompAgentTitles, readOmpAgentTitles);
  const stopTending = tendHubs(server);
  return () => {
    stopTending();
    boardWatcher.stop();
    desktopPreferences.stop();
  };
}
