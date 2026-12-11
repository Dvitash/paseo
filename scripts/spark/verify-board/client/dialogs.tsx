/* oxlint-disable no-nested-ternary, react-perf/jsx-no-new-function-as-prop, react-perf/jsx-no-new-object-as-prop, react/no-array-index-key */
import { useRpc } from "@getpaseo/plugin/client";
import { copyText, Markdown, ScrollView, TextInput } from "@getpaseo/plugin/client/ui";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { View } from "react-native";
import type { Board } from "../shared/board";
import { diffMeta, diffPatch, notesRead, notesWrite } from "../shared/rpc";
import { boardName, MODELS, oneLine, THINKING } from "./model";
import { reloadRetry } from "./reload";
import { BoardModal, Btn, Row, T, useBoard, type ChatTarget, type PromptSpec } from "./ui";
import { pastedFileLines, PastedFiles, usePastedFiles } from "./paste";

function Field({
  label,
  value,
  onChange,
  placeholder,
  rows = 1,
}: {
  label: string;
  value: string;
  onChange(v: string): void;
  placeholder?: string;
  rows?: number;
}) {
  const { theme } = useBoard();
  return (
    <View style={{ gap: 4 }}>
      <T muted size={12}>
        {label}
      </T>
      <TextInput
        value={value}
        onChangeText={onChange}
        placeholder={placeholder}
        placeholderTextColor={theme.colors.foregroundMuted}
        multiline={rows > 1}
        style={{
          minHeight: rows > 1 ? rows * 20 + 16 : undefined,
          padding: 8,
          borderRadius: 7,
          borderWidth: 1,
          borderColor: theme.colors.border,
          backgroundColor: theme.colors.surface0,
          color: theme.colors.foreground,
          textAlignVertical: rows > 1 ? "top" : "center",
        }}
      />
    </View>
  );
}

// A small form (fields), or a pick of one choice, as the herdr board's prompt overlay.
export function PromptModal({ spec, onClose }: { spec: PromptSpec; onClose(): void }) {
  const [values, setValues] = useState<Record<string, string>>(
    Object.fromEntries((spec.fields ?? []).map((f) => [f.key, f.value ?? ""])),
  );
  const submit = (choice: string | null) => {
    onClose();
    spec.onSubmit({ values, choice });
  };
  return (
    <BoardModal title={spec.title} onClose={onClose}>
      {(spec.fields ?? []).map((f) => (
        <Field
          key={f.key}
          label={f.label}
          value={values[f.key] ?? ""}
          placeholder={f.placeholder}
          rows={f.rows}
          onChange={(v) => setValues({ ...values, [f.key]: v })}
        />
      ))}
      {spec.choices?.length ? (
        <Row wrap>
          {spec.choices.map((c) => (
            <Btn key={c} label={c} onPress={() => submit(c)} />
          ))}
        </Row>
      ) : null}
      {spec.hint ? (
        <T muted size={12}>
          {spec.hint}
        </T>
      ) : null}
      <Row>
        <Btn label="Cancel" onPress={onClose} />
        {spec.choices?.length ? null : (
          <Btn primary label={spec.submit ?? "OK"} onPress={() => submit(null)} />
        )}
      </Row>
    </BoardModal>
  );
}

