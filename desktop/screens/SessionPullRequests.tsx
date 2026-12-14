import { View, cleanup, computed, effect, openUrl, signal, untracked, type ViewRef } from "nsh";
import { Text, Input } from "./fontScale";
import { Button, Collapsible, MenuButton, Select } from "nsh/base";
import { ContentHost, TaskHost, type SessionDto, type SessionLinkedTaskDto, type TaskPullRequestLinkDto, type WorkspaceRepoDto } from "devcroft-next/native";
import { nextCommandId } from "./hostUtils";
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
  const checks = computed(() => readChecks(props.pr.checksJson));
  const rollup = computed(() => summarizeChecks(checks()));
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
          getYankText: () => props.pr.url || `#${props.pr.prNumber}`,
        },
        props.rowRef,
      )}
      class={`gap-1 rounded-lg border px-2 py-1.5 hover:bg-[#16161d] ${
        props.cursor ? "border-[#4f7ce0] bg-[#172136]" : "border-transparent"
      }`}
    >
      <Button
        ref={(node) => { primaryButtonRef = node; }}
        accessibilityLabel={`Open Review for PR #${props.pr.prNumber}`}
        class="min-w-0 flex-row items-center gap-1.5 rounded focus-visible:border-[#729ce3]"
        onPress={props.onOpenReview ?? openOnGitHub}
      >
        <Icon name="branch" size={11} color={props.pr.state.toLowerCase() === "open" ? "#58b78f" : "#888895"} />
        <Text class="font-mono text-[11px] text-[#90909c]">#{props.pr.prNumber}</Text>
        <Text class="min-w-0 flex-1 line-clamp-1 text-[12px] font-medium text-[#e4e4ec]">{props.pr.title}</Text>
      </Button>
      <View class="ml-[17px] flex-row items-center gap-1.5">
        <Button
          accessibilityLabel="CI check details"
          accessibilityHint={label()}
          disabled={!checks().length}
          class="min-w-0 flex-1 flex-row items-center gap-1 rounded hover:bg-[#222229]"
          onPress={() => details.update((open) => !open)}
        >
          {rollup() && (
            <Icon name={rollup() === "passed" ? "check" : rollup() === "failed" ? "alert" : "clock"}
              size={10} color={checkColors[rollup()!]} />
          )}
          <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[10px] text-[#80808e]">{props.pr.repoName}</Text>
        </Button>
        <Text class="font-mono text-[10px] text-[#dcab44]">{props.pr.state}</Text>
        {!!props.pr.url && (
          <Button class="h-4 w-4 items-center justify-center rounded hover:bg-[#25252c]" accessibilityLabel="Open on GitHub" onPress={openOnGitHub}>
            <Icon name="externalLink" size={10} color="#818190" />
          </Button>
        )}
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
  const prTasks = signal<SessionLinkedTaskDto[]>([]);
  const taskChoices = signal<SessionLinkedTaskDto[]>([]);
  const remainingTasks = () => taskChoices().filter((task) => !prTasks().some((selected) => selected.taskId === task.taskId));
  const chosenRepo = signal("");
  const sessionId = computed(() => props.session.summary.sessionId);
  const scope = computed(() => `${props.workspaceId}/${sessionId()}`);
  const hasLinks = computed(() => props.session.pullRequests.length > 0);
  const repos = computed(() => props.session.repos.filter((repo) =>
    repo.checkoutPhase === "ready" && props.activeRepos.some((active) => active.workspaceRepoId === repo.workspaceRepoId),
  ));
  const selectedRepo = () =>
    repos().find((repo) => repo.workspaceRepoId === chosenRepo()) ?? repos()[0];
  const canCreate = () => props.session.summary.cleanupPhase === "active" && !!repos().length;

  let currentScope = "";
  let initiallyRefreshed = false;
  let previousRunning = 0;
  let generation = 0;
  cleanup(() => { generation++; });

  effect(() => {
    const key = scope();
    const open = props.open;
    const linked = hasLinks();
    const ready = canCreate();
    const running = props.session.summary.runningThreadCount;
    untracked(() => {
      if (currentScope !== key) {
        currentScope = key;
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
      }
      if (!open || running < previousRunning) initiallyRefreshed = false;
      previousRunning = running;
      if (open && (linked || ready) && !initiallyRefreshed) {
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
      const prs = await ContentHost.syncPullRequests(nextCommandId("refresh-prs"), props.workspaceId, sessionId());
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
    void TaskHost.list(props.workspaceId).then(
      (tasks) => { if (current === generation && creating()) taskChoices.set(tasks); },
      (failure) => { if (current === generation && creating()) error.set(String(failure)); },
    );
    creating.set(true);
  }

  function createPr() {
    const repo = selectedRepo();
    if (!repo || !prTitle().trim() || busy()) return;
    void run("create", async () => {
      await ContentHost.createPullRequest(
        props.workspaceId,
        sessionId(),
        repo.workspaceRepoId,
        prTitle().trim(),
        prBody().trim(),
        prBase().trim(),
        prDraft(),
        prTasks().map((task) => task.taskId),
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

  return () => (hasLinks() || creating() || !!error()) && (
    <Collapsible
      open={props.open}
      class="border-b border-[#1e1e24] px-2 py-2"
      content={
        <View class="gap-1 pt-1">
          {canCreate() && creating() && (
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
              <View class="flex-row flex-wrap items-center gap-1">
                {prTasks().map((task) => (
                  <Button class={actionClass} accessibilityLabel={`Remove PR task #${task.taskNumber}`} disabled={!!busy()}
                    onPress={() => prTasks.update((tasks) => tasks.filter((item) => item.taskId !== task.taskId))}>
                    <Text class="text-[11px] text-[#a4baf0]">#{task.taskNumber} ×</Text>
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
          {!!error() && <Text role="alert" class="text-[11px] text-[#f09a9e]">{error()}</Text>}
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
      {hasLinks() && (
        <View class="h-6 flex-row items-center gap-1">
          <View
            ref={props.headerRef}
            role="button"
            accessibilityLabel="Session pull requests"
            accessibilityState={{ expanded: props.open }}
            class={`min-w-0 flex-1 h-6 flex-row items-center gap-1.5 rounded-md border px-1 hover:bg-[#17171e] focus-visible:border-[#729ce3] ${
              props.headerCursor ? "border-[#4f7ce0] bg-[#172136]" : "border-transparent"
            }`}
            onPress={props.onToggle}
          >
            <Icon name={props.open ? "chevron" : "right"} size={10} color="#686876" />
            <Text class="shrink line-clamp-1 text-[10.5px] font-medium tracking-[0.5px] text-[#6d6d7c]">Pull Requests</Text>
            <Text class="shrink-0 font-mono text-[10.5px] text-[#5e5e6c]">{props.session.pullRequests.length}</Text>
          </View>
          {props.open && canCreate() && !creating() && (
            <Button class="h-5 flex-row items-center gap-1 rounded px-1 hover:bg-[#1a1a22]" accessibilityLabel="Create PR" disabled={!!busy()} onPress={openCreateForm}>
              <Icon name="plus" size={11} color="#9292a0" />
            </Button>
          )}
          {props.open && (hasLinks() || canCreate()) && (
            <Button class="h-5 w-5 items-center justify-center rounded hover:bg-[#1a1a22] disabled:opacity-40" accessibilityLabel="Refresh PR checks" disabled={!!busy()} onPress={refresh}>
              <Icon name="refresh" size={11} color="#9292a0" />
            </Button>
          )}
        </View>
      )}
    </Collapsible>
  );
}
