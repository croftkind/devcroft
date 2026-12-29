import { batch, signal } from "nsh";
import { ContentHost, type FileEntryDto } from "devcroft/native";

export type EditorScopeKind = "session_repo" | "workspace_root";

export type EditorBuffer = {
  workspaceId: string;
  scope: EditorScopeKind;
  sessionId: string;
  workspaceRepoId: string;
  relPath: string;
  content: string;
  savedContent: string;
  contentSha256: string;
  readOnly: boolean;
  lockedByAttemptId: string;
  lockedByConversationId: string;
  diskChangedWhileDirty: boolean;
  diskContent: string;
  diskSha256: string;
  compareOpen: boolean;
  previewOpen: boolean;
  loading: boolean;
  saving: boolean;
  error: string;
};

export type RepoFileListState = {
  entries: FileEntryDto[];
  truncated: boolean;
  loading: boolean;
  error: string;
};

export function scopeIdFor(scope: EditorScopeKind, workspaceId: string, sessionId: string): string {
  return scope === "session_repo" ? `session:${workspaceId}:${sessionId}` : `workspace:${workspaceId}`;
}

export function repoKeyFor(
  scope: EditorScopeKind,
  workspaceId: string,
  sessionId: string,
  workspaceRepoId: string,
): string {
  return `${scopeIdFor(scope, workspaceId, sessionId)}:${workspaceRepoId}`;
}

export function bufferKeyFor(
  scope: EditorScopeKind,
  workspaceId: string,
  sessionId: string,
  workspaceRepoId: string,
  relPath: string,
): string {
  return `${repoKeyFor(scope, workspaceId, sessionId, workspaceRepoId)}::${relPath}`;
}

