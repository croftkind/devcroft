import { token, type JSX, signal, View, cleanup, computed, effect, keymap, type ViewRef } from "nsh";
import { Text, scaleFont } from "./fontScale";
import { DiffView, type EditorRef } from "nsh/base";
import { Button } from "../ui";
import type { SessionDto, WorkspaceRepoDto } from "devcroft/native";
import { bufferKeyFor, repoKeyFor, type EditorStore } from "./editorStore";
import { FileEditor, type FileExcerpt } from "./FileEditor";
import { EditorTabs, editorTabBarClass } from "./EditorTabs";
import { Icon, type CenterHeaderSlot } from "./workspaceUI";
import { paneBorderStyle, registerPane } from "./navigation/paneRegistry";
import { setActivePane } from "./navigation/navigationStore";

export function createSharedEditor(props: {
  workspaceId: string;
  repo: WorkspaceRepoDto | null;
  store: EditorStore;
  session?: SessionDto;
  lockOwner: (attemptId: string) => { title: string; conversationId: string } | undefined;
  onOpenThread: (id: string) => void;
  actions?: () => JSX.Element;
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
      class="shrink-0 flex-row items-center gap-2 border-b border-dev-caution/35 bg-dev-caution/10 px-3 py-1.5">
      <Icon name="lock" size={12} color={token("dev-caution")} />
      <Text class="min-w-0 flex-1 text-xs text-dev-caution">
        Read-only — {owner()?.title || "An agent"} holds the write lock on {activeRepo()!.repoName}.
      </Text>
      {owner() && (
        <Button embedded accessibilityLabel="Open lock owner thread" onPress={() => props.onOpenThread(owner()!.conversationId)}
          class="h-6 shrink-0 justify-center rounded-md border border-dev-caution/35 bg-dev-caution/10 px-2 hover:bg-dev-caution/20">
          <Text class="text-xs text-dev-caution">Open thread</Text>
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

  return { header, render: () => (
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
            class="shrink-0 flex-row flex-wrap items-center gap-2 border-b border-dev-caution/35 bg-dev-caution/10 px-3 py-1.5"
          >
            <Icon name="alert" size={12} color={token("dev-caution")} />
            <Text class="min-w-0 flex-1 text-xs text-dev-caution">
              File changed on disk while you have unsaved edits.
            </Text>
            <Button embedded
              accessibilityLabel="Compare repository disk changes"
              onPress={() => props.store.toggleCompare(activeBufferKey())}
              class="h-6 items-center justify-center rounded-md border border-dev-caution/35 bg-dev-caution/10 px-2"
            >
              <Text class="text-(length:--text-meta) font-medium text-dev-caution">
                {activeBuffer()!.compareOpen ? "Hide Compare" : "Compare"}
              </Text>
            </Button>
            <Button embedded
              accessibilityLabel="Reload repository file from disk"
              onPress={() => props.store.reloadFromDisk(activeBufferKey())}
              class="h-6 items-center justify-center rounded-md border border-dev-positive/35 bg-dev-positive/10 px-2"
            >
              <Text class="text-(length:--text-meta) font-medium text-dev-positive">Reload from disk</Text>
            </Button>
            <Button embedded
              accessibilityLabel="Keep repository draft"
              onPress={() => props.store.keepDraft(activeBufferKey())}
              class="h-6 items-center justify-center rounded-md border border-dev-link/35 bg-dev-card px-2"
            >
              <Text class="text-(length:--text-meta) font-medium text-dev-body">Keep draft</Text>
            </Button>
          </View>
        )}

        {() => (activeBuffer()?.error ? (
          <View class="shrink-0 border-b border-dev-negative/35 bg-dev-negative/10 px-3 py-1.5">
            <Text role="alert" class="text-xs text-dev-error-label">{activeBuffer()!.error}</Text>
          </View>
        ) : null)}

        <View class={editorTabBarClass}>
          <EditorTabs store={props.store} scope={scope()} workspaceId={props.workspaceId}
            sessionId={sessionId()} repoId={targetRepoId()} paths={openTabPaths()} activePath={activePath()} />
          {props.repo && !props.session && <Text class="text-xs text-dev-caption">Read-only mirror</Text>}
          {props.actions?.()}
        </View>

        {editorState() !== "file" && <LockNotice />}
        {() => {
          const key = activeBufferKey();
          const state = editorState();
          if (state === "empty") {
            return (
              <View class="min-h-0 flex-1 items-center justify-center gap-2 p-6">
                <Icon name="file" size={20} color={token("dev-subtle")} />
                <Text class="text-xs text-dev-muted">Select a file from the Explorer to open it.</Text>
              </View>
            );
          }
          if (state === "loading") {
            return (
              <View class="min-h-0 flex-1 items-center justify-center">
                <Text class="text-xs text-dev-muted">Loading {activePath()}…</Text>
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
  ) };
}
