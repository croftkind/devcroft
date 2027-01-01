import { formatBranchRef, taskStateToLabel, taskStatusColors } from "./hostUtils";
import { token, Scroll, View, computed, effect, untracked, keymap, linkedSignal, signal, type ScrollRef, type ViewRef } from "nsh";
import { CreateTaskDialog } from "./CreateTaskDialog";
import { Input, Text } from "./fontScale";
import { Collapsible } from "nsh/base";
import { MenuButton, Button, Tooltip } from "../ui";
import {
  ContentHost,
  TaskHost,
  type AgentSessionDto,
  type TaskSummaryDto,
  type TaskDetailDto,
  type SubtaskDto,
  type ArtifactSummaryDto,
  type ConversationSummaryDto,
  type ProviderInstanceDto,
  type SessionDto,
  type SessionRepoDto,
  type WorkspaceRepoDto,
} from "devcroft/native";
import { artifactFormat } from "./ArtifactView";
import {
  buildReviewRepoPills,
  providerBadgeLabel,
  reviewPillText,
  hasBackgroundWork,
  threadStatusMeta,
} from "./threadUiHelpers";
import { SessionPullRequests } from "./SessionPullRequests";
import {
  appInspectorWidth,
  Icon,
  IconButton,
  Spinner,
  StatusDot,
  inspectorBodyClass,
  sessionSectionClass,
  chromePaneSurfaceClass,
  overlayPaneGlassStyle,
  legacyBackdrop,
} from "./workspaceUI";
import { getPaneCursor, isPaneFocused, registerPane, setPaneCursor } from "./navigation/paneRegistry";
import { PaneFocusRing } from "./navigation/PaneFocusRing";
import { setActivePane } from "./navigation/navigationStore";

export type SessionInspectorSection = "repositories" | "threads" | "artifacts" | "prs" | "tasks";
export type SessionTool = "diff" | "editor" | "terminal";

const rowText = "min-w-0 flex-1 line-clamp-1 text-xs text-dev-foreground";
const mono = "font-mono text-(length:--text-meta) tabular-nums";
const rowFocus = "focus-visible:border-dev-focus hover:bg-dev-glass-hover";

function ArtifactInspectorRow(props: {
  artifact: Pick<ArtifactSummaryDto, "title" | "latestRev"> & { artifactId?: string };
  detail: string;
  cursor?: boolean;
  rowRef?: (node: ViewRef | undefined) => void;
  clipRef?: () => ViewRef | undefined;
  onOpen: () => void;
}) {
  return (
    <Button embedded
      ref={props.rowRef}
      accessibilityLabel={props.artifact.title}
      accessibilityHint={`Open revision ${props.artifact.latestRev} · ${props.detail}`}
      class={`min-w-0 rounded-lg border gap-0.5 px-2 py-1.5 focus-visible:border-dev-focus ${
        props.cursor
          ? "border-dev-cursor bg-dev-cursor-fill"
          : "border-transparent hover:bg-dev-glass-hover"
      }`}
      onPress={props.onOpen}
    >
      <View class="flex-row items-center gap-1.5">
        <Icon name={props.detail === "HTML" ? "code" : "layers"} size={12} color={props.detail === "HTML" ? token("dev-violet") : token("dev-muted")} />
        <View class="min-w-0 flex-1 gap-0.5">
          <Text class="line-clamp-1 text-xs text-dev-body">{props.artifact.title}</Text>
          <Text class="text-(length:--text-meta) text-dev-subtle">{props.detail === "HTML" ? "Interactive HTML" : props.detail}</Text>
        </View>
        <Text class={`${mono} shrink-0 text-dev-placeholder`}>v{props.artifact.latestRev}</Text>
      </View>
    </Button>
  );
}

const MAX_BASE_SUGGESTIONS = 8;

function isSameLocalBranch(candidateRef: string, currentBranch: string): boolean {
  if (!currentBranch) return false;
  const trimmed = candidateRef.trim();
  if (trimmed.startsWith("origin/") || trimmed.startsWith("refs/remotes/")) return false;
  const normalizedLocal = trimmed.startsWith("refs/heads/")
    ? trimmed.slice("refs/heads/".length)
    : trimmed;
  return normalizedLocal === currentBranch;
}

function repoActionTooltip(label: string) {
  return (
    <Tooltip delay={250} class="rounded-md border border-dev-outline bg-dev-card px-1.5 py-1">
      <Text class="text-xs text-dev-foreground">{label}</Text>
    </Tooltip>
  );
}

type LockOwner = Pick<AgentSessionDto, "title" | "providerInstanceId" | "status">;

