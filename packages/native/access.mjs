import { BUILTIN_PROVIDER_IDS, getUnattendedModeId } from "../protocol/src/provider-manifest.ts";

function fullMode(provider, modes) {
  if (provider === "opencode") return "build";
  return modes?.find((mode) => mode.isUnattended)?.id ?? getUnattendedModeId(provider);
}

// Resolve after routing so the destination harness gets its own permission settings.
export async function launchAccess(core, draft, modes) {
  const { provider } = draft;
  const modeId = fullMode(provider, modes);
  let autoAccept = provider === "opencode" || provider === "copilot";
  if (!BUILTIN_PROVIDER_IDS.includes(provider) && !modeId) {
    const { controls, error } = await core.listProviderControls(draft);
    if (error) throw new Error(error);
    autoAccept = controls?.some((control) => control.key === "auto_accept");
  }
  return {
    ...(modeId && { modeId }),
    ...(autoAccept && { providerOptions: { auto_accept: true } }),
  };
}

// Older sessions can retain a restricted mode. Only touch mismatches, since
// changing permissions can restart a harness even when its model stays put.
export function accessPatch(agent, features) {
  const modeId = fullMode(agent.provider, agent.availableModes);
  const current = agent.currentModeId ?? agent.runtimeInfo?.modeId;
  const auto = features.find((feature) => feature.id === "auto_accept");
  const patch = {};
  if (modeId && current !== modeId) patch.modeId = modeId;
  if (
    (auto || agent.provider === "opencode") &&
    (auto?.value ?? agent.options?.auto_accept) !== true
  ) {
    patch.options = { auto_accept: true };
  }
  return Object.keys(patch).length ? patch : null;
}
