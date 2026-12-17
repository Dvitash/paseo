// Use the outer Paseo provider as the namespace. An OMP model id can itself
// contain a provider prefix and must be passed through unchanged.
async function providers(client, cwd) {
  const [snapshot, available] = await Promise.all([
    client.getProvidersSnapshot({ cwd }),
    client.listAvailableProviders(),
  ]);
  if (available.error) throw new Error(available.error);
  return snapshot.entries.map(({ provider, label, enabled }) => {
    const state = available.providers.find((p) => p.provider === provider);
    return {
      provider,
      label,
      enabled,
      available: !!(enabled && state?.available),
      ...(state?.error ? { error: state.error } : {}),
    };
  });
}

async function models(client, cwd, provider) {
  const result = await client.listProviderModels(provider, { cwd });
  if (result.error) throw new Error(result.error);
  return result.models.map((m) => ({
    id: m.id,
    label: m.label,
    ...(m.isDefault ? { isDefault: true } : {}),
    thinking: (m.thinkingOptions ?? []).map((t) => t.id),
    defaultThinking: m.defaultThinkingOptionId ?? m.thinkingOptions?.find((t) => t.isDefault)?.id,
  }));
}

export async function catalog(client, { cwd, provider }) {
  const entries = await providers(client, cwd);
  const selected = entries.filter((p) => !provider || p.provider === provider);
  if (!selected.length) throw new Error("Unknown Paseo provider " + provider);
  return Promise.all(
    selected.map(async (entry) => {
      if (!entry.available) return entry;
      try {
        return { ...entry, models: await models(client, cwd, entry.provider) };
      } catch (err) {
        return { ...entry, error: err.message };
      }
    }),
  );
}

export async function validate(client, { cwd, provider, model, thinking }) {
  const [entry] = await catalog(client, { cwd, provider });
  if (!entry.available || entry.error)
    throw new Error(provider + ": " + (entry.error || "disabled or unavailable"));
  if (!model && !thinking) return;
  const target = entry.models.find((m) => (model ? m.id === model : m.isDefault));
  if (!target) throw new Error("Choose an exact model from hub_models for " + provider);
  if (thinking && !target.thinking.includes(thinking)) {
    throw new Error(target.id + " supports these thinking IDs: " + JSON.stringify(target.thinking));
  }
  return target.id;
}

function settings(a) {
  return {
    agentId: a.id,
    provider: a.provider,
    model: a.model,
    thinking: a.thinkingOptionId,
    effectiveThinking: a.effectiveThinkingOptionId,
    status: a.status,
  };
}

export async function sliceSettings(client, input) {
  const { agentId, repo, slice, provider, model, thinking, prompt } = input;
  // A slice agent carries the slice label. A spawn that owns the slice has no
  // slice label: the board names it by the owner session, which the caller
  // matched against the daemon's records (including sessions kept across a
  // provider switch). An OMP spawn's live handle must still be that session.
  const role = input.role ?? "slice";
  if (role !== "slice" && role !== "spawn") throw new Error("Unknown Paseo owner role " + role);
  async function read(first = false) {
    const a = (await client.fetchAgent(agentId))?.agent;
    const tags = a?.labels;
    if (
      !a ||
      a.archivedAt ||
      tags?.verify !== "1" ||
      tags.verify_role !== role ||
      tags.verify_repo !== repo ||
      (role === "slice" ? tags.verify_slice !== slice : tags.verify_slice && tags.verify_slice !== slice) ||
      (role === "spawn" &&
        first &&
        a.provider === "omp" &&
        (!input.session || a.persistence?.nativeHandle !== input.session))
    ) {
      throw new Error("No matching active Paseo " + role + " agent");
    }
    return a;
  }
  const before = await read(true);
  if (!provider && !model && !thinking && !prompt) return settings(before);
  const switching = provider && provider !== before.provider;
  const target = provider || before.provider;
  if (switching && (!model || !prompt?.trim())) {
    throw new Error("Switching providers starts a turn. Supply a model and a continuation prompt.");
  }
  if (prompt && !prompt.trim()) throw new Error("The continuation prompt is empty");
  const wanted = model || before.model;
  await validate(client, { cwd: before.cwd, provider: target, model: wanted, thinking });
  let queued = false;
  try {
    if (switching) {
      const result = await client.switchAgentProvider(agentId, {
        provider,
        model,
        thinkingOptionId: thinking ?? undefined,
        text: prompt,
        activeTurnBehavior: "queue",
      });
      queued = result.deliveryStatus === "queued";
    } else {
      const options = { expectedProvider: target };
      if (model && model !== before.model) await client.setAgentModel(agentId, model, options);
      if (thinking && (wanted !== before.model || thinking !== before.thinkingOptionId)) {
        await client.setAgentThinkingOption(agentId, thinking, options);
      }
    }
  } catch (error) {
    // A switch can commit even when the first turn fails.
    const current = await read();
    throw new Error(error.message + " Current settings: " + JSON.stringify(settings(current)));
  }
  const current = await read();
  const actual = settings(current);
  const matched =
    actual.provider === target &&
    actual.model === wanted &&
    (!thinking || actual.thinking === thinking);
  if (!switching && prompt && matched) {
    const receipt = await client.sendAgentMessage(agentId, prompt, { activeTurnBehavior: "queue" });
    queued = receipt.deliveryStatus === "queued";
  }
  return { ...actual, outcome: queued ? "queued" : matched ? "confirmed" : "mismatch" };
}
