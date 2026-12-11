import { describe, expect, it } from "vitest";
import { pastedFilePaths, pastedSelectedFiles } from "./pasted-files";

function clipboard(data: Record<string, string>, files: File[] = []) {
  return { files, getData: (format: string) => data[format] ?? "" };
}

describe("pasted files", () => {
  it("reads file-manager copies from the URI list, decoding escapes and skipping comments", () => {
    const paths = pastedFilePaths(
      clipboard({
        "text/uri-list":
          "# copied\r\nfile:///home/dvitash/Videos/screen%20recording.mp4\r\nfile:///tmp/notes.txt\r\n",
      }),
    );
    expect(paths).toEqual(["/home/dvitash/Videos/screen recording.mp4", "/tmp/notes.txt"]);
  });

  it("falls back to plain text when the clipboard has no URI list", () => {
    expect(pastedFilePaths(clipboard({ "text/plain": "file:///tmp/a.pdf" }))).toEqual([
      "/tmp/a.pdf",
    ]);
  });

  it("leaves text that is not only file URIs as text", () => {
    expect(pastedFilePaths(clipboard({ "text/plain": "see file:///tmp/a.pdf" }))).toEqual([]);
    expect(
      pastedFilePaths(clipboard({ "text/plain": "file:///tmp/a.pdf\nhttps://example.com" })),
    ).toEqual([]);
    expect(pastedFilePaths(clipboard({}))).toEqual([]);
  });

  it("takes the clipboard's own files outside the desktop app and file URIs inside it", () => {
    const file = new File(["%PDF"], "report.pdf", { type: "application/pdf" });
    const data = clipboard({ "text/plain": "file:///tmp/clip.mp4" }, [file]);

    expect(pastedSelectedFiles(data, false).map((f) => [f.fileName, f.mimeType])).toEqual([
      ["report.pdf", "application/pdf"],
    ]);
    expect(pastedSelectedFiles(data, true).map((f) => f.fileName)).toEqual(["clip.mp4"]);
  });
});
