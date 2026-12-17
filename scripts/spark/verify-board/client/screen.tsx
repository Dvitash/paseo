/* oxlint-disable complexity, no-nested-ternary, promise/always-return, react-perf/jsx-no-new-array-as-prop, react-perf/jsx-no-new-function-as-prop, react-perf/jsx-no-new-object-as-prop */
import {
  PluginWorkspaceUnavailableError,
  usePaseo,
  useRpc,
  type PluginScreenProps,
} from "@getpaseo/plugin/client";
import { AgentChat, copyText, ScrollView, useToast } from "@getpaseo/plugin/client/ui";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { ActivityIndicator, Pressable, View } from "react-native";
import type { Action, Board as BoardData, BoardsEvent, Copy } from "../shared/board";
import { boardAct, gameIcons, notesRead, type ActOp } from "../shared/rpc";
import { boardSnapshotKey, useBoardFeed } from "./board-feed";
import { AskRow, HubCard, SliceCard, SpawnCard, WorkingCard } from "./card";
import { ChatModal, CommandModal, NewSliceModal, NotesPanel, PromptModal } from "./dialogs";
import { RemoteImage, ZoomModal } from "./media";
import { reloadRetry, reloading } from "./reload";
import { noteClock } from "./trace";
import {
  attentionCount,
  boardName,
  doing,
  gameDir,
  gameState,
  HIDDEN_ACTIONS,
  hubPane,
  inPlay,
  initials,
  isAgent,
  needsGroups,
  NEEDS,
  openAsks,
  PROJECTS,
  SECTION_TITLES,
  sections,
  waitsOn,
} from "./model";
import {
  Board,
  Btn,
  Card,
  Dot,
  Row,
  runtime,
  SectionTitle,
  T,
  useBoard,
  type BoardCtx,
  type ChatTarget,
  type PromptSpec,
  type ZoomItem,
} from "./ui";
import { setActiveBoardTab, subscribeBoardTabRequest } from "./sidebar-nav";

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function GameIcon({ b, size }: { b: BoardData; size: number }) {
  const { theme } = useBoard();
  if (b.icon)
    return (
      <RemoteImage path={b.icon} style={{ width: size, height: size, borderRadius: size / 5 }} />
    );
  return (
    <View
      style={{
        width: size,
        height: size,
        borderRadius: size / 5,
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: theme.colors.surface2,
      }}
    >
      <T muted weight="600" size={Math.max(9, size * 0.4)}>
        {initials(boardName(b))}
      </T>
    </View>
  );
}

function Tab({
  label,
  active,
  onPress,
  children,
}: {
  label: string;
  active: boolean;
  onPress(): void;
  children?: ReactNode;
}) {
  const { theme } = useBoard();
  return (
    <Pressable
      accessibilityRole="tab"
      accessibilityLabel={label}
      onPress={onPress}
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 6,
        paddingHorizontal: 11,
        paddingVertical: 7,
        borderRadius: 8,
        backgroundColor: active ? theme.colors.surface2 : theme.colors.surface0,
      }}
    >
      {children}
      <T weight={active ? "600" : "400"} muted={!active}>
        {label}
      </T>
    </Pressable>
  );
}

