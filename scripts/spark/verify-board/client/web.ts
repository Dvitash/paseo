// The web document where there is one (web and desktop clients), typed by hand: the plugin
// builds without the DOM lib, and native clients have no document.

export interface WebKeyEvent {
  key: string;
}

export interface WebFile {
  name: string;
  type: string;
  arrayBuffer(): Promise<ArrayBuffer>;
}

export interface WebClipboard {
  files: ArrayLike<WebFile>;
  getData(format: string): string;
}

export interface WebPasteEvent {
  clipboardData: WebClipboard | null;
  preventDefault(): void;
}

interface WebEvents {
  keydown: WebKeyEvent;
  paste: WebPasteEvent;
}

interface WebDocument {
  addEventListener<K extends keyof WebEvents>(type: K, listener: (e: WebEvents[K]) => void): void;
  removeEventListener<K extends keyof WebEvents>(
    type: K,
    listener: (e: WebEvents[K]) => void,
  ): void;
}

const webGlobal: typeof globalThis & { document?: WebDocument } = globalThis;

export const webDocument: WebDocument | null = webGlobal.document ?? null;

// Listens on the document while mounted; returns the cleanup for a useEffect.
export function listen<K extends keyof WebEvents>(
  type: K,
  listener: (e: WebEvents[K]) => void,
): (() => void) | undefined {
  const doc = webDocument;
  if (!doc) return undefined;
  doc.addEventListener(type, listener);
  return () => doc.removeEventListener(type, listener);
}
