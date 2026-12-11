import { describe, expect, it } from "vitest";
import { findComposerLinks } from "./links";

describe("findComposerLinks", () => {
  it("finds a URL written with its scheme, without trailing punctuation", () => {
    const text = "check this out: https://store.steampowered.com/app/3216520/Sandcastle/.";
    expect(findComposerLinks(text)).toEqual([
      {
        start: 16,
        end: 70,
        url: "https://store.steampowered.com/app/3216520/Sandcastle/",
      },
    ]);
  });

  it("leaves bare domains and file names as text", () => {
    expect(findComposerLinks("see README.md and example.com")).toEqual([]);
  });

  it("finds every link across lines", () => {
    const links = findComposerLinks("a http://a.io\nb mailto:me@b.io");
    expect(links.map((link) => link.url)).toEqual(["http://a.io", "mailto:me@b.io"]);
  });
});
