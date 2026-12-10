#!/usr/bin/env bash
# Build this Paseo fork from source and install it as a global npm-style CLI/daemon.
#
# Usage: scripts/spark/install.sh [--skip-ci] [prefix]
#   prefix     install prefix (default: ~/.local/opt/paseo-own); the CLI lands in <prefix>/bin/paseo
#   --skip-ci  reuse the existing node_modules instead of running `npm ci`
#
# `paseo --version` reports <cli version>-own.g<short sha>[.dirty], e.g. 0.20.3-own.g8fab1484.
# Only @getpaseo/cli carries that stamp. The daemon and its web UI keep the upstream base version, so
# upstream apps of the same release see no version mismatch (and offer no "update daemon" button),
# and the daemon refuses npm self-update because the CLI and daemon versions differ.
# Stamps live in the package.json files only for the build and are restored on exit.
# This script never starts, stops or reconfigures a running daemon.
set -euo pipefail

usage() {
  sed -n '2,9p' "$0" | sed 's/^# \{0,1\}//'
  exit "${1:-1}"
}

skip_ci=0
prefix=""
while [ $# -gt 0 ]; do
  case "$1" in
    --skip-ci) skip_ci=1 ;;
    -h | --help) usage 0 ;;
    -*) usage ;;
    *)
      [ -z "$prefix" ] || usage
      prefix="$1"
      ;;
  esac
  shift
done
prefix="${prefix:-$HOME/.local/opt/paseo-own}"
mkdir -p "$prefix"
prefix="$(cd "$prefix" && pwd)"

if [ -x "$HOME/.local/opt/node/bin/node" ]; then
  export PATH="$HOME/.local/opt/node/bin:$PATH"
fi

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$repo"

# Packages published to npm, in dependency order (mirrors scripts/publish-release-packages.mjs).
packages=(highlight relay protocol client plugin server cli)

base_version="$(node -p 'require("./packages/cli/package.json").version.split("-")[0]')"
sha="$(git rev-parse --short=8 HEAD)"
version="${base_version}-own.g${sha}"
if [ -n "$(git status --porcelain --untracked-files=no)" ]; then
  version="${version}.dirty"
fi
packs="$prefix/share/paseo-own/packs"

echo "==> Paseo fork build $version -> $prefix"

if [ "$skip_ci" -eq 0 ]; then
  echo "==> npm ci"
  npm ci
  # npm 11 skips dependency install scripts unless approved; these three are needed at runtime/build.
  npm rebuild esbuild node-pty msgpackr-extract
fi

# Back up the manifests this script edits and restore them however it exits.
backup="$(mktemp -d)"
for name in "${packages[@]}"; do
  mkdir -p "$backup/$name"
  cp "packages/$name/package.json" "$backup/$name/package.json"
done
restore() {
  for name in "${packages[@]}"; do
    cp "$backup/$name/package.json" "packages/$name/package.json"
  done
  rm -rf "$backup"
}
trap restore EXIT

# Stamp the CLI version (the CLI build bakes it in) and point internal @getpaseo/* dependencies at
# the sibling tarballs, so a global install of the CLI tarball resolves them locally, nested under
# @getpaseo/cli like the npm release.
echo "==> Stamping @getpaseo/cli $version"
node -e '
  const fs = require("node:fs");
  const [packs, version, ...names] = process.argv.slice(1);
  const manifests = new Map(
    names.map((name) => [name, JSON.parse(fs.readFileSync(`packages/${name}/package.json`, "utf8"))]),
  );
  manifests.get("cli").version = version;
  const tarball = (name) => `file:${packs}/getpaseo-${name}-${manifests.get(name).version}.tgz`;
  for (const [name, pkg] of manifests) {
    for (const dep of Object.keys(pkg.dependencies ?? {})) {
      const depName = dep.slice("@getpaseo/".length);
      if (dep.startsWith("@getpaseo/") && manifests.has(depName)) {
        pkg.dependencies[dep] = tarball(depName);
      }
    }
    fs.writeFileSync(`packages/${name}/package.json`, `${JSON.stringify(pkg, null, 2)}\n`);
  }
' "$packs" "$version" "${packages[@]}"

echo "==> Building server packages"
npm run build:server
echo "==> Building daemon web UI"
npm run build:daemon-web-ui

echo "==> Packing into $packs"
rm -rf "$packs"
mkdir -p "$packs"
for name in "${packages[@]}"; do
  # Builds already ran above; skip prepack, which would clean and rebuild each package.
  npm pack --ignore-scripts --silent --workspace="@getpaseo/$name" --pack-destination "$packs" >/dev/null
done
ls -1 "$packs"

echo "==> Installing @getpaseo/cli@$version into $prefix"
npm install --global --prefix "$prefix" --no-audit --no-fund \
  --allow-scripts=esbuild,node-pty,msgpackr-extract \
  "$packs/getpaseo-cli-$version.tgz"

installed="$("$prefix/bin/paseo" --version)"
echo "==> Installed: $prefix/bin/paseo --version -> $installed"
if [ "$installed" != "$version" ]; then
  echo "error: expected $version" >&2
  exit 1
fi
