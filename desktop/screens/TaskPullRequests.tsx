import { Text, View, cleanup, computed, effect, openUrl, signal, untracked } from "nsh";
import { Button, Collapsible, Input, Select } from "nsh/base";
import { ContentHost, type TaskDto, type TaskPullRequestSummaryDto, type WorkspaceRepoDto } from "devcroft-next/native";
import { nextCommandId, shortSha } from "./hostUtils";
import { Icon } from "./workspaceUI";

const actionClass = "min-h-6 rounded-md border border-[#303039] px-1.5 py-0.5 hover:bg-[#24242c] focus-visible:border-[#729ce3]";
const actionText = "text-[11px] text-[#d0d0dc]";
const detailText = "text-[11px] text-[#9b9baa]";
const checkLabels = { pending: "Pending", passed: "Passed", failed: "Failed" };
const checkColors = { pending: "#f2c66d", passed: "#7ddbb0", failed: "#f09a9e" };

type CheckStatus = keyof typeof checkLabels;
type Check = { name: string; status: CheckStatus };

function readChecks(json: string): Check[] {
  try {
    const entries: unknown = JSON.parse(json);
    if (!Array.isArray(entries)) return [];
    return entries.filter((entry): entry is Check =>
      typeof entry?.name === "string" && (entry.status === "pending" || entry.status === "passed" || entry.status === "failed"),
    );
  } catch {
    return [];
  }
}

function PullRequestCard(props: {
  pr: TaskPullRequestSummaryDto;
  repoName: string;
  busy: boolean;
  onUnlink: () => void;
  onError: (message: string) => void;
}) {
  const details = signal(false);
  const checks = computed(() => readChecks(props.pr.checksJson));
  const rollup = computed(() =>
    checks().some((check) => check.status === "failed") ? "failed"
      : checks().some((check) => check.status === "pending") ? "pending"
        : checks().length ? "passed" : undefined,
  );
  const label = () => rollup() ? `CI ${rollup()}` : "No CI checks";
  const openOnGitHub = () => {
    void openUrl(props.pr.url).catch(() => props.onError("Could not open the pull request in your browser."));
  };

  return (
    <View class="gap-1.5 rounded-xl border border-[#25252b] bg-[#111114] px-2.5 py-2">
      <View class="flex-row items-center gap-1.5">
        <Icon name="branch" size={12} color="#6cd09d" />
        <Text class="min-w-0 flex-1 line-clamp-2 text-[12px] font-medium text-[#ececf0]">
          #{props.pr.prNumber} {props.pr.title}
        </Text>
      </View>
      <Text class={detailText}>{props.repoName} · {props.pr.state} · {shortSha(props.pr.headOid)}</Text>
      <Text class="text-[11px]" style={{ color: rollup() ? checkColors[rollup()!] : "#9b9baa" }}>{label()}</Text>
      {!!props.pr.refreshError && (
        <Text role="alert" class="text-[11px] text-[#f2c66d]">Stale · {props.pr.refreshError}</Text>
      )}
      <View class="flex-row flex-wrap gap-1">
        {!!props.pr.url && (
          <Button class={actionClass} accessibilityLabel="Open on GitHub" onPress={openOnGitHub}>
            <Text class={actionText}>Open on GitHub</Text>
          </Button>
        )}
        {!!checks().length && (
          <Button
            class={actionClass}
            accessibilityLabel="CI check details"
            accessibilityHint={details() ? "Hide check results" : "Show check results"}
            onPress={() => details.update((open) => !open)}
          >
            <Text class={actionText}>{details() ? "Hide checks" : "Checks"}</Text>
          </Button>
        )}
        <Button
          class={actionClass}
          accessibilityLabel={`Unlink PR #${props.pr.prNumber}`}
          disabled={props.busy}
          onPress={props.onUnlink}
        >
          <Text class={actionText}>Unlink</Text>
        </Button>
      </View>
      {details() && !!checks().length && (
        <View class="gap-1 border-t border-[#25252b] pt-1.5">
          {checks().map((check) => (
            <View class="flex-row items-center justify-between gap-1.5">
              <Text class={`min-w-0 flex-1 ${detailText}`}>{check.name}</Text>
              <Text class="shrink-0 text-[10px]" style={{ color: checkColors[check.status] }}>{checkLabels[check.status]}</Text>
            </View>
          ))}
        </View>
      )}
    </View>
  );
}

