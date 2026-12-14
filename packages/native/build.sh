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
install -m 755 "$root/$profile/paseo-native" "$next/paseo-native"
install -m 644 design.json "$next/design.json"
if [[ -n ${BUNDLE_NODE:-} && ! $BUNDLE_NODE -ef $output/node ]]; then
  install -m 755 "$BUNDLE_NODE" "$next/node"
  install -m 644 "${NODE_LICENSE:?Set NODE_LICENSE when bundling Node}" "$next/NODE-LICENSE"
fi
# Never truncate a running executable. Publish the runtime ID last, and keep
# design.json out of it so a palette change doesn't relaunch the desktop.
mv -f "$next"/* "$output/"
(
  cd "$output"
  files=(paseo-native bridge.mjs)
  if [[ -f node ]]; then files+=(node); fi
  sha256sum "${files[@]}" | sha256sum | cut -d' ' -f1 > "$next/runtime.sha256"
  mv -f "$next/runtime.sha256" .
)
printf 'Run %s/paseo-native with PASEO_URL set to the daemon WebSocket URL.\n' "$output"
