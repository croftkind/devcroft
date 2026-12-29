import { View, cleanup, computed, resource, signal } from "nsh";
import type { WorkspaceSettingsDraft } from "./workspaceSettingsDrafts";
import { Text } from "./fontScale";
import {
  WorkspaceHost,
  type BulkCleanupWorkspaceResultDto,
  type SessionStorageEntryDto,
  type WorkspaceCleanupPolicyDto,
  type WorkspaceDto,
} from "devcroft/native";
import { Badge, Button, Icon, Select, Separator, Spinner, Surface, Switch } from "../ui";

const GRACE_HOUR_OPTIONS = [
  { value: "0", title: "Immediately" },
  { value: "6", title: "After 6 hours" },
  { value: "24", title: "After 24 hours" },
  { value: "72", title: "After 3 days" },
  { value: "168", title: "After 7 days" },
];

const IDLE_DAY_OPTIONS = [
  { value: "3", title: "3 days" },
  { value: "7", title: "7 days" },
  { value: "14", title: "14 days" },
  { value: "30", title: "30 days" },
  { value: "60", title: "60 days" },
];

export function formatStorageBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return unit === 0 ? `${Math.round(value)} B` : `${value >= 10 ? value.toFixed(1) : value.toFixed(2)} ${units[unit]}`;
}

function formatIdleAge(lastActivityMs: number): string {
  if (!lastActivityMs) return "";
  const elapsedMs = Math.max(0, Date.now() - lastActivityMs);
  const mins = Math.floor(elapsedMs / 60_000);
  if (mins < 60) return mins <= 1 ? "active now" : `idle ${mins}m`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `idle ${hours}h`;
  const days = Math.floor(hours / 24);
  return `idle ${days}d`;
}

function summarizeBulkResult(result: BulkCleanupWorkspaceResultDto): string {
  const parts: string[] = [];
  if (result.archivedSessionCount > 0) {
    parts.push(
      `Archived ${result.archivedSessionCount} ${result.archivedSessionCount === 1 ? "session" : "sessions"}`,
    );
  }
  if (result.cleanedBuildDirCount > 0) {
    parts.push(
      `Cleaned ${result.cleanedBuildDirCount} build ${result.cleanedBuildDirCount === 1 ? "cache" : "caches"}`,
    );
  }
  if (result.prunedPrCheckoutCount > 0) {
    parts.push(
      `Pruned ${result.prunedPrCheckoutCount} PR ${result.prunedPrCheckoutCount === 1 ? "checkout" : "checkouts"}`,
    );
  }
  if (parts.length === 0) {
    if (result.skippedSessionCount > 0) {
      return `Nothing cleaned (${result.skippedSessionCount} skipped to protect local or active work).`;
    }
    return "Workspace storage is already clean.";
  }
  const reclaimed = result.reclaimedBytes > 0 ? ` · reclaimed ${formatStorageBytes(result.reclaimedBytes)}` : "";
  const skipped = result.skippedSessionCount > 0 ? ` (${result.skippedSessionCount} skipped)` : "";
  return `${parts.join(", ")}${reclaimed}${skipped}.`;
}

