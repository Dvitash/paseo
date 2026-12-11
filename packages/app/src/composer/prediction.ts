import type { ComposerInputSnapshot, ComposerKeyPressEvent } from "@/composer/input/input";

/** What the composer shows after the caret while a prediction applies to the draft. */
export interface PredictionGhost {
  /** The rest of the matching prediction, dim after the draft; empty once the draft is one. */
  suffix: string;
  /** Other predictions Tab offers when the draft already equals one of two or more. */
  more: number;
}

interface PredictionMatch {
  ghost: PredictionGhost;
  /** The text Tab inserts. */
  tab: string;
  /** The text Right Arrow inserts; null when nothing is left to insert. */
  right: string | null;
}

// Like OMP's composer: a prediction applies only to a single-line draft with the caret at its end.
function matchPrediction(
  choices: readonly string[] | null | undefined,
  input: ComposerInputSnapshot,
): PredictionMatch | null {
  if (!choices?.length) return null;
  const { text, selection } = input;
  if (text.includes("\n") || selection.start !== text.length || selection.end !== text.length) {
    return null;
  }
  const completion = choices.find(
    (choice) => choice.length > text.length && choice.startsWith(text),
  );
  if (completion !== undefined) {
    return {
      ghost: { suffix: completion.slice(text.length), more: 0 },
      tab: completion,
      right: completion,
    };
  }
  const index = choices.indexOf(text);
  if (index === -1 || choices.length < 2) return null;
  return {
    ghost: { suffix: "", more: choices.length - 1 },
    tab: choices[(index + 1) % choices.length],
    right: null,
  };
}

export function resolvePredictionGhost(
  choices: readonly string[] | null | undefined,
  input: ComposerInputSnapshot,
): PredictionGhost | null {
  return matchPrediction(choices, input)?.ghost ?? null;
}

/**
 * The draft after a Tab or Right Arrow press over the prediction, or null when the press is not
 * the composer's. Tab inserts the rest of the matching prediction, or once the draft equals one of
 * several, swaps in the next. Right Arrow only inserts. Neither sends.
 */
export function acceptPrediction(
  choices: readonly string[] | null | undefined,
  event: Pick<ComposerKeyPressEvent, "key" | "hasModifier" | "input">,
): string | null {
  if (event.hasModifier || (event.key !== "Tab" && event.key !== "ArrowRight")) return null;
  const match = matchPrediction(choices, event.input);
  if (!match) return null;
  return event.key === "Tab" ? match.tab : match.right;
}

export interface WordSuggestion {
  draft: string;
  suffix: string;
}

export function wordQuery(input: ComposerInputSnapshot) {
  const { text, selection } = input;
  if (selection.start !== text.length || selection.end !== text.length) return null;
  const match = /[\p{L}\p{M}']+$/u.exec(text);
  if (!match || match[0].length > 128) return null;
  const before = text.slice(0, match.index);
  if (/[^\s("“]$/u.test(before) || before.split("`").length % 2 === 0 || /^\s*\//.test(text))
    return null;
  return { before: before.slice(-2000), prefix: match[0] };
}

export function acceptWord(
  word: WordSuggestion | null | undefined,
  event: Pick<ComposerKeyPressEvent, "key" | "hasModifier" | "input">,
) {
  if (!word || word.draft !== event.input.text || event.hasModifier || !wordQuery(event.input))
    return null;
  if (event.key !== "Tab" && event.key !== "ArrowRight") return null;
  return word.draft + word.suffix + (event.key === "Tab" ? " " : "");
}
