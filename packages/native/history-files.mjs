import { createWriteStream } from "node:fs";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { extname, join, posix, win32 } from "node:path";
import { pipeline } from "node:stream/promises";
import { isRelayClientWebSocketUrl } from "@getpaseo/protocol/daemon-endpoints";
import { parseLocalImagePath } from "@getpaseo/protocol/path-utils";
import { getMimeTypeFromPath } from "../app/src/attachments/file-types.ts";
import {
  FILE_UPLOAD_MAX_BYTES,
  IMAGE_UPLOAD_MAX_BYTES,
} from "../app/src/attachments/upload-limit.ts";

// Uploaded files must come from a user row. Tool images use the daemon's
// content-addressed attachment directory, not arbitrary markdown file paths.
const uploads = new Map();

function providerImage(source) {
  const parsed = parseLocalImagePath(source);
  if (!parsed || !["posix", "drive"].includes(parsed.kind)) return;
  const path = parsed.path;
  if (path.length > 4096 || /[\p{Cc}\\]/u.test(path) || path !== posix.normalize(path)) return;
  const match =
    /\/paseo-attachments(?:-[\w-]+)?\/(?:user-\d+\/)?([a-f0-9]{64}\.(?:png|jpe?g|webp|gif|bmp|tiff?|bin))$/.exec(
      path,
    );
  if (!match) return;
  return { path, fileName: match[1], size: 0, mimeType: "image/*", provider: true };
}

function uploadPath(path) {
  if (!path || path.length > 4096 || /[\p{Cc}]/u.test(path)) return;
  const fs = /^[a-z]:\\/i.test(path) ? win32 : posix;
  if (!fs.isAbsolute(path) || fs.normalize(path) !== path || path.endsWith(fs.sep)) return;
  const dir = fs.dirname(path);
  const id = fs.basename(dir);
  const fileName = fs.basename(path);
  if (fs.basename(fs.dirname(dir)) !== "uploads" || !/^upload_[\w-]+$/.test(id)) return;
  if (!fileName || /[\\/]/.test(fileName) || Buffer.byteLength(fileName) > 255) return;
  return { id, fileName, path };
}

function validUpload(file) {
  const ref = uploadPath(file.path);
  return (
    ref &&
    ref.id === file.id &&
    ref.fileName === file.fileName &&
    Number.isSafeInteger(file.size) &&
    file.size >= 0 &&
    file.size <= FILE_UPLOAD_MAX_BYTES &&
    /^[^\s/]+\/[^\r\n]+$/.test(file.mimeType) &&
    file.mimeType.length <= 255
  );
}

// Image numbers follow the provider's image stream; documents have their own
// numbered paths. Rust offsets, like JS string indices, count UTF-16 units.
function inlineFiles(text, refs, files, spawn = false) {
  if (!refs?.length) return { text };
  let images = 0;
  let documents = 0;
  const labels = files.map((file) => {
    // verify's paseo_prompt sends only IMAGE_EXTS as native images.
    const image = spawn
      ? /^\.(?:png|jpe?g|gif|webp)$/i.test(extname(file.path))
      : file.role === "image";
    return image ? `Image ${++images}` : `File ${++documents}`;
  });
  let body = "";
  let start = 0;
  for (const [offset, index] of refs) {
    const label = labels[index].toLowerCase();
    const name = label.startsWith("file") ? `: ${files[index].fileName}` : "";
    body += `${text.slice(start, offset)}<${label}${name}>`;
    start = offset;
  }
  return { text: body + text.slice(start), labels };
}

// submittedPromptText keeps ordinary text and item.images, but not document
// blocks. Keep the document paths in a trailer we can recover on reload.
export function withHistoryFiles(text, attachments, refs) {
  if (!attachments?.length) return { text, attachments };
  const message = inlineFiles(text, refs, attachments);
  const parts = [message.text?.trim()];
  const rest = [];
  for (const [index, file] of attachments.entries()) {
    if (file.type !== "uploaded_file" || file.role === "image" || !validUpload(file)) {
      rest.push(file);
      continue;
    }
    const label = message.labels?.[index].toLowerCase() ?? "file";
    parts.push(
      `Uploaded ${label}: ${file.fileName}\nPath: ${file.path}\nMIME: ${file.mimeType}\nSize: ${file.size} bytes`,
    );
  }
  if (parts.length === 1) return { text: message.text, attachments };
  return { text: parts.filter(Boolean).join("\n\n"), attachments: rest.length ? rest : undefined };
}

