// One file explorer per connection: the open folder's tree and file previews.
const explorers = new WeakMap();
const previewBytes = 4 * 1024 * 1024;

async function preview(client, view, { path }) {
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

export async function handleExplorer(client, message, emit) {
  const { type, token, cwd, path = ".", request } = message;
  let view = explorers.get(client);
  const send = (kind, fields) => {
    if (explorers.get(client) === view)
      emit({ type: `explorer.${kind}`, token, request, ...fields });
  };
  try {
    if (type === "explorer.open") {
      view = { cwd, token };
      explorers.set(client, view);
      await directory(client, view, path, send);
    } else if (type === "explorer.close") {
      explorers.delete(client);
    } else if (!view || token !== view.token) {
      return;
    } else if (type === "explorer.directory") {
      await directory(client, view, path, send);
    } else if (type === "explorer.preview") {
      send("preview", await preview(client, view, message));
    }
  } catch (error) {
    const notice = error instanceof Error ? error.message : String(error);
    send(type === "explorer.open" ? "directory" : type.slice("explorer.".length), {
      path,
      notice,
    });
  }
}