function RepoCard(props: {
  owner?: LockOwner;
  instances: readonly ProviderInstanceDto[];
  repo: SessionRepoDto;
  sourceName?: string;
  editable: boolean;
  cursor?: boolean;
  rowRef?: (node: ViewRef | undefined) => void;
  clipRef?: () => ViewRef | undefined;
  onOpenDiff: (repo: SessionRepoDto) => void;
  onTerminal: (repo: SessionRepoDto) => void;
  onOpenEditor: (repo: SessionRepoDto) => void;
  onUpdateBase?: (repo: SessionRepoDto, baseRef: string) => Promise<void>;
}) {
  const lockTitle = () => props.owner?.title || `Attempt ${props.repo.writeLockAttemptId.slice(0, 10)}`;
  const lockDetail = () => {
    const owner = props.owner;
    if (!owner) return "";
    const provider = providerBadgeLabel(owner.providerInstanceId, props.instances)?.name;
    const status = owner.status === "waiting_for_input" ? "Waiting for approval"
      : owner.status.charAt(0).toUpperCase() + owner.status.slice(1).replaceAll("_", " ");
    return [provider, status].filter(Boolean).join(" · ");
  };
  const failed = () => props.repo.checkoutPhase === "failed";
  const rawBaseRef = () => props.repo.baseRef.trim();
  const baseLabel = () => formatBranchRef(props.repo.baseRef) || "main";
  const currentBranch = () => props.repo.branchName || "detached";
  const editingBase = signal(false);
  const baseDraft = signal("");
  const draftEdited = signal(false);
  const baseBusy = signal(false);
  const baseError = signal("");

  const allCandidateBases = computed(() => {
    const current = props.repo.branchName;
    const seen = new Set<string>();
    const prioritized: string[] = [];
    const others: string[] = [];
    const existingRaw = rawBaseRef();
    if (existingRaw && !isSameLocalBranch(existingRaw, current)) {
      seen.add(existingRaw);
      prioritized.push(existingRaw);
    }
    const defaultNames = new Set(["main", "master", "develop"]);
    for (const branch of props.repo.localBranches ?? []) {
      const trimmed = branch.trim();
      if (!trimmed || isSameLocalBranch(trimmed, current) || seen.has(trimmed)) continue;
      seen.add(trimmed);
      if (defaultNames.has(trimmed)) prioritized.push(trimmed);
      else others.push(trimmed);
    }
    return [...prioritized, ...others];
  });

  const filteredCandidateBases = computed(() => {
    const all = allCandidateBases();
    const query = draftEdited() ? baseDraft().trim().toLowerCase() : "";
    const matching = query
      ? all.filter((branch) => branch.toLowerCase().includes(query))
      : all;
    return {
      items: matching.slice(0, MAX_BASE_SUGGESTIONS),
      hiddenCount: Math.max(0, matching.length - MAX_BASE_SUGGESTIONS),
    };
  });

  const closeBaseEditor = () => {
    if (baseBusy()) return;
    editingBase.set(false);
    draftEdited.set(false);
    baseError.set("");
  };

  effect(() => {
    if (!editingBase()) return;
    return keymap.bind("escape", closeBaseEditor, {
      when: "always",
      overFocused: true,
    });
  });

  const openBaseEditor = () => {
    if (!props.editable || failed() || !props.onUpdateBase) return;
    baseDraft.set(rawBaseRef() || "main");
    draftEdited.set(false);
    baseError.set("");
    editingBase.set(true);
  };

  const applyBase = async (nextBase: string) => {
    const trimmed = nextBase.trim();
    if (!trimmed || baseBusy() || !props.onUpdateBase) return;
    if (isSameLocalBranch(trimmed, props.repo.branchName)) {
      baseError.set(`Cannot use current branch '${props.repo.branchName}' as its own base.`);
      return;
    }
    baseBusy.set(true);
    baseError.set("");
    try {
      await props.onUpdateBase(props.repo, trimmed);
      editingBase.set(false);
      draftEdited.set(false);
    } catch (err) {
      baseError.set(err instanceof Error ? err.message : String(err));
    } finally {
      baseBusy.set(false);
    }
  };

  return (
    <View
      ref={props.rowRef}
      accessibilityLabel={`Repository card: ${props.repo.repoName}`}
      class={`group relative gap-1 rounded-lg border px-2 py-1 ${
        props.cursor
          ? "border-dev-cursor bg-dev-cursor-fill"
          : "border-transparent bg-dev-row hover:bg-dev-row-hover"
      }`}
    >
      <View class="min-w-0 flex-row items-center gap-1.5">
        {props.repo.writeLockAttemptId ? (
          <View
            accessibilityLabel={`Write lock: ${props.repo.repoName}`}
            accessibilityHint={`${lockTitle()} ${lockDetail()}`.trim()}
            class="h-[18px] w-[18px] items-center justify-center rounded-md bg-dev-caution/10 hover:bg-dev-caution/16"
            tooltip={
              <Tooltip delay={250} class="max-w-[280px] gap-0.5 rounded-lg border border-dev-outline bg-dev-card px-2 py-1.5">
                <View class="flex-row items-center gap-1">
                  <Icon name="lock" size={10} color={token("dev-caution")} />
                  <Text class="text-(length:--text-meta) font-medium text-dev-caution">Write lock</Text>
                </View>
                <Text class="line-clamp-2 text-xs font-medium text-dev-foreground">{lockTitle()}</Text>
                {lockDetail() && <Text class={`${mono} text-dev-subtle`}>{lockDetail()}</Text>}
              </Tooltip>
            }
          >
            <Icon name="lock" size={11} color={token("dev-caution")} />
          </View>
        ) : (
          <Icon name={failed() ? "alert" : "folder"} color={failed() ? token("dev-negative") : token("dev-muted")} size={12} />
        )}
        <Text class={`${rowText} font-medium`}>{props.sourceName || props.repo.repoName}</Text>
        <View class="shrink-0 flex-row items-center gap-1 group-hover:opacity-0 group-focus-within:opacity-0">
          {props.repo.linesAdded > 0 && <Text class={`${mono} text-dev-positive`}>+{props.repo.linesAdded}</Text>}
          {props.repo.linesDeleted > 0 && <Text class={`${mono} text-dev-negative`}>-{props.repo.linesDeleted}</Text>}
        </View>
      </View>

      <View class="min-w-0 flex-row flex-wrap items-center gap-1">
        <Icon name="branch" size={10} color={token("dev-muted")} />
        <Button embedded
          accessibilityLabel={`Base branch: ${props.repo.repoName}`}
          accessibilityHint={props.editable && !failed() ? `Base branch ${baseLabel()}. Press to change base branch.` : `Base branch ${baseLabel()}`}
          disabled={!props.editable || failed() || !props.onUpdateBase}
          onPress={openBaseEditor}
          class="max-w-[115px] flex-row items-center gap-0.5 rounded px-1 py-0.5 hover:border-dev-link/35 hover:bg-dev-glass-hover disabled:opacity-75"
        >
          <Text class="line-clamp-1 font-mono text-(length:--text-meta) text-dev-muted">{baseLabel()}</Text>
        </Button>
        <Text class="font-mono text-(length:--text-meta) text-dev-placeholder">→</Text>
        <View class="min-w-0 flex-1 rounded px-1 py-0.5">
          <Text class="line-clamp-1 font-mono text-(length:--text-meta) text-dev-subtle">{currentBranch()}</Text>
        </View>
      </View>

      {!failed() && props.repo.branchName && (
        <Text class="font-mono text-(length:--text-meta) text-dev-muted">{props.repo.upstream ? `Upstream · ${props.repo.upstream}` : "No upstream"}</Text>
      )}
      {editingBase() && (
        <View class="gap-1.5 rounded-md border border-dev-link/35 bg-dev-panel p-1.5">
          <Text class="text-(length:--text-meta) text-dev-link">Diff & PR base branch</Text>
          {filteredCandidateBases().items.length > 0 && (
            <View class="flex-row flex-wrap items-center gap-1">
              {filteredCandidateBases().items.map((branch) => (
                <Button embedded
                  accessibilityLabel={`Use base branch ${branch} for ${props.repo.repoName}`}
                  disabled={baseBusy()}
                  onPress={() => void applyBase(branch)}
                  class={`rounded border px-1.5 py-0.5 ${
                    branch === rawBaseRef()
                      ? "border-dev-link/35 bg-dev-link/10"
                      : "border-dev-divider bg-dev-card hover:bg-dev-glass-hover"
                  }`}
                >
                  <Text class="font-mono text-(length:--text-meta) text-dev-secondary">{branch}</Text>
                </Button>
              ))}
              {filteredCandidateBases().hiddenCount > 0 && (
                <Text class="font-mono text-(length:--text-meta) text-dev-link">
                  +{filteredCandidateBases().hiddenCount} more — type to filter
                </Text>
              )}
            </View>
          )}
          <View class="flex-row items-center gap-1">
            <Input
              autoFocus
              accessibilityLabel={`Base branch input: ${props.repo.repoName}`}
              value={baseDraft()}
              onChange={({ value }) => { baseDraft.set(value); draftEdited.set(true); baseError.set(""); }}
              submitBehavior="submit"
              onSubmit={() => void applyBase(baseDraft())}
              placeholder="e.g. feat/part-1 or origin/main"
              autoCorrect={false}
              autoCapitalize="none"
              readonly={baseBusy()}
              class="h-6 min-w-0 flex-1 rounded border border-dev-outline bg-dev-field px-1.5 font-mono text-(length:--text-meta) text-dev-foreground placeholder:text-dev-placeholder"
            />
            <Button embedded
              accessibilityLabel={`Save base branch: ${props.repo.repoName}`}
              disabled={baseBusy() || !baseDraft().trim()}
              onPress={() => void applyBase(baseDraft())}
              class="h-6 items-center justify-center rounded bg-dev-link/10 px-2 hover:bg-dev-link/16 disabled:opacity-45"
            >
              <Text class="text-(length:--text-meta) font-medium text-dev-foreground">{baseBusy() ? "…" : "Set"}</Text>
            </Button>
            <Button embedded
              accessibilityLabel={`Cancel base branch: ${props.repo.repoName}`}
              disabled={baseBusy()}
              onPress={closeBaseEditor}
              class="h-6 items-center justify-center rounded px-1.5 hover:bg-dev-glass-hover"
            >
              <Text class="text-(length:--text-meta) text-dev-muted">Cancel</Text>
            </Button>
          </View>
          {baseError() ? (
            <Text role="alert" class={`line-clamp-2 ${mono} text-dev-error`}>{baseError()}</Text>
          ) : null}
        </View>
      )}

      {failed() && (
        <Text class={`line-clamp-2 ${mono} text-dev-error`}>
          {props.repo.checkoutError || "Checkout failed"}
        </Text>
      )}

      <View class="pointer-events-none absolute right-1 top-1 flex-row items-center gap-0.5 rounded-md bg-dev-panel opacity-0 group-hover:pointer-events-auto group-hover:opacity-100 group-focus-within:pointer-events-auto group-focus-within:opacity-100">
        <Button embedded
          accessibilityLabel={`Diff: ${props.repo.repoName}`}
          tooltip={repoActionTooltip("Diff")}
          onPress={() => props.onOpenDiff(props.repo)}
          class="h-5 w-5 items-center justify-center rounded-md hover:bg-dev-glass-hover focus-visible:border-dev-focus"
        >
          <Icon name="code" size={13} />
        </Button>
        <Button embedded
          accessibilityLabel={`Editor: ${props.repo.repoName}`}
          tooltip={repoActionTooltip("Editor")}
          onPress={() => props.onOpenEditor(props.repo)}
          class="h-5 w-5 items-center justify-center rounded-md hover:bg-dev-glass-hover focus-visible:border-dev-focus"
        >
          <Icon name="fileCode" size={13} />
        </Button>
        <Button embedded
          accessibilityLabel={`Terminal: ${props.repo.repoName}`}
          tooltip={repoActionTooltip("Terminal")}
          onPress={() => props.onTerminal(props.repo)}
          class="h-5 w-5 items-center justify-center rounded-md hover:bg-dev-glass-hover focus-visible:border-dev-focus"
        >
          <Icon name="terminal" size={13} />
        </Button>
      </View>
    </View>
  );
}

