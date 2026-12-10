import { memo, useCallback, useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { Pressable, Text, View, type PointerEvent as RNPointerEvent } from "react-native";
import { StyleSheet } from "react-native-unistyles";
import { inlineUnistylesStyle } from "@/styles/unistyles-inline-style";
import { OVERLAY_SCROLLBAR_EDGE_INSET_PX } from "@/styles/web-scrollbar";
import { createChatOutlineHoverIntent } from "./hover-intent";
import type { ChatOutlineMark } from "./model";
import type { ChatOutlineRailProps } from "./rail";

// A scrollbar-style map of the conversation, drawn over the chat's overlay scrollbar: every
// mark sits where its row sits in the timeline. Blue lines are your prompts, gray lines the
// agent's replies. The rail lets presses between marks through to the scrollbar. Hover
// tracking lives on the rail and the slots, never on the Pressable inside them. See
// docs/hover.md.
const RAIL_WIDTH = 28;
const RAIL_INSET = 4;
const LINE_RIGHT = OVERLAY_SCROLLBAR_EDGE_INSET_PX;
const SLOT_HEIGHT = 8;
const LINE_HEIGHT = 2;
const PROMPT_WIDTH = 14;
const ACTIVE_PROMPT_WIDTH = 20;
const REPLY_WIDTH = 8;
const HOVER_EXTRA_WIDTH = 6;
const PREVIEW_WIDTH = 260;
const PREVIEW_HEIGHT = 48;
const PREVIEW_GAP = 4;

export const ChatOutlineRail = memo(function ChatOutlineRail({
  marks,
  promptCount,
  activePrompt,
  onJumpToPrompt,
  onJumpToMessage,
}: ChatOutlineRailProps) {
  const [hoveredIndex, setHoveredIndex] = useState<number | null>(null);
  const [focusedIndex, setFocusedIndex] = useState<number | null>(null);
  const activeSeq = useSyncExternalStore(activePrompt.subscribe, activePrompt.getActiveSeq);

  const hoverIntent = useMemo(
    () =>
      createChatOutlineHoverIntent({
        activate: setHoveredIndex,
        schedule: (callback, delayMs) => window.setTimeout(callback, delayMs),
        cancel: (timerId) => window.clearTimeout(timerId),
      }),
    [],
  );
  const handlePointerEnterMark = useCallback(
    (index: number) => hoverIntent.pointAt(index),
    [hoverIntent],
  );
  const handlePointerEnterRail = useCallback(
    (event: RNPointerEvent) => {
      hoverIntent.enter({ x: event.nativeEvent.clientX, y: event.nativeEvent.clientY });
    },
    [hoverIntent],
  );
  const handlePointerMoveRail = useCallback(
    (event: RNPointerEvent) => {
      hoverIntent.move({ x: event.nativeEvent.clientX, y: event.nativeEvent.clientY });
    },
    [hoverIntent],
  );
  const handlePointerLeaveRail = useCallback(() => hoverIntent.leave(), [hoverIntent]);
  useEffect(() => () => hoverIntent.dispose(), [hoverIntent]);
  const handleFocusChange = useCallback((index: number, focused: boolean) => {
    setFocusedIndex((current) => {
      if (focused) return index;
      return current === index ? null : current;
    });
  }, []);

  const attentionIndex = hoveredIndex ?? focusedIndex;

  return (
    <View
      style={styles.rail}
      role="tablist"
      testID="chat-outline-rail"
      onPointerEnter={handlePointerEnterRail}
      onPointerMove={handlePointerMoveRail}
      onPointerLeave={handlePointerLeaveRail}
    >
      {marks.map((mark, index) => (
        <ChatOutlineMarkSlot
          key={`${mark.kind}-${mark.seq}`}
          index={index}
          mark={mark}
          promptCount={promptCount}
          isActive={mark.kind === "prompt" && mark.seq === activeSeq}
          hasAttention={index === attentionIndex}
          onHover={handlePointerEnterMark}
          onFocusChange={handleFocusChange}
          onJumpToPrompt={onJumpToPrompt}
          onJumpToMessage={onJumpToMessage}
        />
      ))}
    </View>
  );
});

interface ChatOutlineMarkSlotProps {
  index: number;
  mark: ChatOutlineMark;
  promptCount: number;
  isActive: boolean;
  hasAttention: boolean;
  onHover: (index: number) => void;
  onFocusChange: (index: number, focused: boolean) => void;
  onJumpToPrompt: (seq: number) => void;
  onJumpToMessage: (messageId: string) => void;
}

const ChatOutlineMarkSlot = memo(function ChatOutlineMarkSlot({
  index,
  mark,
  promptCount,
  isActive,
  hasAttention,
  onHover,
  onFocusChange,
  onJumpToPrompt,
  onJumpToMessage,
}: ChatOutlineMarkSlotProps) {
  const handlePress = useCallback(() => {
    if (mark.kind === "prompt") onJumpToPrompt(mark.seq);
    else onJumpToMessage(mark.messageId);
    onFocusChange(index, false);
  }, [index, mark, onFocusChange, onJumpToMessage, onJumpToPrompt]);
  const handlePointerEnter = useCallback(() => onHover(index), [index, onHover]);
  const handleFocus = useCallback(() => onFocusChange(index, true), [index, onFocusChange]);
  const handleBlur = useCallback(() => onFocusChange(index, false), [index, onFocusChange]);

  const isPrompt = mark.kind === "prompt";
  let restingWidth = REPLY_WIDTH;
  if (isPrompt) restingWidth = isActive ? ACTIVE_PROMPT_WIDTH : PROMPT_WIDTH;
  const lineWidth = restingWidth + (hasAttention ? HOVER_EXTRA_WIDTH : 0);

  return (
    <View
      style={[styles.slot, inlineUnistylesStyle({ top: `${mark.offset * 100}%` as const })]}
      onPointerEnter={handlePointerEnter}
    >
      <Pressable
        style={styles.target}
        onPress={handlePress}
        onFocus={handleFocus}
        onBlur={handleBlur}
        accessibilityRole="tab"
        aria-selected={isActive}
        accessibilityLabel={
          isPrompt ? `${mark.index + 1} of ${promptCount}: ${mark.preview}` : "Agent reply"
        }
        testID={`chat-outline-${mark.kind}-${mark.seq}`}
      >
        <View
          style={[
            styles.line,
            isPrompt ? styles.promptLine : styles.replyLine,
            isActive && styles.promptLineActive,
            hasAttention && (isPrompt ? styles.promptLineAttention : styles.replyLineAttention),
            inlineUnistylesStyle({ width: lineWidth }),
          ]}
        />
      </Pressable>
      {hasAttention && isPrompt ? (
        <View style={styles.preview} pointerEvents="none" aria-hidden testID="chat-outline-preview">
          <Text style={styles.previewText} numberOfLines={2}>
            {mark.preview}
          </Text>
        </View>
      ) : null}
    </View>
  );
});

const styles = StyleSheet.create((theme) => ({
  rail: {
    position: "absolute",
    right: 0,
    top: RAIL_INSET,
    bottom: RAIL_INSET,
    width: RAIL_WIDTH,
    // Above the overlay scrollbar (zIndex 10), so marks win where they sit on its track.
    zIndex: 11,
    pointerEvents: "box-none",
  },
  // Each slot is centred on its mark's position, so the hit target sits on the line.
  slot: {
    position: "absolute",
    right: 0,
    width: RAIL_WIDTH,
    height: SLOT_HEIGHT,
    marginTop: -SLOT_HEIGHT / 2,
  },
  // Lines end at the scrollbar thumb's right edge and grow leftward.
  target: {
    width: "100%",
    height: "100%",
    alignItems: "flex-end",
    justifyContent: "center",
    paddingRight: LINE_RIGHT,
  },
  line: {
    height: LINE_HEIGHT,
    borderRadius: theme.borderRadius.full,
    transitionProperty: "width, background-color",
    transitionDuration: "140ms",
    transitionTimingFunction: "ease-out",
  },
  promptLine: {
    backgroundColor: theme.colors.palette.blue[300],
    opacity: 0.75,
  },
  promptLineActive: {
    backgroundColor: theme.colors.palette.blue[400],
    opacity: 1,
  },
  promptLineAttention: {
    backgroundColor: theme.colors.palette.blue[500],
    opacity: 1,
  },
  replyLine: {
    backgroundColor: theme.colors.borderAccent,
  },
  replyLineAttention: {
    backgroundColor: theme.colors.foregroundMuted,
  },
  preview: {
    position: "absolute",
    right: RAIL_WIDTH + PREVIEW_GAP,
    top: "50%",
    marginTop: -PREVIEW_HEIGHT / 2,
    width: PREVIEW_WIDTH,
    height: PREVIEW_HEIGHT,
    justifyContent: "center",
    paddingHorizontal: theme.spacing[3],
    borderRadius: theme.borderRadius.lg,
    borderWidth: theme.borderWidth[1],
    borderColor: theme.colors.border,
    backgroundColor: theme.colors.surface2,
    ...theme.shadow.md,
  },
  previewText: {
    fontSize: theme.fontSize.sm,
    color: theme.colors.foreground,
  },
}));
