import { View, cleanup, computed, effect, keymap, signal, untracked, windowSize, type InputRef, type JSX, type ViewRef } from "nsh";
import { Text, Input, scaleFont } from "./fontScale";
import { Button, DiffView, Menu, MenuButton, MenuItem, type EditorRef } from "nsh/base";
import { WorkspaceHost, type SessionDto, type SessionRepoDto, type WorkspaceRepoDto } from "devcroft-next/native";
import {
  bufferKeyFor,
  repoKeyFor,
  scopeIdFor,
  type EditorStore,
} from "./editorStore";
import { parseUnifiedPatch } from "./hostUtils";
import { ExternalEditorButton } from "./ExternalEditorButton";
import { EditorFileList } from "./EditorFileList";
import { EditorTabs, editorTabBarClass } from "./EditorTabs";
import { FileEditor } from "./FileEditor";
import { createFolderExpansion } from "./FileTree";
import { Icon, IconButton, type SidebarSlot } from "./workspaceUI";
import { focusPane, paneBorderStyle, registerPane } from "./navigation/paneRegistry";
import { setActivePane } from "./navigation/navigationStore";

export function SessionEditor(props: {
  workspaceId: string;
  session: SessionDto;
  initialRepoId?: string;
  refreshToken: number;
  chatOpen: boolean;
  onClose: () => void;
  onToggleChat: () => void;
  onToggleSidebar: () => void;
  onChatStart: () => void;
  onAsk: (token: string) => void;
  onSearch: () => void;
  renderSessionActions: () => JSX.Element;
  store: EditorStore;
  workspaceRepos: readonly WorkspaceRepoDto[];
  onCheckoutRepo: (repoId: string) => Promise<void>;
  lockOwner: (attemptId: string) => { title: string; conversationId: string } | undefined;
  onOpenThread: (id: string) => void;
  sidebarOpen: boolean;
  onSidebar?: (slot: SidebarSlot | null, owner?: SidebarSlot) => void;
}) {
  const explorerActions = signal(false);
  const filter = signal("");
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
  const changes = signal(new Map<string, { additions: number; deletions: number }>());
  effect(() => {
    const repoId = activeRepo()?.workspaceRepoId;
    props.refreshToken;
    changes.set(new Map());
    if (!repoId) return;
    let stale = false;
    void WorkspaceHost.getSessionDiff(props.workspaceId, props.session.summary.sessionId, "against_base", "", repoId)
      .then(({ repos }) => {
        if (stale) return;
        const repo = repos.find((item) => item.workspaceRepoId === repoId);
        if (repo) changes.set(new Map(parseUnifiedPatch(repo).map(({ path, additions, deletions }) => [path, { additions, deletions }])));
      })
      .catch(() => { /* File browsing remains available when Git cannot compute the diff. */ });
    return () => { stale = true; };
  });
  const activePath = computed(() => {
    const saved = props.store.activeTabByRepo()[activeRepoKey()];
    const tabs = openTabPaths();
    if (saved && tabs.includes(saved)) return saved;
    return tabs[0] ?? "";
  });

  // Reveal the selected file when restoring tabs or opening a filtered result.
  effect(() => {
    activeRepoKey();
    const folders = activePath().split("/").slice(0, -1);
    untracked(() => {
      let path = "";
      for (const segment of folders) {
        path = path ? path + "/" + segment : segment;
        if (!folderExpansion.isOpen(path)) folderExpansion.toggle(path);
      }
    });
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

  let filterInput: InputRef | undefined;
  let treeContainerRef: ViewRef | undefined;
  let codeContainerRef: ViewRef | undefined;
  let activeEditorRef: EditorRef | undefined;
  const treeFileEntries = computed(() => {
    const query = filter().trim().toLowerCase();
    return (fileListState()?.entries ?? []).filter((entry) => !entry.isDir && entry.relPath.toLowerCase().includes(query));
  });
  const treeCursorPath = signal("");
  effect(() => { activeRepoKey(); filter.set(""); });
  effect(() => { filter(); treeCursorPath.set(""); });

  effect(() => {
    const unregTree = registerPane({
      id: "editor-tree",
      isVisible: () => showExplorer(),
      focusTarget: () => treeContainerRef,
      focusFilter: () => filterInput?.focus(),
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
        const target = treeCursorPath() || treeFileEntries().find((entry) => entry.relPath === activePath())?.relPath || treeFileEntries()[0]?.relPath;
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

  const fileName = (path: string) => path.split("/").pop() ?? path;

  const renderExplorerSidebar = () => (
    <View
      ref={(node) => { treeContainerRef = node; }}
      focusable
      accessibilityLabel="Editor explorer"
      class="min-h-0 flex-1 pt-1.5"
    >
      <View class="mx-2 my-1 h-7 shrink-0 flex-row items-center gap-1 rounded-lg border border-[#29292e] bg-[#19191c] px-2">
        <Icon name="search" size={12} color="#737381" />
        <Input ref={(node) => { filterInput = node; }} accessibilityLabel="Filter files" placeholder="Filter files…" value={filter()}
          onChange={({ value }) => filter.set(value)} autoCorrect={false} autoCapitalize="none"
          class="h-full min-w-0 flex-1 text-[11.5px] text-dev-body placeholder:text-dev-subtle" />
        {filter() && <IconButton label="Clear file filter" icon="close" size={10} onPress={() => filter.set("")} />}
      </View>
      <View class="shrink-0 px-2">
        {props.session.summary.cleanupPhase === "active" && availableRepos().length > 0 && (
          <MenuButton
            accessibilityLabel="Check out to edit"
            disabled={checkingOut()}
            class="h-7 flex-row items-center gap-1 rounded px-1 hover:bg-dev-card"
            items={availableRepos().map((repo) => ({ id: repo.workspaceRepoId, label: repo.repoName }))}
            onSelect={({ id }) => void checkoutForEditor(id)}
          >
            <Icon name="plus" size={10} />
            <Text class="text-[11px] text-[#a4baf0]">{checkingOut() ? "Checking out…" : "Check out to edit"}</Text>
          </MenuButton>
        )}
        {checkoutError() && <Text role="alert" class="text-[11px] text-dev-error">{checkoutError()}</Text>}
      </View>

      <View class="h-8 shrink-0 flex-row items-center gap-1 px-2.5">
        <Text class="text-[11px] font-medium text-[#9292a0]">Files</Text>
        <Text class="font-mono text-[10px] text-[#777785]">{treeFileEntries().length}{fileListState()?.truncated ? "+" : ""}</Text>
        <View class="flex-1" />
        <IconButton label="Search in Files" icon="search" size={11} onPress={props.onSearch} />
        <Button accessibilityLabel="Explorer actions" accessibilityState={{ expanded: explorerActions() }}
          onPress={() => explorerActions.update((open) => !open)}
          class="h-6 w-5 items-center justify-center rounded-md hover:bg-[#292931]">
          <Icon name="more" size={13} />
        </Button>
      </View>
      {explorerActions() && (
        <View class="mx-1.5 mb-1 flex-row flex-wrap items-center gap-1">
          {props.renderSessionActions()}
          <Button
            accessibilityLabel="New file"
            disabled={isLocked() || !activeRepo()}
            onPress={() => openTreeAction("create-file")}
            class="h-5 items-center justify-center rounded border border-[#27272e] bg-dev-panel px-1.5 hover:bg-[#202028] disabled:opacity-40"
          >
            <Text class="text-[10px] font-medium text-[#c8c8d4]">+ File</Text>
          </Button>
          <Button
            accessibilityLabel="New folder"
            disabled={isLocked() || !activeRepo()}
            onPress={() => openTreeAction("create-folder")}
            class="h-5 items-center justify-center rounded border border-[#27272e] bg-dev-panel px-1.5 hover:bg-[#202028] disabled:opacity-40"
          >
            <Text class="text-[10px] font-medium text-[#c8c8d4]">+ Folder</Text>
          </Button>
          <Button
            accessibilityLabel="Rename selected entry"
            disabled={isLocked() || !activeTreeTarget()}
            onPress={() => openTreeAction("rename")}
            class="h-5 items-center justify-center rounded border border-[#27272e] bg-dev-panel px-1.5 hover:bg-[#202028] disabled:opacity-40"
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
                class="h-7 rounded border border-[#2d2d37] bg-[#0f0f13] px-2 font-mono text-[11px] text-dev-foreground"
              />
            )}
            {treeError() && (
              <Text role="alert" class="text-[10.5px] text-dev-error-label">{treeError()}</Text>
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
        filter={filter()}
        changes={changes()}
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
  );

  const Toolbar = () => (
    <View accessibilityLabel="Session editor toolbar" class="h-12 shrink-0 flex-row items-center gap-2 border-b border-dev-divider bg-[#111217] px-3">
      <View class="min-w-0 flex-1 flex-row items-center gap-1.5 overflow-hidden">
        <IconButton label={props.sidebarOpen ? "Hide sidebar" : "Show sidebar"} icon="panelLeft" onPress={props.onToggleSidebar} />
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
                class="h-7 min-w-0 shrink flex-row items-center gap-1.5 rounded-md px-1 hover:bg-[#1c1c23]"
              >
                <Icon name={isLocked() ? "lock" : "folder"} size={12} color={isLocked() ? "#efb742" : "#779cf2"} />
                <Text class="min-w-0 shrink line-clamp-1 font-mono text-[12px] font-semibold text-[#e4e4ec]">
                  {activeRepo()!.repoName}
                </Text>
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
                <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-dev-body">
                  {repo.repoName}
                </Text>
              </MenuItem>
            ))}
          </Menu>
        ) : (
          <Text class="text-[11px] text-[#8a8a9a]">No repositories checked out.</Text>
        )}
        {windowSize().width >= 980 && activeRepo() && (
          <View class="min-w-0 shrink flex-row items-center gap-1">
            <Icon name="branch" size={11} />
            <Text class="min-w-0 shrink line-clamp-1 font-mono text-[11px] text-dev-muted">
              {activeRepo()!.baseRef.replace(/^(refs\/heads\/|refs\/remotes\/origin\/|origin\/)/, "")} → {activeRepo()!.branchName}
            </Text>
          </View>
        )}
        <Button accessibilityLabel="Go to beginning of chat" onPress={props.onChatStart} class="min-w-0 flex-1 flex-row items-center gap-1">
          {isLocked() && <Icon name="lock" size={10} color="#efb742" />}
          <Text class="min-w-0 shrink line-clamp-1 text-[11px] text-[#efb742]">{props.session.summary.title}</Text>
        </Button>
      </View>
      <View class="flex-row items-center gap-1.5">
        <Icon name="file" size={13} />
        <Text class="text-[12px] font-medium text-dev-body">Session Editor</Text>
      </View>
      <View class="min-w-0 flex-1 flex-row items-center justify-end gap-1.5">
        {activeRepo() && windowSize().width >= 740 && <ExternalEditorButton workspaceId={props.workspaceId} targetRel={activeRepo()!.canonicalRelPath} />}
        <Button accessibilityLabel="Toggle session inspector" selected={props.chatOpen} onPress={props.onToggleChat}
          class="h-7 flex-row items-center gap-1 rounded-lg border border-[#313137] bg-[#1d1e22] px-2 selected:bg-[#303034]">
          <Icon name="panelRight" size={12} /><Text class="text-[11px] text-dev-body">Chat</Text>
        </Button>
        <Button accessibilityLabel="Close session tools" onPress={props.onClose} class="h-7 flex-row items-center gap-1 rounded-lg border border-dev-divider bg-[#1d1e22] px-2">
          <Text class="font-mono text-[10px] text-dev-muted">Esc</Text><Icon name="close" size={11} />
        </Button>
      </View>
    </View>
  );

  const sidebarSlot: SidebarSlot = {
    pane: () => "editor-tree",
    render: renderExplorerSidebar,
    surfaceToolbar: Toolbar,
  };
  props.onSidebar?.(sidebarSlot);
  cleanup(() => props.onSidebar?.(null, sidebarSlot));

  return (
    <View accessibilityLabel="Session editor" class="relative min-h-0 min-w-0 flex-1 bg-[#121214]">
        <View class="relative min-h-0 flex-1 flex-row">
          <View
            ref={(node) => { codeContainerRef = node; }}
            focusable
            onFocusIn={() => setActivePane("editor-code")}
            class="min-h-0 min-w-0 flex-1 border border-transparent bg-dev-field"
            style={paneBorderStyle("editor-code")}
          >
            <View accessibilityLabel="Editor tabs and actions" class={editorTabBarClass}>
              <EditorTabs store={props.store} scope="session_repo" workspaceId={props.workspaceId}
                sessionId={props.session.summary.sessionId} repoId={activeRepo()?.workspaceRepoId ?? ""}
                paths={openTabPaths()} activePath={activePath()} />
              {isDirty() && (
                <Button accessibilityLabel="Save file" disabled={isLocked() || !!activeBuffer()?.saving} onPress={saveActive}
                  class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-[#355c4c] bg-[#162922] px-2 hover:bg-[#1d362c]">
                  <Icon name="check" size={11} color="#62c99d" />
                  <Text class="text-[11px] font-medium text-[#74d6af]">{activeBuffer()?.saving ? "Saving…" : "Save"}</Text>
                </Button>
              )}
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
                  class="h-6 items-center justify-center rounded-md border border-[#363644] bg-dev-card px-2 hover:bg-[#242430]"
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
                      class="min-h-0 flex-1 bg-dev-field"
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
                  onOpenLockOwner={owner() ? () => props.onOpenThread(owner()!.conversationId) : undefined}
                  onAsk={() => props.onAsk(`@${activeRepo()!.repoName}/${activePath()} `)}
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