function foldedThreadSummary(threads: readonly ConversationSummaryDto[]) {
  let running = 0;
  let blocked = 0;
  let approvals = 0;
  let failed = 0;
  let uncertain = 0;
  for (const thread of threads) {
    const { tone } = threadStatusMeta(thread);
    if (thread.activeAttemptStatus === "uncertain") uncertain++;
    else if (tone === "red") failed++;
    else if (thread.blocked) blocked++;
    else if (tone === "amber") approvals++;
    else if (tone === "running" || hasBackgroundWork(thread)) running++;
  }
  return [
    blocked && `${blocked} blocked`,
    approvals && `${approvals} awaiting approval`,
    failed && `${failed} failed`,
    uncertain && `${uncertain} uncertain`,
    running && `${running} running`,
  ].filter(Boolean).join(" · ");
}

function ThreadRow(props: {
  title: string;
  accessibilityLabel: string;
  summary?: ConversationSummaryDto | null;
  selected: boolean;
  cursor: boolean;
  rowRef: (node: ViewRef | undefined) => void;
  provider?: string;
  reviewRepos?: readonly SessionRepoDto[];
  foldedSummary?: string;
  onPress: () => void;
}) {
  const status = computed(() => threadStatusMeta(props.summary));
  const queued = () => props.summary?.queuedCount ?? 0;
  const pills = computed(() => props.reviewRepos
    ? buildReviewRepoPills(props.summary?.pinnedRefsJson, props.reviewRepos)
    : []);
  const stale = () => pills().some((pill) => pill.stale);
  const activity = computed(() => [
    status().tone === "amber" && (props.summary?.blocked ? "Blocked" : "Approval"),
    hasBackgroundWork(props.summary) && "Background",
    queued() && `${queued()} queued`,
  ].filter(Boolean).join(" · "));
  const detail = () => [
    props.provider, status().label, queued() && `${queued()} queued`,
    hasBackgroundWork(props.summary) && status().label !== "Background" && "Background",
    props.foldedSummary, ...pills().map(reviewPillText),
  ].filter(Boolean).join(" · ");

  return (
    <Button embedded
      ref={props.rowRef}
      accessibilityLabel={props.accessibilityLabel}
      accessibilityHint={detail()}
      tooltip={
        <Tooltip class="max-w-80 gap-0.5">
          <Text class="text-xs font-medium text-dev-foreground">{props.title}</Text>
          <Text class="text-xs text-dev-caption">{detail()}</Text>
        </Tooltip>
      }
      selected={props.selected}
      onPress={props.onPress}
      class={`min-h-7 min-w-0 flex-1 justify-center gap-0.5 rounded-md border px-1 py-1 focus-visible:border-dev-focus ${
        props.cursor
          ? "border-dev-cursor bg-dev-cursor-fill"
          : "border-transparent hover:bg-dev-glass-hover selected:bg-dev-row-selected"
      }`}
    >
      <View class="min-w-0 flex-row items-center gap-1.5">
        <View class="w-3 shrink-0 items-center justify-center">
          {status().tone === "running" ? (
            <Spinner size={12} color={status().dotColor} label="Thread running" />
          ) : status().tone === "done" ? (
            <Icon name="check" size={12} color={status().dotColor} />
          ) : status().tone === "red" || status().tone === "amber" ? (
            <Icon name="alert" size={12} color={status().dotColor} />
          ) : (
            <StatusDot color={status().dotColor} />
          )}
        </View>
        <Text class={`min-w-0 flex-1 line-clamp-1 text-xs ${props.selected ? "font-medium text-dev-foreground" : "text-dev-body"}`}>
          {props.title}
        </Text>
        {props.reviewRepos && (
          <Icon name="shield" size={12} color={stale() ? token("dev-caution") : token("dev-subtle")} />
        )}
        {activity() ? (
          <Text class={`max-w-24 shrink line-clamp-1 text-(length:--text-meta) ${status().tone === "amber" || queued() ? "text-dev-caution" : "text-dev-link"}`}>
            {activity()}
          </Text>
        ) : props.provider ? (
          <Text class="max-w-20 shrink line-clamp-1 text-(length:--text-meta) text-dev-caption">{props.provider}</Text>
        ) : null}
      </View>
      {!!props.foldedSummary && (
        <Text class="ml-4 text-(length:--text-meta) text-dev-caption">{props.foldedSummary}</Text>
      )}
    </Button>
  );
}

