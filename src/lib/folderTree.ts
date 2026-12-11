export interface FolderTreeNode {
  id: string;
  name: string;
  parentId: string | null;
}

export function buildFolderChain<T extends FolderTreeNode>(
  folders: readonly T[],
  folderId: string | null,
): T[] {
  if (!folderId) return [];
  const byId = new Map(folders.map((folder) => [folder.id, folder]));
  const chain: T[] = [];
  const visited = new Set<string>();
  let cursor: string | null = folderId;
  while (cursor && !visited.has(cursor)) {
    visited.add(cursor);
    const folder = byId.get(cursor);
    if (!folder) break;
    chain.unshift(folder);
    cursor = folder.parentId;
  }
  return chain;
}

export function buildFolderLabels<T extends FolderTreeNode>(folders: readonly T[]): Map<string, string> {
  const byId = new Map(folders.map((folder) => [folder.id, folder]));
  const labels = new Map<string, string>();
  const resolve = (folder: T, visiting = new Set<string>()): string => {
    const cached = labels.get(folder.id);
    if (cached) return cached;
    if (visiting.has(folder.id)) return folder.name;
    visiting.add(folder.id);
    const parent = folder.parentId ? byId.get(folder.parentId) : undefined;
    const label = parent ? `${resolve(parent, visiting)} / ${folder.name}` : folder.name;
    labels.set(folder.id, label);
    return label;
  };
  for (const folder of folders) resolve(folder);
  return labels;
}

export function folderDescendants<T extends Pick<FolderTreeNode, "id" | "parentId">>(
  folders: readonly T[],
  rootId: string,
): Set<string> {
  const children = new Map<string, string[]>();
  for (const folder of folders) {
    if (!folder.parentId) continue;
    const ids = children.get(folder.parentId) ?? [];
    ids.push(folder.id);
    children.set(folder.parentId, ids);
  }
  const descendants = new Set<string>();
  const queue = [...(children.get(rootId) ?? [])];
  while (queue.length) {
    const id = queue.shift();
    if (!id || descendants.has(id)) continue;
    descendants.add(id);
    queue.push(...(children.get(id) ?? []));
  }
  return descendants;
}
