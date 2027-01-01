import { token, View, signal } from "nsh";
import { Text } from "../fontScale";
import { MenuButton, Menu, MenuItem } from "../../ui";
import { WorkspaceHost } from "devcroft/native";
import { bufferKeyFor } from "../editorStore";
import { EditorFileList } from "../EditorFileList";
import { shortSha } from "../hostUtils";
import { CheckoutFiles } from "../CheckoutFiles";
import { setActivePane, showToast } from "../navigation/navigationStore";
import { isPaneFocused } from "../navigation/paneRegistry";
import { Icon, IconButton } from "../workspaceUI";
import type { WorkspaceController } from "./workspaceController";

export function createEditorSidebar(controller: WorkspaceController) {
  const {
    editorSession, checkoutSessionRepo, editorSessionId, selectedRepoId, selectWorkspaceRepo,
    activeWorkspace, selectedWorkspaceRepo, repoExplorerKey, editorStore, editorScope, refreshingRepos,
    repoPickerOpen, activeRepos, editorCheckout, explorerActions, checkoutPickerOpen, editorBranch,
    editorSourceId, editorOptions, checkoutList, repoFolderExpansion, query, diffRefreshToken,
    effectiveRepoFileCursorKey, repoFileRowRefs, closeSidebarDrawer, sidebarDocked, sidebarOverride,
  } = controller;

  const checkingOut = signal(false);
  const checkoutForEditor = async (repoId: string) => {
    const session = editorSession();
    if (!session || checkingOut()) return;
    checkingOut.set(true);
    try {
      const updated = await checkoutSessionRepo({ workspaceRepoId: repoId, baseRef: "", branchName: "" }, session);
      if (!updated || editorSessionId() !== session.summary.sessionId || selectedRepoId() !== null) return;
      if (updated.repos.some((r) => r.workspaceRepoId === repoId && r.checkoutPhase === "ready")) {
        selectWorkspaceRepo(repoId, updated);
      } else showToast("Checkout is not ready.", "error");
    } catch (err) {
      showToast(String(err), "error");
    } finally {
      checkingOut.set(false);
    }
  };

  const renderEditorSidebar = () => {
    const ws = activeWorkspace();
    if (!ws) return null;
    const wsId = ws.summary.workspaceId;
    const currentRepoSelection = selectedRepoId();
    const hasSelection = currentRepoSelection !== null;
    const repo = selectedWorkspaceRepo();
    const chooseRepo = (id: string) => {
      const session = editorSession();
      const ready = session?.repos.some((r) => r.workspaceRepoId === id && r.checkoutPhase === "ready");
      selectWorkspaceRepo(id, ready ? session : undefined);
    };
    const targetRepoId = repo?.workspaceRepoId ?? "";
    const rKey = repoExplorerKey();
    const fileListState = hasSelection ? editorStore.fileListsByRepo()[rKey] : undefined;
    const openTabs = hasSelection ? (editorStore.openTabsByRepo()[rKey] ?? []) : [];
    const savedTab = hasSelection ? editorStore.activeTabByRepo()[rKey] : undefined;
    const activeFilePath = savedTab && openTabs.includes(savedTab) ? savedTab : (openTabs[0] ?? "");
    const fileCount = (fileListState?.entries ?? []).filter((e) => !e.isDir).length;
    const scope = editorScope();
    const sessionId = editorSessionId();
    const refreshCurrentFiles = () => {
      if (hasSelection) void editorStore.loadFiles(scope, wsId, sessionId, targetRepoId);
      if (sessionId) void editorStore.refreshOpenBuffersForSession(wsId, sessionId);
    };
    const syncAllRepos = async () => {
      if (refreshingRepos()) return;
      repoPickerOpen.set(false);
      refreshingRepos.set(true);
      try {
        const updated = await WorkspaceHost.refreshRepoIndex({ workspaceId: wsId });
        activeWorkspace.set(updated);
        refreshCurrentFiles();
      } finally {
        refreshingRepos.set(false);
      }
    };
    return (
      <View class="min-h-0 flex-1">
        <View class="shrink-0 flex-row items-center gap-1.5 px-2 pb-1">
          <View class="min-w-0 flex-1">
            <Menu
              placement="bottom"
              open={repoPickerOpen()}
              onOpenChange={({ open }) => repoPickerOpen.set(open)}
              offset={4}
              popupWidth={236}
              trigger={(
                <View
                  role="button"
                  accessibilityLabel="Select repository"
                  class="h-[30px] flex-row items-center gap-1.5 rounded-(--radius-row) border border-dev-divider bg-dev-row px-2 hover:bg-dev-row-hover"
                >
                  <Icon name={!hasSelection ? "grid" : repo ? "folder" : "layers"} size={12} color={hasSelection ? token("dev-link") : token("dev-caption")} />
                  <Text class={`min-w-0 flex-1 line-clamp-1 font-mono text-(length:--text-meta) font-medium ${hasSelection ? "text-dev-foreground" : "text-dev-muted"}`}>
                    {!hasSelection ? "Select repository…" : repo ? repo.repoName : "Workspace Root"}
                  </Text>
                  <Icon name="chevron" size={10} color={token("dev-caption")} />
                </View>
              )}
            >
              <View class="flex-row items-center justify-between px-2 py-1">
                <Text class="text-(length:--text-meta) font-semibold uppercase tracking-wide text-dev-subtle">
                  Repositories
                </Text>
                <Text class="font-mono text-(length:--text-meta) text-dev-placeholder">{activeRepos().length}</Text>
              </View>
              {activeRepos().map((item) => {
                const isSelected = currentRepoSelection === item.workspaceRepoId;
                return (
                  <MenuItem
                    accessibilityLabel={item.repoName}
                    class="flex-row items-center gap-2 rounded-lg px-2 py-1.5 focus:bg-dev-glass-focus hover:bg-dev-glass-hover"
                    onSelect={() => chooseRepo(item.workspaceRepoId)}
                  >
                    <Icon name="folder" size={12} color={isSelected ? token("dev-link") : token("dev-caption")} />
                    <View class="min-w-0 flex-1 gap-0.5">
                      <Text class={`line-clamp-1 font-mono text-(length:--text-meta) ${isSelected ? "font-semibold text-dev-foreground" : "text-dev-body"}`}>
                        {item.repoName}
                      </Text>
                      <View class="flex-row items-center gap-1">
                        <Icon name="branch" size={9} color={token("dev-caption")} />
                        <Text class="font-mono text-(length:--text-meta) text-dev-caption">
                          {item.defaultBranch || "main"}
                          {item.indexedCommitSha ? ` · ${shortSha(item.indexedCommitSha)}` : ""}
                        </Text>
                      </View>
                    </View>
                    {isSelected && <Icon name="check" size={11} color={token("dev-positive")} />}
                  </MenuItem>
                );
              })}
              <View class="my-1 h-px bg-dev-divider" />
              <MenuItem
                accessibilityLabel="Workspace Root"
                class="flex-row items-center gap-2 rounded-lg px-2 py-1.5 focus:bg-dev-glass-focus hover:bg-dev-glass-hover"
                onSelect={() => selectWorkspaceRepo("")}
              >
                <Icon name="layers" size={12} color={currentRepoSelection === "" ? token("dev-link") : token("dev-caption")} />
                <View class="min-w-0 flex-1 gap-0.5">
                  <Text class={`line-clamp-1 font-mono text-(length:--text-meta) ${currentRepoSelection === "" ? "font-semibold text-dev-foreground" : "text-dev-body"}`}>
                    Workspace Root
                  </Text>
                  <Text class="font-mono text-(length:--text-meta) text-dev-caption">AGENTS.md · skills/</Text>
                </View>
                {currentRepoSelection === "" && <Icon name="check" size={11} color={token("dev-positive")} />}
              </MenuItem>
              <View class="my-1 h-px bg-dev-divider" />
              <MenuItem
                accessibilityLabel="Sync all repositories"
                class="flex-row items-center gap-2 rounded-lg px-2 py-1.5 focus:bg-dev-glass-focus hover:bg-dev-glass-hover"
                onSelect={() => void syncAllRepos()}
              >
                <Icon name="refresh" size={11} color={token("dev-link")} />
                <Text class="text-xs font-medium text-dev-link">
                  {refreshingRepos() ? "Refreshing…" : "Refresh all repositories"}
                </Text>
              </MenuItem>
            </Menu>
          </View>
          {hasSelection && (
            <IconButton
              label="Refresh repository files"
              icon="refresh"
              iconSize={12}
              class="h-[30px] w-[30px] rounded-(--radius-row) border border-dev-divider bg-dev-row"
              color={token("dev-muted")}
              onPress={refreshCurrentFiles}
            />
          )}
        </View>

        {editorSession()?.summary.cleanupPhase === "active" && !hasSelection && (
          <MenuButton accessibilityLabel="Check out to edit" disabled={checkingOut()}
            class="mx-2 h-7 flex-row items-center gap-1 rounded px-1 hover:bg-dev-glass-hover"
            items={activeRepos().map((item) => ({ id: item.workspaceRepoId, label: item.repoName }))}
            onSelect={({ id }) => void checkoutForEditor(id)}>
            <Icon name="plus" size={10} />
            <Text class="text-xs text-dev-link">{checkingOut() ? "Checking out…" : "Check out to edit"}</Text>
          </MenuButton>
        )}
        {hasSelection ? (
          <>
            <View class="shrink-0 flex-row items-center justify-between px-3 pb-1 pt-2">
              <View class="flex-row items-center gap-1.5">
                <Text class="text-(length:--text-meta) font-semibold uppercase tracking-[0.6px] text-dev-subtle">Files</Text>
                <Text class="font-mono text-(length:--text-meta) text-dev-placeholder">
                  {fileListState?.loading ? "…" : fileCount}
                </Text>
              </View>
              {repo && (
                <View class="min-w-0 shrink flex-row items-center gap-1">
                  {editorCheckout() && !editorCheckout()?.writeLockAttemptId && <IconButton label="Explorer actions" icon="more" iconSize={12}
                    onPress={() => explorerActions.update((open) => !open)} />}
                  <Menu align="end" open={checkoutPickerOpen()} onOpenChange={({ open }) => checkoutPickerOpen.set(open)}
                    popupWidth={260}
                    trigger={<View role="button" accessibilityLabel="Editor checkout" class="h-6 min-w-0 shrink flex-row items-center gap-1 rounded-md px-1 hover:bg-dev-row-hover">
                      <Icon name="branch" size={10} color={token("dev-link")} />
                      <Text class="min-w-0 shrink line-clamp-1 font-mono text-(length:--text-meta) text-dev-muted">{editorBranch() || "main"}</Text>
                      {editorCheckout()?.writeLockAttemptId && <Icon name="lock" size={10} color={token("dev-caution")} />}
                      <Icon name="chevron" size={10} />
                    </View>}>
                    <MenuItem accessibilityLabel="Editor canonical checkout" onSelect={() => selectWorkspaceRepo(editorSourceId() ?? null)}
                      class="flex-row items-center gap-2 rounded-lg px-2 py-1.5 hover:bg-dev-panel">
                      <Icon name="branch" size={11} color={token("dev-positive")} />
                      <Text class="flex-1 font-mono text-(length:--text-meta) text-dev-body">{repo.defaultBranch || "main"} · default</Text>
                      {!editorSession() && <Icon name="check" size={11} />}
                    </MenuItem>
                    <Text class="px-2 text-(length:--text-meta) uppercase text-dev-muted">Session checkouts</Text>
                    {() => editorOptions().map((checkout) => {
                      const { session } = checkout;
                      return <MenuItem accessibilityLabel={`Editor checkout: ${session.summary.title}`}
                        onSelect={() => selectWorkspaceRepo(checkout.workspaceRepoId, session)}
                        class="flex-row items-center gap-2 rounded-lg px-2 py-1.5 hover:bg-dev-panel">
                        <Icon name={checkout.writeLockAttemptId ? "lock" : "branch"} size={11} color={token("dev-link")} />
                        <View class="min-w-0 flex-1">
                          <Text class="line-clamp-1 font-mono text-(length:--text-meta) text-dev-body">{checkout.branchName || "detached"}</Text>
                          <Text class="line-clamp-1 text-(length:--text-meta) text-dev-muted">{session.summary.title}</Text>
                        </View>
                        {editorSessionId() === session.summary.sessionId && checkout.workspaceRepoId === targetRepoId && <Icon name="check" size={11} />}
                      </MenuItem>;
                    })}
                    {() => (checkoutList.fetching() || checkoutList.failed() || !editorOptions().length) &&
                      <Text class="px-2 py-1 text-xs text-dev-muted">{checkoutList.fetching() ? "Loading checkouts…" : checkoutList.failed() ? "Some checkouts could not be loaded." : "No session checkouts"}</Text>}
                  </Menu>
                </View>
              )}
            </View>

            {editorCheckout() ? <CheckoutFiles workspaceId={wsId} sessionId={editorSessionId()} repo={editorCheckout()!}
              repoKey={rKey} store={editorStore} expansion={repoFolderExpansion} filter={query()}
              refreshToken={diffRefreshToken()} actionsOpen={explorerActions()}
              cursorKey={() => isPaneFocused("sidebar") ? effectiveRepoFileCursorKey() : ""}
              onRowRef={(key, node) => { if (node) repoFileRowRefs.set(key, node); else repoFileRowRefs.delete(key); }}
              onOpen={() => { setActivePane("sidebar"); closeSidebarDrawer(); }}
            /> : <EditorFileList
              state={fileListState}
              expansion={repoFolderExpansion}
              repository
              filter={query()}
              activePath={activeFilePath}
              cursorKey={() => isPaneFocused("sidebar") ? effectiveRepoFileCursorKey() : ""}
              onRowRef={(key, node) => { if (node) repoFileRowRefs.set(key, node); else repoFileRowRefs.delete(key); }}
              isDirty={(path) => {
                const buffer = editorStore.buffers()[bufferKeyFor("workspace_root", wsId, "", targetRepoId, path)];
                return !!buffer && buffer.content !== buffer.savedContent;
              }}
              onOpen={(path) => {
                editorStore.openFile("workspace_root", wsId, "", targetRepoId, path);
                if (!sidebarDocked()) sidebarOverride.set(false);
              }}
            />}
          </>
        ) : (
          <View class="px-3 py-4">
            <Text class="text-xs leading-[17px] text-dev-caption">
              Select a repository from the list or dropdown above to browse its files.
            </Text>
          </View>
        )}
      </View>
    );
  };

  return {
    renderEditorSidebar,
  };
}
