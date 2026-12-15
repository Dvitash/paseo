import { randomUUID } from "node:crypto";
import { constants, unwatchFile, watchFile } from "node:fs";
import { mkdir, open, rename, rm, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { extname, join } from "node:path";
import { isDeepStrictEqual } from "node:util";
import { z } from "zod";
import {
  DESKTOP_AUDIO_LIMIT,
  DesktopAlertsSchema,
  DesktopAudioSchema,
  DesktopSettingsSchema,
  type DesktopSettings,
  type DesktopUpdate,
} from "../shared/rpc";

const DIR = join(homedir(), ".config", "paseo-native");
const SETTINGS = "settings.json";
const SOUNDS = ["completion-0", "completion-1"] as const;
const FILES = [SETTINGS, ...SOUNDS] as const;
type FileName = (typeof FILES)[number];
const StoredSettings = DesktopSettingsSchema.extend({
  audio: DesktopAudioSchema.omit({ base64: true })
    .extend({ file: z.enum(SOUNDS) })
    .nullable(),
});
// Files written before an alert kind existed lack it; it stays on.
const SettingsFile = StoredSettings.extend({ alerts: DesktopAlertsSchema.partial() }).partial();
type Stored = z.infer<typeof StoredSettings>;
const DEFAULTS = {
  sound: true,
  notifications: true,
  alerts: { completion: true, blocked: true, decisions: true, permissions: true },
  pinned: [],
  compact: false,
  alphabetical: false,
  audio: null,
};

// The client-supplied name is display metadata only. Never follow a link placed in a slot.
async function read(file: FileName): Promise<Buffer | null> {
  try {
    const handle = await open(
      join(DIR, file),
      constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK,
    );
    try {
      const stat = await handle.stat();
      if (!stat.isFile() || stat.size > DESKTOP_AUDIO_LIMIT) throw new Error(`Invalid ${file}`);
      return await handle.readFile();
    } finally {
      await handle.close();
    }
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return null;
    throw error;
  }
}

async function replace(file: FileName, bytes: Buffer | string) {
  const tmp = join(DIR, `.${file}.${randomUUID()}`);
  try {
    await writeFile(tmp, bytes, { flag: "wx", mode: 0o600 });
    await rename(tmp, join(DIR, file));
  } finally {
    await rm(tmp, { force: true });
  }
}

function matches(name: string, bytes: Buffer): boolean {
  const magic = bytes.toString("latin1", 0, 4);
  const extension = extname(name).toLowerCase();
  switch (extension) {
    case ".wav":
      return magic === "RIFF" && bytes.toString("latin1", 8, 12) === "WAVE";
    case ".mp3":
      return magic.startsWith("ID3") || (bytes[0] === 0xff && (bytes[1] & 0xe6) === 0xe2);
    case ".flac":
      return magic === "fLaC";
    case ".opus":
    case ".ogg": {
      if (magic !== "OggS" || !bytes[26]) return false;
      const start = 27 + bytes[26]; // first packet follows the page's segment table
      const codec = bytes.toString("latin1", start, start + 8);
      return (
        codec === "OpusHead" ||
        (extension === ".ogg" &&
          (codec.startsWith("\x01vorbis") || codec.startsWith("\x7fFLAC") || codec === "Speex   "))
      );
    }
    default:
      return false;
  }
}

async function load(): Promise<Stored> {
  const bytes = await read(SETTINGS);
  if (!bytes) return DEFAULTS;
  const file = SettingsFile.parse(JSON.parse(bytes.toString("utf8")));
  return { ...DEFAULTS, ...file, alerts: { ...DEFAULTS.alerts, ...file.alerts } };
}

async function snapshot(settings: Stored): Promise<DesktopSettings> {
  if (settings.audio) {
    const { name, file } = settings.audio;
    const bytes = await read(file).catch((error) => {
      console.error("verify-board: cannot read completion sound", error);
      return null;
    });
    if (bytes && bytes.length <= DESKTOP_AUDIO_LIMIT && matches(name, bytes))
      return { ...settings, audio: { name, base64: bytes.toString("base64") } };
  }
  return { ...settings, audio: null };
}

async function save({ pin, audio, alerts, ...flags }: DesktopUpdate): Promise<Stored> {
  const previous = await load();
  const next = { ...previous, ...flags, alerts: { ...previous.alerts, ...alerts } };
  if (pin) {
    const pinned = new Set(previous.pinned);
    if (pin.pinned) pinned.add(pin.repo);
    else pinned.delete(pin.repo);
    next.pinned = [...pinned];
  }
  let replacement: Buffer | undefined;
  if (audio === null) next.audio = null;
  else if (audio && !isDeepStrictEqual(audio, (await snapshot(previous)).audio)) {
    replacement = Buffer.from(audio.base64, "base64");
    if (
      replacement.length > DESKTOP_AUDIO_LIMIT ||
      replacement.toString("base64") !== audio.base64 ||
      !matches(audio.name, replacement)
    )
      throw new Error("Expected WAV, OGG, MP3, FLAC or Opus audio up to 512 KiB");
    next.audio = {
      name: audio.name,
      file: previous.audio?.file === SOUNDS[0] ? SOUNDS[1] : SOUNDS[0],
    };
  }
  if (isDeepStrictEqual(previous, next)) return previous;
  const json = JSON.stringify(next, null, 2) + "\n";
  if (Buffer.byteLength(json) > DESKTOP_AUDIO_LIMIT) throw new Error("Desktop settings too large");
  await mkdir(DIR, { recursive: true, mode: 0o700 });
  // Stage a new sound in the inactive slot. The JSON rename commits both changes together.
  if (replacement && next.audio) await replace(next.audio.file, replacement);
  await replace(SETTINGS, json);
  if (previous.audio && previous.audio.file !== next.audio?.file) {
    await rm(join(DIR, previous.audio.file), { force: true });
  }
  return next;
}

type Listener = (event: DesktopSettings) => void;

class DesktopPreferences {
  private listeners = new Set<Listener>();
  private latest: DesktopSettings | null = null;
  private pending: Promise<unknown> = Promise.resolve();
  private timer?: NodeJS.Timeout;

  // Queue watcher reads too: an old snapshot must not overtake a newer update.
  private enqueue<T>(work: () => Promise<T>): Promise<T> {
    const result = this.pending.then(work);
    this.pending = result.catch(() => undefined); // the caller receives the original rejection
    return result;
  }

  private publish(event: DesktopSettings) {
    if (!this.listeners.size || isDeepStrictEqual(this.latest, event)) return;
    this.latest = event;
    for (const listener of this.listeners) listener(event);
  }

  private refresh = () => {
    void this.enqueue(async () => this.publish(await snapshot(await load()))).catch((error) => {
      console.error("verify-board: cannot read desktop settings", error);
      if (!this.latest) this.publish(DEFAULTS);
    });
  };

  private changed = () => {
    clearTimeout(this.timer);
    this.timer = setTimeout(this.refresh, 60);
  };

  subscribe(listener: Listener): () => void {
    this.listeners.add(listener);
    if (this.listeners.size === 1) {
      // Stat watches survive atomic renames, missing files and directory recreation.
      for (const file of FILES)
        watchFile(join(DIR, file), { interval: 500, persistent: false }, this.changed);
      this.refresh();
    } else if (this.latest) listener(this.latest);
    return () => {
      this.listeners.delete(listener);
      if (!this.listeners.size) this.stop();
    };
  }

  update(patch: DesktopUpdate) {
    return this.enqueue(async () => {
      const settings = await save(patch);
      if (this.listeners.size) this.publish(await snapshot(settings));
      return { ok: true } as const;
    });
  }

  stop() {
    clearTimeout(this.timer);
    for (const file of FILES) unwatchFile(join(DIR, file), this.changed);
    this.listeners.clear();
    this.latest = null;
  }
}

export const desktopPreferences = new DesktopPreferences();
