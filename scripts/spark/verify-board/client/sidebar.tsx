/* oxlint-disable no-nested-ternary, promise/always-return, react-perf/jsx-no-new-function-as-prop, react-perf/jsx-no-new-object-as-prop */
import {
  useAgent,
  useAgents,
  usePaseo,
  useRpc,
  useTerminal,
  useTerminals,
  type AgentRef,
  type PluginSidebarViewProps,
  type TerminalRef,
} from "@getpaseo/plugin/client";
import type { PluginAgentSnapshot, PluginTerminalSnapshot, PluginTheme } from "@getpaseo/plugin";
import * as PluginUI from "@getpaseo/plugin/client/ui";
import { Icon, ScrollView, useToast } from "@getpaseo/plugin/client/ui";
import { useCallback, useEffect, useMemo, useState } from "react";
import { ActivityIndicator, Animated, Easing, Platform, Pressable, Text, View } from "react-native";
import type { Board as BoardData, BoardsEvent } from "../shared/board";
import { ompAgentTitles, ompDefaultModel } from "../shared/rpc";
import { useQueryClient } from "@tanstack/react-query";
import { noteClock } from "./trace";
import { boardSnapshotKey, useBoardFeed } from "./board-feed";
import {
  attentionCount,
  boardName,
  gameState,
  hubPane,
  inPlay,
  NEEDS,
  openSlices,
  PROJECTS,
  type GameState,
} from "./model";
import { openBoardTab, registerSidebarStepper, useActiveBoardTab } from "./sidebar-nav";
import { stateColor } from "./ui";

const ADHOC_DIR = "/tmp";

const STATE_RANK: Record<GameState, number> = {
  stalled: 0,
  needs: 1,
  working: 2,
  idle: 3,
};

// Orchestrator (hub) chats; a project row turns green while its hub finished and nobody looked yet.
const hubAgentQuery = {
  where: (a: PluginAgentSnapshot) => a.labels?.verify === "1" && a.labels?.verify_role === "hub",
};

// No status filter: after a daemon restart every idle agent reports "closed" (stored, not loaded)
// until it is opened. Archived agents never reach plugin client state.
const adhocAgentQuery = {
  where: (a: PluginAgentSnapshot) => !a.background && a.labels?.verify !== "1",
  orderBy: ["createdAt", "desc"] as const,
};

// Agents started by another agent (`paseo run` from its shell) carry the caller's id; nest them under it.
const PARENT_AGENT_LABEL = "paseo.parent-agent-id";
const ROOT_GROUP = "\u0000root";
const adhocAgentParentQuery = {
  ...adhocAgentQuery,
  groupBy: (a: PluginAgentSnapshot) =>
    a.parentAgentId ?? a.labels?.[PARENT_AGENT_LABEL] ?? ROOT_GROUP,
};

// The Paseo fork's host loads a row's chat and pre-renders its tab once the pointer rests on it.
// Optional: the published plugin types and older hosts lack it.
type PrefetchNavigation = PluginSidebarViewProps["navigation"] & {
  prefetch?(ref: AgentRef | TerminalRef): void;
};

interface AgentTreeNode {
  ref: AgentRef;
  depth: number;
  last: boolean;
}

/** Depth-first: each agent, then its children, newest activity first at every level. A child whose parent is not listed is a root. */
function agentTree(
  ordered: readonly AgentRef[],
  groups: readonly { key: string; items: readonly AgentRef[] }[],
): AgentTreeNode[] {
  const listed = new Set(ordered.map((r) => r.id));
  const parentOf = new Map<string, string>();
  for (const group of groups) {
    if (group.key === ROOT_GROUP || !listed.has(group.key)) continue;
    for (const ref of group.items) parentOf.set(ref.id, group.key);
  }
  const children = new Map<string, AgentRef[]>();
  for (const ref of ordered) {
    const parent = parentOf.get(ref.id);
    if (parent) (children.get(parent) ?? children.set(parent, []).get(parent)!).push(ref);
  }
  const out: AgentTreeNode[] = [];
  const seen = new Set<string>();
  const visit = (ref: AgentRef, depth: number, last: boolean) => {
    if (seen.has(ref.id)) return;
    seen.add(ref.id);
    out.push({ ref, depth, last });
    const kids = children.get(ref.id) ?? [];
    kids.forEach((kid, i) => visit(kid, depth + 1, i === kids.length - 1));
  };
  for (const ref of ordered) if (!parentOf.has(ref.id)) visit(ref, 0, true);
  // A parent cycle has no root; still list its members.
  for (const ref of ordered) visit(ref, 0, true);
  return out;
}

