import { token, View, cleanup, computed, effect, openUrl, signal, untracked, type ViewRef } from "nsh";
import { Text, Input } from "./fontScale";
import { Collapsible } from "nsh/base";
import { MenuButton, Button, Select } from "../ui";
import {
  ContentHost,
  TaskHost,
  type SessionDto,
  type SessionLinkedTaskDto,
  type TaskPullRequestLinkDto,
  type WorkspaceRepoDto,
} from "devcroft/native";
import { checkColors } from "./ReviewChecks";
import { Icon, sessionSectionClass } from "./workspaceUI";

const actionClass = "h-5 rounded px-1.5 hover:bg-dev-card focus-visible:border-dev-focus";
const actionText = "text-[11px] text-dev-caption";
const detailText = "text-[11px] text-dev-subtle";
const checkLabels = { pending: "Pending", passed: "Passed", failed: "Failed" };

type TaskChoice = Pick<SessionLinkedTaskDto, "taskId" | "taskNumber" | "title">;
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

function summarizeChecks(checks: Check[]): CheckStatus | undefined {
  if (checks.some(({ status }) => status === "failed")) return "failed";
  if (checks.some(({ status }) => status === "pending")) return "pending";
  return checks.length ? "passed" : undefined;
}

export function pullRequestCheckSummary(json: string) {
  const status = summarizeChecks(readChecks(json));
  return status ? `CI ${status}` : "No CI checks";
}

