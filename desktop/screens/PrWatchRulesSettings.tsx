import { token, View, batch, cleanup, computed, effect, signal } from "nsh";
import { Text, Input } from "./fontScale";
import { Button, Select } from "../ui";
import { ContentHost, type DiscoveredPullRequestDto, type PrWatchRuleDto, type WorkspaceDto } from "devcroft/native";
import { Icon, IconButton, Spinner, toolbarButtonClass, workspaceSurfaceClass } from "./workspaceUI";
import type { WatchRuleKind, WorkspaceSettingsDraft } from "./workspaceSettingsDrafts";

function ruleMatchesDiscovered(
  rule: PrWatchRuleDto,
  pr: DiscoveredPullRequestDto,
  viewerLogin: string,
): boolean {
  if (!rule.enabled) return false;
  if (rule.workspaceRepoId && rule.workspaceRepoId !== pr.workspaceRepoId) return false;
  if (pr.isDraft && !rule.includeDrafts) return false;
  switch (rule.ruleKind) {
    case "authored_by_me":
      return !!viewerLogin && pr.author.toLowerCase() === viewerLogin.toLowerCase();
    case "review_requested":
      return pr.reviewRequested;
    case "all_in_repo":
      return true;
    case "author": {
      const target = rule.matchValue.trim().replace(/^@/, "").toLowerCase();
      return !!target && pr.author.toLowerCase() === target;
    }
    case "label": {
      const target = rule.matchValue.trim().toLowerCase();
      return !!target && pr.labels.some((label) => label.toLowerCase() === target);
    }
    default:
      return false;
  }
}

