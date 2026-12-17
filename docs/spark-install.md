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

Once no agents are running (`paseo ls`), run `systemctl --user daemon-reload && systemctl --user restart paseo.service`. To go back to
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
the live provider catalog. Use `verify hub-model SLICE` to check a chat's settings. Add `--model`
or `--thinking` to change settings in place. Add `--prompt TEXT` to continue in that chat after
the change. Paseo queues the prompt behind running work. A provider switch requires a model and prompt.

New chats and slices start with **Auto-routed**. On the first send, the composer shows the
chosen model and thinking level. Follow-ups keep that choice unless you change it.
On Spark, the OMP Jev router chooses a model from the
available subscriptions for the task. Pick a provider and model in the New slice dialog to
override it, or use `verify spawn --provider PROVIDER --model MODEL`. This doesn't change
the orchestrator or existing chats. Installations without the OMP slice router use the OMP default.

After committing, workers run `verify checked SLICE -- COMMAND [ARGS...]` in the
slice worktree with the relevant tests or build. A failed rerun or new commit
invalidates the pass. Compare the result and proof with each requested outcome
before using `verify ready` or `verify_capture`. **Checking** checks the revision,
merge conflicts and required media locally. No model reviews the submission.
Checking and Ready never wake the orchestrator.
Use **Needs changes** to send a Ready card back yourself.

The Spark launcher needs `cc` to build its Linux signal guard on first use. New OMP sessions
block accidental `kill` and `pkill` commands against the agent, its parents and peer agents.
Use the job handle to stop a child. This is not a sandbox: static binaries and programs that
bypass the preloaded library can still send signals.

If an OMP process dies mid-turn, Paseo reopens its session in the same working directory.
It checks for new activity, not just a successful launch. The board alerts the project's
orchestrator and notifies you if two attempts fail. Stop or archive cancels recovery.
An idle session stays idle.

## Build from a separate checkout

To build a commit while the main checkout holds someone's uncommitted work, use a git worktree
and let the script run its own `npm ci` there (no `--skip-ci`). Never symlink `node_modules` from
another checkout: Expo Router then finds no route files and the exported web UI fails with "No routes found".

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
~/.local/opt/paseo-own/bin/paseo ls  # Wait until no agents are running before restarting.
systemctl --user restart paseo.service
```

## Pull an upstream release

```bash
git fetch upstream --tags
git merge v0.20.4            # the upstream release tag
npm ci                       # the lockfile usually changes
scripts/spark/install.sh
```

## Native desktop

The desktop is the Rust/GPUI client in `packages/native`. It connects to a running daemon via
`PASEO_URL`; it neither starts a daemon nor loads the Expo web bundle. For a local build see
[Development](development.md#native-desktop). To deliver a build from Spark to the Linux x86_64
machines, use the Rust x86_64 target, its cross-linker and libraries, and a **Linux x64** Node 22
distribution (not Spark's arm64 Node). Point `NODE_X64` at the unpacked distribution:

```bash
cd ~/Projects/paseo-own
npm run build:client
BUNDLE_NODE="$NODE_X64/bin/node" NODE_LICENSE="$NODE_X64/LICENSE" \
  packages/native/build.sh x86_64-unknown-linux-gnu
scripts/spark/paseo-native-sync stage packages/app/gpui/assets/icon.png
scripts/spark/paseo-native-sync sync             # both, or append legion or daniel-pc
```

`stage` publishes the build from `packages/native/dist/x86_64-unknown-linux-gnu/`, the icon,
launcher, desktop entry and SHA-256 manifest under `~/.local/share/paseo-native-sync/ready`.
If the user timer is enabled, staging alone makes the release available for the next sync.
`sync` uses rsync over noninteractive SSH with strict host key checking. It verifies the files
under each machine's `~/.local` before a running desktop picks up the update. It never opens
a closed app. The launcher uses Spark's tailnet WebSocket endpoint unless `PASEO_URL` is set.

Click the sun or moon beside Help in the sidebar to switch between light and dark mode.
You can also switch in Settings with `Ctrl+,` when the sidebar is hidden.
Paseo remembers the choice with your workspace layout on each device.

Edit `packages/native/design.json` on Spark to change the running desktops without a build.
The path unit syncs it on save. The timer retries missed edits and builds native changes
after you push them to `origin/main` and the native checkout is clean. Run
`scripts/spark/native-release` to build and deliver immediately.

The desktop waits for a pause in typing and for sends and dialogs to finish. It then reopens
on the new build with the same tabs, drafts and scroll positions. The daemon keeps running.
Drafts transfer in memory only. Closing the app manually still discards unsent text.

Ask an OMP chat for an interactive chart or comparison. Desktop renders completed `visual`
fences in assistant replies as offline HTML with inline CSS and scripts. Click inside to
interact, or expand the card for more room. `svg` fences show diagrams. Ordinary `html`
examples and tool output stay as text. The desktop uses the same Chromium installation as
story previews. Web and mobile clients show the fenced source.

To retry offline machines automatically, install the user units on Spark once:

```bash
install -Dm644 -t ~/.config/systemd/user scripts/spark/paseo-native-sync.{service,timer,path}
systemctl --user daemon-reload
systemctl --user enable --now paseo-native-sync.{timer,path}
```

The timer runs about once a minute. Check `journalctl --user -u paseo-native-sync.service` for
`verified` or `unreachable` messages; an offline host is skipped until the next tick.
