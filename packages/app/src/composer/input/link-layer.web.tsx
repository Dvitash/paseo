import React, { useLayoutEffect, useRef } from "react";
import { withUnistyles } from "react-native-unistyles";
import type { Theme } from "@/styles/theme";
import { openExternalUrl } from "@/utils/open-external-url";
import type { ComposerLinkLayerProps } from "./link-layer";
import type { ComposerLink } from "./links";

export type { ComposerLinkLayerProps } from "./link-layer";

// What decides where the textarea's glyphs land; the layer copies it so its links sit on them.
const COPIED_STYLES = [
  "fontFamily",
  "fontSize",
  "fontWeight",
  "fontStyle",
  "fontStretch",
  "fontVariant",
  "fontFeatureSettings",
  "letterSpacing",
  "wordSpacing",
  "lineHeight",
  "textTransform",
  "textIndent",
  "textAlign",
  "tabSize",
  "whiteSpace",
  "wordBreak",
  "overflowWrap",
  "paddingTop",
  "paddingRight",
  "paddingBottom",
  "paddingLeft",
] as const;

const FRAME_STYLE: React.CSSProperties = {
  position: "absolute",
  overflow: "hidden",
  pointerEvents: "none",
};

const CONTENT_STYLE: React.CSSProperties = {
  boxSizing: "border-box",
  width: "100%",
  margin: 0,
  border: 0,
  color: "transparent",
};

// The color comes from the theme through a variable, so link spans share one style object.
const LINK_STYLE: React.CSSProperties = { color: "var(--composer-link-color)" };

function renderSegments(text: string, links: readonly ComposerLink[]) {
  const segments: React.ReactNode[] = [];
  let offset = 0;
  links.forEach((link, index) => {
    if (link.start > offset) segments.push(text.slice(offset, link.start));
    segments.push(
      <span key={link.start} data-composer-link={index} style={LINK_STYLE}>
        {text.slice(link.start, link.end)}
      </span>,
    );
    offset = link.end;
  });
  if (offset < text.length) segments.push(text.slice(offset));
  return segments;
}

/**
 * Draws the draft's links over the composer's textarea in the link color, in step with its
 * wrapping and scroll. Ctrl+click (Cmd+click on macOS) opens one; a plain click still places
 * the caret, so a link in a draft stays editable.
 */
function LinkLayer({
  links,
  text,
  textArea,
  linkColor,
}: ComposerLinkLayerProps & { linkColor: string }) {
  const frameRef = useRef<HTMLDivElement | null>(null);
  const contentRef = useRef<HTMLDivElement | null>(null);
  const hasLinks = links.length > 0;

  useLayoutEffect(() => {
    if (!hasLinks) return;
    const frame = frameRef.current;
    const content = contentRef.current;
    if (!textArea || !frame || !content) return;

    const followScroll = () => {
      content.style.transform = `translate(${-textArea.scrollLeft}px, ${-textArea.scrollTop}px)`;
    };
    const align = () => {
      const computed = window.getComputedStyle(textArea);
      content.style.setProperty("--composer-link-color", linkColor);
      for (const property of COPIED_STYLES) content.style[property] = computed[property];
      frame.style.left = `${textArea.offsetLeft + textArea.clientLeft}px`;
      frame.style.top = `${textArea.offsetTop + textArea.clientTop}px`;
      // clientWidth leaves out a scrollbar, which narrows where the textarea wraps.
      frame.style.width = `${textArea.clientWidth}px`;
      frame.style.height = `${textArea.clientHeight}px`;
      followScroll();
    };
    align();

    let hovered: HTMLElement | null = null;
    let pointer: { x: number; y: number } | null = null;
    const linkAt = (x: number, y: number): HTMLElement | null => {
      for (const span of content.querySelectorAll<HTMLElement>("[data-composer-link]")) {
        for (const rect of span.getClientRects()) {
          if (x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom) return span;
        }
      }
      return null;
    };
    const setHovered = (span: HTMLElement | null) => {
      if (span === hovered) return;
      if (hovered) hovered.style.textDecoration = "";
      hovered = span;
      if (span) span.style.textDecoration = "underline";
      textArea.style.cursor = span ? "pointer" : "";
    };
    const updateHover = (event: MouseEvent | KeyboardEvent) => {
      // Ctrl (Cmd on macOS) turns a press on a link into following it.
      const following = event.ctrlKey || event.metaKey;
      setHovered(pointer && following ? linkAt(pointer.x, pointer.y) : null);
    };
    const handleMouseMove = (event: MouseEvent) => {
      pointer = { x: event.clientX, y: event.clientY };
      updateHover(event);
    };
    const handleMouseLeave = () => {
      pointer = null;
      setHovered(null);
    };
    const followedLink = (event: MouseEvent): ComposerLink | null => {
      if (event.button !== 0 || !(event.ctrlKey || event.metaKey)) return null;
      const span = linkAt(event.clientX, event.clientY);
      return span ? (links[Number(span.dataset.composerLink)] ?? null) : null;
    };
    // Keep the caret and selection where they were when the press opens a link.
    const handleMouseDown = (event: MouseEvent) => {
      if (followedLink(event)) event.preventDefault();
    };
    const handleClick = (event: MouseEvent) => {
      const link = followedLink(event);
      if (!link) return;
      event.preventDefault();
      void openExternalUrl(link.url).catch((error) => {
        console.warn("[ComposerLinkLayer] Failed to open link", error);
      });
    };

    const resizeObserver =
      typeof ResizeObserver === "undefined" ? null : new ResizeObserver(() => align());
    resizeObserver?.observe(textArea);
    textArea.addEventListener("scroll", followScroll);
    textArea.addEventListener("mousemove", handleMouseMove);
    textArea.addEventListener("mouseleave", handleMouseLeave);
    textArea.addEventListener("mousedown", handleMouseDown);
    textArea.addEventListener("click", handleClick);
    window.addEventListener("keydown", updateHover);
    window.addEventListener("keyup", updateHover);
    return () => {
      setHovered(null);
      resizeObserver?.disconnect();
      textArea.removeEventListener("scroll", followScroll);
      textArea.removeEventListener("mousemove", handleMouseMove);
      textArea.removeEventListener("mouseleave", handleMouseLeave);
      textArea.removeEventListener("mousedown", handleMouseDown);
      textArea.removeEventListener("click", handleClick);
      window.removeEventListener("keydown", updateHover);
      window.removeEventListener("keyup", updateHover);
    };
  }, [hasLinks, links, text, textArea, linkColor]);

  if (!hasLinks) return null;
  return (
    <div ref={frameRef} aria-hidden style={FRAME_STYLE} data-testid="composer-link-layer">
      <div ref={contentRef} style={CONTENT_STYLE}>
        {renderSegments(text, links)}
      </div>
    </div>
  );
}

export const ComposerLinkLayer = withUnistyles(LinkLayer, (theme: Theme) => ({
  linkColor: theme.colors.accentBright,
}));