export function PrWatchRulesSettings(props: {
  workspace: WorkspaceDto;
  draft: WorkspaceSettingsDraft;
  onAddPullRequest?: () => void;
}) {
  const rules = signal<PrWatchRuleDto[]>([]);
  const discovered = signal<DiscoveredPullRequestDto[]>([]);
  const viewerLogin = signal("");
  const rulesLoaded = signal(false);
  const discoveryLoaded = signal(false);
  const discovering = signal(false);
  const busy = signal(false);
  const syncing = signal(false);
  const error = signal("");
  const message = signal("");

  const { kind: newRuleKind, repoId: newRepoId, match: newMatchValue,
    autoWatch: newAutoWatch, includeDrafts: newIncludeDrafts } = props.draft.rule;
  const discardRule = () => batch(() => {
    newRuleKind.set("authored_by_me");
    newRepoId.set("");
    newMatchValue.set("");
    newAutoWatch.set(true);
    newIncludeDrafts.set(false);
  });

  const workspaceId = computed(() => props.workspace.summary.workspaceId);
  const activeRepos = computed(() => props.workspace.repos.filter((repo) => repo.removedAtMs === 0));
  const repoNameById = computed(() => new Map(activeRepos().map((repo) => [repo.workspaceRepoId, repo.repoName])));

  let disposed = false;
  let loadedWorkspaceId = "";
  let discoveryGen = 0;
  cleanup(() => {
    disposed = true;
  });

  const loadRules = async (wsId: string) => {
    try {
      const loadedRules = await ContentHost.listPrWatchRules(wsId);
      if (disposed || workspaceId() !== wsId) return;
      rules.set(loadedRules);
      rulesLoaded.set(true);
    } catch (err) {
      if (!disposed && workspaceId() === wsId) {
        error.set(err instanceof Error ? err.message : String(err));
        rulesLoaded.set(true);
      }
    }
  };

  const refreshDiscovery = async (wsId: string) => {
    const gen = ++discoveryGen;
    discovering.set(true);
    error.set("");
    try {
      const discovery = await ContentHost.discoverOpenPullRequests({ workspaceId: wsId, workspaceRepoId: "" }).catch(() => null);
      if (disposed || workspaceId() !== wsId || gen !== discoveryGen) return;
      if (!discovery) error.set("Could not load pull requests from GitHub.");
      else {
        discovered.set(discovery.pullRequests);
        viewerLogin.set(discovery.viewerLogin);
        discoveryLoaded.set(true);
      }
    } finally {
      if (!disposed && gen === discoveryGen) {
        discovering.set(false);
      }
    }
  };

  effect(() => {
    const wsId = workspaceId();
    if (!wsId || wsId === loadedWorkspaceId) return;
    loadedWorkspaceId = wsId;
    rules.set([]);
    discovered.set([]);
    viewerLogin.set("");
    rulesLoaded.set(false);
    discoveryLoaded.set(false);
    error.set("");
    message.set("");
    void loadRules(wsId);
    ++discoveryGen;
    discovering.set(false);
  });

  const readyToSyncKeys = computed(() => {
    const enabled = rules().filter((r) => r.enabled);
    const login = viewerLogin();
    const keys = new Set<string>();
    for (const pr of discovered()) {
      if (pr.alreadyTracked) continue;
      if (enabled.some((rule) => ruleMatchesDiscovered(rule, pr, login))) {
        keys.add(`${pr.workspaceRepoId}#${pr.prNumber}`);
      }
    }
    return keys;
  });

  const statsForRule = (rule: PrWatchRuleDto) => {
    const login = viewerLogin();
    let tracked = 0;
    let readyToSync = 0;
    for (const pr of discovered()) {
      if (!ruleMatchesDiscovered(rule, pr, login)) continue;
      if (pr.alreadyTracked) tracked += 1;
      else readyToSync += 1;
    }
    return { tracked, readyToSync };
  };

  const ruleKindItems = computed(() => {
    const login = viewerLogin();
    return [
      { value: "authored_by_me", title: login ? `PRs created by me (@${login})` : "PRs created by me" },
      { value: "review_requested", title: "PRs requesting my review" },
      { value: "all_in_repo", title: "All PRs on a repository" },
      { value: "author", title: "PRs created by specific author" },
      { value: "label", title: "PRs with label" },
    ];
  });

  const repoScopeItems = computed(() => [
    { value: "", title: `All workspace repositories (${activeRepos().length})` },
    ...activeRepos().map((repo) => ({ value: repo.workspaceRepoId, title: repo.repoName })),
  ]);

  const describeRulePrimary = (rule: PrWatchRuleDto) => {
    const login = viewerLogin();
    switch (rule.ruleKind) {
      case "authored_by_me":
        return login ? `PRs created by me (@${login})` : "PRs created by me";
      case "review_requested":
        return "PRs requesting my review";
      case "all_in_repo":
        return "All pull requests";
      case "author":
        return `PRs created by @${rule.matchValue}`;
      case "label":
        return `PRs with label "${rule.matchValue}"`;
      default:
        return rule.ruleKind;
    }
  };

  const describeRuleScope = (rule: PrWatchRuleDto) => {
    if (!rule.workspaceRepoId) return "all workspace repositories";
    return repoNameById().get(rule.workspaceRepoId) ?? rule.workspaceRepoId;
  };

  const addRule = async (spec: {
    ruleKind: WatchRuleKind;
    workspaceRepoId: string;
    matchValue: string;
    autoWatch: boolean;
    includeDrafts: boolean;
  }, preset = false) => {
    if (busy()) return;
    busy.set(true);
    error.set("");
    message.set("");
    try {
      const created = await ContentHost.upsertPrWatchRule({
        workspaceId: workspaceId(),
        ruleId: "",
        ruleKind: spec.ruleKind,
        workspaceRepoId: spec.workspaceRepoId,
        matchValue: spec.matchValue,
        autoWatch: spec.autoWatch,
        includeDrafts: spec.includeDrafts,
        enabled: true,
      }
      );
      if (!preset && newRuleKind() === spec.ruleKind && newRepoId() === spec.workspaceRepoId
        && newMatchValue().trim() === spec.matchValue && newAutoWatch() === spec.autoWatch
        && newIncludeDrafts() === spec.includeDrafts) discardRule();
      if (disposed) return;
      rules.update((list) => [...list, created]);
    } catch (err) {
      if (!disposed) error.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (!disposed) busy.set(false);
    }
  };

  const updateRule = async (rule: PrWatchRuleDto, patch: Partial<Pick<PrWatchRuleDto, "enabled" | "autoWatch" | "includeDrafts">>) => {
    if (busy()) return;
    busy.set(true);
    error.set("");
    message.set("");
    try {
      const updated = await ContentHost.upsertPrWatchRule({
        workspaceId: workspaceId(),
        ruleId: rule.ruleId,
        ruleKind: rule.ruleKind,
        workspaceRepoId: rule.workspaceRepoId,
        matchValue: rule.matchValue,
        autoWatch: patch.autoWatch ?? rule.autoWatch,
        includeDrafts: patch.includeDrafts ?? rule.includeDrafts,
        enabled: patch.enabled ?? rule.enabled,
      }
      );
      if (disposed) return;
      rules.update((list) => list.map((item) => (item.ruleId === updated.ruleId ? updated : item)));
    } catch (err) {
      if (!disposed) error.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (!disposed) busy.set(false);
    }
  };

  const deleteRule = async (ruleId: string) => {
    if (busy()) return;
    busy.set(true);
    error.set("");
    message.set("");
    try {
      await ContentHost.deletePrWatchRule({
        workspaceId: workspaceId(),
        ruleId,
      });
      if (disposed) return;
      rules.update((list) => list.filter((item) => item.ruleId !== ruleId));
    } catch (err) {
      if (!disposed) error.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (!disposed) busy.set(false);
    }
  };

  const syncRules = async () => {
    if (syncing()) return;
    syncing.set(true);
    error.set("");
    message.set("");
    try {
      const result = await ContentHost.syncPrWatchRules({ workspaceId: workspaceId() });
      if (disposed) return;
      message.set(
        result.addedCount > 0
          ? `Added ${result.addedCount} matching ${result.addedCount === 1 ? "PR" : "PRs"}${result.watchedCount > 0 ? ` (${result.watchedCount} watched)` : ""}.`
          : "All matching open PRs are already tracked.",
      );
      if (discoveryLoaded()) void refreshDiscovery(workspaceId());
    } catch (err) {
      if (!disposed) error.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (!disposed) syncing.set(false);
    }
  };

  const applyPreset = async (preset: {
    ruleKind: WatchRuleKind;
    workspaceRepoId: string;
    includeDrafts: boolean;
  }) => {
    const existing = rules().find(
      (r) => r.ruleKind === preset.ruleKind && r.workspaceRepoId === preset.workspaceRepoId && !r.matchValue,
    );
    if (existing) {
      if (!existing.enabled) {
        await updateRule(existing, { enabled: true });
      }
      return;
    }
    await addRule({
      ruleKind: preset.ruleKind,
      workspaceRepoId: preset.workspaceRepoId,
      matchValue: "",
      autoWatch: true,
      includeDrafts: preset.includeDrafts,
    }, true);
  };

  const hasPreset = (ruleKind: WatchRuleKind, workspaceRepoId: string) =>
    rules().some((r) => r.enabled && r.ruleKind === ruleKind && r.workspaceRepoId === workspaceRepoId && !r.matchValue);

  const needsMatchValue = computed(() => newRuleKind() === "author" || newRuleKind() === "label");
  const missingRepo = () => !!newRepoId() && !repoNameById().has(newRepoId());
  const canAddRule = computed(() => !busy() && !missingRepo() && (!needsMatchValue() || newMatchValue().trim().length > 0));

  const firstRepo = computed(() => activeRepos()[0]);

  return (
    <View class="gap-4">
      {/* Header */}
      <View class="flex-row items-start justify-between gap-3">
        <View class="min-w-0 flex-1 gap-1">
          <Text class="text-[15px] font-semibold text-foreground">PR Watch Rules</Text>
          <Text class="text-[12px] text-dev-caption">
            Automatically discover and add matching pull requests into {props.workspace.summary.name}&apos;s PR list if they aren&apos;t tracked yet.
          </Text>
        </View>
        <View class="flex-row items-center gap-2">
          {props.onAddPullRequest && (
            <Button embedded
              accessibilityLabel="Add PR"
              onPress={props.onAddPullRequest}
              class="h-8 shrink-0 flex-row items-center justify-center gap-1.5 rounded-lg border border-dev-field-outline bg-dev-card px-3 hover:bg-dev-hover"
            >
              <Icon name="plus" size={12} color={token("dev-body")} />
              <Text class="text-[12px] font-medium text-dev-foreground">Add PR</Text>
            </Button>
          )}
          <Button embedded
            accessibilityLabel="Sync PR watch rules"
            disabled={syncing()}
            onPress={() => void syncRules()}
            class="h-8 shrink-0 flex-row items-center justify-center gap-1.5 rounded-lg bg-dev-foreground px-3.5 hover:bg-dev-action-hover disabled:opacity-45"
          >
            {syncing()
              ? <Spinner size={12} color={token("primary-foreground")} label="Syncing rules" />
              : <Icon name="refresh" size={12} color={token("primary-foreground")} />}
            <Text class="text-[12px] font-semibold text-dev-on-primary">
              {syncing()
                ? "Syncing…"
                : readyToSyncKeys().size > 0
                  ? `Sync rules (${readyToSyncKeys().size} new)`
                  : "Sync rules"}
            </Text>
          </Button>
        </View>
      </View>

      {/* Quick Presets */}
      <View class="gap-2">
        <Text class="text-[10.5px] font-semibold uppercase tracking-wide text-dev-subtle">Quick Presets</Text>
        <View class="flex-row gap-2.5">
          <Button embedded
            accessibilityLabel="Preset: My PRs across all repos"
            disabled={busy()}
            onPress={() => void applyPreset({ ruleKind: "authored_by_me", workspaceRepoId: "", includeDrafts: true })}
            class="min-w-0 flex-1 gap-1 rounded-xl border border-dev-outline bg-dev-panel p-3 hover:border-dev-outline hover:bg-dev-hover"
          >
            <View class="flex-row items-center justify-between gap-2">
              <Text class="line-clamp-1 text-[12px] font-semibold text-dev-foreground">My PRs across all repos</Text>
              <Icon
                name={hasPreset("authored_by_me", "") ? "check" : "plus"}
                size={12}
                color={hasPreset("authored_by_me", "") ? token("dev-positive") : token("dev-muted")}
              />
            </View>
            <Text class="line-clamp-1 text-[11px] text-dev-subtle">
              {viewerLogin() ? `Authored by @${viewerLogin()} in any workspace repo` : "Authored by you in any workspace repo"}
            </Text>
          </Button>

          <Button embedded
            accessibilityLabel="Preset: Review requested from me"
            disabled={busy()}
            onPress={() => void applyPreset({ ruleKind: "review_requested", workspaceRepoId: "", includeDrafts: false })}
            class="min-w-0 flex-1 gap-1 rounded-xl border border-dev-outline bg-dev-panel p-3 hover:border-dev-outline hover:bg-dev-hover"
          >
            <View class="flex-row items-center justify-between gap-2">
              <Text class="line-clamp-1 text-[12px] font-semibold text-dev-foreground">Review requested from me</Text>
              <Icon
                name={hasPreset("review_requested", "") ? "check" : "plus"}
                size={12}
                color={hasPreset("review_requested", "") ? token("dev-positive") : token("dev-muted")}
              />
            </View>
            <Text class="line-clamp-1 text-[11px] text-dev-subtle">
              Open PRs awaiting your review across all repos
            </Text>
          </Button>

          {firstRepo() && (
            <Button embedded
              accessibilityLabel={`Preset: All PRs on ${firstRepo()!.repoName}`}
              disabled={busy()}
              onPress={() => void applyPreset({
                ruleKind: "all_in_repo",
                workspaceRepoId: firstRepo()!.workspaceRepoId,
                includeDrafts: false,
              })}
              class="min-w-0 flex-1 gap-1 rounded-xl border border-dev-outline bg-dev-panel p-3 hover:border-dev-outline hover:bg-dev-hover"
            >
              <View class="flex-row items-center justify-between gap-2">
                <Text class="line-clamp-1 text-[12px] font-semibold text-dev-foreground">
                  All PRs on {firstRepo()!.repoName}
                </Text>
                <Icon
                  name={hasPreset("all_in_repo", firstRepo()!.workspaceRepoId) ? "check" : "plus"}
                  size={12}
                  color={hasPreset("all_in_repo", firstRepo()!.workspaceRepoId) ? token("dev-positive") : token("dev-muted")}
                />
              </View>
              <Text class="line-clamp-1 text-[11px] text-dev-subtle">
                Track every open PR opened against {firstRepo()!.repoName}
              </Text>
            </Button>
          )}
        </View>
      </View>

      {/* Configured Rules + Add Watch Rule */}
      <View class="overflow-hidden rounded-xl border border-dev-outline bg-dev-panel">
        <View class="flex-row items-center justify-between border-b border-dev-outline px-4 py-3">
          <Text class="text-[12.5px] font-semibold text-dev-foreground">
            Configured Rules ({rules().length})
          </Text>
          <View class="flex-row items-center gap-1.5">
            <Button embedded class={toolbarButtonClass} accessibilityLabel="Discover open pull requests" disabled={discovering() || syncing()}
              onPress={() => void refreshDiscovery(workspaceId())}>
              <Text class="text-xs text-dev-body">{discoveryLoaded() ? "Refresh previews" : "Discover open PRs"}</Text>
            </Button>
            {discovering() && <Spinner size={10} color={token("dev-link")} label="Checking GitHub" />}
            <Text class="font-mono text-[11px] text-dev-subtle">
              {viewerLogin()
                ? `GitHub identity · @${viewerLogin()}`
                : discovering()
                  ? "GitHub identity · checking…"
                  : discoveryLoaded() ? "GitHub identity unavailable" : "Previews not loaded"}
            </Text>
          </View>
        </View>

        {!rulesLoaded() ? (
          <View class="flex-row items-center justify-center gap-2 py-8">
            <Spinner size={12} color={token("dev-link")} label="Loading watch rules" />
            <Text class="text-[12px] text-dev-caption">Loading watch rules…</Text>
          </View>
        ) : rules().length === 0 ? (
          <View class="px-4 py-6">
            <Text class="text-[12px] text-dev-subtle">
              No watch rules configured yet. Pick a quick preset above or add a custom rule below.
            </Text>
          </View>
        ) : (
          <View>
            {rules().map((rule, idx) => {
              const stats = discoveryLoaded() ? statsForRule(rule) : null;
              return (
                <View
                  class={`flex-row items-center gap-3 px-4 py-3 ${idx > 0 ? "border-t border-dev-hover" : ""}`}
                >
                  {/* Toggle switch */}
                  <Button embedded
                    accessibilityLabel={`${rule.enabled ? "Disable" : "Enable"} rule ${describeRulePrimary(rule)}`}
                    disabled={busy()}
                    onPress={() => void updateRule(rule, { enabled: !rule.enabled })}
                    class={`h-[18px] w-[32px] shrink-0 justify-center rounded-full px-0.5 ${
                      rule.enabled ? "items-end bg-success" : "items-start bg-dev-field-outline"
                    }`}
                  >
                    <View class="h-3.5 w-3.5 rounded-full bg-dev-inverse" />
                  </Button>

                  <View class="min-w-0 flex-1 gap-1">
                    <View class="flex-row flex-wrap items-center gap-1.5">
                      <Text class={`text-[12.5px] font-medium ${rule.enabled ? "text-dev-foreground" : "text-dev-subtle"}`}>
                        {describeRulePrimary(rule)}
                      </Text>
                      <Text class="text-[12px] text-dev-placeholder">in</Text>
                      <Text class={`font-mono text-[12px] ${rule.enabled ? "text-dev-link" : "text-dev-caption"}`}>
                        {describeRuleScope(rule)}
                      </Text>
                    </View>
                    <View class="flex-row flex-wrap items-center gap-3">
                      <Button embedded
                        accessibilityLabel={`Toggle auto-watch for ${describeRulePrimary(rule)}`}
                        disabled={busy()}
                        onPress={() => void updateRule(rule, { autoWatch: !rule.autoWatch })}
                        class="flex-row items-center gap-1"
                      >
                        <Icon name="eye" size={11} color={rule.autoWatch && rule.enabled ? token("dev-link") : token("dev-caption")} />
                        <Text class={`text-[11px] ${rule.autoWatch && rule.enabled ? "text-dev-link" : "text-dev-caption"}`}>
                          {rule.autoWatch ? "Auto-watch on" : "Auto-watch off"}
                        </Text>
                      </Button>
                      <Button embedded
                        accessibilityLabel={`Toggle include drafts for ${describeRulePrimary(rule)}`}
                        disabled={busy()}
                        onPress={() => void updateRule(rule, { includeDrafts: !rule.includeDrafts })}
                      >
                        <Text class="text-[11px] text-dev-subtle">
                          {rule.includeDrafts ? "Includes drafts" : "Ready PRs only"}
                        </Text>
                      </Button>
                      {stats && rule.enabled && (
                        <View class="flex-row items-center gap-1.5">
                          <Text class="font-mono text-[11px] text-dev-caption">{stats.tracked} tracked</Text>
                          {stats.readyToSync > 0 && (
                            <Text class="font-mono text-[11px] font-medium text-dev-positive">
                              +{stats.readyToSync} ready to sync
                            </Text>
                          )}
                        </View>
                      )}
                    </View>
                  </View>

                  <IconButton
                    label={`Delete rule ${describeRulePrimary(rule)}`}
                    icon="trash"
                    iconSize={12}
                    class="h-7 w-7"
                    disabled={busy()}
                    onPress={() => void deleteRule(rule.ruleId)}
                  />
                </View>
              );
            })}
          </View>
        )}

        {/* Add Watch Rule form */}
        <View class="gap-3 border-t border-dev-outline bg-dev-canvas p-4">
          <Text class="text-[11.5px] font-medium text-dev-secondary">Add Watch Rule</Text>

          <View class="flex-row items-center gap-2.5">
            <View class="min-w-0 flex-1">
              <Select
                accessibilityLabel="Watch rule type"
                items={ruleKindItems()}
                value={newRuleKind()}
                onChange={({ value }) => {
                  if (value != null) newRuleKind.set(value as WatchRuleKind);
                }}
                cover={false}
                offset={4}
                popupClass={`${workspaceSurfaceClass} min-w-[260px] rounded-xl p-1.5 shadow-xl`}
                itemClass="rounded-lg px-2.5 py-1.5 text-[12px] text-dev-foreground hover:bg-dev-hover"
                trigger={(
                  <View class="h-9 flex-row items-center justify-between gap-2 rounded-lg border border-dev-outline bg-dev-panel px-3">
                    <Text class="min-w-0 flex-1 line-clamp-1 text-[12px] text-dev-foreground">
                      {ruleKindItems().find((item) => item.value === newRuleKind())?.title ?? newRuleKind()}
                    </Text>
                    <Icon name="chevron" size={11} color={token("dev-caption")} />
                  </View>
                )}
              />
            </View>

            <View class="min-w-0 flex-1">
              <Select
                accessibilityLabel="Watch rule repository scope"
                items={repoScopeItems()}
                value={newRepoId()}
                onChange={({ value }) => { if (value != null) newRepoId.set(value); }}
                cover={false}
                offset={4}
                popupClass={`${workspaceSurfaceClass} min-w-[240px] rounded-xl p-1.5 shadow-xl`}
                itemClass="rounded-lg px-2.5 py-1.5 text-[12px] text-dev-foreground hover:bg-dev-hover"
                trigger={(
                  <View class="h-9 flex-row items-center justify-between gap-2 rounded-lg border border-dev-outline bg-dev-panel px-3">
                    <Text class="min-w-0 flex-1 line-clamp-1 text-[12px] text-dev-foreground">
                      {repoScopeItems().find((item) => item.value === newRepoId())?.title ?? "Repository removed · choose a scope"}
                    </Text>
                    <Icon name="chevron" size={11} color={token("dev-caption")} />
                  </View>
                )}
              />
            </View>
          </View>

          {needsMatchValue() && (
            <Input
              accessibilityLabel={newRuleKind() === "author" ? "Author GitHub username" : "GitHub label name"}
              autoCorrect={false}
              autoCapitalize="none"
              placeholder={newRuleKind() === "author" ? "GitHub username (e.g. sarah-m)" : "Label name (e.g. needs-review)"}
              value={newMatchValue()}
              onChange={({ value }) => newMatchValue.set(value)}
              class="h-9 rounded-lg border border-dev-outline bg-dev-field px-3 font-mono text-[12px] text-dev-foreground placeholder:text-dev-placeholder focus:border-dev-focus"
            />
          )}

          <View class="flex-row flex-wrap items-center justify-between gap-3">
            <View class="flex-row flex-wrap items-center gap-4">
              <Button embedded
                accessibilityLabel="Auto-watch matched PRs"
                onPress={() => newAutoWatch.update((v) => !v)}
                class="flex-row items-center gap-2"
              >
                <View
                  class={`h-4 w-4 items-center justify-center rounded border ${
                    newAutoWatch()
                      ? "border-primary bg-primary"
                      : "border-dev-outline bg-dev-field"
                  }`}
                >
                  {newAutoWatch() && <Icon name="check" size={10} color={token("primary-foreground")} />}
                </View>
                <Text class="text-[12px] text-dev-secondary">Auto-watch matched PRs</Text>
              </Button>

              <Button embedded
                accessibilityLabel="Include Draft PRs"
                onPress={() => newIncludeDrafts.update((v) => !v)}
                class="flex-row items-center gap-2"
              >
                <View
                  class={`h-4 w-4 items-center justify-center rounded border ${
                    newIncludeDrafts()
                      ? "border-primary bg-primary"
                      : "border-dev-outline bg-dev-field"
                  }`}
                >
                  {newIncludeDrafts() && <Icon name="check" size={10} color={token("primary-foreground")} />}
                </View>
                <Text class="text-[12px] text-dev-secondary">Include Draft PRs</Text>
              </Button>
            </View>

            {props.draft.ruleDirty() && (
              <Button accessibilityLabel="Discard watch rule" size="sm" onPress={discardRule}>
                <Text class="text-xs text-foreground">Discard</Text>
              </Button>
            )}
            <Button embedded
              accessibilityLabel="Add Watch Rule"
              disabled={!canAddRule()}
              onPress={() => void addRule({
                ruleKind: newRuleKind(),
                workspaceRepoId: newRepoId(),
                matchValue: newMatchValue().trim(),
                autoWatch: newAutoWatch(),
                includeDrafts: newIncludeDrafts(),
              })}
              class="h-8 shrink-0 flex-row items-center justify-center gap-1.5 rounded-lg border border-dev-outline bg-dev-card px-3 hover:bg-dev-hover disabled:opacity-45"
            >
              <Icon name="plus" size={12} color={token("dev-body")} />
              <Text class="text-[12px] font-medium text-dev-foreground">Add Rule</Text>
            </Button>
          </View>
        </View>
      </View>

      {error() ? <Text role="alert" class="text-[12px] text-dev-error">{error()}</Text> : null}
      {message() ? <Text class="text-[12px] text-dev-positive">{message()}</Text> : null}
    </View>
  );
}
