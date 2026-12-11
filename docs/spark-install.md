# Installing this fork on Spark

This fork (`Dvitash/paseo`) is built from source and installed as a global npm-style CLI and
daemon under `~/.local/opt/paseo-own`. It takes the place of the npm `@getpaseo/cli` install in
`~/.local/opt/paseo-upstream`.

## Install

```bash
scripts/spark/install.sh                                # prefix ~/.local/opt/paseo-own
scripts/spark/install.sh ~/.local/opt/paseo-own-staging # any other prefix
scripts/spark/install.sh --skip-ci                      # keep the current node_modules
```

The script:

1. runs `npm ci`, then `npm rebuild esbuild node-pty msgpackr-extract` (npm 11 skips dependency
   install scripts unless they are approved),
2. builds the server packages (`npm run build:server`) and the daemon web UI
   (`npm run build:daemon-web-ui`, copied into `packages/server/dist/server/web-ui`),
3. packs `highlight relay protocol client plugin server cli` with `npm pack` into
   `<prefix>/share/paseo-own/packs`,
4. installs the CLI tarball with `npm install --global --prefix <prefix>`. Its internal
   `@getpaseo/*` dependencies point at the sibling tarballs, so they install nested under
   `@getpaseo/cli`, as in the npm release.

It never starts, stops or reconfigures a running daemon.

`paseo --version` prints `<version>-own.g<short sha>`, with `.dirty` appended when tracked files
had uncommitted changes. Only the CLI carries this stamp. The daemon and its web UI keep the
upstream version (for example `0.20.3`). As a result:

- upstream apps of the same release see no version mismatch and show no "Update daemon" button;
- the daemon refuses npm self-update, because its version differs from the global CLI version, so
  an app can never replace the fork with the npm release.

The stamp exists only in the build output. The script restores the `package.json` files it edits
when it exits.

## Run it as the system daemon

The user unit `paseo.service` runs the daemon from a drop-in. To switch it to the fork, put this
in `~/.config/systemd/user/paseo.service.d/95-own.conf`:

```ini
[Service]
ExecStart=
ExecStart=/home/dvitash/.local/opt/paseo-own/bin/paseo daemon run --home /home/dvitash/.paseo
```

Then run `systemctl --user daemon-reload && systemctl --user restart paseo.service`. To go back to
upstream, delete the file and run the same commands.

## Projects board

The board plugin, orchestrator and slice commands run directly from `scripts/spark` in this checkout.
Install the fork first. On Spark, use the same account that owns the worktrees and the daemon.

```bash
cd ~/Projects/paseo-own
npm ci --prefix scripts/spark/verify-board --ignore-scripts
ln -sfn "$PWD/scripts/spark/verify" "$HOME/.local/bin/verify"
cli="$HOME/.local/opt/paseo-own/bin/paseo"
"$cli" daemon config set agents.providers.omp.command "[\"$PWD/scripts/spark/paseo-omp\"]"
"$cli" daemon reload
"$cli" plugin install "$PWD/scripts/spark/verify-board"
```

The plugin finds the board watcher beside the real `verify` executable. Keep the symlink pointed
at this checkout. Reload the plugin with `"$cli" plugin reload verify-board` after changing plugin
code. Existing OMP hubs load extension changes on their next session reload. Keep the existing
OMP workflow tools installed for slice creation. Worktrees and board data stay under `~/worktrees`.

From a project checkout, run `verify hub-digest` to see its open slices and `verify hub-models` for
the live provider catalog. Use `verify hub-model SLICE` to check a chat's settings. A provider
switch starts a turn and requires a continuation prompt.

## Build from a separate checkout

To build a commit while the main checkout holds someone's uncommitted work, use a git worktree
and let the script run its own `npm ci` there (no `--skip-ci`). Never symlink `node_modules` from
another checkout: Expo Router then finds no route files and the exported web UI and desktop app
fail with "No routes found".

## Try a build without touching the live daemon

```bash
scripts/spark/install.sh ~/.local/opt/paseo-own-staging
PASEO_LISTEN=127.0.0.1:6779 PASEO_WEB_UI_ENABLED=true \
  ~/.local/opt/paseo-own-staging/bin/paseo daemon run --home "$(mktemp -d)"
curl http://127.0.0.1:6779/api/health   # {"status":"ok",...}; the web UI is at http://127.0.0.1:6779/
```

## Update

```bash
git pull                     # or check out the commit you want
scripts/spark/install.sh
systemctl --user restart paseo.service
```

## Pull an upstream release

```bash
git fetch upstream --tags
git merge v0.20.4            # the upstream release tag
npm ci                       # the lockfile usually changes
scripts/spark/install.sh
```

## Desktop app (Linux x86_64)

The desktop app does not load its UI from the daemon. It bundles the web app
(`packages/app/dist`, as `resources/app-dist`, served over its `paseo://` scheme) and its own
daemon. The upstream AppImage therefore never shows fork UI changes, even when it connects to the
fork daemon. To get them, build the fork AppImage on Spark:

```bash
scripts/spark/build-desktop-linux-x64.sh
# -> packages/desktop/release/Paseo-x86_64.AppImage
```

The build cross-compiles from arm64: electron-builder downloads x64 Electron, node-pty ships an
x64 prebuild, and the script first fetches the other x64 native packages the bundled daemon needs
(sherpa-onnx, esbuild, msgpackr-extract) from `package-lock.json`. Its update feed points at
`Dvitash/paseo` releases, so the fork app does not auto-update to upstream. The packaged-app smoke
test only runs on a same-arch build, so start the AppImage on the laptop to check it.
