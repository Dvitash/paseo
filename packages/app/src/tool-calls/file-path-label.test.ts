import { describe, expect, it } from "vitest";

import { formatFilePathLabel } from "./file-path-label";

describe("formatFilePathLabel", () => {
  it("puts the file name first and shortens the home folder", () => {
    expect(
      formatFilePathLabel(
        "/home/dvitash/.omp/antigravity-cli/gemini/6862/conversation.json",
        "/tmp",
      ),
    ).toEqual({ name: "conversation.json", location: "~/.omp/antigravity-cli/gemini/6862" });
    expect(formatFilePathLabel("/Users/dvi/notes.md", undefined)).toEqual({
      name: "notes.md",
      location: "~",
    });
  });

  it("drops the cwd and leaves a file at its root without a location", () => {
    expect(formatFilePathLabel("/repo/src/app.ts", "/repo")).toEqual({
      name: "app.ts",
      location: "src",
    });
    expect(formatFilePathLabel("/repo/package.json", "/repo")).toEqual({ name: "package.json" });
  });

  it("keeps omp line selectors on the name", () => {
    expect(formatFilePathLabel("/repo/src/app.ts:50-80", "/repo")?.name).toBe("app.ts:50-80");
    expect(formatFilePathLabel("/repo/a.ts:5-16,960-973:raw", "/repo")?.name).toBe(
      "a.ts:5-16,960-973:raw",
    );
    expect(formatFilePathLabel("/repo/a.ts:raw:2+4", "/repo")?.name).toBe("a.ts:raw:2+4");
    expect(formatFilePathLabel("/repo/a.ts:-60", "/repo")?.name).toBe("a.ts:-60");
  });

  it("shows offset and limit as a line range", () => {
    expect(formatFilePathLabel("/repo/a.ts", "/repo", { offset: 10, limit: 5 })?.name).toBe(
      "a.ts:10-14",
    );
    expect(formatFilePathLabel("/repo/a.ts", "/repo", { offset: 10 })?.name).toBe("a.ts:10-");
    expect(formatFilePathLabel("/repo/a.ts", "/repo", { limit: 20 })?.name).toBe("a.ts:1-20");
  });

  it("names a folder read by its last segment", () => {
    expect(formatFilePathLabel("/repo/src/", "/repo")).toEqual({ name: "src" });
    expect(formatFilePathLabel("/etc", undefined)).toEqual({ name: "etc", location: "/" });
  });

  it("splits Windows paths and leaves URLs alone", () => {
    expect(formatFilePathLabel("C:\\work\\app\\main.ts", undefined)).toEqual({
      name: "main.ts",
      location: "C:\\work\\app",
    });
    expect(formatFilePathLabel("skill://roblox-ui/SKILL.md", "/repo")).toBeNull();
    expect(formatFilePathLabel("/", undefined)).toBeNull();
  });
});
