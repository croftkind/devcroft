import { Button } from "../ui";
import { token, View, signal, type ViewRef } from "nsh";
import { Text } from "./fontScale";
import type { JSX } from "nsh/jsx-runtime";
import { Icon } from "./workspaceUI";

export type Branch<T> = {
  folders: Folder<T>[];
  files: { name: string; file: T }[];
};

export type Folder<T> = Branch<T> & { name: string; path: string };

export type FlatFileTreeNode<T> =
  | { kind: "folder"; key: string; path: string; name: string }
  | { kind: "file"; key: string; path: string; name: string; file: T };

export function flattenFileTree<T>(
  branch: Branch<T>,
  expansion: FolderExpansion,
  pathFor: (file: T) => string,
  out: FlatFileTreeNode<T>[] = [],
): FlatFileTreeNode<T>[] {
  for (const folder of branch.folders) {
    out.push({ kind: "folder", key: `folder:${folder.path}`, path: folder.path, name: folder.name });
    if (expansion.isOpen(folder.path)) {
      flattenFileTree(folder, expansion, pathFor, out);
    }
  }
  for (const { file, name } of branch.files) {
    const path = pathFor(file);
    out.push({ kind: "file", key: `file:${path}`, path, name, file });
  }
  return out;
}

export function buildFileTree<T>(
  files: readonly T[],
  pathFor: (file: T) => string,
  emptyFolders?: readonly string[],
  compact = false,
): Branch<T> {
  const root: Branch<T> = { folders: [], files: [] };
  const foldersByPath = new Map<string, Folder<T>>();

  const ensureFolder = (segments: string[]): Branch<T> => {
    let parent: Branch<T> = root;
    let path = "";
    for (const segment of segments) {
      if (!segment) continue;
      path = path ? `${path}/${segment}` : segment;
      let folder = foldersByPath.get(path);
      if (!folder) {
        folder = { name: segment, path, folders: [], files: [] };
        foldersByPath.set(path, folder);
        parent.folders.push(folder);
      }
      parent = folder;
    }
    return parent;
  };

  for (const dirPath of emptyFolders ?? []) {
    ensureFolder(dirPath.split("/"));
  }

  for (const file of files) {
    const segments = pathFor(file).split("/");
    const name = segments.pop()!;
    const parent = ensureFolder(segments);
    parent.files.push({ name, file });
  }

  const compareNames = (a: { name: string }, b: { name: string }) => a.name.localeCompare(b.name);
  for (const branch of [root, ...foldersByPath.values()]) {
    branch.folders.sort(compareNames);
    branch.files.sort(compareNames);
  }
  if (compact) {
    for (const folder of foldersByPath.values()) {
      while (!folder.files.length && folder.folders.length === 1) {
        const child = folder.folders[0];
        folder.name += "/" + child.name;
        folder.path = child.path;
        folder.files = child.files;
        folder.folders = child.folders;
      }
    }
  }
  return root;
}

export function createFolderExpansion(
  scope: () => string,
  options?: { defaultExpanded?: boolean },
) {
  const defaultExpanded = options?.defaultExpanded ?? true;
  const toggled = signal(new Set<string>());
  const keyFor = (path: string) => JSON.stringify([scope(), path]);
  return {
    isOpen: (path: string) => {
      const has = toggled().has(keyFor(path));
      return defaultExpanded ? !has : has;
    },
    toggle(path: string) {
      const key = keyFor(path);
      toggled.update((previous) => {
        const next = new Set(previous);
        if (!next.delete(key)) next.add(key);
        return next;
      });
    },
  };
}

export type FolderExpansion = ReturnType<typeof createFolderExpansion>;

export function FileTree<T>(props: {
  branch: Branch<T>;
  expansion: FolderExpansion;
  folderLabel: string;
  selectedFolder?: string;
  onSelectFolder?: (path: string) => void;
  cursorKey?: () => string;
  onRowRef?: (key: string, node: ViewRef | undefined) => void;
  renderFile: (file: T, name: string) => JSX.Element;
}) {
  return (
    <View class="min-w-0 gap-0.5">
      {props.branch.folders.map((folder) => {
        const open = () => props.expansion.isOpen(folder.path);
        const selected = () => props.selectedFolder === folder.path;
        const folderKey = `folder:${folder.path}`;
        const cursor = () => props.cursorKey?.() === folderKey;
        return (
          <View class="min-w-0 gap-0.5">
            <Button embedded
              ref={(node) => props.onRowRef?.(folderKey, node)}
              selected={selected()}
              accessibilityLabel={`${props.folderLabel} ${folder.path}`}
              accessibilityState={{ expanded: open(), selected: selected() }}
              onPress={() => {
                props.expansion.toggle(folder.path);
                props.onSelectFolder?.(folder.path);
              }}
              class={`h-7 min-w-0 flex-row items-center gap-1 rounded-md border px-1 hover:bg-dev-hover ${
                selected()
                  ? "border-dev-link/35 bg-dev-link/10"
                  : cursor()
                    ? "border-dev-cursor bg-dev-link/10"
                    : "border-transparent"
              }`}
            >
              <Icon name={open() ? "chevron" : "right"} size={10} color={token("dev-caption")} />
              <Icon name="folder" size={12} color={selected() || cursor() ? token("dev-link") : token("dev-muted")} />
              <Text class={`min-w-0 flex-1 line-clamp-1 font-mono text-(length:--text-meta) ${selected() || cursor() ? "font-medium text-dev-foreground" : "text-dev-muted"}`}>
                {folder.name}
              </Text>
            </Button>
            {() => open() && (
              <View class="ml-2 min-w-0 border-l border-dev-outline pl-0.5">
                <FileTree
                  branch={folder}
                  expansion={props.expansion}
                  folderLabel={props.folderLabel}
                  selectedFolder={props.selectedFolder}
                  onSelectFolder={props.onSelectFolder}
                  cursorKey={props.cursorKey}
                  onRowRef={props.onRowRef}
                  renderFile={props.renderFile}
                />
              </View>
            )}
          </View>
        );
      })}
      {props.branch.files.map(({ file, name }) => props.renderFile(file, name))}
    </View>
  );
}
