import { describe, expect, it } from "vitest";
import { CHAT_OUTLINE_GUTTER_INSET } from "@/agent-stream/chat-outline/geometry";
import { CHAT_COLUMN_BASE_GUTTER, resolveChatColumnGutters } from "./gutters";
import {
  CHAT_COLUMN_RAIL_DATASET as NATIVE_CHAT_COLUMN_RAIL_DATASET,
  ChatColumnRailSurface as NativeChatColumnRailSurface,
  useChatOutlineRail as useNativeChatOutlineRail,
} from "./index.native";

describe("resolveChatColumnGutters", () => {
  it("uses symmetric base gutters when no outline inset is reserved", () => {
    expect(
      resolveChatColumnGutters({
        gutter: CHAT_COLUMN_BASE_GUTTER,
        outlineInset: 0,
        contentMaxWidth: 820,
      }),
    ).toEqual({ paddingLeft: 16, paddingRight: 16 });

    expect(
      resolveChatColumnGutters({
        gutter: CHAT_COLUMN_BASE_GUTTER,
        outlineInset: 0,
        contentMaxWidth: undefined,
      }),
    ).toEqual({ paddingLeft: 16, paddingRight: 16 });
  });

  it("reserves only the left outline gutter when content width is Full", () => {
    expect(
      resolveChatColumnGutters({
        gutter: CHAT_COLUMN_BASE_GUTTER,
        outlineInset: CHAT_OUTLINE_GUTTER_INSET,
        contentMaxWidth: undefined,
      }),
    ).toEqual({ paddingLeft: 60, paddingRight: 16 });
  });

  it("balances capped columns with a clamped right gutter from the remaining width", () => {
    expect(
      resolveChatColumnGutters({
        gutter: CHAT_COLUMN_BASE_GUTTER,
        outlineInset: CHAT_OUTLINE_GUTTER_INSET,
        contentMaxWidth: 820,
      }),
    ).toEqual({
      paddingLeft: 60,
      paddingRight: "clamp(16px, calc(100% - 880px), 60px)",
    });

    expect(
      resolveChatColumnGutters({
        gutter: CHAT_COLUMN_BASE_GUTTER,
        outlineInset: CHAT_OUTLINE_GUTTER_INSET,
        contentMaxWidth: 1200,
      }),
    ).toEqual({
      paddingLeft: 60,
      paddingRight: "clamp(16px, calc(100% - 1260px), 60px)",
    });
  });
});

describe("native chat-rail boundary", () => {
  it("keeps native as a zero-overhead pass-through with no dataset and no outline", () => {
    const sentinel = "child";
    expect(NATIVE_CHAT_COLUMN_RAIL_DATASET).toBeUndefined();
    expect(useNativeChatOutlineRail()).toEqual({ enabled: false });
    expect(NativeChatColumnRailSurface({ serverId: "srv-1", children: sentinel })).toBe(sentinel);
  });
});
