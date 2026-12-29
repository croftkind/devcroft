import { token, View, batch, cleanup, effect, signal } from "nsh";
import { Switch, Button, Select } from "../../ui";
import { autoRollover, toggleAutoRollover } from "../coldWake";
import { Input, Text } from "../fontScale";
import { WorkspaceHost } from "devcroft/native";
import { nextCommandId, shortSha } from "../hostUtils";
import { Icon, IconButton, Spinner, WorkspaceBadge, workspaceSurfaceClass } from "../workspaceUI";
import { type SettingsViewProps, cardClass, inputClass, primaryBtnClass, secondaryBtnClass, monoInputClass, dangerBtnClass } from "./settingsMeta";

export function createWorkspaceSettings(props: SettingsViewProps) {

  type PendingRepoClone = {
    id: string;
    workspaceId: string;
    repoName: string;
    cloneUrl: string;
    status: "cloning" | "failed";
    error?: string;
  };
  const newRepoUrl = signal("");
  const pendingClones = signal<PendingRepoClone[]>([]);
  const wsPending = signal(false);
  const wsError = signal("");
  const wsMessage = signal("");
  const confirmDeleteWs = signal(false);
  const wsEditId = signal("");
  const wsEditName = signal("");
  const idleCompaction = signal(false);
  const warmTokens = signal("80000");
  const wsEditProfileId = signal("");

  effect(() => {
    const ws = props.workspace;
    if (!ws) return;
    if (wsEditId() !== ws.summary.workspaceId) {
      batch(() => {
        wsEditId.set(ws.summary.workspaceId);
        newRepoUrl.set("");
        confirmDeleteWs.set(false);
        wsError.set("");
        wsMessage.set("");
        wsEditName.set(ws.summary.name);
        idleCompaction.set(ws.summary.idleCompaction ?? false);
        warmTokens.set(String(ws.summary.warmCompactionTokens || 80_000));
        wsEditProfileId.set(ws.summary.profileId);
      });
    }
  });

  const saveWorkspaceSettings = async () => {
    const ws = props.workspace;
    if (!ws || wsPending()) return;
    const nextName = wsEditName().trim();
    if (!nextName) {
      wsError.set("Workspace name is required.");
      return;
    }
    const warmCompactionTokens = Number(warmTokens());
    if (!Number.isInteger(warmCompactionTokens) || warmCompactionTokens < 60_000 || warmCompactionTokens > 2_147_483_647) {
      wsError.set("Enter a whole number of tokens between 60,000 and 2,147,483,647.");
      return;
    }
    const nextProfileId = wsEditProfileId() || ws.summary.profileId;
    batch(() => {
      wsPending.set(true);
      wsError.set("");
      wsMessage.set("");
    });
    try {
      const updated = await WorkspaceHost.update({
        workspaceId: ws.summary.workspaceId,
        name: nextName,
        profileId: nextProfileId,
        accentColor: ws.summary.accentColor,
        idleCompaction: idleCompaction(),
        warmCompactionTokens,
      }
      );
      if (disposed) return;
      props.onWorkspaceChanged(updated);
      await props.onProfilesChanged();
      if (wsEditId() === ws.summary.workspaceId) wsMessage.set("Workspace settings saved.");
    } catch (err) {
      if (wsEditId() === ws.summary.workspaceId) wsError.set(err instanceof Error ? err.message : String(err));
    } finally {
      wsPending.set(false);
    }
  };

  const inferRepoName = (rawUrl: string) => {
    const trimmed = rawUrl.trim().replace(/[\\/]+$/, "");
    const lastSegment = trimmed.split(/[/:\\]/).pop() ?? trimmed;
    return lastSegment.replace(/\.git$/i, "") || trimmed;
  };

  let disposed = false;
  cleanup(() => { disposed = true; });

  const startRepoClone = (wsId: string, url: string, existingId?: string) => {
    const repoName = inferRepoName(url);
    const cloneId = existingId ?? nextCommandId("clone");
    wsError.set("");
    wsMessage.set("");
    if (existingId) {
      pendingClones.update((list) =>
        list.map((item) => (item.id === existingId ? { ...item, status: "cloning", error: undefined } : item)),
      );
    } else {
      pendingClones.update((list) => [
        ...list,
        { id: cloneId, workspaceId: wsId, repoName, cloneUrl: url, status: "cloning" },
      ]);
    }

    void WorkspaceHost.addRepo({ workspaceId: wsId, cloneUrl: url }).then(
      (updated) => {
        if (disposed) return;
        pendingClones.update((list) => list.filter((item) => item.id !== cloneId));
        if (props.workspace?.summary.workspaceId === wsId) {
          props.onWorkspaceChanged(updated);
          wsMessage.set(`Repository "${repoName}" cloned and attached.`);
        }
      },
      (err) => {
        if (disposed) return;
        const message = err instanceof Error ? err.message : String(err);
        pendingClones.update((list) =>
          list.map((item) => (item.id === cloneId ? { ...item, status: "failed", error: message } : item)),
        );
      },
    );
  };

  const addRepo = () => {
    const ws = props.workspace;
    const url = newRepoUrl().trim();
    if (!ws || !url) return;
    const wsId = ws.summary.workspaceId;
    const repoName = inferRepoName(url);
    const alreadyCloning = pendingClones().some(
      (item) =>
        item.workspaceId === wsId
        && item.status === "cloning"
        && (item.cloneUrl === url || item.repoName.toLowerCase() === repoName.toLowerCase()),
    );
    if (alreadyCloning) {
      wsError.set(`"${repoName}" is already being cloned.`);
      return;
    }
    newRepoUrl.set("");
    startRepoClone(wsId, url);
  };

  const dismissPendingClone = (id: string) => {
    pendingClones.update((list) => list.filter((item) => item.id !== id));
  };

  const removeRepo = async (repoId: string, repoName: string) => {
    const ws = props.workspace;
    if (!ws || wsPending()) return;
    batch(() => {
      wsPending.set(true);
      wsError.set("");
      wsMessage.set("");
    });
    try {
      const updated = await WorkspaceHost.removeRepo({ workspaceId: ws.summary.workspaceId, workspaceRepoId: repoId });
      if (disposed) return;
      props.onWorkspaceChanged(updated);
      if (wsEditId() === ws.summary.workspaceId) wsMessage.set(`Removed repository "${repoName}".`);
    } catch (err) {
      if (wsEditId() === ws.summary.workspaceId) wsError.set(String(err));
    } finally {
      wsPending.set(false);
    }
  };

  const refreshRepoIndex = async () => {
    const ws = props.workspace;
    if (!ws || wsPending()) return;
    batch(() => {
      wsPending.set(true);
      wsError.set("");
      wsMessage.set("");
    });
    try {
      const updated = await WorkspaceHost.refreshRepoIndex({
        workspaceId: ws.summary.workspaceId,
      });
      if (disposed) return;
      props.onWorkspaceChanged(updated);
      if (wsEditId() === ws.summary.workspaceId) wsMessage.set("Repository index refreshed.");
    } catch (err) {
      if (wsEditId() === ws.summary.workspaceId) wsError.set(String(err));
    } finally {
      wsPending.set(false);
    }
  };

  const deleteWorkspace = async () => {
    const ws = props.workspace;
    if (!ws || wsPending()) return;
    wsPending.set(true);
    wsError.set("");
    try {
      await WorkspaceHost.delete({ workspaceId: ws.summary.workspaceId });
      confirmDeleteWs.set(false);
      await props.onWorkspaceDeleted(ws.summary.workspaceId);
    } catch (err) {
      if (wsEditId() === ws.summary.workspaceId) wsError.set(String(err));
    } finally {
      wsPending.set(false);
    }
  };

  const WorkspaceSettings = () => (
    <View class="gap-4">
      {props.workspace ? (() => {
        const ws = props.workspace!;
        const boundProfile = props.profiles.find((p) => p.profileId === ws.summary.profileId);
        const activeRepos = ws.repos.filter((r) => !r.removedAtMs);
        const wsClones = pendingClones().filter((item) => item.workspaceId === ws.summary.workspaceId);
        const cloningCount = wsClones.filter((item) => item.status === "cloning").length;
        return (
          <>
            <View class={cardClass}>
              <View class="flex-row items-center justify-between gap-2">
                <View class="gap-0.5">
                  <Text class="text-[14px] font-semibold text-dev-foreground">{ws.summary.name}</Text>
                  <Text class="font-mono text-[11px] text-dev-subtle">ID: {ws.summary.workspaceId}</Text>
                </View>
                {boundProfile && <WorkspaceBadge label={boundProfile.name} />}
              </View>

              <View class="flex-row items-center gap-3 border-t border-border pt-3">
                <View class="min-w-0 flex-1 gap-1">
                  <Text class="text-xs font-semibold text-foreground">Automatic context rollover</Text>
                  <Text class="text-xs text-muted-foreground">Start fresh with a handoff on send after an hour idle with 50,000 or more tokens in a session thread.</Text>
                </View>
                <Switch accessibilityLabel="Automatic context rollover"
                  checked={autoRollover(ws.summary.workspaceId)}
                  onChange={() => toggleAutoRollover(ws.summary.workspaceId)} />
              </View>

              <View class="gap-3 border-t border-dev-outline pt-3">
                <Text class="text-[12px] font-semibold text-dev-foreground">Workspace Details</Text>
                <View class="flex-row flex-wrap gap-3">
                  <View class="min-w-[200px] flex-1 gap-1">
                    <Text class="text-[11px] font-medium text-dev-secondary">Workspace Name</Text>
                    <Input
                      accessibilityLabel="Workspace name"
                      value={wsEditName()}
                      onChange={({ value }) => wsEditName.set(value)}
                      class={inputClass}
                    />
                  </View>
                  <View class="min-w-[200px] flex-1 gap-1">
                    <Text class="text-[11px] font-medium text-dev-secondary">Bound Profile</Text>
                    <Select
                      accessibilityLabel="Workspace bound profile"
                      items={props.profiles.map((p) => ({ value: p.profileId, title: p.name }))}
                      value={wsEditProfileId()}
                      onChange={({ value }) => { if (value) wsEditProfileId.set(value); }}
                      cover={false}
                      placement="bottom"
                      align="end"
                      offset={4}
                      popupClass={`${workspaceSurfaceClass} min-w-[200px] rounded-xl p-1.5 shadow-xl`}
                      itemClass="rounded-lg px-2.5 py-1.5 text-[12px] text-dev-foreground hover:bg-dev-hover"
                      trigger={(
                        <View class={`${inputClass} flex-row items-center gap-2`}>
                          <Text class="min-w-0 flex-1 line-clamp-1 text-[12.5px] text-foreground">
                            {props.profiles.find((profile) => profile.profileId === wsEditProfileId())?.name ?? "Select a profile"}
                          </Text>
                          <Icon name="chevron" size={10} />
                        </View>
                      )}
                    />
                  </View>
                </View>
                <View class="flex-row items-center gap-3">
                  <View class="min-w-0 flex-1 gap-1">
                    <Text class="text-xs font-semibold text-foreground">Warm compaction threshold</Text>
                    <Text class="text-xs text-muted-foreground">Suggest compaction at milestones in the main session thread. Minimum 60,000 tokens.</Text>
                  </View>
                  <Input accessibilityLabel="Warm compaction token threshold" value={warmTokens()}
                    onChange={({ value }) => warmTokens.set(value)} class={`${inputClass} w-24`} />
                </View>
                <View class="flex-row items-center gap-3">
                  <View class="min-w-0 flex-1 gap-1">
                    <Text class="text-xs font-semibold text-foreground">Compact idle sessions automatically</Text>
                    <Text class="text-xs text-muted-foreground">After 3½ minutes idle, compact above the threshold with a minimum of 80,000 tokens. Uses provider quota.</Text>
                  </View>
                  <Switch accessibilityLabel="Compact idle sessions automatically" checked={idleCompaction()}
                    onChange={() => idleCompaction.update((value) => !value)} />
                </View>
                <View class="flex-row justify-end">
                  <Button embedded
                    accessibilityLabel="Save workspace settings"
                    disabled={wsPending() || !wsEditName().trim()}
                    onPress={() => void saveWorkspaceSettings()}
                    class={primaryBtnClass}
                  >
                    <Text class="text-[12px] font-semibold text-dev-on-primary">
                      {wsPending() ? "Saving…" : "Save Workspace"}
                    </Text>
                  </Button>
                </View>
              </View>

              <View class="gap-2 border-t border-dev-outline pt-3">
                <View class="flex-row items-center justify-between">
                  <View class="flex-row items-center gap-2">
                    <Text class="text-[12px] font-semibold text-dev-foreground">
                      Attached Repositories ({activeRepos.length})
                    </Text>
                    {cloningCount > 0 && (
                      <View class="flex-row items-center gap-1.5 rounded-md border border-dev-link/35 bg-dev-link/10 px-2 py-0.5">
                        <Spinner size={10} color={token("dev-link")} label="Cloning repositories" />
                        <Text class="text-[10.5px] font-medium text-dev-link">
                          Cloning {cloningCount}…
                        </Text>
                      </View>
                    )}
                  </View>
                  <Button embedded
                    accessibilityLabel="Refresh repository index"
                    disabled={wsPending()}
                    onPress={() => void refreshRepoIndex()}
                    class={secondaryBtnClass}
                  >
                    <Icon name="refresh" size={12} color={token("dev-link")} />
                    <Text class="text-[11.5px] font-medium text-dev-link">Refresh Index</Text>
                  </Button>
                </View>

                <View class="flex-row items-center gap-2">
                  <Input
                    accessibilityLabel="Add repository URL"
                    value={newRepoUrl()}
                    onChange={({ value }) => newRepoUrl.set(value)}
                    placeholder="git@github.com:org/repo.git or /absolute/local/repo"
                    autoCorrect={false}
                    autoCapitalize="none"
                    submitBehavior="submit"
                    onSubmit={() => addRepo()}
                    class={`${monoInputClass} min-w-0 flex-1`}
                  />
                  <Button embedded
                    accessibilityLabel="Attach Repository"
                    disabled={!newRepoUrl().trim()}
                    onPress={() => addRepo()}
                    class={primaryBtnClass}
                  >
                    <Text class="text-[12px] font-semibold text-dev-on-primary">Add Repo</Text>
                  </Button>
                </View>

                <View class="gap-1.5">
                  {wsClones.map((item) => (
                    <View
                      class={`flex-row items-center gap-2 rounded-lg border px-3 py-2 ${
                        item.status === "failed"
                          ? "border-dev-negative/35 bg-dev-panel"
                          : "border-dev-link/35 bg-dev-link/10"
                      }`}
                    >
                      {item.status === "cloning" ? (
                        <Spinner size={12} color={token("dev-link")} label={`Cloning ${item.repoName}`} />
                      ) : (
                        <Icon name="alert" size={12} color={token("dev-negative")} />
                      )}
                      <View class="min-w-0 flex-1 gap-0.5">
                        <View class="flex-row items-center gap-2">
                          <Text class="font-mono text-[12px] font-medium text-dev-foreground">{item.repoName}</Text>
                          <Text
                            class={`font-mono text-[10px] ${
                              item.status === "failed" ? "text-dev-error" : "text-dev-link"
                            }`}
                          >
                            {item.status === "failed" ? "Clone failed" : "Cloning…"}
                          </Text>
                        </View>
                        <Text class="line-clamp-1 font-mono text-[10.5px] text-dev-caption">{item.cloneUrl}</Text>
                        {item.error ? (
                          <Text role="alert" class="text-[11px] text-dev-error">{item.error}</Text>
                        ) : null}
                      </View>
                      {item.status === "failed" && (
                        <View class="flex-row items-center gap-1">
                          <Button embedded
                            accessibilityLabel={`Retry cloning ${item.repoName}`}
                            onPress={() => startRepoClone(item.workspaceId, item.cloneUrl, item.id)}
                            class="h-7 items-center justify-center rounded-md border border-dev-outline bg-dev-card px-2 hover:bg-dev-hover"
                          >
                            <Text class="text-[11px] font-medium text-dev-body">Retry</Text>
                          </Button>
                          <IconButton
                            label={`Dismiss failed clone ${item.repoName}`}
                            icon="close"
                            iconSize={11}
                            class="h-7 w-7"
                            onPress={() => dismissPendingClone(item.id)}
                          />
                        </View>
                      )}
                    </View>
                  ))}
                  {activeRepos.map((repo) => (
                    <View class="flex-row items-center gap-2 rounded-lg border border-dev-outline bg-dev-canvas px-3 py-2">
                      <Icon name="folder" size={12} color={token("dev-link")} />
                      <View class="min-w-0 flex-1 gap-0.5">
                        <View class="flex-row items-center gap-2">
                          <Text class="font-mono text-[12px] font-medium text-dev-foreground">{repo.repoName}</Text>
                          <Text class="font-mono text-[10px] text-dev-subtle">{repo.defaultBranch || "main"}</Text>
                          {repo.indexedCommitSha ? (
                            <Text class="font-mono text-[10px] text-dev-positive">idx {shortSha(repo.indexedCommitSha)}</Text>
                          ) : null}
                        </View>
                        <Text class="line-clamp-1 font-mono text-[10.5px] text-dev-caption">{repo.cloneUrl}</Text>
                      </View>
                      <IconButton
                        label={`Remove repository ${repo.repoName}`}
                        icon="trash"
                        iconSize={12}
                        class="h-7 w-7"
                        disabled={wsPending()}
                        onPress={() => void removeRepo(repo.workspaceRepoId, repo.repoName)}
                      />
                    </View>
                  ))}
                </View>
              </View>

              {ws.repoIndexMd ? (
                <View class="gap-1.5 border-t border-dev-outline pt-3">
                  <Text class="text-[11.5px] font-medium text-dev-secondary">Repository Index Snapshot</Text>
                  <Text class="rounded-lg border border-dev-outline bg-dev-field p-3 font-mono text-[11px] leading-[17px] text-dev-secondary">
                    {ws.repoIndexMd}
                  </Text>
                </View>
              ) : null}

              {wsError() ? <Text role="alert" class="text-[12px] text-dev-error">{wsError()}</Text> : null}
              {wsMessage() ? <Text class="text-[12px] text-dev-positive">{wsMessage()}</Text> : null}
            </View>

            <View class="gap-3 rounded-xl border border-dev-negative/35 bg-dev-panel p-4">
              <Text class="text-[13px] font-semibold text-dev-negative">Danger Zone</Text>
              <Text class="text-[12px] text-dev-negative">
                Deleting this workspace removes its cloned repositories, session checkouts, and local workspace database.
              </Text>
              <View class="flex-row items-center gap-2">
                {confirmDeleteWs() ? (
                  <>
                    <Button embedded
                      accessibilityLabel="Confirm delete workspace"
                      disabled={wsPending()}
                      onPress={() => void deleteWorkspace()}
                      class={dangerBtnClass}
                    >
                      <Text class="text-[12px] font-semibold text-dev-negative">Confirm Delete "{ws.summary.name}"</Text>
                    </Button>
                    <Button embedded
                      accessibilityLabel="Cancel delete workspace"
                      disabled={wsPending()}
                      onPress={() => confirmDeleteWs.set(false)}
                      class={secondaryBtnClass}
                    >
                      <Text class="text-[12px] text-dev-body">Cancel</Text>
                    </Button>
                  </>
                ) : (
                  <Button embedded
                    accessibilityLabel="Delete Workspace"
                    disabled={wsPending()}
                    onPress={() => confirmDeleteWs.set(true)}
                    class={dangerBtnClass}
                  >
                    <Icon name="trash" size={12} color={token("dev-negative")} />
                    <Text class="text-[12px] font-medium text-dev-error-label">Delete Workspace</Text>
                  </Button>
                )}
              </View>
            </View>
          </>
        );
      })() : (
        <View class={cardClass}>
          <Text class="text-[12.5px] text-dev-muted">Select or create a workspace to manage its repositories.</Text>
        </View>
      )}
    </View>
  );

  return {
    WorkspaceSettings,
  };
}