function NeedsView({ boards, openGame }: { boards: BoardData[]; openGame(repo: string): void }) {
  const groups = needsGroups(boards);
  const working = boards.filter((b) => gameState(b) === "working" && attentionCount(b) === 0);
  return (
    <View style={{ gap: 10 }}>
      <SectionTitle
        title="Needs you"
        count={groups.reduce((n, g) => n + attentionCount(g.board), 0)}
      />
      {groups.length ? null : <T muted>Nothing needs you.</T>}
      {groups.map(({ board: b, slices }) => (
        <View key={b.repo} style={{ gap: 8 }}>
          <Pressable onPress={() => openGame(b.repo)}>
            <Row>
              <GameIcon b={b} size={22} />
              <T weight="600" size={15} style={{ flex: 1 }}>
                {boardName(b)}
              </T>
              <T muted size={12} lines={1}>
                {waitsOn(b)}
              </T>
            </Row>
          </Pressable>
          {b.hub.live?.ask ? (
            <AskRow title="Orchestrator" ask={b.hub.live.ask} onAnswer={() => openGame(b.repo)} />
          ) : null}
          {b.spawns
            .filter((sp) => sp.live?.ask)
            .map((sp) => (
              <SpawnCard key={sp.id} b={b} sp={sp} />
            ))}
          {slices.map((sl) => (
            <SliceCard key={sl.id} b={b} sl={sl} />
          ))}
        </View>
      ))}
      {working.length ? <SectionTitle title="Working" count={working.length} /> : null}
      {working.map((b) => (
        <Pressable key={b.repo} onPress={() => openGame(b.repo)}>
          <Row>
            <Dot state="working" />
            <T weight="500">{boardName(b)}</T>
            <T muted size={12} lines={1} style={{ flex: 1 }}>
              {doing(b)}
            </T>
          </Row>
        </Pressable>
      ))}
      {!groups.length && !working.length ? <T muted>No agent is working in any project.</T> : null}
    </View>
  );
}

function ProjectTile({
  b,
  width,
  openGame,
}: {
  b: BoardData;
  width: number;
  openGame(repo: string): void;
}) {
  const { theme } = useBoard();
  const icon = Math.min(96, Math.round(width - 24));
  return (
    <Pressable
      onPress={() => openGame(b.repo)}
      style={{
        width,
        alignItems: "center",
        gap: 8,
        paddingVertical: 14,
        paddingHorizontal: 10,
        borderRadius: 12,
        borderWidth: 1,
        borderColor: theme.colors.border,
        backgroundColor: theme.colors.surface1,
      }}
    >
      <GameIcon b={b} size={icon} />
      <Row gap={6} style={{ maxWidth: "100%" }}>
        <Dot state={gameState(b)} />
        <T weight="600" lines={1} style={{ flexShrink: 1 }}>
          {boardName(b)}
        </T>
      </Row>
      <T muted size={11} lines={1}>
        {waitsOn(b) || `${b.approved_total ?? 0} approved`}
      </T>
    </Pressable>
  );
}

// Tiles fill the row: as many as fit at about TILE_MIN wide, stretched to the full width.
const TILE_MIN = 150;
const TILE_GAP = 10;

function ProjectsView({ boards, openGame }: { boards: BoardData[]; openGame(repo: string): void }) {
  const { toast } = useBoard();
  const refreshIcons = useRpc(gameIcons);
  const [refreshing, setRefreshing] = useState(false);
  const [width, setWidth] = useState(0);
  const columns = Math.max(2, Math.floor((width + TILE_GAP) / (TILE_MIN + TILE_GAP)));
  const tile = width ? Math.floor((width - TILE_GAP * (columns - 1)) / columns) : 0;
  return (
    <View style={{ gap: 12 }} onLayout={(e) => setWidth(e.nativeEvent.layout.width)}>
      <Row>
        <SectionTitle title="All" count={boards.length} />
        <View style={{ flex: 1 }} />
        <Btn
          small
          label="Refresh icons"
          busy={refreshing}
          onPress={() => {
            setRefreshing(true);
            refreshIcons({})
              .catch((error: unknown) =>
                toast.error(`verify game-icons failed: ${errorText(error)}`),
              )
              .finally(() => setRefreshing(false));
          }}
        />
      </Row>
      {tile ? (
        <View style={{ flexDirection: "row", flexWrap: "wrap", gap: TILE_GAP }}>
          {boards.map((b) => (
            <ProjectTile key={b.repo} b={b} width={tile} openGame={openGame} />
          ))}
        </View>
      ) : null}
    </View>
  );
}

