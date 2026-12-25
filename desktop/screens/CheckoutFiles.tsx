import { View, computed, effect, signal, untracked, type ViewRef } from "nsh";
import { Text, Input } from "./fontScale";
import { Button } from "nsh/base";
import { WorkspaceHost, type SessionRepoDto } from "devcroft-next/native";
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
          <Button
            accessibilityLabel="New file"
            disabled={isLocked()}
            onPress={() => openTreeAction("create-file")}
            class="h-5 items-center justify-center rounded border border-[#27272e] bg-dev-panel px-1.5 hover:bg-[#202028] disabled:opacity-40"
          >
            <Text class="text-[10px] font-medium text-[#c8c8d4]">+ File</Text>
          </Button>
          <Button
            accessibilityLabel="New folder"
            disabled={isLocked()}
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