// Only spawn accepts a files array. The other board actions are text-only.
export function withBoardFiles({ files: _files, refs, ...action }, uploaded) {
  const spawn = action.op === "spawn";
  const field = spawn || action.op === "chat" ? "text" : "note";
  const { text, labels } = inlineFiles(action[field], refs, uploaded, spawn);
  const lines = [text];
  for (const [index, file] of uploaded.entries()) {
    const label = labels?.[index] ?? (file.role === "image" ? "Image" : "File");
    if (spawn && (!labels || label.startsWith("Image"))) continue;
    lines.push(`(${label}: ${file.path})`);
  }
  action[field] = lines.join("\n");
  if (spawn) action.files = uploaded.map((file) => file.path);
  return action;
}

// Also recognize verify-board's pastedFileLines, which don't include byte counts.
function popUpload(lines) {
  const single = /^\((?:Image|File)(?: \d+)?: (.+)\)$/.exec(lines.at(-1));
  if (single) {
    const ref = uploadPath(single[1]);
    if (!ref) return;
    lines.pop();
    return { ...ref, mimeType: getMimeTypeFromPath(ref.fileName), size: 0 };
  }
  const size = /^Size: (\d+) bytes$/.exec(lines.at(-1));
  if (!size || !lines.at(-3)?.startsWith("Path: ") || !lines.at(-2)?.startsWith("MIME: ")) return;
  const ref = uploadPath(lines.at(-3).slice(6));
  if (!ref || /^Uploaded file(?: \d+)?: (.+)$/.exec(lines.at(-4))?.[1] !== ref.fileName) return;
  const file = { ...ref, mimeType: lines.at(-2).slice(6), size: Number(size[1]) };
  if (!validUpload(file)) return;
  lines.length -= 4;
  return file;
}

// Only replace references backed by an attachment. Literal examples in
// ordinary messages must survive, and providers still receive the original.
function displayReferences(text, files, parts) {
  if (!files.length || !text.includes("<")) return text;
  const images = files.filter(
    (file) => file.role === "image" || file.mimeType?.startsWith("image/"),
  );
  let start = 0;
  const result = text.replace(
    /<image (\d+)>|<file (\d+): ([^>]+)>/g,
    (raw, image, file, name, offset) => {
      const entry = image ? images[Number(image) - 1] : files.find((f) => f.fileName === name);
      if (!entry) return raw;
      const label = image ? `Image ${image}` : `File ${file}`;
      parts?.push({ before: text.slice(start, offset), id: entry.id, label });
      start = offset + raw.length;
      return `[${label}]`;
    },
  );
  if (parts?.length) parts.push({ before: text.slice(start) });
  return result;
}

function splitUploads(text) {
  if (text.includes("/uploads/upload_") || text.includes("\\uploads\\upload_")) {
    const lines = text.trimEnd().split(/\r?\n/);
    const parsed = [];
    for (let file = popUpload(lines); file; file = popUpload(lines)) {
      parsed.push(file);
      while (lines.at(-1) === "") lines.pop();
    }
    if (parsed.length) return { text: lines.join("\n"), documents: parsed.toReversed() };
  }
  return { text, documents: [] };
}

export function queuePreview(item) {
  const { text, documents } = splitUploads(item.text);
  return displayReferences(text, [...(item.attachments ?? []), ...documents]);
}

export function userMessage(item) {
  const { text, documents } = splitUploads(item.text);
  const files = [];
  const add = ({ id, fileName, mimeType, size, path }) => {
    const file = Object.freeze({ id, fileName, mimeType, size, path });
    uploads.delete(path);
    uploads.set(path, file);
    if (uploads.size > 8192) uploads.delete(uploads.keys().next().value);
    if (!files.some((entry) => entry.path === path)) files.push(file);
  };
  for (const image of item.images ?? []) if (validUpload(image)) add(image);
  for (const document of documents) add(document);
  const parts = [];
  return { kind: "user", text: displayReferences(text, files, parts), files, parts };
}

