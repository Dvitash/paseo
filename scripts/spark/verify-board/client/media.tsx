/* oxlint-disable react-perf/jsx-no-jsx-as-prop, react-perf/jsx-no-new-array-as-prop, react-perf/jsx-no-new-function-as-prop, react-perf/jsx-no-new-object-as-prop */
import { useRpc } from "@getpaseo/plugin/client";
import { HtmlFrame } from "@getpaseo/plugin/client/ui";
import { openExternalUrl } from "@getpaseo/plugin/client";
import { useQuery } from "@tanstack/react-query";
import { useEffect, useState, type ReactNode } from "react";
import {
  ActivityIndicator,
  Image,
  Modal,
  Platform,
  Pressable,
  View,
  type ImageStyle,
  type StyleProp,
} from "react-native";
import { mediaAudio, mediaImage } from "../shared/rpc";
import { dur } from "./model";
import { Btn, Row, runtime, T, useBoard, type ZoomItem } from "./ui";
import { reloadRetry } from "./reload";
import { listen } from "./web";

// A Spark picture (a shot, icon, poster), fetched through the plugin once per path and size.
export function RemoteImage({
  path,
  size = "thumb",
  style,
}: {
  path: string;
  size?: "thumb" | "full";
  style: StyleProp<ImageStyle>;
}) {
  const { theme } = useBoard();
  const readImage = useRpc(mediaImage);
  const image = useQuery({
    queryKey: ["verify-board", "image", path, size],
    queryFn: () => readImage({ path, size }),
    staleTime: Infinity,
    gcTime: 10 * 60_000,
    ...reloadRetry(1),
  });
  if (!image.data) {
    return (
      <View
        style={[
          style,
          {
            alignItems: "center",
            justifyContent: "center",
            backgroundColor: theme.colors.surface2,
          },
        ]}
      >
        {image.isError ? (
          <T muted size={11}>
            no image
          </T>
        ) : (
          <ActivityIndicator size="small" color={theme.colors.foregroundMuted} />
        )}
      </View>
    );
  }
  return (
    <Image
      source={{ uri: `data:${image.data.mime};base64,${image.data.base64}` }}
      style={style}
      resizeMode="contain"
    />
  );
}

export function Thumb({
  item,
  onPress,
  width,
}: {
  item: ZoomItem;
  onPress(): void;
  width: number;
}) {
  const { theme } = useBoard();
  return (
    <Pressable
      accessibilityRole="imagebutton"
      accessibilityLabel={item.label}
      onPress={onPress}
      style={{ width, gap: 3 }}
    >
      <RemoteImage
        path={item.thumb ?? item.path}
        style={{
          width,
          height: Math.round(width * 0.5625),
          borderRadius: 6,
          backgroundColor: theme.colors.surface2,
        }}
      />
      <T muted size={11} lines={1}>
        {item.label}
      </T>
    </Pressable>
  );
}

// A full-window viewer: the host Modal caps its card at 520px, far too small for shots.
function Lightbox({
  title,
  onClose,
  actions,
  children,
}: {
  title: string;
  onClose(): void;
  actions?: ReactNode;
  children: ReactNode;
}) {
  return (
    <Modal transparent visible animationType="fade" onRequestClose={onClose}>
      <View
        style={{
          flex: 1,
          backgroundColor: "rgba(0,0,0,0.95)",
          paddingHorizontal: 16,
          paddingBottom: 16,
          paddingTop: Platform.OS === "web" ? 12 : 48,
          gap: 12,
        }}
      >
        <Row style={{ alignItems: "center" }}>
          <T weight="600" size={14} lines={1} color="#fff" style={{ flex: 1 }}>
            {title}
          </T>
          {actions}
          <Btn label="✕" onPress={onClose} />
        </Row>
        <View style={{ flex: 1, alignItems: "center", justifyContent: "center" }}>{children}</View>
      </View>
    </Modal>
  );
}

// The full picture, with a spinner until it comes; Prev/Next (and ←/→ on web) walk the card's shots.
export function ZoomModal({
  items,
  index,
  onClose,
}: {
  items: ZoomItem[];
  index: number;
  onClose(): void;
}) {
  const [at, setAt] = useState(index);
  const count = items.length;
  useEffect(() => {
    if (count < 2) return;
    return listen("keydown", (e) => {
      if (e.key === "ArrowLeft") setAt((i) => Math.max(0, i - 1));
      else if (e.key === "ArrowRight") setAt((i) => Math.min(count - 1, i + 1));
    });
  }, [count]);
  const item = items[at];
  if (!item) return null;
  return (
    <Lightbox
      title={`${item.label} · ${at + 1}/${count}`}
      onClose={onClose}
      actions={
        count > 1 ? (
          <>
            <Btn label="‹ Prev" disabled={at === 0} onPress={() => setAt(at - 1)} />
            <Btn label="Next ›" disabled={at === count - 1} onPress={() => setAt(at + 1)} />
          </>
        ) : null
      }
    >
      <RemoteImage path={item.path} size="full" style={{ width: "100%", height: "100%" }} />
    </Lightbox>
  );
}

const VIDEO_ORIGIN = /^(https:\/\/[^/]+\/)/;

// A clip from the story-preview media server, played in a sandboxed frame on every client. Phones
// get its phone copy (720p at about 2 Mbit/s, story-preview's `?v=phone`): agents record 1080p at
// up to 15 Mbit/s, which mobile data and a relayed tailnet link cannot stream.
export function VideoModal({
  url: source,
  label,
  onClose,
}: {
  url: string;
  label: string;
  onClose(): void;
}) {
  const { compact } = useBoard();
  const url =
    Platform.OS !== "web" || compact
      ? `${source}${source.includes("?") ? "&" : "?"}v=phone`
      : source;
  const origin = VIDEO_ORIGIN.exec(url)?.[1];
  const html =
    `<style>html,body{margin:0;background:#000}video{width:100%;max-height:85vh;display:block}</style>` +
    `<video src="${url.replace(/"/g, "&quot;")}" controls autoplay playsinline></video>`;
  return (
    <Lightbox
      title={label}
      onClose={onClose}
      actions={<Btn label="Open in browser" onPress={() => void openExternalUrl(url)} />}
    >
      {origin ? (
        <View style={{ width: "100%" }}>
          <HtmlFrame
            html={html}
            csp={{ resourceDomains: [origin] }}
            autoHeight={{ min: 200, max: 2000 }}
          />
        </View>
      ) : null}
    </Lightbox>
  );
}

export function AudioButton({
  path,
  label,
  duration,
}: {
  path: string;
  label: string;
  duration: number | null;
}) {
  const { toast } = useBoard();
  const readAudio = useRpc(mediaAudio);
  const [playing, setPlaying] = useState(false);
  const play = async () => {
    if (!runtime.client) return;
    setPlaying(true);
    try {
      const clip = await readAudio({ path });
      await runtime.client.playAudio({ base64: clip.base64, mimeType: clip.mime });
    } catch (error) {
      toast.error(
        `Could not play ${label}: ${error instanceof Error ? error.message : String(error)}`,
      );
    } finally {
      setPlaying(false);
    }
  };
  return (
    <Btn
      small
      busy={playing}
      label={`▶ ${label}${duration ? ` ${dur(duration)}` : ""}`}
      onPress={() => void play()}
    />
  );
}