const adhocTerminalQuery = {
  where: (t: PluginTerminalSnapshot) => !t.isScript,
  orderBy: ["createdAt", "desc"] as const,
};

type SidebarEntry =
  | { kind: "project"; key: string; repo: string }
  | { kind: "agent"; key: string; ref: AgentRef }
  | { kind: "terminal"; key: string; ref: TerminalRef };

// Every row's status mark (dot, spinner, ask badge) fills the same 12 px slot, so the labels line up.
const MARK_SLOT = 12;
const SPINNER_SIZE = 10;

function StatusDot({ color, hollow }: { color: string; hollow?: boolean }) {
  return (
    <View
      style={{
        width: MARK_SLOT,
        height: MARK_SLOT,
        alignItems: "center",
        justifyContent: "center",
        flexShrink: 0,
      }}
    >
      <View
        style={{
          width: 7,
          height: 7,
          borderRadius: 4,
          backgroundColor: hollow ? undefined : color,
          borderWidth: hollow ? 1.5 : 0,
          borderColor: color,
        }}
      />
    </View>
  );
}

// One rotation shared by every spinner, so they all turn in phase no matter when each row mounted.
const SPIN_MS = 900;
const spin = new Animated.Value(0);
const spinTurn = spin.interpolate({ inputRange: [0, 1], outputRange: ["0deg", "360deg"] });
let spinUsers = 0;
let spinLoop: Animated.CompositeAnimation | null = null;

function useSharedSpin() {
  useEffect(() => {
    if (spinUsers++ === 0) {
      spinLoop = Animated.loop(
        Animated.timing(spin, {
          toValue: 1,
          duration: SPIN_MS,
          easing: Easing.linear,
          useNativeDriver: Platform.OS !== "web",
        }),
      );
      spinLoop.start();
    }
    return () => {
      if (--spinUsers === 0) {
        spinLoop?.stop();
        spinLoop = null;
        spin.setValue(0);
      }
    };
  }, []);
}

function WorkingSpinner({ color }: { color: string }) {
  useSharedSpin();
  return (
    <View
      style={{
        width: MARK_SLOT,
        height: MARK_SLOT,
        alignItems: "center",
        justifyContent: "center",
        flexShrink: 0,
      }}
    >
      <Animated.View
        style={{
          width: SPINNER_SIZE,
          height: SPINNER_SIZE,
          borderRadius: SPINNER_SIZE / 2,
          borderWidth: 1.5,
          borderColor: "transparent",
          borderTopColor: color,
          borderRightColor: color,
          transform: [{ rotate: spinTurn }],
        }}
      />
    </View>
  );
}

// Apps built before AgentStatusIcon existed don't export it; fall back to the old marks there.
const HostAgentStatusIcon = (PluginUI as Partial<typeof PluginUI>).AgentStatusIcon;

function AskBadge({ color }: { color: string }) {
  return (
    <View
      style={{
        width: 12,
        height: 12,
        borderRadius: 6,
        backgroundColor: color,
        alignItems: "center",
        justifyContent: "center",
        flexShrink: 0,
      }}
    >
      <Text style={{ color: "#fff", fontSize: 9, fontWeight: "800", lineHeight: 11 }}>!</Text>
    </View>
  );
}

