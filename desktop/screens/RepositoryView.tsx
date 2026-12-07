import { Scroll, View, cleanup, computed, effect, keymap, type ViewRef } from "nsh";
import { Text, scaleFont } from "./fontScale";
import { Button, DiffView, type EditorRef } from "nsh/base";
import type { WorkspaceDto, WorkspaceRepoDto } from "devcroft-next/native";
import { bufferKeyFor, repoKeyFor, type EditorStore } from "./editorStore";
import { FileEditor } from "./FileEditor";
import { FileLanguageIcon } from "./FileIcon";
import { shortSha } from "./hostUtils";
import { Icon, StatusDot } from "./workspaceUI";
import { paneBorderStyle, registerPane } from "./navigation/paneRegistry";
import { setActivePane } from "./navigation/navigationStore";

export function RepositoriesHome(props: {
  workspace: WorkspaceDto;
  onSelectRepo: (repoId: string) => void;
  onManageRepos: () => void;
}) {
  const activeRepos = computed(() => props.workspace.repos.filter((repo) => !repo.removedAtMs));

  return (
    <Scroll accessibilityLabel="Repositories homepage" class="min-h-0 flex-1 bg-[#0b0b0e]" contentClass="items-center px-6 py-8">
      <View class="w-full max-w-[760px] gap-6">
        <View class="flex-row items-start justify-between gap-3">
          <View class="min-w-0 flex-1 gap-1">
            <Text class="text-[18px] font-semibold text-[#f1f1f5]">Repositories</Text>
            <Text class="text-[12px] text-[#858594]">
              Choose a repository in {props.workspace.summary.name} to browse and edit files. Your last opened repository will reopen automatically next time.
            </Text>
          </View>
          <Button
            accessibilityLabel="Manage workspace repositories"
            onPress={props.onManageRepos}
            class="h-8 shrink-0 flex-row items-center gap-1.5 rounded-lg border border-[#2d2d36] bg-[#17171d] px-3 hover:bg-[#22222c]"
          >
            <Icon name="settings" size={12} color="#9b9ba9" />
            <Text class="text-[12px] font-medium text-[#e4e4ec]">Manage Repos</Text>
          </Button>
        </View>

        <View class="gap-2.5">
          <Text class="text-[10.5px] font-semibold uppercase tracking-wide text-[#7c7c8a]">
            Attached Repositories ({activeRepos().length})
          </Text>

          {activeRepos().length === 0 ? (
            <View class="items-center gap-3 rounded-xl border border-[#24242d] bg-[#111115] px-6 py-8">
              <Icon name="folder" size={20} color="#6d6d7b" />
              <Text class="text-[12.5px] text-[#9b9ba9]">No repositories attached to this workspace yet.</Text>
              <Button
                accessibilityLabel="Add repository in workspace settings"
                onPress={props.onManageRepos}
                class="h-8 flex-row items-center gap-1.5 rounded-lg bg-[#ededf2] px-3.5 hover:bg-white"
              >
                <Icon name="plus" size={12} color="#141419" />
                <Text class="text-[12px] font-semibold text-[#141419]">Add Repository</Text>
              </Button>
            </View>
          ) : (
            <View class="gap-2">
              {activeRepos().map((repo) => (
                <Button
                  accessibilityLabel={`Open repository ${repo.repoName}`}
                  onPress={() => props.onSelectRepo(repo.workspaceRepoId)}
                  class="flex-row items-center gap-3 rounded-xl border border-[#24242d] bg-[#111115] px-4 py-3 hover:border-[#343442] hover:bg-[#16161d]"
                >
                  <View class="h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-[#273859] bg-[#131d31]">
                    <Icon name="folder" size={14} color="#7aa2f7" />
                  </View>
                  <View class="min-w-0 flex-1 gap-0.5">
                    <View class="flex-row items-center gap-2">
                      <Text class="font-mono text-[13px] font-semibold text-[#f0f0f5]">{repo.repoName}</Text>
                      <View class="flex-row items-center gap-1 rounded border border-[#262630] bg-[#0d0d11] px-1.5 py-0.5">
                        <Icon name="branch" size={10} color="#7c7c8a" />
                        <Text class="font-mono text-[10px] text-[#9b9ba9]">{repo.defaultBranch || "main"}</Text>
                      </View>
                      {repo.indexedCommitSha ? (
                        <Text class="font-mono text-[10px] text-[#64be94]">{shortSha(repo.indexedCommitSha)}</Text>
                      ) : null}
                    </View>
                    <Text class="line-clamp-1 font-mono text-[11px] text-[#6d6d7b]">{repo.cloneUrl}</Text>
                  </View>
                  <View class="shrink-0 flex-row items-center gap-1">
                    <Text class="text-[11.5px] font-medium text-[#858594]">Open</Text>
                    <Icon name="right" size={12} color="#7c7c8a" />
                  </View>
                </Button>
              ))}
            </View>
          )}
        </View>

        <View class="gap-2">
          <Text class="text-[10.5px] font-semibold uppercase tracking-wide text-[#7c7c8a]">
            Workspace Root
          </Text>
          <Button
            accessibilityLabel="Open Workspace Root"
            onPress={() => props.onSelectRepo("")}
            class="flex-row items-center gap-3 rounded-xl border border-[#22222a] bg-[#0f0f13] px-4 py-3 hover:border-[#30303b] hover:bg-[#15151c]"
          >
            <View class="h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-[#2a2a34] bg-[#16161d]">
              <Icon name="layers" size={14} color="#9b9ba9" />
            </View>
            <View class="min-w-0 flex-1 gap-0.5">
              <Text class="font-mono text-[12.5px] font-semibold text-[#dcdce6]">Workspace Root</Text>
              <Text class="font-mono text-[11px] text-[#757584]">AGENTS.md · skills/ · Workspace-level instructions</Text>
            </View>
            <View class="shrink-0 flex-row items-center gap-1">
              <Text class="text-[11.5px] font-medium text-[#7c7c8a]">Open</Text>
              <Icon name="right" size={12} color="#6d6d7b" />
            </View>
          </Button>
        </View>
      </View>
    </Scroll>
  );
}

