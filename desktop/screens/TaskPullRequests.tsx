import { View, cleanup, computed, effect, openUrl, signal, untracked, type ViewRef } from "nsh";
import { Text, Input } from "./fontScale";
import { Button, Collapsible, Select } from "nsh/base";
import { ContentHost, type TaskDto, type TaskPullRequestSummaryDto, type WorkspaceRepoDto } from "devcroft-next/native";
import { nextCommandId, shortSha } from "./hostUtils";
import { Icon } from "./workspaceUI";
import { hintRef } from "./navigation/hintRegistry";

const actionClass = "h-5 rounded px-1.5 hover:bg-[#1a1a22] focus-visible:border-[#729ce3]";
const actionText = "text-[11px] text-[#7c7c8c]";
const detailText = "text-[11px] text-[#6d6d7c]";
const checkLabels = { pending: "Pending", passed: "Passed", failed: "Failed" };
const checkColors = { pending: "#d9a441", passed: "#58b78f", failed: "#e16764" };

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
  cursor?: boolean;
  rowRef?: (node: ViewRef | undefined) => void;
  clipRef?: () => ViewRef | undefined;
  onOpenReview?: () => void;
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

  let primaryButtonRef: ViewRef | undefined;

  return (
    <View
      ref={hintRef(
        {
          id: `inspector-pr:${props.pr.pullRequestId}`,
          label: `PR #${props.pr.prNumber} ${props.pr.title}`,
          paneId: "inspector",
          priority: 8,
          clipRef: props.clipRef,
          getFocusRef: () => primaryButtonRef,
          onActivate: props.onOpenReview,
          onSecondary: props.pr.url ? openOnGitHub : undefined,
          getYankText: () => props.pr.url || props.pr.headOid || `#${props.pr.prNumber}`,
        },
        props.rowRef,
      )}
      class={`gap-1 rounded-lg border px-2 py-1.5 hover:bg-[#16161d] ${
        props.cursor ? "border-[#4f7ce0] bg-[#172136]" : "border-transparent"
      }`}
    >
      <View class="flex-row items-center gap-1.5">
        <Icon name="branch" size={11} color="#58b78f" />
        <Text class="min-w-0 flex-1 line-clamp-1 text-[12px] font-medium text-[#e4e4ec]">
          #{props.pr.prNumber} {props.pr.title}
        </Text>
      </View>
      <View class="ml-[17px] flex-row items-center justify-between gap-1.5">
        <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] text-[#6d6d7c]">
          {props.repoName} · {shortSha(props.pr.headOid)}
        </Text>
        <Text class="shrink-0 text-[10.5px]" style={{ color: rollup() ? checkColors[rollup()!] : "#6d6d7c" }}>
          {label()}
        </Text>
      </View>
      {!!props.pr.refreshError && (
        <Text role="alert" class="ml-[17px] text-[10.5px] text-[#d9a441]">Stale · {props.pr.refreshError}</Text>
      )}
      <View class="ml-[13px] flex-row flex-wrap items-center gap-1">
        {props.onOpenReview && (
          <Button
            ref={(node) => { primaryButtonRef = node; }}
            class={actionClass}
            accessibilityLabel={`Open Review for PR #${props.pr.prNumber}`}
            onPress={props.onOpenReview}
          >
            <Text class="text-[11px] font-medium text-[#8ad9bc]">Open Review</Text>
          </Button>
        )}
        {!!props.pr.url && (
          <Button class={actionClass} accessibilityLabel="Open on GitHub" onPress={openOnGitHub}>
            <Text class={actionText}>GitHub</Text>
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
        <View class="ml-[17px] gap-1 border-t border-[#1e1e24] pt-1.5">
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
  headerCursor?: boolean;
  headerRef?: (node: ViewRef | undefined) => void;
  activePrCursorId?: string;
  bindPrRowRef?: (prId: string) => (node: ViewRef | undefined) => void;
  clipRef?: () => ViewRef | undefined;
  onToggle: () => void;
  onOpenReview?: (pullRequestId: string) => void;
  onProjectionChanged: (taskId: string) => Promise<void>;
}) {
  const adding = signal(false);
  const creating = signal(false);
  const busy = signal<"link" | "unlink" | "refresh" | "create" | "">("");
  const error = signal("");
  const input = signal("");
  const prTitle = signal("");
  const prBody = signal("");
  const prBase = signal("");
  const prDraft = signal(false);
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
        creating.set(false);
        input.set("");
        prTitle.set("");
        prBody.set("");
        prBase.set("");
        prDraft.set(false);
        chosenRepo.set("");
      }
      if (open && linked && !initiallyRefreshed) {
        initiallyRefreshed = true;
        void refresh();
      }
    });
  });

  async function run(action: "link" | "unlink" | "refresh" | "create", request: () => Promise<void>) {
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
      } else if (action === "create") {
        initiallyRefreshed = true;
        creating.set(false);
        prTitle.set("");
        prBody.set("");
        prBase.set("");
        prDraft.set(false);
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

  function openCreateForm() {
    const repo = selectedRepo();
    const rawBase = repo?.baseRef || "main";
    const cleanBase = rawBase.replace(/^refs\/remotes\/origin\//, "").replace(/^origin\//, "");
    error.set("");
    adding.set(false);
    prTitle.set(props.task.summary.title);
    prBody.set("");
    prBase.set(cleanBase);
    prDraft.set(false);
    creating.set(true);
  }

  function createPr() {
    const repo = selectedRepo();
    if (!repo || !prTitle().trim() || busy()) return;
    void run("create", async () => {
      await ContentHost.createPullRequest(
        props.workspaceId,
        taskId(),
        repo.workspaceRepoId,
        prTitle().trim(),
        prBody().trim(),
        prBase().trim(),
        prDraft(),
      );
    });
  }

  function unlink(pr: TaskPullRequestSummaryDto) {
    void run("unlink", () => ContentHost.unlinkTaskPullRequest(
      nextCommandId("unlink-pr"), props.workspaceId, taskId(), pr.pullRequestId,
    ));
  }

  return (
    <Collapsible
      open={props.open}
      class="px-2.5 py-2"
      content={
        <View class="gap-1 pt-1">
          <View class="flex-row flex-wrap gap-1 px-1">
            {canLink() && !adding() && !creating() && (
              <>
                <Button class="h-5 flex-row items-center gap-1 rounded border border-[#2d3b54] bg-[#141a26] px-1.5 hover:bg-[#1c2536]" disabled={!!busy()} onPress={openCreateForm}>
                  <Icon name="plus" size={9} color="#8db4fa" />
                  <Text class="text-[10.5px] text-[#bfd4ff]">Create PR</Text>
                </Button>
                <Button class="h-5 flex-row items-center gap-1 rounded border border-[#26262f] px-1.5 hover:bg-[#1a1a22]" disabled={!!busy()} onPress={() => { error.set(""); adding.set(true); }}>
                  <Icon name="link" size={9} color="#8a8a9a" />
                  <Text class="text-[10.5px] text-[#9b9baa]">Link PR</Text>
                </Button>
              </>
            )}
            {hasLinks() && (
              <Button class="h-5 rounded border border-[#26262f] px-1.5 hover:bg-[#1a1a22]" accessibilityLabel="Refresh PR checks" disabled={!!busy()} onPress={refresh}>
                <Text class="text-[10.5px] text-[#9b9baa]">{busy() === "refresh" ? "Refreshing…" : "Refresh checks"}</Text>
              </Button>
            )}
          </View>
          {canLink() && creating() && (
            <View class="gap-1.5 rounded-lg border border-[#32405a] bg-[#111520] px-2 py-2">
              {repos().length > 1 ? (
                <Select
                  accessibilityLabel="New PR repository"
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
              ) : <Text class={detailText}>{selectedRepo()?.repoName} · {selectedRepo()?.branchName}</Text>}
              <Input
                accessibilityLabel="Pull request title"
                value={prTitle()}
                onChange={({ value }) => { prTitle.set(value); error.set(""); }}
                placeholder="PR title"
                readonly={!!busy()}
                class="h-7 rounded-md border border-[#303039] px-1.5 text-[11px] text-[#ececf0] placeholder:text-[#797987]"
              />
              <Input
                accessibilityLabel="Base branch"
                value={prBase()}
                onChange={({ value }) => { prBase.set(value); error.set(""); }}
                placeholder="Base branch (e.g. main)"
                autoCorrect={false}
                autoCapitalize="none"
                readonly={!!busy()}
                class="h-7 rounded-md border border-[#303039] px-1.5 font-mono text-[10.5px] text-[#ececf0] placeholder:text-[#797987]"
              />
              <Input
                accessibilityLabel="Pull request description"
                multiline
                value={prBody()}
                onChange={({ value }) => prBody.set(value)}
                placeholder="Description (optional)"
                readonly={!!busy()}
                class="h-14 rounded-md border border-[#303039] p-1.5 text-[11px] text-[#ececf0] placeholder:text-[#797987]"
              />
              <View class="flex-row items-center gap-1">
                <Button
                  accessibilityLabel="Toggle draft pull request"
                  selected={prDraft()}
                  disabled={!!busy()}
                  onPress={() => prDraft.update((v) => !v)}
                  class="h-6 flex-row items-center gap-1 rounded border border-[#303039] px-1.5 hover:bg-[#1e1e26] selected:border-[#4b5b7a] selected:bg-[#1b2233]"
                >
                  <Text class="text-[10.5px] text-[#c7c7d2]">{prDraft() ? "Draft: On" : "Draft: Off"}</Text>
                </Button>
                <View class="flex-1" />
                <Button class={actionClass} accessibilityLabel="Create pull request" disabled={!prTitle().trim() || !!busy()} onPress={createPr}>
                  <Text class={actionText}>{busy() === "create" ? "Creating…" : "Create"}</Text>
                </Button>
                <Button class={actionClass} disabled={!!busy()} onPress={() => { creating.set(false); error.set(""); }}>
                  <Text class={actionText}>Cancel</Text>
                </Button>
              </View>
            </View>
          )}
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
                cursor={props.activePrCursorId === pr().pullRequestId}
                rowRef={props.bindPrRowRef?.(pr().pullRequestId)}
                clipRef={props.clipRef}
                onOpenReview={props.onOpenReview ? () => props.onOpenReview?.(pr().pullRequestId) : undefined}
                onUnlink={() => unlink(pr())}
                onError={(message) => error.set(message)}
              />
            )}
          </Each>
        </View>
      }
    >
      <View
        ref={props.headerRef}
        role="button"
        accessibilityLabel="Pull Requests"
        accessibilityState={{ expanded: props.open }}
        class={`h-6 flex-row items-center gap-1.5 rounded-md border px-1 hover:bg-[#17171e] focus-visible:border-[#729ce3] ${
          props.headerCursor ? "border-[#4f7ce0] bg-[#172136]" : "border-transparent"
        }`}
        onPress={props.onToggle}
      >
        <Icon name={props.open ? "chevron" : "right"} size={10} color="#686876" />
        <Text class="min-w-0 flex-1 text-[10.5px] font-semibold uppercase tracking-[0.5px] text-[#6d6d7c]">Pull Requests</Text>
        <Text class="shrink-0 font-mono text-[10.5px] text-[#5e5e6c]">{props.task.pullRequests.length}</Text>
      </View>
    </Collapsible>
  );
}
