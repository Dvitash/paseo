import { test, expect, vi } from "vitest";
import { smallModel, predictPrompts } from "./composer-predictions.js";
import type { AgentClient, AgentSession } from "./agent-sdk-types.js";

function model(id: string) {
  return { provider: "pi", id, label: id };
}

test("never crosses model services or substitutes the large model", () => {
  const models = [model("other/gpt-mini"), model("anthropic/opus"), model("anthropic/haiku")];
  expect(smallModel(models, "anthropic/opus")?.id).toBe("anthropic/haiku");
  expect(smallModel(models, "google/pro")).toBeUndefined();
  expect(smallModel([model("opus")], "opus")).toBeUndefined();
});

test("closes canceled predictions and bounds the transcript", async () => {
  const signal = new AbortController();
  const close = vi.fn(async () => undefined);
  const run = vi.fn(async (text: string) => {
    const history = JSON.parse(text.split("\n")[0]);
    expect(history).toHaveLength(10);
    expect(history[0].text).toHaveLength(2000);
    expect(text).not.toContain("private reasoning");
    signal.abort();
    return { finalText: "stale" };
  });
  const createSession = vi.fn(async () => ({ run, close }) as unknown as AgentSession);
  const client = { provider: "pi", createSession } as unknown as AgentClient;
  const result = await predictPrompts(
    client,
    ".",
    model("haiku"),
    [
      ...Array.from({ length: 12 }, () => ({
        type: "user_message" as const,
        text: "x".repeat(2100),
      })),
      { type: "reasoning", text: "private reasoning" },
      { type: "assistant_message", text: "done" },
    ],
    signal.signal,
  );
  expect(result).toBeUndefined();
  expect(close).toHaveBeenCalledOnce();
});
