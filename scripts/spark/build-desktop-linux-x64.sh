#!/usr/bin/env bash
# Cross-build the Linux x86_64 desktop AppImage of this fork on an arm64 host (Spark).
#
# Usage: scripts/spark/build-desktop-linux-x64.sh
# Output: packages/desktop/release/Paseo-x86_64.AppImage
#
# The desktop app bundles its own UI and daemon, so fork UI changes only reach the laptop through
# a fork build. npm only installs native packages for the host arch, so the x64 variants the
# bundled daemon loads at runtime (sherpa-onnx, esbuild, msgpackr-extract, ...) are fetched from
# package-lock.json first. Electron itself is downloaded for x64 by electron-builder; node-pty
# ships an x64 prebuild. The packaged-app smoke test is skipped for a cross-arch build.
# Updates point at Dvitash/paseo releases, so the fork app never auto-updates to upstream.
# Run scripts/spark/install.sh (or npm ci) first so node_modules matches package-lock.json.
set -euo pipefail

if [ -x "$HOME/.local/opt/node/bin/node" ]; then
  export PATH="$HOME/.local/opt/node/bin:$PATH"
fi

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$repo"

echo "==> Fetching linux-x64 runtime packages from package-lock.json"
fetch="$(mktemp -d)"
cleanup() {
  if [ -d "$fetch/msgpackr-extract-build" ]; then
    mv "$fetch/msgpackr-extract-build" node_modules/msgpackr-extract/build
  fi
  rm -rf "$fetch"
}
trap cleanup EXIT
node -e '
  const lock = require("./package-lock.json");
  for (const [path, entry] of Object.entries(lock.packages)) {
    if (entry.dev || !entry.cpu?.includes("x64") || !entry.os?.includes("linux")) continue;
    // Website-only tooling, and Claude Code binaries the desktop after-pack step deletes anyway.
    if (path.startsWith("packages/website/") || /workerd|claude-agent-sdk/.test(path)) continue;
    const name = path.slice(path.lastIndexOf("node_modules/") + "node_modules/".length);
    console.log(`${path} ${name}@${entry.version}`);
  }
' | while read -r path spec; do
  if [ -f "$path/package.json" ]; then
    continue
  fi
  echo "    $spec -> $path"
  tarball="$(cd "$fetch" && npm pack --silent "$spec")"
  mkdir -p "$path"
  tar -xzf "$fetch/$tarball" -C "$path" --strip-components=1
done

# `npm rebuild msgpackr-extract` compiles a host (arm64) build/Release/extract.node, which
# node-gyp-build would load in the x64 app instead of the x64 @msgpackr-extract prebuild. Keep it
# out of the package while building; the host needs it back (there is no arm64 glibc prebuild).
if [ -d node_modules/msgpackr-extract/build ]; then
  mv node_modules/msgpackr-extract/build "$fetch/msgpackr-extract-build"
fi

echo "==> Building desktop AppImage (linux x64)"
npm run build:desktop -- --publish never --linux AppImage --x64 \
  -c.publish.owner=Dvitash -c.publish.repo=paseo

ls -lh packages/desktop/release/*.AppImage