export function TaskPullRequests(props: {
  workspaceId: string;
  task: TaskDto;
  activeRepos: readonly WorkspaceRepoDto[];
  open: boolean;
  onToggle: () => void;
  onProjectionChanged: (taskId: string) => Promise<void>;
}) {
  const adding = signal(false);
  const busy = signal<"link" | "unlink" | "refresh" | "">("");
  const error = signal("");
  const input = signal("");
  const chosenRepo = signal("");
  const taskId = computed(() => props.task.summary.taskId);
  const scope = computed(() => `${props.workspaceId}/${taskId()}`);
  const hasLinks = computed(() => props.task.pullRequests.length > 0);
  const repos = computed(() => props.task.repos.filter((repo) =>
    props.activeRepos.some((active) => active.workspaceRepoId === repo.workspaceRepoId),
  ));
  const selectedRepo = () =>
    repos().find((repo) => repo.workspaceRepoId === chosenRepo()) ?? repos()[0];
  const canLink = () => props.task.summary.cleanupPhase === "active" && !!repos().length;
  const canSubmit = () => canLink() && !!input().trim() && !busy();

  let currentScope = "";
  let initiallyRefreshed = false;
  let generation = 0;
  cleanup(() => { generation++; });

  effect(() => {
    const key = scope();
    const open = props.open;
    const linked = hasLinks();
    untracked(() => {
      if (currentScope !== key) {
        currentScope = key;
        initiallyRefreshed = false;
        generation++;
        busy.set("");
        error.set("");
        adding.set(false);
        input.set("");
        chosenRepo.set("");
      }
      if (open && linked && !initiallyRefreshed) {
        initiallyRefreshed = true;
        void refresh();
      }
    });
  });

  async function run(action: "link" | "unlink" | "refresh", request: () => Promise<void>) {
    if (busy()) return;
    const started = generation;
    const id = taskId();
    busy.set(action);
    error.set("");
    try {
      await request();
      if (started !== generation) return;
      if (action === "link") {
        initiallyRefreshed = true;
        adding.set(false);
        input.set("");
      }
      await props.onProjectionChanged(id);
    } catch (failure) {
      if (started === generation) error.set(failure instanceof Error ? failure.message : String(failure));
    } finally {
      if (started === generation) busy.set("");
    }
  }

  function refresh() {
    return run("refresh", () =>
      ContentHost.syncTaskPullRequests(nextCommandId("refresh-prs"), props.workspaceId, taskId()),
    );
  }

  function link() {
    const repo = selectedRepo();
    if (!repo || !canSubmit()) return;
    void run("link", () => ContentHost.linkTaskPullRequest(
      nextCommandId("link-pr"), props.workspaceId, taskId(), repo.workspaceRepoId, input().trim(),
    ));
  }

  function unlink(pr: TaskPullRequestSummaryDto) {
    void run("unlink", () => ContentHost.unlinkTaskPullRequest(
      nextCommandId("unlink-pr"), props.workspaceId, taskId(), pr.pullRequestId,
    ));
  }

  return (
    <Collapsible
      open={props.open}
      class="border-b border-[#29292f] px-2 py-1"
      content={
        <View class="gap-1.5 pb-1.5">
          <View class="flex-row gap-1">
            {canLink() && !adding() && (
              <Button class={actionClass} disabled={!!busy()} onPress={() => { error.set(""); adding.set(true); }}>
                <Text class={actionText}>Link PR</Text>
              </Button>
            )}
            {hasLinks() && (
              <Button class={actionClass} accessibilityLabel="Refresh PR checks" disabled={!!busy()} onPress={refresh}>
                <Text class={actionText}>{busy() === "refresh" ? "Refreshing…" : "Refresh checks"}</Text>
              </Button>
            )}
          </View>
          {canLink() && adding() && (
            <View class="gap-1.5 rounded-lg border border-[#303039] px-2 py-2">
              {repos().length > 1 ? (
                <Select
                  accessibilityLabel="PR repository"
                  items={repos().map((repo) => ({ value: repo.workspaceRepoId, title: repo.repoName }))}
                  value={selectedRepo()?.workspaceRepoId ?? ""}
                  onChange={({ value }) => { if (value) chosenRepo.set(value); }}
                  cover={false}
                  offset={4}
                  popupClass="min-w-[120px] rounded-lg border border-[#303039] bg-[#151518] p-1"
                  itemClass="rounded-md px-2 py-1.5 text-[11px] text-[#e5e5ef] hover:bg-[#24242c]"
                  trigger={(
                    <View class={`flex-row items-center justify-between ${actionClass}`}>
                      <Text class={actionText}>{selectedRepo()?.repoName}</Text>
                      <Icon name="chevron" size={10} color="#818190" />
                    </View>
                  )}
                />
              ) : <Text class={detailText}>{selectedRepo()?.repoName}</Text>}
              <Input
                accessibilityLabel="GitHub PR URL or number"
                value={input()}
                onChange={({ value }) => { input.set(value); error.set(""); }}
                onSubmit={link}
                submitBehavior="submit"
                placeholder="GitHub PR URL or number"
                autoCorrect={false}
                autoCapitalize="none"
                readonly={!!busy()}
                class="h-7 rounded-md border border-[#303039] px-1.5 text-[11px] text-[#ececf0] placeholder:text-[#797987]"
              />
              <View class="flex-row gap-1">
                <Button class={actionClass} accessibilityLabel="Submit PR link" disabled={!canSubmit()} onPress={link}>
                  <Text class={actionText}>{busy() === "link" ? "Linking…" : "Link"}</Text>
                </Button>
                <Button class={actionClass} disabled={!!busy()} onPress={() => { adding.set(false); error.set(""); }}>
                  <Text class={actionText}>Cancel</Text>
                </Button>
              </View>
            </View>
          )}
          {!!error() && <Text role="alert" class="text-[11px] text-[#f09a9e]">{error()}</Text>}
          {!hasLinks() && !adding() && <Text class={detailText}>No linked pull requests.</Text>}
          <Each of={props.task.pullRequests} key={(pr) => pr.pullRequestId}>
            {(pr) => (
              <PullRequestCard
                pr={pr()}
                repoName={props.task.repos.find((repo) => repo.workspaceRepoId === pr().workspaceRepoId)?.repoName ?? "Repository"}
                busy={!!busy()}
                onUnlink={() => unlink(pr())}
                onError={(message) => error.set(message)}
              />
            )}
          </Each>
        </View>
      }
    >
      <View
        role="button"
        accessibilityLabel="Pull Requests"
        accessibilityState={{ expanded: props.open }}
        class="h-7 flex-row items-center gap-1 rounded-md border border-transparent px-1 hover:bg-[#1c1c22] focus-visible:border-[#729ce3]"
        onPress={props.onToggle}
      >
        <Icon name={props.open ? "chevron" : "right"} size={11} color="#818190" />
        <Text class="min-w-0 flex-1 text-[11px] uppercase tracking-[0.45px] text-[#8b8b99]">Pull Requests</Text>
        <Text class="shrink-0 font-mono text-[10px] text-[#878794]">{props.task.pullRequests.length}</Text>
      </View>
    </Collapsible>
  );
}
