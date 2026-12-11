/* oxlint-disable no-nested-ternary, react-perf/jsx-no-new-array-as-prop, react-perf/jsx-no-new-function-as-prop, react-perf/jsx-no-new-object-as-prop, react/no-array-index-key */
import type { PluginTheme } from "@getpaseo/plugin";
import type { PluginClientContext, PluginScreenProps } from "@getpaseo/plugin/client";
import { Modal, type ToastApi } from "@getpaseo/plugin/client/ui";
import { createContext, useContext, type ReactNode } from "react";
import {
  ActivityIndicator,
  Pressable,
  Text,
  View,
  type StyleProp,
  type TextStyle,
  type ViewStyle,
} from "react-native";
import type { ActOp } from "../shared/rpc";
import type { GameState } from "./model";

// The plugin's client context, for what only it offers (audio, workspace layouts).
export const runtime: { client: PluginClientContext | null } = { client: null };

export interface BoardCtx {
  theme: PluginTheme;
  compact: boolean;
  navigation: PluginScreenProps["navigation"];
  toast: ToastApi;
  // Runs a board-changing verify call; true when it worked (a failure shows a toast).
  act(
    repo: string,
    action: ActOp,
    success?: string,
  ): Promise<{ pane: string | null; message: string } | null>;
  busy: ReadonlySet<string>;
  // A Herdr terminal attached in a Paseo terminal; a Paseo agent's chat instead.
  openTerminal(dir: string | null, pane: string | null, label: string): void;
  // A Paseo agent's own chat, with its composer (beside the board when there is room, else its
  // tab); the board's message box for a Herdr terminal.
  openChat(target: ChatTarget): void;
  openZoom(items: ZoomItem[], index: number): void;
  openPrompt(spec: PromptSpec): void;
}

export interface ChatTarget {
  repo: string;
  name: string;
  pane: string | null;
  readyId: string | null;
  said: string | null;
}

export interface ZoomItem {
  path: string;
  thumb: string | null;
  label: string;
}

export interface PromptField {
  key: string;
  label: string;
  value?: string;
  placeholder?: string;
  rows?: number;
}

export interface PromptSpec {
  title: string;
  hint?: string;
  fields?: PromptField[];
  choices?: string[];
  submit?: string;
  onSubmit(result: { values: Record<string, string>; choice: string | null }): void;
}

export const Board = createContext<BoardCtx | null>(null);

export function useBoard(): BoardCtx {
  const ctx = useContext(Board);
  if (!ctx) throw new Error("useBoard outside the board screen");
  return ctx;
}

// On compact layouts Paseo draws a Modal as a sheet in its own React root, which drops the
// board context; every board dialog goes through here to carry it across.
export function BoardModal({
  title,
  onClose,
  children,
}: {
  title: string;
  onClose(): void;
  children: ReactNode;
}) {
  const ctx = useBoard();
  return (
    <Modal title={title} open onOpenChange={(open) => !open && onClose()}>
      <Modal.Content>
        <Board.Provider value={ctx}>{children}</Board.Provider>
      </Modal.Content>
    </Modal>
  );
}

export function stateColor(theme: PluginTheme, state: GameState): string {
  const colors: Record<GameState, string> = {
    stalled: theme.colors.statusDanger,
    needs: theme.colors.statusWarning,
    working: theme.colors.accent,
    idle: theme.colors.foregroundMuted,
  };
  return colors[state];
}

export function T({
  children,
  muted,
  size = 13,
  weight,
  color,
  lines,
  style,
}: {
  children: ReactNode;
  muted?: boolean;
  size?: number;
  weight?: "400" | "500" | "600" | "700";
  color?: string;
  lines?: number;
  style?: StyleProp<TextStyle>;
}) {
  const { theme } = useBoard();
  return (
    <Text
      numberOfLines={lines}
      style={[
        {
          color: color ?? (muted ? theme.colors.foregroundMuted : theme.colors.foreground),
          fontSize: size,
          fontWeight: weight,
        },
        style,
      ]}
    >
      {children}
    </Text>
  );
}