async function download(core, file, path, signal) {
  const cwd = file.path.startsWith("/") ? "/" : win32.parse(file.path).root;
  const limit = file.mimeType.startsWith("image/") ? IMAGE_UPLOAD_MAX_BYTES : FILE_UPLOAD_MAX_BYTES;
  if (file.size > limit) throw new Error("Attachment exceeds the upload limit");
  const endpoint = process.env.PASEO_URL || "ws://127.0.0.1:6767/ws";
  // SDK readFile assembles the complete buffer. Stream larger direct-daemon
  // downloads to disk instead; a relay only has the session binary channel.
  if (
    file.provider ||
    (file.size && file.size <= 8 * 1024 ** 2) ||
    isRelayClientWebSocketUrl(endpoint)
  ) {
    const cap = Math.min(limit, file.size || 64 * 1024 ** 2, 64 * 1024 ** 2);
    if (file.size > cap) throw new Error("Relay downloads are limited to 64 MB");
    const { bytes, size } = await core.readFile(cwd, file.path, undefined, cap);
    if (bytes.byteLength !== size || (file.size && size !== file.size))
      throw new Error("Incomplete attachment");
    await writeFile(path, bytes, { flag: "wx", mode: 0o600, signal });
    return size;
  }
  const { token, error, size } = await core.requestDownloadToken(cwd, file.path);
  if (!token || error) throw new Error(error || "Attachment unavailable");
  if (size == null || size > limit || (file.size && file.size !== size))
    throw new Error("Attachment size changed");
  const url = new URL("/api/files/download", endpoint);
  url.protocol = url.protocol === "wss:" ? "https:" : "http:";
  url.searchParams.set("token", token);
  const response = await fetch(url, {
    redirect: "error",
    signal: AbortSignal.any([signal, AbortSignal.timeout(300_000)]),
  });
  if (
    !response.ok ||
    response.headers.has("content-encoding") ||
    response.headers.get("content-length") !== String(size)
  ) {
    await response.body?.cancel();
    throw new Error(`Attachment download failed (HTTP ${response.status})`);
  }
  const out = createWriteStream(path, { flags: "wx", mode: 0o600 });
  await pipeline(response.body, out, { signal });
  if (out.bytesWritten !== size) throw new Error("Incomplete attachment");
  return size;
}

export function installHistoryFiles(core, emit) {
  const controller = new AbortController();
  const { signal } = controller;
  const pending = new Map();
  const cache = new Map();
  let bytes = 0;
  let tail = Promise.resolve();
  const remove = (entry) => rm(entry.dir, { recursive: true, force: true });

  async function load(file) {
    signal.throwIfAborted();
    const dir = await mkdtemp(join(tmpdir(), "paseo-attachment-"));
    const path = join(dir, file.fileName);
    try {
      const size = await download(core, file, path, signal);
      while (cache.size >= 512 || bytes + size > 2 * FILE_UPLOAD_MAX_BYTES) {
        const [key, oldest] = cache.entries().next().value;
        cache.delete(key);
        bytes -= oldest.size;
        await remove(oldest);
      }
      cache.set(file.path, { path, dir, size });
      bytes += size;
      return path;
    } catch (error) {
      await remove({ dir });
      throw error;
    }
  }

  function resolve(ref) {
    const file = ref?.source ? providerImage(ref.source) : uploads.get(ref?.path);
    if (!file || file.id !== ref.id) throw new Error("Unknown attachment");
    const cached = cache.get(file.path);
    if (cached) {
      cache.delete(file.path);
      cache.set(file.path, cached);
      return cached.path;
    }
    if (pending.has(file.path)) return pending.get(file.path);
    if (pending.size >= 256) throw new Error("Too many pending attachments");
    // Never hold a burst of simultaneous readFile buffers in the bridge.
    const task = tail.then(() => load(file));
    pending.set(file.path, task);
    const done = () => pending.delete(file.path);
    tail = task.then(done, done);
    return task;
  }

  async function handle({ type, id, key, file }) {
    if (type !== "attachment.fetch" || signal.aborted) return;
    const event = { type: "attachment.file", id, key, path: "" };
    try {
      event.path = await resolve(file);
    } catch (cause) {
      event.error = cause instanceof Error ? cause.message : String(cause);
    }
    if (!signal.aborted) emit(event);
  }

  async function close() {
    controller.abort();
    uploads.clear();
    await tail;
    await Promise.all(Array.from(cache.values(), remove));
    cache.clear();
  }

  return { handle, close };
}