export function RepositoryView(props: {
  workspaceId: string;
  repo: WorkspaceRepoDto | null;
  store: EditorStore;
  onDirtyChange?: (dirty: boolean, save: () => void) => void;
}) {
  const targetRepoId = computed(() => props.repo?.workspaceRepoId ?? "");
  const targetDisplayName = computed(() => props.repo?.repoName ?? "Workspace Root");

  const activeRepoKey = computed(() =>
    repoKeyFor("workspace_root", props.workspaceId, "", targetRepoId()),
  );

  effect(() => {
    const key = activeRepoKey();
    if (!props.store.fileListsByRepo()[key]) {
      void props.store.loadFiles("workspace_root", props.workspaceId, "", targetRepoId());
    }
  });

  const openTabPaths = computed(() => props.store.openTabsByRepo()[activeRepoKey()] ?? []);
  const activePath = computed(() => {
    const saved = props.store.activeTabByRepo()[activeRepoKey()];
    const tabs = openTabPaths();
    if (saved && tabs.includes(saved)) return saved;
    return tabs[0] ?? "";
  });

  const activeBufferKey = computed(() => {
    const path = activePath();
    return path
      ? bufferKeyFor("workspace_root", props.workspaceId, "", targetRepoId(), path)
      : "";
  });
  const activeBuffer = computed(() => {
    const key = activeBufferKey();
    return key ? props.store.buffers()[key] : undefined;
  });
  const editorState = computed(() => {
    const buffer = activeBuffer();
    if (!buffer) return "empty";
    if (buffer.loading) return "loading";
    return buffer.compareOpen ? "compare" : "file";
  });
  const isDirty = computed(() => {
    const buf = activeBuffer();
    return !!buf && buf.content !== buf.savedContent;
  });

  const saveActive = async (): Promise<boolean> => {
    const key = activeBufferKey();
    if (!key) return false;
    if (!isDirty()) return true;
    return props.store.saveBuffer(key);
  };

  const closeActiveTab = () => {
    const path = activePath();
    if (path) {
      props.store.closeTab("workspace_root", props.workspaceId, "", targetRepoId(), path);
    }
  };

  let codeContainerRef: ViewRef | undefined;
  let activeEditorRef: EditorRef | undefined;

  effect(() => registerPane({
    id: "editor-code",
    focusTarget: () => codeContainerRef,
    focus: () => {
      if (activeEditorRef) {
        activeEditorRef.focus();
      } else {
        codeContainerRef?.focus();
      }
    },
    primaryInput: () => {
      if (activeEditorRef) {
        activeEditorRef.focus();
        return true;
      }
      return false;
    },
  }));

  effect(() => {
    props.onDirtyChange?.(isDirty(), saveActive);
  });

  cleanup(keymap.bind("mod+s", () => saveActive(), { when: "always", overFocused: true }));

  const fileName = (path: string) => path.split("/").pop() ?? path;

  return (
    <View
      ref={(node) => { codeContainerRef = node; }}
      focusable
      onFocusIn={() => setActivePane("editor-code")}
      accessibilityLabel="Repository editor"
      class="min-h-0 min-w-0 flex-1 border border-transparent bg-[#0b0b0e]"
      style={paneBorderStyle("editor-code")}
    >
        {() => activeBuffer()?.diskChangedWhileDirty && (
          <View
            accessibilityLabel="Repository dirty draft conflict banner"
            class="shrink-0 flex-row flex-wrap items-center gap-2 border-b border-[#5f471c] bg-[#261c0e] px-3 py-1.5"
          >
            <Icon name="alert" size={12} color="#f6b64b" />
            <Text class="min-w-0 flex-1 text-[11px] text-[#f5d28c]">
              File changed on disk while you have unsaved edits.
            </Text>
            <Button
              accessibilityLabel="Compare repository disk changes"
              onPress={() => props.store.toggleCompare(activeBufferKey())}
              class="h-6 items-center justify-center rounded-md border border-[#6e5225] bg-[#332613] px-2"
            >
              <Text class="text-[10.5px] font-medium text-[#f6deb0]">
                {activeBuffer()!.compareOpen ? "Hide Compare" : "Compare"}
              </Text>
            </Button>
            <Button
              accessibilityLabel="Reload repository file from disk"
              onPress={() => props.store.reloadFromDisk(activeBufferKey())}
              class="h-6 items-center justify-center rounded-md border border-[#355c4c] bg-[#162922] px-2"
            >
              <Text class="text-[10.5px] font-medium text-[#82dfb0]">Reload from disk</Text>
            </Button>
            <Button
              accessibilityLabel="Keep repository draft"
              onPress={() => props.store.keepDraft(activeBufferKey())}
              class="h-6 items-center justify-center rounded-md border border-[#363644] bg-[#1a1a22] px-2"
            >
              <Text class="text-[10.5px] font-medium text-[#d8d8e4]">Keep draft</Text>
            </Button>
          </View>
        )}

        {() => (activeBuffer()?.error ? (
          <View class="shrink-0 border-b border-[#5f3134] bg-[#241315] px-3 py-1.5">
            <Text role="alert" class="text-[11px] text-[#f2a8ac]">{activeBuffer()!.error}</Text>
          </View>
        ) : null)}

        <Scroll horizontal scrollbar={false} class="h-[35px] shrink-0 border-b border-[#24242a] bg-[#0e0e12]" contentClass="flex-row items-stretch">
          {() => openTabPaths().map((path) => {
            const name = fileName(path);
            const active = () => activePath() === path;
            const bKey = bufferKeyFor("workspace_root", props.workspaceId, "", targetRepoId(), path);
            const buf = () => props.store.buffers()[bKey];
            const dirty = () => !!buf() && buf()!.content !== buf()!.savedContent;
            return (
              <View
                class={`group h-full shrink-0 flex-row items-center border-r border-[#24242a] border-t-2 ${
                  active()
                    ? "border-t-[#5c8af5] bg-[#121217]"
                    : "border-t-transparent bg-[#0e0e12] hover:bg-[#15151b]"
                }`}
              >
                <Button
                  accessibilityLabel={`Repo tab ${name}`}
                  selected={active()}
                  onPress={() => props.store.openFile("workspace_root", props.workspaceId, "", targetRepoId(), path)}
                  class="h-full flex-row items-center gap-1.5 pl-3 pr-1.5"
                >
                  <FileLanguageIcon name={name} size={12} />
                  <Text class={`font-mono text-[11px] ${active() ? "font-medium text-[#ececf2]" : "text-[#858594]"}`}>
                    {name}
                  </Text>
                  {dirty() && <StatusDot color="#e9b343" />}
                </Button>
                <Button
                  accessibilityLabel={`Close repo tab ${name}`}
                  onPress={() => props.store.closeTab("workspace_root", props.workspaceId, "", targetRepoId(), path)}
                  class={`mr-1.5 h-5 w-5 items-center justify-center rounded hover:bg-[#23232d] ${active() ? "opacity-100" : "opacity-0 group-hover:opacity-100"}`}
                >
                  <Icon name="close" size={10} color={active() ? "#9696a5" : "#747484"} />
                </Button>
              </View>
            );
          })}
        </Scroll>

        {() => {
          const key = activeBufferKey();
          const state = editorState();
          if (state === "empty") {
            return (
              <View class="min-h-0 flex-1 items-center justify-center gap-2 p-6">
                <Icon name="file" size={20} color="#585866" />
                <Text class="text-xs text-[#8a8a98]">Select a file from the Explorer to open it.</Text>
              </View>
            );
          }
          if (state === "loading") {
            return (
              <View class="min-h-0 flex-1 items-center justify-center">
                <Text class="text-xs text-[#8a8a98]">Loading {activePath()}…</Text>
              </View>
            );
          }
          if (state === "compare") {
            return (
              <DiffView
                class="min-h-0 flex-1 bg-[#0b0b0e]"
                oldValue={activeBuffer()!.diskContent}
                newValue={activeBuffer()!.content}
                language={fileName(activePath())}
                layout="unified"
                fontSize={scaleFont(12)}
                lineHeight={21}
              />
            );
          }
          return (
            <FileEditor
              buffer={activeBuffer()!}
              location={targetDisplayName()}
              editorLabel="Repository code editor"
              onTogglePreview={() => props.store.togglePreview(key)}
              onChange={(value) => props.store.updateDraft(key, value)}
              onSave={saveActive}
              onClose={closeActiveTab}
              onEditorRef={(ref) => { activeEditorRef = ref; }}
            />
          );
        }}
    </View>
  );
}
