import type { Definition, Nodes } from "mdast";

/** Every reference definition in `nodes`, the first one per label: the one Markdown resolves a reference to. */
export function collectDefinitions(
  nodes: readonly Nodes[],
  definitions = new Map<string, Definition>(),
): Map<string, Definition> {
  for (const node of nodes) {
    if (node.type === "definition" && !definitions.has(node.identifier))
      definitions.set(node.identifier, node);
    if ("children" in node) collectDefinitions(node.children, definitions);
  }
  return definitions;
}

/**
 * `definitions` as Markdown source, to prepend to each fragment of a split document so a reference
 * on one side of a cut resolves against a definition on the other. Empty without definitions.
 */
export function definitionsSource(definitions: Iterable<Definition>): string {
  return [...definitions]
    .map((node) => {
      const label = node.identifier.replace(/[\\[\]]/g, "\\$&");
      const url = node.url.replace(/[\\<>]/g, "\\$&");
      const title = node.title ? ` "${node.title.replace(/[\\"]/g, "\\$&")}"` : "";
      return `[${label}]: <${url}>${title}`;
    })
    .join("\n");
}