function LegacyAgentMark({ agent, theme }: { agent: PluginAgentSnapshot; theme: PluginTheme }) {
  const working = agent.status === "running" || agent.status === "initializing";
  // A question or permission prompt keeps the agent "running"; show it as waiting on the user.
  if (agent.attentionReason === "permission" || (working && agent.requiresAttention))
    return <AskBadge color={theme.colors.statusDanger} />;
  const color =
    agent.status === "error"
      ? theme.colors.statusDanger
      : agent.requiresAttention && agent.attentionReason === "finished"
        ? theme.colors.statusSuccess
        : agent.requiresAttention
          ? theme.colors.statusWarning
          : working
            ? theme.colors.accent
            : theme.colors.foregroundMuted;
  if (working) return <WorkingSpinner color={color} />;
  return <StatusDot color={color} hollow={agent.status === "idle" && !agent.requiresAttention} />;
}

function SmallActionBtn({
  theme,
  kind,
  busy,
  onPress,
}: {
  theme: PluginTheme;
  kind: "agent" | "terminal";
  busy: boolean;
  onPress(): void;
}) {
  const label = kind;
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={`New ${label} in ${ADHOC_DIR}`}
      disabled={busy}
      onPress={onPress}
      style={({ pressed }) => ({
        width: 24,
        height: 22,
        alignItems: "center",
        justifyContent: "center",
        borderRadius: 5,
        borderWidth: 1,
        borderColor: theme.colors.border,
        backgroundColor: pressed ? theme.colors.surface2 : theme.colors.surface1,
        opacity: busy ? 0.6 : 1,
      })}
    >
      {busy ? (
        <ActivityIndicator size="small" color={theme.colors.foregroundMuted} />
      ) : kind === "agent" ? (
        <Icon name="Bot" size={13} color={theme.colors.foreground} />
      ) : (
        <Icon name="Terminal" size={13} color={theme.colors.foreground} />
      )}
    </Pressable>
  );
}

// Hooks can't be conditional, so a row without a hub chat renders its board mark without useAgent.
function HubAwareMark({
  hubRef,
  state,
  theme,
}: {
  hubRef: AgentRef;
  state: GameState;
  theme: PluginTheme;
}) {
  const hub = useAgent(hubRef);
  if (state === "idle" && hub?.requiresAttention && hub.attentionReason === "finished")
    return <StatusDot color={theme.colors.statusSuccess} />;
  return <BoardMark state={state} theme={theme} />;
}

function BoardMark({ state, theme }: { state: GameState; theme: PluginTheme }) {
  const color = stateColor(theme, state);
  return state === "working" ? (
    <WorkingSpinner color={color} />
  ) : (
    <StatusDot color={color} hollow={state === "idle"} />
  );
}

function ProjectRow({
  board,
  hubRef,
  navigation,
  theme,
  active,
  onPress,
}: {
  board: BoardData;
  hubRef?: AgentRef;
  navigation: PrefetchNavigation;
  theme: PluginTheme;
  active: boolean;
  onPress(): void;
}) {
  const state = gameState(board);
  const needs = attentionCount(board);
  const slices = openSlices(board).length;
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={boardName(board)}
      onHoverIn={() => {
        if (hubRef && !active) navigation.prefetch?.(hubRef);
      }}
      onPress={onPress}
      style={({ pressed }) => ({
        flexDirection: "row",
        alignItems: "center",
        gap: 8,
        paddingHorizontal: 10,
        paddingVertical: 6,
        borderRadius: 6,
        backgroundColor: active
          ? theme.colors.surface2
          : pressed
            ? theme.colors.surface1
            : "transparent",
      })}
    >
      {hubRef ? (
        <HubAwareMark hubRef={hubRef} state={state} theme={theme} />
      ) : (
        <BoardMark state={state} theme={theme} />
      )}
      <Text
        numberOfLines={1}
        style={{
          flex: 1,
          color: active ? theme.colors.foreground : theme.colors.foreground,
          fontSize: 13,
          fontWeight: active ? "600" : "400",
        }}
      >
        {boardName(board)}
      </Text>
      {needs > 0 ? (
        <View
          style={{
            paddingHorizontal: 5,
            paddingVertical: 1,
            borderRadius: 9,
            backgroundColor:
              state === "stalled" ? theme.colors.statusDanger : theme.colors.statusWarning,
          }}
        >
          <Text style={{ color: theme.colors.accentForeground, fontSize: 10, fontWeight: "700" }}>
            {String(needs)}
          </Text>
        </View>
      ) : slices > 0 ? (
        <Text style={{ color: theme.colors.foregroundMuted, fontSize: 11 }}>{String(slices)}</Text>
      ) : null}
    </Pressable>
  );
}

