import { Scroll, Text, View, batch, cleanup, computed, effect, keymap, signal, windowSize } from "nsh";
import { Button, Editor } from "nsh/base";
import { filesForRepository, groupByFolder, type DemoFile } from "./TaskEditor";
import type { InspectorItem, PreviewWorkspace } from "./workspacePreview";
import { Icon, StatusDot } from "./workspaceUI";

export function RepositoryView(props: {
  workspace: PreviewWorkspace;
  item: InspectorItem;
  savedFiles: Record<string, string>;
  draftFiles: Record<string, string>;
  onSaveFile: (key: string, content: string) => void;
  onDraftFile: (key: string, content: string) => void;
  onDirtyChange?: (dirty: boolean, save: () => void) => void;
}) {
  const openTabsByRepo = signal<Record<string, string[]>>({});
  const activeTabByRepo = signal<Record<string, string>>({});
  const collapsedFolders = signal(new Set<string>());

  const repoScopeKey = computed(() => `workspace/${props.workspace.id}/${props.item.id}`);
  const repoBundle = computed(() => filesForRepository(props.item.title));
  const folderGroups = computed(() => groupByFolder(repoBundle().files));

  const openTabPaths = computed(() => openTabsByRepo()[repoScopeKey()] ?? repoBundle().defaultTabs);
  const activeFilePath = computed(() => {
    const saved = activeTabByRepo()[repoScopeKey()];
    const tabs = openTabPaths();
    if (saved && tabs.includes(saved)) return saved;
    return tabs[0];
  });
  const activeFile = computed(() => repoBundle().files.find(({ path }) => path === activeFilePath()));

  const fileKey = (path: string) => `${repoScopeKey()}/${path}`;
  const savedContent = (file: DemoFile) => props.savedFiles[fileKey(file.path)] ?? file.content;
  const currentContent = (file: DemoFile) => props.draftFiles[fileKey(file.path)] ?? savedContent(file);
  const isFileDirty = (file: DemoFile) => currentContent(file) !== savedContent(file);
  const activeDirty = computed(() => {
    const file = activeFile();
    return !!file && isFileDirty(file);
  });

  const saveActiveFile = () => {
    const file = activeFile();
    if (!file || !isFileDirty(file)) return;
    props.onSaveFile(fileKey(file.path), currentContent(file));
  };

  effect(() => {
    props.onDirtyChange?.(activeDirty(), saveActiveFile);
  });

  cleanup(keymap.bind("mod+s", () => saveActiveFile(), { when: "always", overFocused: true }));

  const openFile = (path: string) => batch(() => {
    const scope = repoScopeKey();
    const tabs = openTabPaths();
    if (!tabs.includes(path)) {
      openTabsByRepo.update((entries) => ({ ...entries, [scope]: [...tabs, path] }));
    }
    activeTabByRepo.update((entries) => ({ ...entries, [scope]: path }));
  });

  const closeTab = (path: string) => batch(() => {
    const scope = repoScopeKey();
    const tabs = openTabPaths();
    const index = tabs.indexOf(path);
    if (index < 0) return;
    const nextTabs = tabs.filter((entry) => entry !== path);
    openTabsByRepo.update((entries) => ({ ...entries, [scope]: nextTabs }));
    if (activeFilePath() === path) {
      const fallback = nextTabs[Math.min(index, nextTabs.length - 1)] ?? "";
      activeTabByRepo.update((entries) => ({ ...entries, [scope]: fallback }));
    }
  });

  const toggleFolder = (folder: string) => collapsedFolders.update((previous) => {
    const key = `${repoScopeKey()}/${folder}`;
    const next = new Set(previous);
    if (!next.delete(key)) next.add(key);
    return next;
  });

  const showExplorer = computed(() => windowSize().width >= 720);

  return (
    <View accessibilityLabel="Repository editor" class="min-h-0 min-w-0 flex-1 flex-row bg-[#0b0b0e]">
      {() => showExplorer() && (
        <View accessibilityLabel="Repository explorer" class="w-[216px] shrink-0 border-r border-[#24242a] bg-[#0e0e12]">
          <View class="flex-row items-center justify-between px-3 pb-1.5 pt-2.5">
            <Text class="text-[10px] font-semibold uppercase tracking-[0.6px] text-[#6d6d7b]">Explorer</Text>
            <Text class="font-mono text-[10px] text-[#6d6d7b]">{repoBundle().files.length}</Text>
          </View>

          <Scroll class="min-h-0 flex-1" scrollbar={false} contentClass="gap-0.5 px-1.5 pb-2">
            {() => folderGroups().map(({ folder, files }) => {
              const folderKey = `${repoScopeKey()}/${folder}`;
              const open = () => !collapsedFolders().has(folderKey);
              return (
                <View class="gap-0.5">
                  <View
                    role="button"
                    accessibilityLabel={`Repo folder ${folder}`}
                    accessibilityState={{ expanded: open() }}
                    onPress={() => toggleFolder(folder)}
                    class="h-7 flex-row items-center gap-1.5 rounded-md border border-transparent px-1.5 hover:bg-[#17171e] focus-visible:border-[#729ce3]"
                  >
                    <Icon name={open() ? "chevron" : "right"} size={10} color="#6a6a78" />
                    <Icon name="folder" size={12} color="#7c7c8b" />
                    <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#8d8d9c]">{folder}</Text>
                  </View>
                  {open() && files.map((file) => {
                    const selected = () => activeFile()?.path === file.path;
                    const dirty = () => isFileDirty(file);
                    return (
                      <Button
                        accessibilityLabel={`Open repo file ${file.name}`}
                        selected={selected()}
                        onPress={() => openFile(file.path)}
                        class="h-7 flex-row items-center gap-1.5 rounded-md border border-transparent pl-5 pr-2 hover:bg-[#17171e] selected:border-[#2b3857] selected:bg-[#171f31] focus-visible:border-[#729ce3]"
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
            })}
          </Scroll>
        </View>
      )}

      <View class="min-h-0 min-w-0 flex-1 bg-[#0b0b0e]">
        <Scroll horizontal scrollbar={false} class="h-[35px] shrink-0 border-b border-[#24242a] bg-[#0e0e12]" contentClass="flex-row items-stretch">
          {() => openTabPaths().map((path) => {
            const file = repoBundle().files.find((entry) => entry.path === path);
            if (!file) return null;
            const active = () => activeFile()?.path === file.path;
            const dirty = () => isFileDirty(file);
            return (
              <View
                class={`group h-full shrink-0 flex-row items-center border-r border-[#24242a] border-t-2 ${active()
                  ? "border-t-[#5c8af5] bg-[#121217]"
                  : "border-t-transparent bg-[#0e0e12] hover:bg-[#15151b]"}`}
              >
                <Button
                  accessibilityLabel={`Repo tab ${file.name}`}
                  selected={active()}
                  onPress={() => openFile(file.path)}
                  class="h-full flex-row items-center gap-1.5 pl-3 pr-1.5 focus-visible:bg-[#1b1b24]"
                >
                  <Icon name="file" size={12} color={active() ? "#7da5f8" : "#6b6b78"} />
                  <Text class={`font-mono text-[11px] ${active() ? "font-medium text-[#ececf2]" : "text-[#858594]"}`}>
                    {file.name}
                  </Text>
                  {dirty() && <StatusDot color="#e9b343" />}
                </Button>
                <Button
                  accessibilityLabel={`Close repo tab ${file.name}`}
                  onPress={() => closeTab(file.path)}
                  class={`mr-1.5 h-5 w-5 items-center justify-center rounded hover:bg-[#23232d] focus-visible:border-[#729ce3] ${active() ? "opacity-100" : "opacity-0 group-hover:opacity-100"}`}
                >
                  <Icon name="close" size={10} color={active() ? "#9696a5" : "#747484"} />
                </Button>
              </View>
            );
          })}
        </Scroll>

        {() => activeFile() ? (
          <>
            <View class="h-[30px] shrink-0 flex-row items-center justify-between gap-2 border-b border-[#1f1f26] bg-[#0b0b0e] px-3">
              <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
                <Text class="shrink-0 font-mono text-[11px] text-[#6d6d7b]">{props.item.title}</Text>
                <Text class="shrink-0 font-mono text-[11px] text-[#4c4c58]">/</Text>
                <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#9b9ba9]">{activeFile()!.path}</Text>
              </View>
              <Text class={`shrink-0 font-mono text-[10px] ${activeDirty() ? "text-[#e9b343]" : "text-[#6d6d7b]"}`}>
                {activeDirty() ? "Modified" : "Writable"}
              </Text>
            </View>
            <View class="min-h-0 flex-1 bg-[#0b0b0e] pt-1.5">
              <Editor
                accessibilityLabel={`Repository code editor: ${activeFile()!.name}`}
                class="min-h-0 flex-1 bg-[#0b0b0e]"
                value={currentContent(activeFile()!)}
                language={activeFile()!.name}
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
                onChange={({ value }) => props.onDraftFile(fileKey(activeFile()!.path), value)}
              />
            </View>
          </>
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
