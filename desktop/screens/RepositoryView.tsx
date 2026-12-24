import { type JSX, Scroll, signal, View, cleanup, computed, effect, keymap, type ViewRef } from "nsh";
import { Text, scaleFont } from "./fontScale";
import { Button, DiffView, type EditorRef } from "nsh/base";
import type { SessionDto, WorkspaceDto, WorkspaceRepoDto } from "devcroft-next/native";
import { bufferKeyFor, repoKeyFor, type EditorStore } from "./editorStore";
import { FileEditor, type FileExcerpt } from "./FileEditor";
import { EditorTabs, editorTabBarClass } from "./EditorTabs";
import { shortSha } from "./hostUtils";
import { Icon, type CenterHeaderSlot } from "./workspaceUI";
import { isPaneFocused, paneBorderStyle, registerPane } from "./navigation/paneRegistry";
import { setActivePane } from "./navigation/navigationStore";
import { PaneFocusRing } from "./navigation/PaneFocusRing";

export function RepositoriesHome(props: {
  workspace: WorkspaceDto;
  onSelectRepo: (repoId: string) => void;
  onManageRepos: () => void;
}) {
  const activeRepos = computed(() => props.workspace.repos.filter((repo) => !repo.removedAtMs));
  const navTargets = computed(() => [...activeRepos().map((repo) => repo.workspaceRepoId), ""]);
  const cursorTarget = signal<string | null>(null);
  const effectiveCursor = computed(() => {
    const list = navTargets();
    const cur = cursorTarget();
    if (cur !== null && list.includes(cur)) return cur;
    return list[0] ?? "";
  });
  let homeContainerRef: ViewRef | undefined;
  const rowRefs = new Map<string, ViewRef>();

  const stepCursor = (delta: number) => {
    const list = navTargets();
    if (!list.length) return;
    const idx = Math.max(0, list.indexOf(effectiveCursor()));
    const next = list[Math.max(0, Math.min(list.length - 1, idx + delta))];
    if (next !== undefined) {
      cursorTarget.set(next);
      rowRefs.get(next)?.reveal({ vertical: "nearest", animated: false });
    }
  };

  effect(() => registerPane({
    id: "center",
    focusTarget: () => homeContainerRef,
    move: stepCursor,
    top: () => {
      const first = navTargets()[0];
      if (first !== undefined) {
        cursorTarget.set(first);
        rowRefs.get(first)?.reveal({ vertical: "nearest", animated: false });
      }
    },
    bottom: () => {
      const list = navTargets();
      const last = list[list.length - 1];
      if (last !== undefined) {
        cursorTarget.set(last);
        rowRefs.get(last)?.reveal({ vertical: "nearest", animated: false });
      }
    },
    activate: () => {
      props.onSelectRepo(effectiveCursor());
    },
  }));

  return (
    <View
      ref={(node) => { homeContainerRef = node; }}
      focusable
      onFocusIn={() => setActivePane("center")}
      class="relative min-h-0 min-w-0 flex-1 bg-dev-field"
    >
      <PaneFocusRing pane="center" />
      <Scroll accessibilityLabel="Repositories homepage" class="min-h-0 flex-1" contentClass="items-center px-6 py-8">
      <View class="w-full max-w-[760px] gap-6">
        <View class="flex-row items-start justify-between gap-3">
          <View class="min-w-0 flex-1 gap-1">
            <Text class="text-[18px] font-semibold text-[#f1f1f5]">Repositories</Text>
            <Text class="text-[12px] text-dev-caption">
              Choose a repository in {props.workspace.summary.name} to browse and edit files. Your last opened repository will reopen automatically next time.
            </Text>
          </View>
          <Button
            accessibilityLabel="Manage workspace repositories"
            onPress={props.onManageRepos}
            class="h-8 shrink-0 flex-row items-center gap-1.5 rounded-lg border border-dev-field-outline bg-[#17171d] px-3 hover:bg-[#22222c]"
          >
            <Icon name="settings" size={12} color="#9b9ba9" />
            <Text class="text-[12px] font-medium text-[#e4e4ec]">Manage Repos</Text>
          </Button>
        </View>

        <View class="gap-2.5">
          <Text class="text-[10.5px] font-semibold uppercase tracking-wide text-dev-subtle">
            Attached Repositories ({activeRepos().length})
          </Text>

          {activeRepos().length === 0 ? (
            <View class="items-center gap-3 rounded-xl border border-[#24242d] bg-[#111115] px-6 py-8">
              <Icon name="folder" size={20} color="#6d6d7b" />
              <Text class="text-[12.5px] text-dev-muted">No repositories attached to this workspace yet.</Text>
              <Button
                accessibilityLabel="Add repository in workspace settings"
                onPress={props.onManageRepos}
                class="h-8 flex-row items-center gap-1.5 rounded-lg bg-dev-foreground px-3.5 hover:bg-white"
              >
                <Icon name="plus" size={12} color="#141419" />
                <Text class="text-[12px] font-semibold text-dev-on-primary">Add Repository</Text>
              </Button>
            </View>
          ) : (
            <View class="gap-2">
              {activeRepos().map((repo) => {
                const isCursor = () => isPaneFocused("center") && effectiveCursor() === repo.workspaceRepoId;
                return (
                <Button
                  ref={(node) => { if (node) rowRefs.set(repo.workspaceRepoId, node); else rowRefs.delete(repo.workspaceRepoId); }}
                  accessibilityLabel={`Open repository ${repo.repoName}`}
                  onPress={() => props.onSelectRepo(repo.workspaceRepoId)}
                  class={`flex-row items-center gap-3 rounded-xl border px-4 py-3 hover:border-[#343442] hover:bg-[#16161d] ${
                    isCursor() ? "border-[#5d84d4] bg-[#161d2e]" : "border-[#24242d] bg-[#111115]"
                  }`}
                >
                  <View class="h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-[#273859] bg-[#131d31]">
                    <Icon name="folder" size={14} color="#7aa2f7" />
                  </View>
                  <View class="min-w-0 flex-1 gap-0.5">
                    <View class="flex-row items-center gap-2">
                      <Text class="font-mono text-[13px] font-semibold text-[#f0f0f5]">{repo.repoName}</Text>
                      <View class="flex-row items-center gap-1 rounded border border-[#262630] bg-[#0d0d11] px-1.5 py-0.5">
                        <Icon name="branch" size={10} color="#7c7c8a" />
                        <Text class="font-mono text-[10px] text-dev-muted">{repo.defaultBranch || "main"}</Text>
                      </View>
                      {repo.indexedCommitSha ? (
                        <Text class="font-mono text-[10px] text-[#64be94]">{shortSha(repo.indexedCommitSha)}</Text>
                      ) : null}
                    </View>
                    <Text class="line-clamp-1 font-mono text-[11px] text-[#6d6d7b]">{repo.cloneUrl}</Text>
                  </View>
                  <View class="shrink-0 flex-row items-center gap-1">
                    <Text class="text-[11.5px] font-medium text-dev-caption">Open</Text>
                    <Icon name="right" size={12} color="#7c7c8a" />
                  </View>
                </Button>
                );
              })}
            </View>
          )}
        </View>

        <View class="gap-2">
          <Text class="text-[10.5px] font-semibold uppercase tracking-wide text-dev-subtle">
            Workspace Root
          </Text>
          <Button
            ref={(node) => { if (node) rowRefs.set("", node); else rowRefs.delete(""); }}
            accessibilityLabel="Open Workspace Root"
            onPress={() => props.onSelectRepo("")}
            class={`flex-row items-center gap-3 rounded-xl border px-4 py-3 hover:border-[#30303b] hover:bg-[#15151c] ${
              isPaneFocused("center") && effectiveCursor() === ""
                ? "border-[#5d84d4] bg-[#161d2e]"
                : "border-[#22222a] bg-[#0f0f13]"
            }`}
          >
            <View class="h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-[#2a2a34] bg-[#16161d]">
              <Icon name="layers" size={14} color="#9b9ba9" />
            </View>
            <View class="min-w-0 flex-1 gap-0.5">
              <Text class="font-mono text-[12.5px] font-semibold text-[#dcdce6]">Workspace Root</Text>
              <Text class="font-mono text-[11px] text-[#757584]">AGENTS.md · skills/ · Workspace-level instructions</Text>
            </View>
            <View class="shrink-0 flex-row items-center gap-1">
              <Text class="text-[11.5px] font-medium text-dev-subtle">Open</Text>
              <Icon name="right" size={12} color="#6d6d7b" />
            </View>
          </Button>
        </View>
      </View>
    </Scroll>
    </View>
  );
}