function AgentRow({
  agentRef,
  ompTitle,
  theme,
  active,
  depth,
  last,
  onPress,
  onHover,
}: {
  agentRef: AgentRef;
  ompTitle?: string;
  theme: PluginTheme;
  active: boolean;
  depth: number;
  last: boolean;
  onPress(): void;
  onHover(): void;
}) {
  const agent = useAgent(agentRef);
  if (!agent) return null;
  const label = ompTitle?.trim() || agent.title?.trim() || "Untitled agent";
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={label}
      onPress={onPress}
      onHoverIn={onHover}
      style={({ pressed }) => ({
        flexDirection: "row",
        alignItems: "center",
        gap: 8,
        paddingLeft: 10 + Math.max(0, depth - 1) * 14,
        paddingRight: 10,
        paddingVertical: 6,
        borderRadius: 6,
        backgroundColor: active
          ? theme.colors.surface2
          : pressed
            ? theme.colors.surface1
            : "transparent",
      })}
    >
      {depth > 0 ? (
        <Text
          style={{
            color: theme.colors.foregroundMuted,
            fontSize: 12,
            width: 10,
            marginRight: -4,
            opacity: 0.7,
          }}
        >
          {last ? "└" : "├"}
        </Text>
      ) : null}
      {HostAgentStatusIcon ? (
        <HostAgentStatusIcon agent={agentRef} size={14} selected={active} />
      ) : (
        <LegacyAgentMark agent={agent} theme={theme} />
      )}
      <Text
        numberOfLines={1}
        style={{
          flex: 1,
          color: theme.colors.foreground,
          fontSize: 13,
          fontWeight: active ? "600" : "400",
        }}
      >
        {label}
      </Text>
    </Pressable>
  );
}

function TerminalRow({
  terminalRef,
  theme,
  active,
  onPress,
  onHover,
}: {
  terminalRef: TerminalRef;
  theme: PluginTheme;
  active: boolean;
  onPress(): void;
  onHover(): void;
}) {
  const term = useTerminal(terminalRef);
  if (!term) return null;
  const label = term.title?.trim() || "Terminal";
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={label}
      onPress={onPress}
      onHoverIn={onHover}
      style={({ pressed }) => ({
        flexDirection: "row",
        alignItems: "center",
        gap: 8,
        paddingHorizontal: 10,
        paddingVertical: 6,
        borderRadius: 6,
        backgroundColor: active
          ? theme.colors.surface2
          : pressed
            ? theme.colors.surface1
            : "transparent",
      })}
    >
      <Icon
        name="Terminal"
        size={12}
        color={active ? theme.colors.accent : theme.colors.foregroundMuted}
      />
      <Text
        numberOfLines={1}
        style={{
          flex: 1,
          color: theme.colors.foreground,
          fontSize: 13,
          fontWeight: active ? "600" : "400",
        }}
      >
        {label}
      </Text>
    </Pressable>
  );
}

