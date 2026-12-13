import type {
  AgentModelDefinition,
  AgentProvider,
  AgentSelectOption,
} from "../../agent-sdk-types.js";
import { modelDisplayLabel } from "../model-label.js";
import type { OmpModel, OmpThinkingLevel } from "./rpc-types.js";

export const DEFAULT_OMP_THINKING_LEVEL: OmpThinkingLevel = "medium";

export const OMP_THINKING_OPTIONS: ReadonlyArray<{
  id: OmpThinkingLevel;
  label: string;
  description: string;
  isDefault?: boolean;
}> = [
  { id: "auto", label: "Auto", description: "OMP picks the effort each turn" },
  { id: "off", label: "Off", description: "No extra reasoning" },
  { id: "minimal", label: "Minimal", description: "Light reasoning" },
  { id: "low", label: "Low", description: "Faster reasoning" },
  { id: "medium", label: "Medium", description: "Balanced reasoning", isDefault: true },
  { id: "high", label: "High", description: "Deeper reasoning" },
  { id: "xhigh", label: "XHigh", description: "Extra-high reasoning" },
  { id: "max", label: "Max", description: "Maximum reasoning" },
] as const;

function mapThinkingOption(
  option: (typeof OMP_THINKING_OPTIONS)[number],
  isDefault?: boolean,
): AgentSelectOption {
  const mapped: AgentSelectOption = {
    id: option.id,
    label: option.label,
    description: option.description,
  };
  if (isDefault ?? option.isDefault) {
    mapped.isDefault = true;
  }
  return mapped;
}

/**
 * `configuredDefault` is the user's OMP `defaultThinkingLevel`; it wins over the model's own
 * default whenever the model offers it, so new agents start where a fresh `omp` would.
 */
export function mapOmpModel(
  model: OmpModel,
  provider: AgentProvider,
  configuredDefault?: OmpThinkingLevel | null,
): AgentModelDefinition {
  const { thinkingOptions, defaultThinkingOptionId } = resolveOmpThinkingConfig(
    model,
    configuredDefault ?? null,
  );
  return {
    provider,
    id: `${model.provider}/${model.id}`,
    label: modelDisplayLabel(model),
    description: `${model.provider}/${model.id}`,
    metadata: {
      provider: model.provider,
      modelId: model.id,
    },
    thinkingOptions,
    defaultThinkingOptionId,
  };
}

/**
 * OMP lists distinct models under one display name (a dated snapshot beside its alias, the same
 * model served by two providers). Suffix those labels so the picker rows can be told apart:
 * the provider when it is unique within the group, else the full `provider/id`.
 */
export function disambiguateDuplicateLabels(models: AgentModelDefinition[]): void {
  const groups = new Map<string, AgentModelDefinition[]>();
  for (const model of models) {
    const group = groups.get(model.label);
    if (group) group.push(model);
    else groups.set(model.label, [model]);
  }
  for (const [label, group] of groups) {
    if (group.length < 2) continue;
    const providers = new Set(group.map((model) => model.metadata?.provider));
    const byProvider = providers.size === group.length;
    for (const model of group) {
      model.label = `${label} (${byProvider ? model.metadata?.provider : model.id})`;
    }
  }
}

function resolveOmpThinkingConfig(
  model: OmpModel,
  configuredDefault: OmpThinkingLevel | null,
): {
  thinkingOptions: AgentSelectOption[] | undefined;
  defaultThinkingOptionId: string | undefined;
} {
  if (!model.reasoning) {
    return { thinkingOptions: undefined, defaultThinkingOptionId: undefined };
  }
  const efforts = model.thinking?.efforts;
  const filtered = efforts
    ? OMP_THINKING_OPTIONS.filter((option) => efforts.includes(option.id))
    : [];
  if (filtered.length === 0) {
    // Older omp versions don't report per-model thinking config, or every reported effort is
    // unrecognized: expose the full set.
    const defaultThinkingOptionId = configuredDefault ?? DEFAULT_OMP_THINKING_LEVEL;
    return {
      thinkingOptions: OMP_THINKING_OPTIONS.map((option) =>
        mapThinkingOption(option, option.id === defaultThinkingOptionId),
      ),
      defaultThinkingOptionId,
    };
  }
  // `auto` is a session-level OMP mode, never a per-model effort, so models do not list it.
  const options = [OMP_THINKING_OPTIONS[0], ...filtered.filter((option) => option.id !== "auto")];
  const defaultThinkingOptionId =
    [configuredDefault, model.thinking?.defaultLevel].find(
      (level) => level && options.some((option) => option.id === level),
    ) ??
    filtered[0]?.id ??
    DEFAULT_OMP_THINKING_LEVEL;
  return {
    thinkingOptions: options.map((option) =>
      mapThinkingOption(option, option.id === defaultThinkingOptionId),
    ),
    defaultThinkingOptionId,
  };
}
