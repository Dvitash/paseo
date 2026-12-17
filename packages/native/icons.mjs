// Use the same vectors as the desktop app. No React or icon font at runtime.
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import * as lucide from "lucide-react";
import { build } from "esbuild";

const names = `
  clipboard-check cpu memory-stick activity gpu arrow-down-up
  pin grid-2x2 list bell volume-2 rotate-ccw moon sun
  plus history search calendar-clock settings-2 sliders-horizontal ellipsis-vertical ellipsis
  folder-plus folder-open folder gauge server circle-help settings inbox keyboard panel-left
  panel-right panel-right-open panel-left-open terminal square-terminal columns-2 layout-dashboard
  message-circle message-square copy check check-check x heart plug import archive archive-restore
  chevron-right chevron-down chevron-left chevron-up arrow-up arrow-right arrow-up-right corner-down-left
  file files file-diff file-text file-code file-plus file-minus file-pen file-question
  git-branch git-commit-horizontal git-fork diff upload download paperclip mic audio-lines
  bot brain shield-check loader-circle circle-stop square audio-waveform circle-alert
  chart-no-axes-column chart-column split list-tree list-end list-start wrench hammer
  refresh-cw rotate-cw circle-check play pause trash-2 pencil clock clock-3 book-open
  external-link square-arrow-out-up-right circle-plus eye eye-off list-filter info
  circle-question-mark circle-dot git-merge minus code code-xml text-search expand maximize-2
  layers menu list-filter-plus file-search file-image arrow-down send arrow-left grip repeat circle
`
  .trim()
  .split(/\s+/);
const svg = new Map();
for (const name of new Set(names)) {
  const key = name.replace(/(^|-)([a-z0-9])/g, (_, __, c) => c.toUpperCase());
  const icon = lucide[key];
  if (!icon) throw new Error(`Unknown Lucide icon ${name}`);
  svg.set(name, renderToStaticMarkup(createElement(icon, { strokeWidth: 1.8, color: "black" })));
}
for (const name of ["claude", "codex"]) {
  svg.set(name, readFileSync(`../app/assets/icons/${name}.svg`, "utf8").replaceAll("1em", "24"));
}
svg.set("butterfly", readFileSync("../app/assets/images/butterfly-white.svg", "utf8"));
// The same provider marks as the machine-stats plugin, embedded for offline use.
for (const file of readdirSync("assets/providers").sort()) {
  if (file.endsWith(".svg"))
    svg.set(basename(file, ".svg"), readFileSync(join("assets/providers", file), "utf8"));
}
const logos = await build({
  entryPoints: ["github", "discord", "omp", "pi", "opencode"].map(
    (name) => `../app/src/components/icons/${name}-icon.tsx`,
  ),
  jsx: "automatic",
  bundle: true,
  format: "esm",
  write: false,
  outdir: process.env.OUT_DIR,
  outExtension: { ".js": ".mjs" },
  define: { "process.env.NODE_ENV": '"production"' },
  plugins: [
    {
      name: "svg",
      setup(builder) {
        builder.onResolve({ filter: /^react-native-svg$/ }, () => ({
          path: "svg",
          namespace: "svg",
        }));
        builder.onLoad({ filter: /.*/, namespace: "svg" }, () => ({
          contents: 'export default "svg"; export const Path="path";',
        }));
      },
    },
  ],
});
for (const file of logos.outputFiles) {
  writeFileSync(file.path, file.contents);
  const [component] = Object.values(await import(file.path));
  svg.set(
    basename(file.path, "-icon.mjs"),
    renderToStaticMarkup(createElement(component)).replace(
      /^<svg (?![^>]*xmlns=)/,
      '<svg xmlns="http://www.w3.org/2000/svg" ',
    ),
  );
}
const entries = [...svg].map(
  ([name, data]) => `(${JSON.stringify(name)},r###"${data}"###.as_bytes())`,
);
writeFileSync(join(process.env.OUT_DIR, "icons.rs"), `&[${entries.join(",\n")}]`);
