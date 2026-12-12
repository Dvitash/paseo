import {
  everyMsToParts,
  formatCadence,
  formatNextRun,
  resolveScheduleTitle,
  validateCron,
} from "../app/src/utils/schedule-format.ts";
import { getDeviceTimeZone } from "../app/src/utils/device-timezone.ts";

// Old interval schedules keep their exact cadence unless the expression was edited.
function expressionFor(cadence) {
  if (cadence.type === "cron") return cadence.expression;
  const { value, unit } = everyMsToParts(cadence.everyMs);
  const step = (max) => (value === 1 ? "*" : `*/${Math.min(value, max)}`);
  if (unit === "minutes") return `${step(59)} * * * *`;
  if (unit === "hours") return `0 ${step(23)} * * *`;
  return `0 9 ${step(31)} * *`;
}

function ago(timestamp) {
  const minutes = (Date.now() - Date.parse(timestamp)) / 60000;
  if (minutes < 1) return "just now";
  if (minutes < 60) return `${Math.floor(minutes)}m ago`;
  if (minutes < 1440) return `${Math.floor(minutes / 60)}h ago`;
  return `${Math.floor(minutes / 1440)}d ago`;
}

async function list(core) {
  const { error, schedules } = await core.scheduleList();
  if (error) throw new Error(error);
  const targets = new Map();
  for (const { target } of schedules) {
    if (target.type === "agent" && !targets.has(target.agentId)) {
      targets.set(
        target.agentId,
        core.fetchAgent(target.agentId).catch(() => undefined),
      );
    }
  }
  return Promise.all(
    schedules
      .sort((a, b) => Date.parse(b.createdAt) - Date.parse(a.createdAt))
      .map(async (s) => {
        const heartbeat = s.target.type === "agent";
        const target = heartbeat ? await targets.get(s.target.agentId) : undefined;
        let badge = s.status === "active" ? "Active" : "Paused";
        if (Date.parse(s.expiresAt) <= Date.now()) badge = "Expired";
        else if (target === null) badge = "Target gone";
        else if (s.status === "completed") badge = "Finished";
        const meta = [
          formatCadence(s.cadence),
          `Created ${ago(s.createdAt)}`,
          s.lastRunAt ? `Last run ${ago(s.lastRunAt)}` : "Never run",
        ];
        const next = formatNextRun(s.nextRunAt);
        if (badge === "Active" && next) meta.push(`Next run ${next}`);
        return {
          id: s.id,
          title: resolveScheduleTitle(s),
          badge,
          ended: badge !== "Active" && badge !== "Paused",
          meta: meta.join(" · "),
          heartbeat,
          agent: heartbeat
            ? target?.agent.title || (target ? "Untitled agent" : "Agent unavailable")
            : undefined,
          name: s.name,
          prompt: s.prompt,
          maxRuns: s.maxRuns,
          expression: expressionFor(s.cadence),
          timezone: s.cadence.timezone,
          config: s.target.config,
        };
      }),
  );
}

async function options(core, cwd) {
  const lifecycle = core.getLastServerInfoMessage()?.features?.workspaceMultiplicity === true;
  const [{ entries }, checkout] = await Promise.all([
    core.getProvidersSnapshot({ cwd }),
    lifecycle ? core.getCheckoutStatus(cwd) : null,
  ]);
  const providers = entries
    .filter((entry) => entry.enabled && !["unavailable", "error"].includes(entry.status))
    .map((entry) => ({
      id: entry.provider,
      modes: entry.modes?.map(({ id, label }) => ({ id, label })),
      defaultModel: entry.models?.find((m) => m.isDefault && m.isSelectable !== false)?.id,
      models: entry.models
        ?.filter((m) => m.isSelectable !== false)
        .map((m) => ({
          id: m.id,
          name: m.label,
          defaultThinking: m.defaultThinkingOptionId,
          thinking: m.thinkingOptions?.map(({ id }) => id),
        })),
    }));
  return { providers, lifecycle, worktree: checkout?.isGit === true };
}

function cron(command) {
  return {
    type: "cron",
    expression: command.expression,
    timezone: command.timezone || getDeviceTimeZone(),
  };
}

function save(core, command) {
  const { id, heartbeat, name, prompt, maxRuns, provider, model, modeId, thinking, cwd } = command;
  const cadence = command.expression === command.original ? undefined : cron(command);
  if (cadence) {
    const error = validateCron(cadence.expression);
    if (error) throw new Error(error);
  }
  if (heartbeat) return core.scheduleUpdate({ id, cadence });
  const config = {
    provider,
    cwd,
    model: model || (id ? null : undefined),
    modeId: modeId || (id ? null : undefined),
    thinkingOptionId: thinking || (id ? null : undefined),
    ...(command.lifecycle
      ? { archiveOnFinish: command.archive, isolation: command.isolation }
      : {}),
  };
  if (id) {
    return core.scheduleUpdate({
      id,
      name: name || null,
      prompt,
      cadence,
      maxRuns,
      newAgentConfig: config,
    });
  }
  return core.scheduleCreate({
    name,
    prompt,
    cadence,
    maxRuns,
    target: { type: "new-agent", config: { ...config, title: name || undefined } },
  });
}

export async function handleSchedules(core, command, emit) {
  const { type, id, cwd } = command;
  try {
    if (type === "schedules.preview") {
      const cadence = cron(command);
      const error = validateCron(cadence.expression);
      emit({ type, expression: cadence.expression, error, label: error || formatCadence(cadence) });
      return;
    }
    if (!core.isConnected) throw new Error("Not connected to Paseo");
    let result;
    switch (type) {
      case "schedules.list":
        emit({ type, rows: await list(core) });
        return;
      case "schedules.options":
        emit({ type, cwd, ...(await options(core, cwd)) });
        return;
      case "schedules.save":
        result = await save(core, command);
        break;
      case "schedules.pause":
        result = await core.schedulePause({ id });
        break;
      case "schedules.resume":
        result = await core.scheduleResume({ id });
        break;
      case "schedules.run":
        result = await core.scheduleRunOnce({ id });
        break;
      case "schedules.delete":
        result = await core.scheduleDelete({ id });
        break;
      default:
        throw new Error(`Unknown schedule command: ${type}`);
    }
    if (result.error) throw new Error(result.error);
    emit({ type: "schedules.changed" });
  } catch (cause) {
    emit({
      type: "schedules.error",
      command: type,
      cwd,
      message: cause instanceof Error ? cause.message : String(cause),
    });
  }
}
