// One explorer per connection. Keep the live diff in the SDK process: the UI
// needs the file headers, but only one patch at a time crosses the bridge.
const explorers = new WeakMap();
const previewBytes = 4 * 1024 * 1024;

function stats({ path, additions, deletions }) {
  return { path, additions, deletions };
}

function patch(file) {
  if (!file || file.status === "binary") return { notice: "No text diff available" };
  if (file.status === "too_large") return { notice: "File too large to diff" };
  if (!file.hunks.length) {
    return { notice: file.oldPath ? `Renamed from ${file.oldPath}` : "No text changes" };
  }
  const markers = { add: "+", remove: "-", context: " ", header: "" };
  const lines = [];
  for (const hunk of file.hunks) {
    for (const line of hunk.lines) lines.push(markers[line.type] + line.content);
  }
  return { text: lines.join("\n"), diff: true };
}

async function preview(client, view, { path, sha }) {
  if (sha) return patch((await client.getCommitFileDiff(view.cwd, sha, path)).file);
  if (view.tab === "changes") {
    const file = view.files.find((entry) => entry.path === path);
    return file ? patch(file) : { notice: "This file no longer has changes" };
  }
  const file = await client.readFile(view.cwd, path, undefined, previewBytes);
  if (file.kind === "text") return { text: new TextDecoder().decode(file.bytes) };
  if (file.kind === "image") {
    return { mime: file.mime, image: Buffer.from(file.bytes).toString("base64") };
  }
  return { notice: "Binary file" };
}

async function directory(client, view, path, send) {
  const { entries } = await client.listDirectory(view.cwd, path);
  entries.sort((a, b) => a.kind.localeCompare(b.kind) || a.name.localeCompare(b.name));
  send("directory", {
    path,
    entries: entries.map(({ name, path, kind }) => ({ name, path, kind })),
  });
}

async function changes(client, view, requested, send) {
  const status = await client.getCheckoutStatus(view.cwd);
  if (explorers.get(client) !== view) return;
  if (status.error && status.error.code !== "NOT_GIT_REPO") throw new Error(status.error.message);
  if (!status.isGit) {
    view.notGit = true;
    return send("changes", { notice: "Not a git repository" });
  }

  const modern = client.getLastServerInfoMessage()?.features?.diffSubscription === true;
  const base = modern ? status.comparisonBaseRef : status.baseRef;
  const mode = base ? requested : "uncommitted";
  const repository = { branch: status.currentBranch ?? "HEAD", base, mode };
  view.diff = client.observeDiff({
    cwd: view.cwd,
    base: { kind: "rev", rev: mode === "uncommitted" ? "HEAD" : base },
    head: mode === "base" ? { kind: "rev", rev: "HEAD" } : { kind: "worktree" },
    mergeBase: mode !== "uncommitted",
    ...(modern ? { highlight: false } : {}),
  });
  view.diff.subscribe({
    snapshot(state) {
      if (state.phase === "loading") return;
      if (state.phase === "error") {
        send("changes", { ...repository, notice: state.error.message });
        return;
      }
      view.files = state.files;
      send("changes", {
        ...repository,
        files: state.files.map(stats),
        truncated: state.diffTooLarge,
      });
    },
    update() {},
  });
}

export async function handleExplorer(client, message, emit) {
  const { type, token, cwd, tab, path = ".", request } = message;
  let view = explorers.get(client);
  const send = (kind, fields) => {
    if (explorers.get(client) === view)
      emit({ type: `explorer.${kind}`, token, request, ...fields });
  };
  try {
    if (type === "explorer.open" || type === "explorer.close") {
      const previous = view;
      explorers.delete(client);
      if (type === "explorer.close") return await previous?.diff?.release();
      view = { cwd, tab, token };
      explorers.set(client, view);
      if (previous?.diff) await previous.diff.release();
      if (explorers.get(client) !== view) return;
      if (tab === "files") await directory(client, view, path, send);
      else await changes(client, view, message.mode, send);
    } else if (!view || token !== view.token) {
      return;
    } else if (type === "explorer.directory") {
      await directory(client, view, path, send);
    } else if (type === "explorer.preview") {
      send("preview", await preview(client, view, message));
    } else if (type === "explorer.commits") {
      if (view.notGit) return send("commits", { notice: "Not a git repository" });
      const { commits } = await client.listCheckoutCommits(view.cwd);
      send("commits", {
        commits: commits.map(({ sha, shortSha, subject, authorName, authorDate, files }) => ({
          sha,
          shortSha,
          subject,
          authorName,
          authorDate,
          files: files.map(stats),
        })),
      });
    }
  } catch (error) {
    const notice = error instanceof Error ? error.message : String(error);
    if (type === "explorer.open") send(tab === "files" ? "directory" : "changes", { path, notice });
    else send(type.slice("explorer.".length), { path, notice });
  }
}
