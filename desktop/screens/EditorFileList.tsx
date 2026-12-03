import { Scroll, Text, computed } from "nsh";
import { Button } from "nsh/base";
import type { RepoFileListState } from "./editorStore";
import { buildFileTree, FileTree, type FolderExpansion } from "./FileTree";
import { Icon, StatusDot } from "./workspaceUI";

export function EditorFileList(props: {
  state: RepoFileListState | undefined;
  expansion: FolderExpansion;
  repository?: boolean;
  activePath: string;
  isDirty: (path: string) => boolean;
  onOpen: (path: string) => void;
}) {
  const tree = computed(() => buildFileTree(
    props.state?.entries.filter((entry) => !entry.isDir) ?? [],
    (entry) => entry.relPath,
  ));

  return (
    <Scroll class="min-h-0 flex-1" scrollbar={false} contentClass="px-1.5 pb-2">
      {() => {
        if (props.state?.error) {
          return <Text class="px-2 py-2 text-[11px] text-[#f09a9e]">{props.state.error}</Text>;
        }
        const branch = tree();
        if (branch.folders.length === 0 && branch.files.length === 0) {
          return (
            <Text class="px-2 py-2 text-[11px] text-[#7c7c8a]">
              {props.state?.loading ? "Loading files…" : "No files found."}
            </Text>
          );
        }
        return (
          <FileTree
            branch={branch}
            expansion={props.expansion}
            folderLabel={props.repository ? "Repo folder" : "Folder"}
            renderFile={(file, name) => {
              const path = file.relPath;
              const selected = () => props.activePath === path;
              return (
                <Button
                  accessibilityLabel={`${props.repository ? "Open repo file" : "Open file"} ${name}`}
                  selected={selected()}
                  onPress={() => props.onOpen(path)}
                  class="h-7 min-w-0 flex-row items-center gap-1 rounded-md border border-transparent pl-[18px] pr-2 hover:bg-[#17171e] selected:border-[#2b3857] selected:bg-[#171f31]"
                >
                  <Icon name="file" size={12} color={selected() ? "#7da5f8" : "#6e6e7c"} />
                  <Text class={`min-w-0 flex-1 line-clamp-1 font-mono text-[11px] ${selected() ? "font-medium text-[#eaedf7]" : "text-[#9b9ba9]"}`}>
                    {name}
                  </Text>
                  {props.isDirty(path) && <StatusDot color="#e9b343" />}
                </Button>
              );
            }}
          />
        );
      }}
    </Scroll>
  );
}