function ActionsRow({ b }: { b: BoardData }) {
  const { act, busy, openPrompt, theme } = useBoard();
  const [editing, setEditing] = useState(false);
  const actions = b.actions.filter((a) => !HIDDEN_ACTIONS[a.id]);
  const run = (a: Action) => {
    const go = (choice: string | null) => void act(b.repo, { op: "action-run", id: a.id, choice });
    if (a.choices.length)
      openPrompt({
        title: a.label,
        hint: a.command,
        choices: a.choices,
        onSubmit: ({ choice }) => choice && go(choice),
      });
    else if (a.confirm)
      openPrompt({
        title: `${a.label}?`,
        hint: typeof a.confirm === "string" ? a.confirm : a.command,
        submit: "Run",
        onSubmit: () => go(null),
      });
    else go(null);
  };
  const edit = (a: Action | null) =>
    openPrompt({
      title: a ? `Edit quick action · ${a.label}` : `New quick action · ${boardName(b)}`,
      fields: [
        { key: "label", label: "Label", value: a?.label ?? "", placeholder: "Deploy to dev" },
        { key: "icon", label: "Icon (optional)", value: a?.icon ?? "", placeholder: "🚀" },
        {
          key: "command",
          label: "Shell command",
          value: a?.command ?? "",
          placeholder: "scripts/deploy-dev.sh",
          rows: 5,
        },
      ],
      hint: `Runs in ${a?.cwd ?? "the game's main checkout"}.`,
      submit: "Save",
      onSubmit: ({ values }) => {
        const label = (values.label ?? "").trim();
        const command = (values.command ?? "").trim();
        if (!label || !command) return;
        void act(b.repo, {
          op: "action-add",
          label,
          icon: (values.icon ?? "").trim(),
          command,
          old: a ? { id: a.id, cwd: a.cwd, perSlice: a.per_slice, choices: a.choices } : null,
        });
      },
    });
  const remove = (a: Action) =>
    openPrompt({
      title: `Remove ${a.label}?`,
      hint: "It leaves this game's board, with its last run.",
      submit: "Remove",
      onSubmit: () => void act(b.repo, { op: "action-rm", id: a.id }),
    });
  return (
    <Row wrap>
      {actions.map((a) => (
        <Row key={a.id} gap={4}>
          <Btn
            small
            danger={a.run?.status === "failed"}
            busy={a.run?.status === "running" || busy.has(`${b.repo}:action-run:${a.id}`)}
            label={`${a.icon ? `${a.icon} ` : ""}${a.label}`}
            onPress={() => run(a)}
            onLongPress={() => edit(a)}
          />
          {editing && !a.builtin ? (
            <>
              <Btn small label="✎" onPress={() => edit(a)} />
              <Btn small danger label="✕" onPress={() => remove(a)} />
            </>
          ) : null}
        </Row>
      ))}
      <Btn small label="Add action…" onPress={() => edit(null)} />
      {actions.length ? (
        <Btn
          small
          on={editing}
          label={editing ? "Done" : "Edit"}
          onPress={() => setEditing(!editing)}
        />
      ) : null}
      {actions.some((a) => a.run?.status === "failed") ? (
        <T size={11} color={theme.colors.statusDanger}>
          a run failed
        </T>
      ) : null}
    </Row>
  );
}

