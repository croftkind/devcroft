import { Scroll, Text, View, cleanup, computed, effect, keymap, signal, windowSize } from "nsh";
import { Button, DiffView, Editor } from "nsh/base";
import type { WorkspaceRepoDto } from "devcroft-next/native";
import { bufferKeyFor, repoKeyFor, type EditorStore } from "./editorStore";
import { groupFileEntries } from "./hostUtils";
import { Icon, StatusDot } from "./workspaceUI";

export function RepositoryView(props: {
  workspaceId: string;
  repo: WorkspaceRepoDto | null;
  store: EditorStore;
  onDirtyChange?: (dirty: boolean, save: () => void) => void;
}) {
  const collapsedFolders = signal(new Set<string>());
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

  const fileListState = computed(() => props.store.fileListsByRepo()[activeRepoKey()]);
  const folderGroups = computed(() => groupFileEntries(fileListState()?.entries ?? []));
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
  const isDirty = computed(() => {
    const buf = activeBuffer();
    return !!buf && buf.content !== buf.savedContent;
  });

  const saveActive = () => {
    const key = activeBufferKey();
    if (key && isDirty()) void props.store.saveBuffer(key);
  };

  effect(() => {
    props.onDirtyChange?.(isDirty(), saveActive);
  });

  cleanup(keymap.bind("mod+s", () => saveActive(), { when: "always", overFocused: true }));

  const toggleFolder = (folder: string) =>
    collapsedFolders.update((prev) => {
      const key = `${activeRepoKey()}/${folder}`;
      const next = new Set(prev);
      if (!next.delete(key)) next.add(key);
      return next;
    });

  const showExplorer = computed(() => windowSize().width >= 720);
  const fileName = (path: string) => path.split("/").pop() ?? path;

  return (
    <View accessibilityLabel="Repository editor" class="min-h-0 min-w-0 flex-1 flex-row bg-[#0b0b0e]">
      {() => showExplorer() && (
        <View accessibilityLabel="Repository explorer" class="w-[224px] shrink-0 border-r border-[#24242a] bg-[#0e0e12]">
          <View class="flex-row items-center justify-between px-3 pb-1.5 pt-2.5">
            <Text class="text-[10px] font-semibold uppercase tracking-[0.6px] text-[#6d6d7b]">Explorer</Text>
            <Text class="font-mono text-[10px] text-[#6d6d7b]">
              {fileListState()?.loading ? "…" : fileListState()?.entries.length ?? 0}
            </Text>
          </View>

          <Scroll class="min-h-0 flex-1" scrollbar={false} contentClass="gap-0.5 px-1.5 pb-2">
            {() => {
              const state = fileListState();
              if (state?.error) return <Text class="px-2 py-2 text-[11px] text-[#f09a9e]">{state.error}</Text>;
              if (state?.loading && folderGroups().length === 0) {
                return <Text class="px-2 py-2 text-[11px] text-[#7c7c8a]">Loading files…</Text>;
              }
              if (folderGroups().length === 0) {
                return <Text class="px-2 py-2 text-[11px] text-[#7c7c8a]">No files found.</Text>;
              }
              return folderGroups().map(({ folder, files }) => {
                const folderKey = `${activeRepoKey()}/${folder}`;
                const open = () => !collapsedFolders().has(folderKey);
                return (
                  <View class="gap-0.5">
                    <View
                      role="button"
                      accessibilityLabel={`Repo folder ${folder}`}
                      accessibilityState={{ expanded: open() }}
                      onPress={() => toggleFolder(folder)}
                      class="h-7 flex-row items-center gap-1.5 rounded-md border border-transparent px-1.5 hover:bg-[#17171e]"
                    >
                      <Icon name={open() ? "chevron" : "right"} size={10} color="#6a6a78" />
                      <Icon name="folder" size={12} color="#7c7c8b" />
                      <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#8d8d9c]">{folder}</Text>
                    </View>
                    {open() && files.map((file) => {
                      const selected = () => activePath() === file.path;
                      const bKey = bufferKeyFor("workspace_root", props.workspaceId, "", targetRepoId(), file.path);
                      const buf = () => props.store.buffers()[bKey];
                      const dirty = () => !!buf() && buf()!.content !== buf()!.savedContent;
                      return (
                        <Button
                          accessibilityLabel={`Open repo file ${file.name}`}
                          selected={selected()}
                          onPress={() => props.store.openFile("workspace_root", props.workspaceId, "", targetRepoId(), file.path)}
                          class="h-7 flex-row items-center gap-1.5 rounded-md border border-transparent pl-5 pr-2 hover:bg-[#17171e] selected:border-[#2b3857] selected:bg-[#171f31]"
                        >
                          <Icon name="file" size={12} color={selected() ? "#7da5f8" : "#6e6e7c"} />
                          <Text class={`min-w-0 flex-1 line-clamp-1 font-mono text-[11px] ${selected() ? "font-medium text-[#eaedf7]" : "text-[#9b9ba9]"}`}>
                            {file.name}
                          </Text>
                          {dirty() && <StatusDot color="#e9b343" />}
                        </Button>
                      );
                    })}
                  </View>
                );
              });
            }}
          </Scroll>
        </View>
      )}

      <View class="min-h-0 min-w-0 flex-1 bg-[#0b0b0e]">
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
                  <Icon name="file" size={12} color={active() ? "#7da5f8" : "#6b6b78"} />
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

        {() => activeBuffer() ? (
          activeBuffer()!.loading ? (
            <View class="min-h-0 flex-1 items-center justify-center">
              <Text class="text-xs text-[#8a8a98]">Loading {activePath()}…</Text>
            </View>
          ) : activeBuffer()!.compareOpen ? (
            <DiffView
              class="min-h-0 flex-1 bg-[#0b0b0e]"
              oldValue={activeBuffer()!.diskContent}
              newValue={activeBuffer()!.content}
              language={fileName(activePath())}
              layout="unified"
              fontSize={12}
              lineHeight={21}
            />
          ) : (
            <>
              <View class="h-[30px] shrink-0 flex-row items-center justify-between gap-2 border-b border-[#1f1f26] bg-[#0b0b0e] px-3">
                <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
                  <Text class="shrink-0 font-mono text-[11px] text-[#6d6d7b]">{targetDisplayName()}</Text>
                  <Text class="shrink-0 font-mono text-[11px] text-[#4c4c58]">/</Text>
                  <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#9b9ba9]">{activePath()}</Text>
                </View>
                <Text class={`shrink-0 font-mono text-[10px] ${isDirty() ? "text-[#e9b343]" : "text-[#6d6d7b]"}`}>
                  {isDirty() ? "Modified" : "Workspace Root"}
                </Text>
              </View>
              <View class="min-h-0 flex-1 bg-[#0b0b0e] pt-1.5">
                <Editor
                  accessibilityLabel={`Repository code editor: ${fileName(activePath())}`}
                  class="min-h-0 flex-1 bg-[#0b0b0e]"
                  value={activeBuffer()!.content}
                  language={fileName(activePath())}
                  fontSize={12.5}
                  lineHeight={21}
                  folding={false}
                  indentGuides={false}
                  activeLine
                  classes={{
                    gutter: "bg-[#0b0b0e] px-3",
                    lineNumber: "text-[#545462]",
                    content: "bg-[#0b0b0e] px-2",
                  }}
                  onChange={({ value }) => props.store.updateDraft(activeBufferKey(), value)}
                />
              </View>
            </>
          )
        ) : (
          <View class="min-h-0 flex-1 items-center justify-center gap-2 p-6">
            <Icon name="file" size={20} color="#585866" />
            <Text class="text-xs text-[#8a8a98]">Select a file from the Explorer to open it.</Text>
          </View>
        )}
      </View>
    </View>
  );
}
