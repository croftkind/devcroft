import { token, Scroll, computed, type ViewRef } from "nsh";
import { Text } from "./fontScale";
import { Button } from "../ui";
import type { RepoFileListState } from "./editorStore";
import { FileLanguageIcon } from "./FileIcon";
import { buildFileTree, FileTree, type FolderExpansion } from "./FileTree";
import { StatusDot } from "./workspaceUI";

export function EditorFileList(props: {
  state: RepoFileListState | undefined;
  expansion: FolderExpansion;
  repository?: boolean;
  filter?: string;
  changes?: ReadonlyMap<string, { additions: number; deletions: number }>;
  activePath: string;
  selectedFolder?: string;
  onSelectFolder?: (path: string) => void;
  cursorKey?: () => string;
  onRowRef?: (key: string, node: ViewRef | undefined) => void;
  isDirty: (path: string) => boolean;
  onOpen: (path: string) => void;
}) {
  const normalizedFilter = computed(() => (props.filter ?? "").trim().toLowerCase());
  const tree = computed(() => {
    const q = normalizedFilter();
    const entries = props.state?.entries ?? [];
    const files = entries.filter(
      (entry) => !entry.isDir && (!q || entry.relPath.toLowerCase().includes(q)),
    );
    const emptyFolders = entries
      .filter((entry) => entry.isDir && (!q || entry.relPath.toLowerCase().includes(q)))
      .map((entry) => entry.relPath);
    return buildFileTree(files, (entry) => entry.relPath, emptyFolders, !props.repository);
  });
  const effectiveExpansion: FolderExpansion = {
    isOpen: (path) => (normalizedFilter() ? true : props.expansion.isOpen(path)),
    toggle: (path) => props.expansion.toggle(path),
  };

  return (
    <Scroll fadingEdgeLength={12} class="min-h-0 flex-1" scrollbar={false} contentClass="px-1.5 pb-14">
      {() => {
        if (props.state?.error) {
          return <Text class="px-2 py-2 text-xs text-dev-error">{props.state.error}</Text>;
        }
        const branch = tree();
        if (branch.folders.length === 0 && branch.files.length === 0) {
          return (
            <Text class="px-2 py-2 text-xs text-dev-subtle">
              {props.state?.loading ? "Loading files…" : normalizedFilter() ? "No matching files." : "No files found."}
            </Text>
          );
        }
        return (
          <FileTree
            branch={branch}
            expansion={effectiveExpansion}
            folderLabel={props.repository ? "Repo folder" : "Folder"}
            selectedFolder={props.selectedFolder}
            onSelectFolder={props.onSelectFolder}
            cursorKey={props.cursorKey}
            onRowRef={props.onRowRef}
            renderFile={(file, name) => {
              const path = file.relPath;
              const fileKey = `file:${path}`;
              const change = () => props.changes?.get(path);
              const selected = () => props.activePath === path;
              const cursor = () => props.cursorKey?.() === fileKey;
              return (
                <Button embedded
                  ref={(node) => props.onRowRef?.(fileKey, node)}
                  accessibilityLabel={`${props.repository ? "Open repo file" : "Open file"} ${name}`}
                  selected={selected()}
                  onPress={() => props.onOpen(path)}
                  class={`min-w-0 flex-row items-center gap-1.5 rounded-md pr-2 hover:bg-dev-hover ${
                    props.repository
                      ? `h-7 border pl-[18px] ${
                          selected()
                            ? "border-dev-link/35 bg-dev-link/10"
                            : cursor()
                              ? "border-dev-cursor bg-dev-link/10"
                              : "border-transparent"
                        }`
                      : `h-[26px] border pl-1.5 ${
                          selected()
                            ? "border-transparent bg-dev-selected"
                            : cursor()
                              ? "border-dev-cursor bg-dev-link/10"
                              : "border-transparent"
                        }`
                  }`}
                >
                  <FileLanguageIcon name={name} size={13} />
                  <Text class={`min-w-0 flex-1 line-clamp-1 font-mono text-(length:--text-meta) ${selected() || cursor() ? "font-medium text-dev-foreground" : "text-dev-muted"}`}>
                    {name}
                  </Text>
                  {!!change()?.additions && <Text class="shrink-0 font-mono text-(length:--text-meta) text-dev-positive">+{change()!.additions}</Text>}
                  {!!change()?.deletions && <Text class="shrink-0 font-mono text-(length:--text-meta) text-dev-negative">−{change()!.deletions}</Text>}
                  {props.isDirty(path) && <StatusDot color={token("dev-caution")} />}
                </Button>
              );
            }}
          />
        );
      }}
    </Scroll>
  );
}