// Talk to a Herdr terminal (`hc send`); to a ready card it is also its feedback. Pasted files
// go as their Spark paths, which omp reads.
export function ChatModal({ target, onClose }: { target: ChatTarget; onClose(): void }) {
  const { act, busy } = useBoard();
  const [text, setText] = useState("");
  const pasted = usePastedFiles();
  const message = [text.trim(), ...pastedFileLines(pasted.files)].filter(Boolean).join("\n\n");
  const send = async () => {
    if (!target.pane || !message || pasted.saving) return;
    const sent = await act(
      target.repo,
      { op: "chat", pane: target.pane, text: message, readyId: target.readyId },
      "Sent",
    );
    if (sent) onClose();
  };
  return (
    <BoardModal title={`Chat · ${target.name}`} onClose={onClose}>
      {target.said ? <T muted size={12}>{`Last said: ${oneLine(target.said, 600)}`}</T> : null}
      {target.pane ? null : <T muted>Its omp is not running. Nothing to send to yet.</T>}
      {target.readyId ? (
        <T muted size={12}>
          A message to a ready card sends it back to In progress.
        </T>
      ) : null}
      <Field label="Message" value={text} onChange={setText} placeholder="Message…" rows={4} />
      <PastedFiles {...pasted} />
      <Row>
        <Btn label="Cancel" onPress={onClose} />
        <Btn
          primary
          label="Send"
          disabled={!target.pane || !message || pasted.saving}
          busy={busy.has(`${target.repo}:chat`)}
          onPress={() => void send()}
        />
      </Row>
    </BoardModal>
  );
}

// The exact command, when a Paseo terminal could not be opened on this client.
export function CommandModal({
  command,
  reason,
  onClose,
}: {
  command: string;
  reason: string;
  onClose(): void;
}) {
  const { toast } = useBoard();
  return (
    <BoardModal title="Open the terminal" onClose={onClose}>
      <T muted>{reason}</T>
      <T weight="600">{command}</T>
      <Row>
        <Btn
          primary
          label="Copy"
          onPress={() => void copyText(command).then(() => toast.show("Copied"))}
        />
        <Btn label="Close" onPress={onClose} />
      </Row>
    </BoardModal>
  );
}

export function DiffModal({
  repo,
  id,
  title,
  onClose,
}: {
  repo: string;
  id: string;
  title: string;
  onClose(): void;
}) {
  const { theme } = useBoard();
  const readMeta = useRpc(diffMeta);
  const readPatch = useRpc(diffPatch);
  const meta = useQuery({
    queryKey: ["verify-board", "diff", repo, id],
    queryFn: () => readMeta({ repo, id }),
    ...reloadRetry(3),
  });
  const [file, setFile] = useState<string | null>(null);
  const shown = file ?? meta.data?.files[0]?.path ?? null;
  const patch = useQuery({
    queryKey: ["verify-board", "patch", repo, id, shown],
    queryFn: () => readPatch({ repo, id, path: shown ?? "" }),
    enabled: shown !== null,
    ...reloadRetry(3),
  });
  const lineColor = (line: string) =>
    line.startsWith("+") && !line.startsWith("+++")
      ? theme.colors.statusSuccess
      : line.startsWith("-") && !line.startsWith("---")
        ? theme.colors.statusDanger
        : line.startsWith("@@")
          ? theme.colors.accent
          : theme.colors.foregroundMuted;
  return (
    <BoardModal title={`Diff · ${title}`} onClose={onClose}>
      {meta.isError ? <T>{String(meta.error)}</T> : null}
      {meta.data ? (
        <T muted size={12}>
          {meta.data.range}
        </T>
      ) : null}
      <View style={{ gap: 2 }}>
        {(meta.data?.files ?? []).map((f) => (
          <Row key={f.path}>
            <Btn
              small
              on={f.path === shown}
              label={f.path.split("/").pop() ?? f.path}
              onPress={() => setFile(f.path)}
            />
            <T
              muted
              size={11}
              lines={1}
              style={{ flex: 1 }}
            >{`${f.new ? "new · " : ""}+${f.add ?? 0} −${f.del ?? 0} · ${f.path}`}</T>
          </Row>
        ))}
      </View>
      {patch.data ? (
        <ScrollView horizontal>
          <View>
            {patch.data.patch.split("\n").map((line, i) => (
              <T key={i} size={11.5} color={lineColor(line)} style={{ fontFamily: "monospace" }}>
                {line || " "}
              </T>
            ))}
            {patch.data.cut ? <T muted>… cut</T> : null}
          </View>
        </ScrollView>
      ) : shown ? (
        <T muted>Loading…</T>
      ) : null}
    </BoardModal>
  );
}

