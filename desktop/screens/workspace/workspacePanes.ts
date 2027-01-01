import { type ViewRef, effect, windowSize, untracked } from "nsh";
import { clearActiveDiffVisual, setActivePane } from "../navigation/navigationStore";
import { registerPane, focusPane, setPaneCursor } from "../navigation/paneRegistry";
import type { WorkspaceController } from "./workspaceController";

export function bindWorkspacePanes(controller: WorkspaceController): void {
  const {
    settingsPage, page, activeWorkspace, selectedEntry, selectedTaskId, activeConversationId, tool,
    prSurface, selectedArtifactId, settingsSection, sidebarOpen, inspectorOpen,
    settingsNavigationRows, settingsWorkspace, settingsNavRowRefs, sessionSurfaceOpen,
    filteredSidebarEntries, effectiveSidebarCursorId, repoTreeNodes, effectiveRepoFileCursorKey,
    repoFileCursorKey, repoFileRowRefs, artifactTopics, effectiveArtifactCursorId,
    artifactCursorId, artifactRowRefs, sidebarCursorId, sidebarRowRefs, repoFolderExpansion,
    selectedWorkspaceRepo, editorStore, editorScope, editorSessionId, closeSidebarDrawer,
    artifactWorkspaceId, openArtifact, chooseEntry, focusSearch, openRenameSession,
    openSessionCleanup,
  } = controller;

  const revealSidebarRow = (map: Map<string, ViewRef>, key: string) => {
    map.get(key)?.reveal({ vertical: "nearest", animated: false });
  };

  // Clear any active diff visual-line selection whenever the user navigates (e.g. by pointer click)
  // so stale visual state from a previous session/conversation/surface does not persist.
  let lastNavContextKey = "";
  effect(() => {
    const key = [
      settingsPage() ?? page(),
      activeWorkspace()?.summary.workspaceId ?? "",
      selectedEntry()?.id ?? "",
      selectedTaskId(),
      activeConversationId(),
      tool() ?? "",
      prSurface() ? "1" : "0",
      selectedArtifactId() ?? "",
      settingsSection(),
      sidebarOpen() ? "1" : "0",
      inspectorOpen() ? "1" : "0",
      `${windowSize().width}x${windowSize().height}`,
    ].join("|");
    if (lastNavContextKey && lastNavContextKey !== key) {
      untracked(() => {
        clearActiveDiffVisual();
      });
    }
    lastNavContextKey = key;
  });

  effect(() => {
    if (!settingsPage()) return;
    setActivePane("settings-nav");
    return registerPane({
      id: "settings-nav",
      isVisible: () => !!settingsPage(),
      focusTarget: () => controller.settingsNavigationRef,
      move: (delta) => {
        const rows = settingsNavigationRows();
        const key = settingsPage() === "settings" ? settingsSection() : settingsWorkspace()?.summary.workspaceId;
        const index = rows.findIndex((row) => row.key === key);
        const next = rows[Math.max(0, Math.min(rows.length - 1, index + delta))];
        if (!next) return;
        next.select();
        revealSidebarRow(settingsNavRowRefs, next.key);
      },
      top: () => {
        const first = settingsNavigationRows()[0];
        if (!first) return;
        first.select();
        revealSidebarRow(settingsNavRowRefs, first.key);
      },
      bottom: () => {
        const rows = settingsNavigationRows();
        const last = rows[rows.length - 1];
        if (!last) return;
        last.select();
        revealSidebarRow(settingsNavRowRefs, last.key);
      },
      activate: () => focusPane("settings-body"),
    });
  });

  effect(() => {
    const dest = page();
    if (!sidebarOpen() || settingsPage() || sessionSurfaceOpen()) return;

    if (dest === "sessions" || dest === "artifacts" || dest === "editor") {
      const sessionAtCursor = () => page() === "sessions"
        ? filteredSidebarEntries().find((entry) => entry.id === effectiveSidebarCursorId())
        : undefined;
      const hasSessionAtCursor = () => Boolean(sessionAtCursor());
      return registerPane({
        id: "sidebar",
        isVisible: () => sidebarOpen() && !prSurface() && (page() === "sessions" || page() === "artifacts" || page() === "editor"),
        focusTarget: () => controller.sidebarContainerRef,
        move: (delta) => {
          if (page() === "editor") {
            const nodes = repoTreeNodes();
            if (!nodes.length) return;
            const cur = effectiveRepoFileCursorKey();
            const idx = Math.max(0, nodes.findIndex((node) => node.key === cur));
            const next = nodes[Math.max(0, Math.min(nodes.length - 1, idx + delta))];
            if (next) {
              repoFileCursorKey.set(next.key);
              setPaneCursor("sidebar", next.key);
              revealSidebarRow(repoFileRowRefs, next.key);
            }
            return;
          }
          if (page() === "artifacts") {
            const list = artifactTopics.navigable();
            if (!list.length) return;
            const cur = effectiveArtifactCursorId();
            const idx = Math.max(0, list.findIndex((a) => a.key === cur));
            const next = list[Math.max(0, Math.min(list.length - 1, idx + delta))];
            if (next) {
              artifactCursorId.set(next.key);
              setPaneCursor("sidebar", `artifact:${next.key}`);
              revealSidebarRow(artifactRowRefs, next.key);
            }
            return;
          }
          const items = filteredSidebarEntries();
          if (!items.length) return;
          const cur = effectiveSidebarCursorId();
          const idx = Math.max(0, items.findIndex((e) => e.id === cur));
          const next = items[Math.max(0, Math.min(items.length - 1, idx + delta))];
          if (next) {
            sidebarCursorId.set(next.id);
            setPaneCursor("sidebar", next.id);
            revealSidebarRow(sidebarRowRefs, next.id);
          }
        },
        top: () => {
          if (page() === "editor") {
            const first = repoTreeNodes()[0];
            if (first) {
              repoFileCursorKey.set(first.key);
              setPaneCursor("sidebar", first.key);
              revealSidebarRow(repoFileRowRefs, first.key);
            }
            return;
          }
          if (page() === "artifacts") {
            const first = artifactTopics.navigable()[0];
            if (first) {
              artifactCursorId.set(first.key);
              setPaneCursor("sidebar", `artifact:${first.key}`);
              revealSidebarRow(artifactRowRefs, first.key);
            }
            return;
          }
          const first = filteredSidebarEntries()[0];
          if (first) {
            sidebarCursorId.set(first.id);
            setPaneCursor("sidebar", first.id);
            revealSidebarRow(sidebarRowRefs, first.id);
          }
        },
        bottom: () => {
          if (page() === "editor") {
            const nodes = repoTreeNodes();
            const last = nodes[nodes.length - 1];
            if (last) {
              repoFileCursorKey.set(last.key);
              setPaneCursor("sidebar", last.key);
              revealSidebarRow(repoFileRowRefs, last.key);
            }
            return;
          }
          if (page() === "artifacts") {
            const list = artifactTopics.navigable();
            const last = list[list.length - 1];
            if (last) {
              artifactCursorId.set(last.key);
              setPaneCursor("sidebar", `artifact:${last.key}`);
              revealSidebarRow(artifactRowRefs, last.key);
            }
            return;
          }
          const items = filteredSidebarEntries();
          const last = items[items.length - 1];
          if (last) {
            sidebarCursorId.set(last.id);
            setPaneCursor("sidebar", last.id);
            revealSidebarRow(sidebarRowRefs, last.id);
          }
        },
        collapse: () => {
          if (page() === "artifacts" && !artifactTopics.filtering()) {
            const row = artifactTopics.navigable().find(item => item.key === effectiveArtifactCursorId());
            if (!row || (!row.artifact && !row.expanded)) return false;
            const key = `topic:${row.topic}`;
            artifactCursorId.set(key);
            setPaneCursor("sidebar", `artifact:${key}`);
            artifactTopics.setExpanded(row.topic, false);
            queueMicrotask(() => revealSidebarRow(artifactRowRefs, key));
            return true;
          }
          if (page() !== "editor") return false;
          const node = repoTreeNodes().find((entry) => entry.key === effectiveRepoFileCursorKey());
          if (node?.kind === "folder" && repoFolderExpansion.isOpen(node.path)) {
            repoFolderExpansion.toggle(node.path);
            return true;
          }
          return false;
        },
        expand: () => {
          if (page() === "artifacts" && !artifactTopics.filtering()) {
            const row = artifactTopics.navigable().find(item => item.key === effectiveArtifactCursorId());
            if (!row || row.artifact || row.expanded) return false;
            artifactTopics.setExpanded(row.topic, true);
            return true;
          }
          if (page() !== "editor") return false;
          const node = repoTreeNodes().find((entry) => entry.key === effectiveRepoFileCursorKey());
          if (node?.kind === "folder" && !repoFolderExpansion.isOpen(node.path)) {
            repoFolderExpansion.toggle(node.path);
            return true;
          }
          return false;
        },
        activate: () => {
          if (page() === "editor") {
            const wsId = activeWorkspace()?.summary.workspaceId;
            const node = repoTreeNodes().find((entry) => entry.key === effectiveRepoFileCursorKey());
            if (!wsId || !node) return;
            if (node.kind === "folder") {
              repoFolderExpansion.toggle(node.path);
              return;
            }
            const targetRepoId = selectedWorkspaceRepo()?.workspaceRepoId ?? "";
            editorStore.openFile(editorScope(), wsId, editorSessionId(), targetRepoId, node.path);
            closeSidebarDrawer();
            focusPane("editor-code");
            return;
          }
          if (page() === "artifacts") {
            const wsId = artifactWorkspaceId();
            const list = artifactTopics.navigable();
            const target = list.find((a) => a.key === effectiveArtifactCursorId()) ?? list[0];
            if (target && !target.artifact) {
              if (!artifactTopics.filtering()) artifactTopics.setExpanded(target.topic, !target.expanded);
              return;
            }
            if (wsId && target?.artifact) {
              openArtifact(wsId, target.key, target.artifact.latestRev);
              setActivePane("center");
            }
            return;
          }
          const items = filteredSidebarEntries();
          const target = items.find((e) => e.id === effectiveSidebarCursorId()) ?? items[0];
          if (target) {
            chooseEntry(target);
            setActivePane("center");
          }
        },
        focusFilter: () => {
          focusSearch();
          return true;
        },
        itemShortcutLabels: { d: "Diff", R: "Rename", x: "Archive" },
        canItemAction: { d: hasSessionAtCursor, R: hasSessionAtCursor, x: hasSessionAtCursor },
        itemActions: {
          d: () => {
            const target = sessionAtCursor();
            if (!target) return false;
            if (selectedEntry()?.id !== target.id) {
              chooseEntry(target);
            }
            tool.set("diff");
            setActivePane("center");
            return true;
          },
          R: () => {
            const target = sessionAtCursor();
            if (!target) return false;
            openRenameSession(target.session);
            return true;
          },
          x: () => {
            const target = sessionAtCursor();
            if (!target) return false;
            openSessionCleanup(target.session, "archive");
            return true;
          },
        },
      });
    }
  });
}
