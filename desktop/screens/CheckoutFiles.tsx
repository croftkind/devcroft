import { View, computed, effect, signal, untracked, type ViewRef } from "nsh";
import { Text, Input } from "./fontScale";
import { Button } from "../ui";
import { WorkspaceHost, type SessionRepoDto } from "devcroft/native";
import { bufferKeyFor, type EditorStore } from "./editorStore";
import { parseUnifiedPatch } from "./hostUtils";
import { EditorFileList } from "./EditorFileList";
import type { FolderExpansion } from "./FileTree";

export function CheckoutFiles(props: {
  workspaceId: string;
  sessionId: string;
  repo: SessionRepoDto;
  repoKey: string;
  filter: string;
  store: EditorStore;
  expansion: FolderExpansion;
  refreshToken: number;
  cursorKey?: () => string;
  onRowRef?: (key: string, node: ViewRef | undefined) => void;
  onOpen: () => void;
  actionsOpen: boolean;
}) {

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

  effect(() => {
    props.repoKey;
    selectedFolder.set("");
    treeAction.set(null);
    treeError.set("");
  });
  const fileListState = computed(() => props.store.fileListsByRepo()[props.repoKey]);
  const openTabPaths = computed(() => props.store.openTabsByRepo()[props.repoKey] ?? []);
  const changes = signal(new Map<string, { additions: number; deletions: number }>());
  effect(() => {
    const repoId = props.repo.workspaceRepoId;
    props.refreshToken;
    changes.set(new Map());
    if (!repoId) return;
    let stale = false;
    void WorkspaceHost.getSessionDiff({
      workspaceId: props.workspaceId,
      sessionId: props.sessionId,
      mode: "against_base",
      attemptId: "",
      workspaceRepoId: repoId,
    })
      .then(({ repos }) => {
        if (stale) return;
        const repo = repos.find((item) => item.workspaceRepoId === repoId);
        if (repo) changes.set(new Map(parseUnifiedPatch(repo).map(({ path, additions, deletions }) => [path, { additions, deletions }])));
      })
      .catch(() => { /* File browsing remains available when Git cannot compute the diff. */ });
    return () => { stale = true; };
  });
  const activePath = computed(() => {
    const saved = props.store.activeTabByRepo()[props.repoKey];
    const tabs = openTabPaths();
    if (saved && tabs.includes(saved)) return saved;
    return tabs[0] ?? "";
  });

  // Reveal the selected file when restoring tabs or opening a filtered result.
  effect(() => {
    props.repoKey;
    const folders = activePath().split("/").slice(0, -1);
    untracked(() => {
      let path = "";
      for (const segment of folders) {
        path = path ? path + "/" + segment : segment;
        if (!props.expansion.isOpen(path)) props.expansion.toggle(path);
      }
    });
  });

  const activeBufferKey = computed(() => {
    const repo = props.repo;
    const path = activePath();
    if (!repo || !path) return "";
    return bufferKeyFor("session_repo", props.workspaceId, props.sessionId, repo.workspaceRepoId, path);
  });
  const activeBuffer = computed(() => {
    const key = activeBufferKey();
    return key ? props.store.buffers()[key] : undefined;
  });
  const lockAttemptId = computed(() =>
    props.repo.writeLockAttemptId || activeBuffer()?.lockedByAttemptId || "",
  );
  const isLocked = computed(() => !!lockAttemptId() || !!activeBuffer()?.readOnly);
  const activeTreeTarget = computed(() => {
    const folder = selectedFolder();
    if (folder) return { path: folder, isDir: true };
    const file = activePath();
    if (file) return { path: file, isDir: false };
    return null;
  });

  const openTreeAction = (kind: "create-file" | "create-folder" | "rename" | "delete") => {
    const repo = props.repo;
    if (isLocked() || !repo) return;
    const target = activeTreeTarget();
    if ((kind === "rename" || kind === "delete") && !target) return;
    treeError.set("");
    treeAction.set({
      kind,
      workspaceId: props.workspaceId,
      sessionId: props.sessionId,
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
    const repo = props.repo;
    if (
      !action
      || !repo
      || repo.workspaceRepoId !== action.repoId
      || props.workspaceId !== action.workspaceId
      || props.sessionId !== action.sessionId
      || isLocked()
      || treeBusy()
    ) {
      return;
    }
    const stillSameContext = () =>
      props.repo.workspaceRepoId === action.repoId
      && props.workspaceId === action.workspaceId
      && props.sessionId === action.sessionId;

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


  return (
    <View class="min-h-0 flex-1">
      {props.actionsOpen && (
        <View class="mx-1.5 mb-1 flex-row flex-wrap items-center gap-1">
          <Button embedded
            accessibilityLabel="New file"
            disabled={isLocked()}
            onPress={() => openTreeAction("create-file")}
            class="h-5 items-center justify-center rounded border border-dev-outline bg-dev-panel px-1.5 hover:bg-dev-hover disabled:opacity-40"
          >
            <Text class="text-(length:--text-meta) font-medium text-dev-body">+ File</Text>
          </Button>
          <Button embedded
            accessibilityLabel="New folder"
            disabled={isLocked()}
            onPress={() => openTreeAction("create-folder")}
            class="h-5 items-center justify-center rounded border border-dev-outline bg-dev-panel px-1.5 hover:bg-dev-hover disabled:opacity-40"
          >
            <Text class="text-(length:--text-meta) font-medium text-dev-body">+ Folder</Text>
          </Button>
          <Button embedded
            accessibilityLabel="Rename selected entry"
            disabled={isLocked() || !activeTreeTarget()}
            onPress={() => openTreeAction("rename")}
            class="h-5 items-center justify-center rounded border border-dev-outline bg-dev-panel px-1.5 hover:bg-dev-hover disabled:opacity-40"
          >
            <Text class="text-(length:--text-meta) font-medium text-dev-body">Rename</Text>
          </Button>
          <Button embedded
            accessibilityLabel="Delete selected entry"
            disabled={isLocked() || !activeTreeTarget()}
            onPress={() => openTreeAction("delete")}
            class="h-5 items-center justify-center rounded border border-dev-negative/35 bg-dev-panel px-1.5 hover:bg-dev-negative/20 disabled:opacity-40"
          >
            <Text class="text-(length:--text-meta) font-medium text-dev-negative">Delete</Text>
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
          <View class="mx-2 mb-2 gap-1.5 rounded-lg border border-dev-outline bg-dev-panel p-2">
            <Text class="text-(length:--text-meta) font-medium text-dev-body">{title}</Text>
            {action.kind !== "delete" && (
              <Input
                accessibilityLabel="File tree mutation path"
                value={treeInput()}
                onChange={({ value }) => treeInput.set(value)}
                submitBehavior="submit"
                onSubmit={() => void submitTreeAction()}
                placeholder="src/new_file.ts"
                class="h-7 rounded border border-dev-outline bg-dev-canvas px-2 font-mono text-(length:--text-meta) text-dev-foreground"
              />
            )}
            {treeError() && (
              <Text role="alert" class="text-(length:--text-meta) text-dev-error-label">{treeError()}</Text>
            )}
            <View class="flex-row items-center justify-end gap-1.5">
              <Button embedded
                accessibilityLabel="Cancel file tree action"
                onPress={() => {
                  treeAction.set(null);
                  treeError.set("");
                }}
                class="h-6 items-center justify-center rounded border border-dev-outline bg-dev-card px-2 hover:bg-dev-hover"
              >
                <Text class="text-(length:--text-meta) text-dev-secondary">Cancel</Text>
              </Button>
              <Button embedded
                accessibilityLabel="Confirm file tree action"
                disabled={treeBusy()}
                onPress={() => void submitTreeAction()}
                class={`h-6 items-center justify-center rounded px-2 ${
                  action.kind === "delete"
                    ? "bg-destructive hover:bg-destructive"
                    : "bg-primary hover:bg-primary"
                }`}
              >
                <Text class={`text-(length:--text-meta) font-medium ${action.kind === "delete" ? "text-destructive-foreground" : "text-primary-foreground"}`}>
                  {treeBusy() ? "…" : action.kind === "delete" ? "Delete" : "Apply"}
                </Text>
              </Button>
            </View>
          </View>
        );
      }}

      <EditorFileList
        state={fileListState()}
        filter={props.filter}
        changes={changes()}
        expansion={props.expansion}
        activePath={selectedFolder() ? "" : activePath()}
        selectedFolder={selectedFolder()}
        onSelectFolder={(path) => selectedFolder.set(path)}
        cursorKey={props.cursorKey}
        onRowRef={props.onRowRef}
        isDirty={(path) => {
          const repo = props.repo;
          if (!repo) return false;
          const buffer = props.store.buffers()[bufferKeyFor(
            "session_repo", props.workspaceId, props.sessionId, repo.workspaceRepoId, path,
          )];
          return !!buffer && buffer.content !== buffer.savedContent;
        }}
        onOpen={(path) => {
          selectedFolder.set("");
          props.onOpen();
          const repo = props.repo;
          if (repo) props.store.openFile("session_repo", props.workspaceId, props.sessionId, repo.workspaceRepoId, path);
        }}
      />
    </View>
  );
}