export function Btn({
  label,
  onPress,
  primary,
  danger,
  on,
  small,
  disabled,
  busy,
  onLongPress,
}: {
  label: string;
  onPress(): void;
  primary?: boolean;
  danger?: boolean;
  on?: boolean;
  small?: boolean;
  disabled?: boolean;
  busy?: boolean;
  onLongPress?(): void;
}) {
  const { theme, compact } = useBoard();
  const fill = primary ? theme.colors.accent : on ? theme.colors.surface2 : theme.colors.surface1;
  const text = primary
    ? theme.colors.accentForeground
    : danger
      ? theme.colors.statusDanger
      : theme.colors.foreground;
  const pad = small ? (compact ? 7 : 4) : compact ? 10 : 7;
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={label}
      disabled={disabled || busy}
      onPress={onPress}
      onLongPress={onLongPress}
      style={({ pressed }) => ({
        flexDirection: "row",
        alignItems: "center",
        gap: 6,
        paddingHorizontal: small ? 9 : 12,
        paddingVertical: pad,
        borderRadius: 7,
        borderWidth: 1,
        borderColor: primary ? theme.colors.accent : theme.colors.border,
        backgroundColor: fill,
        opacity: disabled ? 0.45 : pressed ? 0.75 : 1,
      })}
    >
      {busy ? <ActivityIndicator size="small" color={text} /> : null}
      <Text style={{ color: text, fontSize: small ? 12 : 13, fontWeight: "500" }}>{label}</Text>
    </Pressable>
  );
}

export function Badge({ label, color }: { label: string; color: string }) {
  return (
    <View
      style={{
        paddingHorizontal: 7,
        paddingVertical: 2,
        borderRadius: 5,
        borderWidth: 1,
        borderColor: color,
      }}
    >
      <Text style={{ color, fontSize: 11, fontWeight: "600" }}>{label}</Text>
    </View>
  );
}

export function Dot({ state }: { state: GameState }) {
  const { theme } = useBoard();
  const color = stateColor(theme, state);
  return (
    <View
      style={{
        width: 8,
        height: 8,
        borderRadius: 4,
        backgroundColor: state === "idle" ? undefined : color,
        borderWidth: state === "idle" ? 1.5 : 0,
        borderColor: color,
      }}
    />
  );
}

export function Row({
  children,
  gap = 8,
  wrap,
  style,
}: {
  children: ReactNode;
  gap?: number;
  wrap?: boolean;
  style?: StyleProp<ViewStyle>;
}) {
  return (
    <View
      style={[
        { flexDirection: "row", alignItems: "center", gap, flexWrap: wrap ? "wrap" : "nowrap" },
        style,
      ]}
    >
      {children}
    </View>
  );
}

export function Card({ children, accent }: { children: ReactNode; accent?: string }) {
  const { theme, compact } = useBoard();
  return (
    <View
      style={{
        gap: 8,
        padding: compact ? 12 : 14,
        borderRadius: 10,
        borderWidth: 1,
        borderColor: accent ?? theme.colors.border,
        backgroundColor: theme.colors.surface1,
      }}
    >
      {children}
    </View>
  );
}

export function SectionTitle({
  title,
  count,
  color,
}: {
  title: string;
  count?: number;
  color?: string;
}) {
  return (
    <Row style={{ marginTop: 14, marginBottom: 2 }}>
      <T weight="600" size={13} color={color}>
        {title}
      </T>
      {count ? (
        <T muted size={12}>
          {String(count)}
        </T>
      ) : null}
    </Row>
  );
}

export function Bullets({ items }: { items: string[] }) {
  return (
    <View style={{ gap: 3 }}>
      {items.map((item, i) => (
        <Row key={i} gap={6} style={{ alignItems: "flex-start" }}>
          <T muted>•</T>
          <T style={{ flex: 1 }}>{item}</T>
        </Row>
      ))}
    </View>
  );
}