function PullRequestCard(props: {
  pr: TaskPullRequestLinkDto;
  cursor?: boolean;
  rowRef?: (node: ViewRef | undefined) => void;
  clipRef?: () => ViewRef | undefined;
  onOpenReview?: () => void;
  onError: (message: string) => void;
}) {
  const details = signal(false);
  const state = () => props.pr.isDraft && props.pr.state.toLowerCase() === "open" ? "draft" : props.pr.state;
  const stateColor = () => {
    switch (state().toLowerCase()) {
      case "open": return checkColors.passed;
      case "draft":
      case "pending": return checkColors.pending;
      case "merged": return token("dev-violet");
      default: return token("dev-muted");
    }
  };
  const checks = computed(() => readChecks(props.pr.checksJson));
  const rollup = computed(() => summarizeChecks(checks()));
  const label = () => rollup() ? `CI ${rollup()}` : "No CI checks";
  const openOnGitHub = () => {
    void openUrl(props.pr.url).catch(() => props.onError("Could not open the pull request in your browser."));
  };

  return (
    <View
      ref={props.rowRef}
      class={`gap-1 rounded-lg border px-2 py-1.5 hover:bg-dev-hover ${
        props.cursor ? "border-dev-cursor bg-dev-cursor-fill" : "border-transparent"
      }`}
    >
      <Button embedded
        accessibilityLabel={`Open Review for PR #${props.pr.prNumber}`}
        class="min-w-0 flex-row items-center gap-1.5 rounded focus-visible:border-dev-focus"
        onPress={props.onOpenReview ?? openOnGitHub}
      >
        <Icon name="branch" size={11} color={stateColor()} />
        <Text class="font-mono text-[11px] text-dev-caption">#{props.pr.prNumber}</Text>
        <Text class="min-w-0 flex-1 line-clamp-1 text-[12px] font-medium text-dev-body">{props.pr.title}</Text>
      </Button>
      <View class="ml-[17px] flex-row items-center gap-1.5">
        <Button embedded
          accessibilityLabel="CI check details"
          accessibilityHint={label()}
          disabled={!checks().length}
          class="min-w-0 flex-1 flex-row items-center gap-1 rounded hover:bg-dev-hover"
          onPress={() => details.update((open) => !open)}
        >
          {rollup() && (
            <Icon name={rollup() === "passed" ? "check" : rollup() === "failed" ? "alert" : "clock"}
              size={10} color={checkColors[rollup()!]} />
          )}
          <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[10px] text-dev-subtle">{props.pr.repoName}</Text>
        </Button>
        <Text class="font-mono text-[10px]" style={{ color: stateColor() }}>{state()}</Text>
        {!!props.pr.url && (
          <Button iconOnly embedded class="h-4 w-4 items-center justify-center rounded hover:bg-dev-hover" accessibilityLabel="Open on GitHub" onPress={openOnGitHub}>
            <Icon name="externalLink" size={10} color={token("dev-muted")} />
          </Button>
        )}
      </View>
      {details() && !!checks().length && (
        <View class="ml-[17px] gap-1 border-t border-dev-divider pt-1.5">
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

export function SessionPullRequests(props: {
  workspaceId: string;
  session: SessionDto;
  activeRepos: readonly WorkspaceRepoDto[];
  open: boolean;
  headerCursor?: boolean;
  headerRef?: (node: ViewRef | undefined) => void;
  activePrCursorId?: string;
  bindPrRowRef?: (prId: string) => (node: ViewRef | undefined) => void;
  clipRef?: () => ViewRef | undefined;
  onActions: (actions: { create: () => void; refresh: () => void } | undefined) => void;
  onToggle: () => void;
  onOpenReview?: (pullRequestId: string) => void;
  onProjectionChanged: (sessionId: string) => Promise<void>;
}) {
  const creating = signal(false);
  const busy = signal<"refresh" | "create" | "">("");
  const error = signal("");
  const prTitle = signal("");
  const prBody = signal("");
  const prBase = signal("");
  const prDraft = signal(false);
  const prTasks = signal<TaskChoice[]>([]);
  const taskChoices = signal<TaskChoice[]>([]);
  const remainingTasks = () => taskChoices().filter((task) => !prTasks().some((selected) => selected.taskId === task.taskId));
  const chosenRepo = signal("");
  const sessionId = computed(() => props.session.summary.sessionId);
  const scope = computed(() => `${props.workspaceId}/${sessionId()}`);
  const hasLinks = computed(() => props.session.pullRequests.length > 0);
  const repos = computed(() => props.session.repos.filter((repo) =>
    repo.checkoutPhase === "ready" && props.activeRepos.some((active) => active.workspaceRepoId === (repo.sourceRepoId || repo.workspaceRepoId)),
  ));
  const selectedRepo = () =>
    repos().find((repo) => repo.workspaceRepoId === chosenRepo()) ?? repos()[0];
  const repoLabel = (repo?: SessionDto["repos"][number]) => {
    if (!repo) return "";
    const baseName = props.activeRepos.find((r) => r.workspaceRepoId === repo.sourceRepoId)?.repoName || repo.repoName;
    return repo.branchName ? `${baseName} · ${repo.branchName}` : baseName;
  };
  const repoBranchKey = computed(() =>
    repos().map((repo) => `${repo.workspaceRepoId}:${repo.branchName}`).join("|"),
  );
  const canCreate = () => props.session.summary.cleanupPhase === "active" && !!repos().length;

  let currentScope = "";
  let previousBranches = "";
  let initiallyRefreshed = false;
  let previousRunning = 0;
  let generation = 0;
  cleanup(() => { generation++; });

  effect(() => {
    const key = scope();
    const linked = hasLinks();
    const ready = canCreate();
    const running = props.session.summary.runningThreadCount;
    const branches = repoBranchKey();
    untracked(() => {
      if (currentScope !== key) {
        currentScope = key;
        previousBranches = branches;
        initiallyRefreshed = false;
        generation++;
        busy.set("");
        error.set("");
        creating.set(false);
        prTitle.set("");
        prBody.set("");
        prBase.set("");
        prDraft.set(false);
        chosenRepo.set("");
      } else if (branches !== previousBranches) {
        previousBranches = branches;
        initiallyRefreshed = false;
      }
      if (running < previousRunning) initiallyRefreshed = false;
      previousRunning = running;
      if ((linked || ready) && !initiallyRefreshed) {
        initiallyRefreshed = true;
        void refresh();
      }
    });
  });

  async function run(action: "refresh" | "create", request: () => Promise<boolean>) {
    if (busy()) return;
    const started = generation;
    const id = sessionId();
    busy.set(action);
    error.set("");
    try {
      const changed = await request();
      if (started !== generation || !changed) return;
      if (action === "create") {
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
    return run("refresh", async () => {
      const prs = await ContentHost.syncPullRequests({
        workspaceId: props.workspaceId,
        sessionId: sessionId(),
      });
      return prs.length > 0 || hasLinks();
    });
  }

  function openCreateForm() {
    const repo = selectedRepo();
    const rawBase = repo?.baseRef || "main";
    const cleanBase = rawBase.replace(/^refs\/remotes\/origin\//, "").replace(/^origin\//, "");
    error.set("");
    prTitle.set(props.session.summary.title);
    prBody.set("");
    prBase.set(cleanBase);
    prDraft.set(false);
    const current = generation;
    const linkedTasks = props.session.linkedTasks;
    prTasks.set([...linkedTasks]);
    taskChoices.set([...linkedTasks]);
    void TaskHost.list({ workspaceId: props.workspaceId }).then(
      (tasks) => { if (current === generation && creating()) taskChoices.set(tasks); },
      (failure) => { if (current === generation && creating()) error.set(String(failure)); },
    );
    creating.set(true);
  }

  function createPr() {
    const repo = selectedRepo();
    if (!repo || !prTitle().trim() || busy()) return;
    void run("create", async () => {
      await ContentHost.createPullRequest({
        workspaceId: props.workspaceId,
        sessionId: sessionId(),
        workspaceRepoId: repo.workspaceRepoId,
        title: prTitle().trim(),
        body: prBody().trim(),
        baseRef: prBase().trim(),
        draft: prDraft(),
        taskIds: prTasks().map((task) => task.taskId),
      }
      );
      return true;
    });
  }

  effect(() => {
    props.onActions(canCreate() && !creating() && !busy() ? {
      create: () => {
        if (!props.open) props.onToggle();
        openCreateForm();
      },
      refresh,
    } : undefined);
  });

  return () => {
    if (!hasLinks() && !creating() && !error()) return null;
    return (
    <Collapsible
      open={props.open}
      class={sessionSectionClass}
      content={
        <View class="gap-1 pt-1">
          {canCreate() && creating() && (
            <View class="gap-1.5 rounded-lg border border-dev-link/35 bg-dev-link/10 px-2 py-2">
              {repos().length > 1 ? (
                <Select
                  accessibilityLabel="New PR repository"
                  items={repos().map((repo) => ({ value: repo.workspaceRepoId, title: repoLabel(repo) }))}
                  value={selectedRepo()?.workspaceRepoId ?? ""}
                  onChange={({ value }) => { if (value) chosenRepo.set(value); }}
                  cover={false}
                  offset={4}
                  popupClass="min-w-[120px] rounded-lg border border-dev-outline bg-dev-panel p-1"
                  itemClass="rounded-md px-2 py-1.5 text-[11px] text-dev-body hover:bg-dev-hover"
                  trigger={(
                    <View class={`flex-row items-center justify-between ${actionClass}`}>
                      <Text class={`min-w-0 flex-1 line-clamp-1 ${actionText}`}>{repoLabel(selectedRepo())}</Text>
                      <Icon name="chevron" size={10} color={token("dev-caption")} />
                    </View>
                  )}
                />
              ) : <Text class={detailText}>{repoLabel(selectedRepo())}</Text>}
              <Input
                accessibilityLabel="Pull request title"
                value={prTitle()}
                onChange={({ value }) => { prTitle.set(value); error.set(""); }}
                placeholder="PR title"
                readonly={!!busy()}
                class="h-7 rounded-md border border-dev-outline px-1.5 text-[11px] text-dev-foreground placeholder:text-dev-placeholder"
              />
              <Input
                accessibilityLabel="Base branch"
                value={prBase()}
                onChange={({ value }) => { prBase.set(value); error.set(""); }}
                placeholder="Base branch (e.g. main)"
                autoCorrect={false}
                autoCapitalize="none"
                readonly={!!busy()}
                class="h-7 rounded-md border border-dev-outline px-1.5 font-mono text-[10.5px] text-dev-foreground placeholder:text-dev-placeholder"
              />
              <Input
                accessibilityLabel="Pull request description"
                multiline
                value={prBody()}
                onChange={({ value }) => prBody.set(value)}
                placeholder="Description (optional)"
                readonly={!!busy()}
                class="h-14 rounded-md border border-dev-outline p-1.5 text-[11px] text-dev-foreground placeholder:text-dev-placeholder"
              />
              <View class="flex-row flex-wrap items-center gap-1">
                {prTasks().map((task) => (
                  <Button embedded class={actionClass} accessibilityLabel={`Remove PR task #${task.taskNumber}`} disabled={!!busy()}
                    onPress={() => prTasks.update((tasks) => tasks.filter((item) => item.taskId !== task.taskId))}>
                    <Text class="text-[11px] text-dev-link">#{task.taskNumber} ×</Text>
                  </Button>
                ))}
                <MenuButton accessibilityLabel="Link task on PR creation" class={actionClass}
                  disabled={!!busy() || !remainingTasks().length}
                  items={remainingTasks().map((task) => ({ id: task.taskId, label: `#${task.taskNumber} ${task.title}` }))}
                  onSelect={({ id }) => {
                    const task = remainingTasks().find((item) => item.taskId === id);
                    if (task) prTasks.update((tasks) => [...tasks, task]);
                  }}>
                  <Text class={actionText}>+ Link task</Text>
                </MenuButton>
              </View>
              <View class="flex-row items-center gap-1">
                <Button embedded
                  accessibilityLabel="Toggle draft pull request"
                  selected={prDraft()}
                  disabled={!!busy()}
                  onPress={() => prDraft.update((v) => !v)}
                  class="h-6 flex-row items-center gap-1 rounded border border-dev-outline px-1.5 hover:bg-dev-hover selected:border-dev-link/35 selected:bg-dev-link/16"
                >
                  <Text class="text-[10.5px] text-dev-secondary">{prDraft() ? "Draft: On" : "Draft: Off"}</Text>
                </Button>
                <View class="flex-1" />
                <Button embedded class={actionClass} accessibilityLabel="Create pull request" disabled={!prTitle().trim() || !!busy()} onPress={createPr}>
                  <Text class={actionText}>{busy() === "create" ? "Creating…" : "Create"}</Text>
                </Button>
                <Button accessibilityLabel="Cancel" embedded class={actionClass} disabled={!!busy()} onPress={() => { creating.set(false); error.set(""); }}>
                  <Text class={actionText}>Cancel</Text>
                </Button>
              </View>
            </View>
          )}
          {!!error() && <Text role="alert" class="text-[11px] text-dev-error">{error()}</Text>}
          <Each of={props.session.pullRequests} key={(pr) => pr.pullRequestId}>
            {(pr) => (
              <PullRequestCard
                pr={pr()}
                cursor={props.activePrCursorId === pr().pullRequestId}
                rowRef={props.bindPrRowRef?.(pr().pullRequestId)}
                clipRef={props.clipRef}
                onOpenReview={props.onOpenReview ? () => props.onOpenReview?.(pr().pullRequestId) : undefined}
                onError={(message) => error.set(message)}
              />
            )}
          </Each>
        </View>
      }
    >
      <View class="h-6 flex-row items-center gap-1">
        <Button embedded
          ref={props.headerRef}
          accessibilityLabel="Session pull requests"
          accessibilityState={{ expanded: props.open }}
          class={`min-w-0 flex-1 h-6 flex-row items-center gap-1.5 rounded-md border px-1 hover:bg-dev-hover focus-visible:border-dev-focus ${
            props.headerCursor ? "border-dev-cursor bg-dev-cursor-fill" : "border-transparent"
          }`}
          onPress={props.onToggle}
        >
          <Icon name={props.open ? "chevron" : "right"} size={10} color={token("dev-muted")} />
          <Text class="shrink line-clamp-1 text-[10.5px] font-semibold tracking-[0.6px] text-dev-caption">Pull Requests</Text>
          <Text class="shrink-0 font-mono text-[10.5px] text-dev-placeholder">{props.session.pullRequests.length}</Text>
        </Button>
        {props.open && canCreate() && !creating() && (
          <Button iconOnly embedded class="h-5 flex-row items-center gap-1 rounded px-1 hover:bg-dev-card" accessibilityLabel="Create PR" disabled={!!busy()} onPress={openCreateForm}>
            <Icon name="plus" size={11} color={token("dev-muted")} />
          </Button>
        )}
        {props.open && (hasLinks() || canCreate()) && (
          <Button iconOnly embedded class="h-5 w-5 items-center justify-center rounded hover:bg-dev-card disabled:opacity-40" accessibilityLabel="Refresh PR checks" disabled={!!busy()} onPress={refresh}>
            <Icon name="refresh" size={11} color={token("dev-muted")} />
          </Button>
        )}
      </View>
    </Collapsible>
    );
  };
}
