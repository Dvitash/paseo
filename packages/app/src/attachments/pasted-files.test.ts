import { describe, expect, it } from "vitest";
import { pastedFilePaths, pastedFiles } from "./pasted-files";

function clipboard(data: Record<string, string>, files: File[] = []) {
  return { files, getData: (format: string) => data[format] ?? "" };
}

describe("pasted files", () => {
  it("reads file URIs from the URI list, decoding escapes and skipping comments", () => {
    const paths = pastedFilePaths(
      clipboard({
        "text/uri-list":
          "# copied\r\nfile:///home/dvitash/Videos/screen%20recording.mp4\r\nfile:///tmp/notes.txt\r\n",
      }),
    );
    expect(paths).toEqual(["/home/dvitash/Videos/screen recording.mp4", "/tmp/notes.txt"]);
  });

  it("leaves text that is not only file URIs as text", () => {
    expect(pastedFilePaths(clipboard({ "text/plain": "see file:///tmp/a.pdf" }))).toEqual([]);
    expect(
      pastedFilePaths(clipboard({ "text/plain": "file:///tmp/a.pdf\nhttps://example.com" })),
    ).toEqual([]);
  });

  it("takes the clipboard's files on the web and on the desktop app", () => {
    const file = new File(["%PDF"], "report.pdf", { type: "application/pdf" });
    for (const isDesktop of [false, true]) {
      const files = pastedFiles(
        clipboard({ "text/plain": "file:///tmp/other.pdf" }, [file]),
        isDesktop,
      );
      expect(files.map((f) => [f.fileName, f.mimeType])).toEqual([
        ["report.pdf", "application/pdf"],
      ]);
    }
  });

  it("falls back to file URIs pasted as text only on the desktop app", () => {
    const text = clipboard({ "text/plain": "file:///tmp/clip.mp4\n" });
    expect(pastedFiles(text, true).map((f) => f.fileName)).toEqual(["clip.mp4"]);
    expect(pastedFiles(text, false)).toEqual([]);
  });
});
