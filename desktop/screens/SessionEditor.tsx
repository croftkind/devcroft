import { Scroll, View, cleanup, computed, effect, keymap, signal, windowSize, type ViewRef } from "nsh";
import { Text, Input, scaleFont } from "./fontScale";
import { Button, DiffView, Menu, MenuButton, MenuItem, type EditorRef } from "nsh/base";
import { HostBridge, type SessionDto, type SessionRepoDto, type WorkspaceRepoDto } from "devcroft-next/native";
import {
  bufferKeyFor,
  repoKeyFor,
  scopeIdFor,
  type EditorStore,
} from "./editorStore";
import { preferredExternalEditor } from "./editorPreference";
import { EditorFileList } from "./EditorFileList";
import { FileEditor } from "./FileEditor";
import { createFolderExpansion } from "./FileTree";
import { appSidebarWidth, Icon, StatusDot } from "./workspaceUI";
import { PaneFocusRing } from "./navigation/PaneFocusRing";
import { focusPane, paneBorderStyle, registerPane } from "./navigation/paneRegistry";
import { setActivePane } from "./navigation/navigationStore";

export function SessionEditor(props: {
  workspaceId: string;
  session: SessionDto;
  initialRepoId?: string;
  store: EditorStore;
  workspaceRepos: readonly WorkspaceRepoDto[];
  onCheckoutRepo: (repoId: string) => Promise<void>;
  lockOwner: (attemptId: string) => { title: string; conversationId: string } | undefined;
  onOpenThread: (id: string) => void;
  sidebarOpen: boolean;
}) {
  const explorerActions = signal(false);
  const externalStatus = signal("");
  const selectedFolder = signal("");
  const treeAction = signal<null | {
    kind: "create-file" | "create-folder" | "rename" | "delete";
    workspaceId: string;
    sessionId: string;
    repoId: string;
    targetPath: string;
    isDir: boolean;
  }>(null);
  const treeInput = signal("");
  const treeError = signal("");
  const treeBusy = signal(false);

  const sessionScopeId = computed(() =>
    scopeIdFor("session_repo", props.workspaceId, props.session.summary.sessionId),
  );
  const repositories = computed(() => props.session.repos.filter((repo) => repo.checkoutPhase === "ready"));
  const availableRepos = computed(() => props.workspaceRepos.filter((repo) =>
    !repositories().some((entry) => entry.workspaceRepoId === repo.workspaceRepoId)));
  const checkingOut = signal(false);
  const checkoutError = signal("");
  const checkoutForEditor = async (repoId: string) => {
    if (checkingOut()) return;
    const scope = sessionScopeId();
    checkingOut.set(true);
    checkoutError.set("");
    try {
      await props.onCheckoutRepo(repoId);
      if (scope === sessionScopeId()) props.store.setSelectedRepo(scope, repoId);
    } catch (error) {
      checkoutError.set(String(error));
    } finally {
      checkingOut.set(false);
    }
  };

  effect(() => {
    const initial = props.initialRepoId;
    if (initial && repositories().some((r) => r.workspaceRepoId === initial)) {
      props.store.setSelectedRepo(sessionScopeId(), initial);
    }
  });

  const activeRepo = computed<SessionRepoDto | undefined>(() => {
    const chosenId = props.store.selectedRepoByScope()[sessionScopeId()];
    return repositories().find((r) => r.workspaceRepoId === chosenId) ?? repositories()[0];
  });

  const activeRepoKey = computed(() => {
    const repo = activeRepo();
    return repo
      ? repoKeyFor("session_repo", props.workspaceId, props.session.summary.sessionId, repo.workspaceRepoId)
      : "";
  });

  effect(() => {
    const repo = activeRepo();
    const key = activeRepoKey();
    selectedFolder.set("");
    treeAction.set(null);
    treeError.set("");
    if (!repo) return;
    if (!props.store.fileListsByRepo()[key]) {
      void props.store.loadFiles("session_repo", props.workspaceId, props.session.summary.sessionId, repo.workspaceRepoId);
    }
  });

  const folderExpansion = createFolderExpansion(activeRepoKey, { defaultExpanded: false });
  const fileListState = computed(() => props.store.fileListsByRepo()[activeRepoKey()]);
  const openTabPaths = computed(() => props.store.openTabsByRepo()[activeRepoKey()] ?? []);
  const fileCount = computed(() => fileListState()?.entries.filter((entry) => !entry.isDir).length ?? 0);
  const activePath = computed(() => {
    const saved = props.store.activeTabByRepo()[activeRepoKey()];
    const tabs = openTabPaths();
    if (saved && tabs.includes(saved)) return saved;
    return tabs[0] ?? "";
  });

  const activeBufferKey = computed(() => {
    const repo = activeRepo();
    const path = activePath();
    if (!repo || !path) return "";
    return bufferKeyFor("session_repo", props.workspaceId, props.session.summary.sessionId, repo.workspaceRepoId, path);
  });
  const activeBuffer = computed(() => {
    const key = activeBufferKey();
    return key ? props.store.buffers()[key] : undefined;
  });
  const editorState = computed(() => {
    const buffer = activeBuffer();
    if (!buffer || !activeRepo()) return "empty";
    if (buffer.loading) return "loading";
    return buffer.compareOpen ? "compare" : "file";
  });

  const lockAttemptId = computed(() =>
    activeRepo()?.writeLockAttemptId || activeBuffer()?.lockedByAttemptId || "",
  );
  const isLocked = computed(() => !!lockAttemptId() || !!activeBuffer()?.readOnly);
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
    const repo = activeRepo();
    const path = activePath();
    if (repo && path) {
      props.store.closeTab("session_repo", props.workspaceId, props.session.summary.sessionId, repo.workspaceRepoId, path);
    }
  };

  let treeContainerRef: ViewRef | undefined;
  let codeContainerRef: ViewRef | undefined;
  let activeEditorRef: EditorRef | undefined;
  const treeFileEntries = computed(() =>
    (fileListState()?.entries ?? []).filter((entry) => !entry.isDir),
  );
  const treeCursorPath = signal("");

  effect(() => {
    const unregTree = registerPane({
      id: "editor-tree",
      isVisible: () => showExplorer(),
      focusTarget: () => treeContainerRef,
      move: (delta) => {
        const files = treeFileEntries();
        if (!files.length) return;
        const cur = treeCursorPath() || activePath();
        const idx = Math.max(0, files.findIndex((f) => f.relPath === cur));
        const next = files[Math.max(0, Math.min(files.length - 1, idx + delta))];
        if (next) treeCursorPath.set(next.relPath);
      },
      top: () => {
        const first = treeFileEntries()[0];
        if (first) treeCursorPath.set(first.relPath);
      },
      bottom: () => {
        const files = treeFileEntries();
        const last = files[files.length - 1];
        if (last) treeCursorPath.set(last.relPath);
      },
      activate: () => {
        const repo = activeRepo();
        const target = treeCursorPath() || activePath() || treeFileEntries()[0]?.relPath;
        if (repo && target) {
          void props.store.openFile("session_repo", props.workspaceId, props.session.summary.sessionId, repo.workspaceRepoId, target);
          focusPane("editor-code");
        }
      },
    });
    const unregCode = registerPane({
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
    });
    return () => {
      unregTree();
      unregCode();
    };
  });

  cleanup(keymap.bind("mod+s", () => saveActive(), { when: "always", overFocused: true }));

  const openExternal = async () => {
    const repo = activeRepo();
    if (!repo) return;
    const editorPref = preferredExternalEditor();
    externalStatus.set("Opening…");
    try {
      await HostBridge.openExternalEditor(editorPref.target, props.workspaceId, repo.canonicalRelPath);
      externalStatus.set("Opened");
    } catch (err) {
      externalStatus.set(String(err));
    }
  };

  const activeTreeTarget = computed(() => {
    const folder = selectedFolder();
    if (folder) return { path: folder, isDir: true };
    const file = activePath();
    if (file) return { path: file, isDir: false };
    return null;
  });

  const openTreeAction = (kind: "create-file" | "create-folder" | "rename" | "delete") => {
    const repo = activeRepo();
    if (isLocked() || !repo) return;
    const target = activeTreeTarget();
    if ((kind === "rename" || kind === "delete") && !target) return;
    treeError.set("");
    treeAction.set({
      kind,
      workspaceId: props.workspaceId,
      sessionId: props.session.summary.sessionId,
      repoId: repo.workspaceRepoId,
      targetPath: target?.path ?? "",
      isDir: target?.isDir ?? false,
    });
    if (kind === "rename" && target) {
      treeInput.set(target.path);
    } else if (kind === "create-file" || kind === "create-folder") {
      const dir = target
        ? target.isDir
          ? `${target.path}/`
          : target.path.includes("/")
            ? `${target.path.slice(0, target.path.lastIndexOf("/") + 1)}`
            : ""
        : "";
      treeInput.set(dir);
    } else {
      treeInput.set("");
    }
  };

  const submitTreeAction = async () => {
    const action = treeAction();
    const repo = activeRepo();
    if (
      !action
      || !repo
      || repo.workspaceRepoId !== action.repoId
      || props.workspaceId !== action.workspaceId
      || props.session.summary.sessionId !== action.sessionId
      || isLocked()
      || treeBusy()
    ) {
      return;
    }
    const stillSameContext = () =>
      activeRepo()?.workspaceRepoId === action.repoId
      && props.workspaceId === action.workspaceId
      && props.session.summary.sessionId === action.sessionId;

    treeBusy.set(true);
    treeError.set("");
    try {
      if (action.kind === "create-file" || action.kind === "create-folder") {
        const path = treeInput().trim();
        if (!path) {
          treeError.set("Path is required.");
          return;
        }
        await props.store.createEntry(
          "session_repo",
          action.workspaceId,
          action.sessionId,
          action.repoId,
          path,
          action.kind === "create-folder",
          "",
        );
        if (!stillSameContext()) return;
        if (action.kind === "create-folder") {
          selectedFolder.set(path.replace(/^\/+|\/+$/g, ""));
        } else {
          selectedFolder.set("");
        }
      } else if (action.kind === "rename") {
        const nextPath = treeInput().trim();
        if (!nextPath || nextPath === action.targetPath) {
          treeAction.set(null);
          return;
        }
        await props.store.renameEntry(
          "session_repo",
          action.workspaceId,
          action.sessionId,
          action.repoId,
          action.targetPath,
          nextPath,
        );
        if (!stillSameContext()) return;
        if (action.isDir) {
          selectedFolder.set(nextPath.replace(/^\/+|\/+$/g, ""));
        }
      } else if (action.kind === "delete") {
        await props.store.deleteEntry(
          "session_repo",
          action.workspaceId,
          action.sessionId,
          action.repoId,
          action.targetPath,
          action.isDir,
        );
        if (!stillSameContext()) return;
        if (action.isDir && selectedFolder() === action.targetPath) {
          selectedFolder.set("");
        }
      }
      treeAction.set(null);
      treeInput.set("");
    } catch (err) {
      if (stillSameContext()) {
        treeError.set(err instanceof Error ? err.message : String(err));
      }
    } finally {
      treeBusy.set(false);
    }
  };

  const showExplorer = () => props.sidebarOpen;
  const owner = computed(() => {
    const buffer = activeBuffer();
    const id = buffer?.lockedByConversationId;
    if (id && buffer.lockedByAttemptId === lockAttemptId()) {
      if (id === props.session.mainConversationId) return { title: "Main", conversationId: id };
      const thread = [...props.session.childConversations, ...props.session.reviewConversations]
        .find((item) => item.conversationId === id);
      if (thread) return thread;
    }
    return lockAttemptId() ? props.lockOwner(lockAttemptId()) : undefined;
  });
  const LockNotice = () => () => isLocked() && activeRepo() && (
    <View accessibilityLabel="Write lock warning"
      class="shrink-0 flex-row items-center gap-2 border-b border-[#49361c] bg-[#19140e] px-3 py-1.5">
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

  const sidebarDocked = () => windowSize().width >= 800;
  const fileName = (path: string) => path.split("/").pop() ?? path;

  return (
    <View accessibilityLabel="Session editor" class="relative min-h-0 min-w-0 flex-1 bg-[#121214]">
        <View class="relative min-h-0 flex-1 flex-row">
          {() => showExplorer() && (
            <View
              ref={(node) => { treeContainerRef = node; }}
              focusable
              onFocusIn={() => setActivePane("editor-tree")}
              accessibilityLabel="Editor explorer"
              class={`min-h-0 shrink-0 border-r border-[#24242a] bg-[#101016] ${sidebarDocked() ? "relative" : "absolute bottom-0 left-0 top-0 z-10 shadow-xl"}`}
              style={{ width: appSidebarWidth() }}
            >
              <PaneFocusRing pane="editor-tree" />
              <View class="border-b border-[#222228] px-1.5 pb-1.5">
                {activeRepo() ? (
                  <Menu
                    align="start"
                    offset={4}
                    popupClass="rounded-lg border border-[#303037] bg-[#151518] p-1 shadow-xl"
                    popupStyle={{ width: 224 }}
                    trigger={
                      <View
                        role="button"
                        accessibilityLabel="Editor repository"
                        accessibilityHint={activeRepo()!.repoName}
                        class="h-[30px] flex-row items-center gap-1.5 rounded-lg border border-[#2a2a32] bg-[#19191f] px-2 hover:bg-[#1c1c23]"
                      >
                        <Icon name="folder" size={12} color="#779cf2" />
                        <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] font-medium text-[#e4e4ec]">
                          {activeRepo()!.repoName}
                        </Text>
                        {isLocked() && <Icon name="lock" size={11} color="#eaa735" />}
                        <Icon name="chevron" size={11} color="#7c7c8a" />
                      </View>
                    }
                  >
                    {repositories().map((repo) => (
                      <MenuItem
                        accessibilityLabel={`Editor repository: ${repo.repoName}`}
                        role="menuitemradio"
                        checked={repo.workspaceRepoId === activeRepo()!.workspaceRepoId}
                        class="relative h-7 flex-row items-center gap-2 rounded-md px-2 pr-6 hover:bg-[#202026] checked:bg-[#232329]"
                        indicatorClass="absolute right-2"
                        indicator={
                          <View>
                            {repo.workspaceRepoId === activeRepo()!.workspaceRepoId && (
                              <Icon name="check" size={11} color="#62c99d" />
                            )}
                          </View>
                        }
                        onSelect={() => props.store.setSelectedRepo(sessionScopeId(), repo.workspaceRepoId)}
                      >
                        <Icon
                          name={repo.writeLockAttemptId ? "lock" : "folder"}
                          size={11}
                          color={repo.writeLockAttemptId ? "#eaa735" : "#8b8b99"}
                        />
                        <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#dedee6]">
                          {repo.repoName}
                        </Text>
                      </MenuItem>
                    ))}
                  </Menu>
                ) : (
                  <Text class="text-[11px] text-[#8a8a9a]">No repositories checked out.</Text>
                )}
                {props.session.summary.cleanupPhase === "active" && availableRepos().length > 0 && (
                  <MenuButton
                    accessibilityLabel="Check out to edit"
                    disabled={checkingOut()}
                    class="h-7 flex-row items-center gap-1 rounded px-1 hover:bg-[#1a1a22]"
                    items={availableRepos().map((repo) => ({ id: repo.workspaceRepoId, label: repo.repoName }))}
                    onSelect={({ id }) => void checkoutForEditor(id)}
                  >
                    <Icon name="plus" size={10} />
                    <Text class="text-[11px] text-[#a4baf0]">{checkingOut() ? "Checking out…" : "Check out to edit"}</Text>
                  </MenuButton>
                )}
                {checkoutError() && <Text role="alert" class="text-[11px] text-[#f09a9e]">{checkoutError()}</Text>}
              </View>

              <View class="h-8 shrink-0 flex-row items-center gap-1 px-2.5">
                <Text class="flex-1 text-[10px] uppercase tracking-[0.6px] text-[#777785]">Explorer</Text>
                <Text class="font-mono text-[10px] text-[#777785]">{fileCount()}{fileListState()?.truncated ? "+" : ""}</Text>
                <Button accessibilityLabel="Explorer actions" accessibilityState={{ expanded: explorerActions() }}
                  onPress={() => explorerActions.update((open) => !open)}
                  class="h-6 w-5 items-center justify-center rounded-md hover:bg-[#292931]">
                  <Icon name="more" size={13} />
                </Button>
              </View>
              {explorerActions() && (
                <View class="mx-1.5 mb-1 flex-row flex-wrap items-center gap-1">
                  <Button
                    accessibilityLabel="New file"
                    disabled={isLocked() || !activeRepo()}
                    onPress={() => openTreeAction("create-file")}
                    class="h-5 items-center justify-center rounded border border-[#27272e] bg-[#141418] px-1.5 hover:bg-[#202028] disabled:opacity-40"
                  >
                    <Text class="text-[10px] font-medium text-[#c8c8d4]">+ File</Text>
                  </Button>
                  <Button
                    accessibilityLabel="New folder"
                    disabled={isLocked() || !activeRepo()}
                    onPress={() => openTreeAction("create-folder")}
                    class="h-5 items-center justify-center rounded border border-[#27272e] bg-[#141418] px-1.5 hover:bg-[#202028] disabled:opacity-40"
                  >
                    <Text class="text-[10px] font-medium text-[#c8c8d4]">+ Folder</Text>
                  </Button>
                  <Button
                    accessibilityLabel="Rename selected entry"
                    disabled={isLocked() || !activeTreeTarget()}
                    onPress={() => openTreeAction("rename")}
                    class="h-5 items-center justify-center rounded border border-[#27272e] bg-[#141418] px-1.5 hover:bg-[#202028] disabled:opacity-40"
                  >
                    <Text class="text-[10px] font-medium text-[#c8c8d4]">Rename</Text>
                  </Button>
                  <Button
                    accessibilityLabel="Delete selected entry"
                    disabled={isLocked() || !activeTreeTarget()}
                    onPress={() => openTreeAction("delete")}
                    class="h-5 items-center justify-center rounded border border-[#3a262a] bg-[#1a1316] px-1.5 hover:bg-[#2a1a1f] disabled:opacity-40"
                  >
                    <Text class="text-[10px] font-medium text-[#e69ca1]">Delete</Text>
                  </Button>
                  <Button
                    accessibilityLabel="Refresh file list"
                    onPress={() => {
                      const repo = activeRepo();
                      if (repo) {
                        void props.store.loadFiles("session_repo", props.workspaceId, props.session.summary.sessionId, repo.workspaceRepoId);
                        void props.store.refreshOpenBuffersForSession(props.workspaceId, props.session.summary.sessionId);
                      }
                    }}
                    class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-[#27272e] bg-[#151519] px-2 hover:bg-[#202028]"
                  >
                    <Icon name="refresh" size={11} color="#9b9ba9" />
                  </Button>
                </View>
              )}

              {() => {
                const action = treeAction();
                if (!action) return null;
                const title =
                  action.kind === "create-file"
                    ? "New file path"
                    : action.kind === "create-folder"
                      ? "New folder path"
                      : action.kind === "rename"
                        ? "Rename file"
                        : `Delete ${action.targetPath}?`;
                return (
                  <View class="mx-2 mb-2 gap-1.5 rounded-lg border border-[#2e2e38] bg-[#14141a] p-2">
                    <Text class="text-[10.5px] font-medium text-[#d8d8e4]">{title}</Text>
                    {action.kind !== "delete" && (
                      <Input
                        accessibilityLabel="File tree mutation path"
                        value={treeInput()}
                        onChange={({ value }) => treeInput.set(value)}
                        submitBehavior="submit"
                        onSubmit={() => void submitTreeAction()}
                        placeholder="src/new_file.ts"
                        class="h-7 rounded border border-[#2d2d37] bg-[#0f0f13] px-2 font-mono text-[11px] text-[#ededf2]"
                      />
                    )}
                    {treeError() && (
                      <Text role="alert" class="text-[10.5px] text-[#f2a8ac]">{treeError()}</Text>
                    )}
                    <View class="flex-row items-center justify-end gap-1.5">
                      <Button
                        accessibilityLabel="Cancel file tree action"
                        onPress={() => {
                          treeAction.set(null);
                          treeError.set("");
                        }}
                        class="h-6 items-center justify-center rounded border border-[#2a2a33] bg-[#17171d] px-2 hover:bg-[#23232c]"
                      >
                        <Text class="text-[10.5px] text-[#b4b4c2]">Cancel</Text>
                      </Button>
                      <Button
                        accessibilityLabel="Confirm file tree action"
                        disabled={treeBusy()}
                        onPress={() => void submitTreeAction()}
                        class={`h-6 items-center justify-center rounded px-2 ${
                          action.kind === "delete"
                            ? "bg-[#9c323b] hover:bg-[#b53d47]"
                            : "bg-[#3d6ee8] hover:bg-[#4c7cf0]"
                        }`}
                      >
                        <Text class="text-[10.5px] font-medium text-white">
                          {treeBusy() ? "…" : action.kind === "delete" ? "Delete" : "Apply"}
                        </Text>
                      </Button>
                    </View>
                  </View>
                );
              }}

              <EditorFileList
                state={fileListState()}
                expansion={folderExpansion}
                activePath={selectedFolder() ? "" : activePath()}
                selectedFolder={selectedFolder()}
                onSelectFolder={(path) => selectedFolder.set(path)}
                isDirty={(path) => {
                  const repo = activeRepo();
                  if (!repo) return false;
                  const buffer = props.store.buffers()[bufferKeyFor(
                    "session_repo", props.workspaceId, props.session.summary.sessionId, repo.workspaceRepoId, path,
                  )];
                  return !!buffer && buffer.content !== buffer.savedContent;
                }}
                onOpen={(path) => {
                  selectedFolder.set("");
                  setActivePane("editor-tree");
                  const repo = activeRepo();
                  if (repo) props.store.openFile("session_repo", props.workspaceId, props.session.summary.sessionId, repo.workspaceRepoId, path);
                }}
              />
            </View>
          )}

          <View
            ref={(node) => { codeContainerRef = node; }}
            focusable
            onFocusIn={() => setActivePane("editor-code")}
            class="min-h-0 min-w-0 flex-1 border border-transparent bg-[#0b0b0e]"
            style={paneBorderStyle("editor-code")}
          >
            <View accessibilityLabel="Editor tabs and actions" class="h-[35px] shrink-0 flex-row items-center gap-1.5 border-b border-[#24242a] bg-[#0b0b0e] pr-2">
              <Scroll horizontal class="h-full min-w-0 flex-1" contentClass="flex-row items-stretch gap-0.5 px-1 pt-1">
                {() => openTabPaths().map((path) => {
                  const name = fileName(path);
                  const active = () => activePath() === path;
                  const bKey = activeRepo()
                    ? bufferKeyFor("session_repo", props.workspaceId, props.session.summary.sessionId, activeRepo()!.workspaceRepoId, path)
                    : "";
                  const buf = () => props.store.buffers()[bKey];
                  const dirty = () => !!buf() && buf()!.content !== buf()!.savedContent;
                  return (
                    <View
                      class={`group h-full shrink-0 flex-row items-center rounded-t-md border border-b-0 ${
                        active()
                          ? "border-[#24242a] bg-[#09090b]"
                          : "border-transparent hover:bg-[#15151b]"
                      }`}
                    >
                      <Button
                        accessibilityLabel={`Tab ${name}`}
                        selected={active()}
                        onPress={() => {
                          if (activeRepo()) {
                            props.store.openFile("session_repo", props.workspaceId, props.session.summary.sessionId, activeRepo()!.workspaceRepoId, path);
                          }
                        }}
                        class="h-full flex-row items-center gap-1.5 pl-2 pr-1"
                      >
                        <Icon name="fileCode" size={11} color={active() ? "#7da5f8" : "#6b6b78"} />
                        <Text class={`font-mono text-[11px] ${active() ? "font-medium text-[#ececf2]" : "text-[#858594]"}`}>
                          {name}
                        </Text>
                        {dirty() && <StatusDot color="#e9b343" />}
                      </Button>
                      <Button
                        accessibilityLabel={`Close tab ${name}`}
                        onPress={() => {
                          if (activeRepo()) {
                            props.store.closeTab("session_repo", props.workspaceId, props.session.summary.sessionId, activeRepo()!.workspaceRepoId, path);
                          }
                        }}
                        class={`mr-1.5 h-5 w-5 items-center justify-center rounded hover:bg-[#23232d] ${active() ? "opacity-100" : "opacity-0 group-hover:opacity-100"}`}
                      >
                        <Icon name="close" size={10} color={active() ? "#9696a5" : "#747484"} />
                      </Button>
                    </View>
                  );
                })}
              </Scroll>
              <View class="mr-0.5 h-full w-px bg-[#24242a]" />
              <Button
                accessibilityLabel={isDirty() ? "Save file" : "Saved"}
                disabled={!isDirty() || !!activeBuffer()?.saving}
                onPress={saveActive}
                class={`h-6 shrink-0 flex-row items-center gap-1 rounded-md border px-2 ${
                  isDirty()
                    ? "border-[#355c4c] bg-[#162922] hover:bg-[#1d362c]"
                    : "border-[#27272e] bg-[#151519] opacity-80"
                }`}
              >
                <Icon name="check" size={11} color={isDirty() ? "#62c99d" : "#6c6c79"} />
                <Text class={`text-[11px] font-medium ${isDirty() ? "text-[#74d6af]" : "text-[#7a7a88]"}`}>
                  {activeBuffer()?.saving ? "Saving…" : isDirty() ? "Save" : "Saved"}
                </Text>
              </Button>
              <Button
                accessibilityLabel={`Open in ${preferredExternalEditor().label}`}
                onPress={() => void openExternal()}
                class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-[#29292e] bg-[#161619] px-2 hover:bg-[#1e2433]"
              >
                <Icon name="externalLink" size={11} color="#7aa2f7" />
                <Text class="text-[11px] font-medium text-[#dce4f7]">
                  {externalStatus() || preferredExternalEditor().label}
                </Text>
              </Button>
            </View>

            {editorState() !== "file" && <LockNotice />}

            {() => activeBuffer()?.diskChangedWhileDirty && (
              <View
                accessibilityLabel="Dirty draft conflict banner"
                class="shrink-0 flex-row flex-wrap items-center gap-2 border-b border-[#5f471c] bg-[#261c0e] px-3 py-1.5"
              >
                <Icon name="alert" size={12} color="#f6b64b" />
                <Text class="min-w-0 flex-1 text-[11px] text-[#f5d28c]">
                  File changed on disk while you have unsaved edits.
                </Text>
                <Button
                  accessibilityLabel="Compare disk changes"
                  onPress={() => props.store.toggleCompare(activeBufferKey())}
                  class="h-6 items-center justify-center rounded-md border border-[#6e5225] bg-[#332613] px-2 hover:bg-[#423219]"
                >
                  <Text class="text-[10.5px] font-medium text-[#f6deb0]">
                    {activeBuffer()!.compareOpen ? "Hide Compare" : "Compare"}
                  </Text>
                </Button>
                <Button
                  accessibilityLabel="Reload from disk"
                  onPress={() => props.store.reloadFromDisk(activeBufferKey())}
                  class="h-6 items-center justify-center rounded-md border border-[#355c4c] bg-[#162922] px-2 hover:bg-[#1d362c]"
                >
                  <Text class="text-[10.5px] font-medium text-[#82dfb0]">Reload from disk</Text>
                </Button>
                <Button
                  accessibilityLabel="Keep draft"
                  onPress={() => props.store.keepDraft(activeBufferKey())}
                  class="h-6 items-center justify-center rounded-md border border-[#363644] bg-[#1a1a22] px-2 hover:bg-[#242430]"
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
                  <View class="min-h-0 flex-1">
                    <View class="h-[30px] shrink-0 flex-row items-center justify-between border-b border-[#1f1f26] bg-[#121218] px-3">
                      <Text class="font-mono text-[11px] text-[#c8c8d4]">
                        Compare: Disk (left/old) vs. Your Unsaved Draft (right/new)
                      </Text>
                      <Button onPress={() => props.store.toggleCompare(key)} class="h-5 items-center justify-center rounded px-2 hover:bg-[#20202a]">
                        <Text class="text-[10.5px] text-[#9ebcff]">Back to Editor</Text>
                      </Button>
                    </View>
                    <DiffView
                      class="min-h-0 flex-1 bg-[#0b0b0e]"
                      oldValue={activeBuffer()!.diskContent}
                      newValue={activeBuffer()!.content}
                      language={fileName(activePath())}
                      layout="unified"
                      fontSize={scaleFont(12)}
                      lineHeight={21}
                    />
                  </View>
                );
              }
              return (
                <FileEditor
                  buffer={activeBuffer()!}
                  location={activeRepo()!.repoName}
                  editorLabel="Code editor"
                  belowHeader={<LockNotice />}
                  readOnly={isLocked()}
                  onTogglePreview={() => props.store.togglePreview(key)}
                  onChange={(value) => {
                    if (!isLocked()) props.store.updateDraft(key, value);
                  }}
                  onSave={saveActive}
                  onClose={closeActiveTab}
                  onEditorRef={(ref) => { activeEditorRef = ref; }}
                />
              );
            }}
          </View>
      </View>
    </View>
  );
}