export function RepositoryView(props: {
  workspaceId: string;
  repo: WorkspaceRepoDto | null;
  store: EditorStore;
  session?: SessionDto;
  lockOwner: (attemptId: string) => { title: string; conversationId: string } | undefined;
  onOpenThread: (id: string) => void;
  actions?: () => JSX.Element;
  onCenterHeader: (slot: CenterHeaderSlot | null, owner?: CenterHeaderSlot) => void;
  onAsk?: (excerpt?: FileExcerpt) => void;
  onDirtyChange?: (dirty: boolean, save: () => void) => void;
}) {
  const targetRepoId = computed(() => props.repo?.workspaceRepoId ?? "");
  const targetDisplayName = computed(() => props.repo?.repoName ?? "Workspace Root");

  const sessionId = () => props.session?.summary.sessionId ?? "";
  const scope = () => sessionId() ? "session_repo" : "workspace_root";
  const activeRepo = computed(() => props.session?.repos.find((repo) => repo.workspaceRepoId === targetRepoId()));
  const activeRepoKey = computed(() =>
    repoKeyFor(scope(), props.workspaceId, sessionId(), targetRepoId()),
  );

  effect(() => {
    const key = activeRepoKey();
    if (!props.store.fileListsByRepo()[key]) {
      void props.store.loadFiles(scope(), props.workspaceId, sessionId(), targetRepoId());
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
      ? bufferKeyFor(scope(), props.workspaceId, sessionId(), targetRepoId(), path)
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
  const lockAttemptId = computed(() =>
    activeRepo()?.writeLockAttemptId || activeBuffer()?.lockedByAttemptId || "",
  );
  const isLocked = computed(() => !!lockAttemptId() || !!activeBuffer()?.readOnly);
  const owner = computed(() => {
    const buffer = activeBuffer();
    const id = buffer?.lockedByConversationId;
    if (props.session && id && buffer.lockedByAttemptId === lockAttemptId()) {
      if (id === props.session.mainConversationId) return { title: "Main", conversationId: id };
      const thread = [...props.session.childConversations, ...props.session.reviewConversations]
        .find((item) => item.conversationId === id);
      if (thread) return thread;
    }
    return lockAttemptId() ? props.lockOwner(lockAttemptId()) : undefined;
  });
  const LockNotice = () => () => isLocked() && activeRepo() && (
    <View accessibilityLabel="Write lock warning"
      class="shrink-0 flex-row items-center gap-2 border-b border-[#49361c] bg-[#231c12] px-3 py-1.5">
      <Icon name="lock" size={12} color="#eaa735" />
      <Text class="min-w-0 flex-1 text-[11px] text-[#f1cb75]">
        Read-only — {owner()?.title || "An agent"} holds the write lock on {activeRepo()!.repoName}.
      </Text>
      {owner() && (
        <Button accessibilityLabel="Open lock owner thread" onPress={() => props.onOpenThread(owner()!.conversationId)}
          class="h-6 shrink-0 justify-center rounded-md border border-[#694b20] bg-[#352611] px-2 hover:bg-[#463418]">
          <Text class="text-[11px] text-[#ffe295]">Open thread</Text>
        </Button>
      )}
    </View>
  );

  const isDirty = computed(() => {
    const buf = activeBuffer();
    return !!buf && !isLocked() && buf.content !== buf.savedContent;
  });

  const saveActive = async (): Promise<boolean> => {
    const key = activeBufferKey();
    if (!key || isLocked()) return false;
    if (!isDirty()) return true;
    return props.store.saveBuffer(key);
  };

  const closeActiveTab = () => {
    const path = activePath();
    if (path) {
      props.store.closeTab(scope(), props.workspaceId, sessionId(), targetRepoId(), path);
    }
  };

  let codeContainerRef: ViewRef | undefined;
  let activeEditorRef: EditorRef | undefined;
  const scrolled = signal(false);
  effect(() => { activeBufferKey(); activeBuffer()?.previewOpen; scrolled.set(false); });
  const header: CenterHeaderSlot = {
    scrolledTitle: () => scrolled() && activePath() ? `${activePath().split("/").pop()} · ${targetDisplayName()}` : undefined,
    scrollToTop: () => activeEditorRef?.setScrollOffset({ x: 0, y: 0 }),
  };
  props.onCenterHeader(header);
  cleanup(() => props.onCenterHeader(null, header));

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
      class="min-h-0 min-w-0 flex-1 border border-transparent bg-dev-canvas"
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
              class="h-6 items-center justify-center rounded-md border border-[#363644] bg-dev-card px-2"
            >
              <Text class="text-[10.5px] font-medium text-[#d8d8e4]">Keep draft</Text>
            </Button>
          </View>
        )}

        {() => (activeBuffer()?.error ? (
          <View class="shrink-0 border-b border-[#5f3134] bg-[#241315] px-3 py-1.5">
            <Text role="alert" class="text-[11px] text-dev-error-label">{activeBuffer()!.error}</Text>
          </View>
        ) : null)}

        <View class={editorTabBarClass}>
          <EditorTabs store={props.store} scope={scope()} workspaceId={props.workspaceId}
            sessionId={sessionId()} repoId={targetRepoId()} paths={openTabPaths()} activePath={activePath()} />
          {props.actions?.()}
        </View>

        {editorState() !== "file" && <LockNotice />}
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
                class="min-h-0 flex-1 bg-dev-field"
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
              readOnly={isLocked()}
              notice={() => <LockNotice />}
              onAsk={props.onAsk}
              onScroll={(y) => scrolled.set(y > 44)}
              onTogglePreview={() => props.store.togglePreview(key)}
              onChange={(value) => { if (!isLocked()) props.store.updateDraft(key, value); }}
              onSave={saveActive}
              onClose={closeActiveTab}
              onEditorRef={(ref) => { activeEditorRef = ref; }}
            />
          );
        }}
    </View>
  );
}