function CopiesRow({ b }: { b: BoardData }) {
  const { act, openPrompt, toast } = useBoard();
  const [editing, setEditing] = useState(false);
  const edit = (c: Copy | null) =>
    openPrompt({
      title: c ? `Edit quick copy · ${c.label}` : `New quick copy · ${boardName(b)}`,
      fields: [
        { key: "label", label: "Label", value: c?.label ?? "", placeholder: "Placefiles" },
        {
          key: "text",
          label: "Text to copy",
          value: c?.text ?? "",
          placeholder: "Text the button copies",
          rows: 3,
        },
      ],
      hint: c ? "Empty text removes it." : undefined,
      submit: "Save",
      onSubmit: ({ values }) => {
        const text = values.text ?? "";
        if (!text.trim()) {
          if (c) void act(b.repo, { op: "copy-rm", id: c.id });
          return;
        }
        void act(b.repo, {
          op: "copy-add",
          label: (values.label ?? "").trim() || text.trim().slice(0, 24),
          text,
          id: c?.id ?? null,
        });
      },
    });
  return (
    <Row wrap>
      {b.copies.map((c) => (
        <Row key={c.id} gap={4}>
          <Btn
            small
            label={`⧉ ${c.label}`}
            onLongPress={() => edit(c)}
            onPress={() =>
              void copyText(c.text).then(
                () => toast.show(`Copied ${c.label}`),
                (error: unknown) => toast.error(errorText(error)),
              )
            }
          />
          {editing ? (
            <>
              <Btn small label="✎" onPress={() => edit(c)} />
              <Btn
                small
                danger
                label="✕"
                onPress={() =>
                  openPrompt({
                    title: `Remove the quick copy ${c.label}?`,
                    hint: c.text.slice(0, 200),
                    submit: "Remove",
                    onSubmit: () => void act(b.repo, { op: "copy-rm", id: c.id }),
                  })
                }
              />
            </>
          ) : null}
        </Row>
      ))}
      <Btn small label="Add quick copy…" onPress={() => edit(null)} />
      {b.copies.length ? (
        <Btn
          small
          on={editing}
          label={editing ? "Done" : "Edit"}
          onPress={() => setEditing(!editing)}
        />
      ) : null}
    </Row>
  );
}