export function NotesPanel({ b }: { b: Board }) {
  const { theme, toast } = useBoard();
  const readNotes = useRpc(notesRead);
  const saveNotes = useRpc(notesWrite);
  const queries = useQueryClient();
  const notes = useQuery({
    queryKey: ["verify-board", "notes", b.repo],
    queryFn: () => readNotes({ repo: b.repo }),
    ...reloadRetry(3),
  });
  const [draft, setDraft] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const save = async () => {
    if (draft === null) return;
    setSaving(true);
    try {
      await saveNotes({ repo: b.repo, text: draft });
      await queries.invalidateQueries({ queryKey: ["verify-board", "notes", b.repo] });
      setDraft(null);
    } catch (error) {
      toast.error(
        `Could not save the notes: ${error instanceof Error ? error.message : String(error)}`,
      );
    } finally {
      setSaving(false);
    }
  };
  if (notes.isError) return <T muted>{String(notes.error)}</T>;
  if (!notes.data) return <T muted>Loading notes…</T>;
  return (
    <View
      style={{
        gap: 8,
        padding: 12,
        borderRadius: 10,
        borderWidth: 1,
        borderColor: theme.colors.border,
        backgroundColor: theme.colors.surface1,
      }}
    >
      <Row>
        <T weight="600" style={{ flex: 1 }}>{`Notes · ${boardName(b)}`}</T>
        {draft === null ? (
          <Btn small label="Edit" onPress={() => setDraft(notes.data.text)} />
        ) : (
          <>
            <Btn small label="Cancel" onPress={() => setDraft(null)} />
            <Btn small primary label="Save" busy={saving} onPress={() => void save()} />
          </>
        )}
      </Row>
      {draft === null ? (
        notes.data.text.trim() ? (
          <Markdown>{notes.data.text}</Markdown>
        ) : (
          <T muted>No notes yet.</T>
        )
      ) : (
        <Field label={notes.data.path} value={draft} onChange={setDraft} rows={16} />
      )}
    </View>
  );
}

// The new-slice composer: a slice agent for the game, with a model and thinking level.
export function NewSliceModal({ b, onClose }: { b: Board; onClose(): void }) {
  const { act, busy } = useBoard();
  const [text, setText] = useState("");
  const [model, setModel] = useState("");
  const [thinking, setThinking] = useState("");
  const pasted = usePastedFiles();
  const ready = (Boolean(text.trim()) || pasted.files.length > 0) && !pasted.saving;
  const send = async () => {
    if (!ready) return;
    const r = await act(
      b.repo,
      { op: "spawn", text: text.trim(), model, thinking, files: pasted.files.map((f) => f.path) },
      "Starting a slice agent",
    );
    if (r) onClose();
  };
  return (
    <BoardModal title={`New slice · ${boardName(b)}`} onClose={onClose}>
      <Field
        label="What to build"
        value={text}
        onChange={setText}
        placeholder="Describe a new slice…"
        rows={5}
      />
      <PastedFiles {...pasted} />
      <Row wrap>
        {MODELS.map((m) => (
          <Btn
            key={m.id}
            small
            on={model === m.id}
            label={m.label}
            onPress={() => setModel(m.id)}
          />
        ))}
      </Row>
      <Row wrap>
        {THINKING.map((m) => (
          <Btn
            key={m.id}
            small
            on={thinking === m.id}
            label={m.label}
            onPress={() => setThinking(m.id)}
          />
        ))}
      </Row>
      <Row>
        <Btn label="Cancel" onPress={onClose} />
        <Btn
          primary
          label="Start"
          disabled={!ready}
          busy={busy.has(`${b.repo}:spawn`)}
          onPress={() => void send()}
        />
      </Row>
    </BoardModal>
  );
}