export function BoardSidebarView({
  theme,
  layout,
  active,
  navigation,
  dismiss,
}: PluginSidebarViewProps) {
  const prefetchNavigation: PrefetchNavigation = navigation;
  const paseo = usePaseo();
  const toast = useToast();
  const getDefaultModel = useRpc(ompDefaultModel);
  const getAgentTitles = useRpc(ompAgentTitles);
  const activeBoardTab = useActiveBoardTab();
  const [boardData, setBoardData] = useState<BoardsEvent | null>(null);
  const [ompTitles, setOmpTitles] = useState<Record<string, string>>({});
  const [spawning, setSpawning] = useState<"agent" | "terminal" | null>(null);
  const [activeTerminalKey, setActiveTerminalKey] = useState<string | null>(null);
  // A spawned agent or terminal to open once its snapshot reaches client state. State, not a ref: the
  // snapshot can arrive before the create call returns, so setting it must itself re-run the open effect.
  const [pendingOpen, setPendingOpen] = useState<{ kind: "agent" | "terminal"; id: string } | null>(
    null,
  );
  const queries = useQueryClient();
  useBoardFeed(null, (event) => {
    noteClock(event);
    queries.setQueryData(boardSnapshotKey, event);
    setBoardData(event);
  });

  const orderedAgentRefs = useAgents(adhocAgentQuery);
  const agentParentGroups = useAgents(adhocAgentParentQuery);
  const hubAgentRefs = useAgents(hubAgentQuery);
  const hubRefById = useMemo(() => new Map(hubAgentRefs.map((r) => [r.id, r])), [hubAgentRefs]);
  const agentNodes = useMemo(
    () => agentTree(orderedAgentRefs, agentParentGroups),
    [orderedAgentRefs, agentParentGroups],
  );
  const agentRefs = useMemo(() => agentNodes.map((n) => n.ref), [agentNodes]);
  const terminalRefs = useTerminals(adhocTerminalQuery);

  const agentIdsKey = agentRefs.map((r) => r.id).join(",");
  useEffect(() => {
    if (!agentIdsKey) return;
    const agentIds = agentIdsKey.split(",");
    let cancelled = false;
    const load = () => {
      void getAgentTitles({ agentIds })
        .then((res) => {
          if (!cancelled && res?.titles) setOmpTitles(res.titles);
        })
        .catch(() => {});
    };
    load();
    const timer = setInterval(load, 10_000);
    return () => {
      cancelled = true;
      clearInterval(timer);
    };
  }, [agentIdsKey, getAgentTitles]);
  // Clear local terminal highlight when focus moves to a board tab or an agent.
  useEffect(() => {
    if (activeBoardTab !== null || active.agent !== null) {
      setActiveTerminalKey(null);
    }
  }, [activeBoardTab, active.agent]);

  // Open a newly spawned agent or terminal as soon as it is both requested and listed, in either order.
  useEffect(() => {
    if (!pendingOpen) return;
    if (pendingOpen.kind === "agent") {
      const ref = agentRefs.find((r) => r.id === pendingOpen.id);
      if (!ref) return;
      navigation.openAgent(ref);
    } else {
      const ref = terminalRefs.find((r) => r.id === pendingOpen.id);
      if (!ref) return;
      setActiveTerminalKey(ref.key);
      navigation.openTerminal(ref);
    }
    setPendingOpen(null);
    if (layout.compact) dismiss();
  }, [pendingOpen, agentRefs, terminalRefs, navigation, layout.compact, dismiss]);

  const boards = useMemo(() => boardData?.boards ?? [], [boardData?.boards]);
  const workingProjects = useMemo(() => {
    const list = boards.filter((b) => inPlay(b) || b.repo === activeBoardTab);
    return [...list].sort((a, b) => {
      const diff = STATE_RANK[gameState(a)] - STATE_RANK[gameState(b)];
      if (diff !== 0) return diff;
      return boardName(a).localeCompare(boardName(b));
    });
  }, [boards, activeBoardTab]);

  const needCount = useMemo(() => boards.reduce((sum, b) => sum + attentionCount(b), 0), [boards]);

  const entries = useMemo<SidebarEntry[]>(() => {
    const out: SidebarEntry[] = [];
    for (const b of workingProjects)
      out.push({ kind: "project", key: `project:${b.repo}`, repo: b.repo });
    for (const ref of agentRefs) out.push({ kind: "agent", key: `agent:${ref.key}`, ref });
    for (const ref of terminalRefs) out.push({ kind: "terminal", key: `terminal:${ref.key}`, ref });
    return out;
  }, [workingProjects, agentRefs, terminalRefs]);

  const activateEntry = useCallback(
    (entry: SidebarEntry) => {
      if (entry.kind === "project") {
        setActiveTerminalKey(null);
        openBoardTab(entry.repo);
      } else if (entry.kind === "agent") {
        setActiveTerminalKey(null);
        navigation.openAgent(entry.ref);
      } else {
        setActiveTerminalKey(entry.ref.key);
        navigation.openTerminal(entry.ref);
      }
      if (layout.compact) dismiss();
    },
    [navigation, layout.compact, dismiss],
  );

  // Wire global Alt+ArrowUp / Alt+ArrowDown to step across all open sidebar items.
  useEffect(() => {
    return registerSidebarStepper((delta) => {
      if (entries.length === 0) return;
      let idx = -1;
      if (activeBoardTab !== null) {
        idx = entries.findIndex((e) => e.kind === "project" && e.repo === activeBoardTab);
      } else if (active.agent) {
        idx = entries.findIndex((e) => e.kind === "agent" && e.ref.key === active.agent?.key);
      } else if (activeTerminalKey) {
        idx = entries.findIndex((e) => e.kind === "terminal" && e.ref.key === activeTerminalKey);
      }
      const next =
        idx === -1
          ? delta > 0
            ? 0
            : entries.length - 1
          : (idx + delta + entries.length) % entries.length;
      const target = entries[next];
      if (target) activateEntry(target);
    });
  }, [entries, activeBoardTab, active.agent, activeTerminalKey, activateEntry]);

  const spawnAgent = async () => {
    setSpawning("agent");
    try {
      const ws = await paseo.workspaces.open(ADHOC_DIR);
      const { model: ompDefault } = await getDefaultModel({}).catch(() => ({ model: null }));
      let model = ompDefault;
      if (!model) {
        const { models } = await paseo.providers.listModels("omp");
        model = models?.find((m) => m.isDefault)?.id ?? null;
        if (!model) throw new Error("OMP did not report a default model.");
      }
      const agent = await ws.agents.create({ config: { provider: `omp/${model}` } });
      setPendingOpen({ kind: "agent", id: agent.id });
    } catch (error) {
      toast.error(
        `Could not start agent: ${error instanceof Error ? error.message : String(error)}`,
      );
    } finally {
      setSpawning(null);
    }
  };

  const spawnTerminal = async () => {
    setSpawning("terminal");
    try {
      const ws = await paseo.workspaces.open(ADHOC_DIR);
      const term = await ws.terminals.create({ name: "tmp" });
      setPendingOpen({ kind: "terminal", id: term.id });
    } catch (error) {
      toast.error(
        `Could not start terminal: ${error instanceof Error ? error.message : String(error)}`,
      );
    } finally {
      setSpawning(null);
    }
  };

  const adhocCount = agentRefs.length + terminalRefs.length;

  return (
    <View style={{ flex: 1 }}>
      {/* Top half: working board projects */}
      <View style={{ flex: 1, minHeight: 0 }}>
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            paddingHorizontal: 10,
            paddingTop: 8,
            paddingBottom: 2,
            gap: 6,
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <Text
              style={{
                color: theme.colors.foregroundMuted,
                fontSize: 11,
                fontWeight: "600",
                letterSpacing: 0.4,
              }}
            >
              PROJECTS
            </Text>
            {workingProjects.length > 0 ? (
              <Text style={{ color: theme.colors.foregroundMuted, fontSize: 11 }}>
                {String(workingProjects.length)}
              </Text>
            ) : null}
          </View>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="Open board"
            onPress={() => {
              openBoardTab(needCount > 0 ? NEEDS : PROJECTS);
              if (layout.compact) dismiss();
            }}
            style={({ pressed }) => ({
              paddingHorizontal: 6,
              paddingVertical: 2,
              borderRadius: 5,
              backgroundColor: pressed ? theme.colors.surface2 : "transparent",
            })}
          >
            <Text
              style={{
                color: needCount > 0 ? theme.colors.statusWarning : theme.colors.foregroundMuted,
                fontSize: 11,
                fontWeight: needCount > 0 ? "600" : "500",
              }}
            >
              {needCount > 0 ? `Needs · ${needCount}` : "All"}
            </Text>
          </Pressable>
        </View>
        <ScrollView
          style={{ flex: 1 }}
          contentContainerStyle={{ paddingHorizontal: 6, paddingTop: 4, paddingBottom: 8, gap: 2 }}
        >
          {workingProjects.length === 0 ? (
            <Text
              style={{
                color: theme.colors.foregroundMuted,
                fontSize: 12,
                paddingHorizontal: 10,
                paddingVertical: 6,
              }}
            >
              {boardData ? "No active projects" : "Loading…"}
            </Text>
          ) : (
            workingProjects.map((b) => (
              <ProjectRow
                key={b.repo}
                board={b}
                navigation={prefetchNavigation}
                hubRef={hubRefById.get(hubPane(b) ?? "")}
                theme={theme}
                active={activeBoardTab === b.repo}
                onPress={() =>
                  activateEntry({ kind: "project", key: `project:${b.repo}`, repo: b.repo })
                }
              />
            ))
          )}
        </ScrollView>
      </View>

      {/* Horizontal split divider */}
      <View style={{ height: 1, backgroundColor: theme.colors.border }} />

      {/* Bottom half: ad-hoc agents & terminals */}
      <View style={{ flex: 1, minHeight: 0 }}>
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            paddingHorizontal: 10,
            paddingTop: 8,
            paddingBottom: 6,
            gap: 6,
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <Text
              style={{
                color: theme.colors.foregroundMuted,
                fontSize: 11,
                fontWeight: "600",
                letterSpacing: 0.4,
              }}
            >
              TERMINALS
            </Text>
            {adhocCount > 0 ? (
              <Text style={{ color: theme.colors.foregroundMuted, fontSize: 11 }}>
                {String(adhocCount)}
              </Text>
            ) : null}
          </View>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 4 }}>
            <SmallActionBtn
              theme={theme}
              kind="agent"
              busy={spawning === "agent"}
              onPress={() => void spawnAgent()}
            />
            <SmallActionBtn
              theme={theme}
              kind="terminal"
              busy={spawning === "terminal"}
              onPress={() => void spawnTerminal()}
            />
          </View>
        </View>
        <ScrollView
          style={{ flex: 1 }}
          contentContainerStyle={{ paddingHorizontal: 6, paddingBottom: 8, gap: 2 }}
        >
          {adhocCount === 0 ? (
            <Text
              style={{
                color: theme.colors.foregroundMuted,
                fontSize: 12,
                paddingHorizontal: 10,
                paddingVertical: 6,
              }}
            >
              No agents or terminals
            </Text>
          ) : (
            <>
              {agentNodes.map(({ ref, depth, last }) => (
                <AgentRow
                  key={ref.key}
                  agentRef={ref}
                  depth={depth}
                  last={last}
                  ompTitle={ompTitles[ref.id]}
                  theme={theme}
                  active={activeBoardTab === null && active.agent?.key === ref.key}
                  onPress={() => activateEntry({ kind: "agent", key: `agent:${ref.key}`, ref })}
                  onHover={() => prefetchNavigation.prefetch?.(ref)}
                />
              ))}
              {terminalRefs.map((ref) => (
                <TerminalRow
                  key={ref.key}
                  terminalRef={ref}
                  theme={theme}
                  active={
                    activeBoardTab === null &&
                    active.agent === null &&
                    activeTerminalKey === ref.key
                  }
                  onPress={() =>
                    activateEntry({ kind: "terminal", key: `terminal:${ref.key}`, ref })
                  }
                  onHover={() => prefetchNavigation.prefetch?.(ref)}
                />
              ))}
            </>
          )}
        </ScrollView>
      </View>
    </View>
  );
}
