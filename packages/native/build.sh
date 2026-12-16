#!/usr/bin/env bash
# Build from the checkout's SDK. Does not install or restart the desktop or daemon.
set -euo pipefail
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:$PATH"
target=${1:-$(rustc -vV | awk '/^host:/ {print $2}')}
host=$(rustc -vV | awk '/^host:/ {print $2}')
profile=${PROFILE:-release}
output="$PWD/dist/$target"
if [[ ! -e ../client/dist/index.js ]]; then
  (cd ../.. && npm run build:client)
fi
mkdir -p "$output"
next=$(mktemp -d "$output/.next.XXXXXXXX")
trap 'rm -rf -- "$next"' EXIT
../../node_modules/.bin/esbuild bridge.mjs --bundle --platform=node --format=esm --target=node22 \
  --loader:.ogg=base64 \
  --banner:js='import {createRequire as nodeRequire} from "node:module"; const require = nodeRequire(import.meta.url);' \
  --outfile="$next/bridge.mjs"
args=()
root=${CARGO_TARGET_DIR:-target}
exe=
case $target in
  *-windows-*)
    # Cross build only (windows/rustc-wrapper explains the shaders). BUNDLE_MPV
    # optionally ships libmpv-2.dll for video playback.
    exe=.exe
    export RUSTC_WRAPPER="$PWD/windows/rustc-wrapper"
    export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=${CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER:-x86_64-w64-mingw32-gcc}
    ;;
esac
if [[ $target != "$host" ]]; then
  args+=(--target "$target")
  root="$root/$target"
fi
case "$profile" in
  release) args+=(--release) ;;
  debug) ;;
  *) echo 'PROFILE must be debug or release' >&2; exit 2 ;;
esac
cargo build --locked "${args[@]}"
install -m 755 "$root/$profile/paseo-native$exe" "$next/paseo-native$exe"
install -m 644 design.json "$next/design.json"
if [[ -n ${BUNDLE_NODE:-} && ! $BUNDLE_NODE -ef $output/node$exe ]]; then
  install -m 755 "$BUNDLE_NODE" "$next/node$exe"
  install -m 644 "${NODE_LICENSE:?Set NODE_LICENSE when bundling Node}" "$next/NODE-LICENSE"
fi
if [[ -n ${BUNDLE_MPV:-} && ! $BUNDLE_MPV -ef $output/libmpv-2.dll ]]; then
  install -m 755 "$BUNDLE_MPV" "$next/libmpv-2.dll"
fi
# Never truncate a running executable. Publish the runtime ID last, and keep
# design.json out of it so a palette change doesn't relaunch the desktop.
mv -f "$next"/* "$output/"
(
  cd "$output"
  files=("paseo-native$exe" bridge.mjs)
  if [[ -f node$exe ]]; then files+=("node$exe"); fi
  if [[ -f libmpv-2.dll ]]; then files+=(libmpv-2.dll); fi
  sha256sum "${files[@]}" | sha256sum | cut -d' ' -f1 > "$next/runtime.sha256"
  mv -f "$next/runtime.sha256" .
)
printf 'Run %s/paseo-native%s with PASEO_URL set to the daemon WebSocket URL.\n' "$output" "$exe"