export function WorkspaceStorageSettings(props: {
  workspace: WorkspaceDto;
  draft: WorkspaceSettingsDraft;
  onWorkspaceChanged: (ws: WorkspaceDto) => void;
}) {
  const refreshTick = signal(0);
  const busy = signal(false);
  const savingPolicy = signal(false);
  const actionError = signal("");
  const message = signal("");

  const workspaceId = computed(() => props.workspace.summary.workspaceId);

  const storageResource = resource(
    () => ({ wsId: workspaceId(), tick: refreshTick() }),
    ({ wsId }) => WorkspaceHost.inspectWorkspaceStorage(wsId),
  );
  const report = () => storageResource() ?? null;
  const loading = () => storageResource.loading();
  const error = () => {
    if (actionError()) return actionError();
    const err = storageResource.error();
    if (!err) return "";
    return err instanceof Error ? err.message : String(err);
  };

  const policyDraft = props.draft.policy;
  const editablePolicy = () => policyDraft() ?? report()?.policy;
  const patchPolicy = (patch: Partial<WorkspaceCleanupPolicyDto>) => {
    const base = editablePolicy();
    if (!base) return;
    policyDraft.set({ ...base, ...patch });
    if (!policyDirty()) policyDraft.set(null);
  };

  const autoArchiveMergedPrs = () => editablePolicy()?.autoArchiveMergedPrs ?? false;
  const mergedPrGraceHours = () => editablePolicy()?.mergedPrGraceHours ?? 24;
  const autoArchiveIdleEnabled = () => editablePolicy()?.autoArchiveIdleEnabled ?? false;
  const idleDays = () => editablePolicy()?.idleDays ?? 14;
  const pruneStalePrCheckouts = () => editablePolicy()?.pruneStalePrCheckoutsEnabled ?? true;
  const prCheckoutIdleDays = () => editablePolicy()?.prCheckoutIdleDays ?? 14;

  let disposed = false;
  cleanup(() => {
    disposed = true;
  });

  const reloadStorage = () => {
    actionError.set("");
    refreshTick.update((n) => n + 1);
  };

  const runBulkAction = async (
    action: string,
    sessionIds: string[] = [],
    customIdleDays = 0,
  ) => {
    const wsId = workspaceId();
    if (!wsId || busy()) return;
    busy.set(true);
    actionError.set("");
    message.set("");
    try {
      const result = await WorkspaceHost.bulkCleanupWorkspace({
        workspaceId: wsId,
        action,
        sessionIds,
        idleDays: customIdleDays,
      });
      if (disposed || workspaceId() !== wsId) return;
      message.set(summarizeBulkResult(result));
      if (result.archivedSessionCount > 0) {
        try {
          const updatedWs = await WorkspaceHost.get(wsId);
          if (!disposed && workspaceId() === wsId) {
            props.onWorkspaceChanged(updatedWs);
          }
        } catch {
          // Storage reload below still updates this view.
        }
      }
      refreshTick.update((n) => n + 1);
    } catch (err) {
      if (!disposed) {
        actionError.set(err instanceof Error ? err.message : String(err));
      }
    } finally {
      if (!disposed) {
        busy.set(false);
      }
    }
  };

  const savePolicy = async () => {
    const wsId = workspaceId();
    const current = editablePolicy();
    if (!wsId || !current || savingPolicy()) return;
    savingPolicy.set(true);
    actionError.set("");
    message.set("");
    try {
      await WorkspaceHost.updateWorkspaceCleanupPolicy({
        workspaceId: wsId,
        autoArchiveMergedPrs: current.autoArchiveMergedPrs,
        mergedPrGraceHours: current.mergedPrGraceHours,
        autoArchiveIdleEnabled: current.autoArchiveIdleEnabled,
        idleDays: current.idleDays,
        pruneStalePrCheckoutsEnabled: current.pruneStalePrCheckoutsEnabled,
        prCheckoutIdleDays: current.prCheckoutIdleDays,
      });
      if (policyDraft() === current) policyDraft.set(null);
      if (disposed || workspaceId() !== wsId) return;
      message.set("Retention policy saved.");
      refreshTick.update((n) => n + 1);
    } catch (err) {
      if (!disposed) {
        actionError.set(err instanceof Error ? err.message : String(err));
      }
    } finally {
      if (!disposed) {
        savingPolicy.set(false);
      }
    }
  };

  const sessions = computed(() => report()?.sessions ?? []);
  const cleanSessions = computed(() => sessions().filter((s) => s.safeToArchive));
  const cleanMergedSessions = computed(() =>
    cleanSessions().filter((s) => s.prStatus === "merged" || s.prStatus === "closed"),
  );
  const cleanableBuildSessions = computed(() =>
    sessions().filter((s) => s.buildArtifactBytes > 0 && !s.hasActiveAttempts && !s.hasOpenTerminals),
  );
  const cleanableBuildBytes = computed(() =>
    cleanableBuildSessions().reduce((sum, s) => sum + s.buildArtifactBytes, 0),
  );

  const policyDirty = computed(() => {
    const current = report()?.policy;
    if (!current) return false;
    return (
      current.autoArchiveMergedPrs !== autoArchiveMergedPrs() ||
      current.mergedPrGraceHours !== mergedPrGraceHours() ||
      current.autoArchiveIdleEnabled !== autoArchiveIdleEnabled() ||
      current.idleDays !== idleDays() ||
      current.pruneStalePrCheckoutsEnabled !== pruneStalePrCheckouts() ||
      current.prCheckoutIdleDays !== prCheckoutIdleDays()
    );
  });

  const renderSessionRow = (entry: SessionStorageEntryDto) => {
    const idleLabel = formatIdleAge(entry.lastActivityMs);
    const repoLabel = `${entry.checkoutRepoCount} ${entry.checkoutRepoCount === 1 ? "repo" : "repos"}`;
    const metaParts = [repoLabel, idleLabel].filter(Boolean).join(" · ");
    const canCleanBuild = entry.buildArtifactBytes > 0 && !entry.hasActiveAttempts && !entry.hasOpenTerminals;
    return (
      <View class="gap-2 rounded-lg corner-squircle border border-border bg-dev-field px-3 py-2.5">
        <View class="flex-row items-start justify-between gap-3">
          <View class="min-w-0 flex-1 gap-1">
            <View class="flex-row flex-wrap items-center gap-1.5">
              <Text class="text-[12.5px] font-medium text-foreground">
                {entry.title || entry.sessionId}
              </Text>
              {entry.hasActiveAttempts ? (
                <Badge label="Running" tone="warning" />
              ) : entry.hasOpenTerminals ? (
                <Badge label="Terminal open" tone="warning" />
              ) : entry.uncommittedFileCount > 0 || entry.localOnlyCommitCount > 0 ? (
                <Badge
                  label={[
                    entry.uncommittedFileCount > 0 ? `${entry.uncommittedFileCount} uncommitted` : "",
                    entry.localOnlyCommitCount > 0 ? `${entry.localOnlyCommitCount} local ${entry.localOnlyCommitCount === 1 ? "commit" : "commits"}` : "",
                  ].filter(Boolean).join(" · ")}
                  tone="warning"
                />
              ) : (
                <Badge label="Clean" tone="success" />
              )}
              {entry.prStatus === "merged" ? (
                <Badge label="PR merged" tone="primary" />
              ) : entry.prStatus === "closed" ? (
                <Badge label="PR closed" tone="neutral" />
              ) : entry.prStatus === "open" ? (
                <Badge label="PR open" tone="neutral" />
              ) : null}
            </View>
            <Text class="text-[11px] text-muted-foreground">{metaParts}</Text>
            {entry.buildArtifactDirs.length > 0 && (
              <Text class="font-mono text-[10.5px] text-muted-foreground">
                Build caches ({formatStorageBytes(entry.buildArtifactBytes)}): {entry.buildArtifactDirs.slice(0, 4).join(", ")}
                {entry.buildArtifactDirs.length > 4 ? ` +${entry.buildArtifactDirs.length - 4}` : ""}
              </Text>
            )}
          </View>

          <View class="shrink-0 items-end gap-1.5">
            <Text class="font-mono text-[12px] font-medium tabular-nums text-foreground">
              {formatStorageBytes(entry.checkoutBytes)}
            </Text>
            <View class="flex-row items-center gap-1.5">
              {canCleanBuild && (
                <Button
                  accessibilityLabel={`Clean build caches for ${entry.title || entry.sessionId}`}
                  variant="outline"
                  size="xs"
                  disabled={busy()}
                  onPress={() => void runBulkAction("clean_build_artifacts", [entry.sessionId])}
                >
                  <Text class="text-[11px] text-foreground">Clean cache</Text>
                </Button>
              )}
              {entry.safeToArchive && (
                <Button
                  accessibilityLabel={`Archive clean session ${entry.title || entry.sessionId}`}
                  variant="default"
                  size="xs"
                  disabled={busy()}
                  onPress={() => void runBulkAction("archive_clean_sessions", [entry.sessionId])}
                >
                  <Icon name="archive" size={11} />
                  <Text class="text-[11px] text-secondary-foreground">Archive</Text>
                </Button>
              )}
            </View>
          </View>
        </View>
      </View>
    );
  };

  return (
    <View class="gap-4">
      <Surface>
        <View class="flex-row items-center justify-between gap-2">
          <View class="gap-0.5">
            <Text class="text-[13px] font-semibold text-foreground">Disk Usage</Text>
            <Text class="text-[11.5px] text-muted-foreground">
              Allocated storage across session checkouts, build caches, PR checkouts, and mirrors.
            </Text>
          </View>
          <Button
            accessibilityLabel="Refresh storage report"
            variant="default"
            size="sm"
            disabled={loading() || busy()}
            onPress={() => reloadStorage()}
          >
            {loading() ? <Spinner size={12} label="Scanning storage" /> : <Icon name="refresh" size={12} />}
            <Text class="text-xs text-secondary-foreground">{loading() ? "Scanning…" : "Refresh"}</Text>
          </Button>
        </View>

        {report() ? (
          <>
            <View class="flex-row flex-wrap gap-2">
              <View class="min-w-[125px] flex-1 gap-0.5 rounded-lg corner-squircle border border-border bg-dev-field px-3 py-2">
                <Text class="text-[11px] text-muted-foreground">Session Checkouts</Text>
                <Text class="font-mono text-[14px] font-semibold tabular-nums text-foreground">
                  {formatStorageBytes(report()!.totalSessionBytes)}
                </Text>
              </View>
              <View class="min-w-[125px] flex-1 gap-0.5 rounded-lg corner-squircle border border-border bg-dev-field px-3 py-2">
                <Text class="text-[11px] text-muted-foreground">Build Caches</Text>
                <Text class="font-mono text-[14px] font-semibold tabular-nums text-foreground">
                  {formatStorageBytes(report()!.totalBuildArtifactBytes)}
                </Text>
              </View>
              <View class="min-w-[125px] flex-1 gap-0.5 rounded-lg corner-squircle border border-border bg-dev-field px-3 py-2">
                <Text class="text-[11px] text-muted-foreground">PR Checkouts ({report()!.prCheckoutCount})</Text>
                <Text class="font-mono text-[14px] font-semibold tabular-nums text-foreground">
                  {formatStorageBytes(report()!.prCheckoutsBytes)}
                </Text>
              </View>
              <View class="min-w-[125px] flex-1 gap-0.5 rounded-lg corner-squircle border border-border bg-dev-field px-3 py-2">
                <Text class="text-[11px] text-muted-foreground">Repo Mirrors</Text>
                <Text class="font-mono text-[14px] font-semibold tabular-nums text-foreground">
                  {formatStorageBytes(report()!.discoveryReposBytes)}
                </Text>
              </View>
            </View>

            <Separator />

            <View class="gap-2">
              <Text class="text-[12px] font-semibold text-foreground">Bulk Actions</Text>
              <View class="flex-row flex-wrap items-center gap-2">
                <Button
                  accessibilityLabel="Archive clean merged sessions"
                  variant="default"
                  size="sm"
                  disabled={busy() || cleanMergedSessions().length === 0}
                  onPress={() => void runBulkAction("archive_merged_pr_sessions")}
                >
                  <Icon name="archive" size={12} />
                  <Text class="text-xs text-secondary-foreground">
                    Archive merged ({cleanMergedSessions().length})
                  </Text>
                </Button>
                <Button
                  accessibilityLabel="Archive all clean sessions"
                  variant="default"
                  size="sm"
                  disabled={busy() || cleanSessions().length === 0}
                  onPress={() => void runBulkAction("archive_clean_sessions")}
                >
                  <Icon name="archive" size={12} />
                  <Text class="text-xs text-secondary-foreground">
                    Archive all clean ({cleanSessions().length})
                  </Text>
                </Button>
                <Button
                  accessibilityLabel="Clean build caches across idle sessions"
                  variant="outline"
                  size="sm"
                  disabled={busy() || cleanableBuildSessions().length === 0}
                  onPress={() => void runBulkAction("clean_build_artifacts")}
                >
                  <Icon name="trash" size={12} />
                  <Text class="text-xs text-foreground">
                    Clean build caches ({formatStorageBytes(cleanableBuildBytes())})
                  </Text>
                </Button>
                {report()!.prCheckoutCount > 0 && (
                  <Button
                    accessibilityLabel="Prune PR checkouts"
                    variant="outline"
                    size="sm"
                    disabled={busy()}
                    onPress={() => void runBulkAction("prune_pr_checkouts")}
                  >
                    <Icon name="trash" size={12} />
                    <Text class="text-xs text-foreground">
                      Prune PR checkouts ({report()!.prCheckoutCount})
                    </Text>
                  </Button>
                )}
              </View>
            </View>
          </>
        ) : (
          <View class="flex-row items-center gap-2 py-2">
            <Spinner size={14} label="Loading storage report" />
            <Text class="text-xs text-muted-foreground">Calculating workspace storage…</Text>
          </View>
        )}

        {error() ? <Text role="alert" class="text-xs text-destructive">{error()}</Text> : null}
        {message() ? <Text class="text-xs text-success">{message()}</Text> : null}
      </Surface>

      <Surface>
        <View class="gap-0.5">
          <Text class="text-[13px] font-semibold text-foreground">Automatic Retention Policy</Text>
          <Text class="text-[11.5px] leading-[17px] text-muted-foreground">
            Runs on host startup and hourly. Only archives clean sessions with zero uncommitted files, zero local-only commits, no running agents, and no open terminals. Conversations, tasks, and artifacts stay readable.
          </Text>
        </View>

        <View class="gap-3">
          <View class="flex-row items-center justify-between gap-3">
            <View class="min-w-0 flex-1 gap-0.5">
              <Text class="text-[12.5px] font-medium text-foreground">
                Auto-archive clean sessions after PR merges or closes
              </Text>
              <Text class="text-[11px] text-muted-foreground">
                Applies when all linked pull requests are merged or closed.
              </Text>
            </View>
            <Switch
              accessibilityLabel="Auto-archive clean sessions after PR merges or closes"
              checked={autoArchiveMergedPrs()}
              disabled={savingPolicy() || !report()}
              onChange={({ checked }) => patchPolicy({ autoArchiveMergedPrs: checked })}
            />
          </View>

          {autoArchiveMergedPrs() && (
            <View class="flex-row items-center justify-between gap-3 pl-2">
              <Text class="text-[11.5px] text-secondary-foreground">Grace period after merge/close</Text>
              <Select
                accessibilityLabel="Merged PR grace period"
                items={GRACE_HOUR_OPTIONS}
                value={String(mergedPrGraceHours())}
                onChange={({ value }) => {
                  const parsed = Number(value);
                  if (Number.isFinite(parsed)) patchPolicy({ mergedPrGraceHours: parsed });
                }}
                trigger={(
                  <View class="min-h-7 flex-row items-center gap-2 rounded-(--radius) corner-squircle border border-input bg-dev-field px-2.5">
                    <Text class="text-xs text-foreground">
                      {GRACE_HOUR_OPTIONS.find((opt) => opt.value === String(mergedPrGraceHours()))?.title ?? `${mergedPrGraceHours()}h`}
                    </Text>
                    <Icon name="chevron" size={10} />
                  </View>
                )}
              />
            </View>
          )}

          <Separator />

          <View class="flex-row items-center justify-between gap-3">
            <View class="min-w-0 flex-1 gap-0.5">
              <Text class="text-[12.5px] font-medium text-foreground">
                Auto-archive clean idle sessions
              </Text>
              <Text class="text-[11px] text-muted-foreground">
                Archives clean sessions with no activity for the selected duration.
              </Text>
            </View>
            <Switch
              accessibilityLabel="Auto-archive clean idle sessions"
              checked={autoArchiveIdleEnabled()}
              disabled={savingPolicy() || !report()}
              onChange={({ checked }) => patchPolicy({ autoArchiveIdleEnabled: checked })}
            />
          </View>

          {autoArchiveIdleEnabled() && (
            <View class="flex-row items-center justify-between gap-3 pl-2">
              <Text class="text-[11.5px] text-secondary-foreground">Idle threshold</Text>
              <Select
                accessibilityLabel="Idle session threshold"
                items={IDLE_DAY_OPTIONS}
                value={String(idleDays())}
                onChange={({ value }) => {
                  const parsed = Number(value);
                  if (Number.isFinite(parsed)) patchPolicy({ idleDays: parsed });
                }}
                trigger={(
                  <View class="min-h-7 flex-row items-center gap-2 rounded-(--radius) corner-squircle border border-input bg-dev-field px-2.5">
                    <Text class="text-xs text-foreground">
                      {IDLE_DAY_OPTIONS.find((opt) => opt.value === String(idleDays()))?.title ?? `${idleDays()} days`}
                    </Text>
                    <Icon name="chevron" size={10} />
                  </View>
                )}
              />
            </View>
          )}

          <Separator />

          <View class="flex-row items-center justify-between gap-3">
            <View class="min-w-0 flex-1 gap-0.5">
              <Text class="text-[12.5px] font-medium text-foreground">
                Prune stale unwatched PR checkouts
              </Text>
              <Text class="text-[11px] text-muted-foreground">
                Removes read-only PR review checkouts that have been idle; re-materialized on demand.
              </Text>
            </View>
            <Switch
              accessibilityLabel="Prune stale unwatched PR checkouts"
              checked={pruneStalePrCheckouts()}
              disabled={savingPolicy() || !report()}
              onChange={({ checked }) => patchPolicy({ pruneStalePrCheckoutsEnabled: checked })}
            />
          </View>

          {pruneStalePrCheckouts() && (
            <View class="flex-row items-center justify-between gap-3 pl-2">
              <Text class="text-[11.5px] text-secondary-foreground">PR checkout idle threshold</Text>
              <Select
                accessibilityLabel="PR checkout idle threshold"
                items={IDLE_DAY_OPTIONS}
                value={String(prCheckoutIdleDays())}
                onChange={({ value }) => {
                  const parsed = Number(value);
                  if (Number.isFinite(parsed)) patchPolicy({ prCheckoutIdleDays: parsed });
                }}
                trigger={(
                  <View class="min-h-7 flex-row items-center gap-2 rounded-(--radius) corner-squircle border border-input bg-dev-field px-2.5">
                    <Text class="text-xs text-foreground">
                      {IDLE_DAY_OPTIONS.find((opt) => opt.value === String(prCheckoutIdleDays()))?.title ?? `${prCheckoutIdleDays()} days`}
                    </Text>
                    <Icon name="chevron" size={10} />
                  </View>
                )}
              />
            </View>
          )}
        </View>

        <View class="flex-row flex-wrap items-center justify-end gap-2 pt-1">
          <Button
            accessibilityLabel="Run retention sweep now"
            variant="default"
            size="sm"
            disabled={busy() || savingPolicy() || !report()}
            onPress={() => void runBulkAction("run_retention_sweep")}
          >
            <Text class="text-xs text-secondary-foreground">Run Sweep Now</Text>
          </Button>
          {policyDirty() && (
            <Button accessibilityLabel="Discard cleanup policy" size="sm" disabled={savingPolicy()} onPress={() => policyDraft.set(null)}>
              <Text class="text-xs text-foreground">Discard</Text>
            </Button>
          )}
          <Button
            accessibilityLabel="Save cleanup policy"
            variant="primary"
            size="sm"
            disabled={savingPolicy() || !report() || !policyDirty()}
            onPress={() => void savePolicy()}
          >
            <Text class="text-xs font-semibold text-primary-foreground">
              {savingPolicy() ? "Saving…" : "Save Policy"}
            </Text>
          </Button>
        </View>
      </Surface>

      <Surface>
        <View class="flex-row items-center justify-between gap-2">
          <Text class="text-[13px] font-semibold text-foreground">
            Active Sessions ({sessions().length})
          </Text>
          {report() && report()!.orphanedSessionDirCount > 0 && (
            <Badge
              label={`${report()!.orphanedSessionDirCount} orphaned dir${report()!.orphanedSessionDirCount === 1 ? "" : "s"}`}
              tone="warning"
            />
          )}
        </View>

        {sessions().length === 0 ? (
          <Text class="text-xs text-muted-foreground">
            {loading() ? "Scanning sessions…" : "No active sessions in this workspace."}
          </Text>
        ) : (
          <View class="gap-2">
            {sessions().map(renderSessionRow)}
          </View>
        )}
      </Surface>
    </View>
  );
}
