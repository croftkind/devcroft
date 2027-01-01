import { View, cleanup, computed, resource, signal, token } from "nsh";
import { WorkspaceHost, type WorkspaceDto, type WorkspaceRepoDto } from "devcroft/native";
import { Button, Dialog, DialogSurface, Icon, IconButton, Spinner, Surface, Tooltip } from "../ui";
import { Input, Text } from "./fontScale";
import { nextCommandId, shortSha } from "./hostUtils";
import type { WorkspaceSettingsDraft } from "./workspaceSettingsDrafts";

function repositorySource(url: string) {
  if (!url.startsWith("/") || url.length <= 48) return url;
  return "…/" + url.split("/").slice(-3).join("/");
}

export function WorkspaceRepositories(props: {
  workspace: WorkspaceDto;
  draft: WorkspaceSettingsDraft;
  onWorkspaceChanged: (ws: WorkspaceDto) => void;
}) {
  const workspaceId = props.workspace.summary.workspaceId;
  // Clone results belong to the settings window, while notices belong to this tab.
  const { url, clones, isDisposed } = props.draft;
  let mounted = true;
  cleanup(() => { mounted = false; });
  const repos = computed(() => props.workspace.repos.filter((repo) => !repo.removedAtMs));
  const adding = signal(!!url());
  const expanded = signal(false);
  const removing = signal<WorkspaceRepoDto | null>(null);
  const pending = signal(false);
  const error = signal("");
  const message = signal("");
  const usageVersion = signal(0);
  const usage = resource(() => usageVersion(), () => WorkspaceHost.repoUsage(workspaceId));
  const checking = () => usage.loading() || !!usage.error();
  const blocker = (id: string) => {
    if (usage()?.agentRepoIds.includes(id)) return "Wait for the agent to finish or stop its run, then try again.";
    if (usage()?.terminalRepoIds.includes(id)) return "Close the terminal using this repository or the workspace root, then try again.";
    return "";
  };

  const clone = async (cloneUrl: string, retryId?: string) => {
    const repoName = (cloneUrl.replace(/[\\/]+$/, "").split(/[/:\\]/).pop() || cloneUrl).replace(/\.git$/i, "");
    const id = retryId ?? nextCommandId("clone");
    message.set("");
    error.set("");
    if (clones().some((item) => !item.error && item.repoName.toLowerCase() === repoName.toLowerCase())) {
      error.set(`“${repoName}” is already being cloned.`);
      return;
    }
    if (!retryId) {
      url.set("");
      adding.set(false);
    }
    clones.update((list) => [...list.filter((item) => item.id !== id), { id, repoName, cloneUrl }]);
    try {
      const updated = await WorkspaceHost.addRepo({ workspaceId, cloneUrl });
      if (isDisposed()) return;
      clones.update((list) => list.filter((item) => item.id !== id));
      props.onWorkspaceChanged(updated);
      if (mounted) message.set(`Added ${repoName}.`);
    } catch (err) {
      if (isDisposed()) return;
      const reason = err instanceof Error ? err.message : String(err);
      clones.update((list) => list.map((item) => item.id === id ? { ...item, error: reason || "Clone failed." } : item));
    }
  };

  const review = (repo: WorkspaceRepoDto) => {
    error.set("");
    message.set("");
    usageVersion.update((n) => n + 1);
    removing.set(repo);
  };

  const remove = async () => {
    const repo = removing();
    if (!repo || pending() || checking() || blocker(repo.workspaceRepoId)) return;
    pending.set(true);
    error.set("");
    try {
      const updated = await WorkspaceHost.removeRepo({ workspaceId, workspaceRepoId: repo.workspaceRepoId });
      removing.set(null);
      props.onWorkspaceChanged(updated);
      message.set(`Removed ${repo.repoName} from ${updated.summary.name}. Refresh the index to update its snapshot.`);
    } catch (err) {
      // The host checks again while holding the removal locks.
      error.set(err instanceof Error ? err.message : String(err));
      usageVersion.update((n) => n + 1);
    } finally {
      pending.set(false);
    }
  };

  const refresh = async () => {
    if (pending()) return;
    pending.set(true);
    error.set("");
    message.set("");
    usageVersion.update((n) => n + 1);
    try {
      props.onWorkspaceChanged(await WorkspaceHost.refreshRepoIndex({ workspaceId }));
      message.set("Repository index refreshed.");
    } catch (err) {
      error.set(err instanceof Error ? err.message : String(err));
    } finally {
      pending.set(false);
    }
  };

  return (
    <View class="gap-3">
      <View class="flex-row items-center justify-between gap-2">
        <View class="min-w-0 flex-1 gap-1">
          <Text class="text-sm font-semibold text-foreground">Repositories</Text>
          <Text class="text-xs text-muted-foreground">Available to sessions in {props.workspace.summary.name}.</Text>
        </View>
        <Button variant="primary" size="sm" accessibilityLabel="Add repository" onPress={() => adding.set(true)}>
          <Icon name="plus" size={13} color={token("primary-foreground")} />
          <Text class="text-xs font-medium text-primary-foreground">Add repository</Text>
        </Button>
      </View>
      {adding() && (
        <View class="flex-row items-center gap-2">
          <Input accessibilityLabel="Add repository URL" autoFocus value={url()} onChange={({ value }) => url.set(value)}
            placeholder="Git URL or absolute local path" autoCorrect={false} autoCapitalize="none"
            submitBehavior="submit" onSubmit={() => { if (url().trim()) void clone(url().trim()); }}
            class="min-h-9 min-w-0 flex-1 rounded-(--radius) border border-input bg-dev-field px-3 font-mono text-xs text-foreground focus:border-ring" />
          <Button accessibilityLabel="Attach Repository" disabled={!url().trim()} onPress={() => void clone(url().trim())}>
            <Text class="text-xs text-foreground">Attach</Text>
          </Button>
          <IconButton label="Cancel adding repository" icon="close" variant="ghost"
            onPress={() => { url.set(""); adding.set(false); }} />
        </View>
      )}
      {clones().map((item) => (
        <Surface class="flex-row items-center">
          {item.error ? <Icon name="alert" /> : <Spinner size={12} label={`Cloning ${item.repoName}`} />}
          <View class="min-w-0 flex-1 gap-1">
            <Text class="text-xs font-medium text-foreground">{item.repoName} · {item.error ? "Clone failed" : "Cloning…"}</Text>
            <Text class="line-clamp-1 text-xs text-muted-foreground">{item.cloneUrl}</Text>
            {!!item.error && <Text role="alert" class="text-xs text-destructive">{item.error}</Text>}
          </View>
          {!!item.error && (
            <>
              <Button size="sm" accessibilityLabel={`Retry cloning ${item.repoName}`} onPress={() => void clone(item.cloneUrl, item.id)}>
                <Text class="text-xs text-foreground">Retry</Text>
              </Button>
              <IconButton label={`Dismiss failed clone ${item.repoName}`} icon="close" variant="ghost"
                onPress={() => clones.update((list) => list.filter((entry) => entry.id !== item.id))} />
            </>
          )}
        </Surface>
      ))}
      <View class="rounded-xl corner-squircle border border-border bg-card">
        {!repos().length && <Text class="p-4 text-xs text-muted-foreground">No repositories attached. Add a repository to use it in sessions.</Text>}
        {repos().map((repo, index) => (
          <View class={`flex-row items-center gap-3 p-4 ${index ? "border-t border-border" : ""}`}>
            <Icon name="folder" size={16} />
            <View class="min-w-0 flex-1 gap-1"
              tooltip={<Tooltip class="max-w-96"><Text class="text-xs text-foreground">{repo.cloneUrl}</Text></Tooltip>}>
              <View class="flex-row flex-wrap items-center gap-2">
                <Text class="line-clamp-1 text-sm font-medium text-foreground">{repo.repoName}</Text>
                <Text class="line-clamp-1 font-mono text-[11px] text-muted-foreground">{repo.defaultBranch}</Text>
              </View>
              <Text class="line-clamp-1 text-xs text-muted-foreground">{repositorySource(repo.cloneUrl)}</Text>
            </View>
            {blocker(repo.workspaceRepoId) ? (
              <Text class="text-xs text-warning">In use</Text>
            ) : (
              <Text class="text-[11px] text-muted-foreground">{repo.indexedCommitSha ? `Indexed · ${shortSha(repo.indexedCommitSha)}` : "Unindexed"}</Text>
            )}
            <Button variant="outline" size="sm" accessibilityLabel={`Remove repository ${repo.repoName}`}
              disabled={pending()} onPress={() => review(repo)}>
              <Text class="text-xs text-foreground">Remove…</Text>
            </Button>
          </View>
        ))}
      </View>
      <Text class="text-xs text-muted-foreground">Removal affects only this workspace. The original repository stays intact.</Text>
      {!!message() && <Text class="text-xs text-success">{message()}</Text>}
      {!!error() && !removing() && <Text role="alert" class="text-xs text-destructive">{error()}</Text>}
      <View class="flex-row flex-wrap items-center justify-between gap-2 border-t border-border pt-3">
        <Button variant="ghost" size="sm" accessibilityLabel="Repository index snapshot" onPress={() => expanded.update((value) => !value)}>
          <Icon name={expanded() ? "chevron" : "chevronRight"} size={12} />
          <Text class="text-xs text-muted-foreground">Repository index snapshot</Text>
        </Button>
        <Button size="sm" variant="outline" accessibilityLabel="Refresh repository index" disabled={pending()} onPress={() => void refresh()}>
          <Icon name="refresh" size={12} />
          <Text class="text-xs text-foreground">Refresh index</Text>
        </Button>
      </View>
      {expanded() && <Text class="rounded-lg bg-dev-field p-3 font-mono text-xs text-muted-foreground">{props.workspace.repoIndexMd || "No snapshot yet. Refresh the index to create one."}</Text>}
      {removing() && (
        <Dialog accessibilityLabel="Remove repository confirmation" closeOnBackdropPress={false}
          onOpenChange={({ open }) => { if (!open && !pending()) removing.set(null); }}>
          <DialogSurface class="w-[440px] max-w-full gap-4 p-6">
            <Text class="text-base font-semibold text-foreground">Remove {removing()?.repoName} from {props.workspace.summary.name}?</Text>
            {usage.loading() ? <Text class="text-xs text-muted-foreground">Checking repository usage…</Text>
              : usage.error() ? (
                <Text role="alert" class="text-sm text-destructive">Couldn’t check repository usage. {String(usage.error())}</Text>
              ) : blocker(removing()?.workspaceRepoId ?? "") ? (
                <Text role="alert" class="text-sm text-foreground">Repository in use. {blocker(removing()?.workspaceRepoId ?? "")}</Text>
              ) : (
                <>
                  <Text class="text-sm text-foreground">This deletes the local mirror, PR checkouts, and clean or archived session checkouts.</Text>
                  <Text class="text-sm text-foreground">Unarchived session checkouts with uncommitted changes or local commits stay on disk.</Text>
                  <Text class="text-sm text-muted-foreground">The original repository and other workspaces are unaffected.</Text>
                </>
              )}
            {!!error() && <Text role="alert" class="text-xs text-destructive">{error()}</Text>}
            <View class="flex-row justify-end gap-2">
              <Button accessibilityLabel="Cancel repository removal" disabled={pending()} onPress={() => { removing.set(null); error.set(""); }}>
                <Text class="text-xs text-foreground">Cancel</Text>
              </Button>
              {!!usage.error() && !usage.loading() && (
                <Button accessibilityLabel="Retry usage check" onPress={() => usageVersion.update((n) => n + 1)}>
                  <Text class="text-xs text-foreground">Retry</Text>
                </Button>
              )}
              {!checking() && !blocker(removing()?.workspaceRepoId ?? "") && (
                <Button variant="danger" accessibilityLabel="Confirm repository removal" disabled={pending()} onPress={() => void remove()}>
                  <Text class="text-xs font-semibold text-destructive-foreground">{pending() ? "Removing…" : "Remove repository"}</Text>
                </Button>
              )}
            </View>
          </DialogSurface>
        </Dialog>
      )}
    </View>
  );
}