export function SessionInspector(props: {
  inactive: boolean;
  workspaceId: string;
  session: SessionDto;
  activeRepos: readonly WorkspaceRepoDto[];
  onProjectionChanged: (sessionId: string) => Promise<void>;
  mainSummary?: ConversationSummaryDto | null;
  activeConversationId: string;
  instances: readonly ProviderInstanceDto[];
  lockOwner: (attemptId: string) => LockOwner | undefined;
  overlay: boolean;
  onSelectConversation: (conversationId: string) => void;
  onOpenTask: (taskId: string) => void;
  onNewChild?: () => void;
  taskRevision: number;
  onRunSubtask: (parent: TaskDetailDto, subtask: SubtaskDto) => void;
  onOpenArtifact: (artifact: ArtifactSummaryDto) => void;
  artifactVersion: number;
  onCheckoutRepo: (repoId: string, branch?: string) => Promise<void>;
  onOpenPullRequest?: (pullRequestId: string) => void;
  onOpenRepoDiff: (repo: SessionRepoDto) => void;
  onRepoTerminal: (repo: SessionRepoDto) => void;
  onOpenRepoEditor: (repo: SessionRepoDto) => void;
  onUpdateRepoBase?: (repo: SessionRepoDto, baseRef: string) => Promise<void>;
  onClose: () => void;
}) {
  const checkedOutRepos = computed(() =>
    props.session.repos.filter((repo) => repo.checkoutPhase === "ready" || repo.checkoutPhase === "failed"),
  );
  const availableRepos = () => props.activeRepos.filter((repo) =>
    !props.session.repos.some((entry) => entry.workspaceRepoId === repo.workspaceRepoId && entry.checkoutPhase !== "failed"));
  const editable = () => props.session.summary.cleanupPhase === "active";
  let artifactsSession = "";
  const artifacts = signal<ArtifactSummaryDto[]>([]);
  const artifactError = signal("");
  const checkoutBusy = signal(false);
  const additionalRepo = signal("");
  const branchDraft = signal("");
  const alreadyCheckedOut = (id: string) => checkedOutRepos().some((r) => (r.sourceRepoId || r.workspaceRepoId) === id && r.checkoutPhase === "ready");
  const checkoutError = signal("");
  const linkChoices = signal<TaskSummaryDto[] | null>(null);
  const createOpen = signal(false);
  const taskBusy = signal(false);
  const taskError = signal("");

  effect(() => {
    const workspaceId = props.workspaceId;
    const sessionId = props.session.summary.sessionId;
    props.artifactVersion;
    let current = true;
    if (sessionId !== artifactsSession) artifacts.set([]);
    artifactsSession = sessionId;
    artifactError.set("");
    void ContentHost.listArtifacts({ workspaceId, sessionId }).then(
      (list) => { if (current) artifacts.set(list.filter((entry) => !entry.archived)); },
      (error) => { if (current) artifactError.set(String(error)); },
    );
    return () => { current = false; };
  });

  effect(() => {
    props.session.summary.sessionId;
    additionalRepo.set("");
    checkoutError.set("");
    linkChoices.set(null);
    createOpen.set(false);
    taskError.set("");
  });

  const updateTasks = async (
    update: (workspaceId: string, sessionId: string) => Promise<void>,
    refreshProjection = true,
  ) => {
    if (taskBusy()) return;
    const workspaceId = props.workspaceId;
    const sessionId = props.session.summary.sessionId;
    taskBusy.set(true);
    taskError.set("");
    try {
      await update(workspaceId, sessionId);
      if (refreshProjection) {
        await props.onProjectionChanged(sessionId);
      }
    } catch (error) {
      if (sessionId === props.session.summary.sessionId) taskError.set(String(error));
    } finally {
      taskBusy.set(false);
    }
  };

  const loadTaskChoices = () => updateTasks(async (workspaceId, sessionId) => {
    const choices = await TaskHost.list({ workspaceId });
    if (sessionId === props.session.summary.sessionId) linkChoices.set(choices.filter((task) => !task.parentTaskId));
  }, false);

  const linkTask = (taskId: string) => updateTasks(async (workspaceId, sessionId) => {
    await TaskHost.linkSession({
      workspaceId,
      sessionId,
      taskId,
    });
    linkChoices.set(null);
  });

  const createTask = (title: string, description: string) => updateTasks(async (workspaceId, sessionId) => {
    await TaskHost.create({
      workspaceId,
      title,
      description,
      sessionIds: [sessionId],
    });
    createOpen.set(false);
  });

  const checkout = async (repoId: string, branch = "") => {
    if (checkoutBusy()) return;
    checkoutBusy.set(true);
    checkoutError.set("");
    try {
      await props.onCheckoutRepo(repoId, branch);
      additionalRepo.set("");
    } catch (error) {
      checkoutError.set(String(error));
    } finally {
      checkoutBusy.set(false);
    }
  };


  const collapsed = signal(new Set<SessionInspectorSection>());
  const toggleSection = (section: SessionInspectorSection) => collapsed.update((previous) => {
    const next = new Set(previous);
    if (!next.delete(section)) next.add(section);
    return next;
  });
  // Pointer activation does not always move native focus from a previously open chat.
  const pressSection = (section: SessionInspectorSection) => {
    setActivePane("inspector");
    jumpTo(section);
    toggleSection(section);
  };
  const reposOpen = () => !collapsed().has("repositories");
  const threadsOpen = () => !collapsed().has("threads");
  const artifactsOpen = () => !collapsed().has("artifacts");
  const prsOpen = () => !collapsed().has("prs");
  const tasksOpen = () => !collapsed().has("tasks");
  const expandTasks = () => {
    if (!tasksOpen()) toggleSection("tasks");
  };
  const openTaskLinker = () => {
    expandTasks();
    void loadTaskChoices();
  };
  const openTaskCreator = () => {
    expandTasks();
    taskError.set("");
    createOpen.set(true);
  };
  const hasRepos = () => checkedOutRepos().length > 0;
  const hasPrs = () => props.session.pullRequests.length > 0;
  const hasArtifacts = () => artifacts().length > 0;
  const linkedTasks = computed(() => props.session.linkedTasks.filter((task) =>
    !task.parentTaskId || !props.session.linkedTasks.some((parent) => parent.taskId === task.parentTaskId)));
  const taskDetails = signal<TaskDetailDto[]>([]);
  const taskKey = computed(() => JSON.stringify([props.workspaceId, props.session.summary.sessionId,
    props.taskRevision, linkedTasks().map((task) => task.taskId)]));
  effect(() => {
    taskKey();
    const workspaceId = props.workspaceId;
    let current = true;
    const parents = new Set(untracked(linkedTasks).map((task) => task.parentTaskId || task.taskId));
    void Promise.all([...parents].map((taskId) => TaskHost.get({ workspaceId, taskId }))).then(
      (details) => { if (current) taskDetails.set(details); },
      (error) => { if (current) taskError.set(String(error)); },
    );
    return () => { current = false; };
  });
  const RunSubtask = (item: { parent: TaskDetailDto; subtask: SubtaskDto }) => (
    editable() && item.subtask.status !== "done" ? (
      <Button embedded accessibilityLabel={`Run subtask #${item.subtask.taskNumber} in Child`}
        class="rounded px-1 py-1 hover:bg-dev-glass-hover focus-visible:outline-2 focus-visible:outline-ring"
        onPress={() => props.onRunSubtask(item.parent, item.subtask)}>
        <Text class="text-xs text-dev-link">Run in Child</Text>
      </Button>
    ) : null
  );
  const hasTasks = () => linkedTasks().length > 0;
  const showTasks = () => hasTasks() || linkChoices() !== null || createOpen() || !!taskError();
  // Preserve manual folds while a section remains populated, including during refreshes.
  let previousSession = "";
  let populated = new Set<SessionInspectorSection>();
  effect(() => {
    const id = props.session.summary.sessionId;
    const next = new Set<SessionInspectorSection>(["threads"]);
    if (hasRepos()) next.add("repositories");
    if (hasPrs()) next.add("prs");
    if (hasArtifacts()) next.add("artifacts");
    if (hasTasks()) next.add("tasks");
    const sections: SessionInspectorSection[] = ["threads", "repositories", "prs", "artifacts", "tasks"];
    const changed = sections.filter((section) => id !== previousSession || next.has(section) !== populated.has(section));
    previousSession = id;
    populated = next;
    if (changed.length) collapsed.update((prev) => {
      const result = new Set(prev);
      for (const section of changed) {
        if (next.has(section)) result.delete(section);
        else result.add(section);
      }
      return result;
    });
  });
  const prActions = signal<{ create: () => void; refresh: () => void }>();
  const inspectorActions = computed(() => {
    const items = [];
    const pr = prActions();
    if (!hasPrs() && pr) {
      items.push({ id: "create-pr", label: "Create PR", run: pr.create },
        { id: "refresh", label: "Refresh pull requests", run: pr.refresh });
    }
    if (editable() && !hasTasks() && !taskBusy()) {
      items.push({ id: "link", label: "Link task", run: openTaskLinker },
        { id: "new", label: "Create linked task", run: openTaskCreator });
    }
    if (editable() && !hasRepos() && !checkoutBusy()) {
      for (const repo of availableRepos()) {
        items.push({ id: `checkout:${repo.workspaceRepoId}`, label: `Check out ${repo.repoName}`, run: () => void checkout(repo.workspaceRepoId) });
      }
    }
    return items;
  });
  const branches = computed(() => [...props.session.childConversations, ...props.session.reviewConversations]);
  const mainRowId = () => `thread:${props.session.mainConversationId}`;
  // Reveal the new selection after a jump from a coordination card or the quick switcher.
  const mainExpanded = linkedSignal(() => {
    props.activeConversationId;
    return true;
  });
  const visibleBranches = computed(() => mainExpanded() ? branches() : []);
  const foldedSummary = computed(() => mainExpanded() ? "" : foldedThreadSummary(branches()));
  const toggleMain = () => {
    setActivePane("inspector");
    setCursorByIndex(navItems().findIndex((item) => item.id === mainRowId()));
    mainExpanded.update((open) => !open);
  };

  type InspectorNavItem = {
    id: string;
    section: SessionInspectorSection;
    isHeader?: boolean;
    isOpen?: boolean;
    activate: () => void;
  };

  const navItems = computed<InspectorNavItem[]>(() => {
    const list: InspectorNavItem[] = [];
    list.push({
      id: "section:threads",
      section: "threads",
      isHeader: true,
      isOpen: threadsOpen(),
      activate: () => toggleSection("threads"),
    });
    if (threadsOpen()) {
      list.push({
        id: mainRowId(),
        section: "threads",
        isOpen: true,
        activate: () => props.onSelectConversation(props.session.mainConversationId),
      });
      for (const thread of visibleBranches()) {
        list.push({
          id: `thread:${thread.conversationId}`,
          section: "threads",
          activate: () => props.onSelectConversation(thread.conversationId),
        });
      }
    }
    if (hasRepos()) {
      list.push({
        id: "section:repositories",
        section: "repositories",
        isHeader: true,
        isOpen: reposOpen(),
        activate: () => toggleSection("repositories"),
      });
      if (reposOpen()) {
        for (const repo of checkedOutRepos()) {
          list.push({
            id: `repo:${repo.workspaceRepoId}`,
            section: "repositories",
            isOpen: true,
            activate: () => props.onOpenRepoDiff(repo),
          });
        }
      }
    }
    if (hasPrs()) {
      list.push({
        id: "section:prs",
        section: "prs",
        isHeader: true,
        isOpen: prsOpen(),
        activate: () => toggleSection("prs"),
      });
      if (prsOpen()) {
        for (const pr of props.session.pullRequests) {
          list.push({
            id: `pr:${pr.pullRequestId}`,
            section: "prs",
            isOpen: true,
            activate: () => props.onOpenPullRequest?.(pr.pullRequestId),
          });
        }
      }
    }
    if (hasArtifacts()) {
      list.push({
        id: "section:artifacts",
        section: "artifacts",
        isHeader: true,
        isOpen: artifactsOpen(),
        activate: () => toggleSection("artifacts"),
      });
      if (artifactsOpen()) {
        for (const art of artifacts()) {
          list.push({
            id: `artifact:${art.artifactId}`,
            section: "artifacts",
            isOpen: true,
            activate: () => props.onOpenArtifact(art),
          });
        }
      }
    }
    if (showTasks()) {
      list.push({
        id: "section:tasks",
        section: "tasks",
        isHeader: true,
        isOpen: tasksOpen(),
        activate: () => toggleSection("tasks"),
      });
      if (tasksOpen()) {
        for (const task of linkedTasks()) {
          list.push({
            id: `task:${task.taskId}`,
            section: "tasks",
            isOpen: true,
            activate: () => props.onOpenTask(task.taskId),
          });
        }
      }
    }
    return list;
  });

  const cursorId = signal<string>(getPaneCursor<string>("inspector") ?? "section:threads");
  let inspectorContainerRef: ViewRef | undefined;
  let scrollRef: ScrollRef | undefined;
  let scrollY = 0;
  const rowRefs = new Map<string, ViewRef>();
  const bindRowRef = (id: string) => (node: ViewRef | undefined) => {
    if (node) rowRefs.set(id, node);
    else rowRefs.delete(id);
  };

  const currentItemIndex = () => {
    const list = navItems();
    const idx = list.findIndex((item) => item.id === cursorId());
    return idx >= 0 ? idx : 0;
  };
  const currentItem = () => navItems()[currentItemIndex()];
  const isRowCursor = (id: string) => isPaneFocused("inspector") && currentItem()?.id === id;

  const setCursorByIndex = (nextIndex: number) => {
    const list = navItems();
    if (!list.length) return;
    const clamped = Math.max(0, Math.min(list.length - 1, nextIndex));
    const target = list[clamped];
    cursorId.set(target.id);
    setPaneCursor("inspector", target.id);
    rowRefs.get(target.id)?.reveal({ vertical: "nearest", animated: false });
  };

  const jumpTo = (section: SessionInspectorSection) => {
    const index = navItems().findIndex((item) => item.id === `section:${section}`);
    if (index >= 0) setCursorByIndex(index);
  };

  effect(() => {
    if (props.inactive) return;
    return registerPane({
      itemShortcutLabels: { c: "Threads", p: "PRs", a: "Artifacts" },
      itemActions: { c: () => jumpTo("threads"), p: () => jumpTo("prs"), a: () => jumpTo("artifacts") },
      id: "inspector",
      focusTarget: () => inspectorContainerRef,
      move: (delta) => setCursorByIndex(currentItemIndex() + delta),
      top: () => {
        setCursorByIndex(0);
        scrollY = 0;
        scrollRef?.scrollTo({ y: 0, animated: false });
      },
      bottom: () => {
        setCursorByIndex(navItems().length - 1);
        scrollRef?.scrollToEnd({ animated: false });
      },
      halfPage: (dir) => {
        scrollY = Math.max(0, scrollY + dir * 200);
        scrollRef?.scrollTo({ y: scrollY, animated: false });
      },
      activate: () => currentItem()?.activate(),
      collapse: () => {
        const item = currentItem();
        if (!item) return false;
        if (item.id === mainRowId() && visibleBranches().length) {
          mainExpanded.set(false);
          return true;
        }
        if (item.isHeader && item.isOpen) {
          toggleSection(item.section);
          return true;
        }
        return false;
      },
      expand: () => {
        const item = currentItem();
        if (!item) return false;
        if (item.id === mainRowId() && !mainExpanded()) {
          mainExpanded.set(true);
          return true;
        }
        if (item.isHeader && !item.isOpen) {
          toggleSection(item.section);
          return true;
        }
        return false;
      },
    });
  });

  return (
    <View
      ref={(node) => { inspectorContainerRef = node; }}
      focusable
      accessibilityLabel="Session inspector"
      class={`${props.inactive ? "hidden" : ""} max-w-full ${chromePaneSurfaceClass()} ${props.overlay ? "absolute bottom-0 right-0 top-0 z-20 border-l border-dev-divider" : "relative min-h-0 flex-1"}`}
      style={props.overlay ? { ...overlayPaneGlassStyle(), width: appInspectorWidth.width() } : undefined}
      macos={legacyBackdrop("sidebar")}
      onFocusIn={() => setActivePane("inspector")}
    >
      <PaneFocusRing pane="inspector" />
      <View class="h-[52px] shrink-0 flex-row items-center justify-between px-3">
        <Text class="text-(length:--text-ui) font-semibold text-dev-foreground">Session</Text>
        {props.overlay && <IconButton label="Close inspector" icon="close" iconSize={12} onPress={props.onClose} />}
      </View>
      <Scroll
        ref={(node) => { scrollRef = node; }}
        onScroll={({ offset }) => {
          scrollY = offset.y;
        }}
        class="min-h-0 flex-1 overflow-hidden"
        fadingEdgeLength={{ start: 12 }}
        scrollbar={false} contentClass={inspectorBodyClass}
      >
        <Collapsible
          open={threadsOpen()}
          class={sessionSectionClass}
          content={
            <View class="py-1">
              <View class="flex-row items-center">
                {branches().length > 0 && (
                  <Button embedded iconOnly
                    accessibilityLabel={mainExpanded() ? "Collapse Main threads" : "Expand Main threads"}
                    accessibilityState={{ expanded: mainExpanded() }}
                    class="h-6 w-5 shrink-0 items-center justify-center rounded hover:bg-dev-glass-hover"
                    onPress={toggleMain}
                  >
                    <Icon name={mainExpanded() ? "chevron" : "right"} size={10} color={token("dev-muted")} />
                  </Button>
                )}
                <ThreadRow
                  title="Main"
                  accessibilityLabel="Inspector thread: Main Thread"
                  summary={props.mainSummary}
                  selected={props.activeConversationId === props.session.mainConversationId}
                  cursor={isRowCursor(mainRowId())}
                  rowRef={bindRowRef(mainRowId())}
                  provider={providerBadgeLabel(props.mainSummary?.providerInstanceId, props.instances)?.name}
                  foldedSummary={foldedSummary()}
                  onPress={() => props.onSelectConversation(props.session.mainConversationId)}
                />
              </View>
              <Each of={visibleBranches()} key={(thread) => thread.conversationId}>
                {(thread) => {
                  const review = () => thread().kind === "session_review";
                  const title = () => thread().title || (review() ? "Independent Review" : "Child Thread");
                  const rowId = () => `thread:${thread().conversationId}`;
                  const last = () => thread().conversationId === visibleBranches().at(-1)?.conversationId;
                  return (
                    <View class="flex-row">
                      <View accessibilityElementsHidden class="ml-8 w-2 shrink-0">
                        <View class="flex-1 border-b border-l border-dev-divider" />
                        <View class={`flex-1 ${last() ? "" : "border-l border-dev-divider"}`} />
                      </View>
                      <ThreadRow
                        title={title()}
                        accessibilityLabel={`Inspector ${review() ? "review" : "thread"}: ${title()}`}
                        summary={thread()}
                        selected={props.activeConversationId === thread().conversationId}
                        cursor={isRowCursor(rowId())}
                        rowRef={bindRowRef(rowId())}
                        provider={providerBadgeLabel(thread().providerInstanceId, props.instances)?.name}
                        reviewRepos={review() ? props.session.repos : undefined}
                        onPress={() => props.onSelectConversation(thread().conversationId)}
                      />
                    </View>
                  );
                }}
              </Each>
            </View>
          }
        >
          <View class="h-6 flex-row items-center gap-1">
            <Button embedded
              ref={bindRowRef("section:threads")}
              accessibilityLabel="Threads & Reviews"
              accessibilityState={{ expanded: threadsOpen() }}
              class={`${rowFocus} min-w-0 flex-1 h-6 flex-row items-center gap-1.5 rounded-md border px-1 ${isRowCursor("section:threads") ? "border-dev-cursor bg-dev-cursor-fill" : "border-transparent"}`}
              onPress={() => pressSection("threads")}
            >
              <Icon name={threadsOpen() ? "chevron" : "right"} size={10} color={token("dev-muted")} />
              <Text class="shrink line-clamp-1 text-(length:--text-meta) font-semibold tracking-[0.6px] text-dev-caption">
                Threads
              </Text>
              <Text class={`${mono} shrink-0 text-dev-placeholder`}>{1 + branches().length}</Text>
            </Button>
            {editable() && props.onNewChild && (
              <Button embedded
                accessibilityLabel="New Child Thread"
                onPress={props.onNewChild}
                class="h-5 shrink-0 flex-row items-center gap-0.5 rounded px-1.5 hover:bg-dev-glass-hover focus-visible:border-dev-focus"
              >
                <Icon name="plus" size={10} color={token("dev-muted")} />
                <Text class="text-(length:--text-meta) font-medium text-dev-caption">Child</Text>
              </Button>
            )}
            {inspectorActions().length > 0 && (
              <MenuButton accessibilityLabel="Inspector actions" class="h-5 w-5 items-center justify-center rounded hover:bg-dev-glass-hover"
                items={inspectorActions().map(({ id, label }) => ({ id, label }))}
                onSelect={({ id }) => inspectorActions().find((item) => item.id === id)?.run()}>
                <Icon name="more" size={13} />
              </MenuButton>
            )}
          </View>
        </Collapsible>
        {hasRepos() && (
          <Collapsible
            open={reposOpen()}
            class={sessionSectionClass}
            content={
              <View class="gap-0.5 py-1">
                <Each of={checkedOutRepos()} key={(repo) => repo.workspaceRepoId}>
                  {(repo) => (
                    <RepoCard
                      repo={repo()}
                      sourceName={props.activeRepos.find((r) => r.workspaceRepoId === repo().sourceRepoId)?.repoName}
                      owner={repo().writeLockAttemptId ? props.lockOwner(repo().writeLockAttemptId) : undefined}
                      instances={props.instances}
                      editable={editable()}
                      cursor={isRowCursor(`repo:${repo().workspaceRepoId}`)}
                      rowRef={bindRowRef(`repo:${repo().workspaceRepoId}`)}
                      clipRef={() => inspectorContainerRef}
                      onOpenDiff={props.onOpenRepoDiff}
                      onTerminal={props.onRepoTerminal}
                      onOpenEditor={props.onOpenRepoEditor}
                      onUpdateBase={props.onUpdateRepoBase}
                    />
                  )}
                </Each>
              </View>
            }
          >
            <View class="h-6 flex-row items-center gap-1">
              <Button embedded
                ref={bindRowRef("section:repositories")}
                accessibilityLabel="Repositories"
                accessibilityState={{ expanded: reposOpen() }}
                class={`${rowFocus} min-w-0 flex-1 h-6 flex-row items-center gap-1.5 rounded-md border px-1 ${isRowCursor("section:repositories") ? "border-dev-cursor bg-dev-cursor-fill" : "border-transparent"}`}
                onPress={() => pressSection("repositories")}
              >
                <Icon name={reposOpen() ? "chevron" : "right"} size={10} color={token("dev-muted")} />
                <Text class="shrink line-clamp-1 text-(length:--text-meta) font-semibold tracking-[0.6px] text-dev-caption">
                  Repositories
                </Text>
                <Text class={`${mono} shrink-0 text-dev-placeholder`}>
                  {checkedOutRepos().length}
                </Text>
              </Button>
              {editable() && props.activeRepos.length > 0 && (
                <MenuButton
                  accessibilityLabel="Check out repo"
                  disabled={checkoutBusy()}
                  class="h-5 flex-row items-center gap-1 rounded px-1.5 hover:bg-dev-glass-hover"
                  items={props.activeRepos.map((repo) => ({ id: repo.workspaceRepoId,
                    label: alreadyCheckedOut(repo.workspaceRepoId) ? `${repo.repoName} · New branch…` : repo.repoName }))}
                  onSelect={({ id }) => {
                    checkoutError.set("");
                    branchDraft.set("");
                    if (alreadyCheckedOut(id)) additionalRepo.set(id);
                    else void checkout(id);
                  }}
                >
                  <Icon name="plus" size={10} />
                  <Text class="text-xs text-dev-caption">{checkoutBusy() ? "Checking out…" : "Check out"}</Text>
                </MenuButton>
              )}
            </View>
          </Collapsible>
        )}
        {!!additionalRepo() && editable() && (
          <View class="flex-row items-center gap-1 px-2 py-1">
            <Input autoFocus accessibilityLabel="New checkout branch" placeholder="New branch name"
              value={branchDraft()} onChange={({ value }) => branchDraft.set(value)}
              autoCorrect={false} autoCapitalize="none" readonly={checkoutBusy()} submitBehavior="submit"
              onSubmit={() => { if (branchDraft().trim()) void checkout(additionalRepo(), branchDraft().trim()); }}
              class="h-6 min-w-0 flex-1 rounded border border-dev-outline bg-dev-field px-1.5 font-mono text-(length:--text-meta) text-dev-foreground" />
            <Button embedded accessibilityLabel="Create checkout" disabled={checkoutBusy() || !branchDraft().trim()}
              onPress={() => void checkout(additionalRepo(), branchDraft().trim())} class="h-6 justify-center rounded px-1 hover:bg-dev-glass-hover">
              <Text class="text-xs text-dev-link">Check out</Text>
            </Button>
            <Button embedded accessibilityLabel="Cancel checkout" disabled={checkoutBusy()} onPress={() => { additionalRepo.set(""); checkoutError.set(""); }}
              class="h-6 justify-center rounded px-1 hover:bg-dev-glass-hover">
              <Text class="text-xs text-dev-caption">Cancel</Text>
            </Button>
          </View>
        )}
        {!!checkoutError() && <Text role="alert" class="px-2 text-xs text-dev-error">{checkoutError()}</Text>}
        <SessionPullRequests
          onActions={prActions.set}
          workspaceId={props.workspaceId}
          session={props.session}
          activeRepos={props.activeRepos}
          open={prsOpen()}
          headerCursor={isRowCursor("section:prs")}
          headerRef={bindRowRef("section:prs")}
          activePrCursorId={isPaneFocused("inspector") && currentItem()?.id.startsWith("pr:") ? currentItem()!.id.slice(3) : ""}
          bindPrRowRef={(prId) => bindRowRef(`pr:${prId}`)}
          clipRef={() => inspectorContainerRef}
          onToggle={() => pressSection("prs")}
          onOpenReview={props.onOpenPullRequest}
          onProjectionChanged={props.onProjectionChanged}
        />
        {!!artifactError() && <Text role="alert" class="px-2 text-xs text-dev-error">{artifactError()}</Text>}
        {hasArtifacts() && (
          <Collapsible
            open={artifactsOpen()}
            class={sessionSectionClass}
            content={
              <View class="gap-0.5 py-1">
                {artifacts().map((art) => (
                  <ArtifactInspectorRow
                    artifact={art}
                    detail={artifactFormat(art.mimeType)}
                    cursor={isRowCursor(`artifact:${art.artifactId}`)}
                    rowRef={bindRowRef(`artifact:${art.artifactId}`)}
                    clipRef={() => inspectorContainerRef}
                    onOpen={() => props.onOpenArtifact(art)}
                  />
                ))}
              </View>
            }
          >
            <Button embedded
              ref={bindRowRef("section:artifacts")}
              accessibilityLabel="Artifacts"
              accessibilityState={{ expanded: artifactsOpen() }}
              class={`${rowFocus} h-6 flex-row items-center gap-1.5 rounded-md border px-1 ${isRowCursor("section:artifacts") ? "border-dev-cursor bg-dev-cursor-fill" : "border-transparent"}`}
              onPress={() => pressSection("artifacts")}
            >
              <Icon name={artifactsOpen() ? "chevron" : "right"} size={10} color={token("dev-muted")} />
              <Text class="shrink line-clamp-1 text-(length:--text-meta) font-semibold tracking-[0.6px] text-dev-caption">
                Artifacts
              </Text>
              <Text class={`${mono} shrink-0 text-dev-placeholder`}>{artifacts().length}</Text>
            </Button>
          </Collapsible>
        )}
        {showTasks() && (
          <Collapsible
            open={tasksOpen()}
            class={sessionSectionClass}
            content={
              <View class="gap-1 pt-1">
                {linkChoices() !== null && (
                  <View class="gap-1 rounded-md border border-dev-divider p-1">
                    {(linkChoices() ?? []).filter((task) => !props.session.linkedTasks.some((entry) => entry.taskId === task.taskId)).map((task) => (
                      <Button accessibilityLabel={`Link task #${task.taskNumber}`} embedded disabled={taskBusy()} onPress={() => void linkTask(task.taskId)} class="rounded px-1 py-1 hover:bg-dev-glass-hover">
                        <Text class={rowText}>#{task.taskNumber} {task.title}</Text>
                      </Button>
                    ))}
                    {(linkChoices() ?? []).every((task) => props.session.linkedTasks.some((entry) => entry.taskId === task.taskId)) && (
                      <Text class="p-1 text-xs text-dev-muted">No other active tasks.</Text>
                    )}
                    <Button accessibilityLabel="Close" embedded onPress={() => linkChoices.set(null)} class="rounded px-1 py-1 hover:bg-dev-glass-hover">
                      <Text class="text-xs text-dev-muted">Close</Text>
                    </Button>
                  </View>
                )}
                {createOpen() && <CreateTaskDialog workspaceId={props.workspaceId} busy={taskBusy()} error={taskError()}
                  onCancel={() => createOpen.set(false)} onCreate={createTask} />}
                {!!taskError() && <Text role="alert" class="text-xs text-dev-error">{taskError()}</Text>}
                {linkedTasks().map((task) => {
                  const status = taskStateToLabel(task.status);
                  return (
                    <View>
                      <View ref={bindRowRef(`task:${task.taskId}`)}
                        class={`group min-w-0 flex-row items-center gap-1.5 rounded border px-1 py-0.5 ${isRowCursor(`task:${task.taskId}`) ? "border-dev-cursor bg-dev-cursor-fill" : "border-transparent"}`}>
                        <Button embedded class="min-w-0 flex-1 flex-row items-center gap-1.5 rounded px-1 py-0.5 hover:bg-dev-glass-hover"
                          accessibilityLabel={`Open linked task #${task.taskNumber}`} onPress={() => props.onOpenTask(task.taskId)}>
                          <Icon name={status === "Done" ? "checkCircle" : "circle"} size={13} color={taskStatusColors[status]} />
                          <Text class={rowText} style={status === "Done" ? { textDecorationLine: "line-through", color: token("dev-caption") } : undefined}>#{task.taskNumber} {task.title}</Text>
                        </Button>
                        {task.parentTaskId && taskDetails().filter((parent) => parent.summary.taskId === task.parentTaskId)
                          .map((parent) => parent.subtasks.filter((subtask) => subtask.taskId === task.taskId)
                            .map((subtask) => <RunSubtask parent={parent} subtask={subtask} />))}
                        {editable() && <IconButton
                          class="h-5 w-5 opacity-0 group-hover:opacity-100 group-focus-within:opacity-100"
                          label={`Unlink task #${task.taskNumber}`}
                          icon="close"
                          iconSize={10}
                          disabled={taskBusy()}
                          onPress={() => void updateTasks((workspaceId, sessionId) =>
                            TaskHost.unlinkSession({
                              workspaceId,
                              sessionId,
                              taskId: task.taskId,
                            }))}
                        />}
                      </View>
                      {taskDetails().filter((detail) => detail.summary.taskId === task.taskId).map((parent) =>
                        parent.subtasks.map((subtask) => (
                          <View class="min-w-0 flex-row items-center gap-1 pl-4">
                            <Button embedded class="min-w-0 flex-1 rounded px-1 py-1 hover:bg-dev-glass-hover"
                              accessibilityLabel={`Open subtask #${subtask.taskNumber}`} onPress={() => props.onOpenTask(subtask.taskId)}>
                              <Text class={rowText}>#{subtask.taskNumber} {subtask.title}</Text>
                            </Button>
                            <RunSubtask parent={parent} subtask={subtask} />
                          </View>
                        )))}
                    </View>
                  );
                })}
              </View>
            }
          >
            <View class="h-6 flex-row items-center gap-1">
              <Button embedded
                ref={bindRowRef("section:tasks")}
                accessibilityLabel="Tasks"
                accessibilityState={{ expanded: tasksOpen() }}
                class={`${rowFocus} min-w-0 flex-1 h-6 flex-row items-center gap-1.5 rounded-md border px-1 ${isRowCursor("section:tasks") ? "border-dev-cursor bg-dev-cursor-fill" : "border-transparent"}`}
                onPress={() => pressSection("tasks")}
              >
                <Icon name={tasksOpen() ? "chevron" : "right"} size={10} color={token("dev-muted")} />
                <Text class="shrink line-clamp-1 text-(length:--text-meta) font-semibold tracking-[0.6px] text-dev-caption">
                  Tasks
                </Text>
                <Text class={`${mono} shrink-0 text-dev-placeholder`}>{linkedTasks().length}</Text>
              </Button>
              {editable() && (
                <>
                  <Button embedded accessibilityLabel="Link Task" disabled={taskBusy()} onPress={openTaskLinker} class="rounded px-1.5 py-1 hover:bg-dev-glass-hover">
                    <View class="flex-row items-center gap-1"><Icon name="link" size={10} /><Text class="text-(length:--text-meta) text-dev-caption">Link</Text></View>
                  </Button>
                  <Button embedded accessibilityLabel="Create linked task" disabled={taskBusy()} onPress={openTaskCreator} class="rounded px-1.5 py-1 hover:bg-dev-glass-hover">
                    <Text class="text-(length:--text-meta) text-dev-caption">+ New</Text>
                  </Button>
                </>
              )}
            </View>
          </Collapsible>
        )}
      </Scroll>
    </View>
  );
}