function GameView({ b }: { b: BoardData }) {
  const { act, busy } = useBoard();
  const readNotes = useRpc(notesRead);
  const notes = useQuery({
    queryKey: ["verify-board", "notes", b.repo],
    queryFn: () => readNotes({ repo: b.repo }),
    ...reloadRetry(3),
  });
  const [showNotes, setShowNotes] = useState(false);
  const [showUnreleased, setShowUnreleased] = useState(false);
  const [showMerged, setShowMerged] = useState(false);
  const [newSlice, setNewSlice] = useState(false);
  const asks = notes.data ? openAsks(notes.data.text) : 0;
  const groups = sections(b);
  const unreleased = b.unreleased?.count ?? 0;
  const nothingOpen = !b.spawns.length && groups.every((g) => g.id === "merged");
  return (
    <View style={{ gap: 10 }}>
      <Row>
        <GameIcon b={b} size={28} />
        <T weight="700" size={17} style={{ flex: 1 }}>
          {boardName(b)}
        </T>
        <Dot state={gameState(b)} />
      </Row>
      <Row wrap>
        <Btn primary label="+ New slice" onPress={() => setNewSlice(true)} />
        <Btn
          on={showNotes}
          label={asks ? `Notes · ${asks} asks` : "Notes"}
          onPress={() => setShowNotes(!showNotes)}
        />
        {unreleased ? (
          <Btn
            on={showUnreleased}
            label={`${unreleased} unreleased`}
            onPress={() => setShowUnreleased(!showUnreleased)}
          />
        ) : null}
      </Row>
      {showNotes ? <NotesPanel b={b} /> : null}
      {showUnreleased && b.unreleased ? (
        <Card>
          <Row>
            <T weight="600" style={{ flex: 1 }}>{`${unreleased} unreleased`}</T>
            <Btn
              small
              label="Refresh"
              busy={busy.has(`${b.repo}:unreleased`)}
              onPress={() => void act(b.repo, { op: "unreleased" })}
            />
          </Row>
          {b.unreleased.note ? (
            <T muted size={12}>
              {b.unreleased.note}
            </T>
          ) : null}
          {b.unreleased.error ? (
            <T muted size={12}>
              {b.unreleased.error}
            </T>
          ) : null}
          {b.unreleased.commits.map((c, i) => (
            <T
              key={c.sha ?? i}
              size={12}
            >{`${c.pr ? `#${c.pr} ` : ""}${c.title ?? c.sha ?? ""}${c.author ? ` · ${c.author}` : ""}`}</T>
          ))}
        </Card>
      ) : null}
      <ActionsRow b={b} />
      <CopiesRow b={b} />
      <HubCard b={b} />
      {b.spawns.length ? (
        <SectionTitle title="Working, no slice yet" count={b.spawns.length} />
      ) : null}
      {b.spawns.map((sp) => (
        <SpawnCard key={sp.id} b={b} sp={sp} />
      ))}
      {nothingOpen ? (
        <T muted>Nothing open in this game. Start a new slice, or ask the orchestrator.</T>
      ) : null}
      {groups.map((g) =>
        g.id === "merged" ? (
          <View key={g.id} style={{ gap: 8 }}>
            <Pressable onPress={() => setShowMerged(!showMerged)}>
              <SectionTitle title={`${showMerged ? "▾" : "▸"} Merged · ${b.merged_total}`} />
            </Pressable>
            {showMerged ? g.slices.map((sl) => <SliceCard key={sl.id} b={b} sl={sl} />) : null}
          </View>
        ) : (
          <View key={g.id} style={{ gap: 8 }}>
            <SectionTitle title={SECTION_TITLES[g.id]} count={g.slices.length} />
            {g.slices.map((sl) =>
              g.id === "working" || g.id === "attention" ? (
                <WorkingCard key={sl.id} b={b} sl={sl} />
              ) : (
                <SliceCard key={sl.id} b={b} sl={sl} />
              ),
            )}
          </View>
        ),
      )}
      {newSlice ? <NewSliceModal b={b} onClose={() => setNewSlice(false)} /> : null}
    </View>
  );
}

export function BoardScreen({ theme, layout, params, navigation }: PluginScreenProps) {
  const toast = useToast();
  const paseo = usePaseo();
  const runAct = useRpc(boardAct);
  const [tab, setTab] = useState(params.tab || NEEDS);
  useEffect(() => {
    if (params.tab) setTab(params.tab);
  }, [params.tab]);
  useEffect(() => subscribeBoardTabRequest((next) => setTab(next)), []);
  useEffect(() => {
    setActiveBoardTab(tab);
  }, [tab]);
  useEffect(() => () => setActiveBoardTab(null), []);
  const queries = useQueryClient();
  const [data, setData] = useState<BoardsEvent | null>(
    () => queries.getQueryData<BoardsEvent>(boardSnapshotKey) ?? null,
  );
  const [busy, setBusy] = useState<ReadonlySet<string>>(new Set());
  const [chat, setChat] = useState<ChatTarget | null>(null);
  // Side-orchestrator override scoped to one repo (main orchestrator always docks for the open project).
  const [dockedOverride, setDockedOverride] = useState<{
    repo: string;
    agentId: string;
    name: string;
  } | null>(null);
  // Optimistic hub agent id per repo immediately after hub-start/hub-restart before boardWatch ticks.
  const [startedHubs, setStartedHubs] = useState<Record<string, string>>({});
  const [hubErrors, setHubErrors] = useState<Record<string, string>>({});
  const startingHubs = useRef<Set<string>>(new Set());
  const [zoom, setZoom] = useState<{ items: ZoomItem[]; index: number } | null>(null);
  const [prompt, setPrompt] = useState<PromptSpec | null>(null);
  const [command, setCommand] = useState<{ command: string; reason: string } | null>(null);
  const focus = tab === NEEDS || tab === PROJECTS ? null : tab;
  const watch = useBoardFeed(focus, (event) => {
    noteClock(event);
    setData(event);
  });

  const ctx = useMemo<BoardCtx>(() => {
    const act: BoardCtx["act"] = async (repo, action: ActOp, success) => {
      const key = `${repo}:${action.op}${"id" in action ? `:${action.id}` : ""}`;
      setBusy((old) => new Set(old).add(key));
      try {
        const result = await runAct({ repo, action });
        if (
          (action.op === "hub-start" || action.op === "hub-restart") &&
          isAgent(result?.pane ?? null)
        ) {
          const pane = result.pane as string;
          setStartedHubs((old) => ({ ...old, [repo]: pane }));
          setHubErrors((old) => {
            if (!(repo in old)) return old;
            const next = { ...old };
            delete next[repo];
            return next;
          });
        }
        if (success) toast.show(success, { variant: "success" });
        return result;
      } catch (error) {
        toast.error(`verify ${action.op} failed: ${errorText(error)}`);
        return null;
      } finally {
        setBusy((old) => {
          const next = new Set(old);
          next.delete(key);
          return next;
        });
      }
    };
    // A Paseo agent's own tab; without client navigation (an old app), its id to open by hand.
    const openAgent = (agentId: string) => {
      if (navigation) navigation.openAgent({ agentId });
      else
        setCommand({
          command: `paseo attach ${agentId}`,
          reason: "This Paseo client cannot open an agent here. Its chat:",
        });
    };
    // Docked beside the board under the card's game tab, where the dock lives.
    const openChat = (target: ChatTarget) => {
      if (!isAgent(target.pane)) setChat(target);
      else if (!layout.compact && typeof AgentChat === "function") {
        setDockedOverride({ repo: target.repo, agentId: target.pane, name: target.name });
        setTab(target.repo);
      } else openAgent(target.pane);
    };
    // agent has no terminal, so its chat opens.
    const openTerminal = async (dir: string | null, pane: string | null, label: string) => {
      if (isAgent(pane)) {
        openAgent(pane);
        return;
      }
      if (!pane) {
        toast.show("No terminal: its agent is not running.", { variant: "warning" });
        return;
      }
      const cmd = `hc attach ${pane}`;
      if (!dir || !navigation) {
        setCommand({
          command: cmd,
          reason:
            "This Paseo client cannot open a workspace terminal here. Run this in any Spark terminal (ctrl+\\ detaches):",
        });
        return;
      }
      try {
        const ws = await paseo.workspaces.open(dir);
        const name = `${label} (${pane})`;
        const existing = (await ws.terminals.list()).entries.find((t) => t.name === name);
        const terminalId =
          existing?.id ??
          (await ws.terminals.create({ name, command: "hc", args: ["attach", pane] })).id;
        navigation.openWorkspace({ workspaceId: ws.id });
        for (let tries = 0; tries < 20; tries += 1) {
          try {
            runtime.client
              ?.workspaceLayout(ws.id)
              .open({ panelId: "paseo/terminal", params: { terminalId } });
            return;
          } catch (error) {
            if (!(error instanceof PluginWorkspaceUnavailableError)) throw error;
            await new Promise((resolve) => setTimeout(resolve, 250));
          }
        }
      } catch (error) {
        setCommand({
          command: cmd,
          reason: `Paseo could not open the terminal (${errorText(error)}). Run this in any Spark terminal (ctrl+\\ detaches):`,
        });
      }
    };
    return {
      theme,
      compact: layout.compact,
      navigation,
      toast,
      act,
      busy,
      openTerminal: (dir, pane, label) => void openTerminal(dir, pane, label),
      openChat,
      openZoom: (items, index) => setZoom({ items, index }),
      openPrompt: setPrompt,
    };
  }, [theme, layout.compact, navigation, toast, runAct, busy, paseo]);

  const boards = data?.boards ?? [];
  const current = boards.find((b) => b.repo === tab) ?? null;
  const currentRepo = current?.repo ?? null;
  const currentLiveHub = current ? hubPane(current) : null;
  const currentMainAgent = isAgent(currentLiveHub)
    ? currentLiveHub
    : currentRepo
      ? (startedHubs[currentRepo] ?? null)
      : null;
  const canDock = !layout.compact && typeof AgentChat === "function";

  // Clear the optimistic hub id once boardWatch catches up with the live pane.
  useEffect(() => {
    if (!currentRepo || !isAgent(currentLiveHub)) return;
    setStartedHubs((old) => {
      if (old[currentRepo] !== currentLiveHub) return old;
      const next = { ...old };
      delete next[currentRepo];
      return next;
    });
  }, [currentRepo, currentLiveHub]);

  const ensureHub = useCallback(
    (repo: string) => {
      if (startingHubs.current.has(repo)) return;
      startingHubs.current.add(repo);
      setHubErrors((old) => {
        if (!(repo in old)) return old;
        const next = { ...old };
        delete next[repo];
        return next;
      });
      const key = `${repo}:hub-start`;
      setBusy((old) => new Set(old).add(key));
      void runAct({ repo, action: { op: "hub-start" } })
        .then((result) => {
          if (isAgent(result?.pane ?? null)) {
            setStartedHubs((old) => ({ ...old, [repo]: result.pane as string }));
          }
        })
        .catch((error: unknown) => {
          // Mid-reload the plugin is not there yet: try again rather than show an error.
          if (reloading(error)) setTimeout(() => ensureHub(repo), 2000);
          else setHubErrors((old) => ({ ...old, [repo]: errorText(error) }));
        })
        .finally(() => {
          startingHubs.current.delete(repo);
          setBusy((old) => {
            const next = new Set(old);
            next.delete(key);
            return next;
          });
        });
    },
    [runAct],
  );

  // Auto-start the project's orchestrator once, when the user opens its tab. Not again when it
  // stops while the tab stays open: hub-tend closes idle orchestrators, and restarting them from
  // every client that has the tab open (hidden ones included) kept them, and their project, alive.
  const autoStarted = useRef<string | null>(null);
  useEffect(() => {
    if (!canDock || !currentRepo || autoStarted.current === currentRepo) return;
    autoStarted.current = currentRepo;
    if (currentLiveHub || currentMainAgent || hubErrors[currentRepo]) return;
    ensureHub(currentRepo);
  }, [canDock, currentRepo, currentLiveHub, currentMainAgent, hubErrors, ensureHub]);

  const activeOverride =
    currentRepo && dockedOverride?.repo === currentRepo ? dockedOverride : null;
  const dockedAgentId = activeOverride?.agentId ?? currentMainAgent;
  const dockedName =
    activeOverride?.name ?? (current ? `${boardName(current)} · orchestrator` : "");
  const dockedIsSide = Boolean(activeOverride && activeOverride.agentId !== currentMainAgent);
  const dockedError = currentRepo ? (hubErrors[currentRepo] ?? null) : null;

  const games = boards.filter((b) => inPlay(b) || b.repo === tab);
  const needCount = boards.reduce((n, b) => n + attentionCount(b), 0);
  const pad = layout.compact ? 12 : 20;
  return (
    <Board.Provider value={ctx}>
      <View style={{ flex: 1, flexDirection: "row", backgroundColor: theme.colors.surface0 }}>
        <View style={{ flex: 1 }}>
          <View
            style={{ borderBottomWidth: 1, borderColor: theme.colors.border, paddingVertical: 8 }}
          >
            <ScrollView
              horizontal
              showsHorizontalScrollIndicator={false}
              contentContainerStyle={{ gap: 4, paddingHorizontal: pad }}
            >
              <Tab
                label={needCount ? `Needs you · ${needCount}` : "Needs you"}
                active={tab === NEEDS}
                onPress={() => setTab(NEEDS)}
              />
              {games.map((b) => (
                <Tab
                  key={b.repo}
                  label={boardName(b)}
                  active={tab === b.repo}
                  onPress={() => setTab(b.repo)}
                >
                  <Dot state={gameState(b)} />
                </Tab>
              ))}
              <Tab label="Projects" active={tab === PROJECTS} onPress={() => setTab(PROJECTS)} />
            </ScrollView>
          </View>
          <ScrollView
            style={{ flex: 1 }}
            contentContainerStyle={{ padding: pad, gap: 10, paddingBottom: 60 }}
          >
            {watch.status === "error" ? (
              <T color={theme.colors.statusDanger}>{`Board feed failed: ${watch.error.message}`}</T>
            ) : null}
            {!data ? <ActivityIndicator color={theme.colors.foregroundMuted} /> : null}
            {data && tab === NEEDS ? <NeedsView boards={boards} openGame={setTab} /> : null}
            {data && tab === PROJECTS ? <ProjectsView boards={boards} openGame={setTab} /> : null}
            {data && current ? <GameView key={current.repo} b={current} /> : null}
            {data && !current && tab !== NEEDS && tab !== PROJECTS ? (
              <T muted>{`No board named ${tab}.`}</T>
            ) : null}
          </ScrollView>
        </View>
        {current && canDock ? (
          <View style={{ width: "42%", borderLeftWidth: 1, borderColor: theme.colors.border }}>
            <Row
              style={{
                paddingHorizontal: 12,
                paddingVertical: 8,
                borderBottomWidth: 1,
                borderColor: theme.colors.border,
              }}
            >
              {dockedIsSide ? (
                <Btn small label="← Orchestrator" onPress={() => setDockedOverride(null)} />
              ) : null}
              <T weight="600" lines={1} style={{ flex: 1 }}>
                {dockedName}
              </T>
              {dockedAgentId ? (
                <Btn
                  small
                  label="Open tab"
                  onPress={() => navigation?.openAgent({ agentId: dockedAgentId })}
                />
              ) : null}
            </Row>
            {dockedAgentId ? (
              <AgentChat key={dockedAgentId} agentId={dockedAgentId} />
            ) : currentLiveHub && !isAgent(currentLiveHub) ? (
              <View
                style={{
                  flex: 1,
                  alignItems: "center",
                  justifyContent: "center",
                  padding: 20,
                  gap: 10,
                }}
              >
                <T muted>Orchestrator is running in a legacy terminal.</T>
                <Row>
                  <Btn
                    small
                    label="Terminal"
                    onPress={() => ctx.openTerminal(gameDir(current), currentLiveHub, dockedName)}
                  />
                  <Btn
                    small
                    primary
                    label="Move to Paseo chat"
                    busy={busy.has(`${current.repo}:hub-restart`)}
                    onPress={() =>
                      void ctx.act(current.repo, { op: "hub-restart" }, "Orchestrator restarted")
                    }
                  />
                </Row>
              </View>
            ) : dockedError ? (
              <View
                style={{
                  flex: 1,
                  alignItems: "center",
                  justifyContent: "center",
                  padding: 20,
                  gap: 10,
                }}
              >
                <T
                  color={theme.colors.statusDanger}
                >{`Could not start orchestrator: ${dockedError}`}</T>
                <Btn small primary label="Retry" onPress={() => ensureHub(current.repo)} />
              </View>
            ) : busy.has(`${current.repo}:hub-start`) ? (
              <View
                style={{
                  flex: 1,
                  alignItems: "center",
                  justifyContent: "center",
                  padding: 20,
                  gap: 10,
                }}
              >
                <ActivityIndicator color={theme.colors.foregroundMuted} />
                <T muted>Starting orchestrator…</T>
              </View>
            ) : (
              <View
                style={{
                  flex: 1,
                  alignItems: "center",
                  justifyContent: "center",
                  padding: 20,
                  gap: 10,
                }}
              >
                <T muted>Orchestrator stopped while idle.</T>
                <Btn small primary label="Start" onPress={() => ensureHub(current.repo)} />
              </View>
            )}
          </View>
        ) : null}
        {chat ? <ChatModal target={chat} onClose={() => setChat(null)} /> : null}
        {zoom ? (
          <ZoomModal items={zoom.items} index={zoom.index} onClose={() => setZoom(null)} />
        ) : null}
        {prompt ? <PromptModal spec={prompt} onClose={() => setPrompt(null)} /> : null}
        {command ? (
          <CommandModal
            command={command.command}
            reason={command.reason}
            onClose={() => setCommand(null)}
          />
        ) : null}
      </View>
    </Board.Provider>
  );
}
