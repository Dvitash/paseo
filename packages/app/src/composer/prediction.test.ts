import { describe, expect, it } from "vitest";
import { acceptPrediction, resolvePredictionGhost } from "@/composer/prediction";

const CHOICES = ["run the tests", "commit it", "open a PR"];

function snapshot(text: string, caret = text.length, selectionEnd = caret) {
  return { text, selection: { start: caret, end: selectionEnd } };
}

function press(key: string, text: string, options: { caret?: number; hasModifier?: boolean } = {}) {
  return { key, hasModifier: options.hasModifier ?? false, input: snapshot(text, options.caret) };
}

describe("resolvePredictionGhost", () => {
  it("shows the first prediction whole over an empty draft", () => {
    expect(resolvePredictionGhost(CHOICES, snapshot(""))).toEqual({
      suffix: "run the tests",
      more: 0,
    });
  });

  it("shows the rest of the first prediction the draft is a strict prefix of", () => {
    expect(resolvePredictionGhost(CHOICES, snapshot("com"))).toEqual({ suffix: "mit it", more: 0 });
  });

  it("offers the other predictions once the draft equals one", () => {
    expect(resolvePredictionGhost(CHOICES, snapshot("commit it"))).toEqual({ suffix: "", more: 2 });
    expect(resolvePredictionGhost(["commit it"], snapshot("commit it"))).toBeNull();
  });

  it("hides when the draft diverges, spans lines, or the caret is not at the end", () => {
    expect(resolvePredictionGhost(CHOICES, snapshot("deploy"))).toBeNull();
    expect(resolvePredictionGhost(CHOICES, snapshot("run\nthe"))).toBeNull();
    expect(resolvePredictionGhost(CHOICES, snapshot("run", 1))).toBeNull();
    expect(resolvePredictionGhost(CHOICES, snapshot("run", 0, 3))).toBeNull();
    expect(resolvePredictionGhost(null, snapshot(""))).toBeNull();
  });
});

describe("acceptPrediction", () => {
  it("inserts the rest of the prediction on Tab or Right Arrow", () => {
    expect(acceptPrediction(CHOICES, press("Tab", ""))).toBe("run the tests");
    expect(acceptPrediction(CHOICES, press("ArrowRight", "op"))).toBe("open a PR");
  });

  it("cycles to the next prediction on Tab once the draft equals one", () => {
    let text = acceptPrediction(CHOICES, press("Tab", "")) ?? "";
    const seen = [text];
    for (let i = 0; i < CHOICES.length; i++) {
      text = acceptPrediction(CHOICES, press("Tab", text)) ?? "";
      seen.push(text);
    }

    expect(seen).toEqual(["run the tests", "commit it", "open a PR", "run the tests"]);
  });

  it("leaves Right Arrow to the caret once nothing is left to insert", () => {
    expect(acceptPrediction(CHOICES, press("ArrowRight", "commit it"))).toBeNull();
  });

  it("ignores modified keys, other keys, and a caret before the end", () => {
    expect(acceptPrediction(CHOICES, press("Tab", "", { hasModifier: true }))).toBeNull();
    expect(acceptPrediction(CHOICES, press("Enter", ""))).toBeNull();
    expect(acceptPrediction(CHOICES, press("ArrowRight", "run", { caret: 1 }))).toBeNull();
    expect(acceptPrediction(undefined, press("Tab", ""))).toBeNull();
  });
});