export function createEditorStore() {
  const openTabsByRepo = signal<Record<string, string[]>>({});
  const activeTabByRepo = signal<Record<string, string>>({});
  const fileListsByRepo = signal<Record<string, RepoFileListState>>({});
  const buffers = signal<Record<string, EditorBuffer>>({});

  const loadFiles = async (
    scope: EditorScopeKind,
    workspaceId: string,
    sessionId: string,
    workspaceRepoId: string,
  ) => {
    const key = repoKeyFor(scope, workspaceId, sessionId, workspaceRepoId);
    const existing = fileListsByRepo()[key];
    fileListsByRepo.update((prev) => ({
      ...prev,
      [key]: {
        entries: existing?.entries ?? [],
        truncated: existing?.truncated ?? false,
        loading: true,
        error: "",
      },
    }));
    try {
      const res = await ContentHost.listFiles({
        workspaceId,
        scope,
        sessionId,
        workspaceRepoId,
        relPrefix: "",
        maxEntries: 1000,
      });
      fileListsByRepo.update((prev) => ({
        ...prev,
        [key]: {
          entries: res.entries,
          truncated: res.truncated,
          loading: false,
          error: "",
        },
      }));
    } catch (err) {
      fileListsByRepo.update((prev) => ({
        ...prev,
        [key]: {
          entries: existing?.entries ?? [],
          truncated: existing?.truncated ?? false,
          loading: false,
          error: String(err),
        },
      }));
    }
  };

  const loadFile = async (
    scope: EditorScopeKind,
    workspaceId: string,
    sessionId: string,
    workspaceRepoId: string,
    relPath: string,
    opts?: { forceReload?: boolean },
  ) => {
    const key = bufferKeyFor(scope, workspaceId, sessionId, workspaceRepoId, relPath);
    const current = buffers()[key];
    if (!current) {
      buffers.update((prev) => ({
        ...prev,
        [key]: {
          workspaceId,
          scope,
          sessionId,
          workspaceRepoId,
          relPath,
          content: "",
          savedContent: "",
          contentSha256: "",
          readOnly: false,
          lockedByAttemptId: "",
          lockedByConversationId: "",
          diskChangedWhileDirty: false,
          diskContent: "",
          diskSha256: "",
          compareOpen: false,
          previewOpen: false,
          loading: true,
          saving: false,
          error: "",
        },
      }));
    }

    try {
      const res = await ContentHost.readFile({
        workspaceId,
        scope,
        sessionId,
        workspaceRepoId,
        relPath,
      });
      const readOnly = res.readOnly || (scope === "workspace_root" && !!workspaceRepoId);
      buffers.update((prev) => {
        const latest = prev[key];
        const hasLoadedBefore = !!latest && !latest.loading && latest.contentSha256.length > 0;
        const dirty = hasLoadedBefore && latest.content !== latest.savedContent;

        if (dirty && !opts?.forceReload && res.contentSha256 !== latest.contentSha256) {
          // Preserve unsaved local draft and show Compare / Reload / Keep Draft banner.
          return {
            ...prev,
            [key]: {
              ...latest,
              readOnly,
              lockedByAttemptId: res.lockedByAttemptId,
              lockedByConversationId: res.lockedByConversationId,
              diskChangedWhileDirty: true,
              diskContent: res.content,
              diskSha256: res.contentSha256,
              loading: false,
              error: "",
            },
          };
        }

        if (dirty && !opts?.forceReload) {
          // Dirty draft, disk SHA unchanged: only update lock state.
          return {
            ...prev,
            [key]: {
              ...latest,
              readOnly,
              lockedByAttemptId: res.lockedByAttemptId,
              lockedByConversationId: res.lockedByConversationId,
              loading: false,
              error: "",
            },
          };
        }

        // Clean buffer (or explicit reload): adopt fresh disk content seamlessly.
        return {
          ...prev,
          [key]: {
            workspaceId,
            scope,
            sessionId,
            workspaceRepoId,
            relPath,
            content: res.content,
            savedContent: res.content,
            contentSha256: res.contentSha256,
            readOnly,
            lockedByAttemptId: res.lockedByAttemptId,
            lockedByConversationId: res.lockedByConversationId,
            diskChangedWhileDirty: false,
            diskContent: "",
            diskSha256: "",
            compareOpen: false,
            previewOpen: latest?.previewOpen ?? false,
            loading: false,
            saving: false,
            error: "",
          },
        };
      });
    } catch (err) {
      buffers.update((prev) => {
        const latest = prev[key];
        if (!latest) return prev;
        return { ...prev, [key]: { ...latest, loading: false, error: String(err) } };
      });
    }
  };

  const openFile = (
    scope: EditorScopeKind,
    workspaceId: string,
    sessionId: string,
    workspaceRepoId: string,
    relPath: string,
  ) => {
    const rKey = repoKeyFor(scope, workspaceId, sessionId, workspaceRepoId);
    const bKey = bufferKeyFor(scope, workspaceId, sessionId, workspaceRepoId, relPath);
    batch(() => {
      const tabs = openTabsByRepo()[rKey] ?? [];
      if (!tabs.includes(relPath)) {
        openTabsByRepo.update((prev) => ({ ...prev, [rKey]: [...tabs, relPath] }));
      }
      activeTabByRepo.update((prev) => ({ ...prev, [rKey]: relPath }));
    });
    if (!buffers()[bKey]) {
      void loadFile(scope, workspaceId, sessionId, workspaceRepoId, relPath);
    }
  };

  const closeTab = (
    scope: EditorScopeKind,
    workspaceId: string,
    sessionId: string,
    workspaceRepoId: string,
    relPath: string,
  ) => {
    const rKey = repoKeyFor(scope, workspaceId, sessionId, workspaceRepoId);
    const bKey = bufferKeyFor(scope, workspaceId, sessionId, workspaceRepoId, relPath);
    batch(() => {
      const tabs = openTabsByRepo()[rKey] ?? [];
      const index = tabs.indexOf(relPath);
      if (index < 0) return;
      const nextTabs = tabs.filter((entry) => entry !== relPath);
      openTabsByRepo.update((prev) => ({ ...prev, [rKey]: nextTabs }));
      if (activeTabByRepo()[rKey] === relPath) {
        const fallback = nextTabs[Math.min(index, nextTabs.length - 1)] ?? "";
        activeTabByRepo.update((prev) => ({ ...prev, [rKey]: fallback }));
      }
      // Evict clean buffers when their tab is closed so memory doesn't leak and closed
      // tabs aren't refetched on workspace/session events. Preserve unsaved drafts.
      const existing = buffers()[bKey];
      if (existing && existing.content === existing.savedContent && !existing.saving) {
        buffers.update((prev) => {
          if (!(bKey in prev)) return prev;
          const next = { ...prev };
          delete next[bKey];
          return next;
        });
      }
    });
  };

  const updateDraft = (key: string, nextValue: string) => {
    const current = buffers()[key];
    if (!current || current.readOnly || current.content === nextValue) return;
    buffers.update((prev) => {
      const latest = prev[key];
      if (!latest || latest.readOnly || latest.content === nextValue) return prev;
      return { ...prev, [key]: { ...latest, content: nextValue, error: "" } };
    });
  };

  const toggleCompare = (key: string) => {
    buffers.update((prev) => {
      const current = prev[key];
      if (!current) return prev;
      return { ...prev, [key]: { ...current, compareOpen: !current.compareOpen } };
    });
  };

  const togglePreview = (key: string) => {
    buffers.update((prev) => {
      const current = prev[key];
      if (!current) return prev;
      return { ...prev, [key]: { ...current, previewOpen: !current.previewOpen } };
    });
  };

  const reloadFromDisk = (key: string) => {
    const current = buffers()[key];
    if (!current) return;
    void loadFile(
      current.scope,
      current.workspaceId,
      current.sessionId,
      current.workspaceRepoId,
      current.relPath,
      { forceReload: true },
    );
  };

  const keepDraft = (key: string) => {
    buffers.update((prev) => {
      const current = prev[key];
      if (!current) return prev;
      return {
        ...prev,
        [key]: {
          ...current,
          // Adopt disk content + SHA together as the new saved baseline while preserving local draft.
          savedContent: current.diskChangedWhileDirty ? current.diskContent : current.savedContent,
          contentSha256: current.diskSha256 || current.contentSha256,
          diskChangedWhileDirty: false,
          diskContent: "",
          diskSha256: "",
          compareOpen: false,
          error: "",
        },
      };
    });
  };

  const saveBuffer = async (key: string): Promise<boolean> => {
    const current = buffers()[key];
    if (!current || current.readOnly || current.saving) {
      return false;
    }
    if (current.content === current.savedContent) {
      return true;
    }
    buffers.update((prev) => ({
      ...prev,
      [key]: { ...current, saving: true, error: "" },
    }));
    try {
      const res = await ContentHost.saveFile({
        workspaceId: current.workspaceId,
        scope: current.scope,
        sessionId: current.sessionId,
        workspaceRepoId: current.workspaceRepoId,
        relPath: current.relPath,
        content: current.content,
        expectedContentSha256: current.contentSha256,
      });
      buffers.update((prev) => {
        const latest = prev[key];
        if (!latest) return prev;
        return {
          ...prev,
          [key]: {
            ...latest,
            savedContent: current.content,
            contentSha256: res.contentSha256,
            diskChangedWhileDirty: false,
            diskContent: "",
            diskSha256: "",
            compareOpen: false,
            saving: false,
            error: "",
          },
        };
      });
      return true;
    } catch (err) {
      const message = String(err);
      buffers.update((prev) => {
        const latest = prev[key];
        if (!latest) return prev;
        return { ...prev, [key]: { ...latest, saving: false, error: message } };
      });
      // Re-read to refresh lock status or populate the Compare / Reload conflict banner.
      await loadFile(
        current.scope,
        current.workspaceId,
        current.sessionId,
        current.workspaceRepoId,
        current.relPath,
      );
      return false;
    }
  };

  const isTabOpen = (buf: EditorBuffer): boolean => {
    const rKey = repoKeyFor(buf.scope, buf.workspaceId, buf.sessionId, buf.workspaceRepoId);
    return (openTabsByRepo()[rKey] ?? []).includes(buf.relPath);
  };

  const refreshOpenBuffersForSession = async (workspaceId: string, sessionId: string) => {
    const matching = Object.values(buffers()).filter(
      (buf) =>
        buf.scope === "session_repo" &&
        buf.workspaceId === workspaceId &&
        buf.sessionId === sessionId &&
        isTabOpen(buf),
    );
    await Promise.all(
      matching.map((buf) =>
        loadFile(buf.scope, buf.workspaceId, buf.sessionId, buf.workspaceRepoId, buf.relPath),
      ),
    );
  };

  const refreshOpenBuffersForWorkspace = async (workspaceId: string) => {
    const matching = Object.values(buffers()).filter(
      (buf) =>
        buf.scope === "workspace_root" &&
        buf.workspaceId === workspaceId &&
        isTabOpen(buf),
    );
    await Promise.all(
      matching.map((buf) =>
        loadFile(buf.scope, buf.workspaceId, buf.sessionId, buf.workspaceRepoId, buf.relPath),
      ),
    );
  };

  const createEntry = async (
    scope: EditorScopeKind,
    workspaceId: string,
    sessionId: string,
    workspaceRepoId: string,
    relPath: string,
    isDir: boolean,
    initialContent = "",
  ) => {
    const res = await ContentHost.createEntry({
      workspaceId,
      scope,
      sessionId,
      workspaceRepoId,
      relPath,
      isDir,
      initialContent,
    }
    );
    await loadFiles(scope, workspaceId, sessionId, workspaceRepoId);
    if (!isDir && res.relPath) {
      openFile(scope, workspaceId, sessionId, workspaceRepoId, res.relPath);
      await loadFile(scope, workspaceId, sessionId, workspaceRepoId, res.relPath, { forceReload: true });
    }
    return res;
  };

  const renameEntry = async (
    scope: EditorScopeKind,
    workspaceId: string,
    sessionId: string,
    workspaceRepoId: string,
    fromRelPath: string,
    newRelPath: string,
  ) => {
    const res = await ContentHost.renameEntry({
      workspaceId,
      scope,
      sessionId,
      workspaceRepoId,
      fromRelPath,
      newRelPath,
    }
    );
    const rKey = repoKeyFor(scope, workspaceId, sessionId, workspaceRepoId);
    const newPath = res.relPath || newRelPath;
    const oldPrefix = `${fromRelPath}/`;
    const remapPath = (path: string): string | null => {
      if (path === fromRelPath) return newPath;
      if (path.startsWith(oldPrefix)) return `${newPath}${path.slice(fromRelPath.length)}`;
      return null;
    };
    batch(() => {
      openTabsByRepo.update((prev) => {
        const tabs = prev[rKey] ?? [];
        let changed = false;
        const nextTabs = tabs.map((t) => {
          const mapped = remapPath(t);
          if (mapped !== null) {
            changed = true;
            return mapped;
          }
          return t;
        });
        return changed ? { ...prev, [rKey]: nextTabs } : prev;
      });
      const currentActive = activeTabByRepo()[rKey];
      if (currentActive) {
        const mappedActive = remapPath(currentActive);
        if (mappedActive !== null) {
          activeTabByRepo.update((prev) => ({ ...prev, [rKey]: mappedActive }));
        }
      }
      const repoBufPrefix = `${rKey}::`;
      buffers.update((prev) => {
        let changed = false;
        const next: Record<string, EditorBuffer> = {};
        for (const [key, buf] of Object.entries(prev)) {
          if (key.startsWith(repoBufPrefix)) {
            const mapped = remapPath(buf.relPath);
            if (mapped !== null) {
              changed = true;
              const nextKey = bufferKeyFor(scope, workspaceId, sessionId, workspaceRepoId, mapped);
              next[nextKey] = { ...buf, relPath: mapped };
              continue;
            }
          }
          next[key] = buf;
        }
        return changed ? next : prev;
      });
    });
    await loadFiles(scope, workspaceId, sessionId, workspaceRepoId);
    return res;
  };

  const deleteEntry = async (
    scope: EditorScopeKind,
    workspaceId: string,
    sessionId: string,
    workspaceRepoId: string,
    relPath: string,
    recursive = false,
  ) => {
    const res = await ContentHost.deleteEntry({
      workspaceId,
      scope,
      sessionId,
      workspaceRepoId,
      relPath,
      recursive,
    }
    );
    const rKey = repoKeyFor(scope, workspaceId, sessionId, workspaceRepoId);
    const prefix = `${relPath}/`;
    batch(() => {
      const openTabs = openTabsByRepo()[rKey] ?? [];
      for (const tab of openTabs) {
        if (tab === relPath || tab.startsWith(prefix)) {
          closeTab(scope, workspaceId, sessionId, workspaceRepoId, tab);
        }
      }
      const exactBufKey = bufferKeyFor(scope, workspaceId, sessionId, workspaceRepoId, relPath);
      const prefixBufKey = `${rKey}::${prefix}`;
      buffers.update((prev) => {
        let changed = false;
        const next: Record<string, EditorBuffer> = {};
        for (const [key, buf] of Object.entries(prev)) {
          if (key === exactBufKey || key.startsWith(prefixBufKey)) {
            changed = true;
            continue;
          }
          next[key] = buf;
        }
        return changed ? next : prev;
      });
    });
    await loadFiles(scope, workspaceId, sessionId, workspaceRepoId);
    return res;
  };

  return {
    openTabsByRepo,
    activeTabByRepo,
    fileListsByRepo,
    buffers,
    loadFiles,
    loadFile,
    openFile,
    closeTab,
    updateDraft,
    toggleCompare,
    togglePreview,
    reloadFromDisk,
    keepDraft,
    saveBuffer,
    createEntry,
    renameEntry,
    deleteEntry,
    refreshOpenBuffersForSession,
    refreshOpenBuffersForWorkspace,
  };
}

export type EditorStore = ReturnType<typeof createEditorStore>;
