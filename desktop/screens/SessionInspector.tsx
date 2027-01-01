import { formatBranchRef, taskStateToLabel, taskStatusColors } from "./hostUtils";
import { token, Scroll, View, computed, effect, untracked, keymap, linkedSignal, signal, type ScrollRef, type ViewRef } from "nsh";
import { checkoutGroups, visibleCheckoutRows, type CheckoutGroup, type CheckoutRow } from "./checkoutTree";
import { CreateTaskDialog } from "./CreateTaskDialog";
import { Input, Text } from "./fontScale";
import { Collapsible } from "nsh/base";
import { MenuButton, Button, Tooltip } from "../ui";
import {
  ContentHost,
  TaskHost,
  type AgentSessionDto,
  type CheckoutRepoInputDto,
  type TaskSummaryDto,
  type TaskDetailDto,
  type TaskPullRequestLinkDto,
  type SubtaskDto,
  type ArtifactSummaryDto,
  type ConversationSummaryDto,
  type ProviderInstanceDto,
  type SessionDto,
  type SessionRepoDto,
  type WorkspaceRepoDto,
} from "devcroft/native";
import { artifactFileKind, artifactFormat } from "./ArtifactView";
import { FileIcon } from "./FileIcon";
import { ProviderIcon } from "./BrandIcons";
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
  artifact: ArtifactSummaryDto;
  cursor?: boolean;
  rowRef?: (node: ViewRef | undefined) => void;
  onOpen: () => void;
}) {
  return (
    <Button embedded
      ref={props.rowRef}
      accessibilityLabel={props.artifact.title}
      accessibilityHint={`Open revision ${props.artifact.latestRev} · ${artifactFormat(props.artifact.mimeType)}`}
      class={`min-h-7 min-w-0 flex-row items-center gap-1.5 rounded-md border px-1 py-1 focus-visible:border-dev-focus ${
        props.cursor
          ? "border-dev-cursor bg-dev-cursor-fill"
          : "border-transparent hover:bg-dev-glass-hover"
      }`}
      onPress={props.onOpen}
    >
      <FileIcon kind={artifactFileKind(props.artifact.mimeType)} />
      <Text class="min-w-0 flex-1 line-clamp-1 text-xs text-dev-body">{props.artifact.title}</Text>
      <Text class={`${mono} shrink-0 text-dev-placeholder`}>v{props.artifact.latestRev}</Text>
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

const repoActions = "pointer-events-none absolute right-1 flex-row items-center gap-0.5 rounded-md bg-dev-panel opacity-0 group-hover:pointer-events-auto group-hover:opacity-100 group-focus-within:pointer-events-auto group-focus-within:opacity-100";
const repoActionButton = "h-5 w-5 items-center justify-center rounded-md hover:bg-dev-glass-hover focus-visible:border-dev-focus";

function repoActionTooltip(label: string) {
  return (
    <Tooltip delay={250} class="max-w-[280px] rounded-md border border-dev-outline bg-dev-card px-1.5 py-1">
      <Text class="line-clamp-3 text-xs text-dev-foreground">{label}</Text>
    </Tooltip>
  );
}

type LockOwner = Pick<AgentSessionDto, "title" | "providerInstanceId" | "status">;

function CheckoutGuides(props: { row: CheckoutRow; indent: number }) {
  return (
    <View accessibilityElementsHidden class="flex-row">
      {props.row.guides.map((continues, index) => (
        <View class="shrink-0" style={{ width: props.indent }}>
          {!props.row.straight && index === props.row.guides.length - 1 ? (
            <View class="relative left-2 flex-1">
              <View class={`${props.row.repo ? "h-4" : "h-3"} border-b border-l border-dev-muted/50`} style={{ width: Math.max(1, props.indent - 8) }} />
              {continues && <View class="flex-1 border-l border-dev-muted/50" />}
            </View>
          ) : continues ? <View class="relative left-2 flex-1 border-l border-dev-muted/50" /> : null}
        </View>
      ))}
      {props.row.straight && (
        <View class={`absolute left-full ml-2 top-0 border-l border-dev-muted/50 ${props.row.repo ? "h-2" : "h-1.5"}`} />
      )}
      {props.row.hasChildren && (
        <View testID={!props.row.straight && props.row.guides.length === 0 ? "checkout-root-guide" : undefined}
          class={`absolute left-full ml-2 bottom-0 border-l border-dev-muted/50 ${props.row.repo ? "top-6" : "h-1.5"}`} />
      )}
    </View>
  );
}

type BranchTool = "terminal" | "editor";

function PrActions(props: {
  pr: TaskPullRequestLinkDto;
  disabled: boolean;
  onReview: () => void;
  onTool: (tool: BranchTool) => void;
  current?: boolean;
}) {
  const hint = (label: string) => props.current ? label : `Switch to ${props.pr.headRef} and open ${label}`;
  return (
    <View class="flex-row items-center gap-0.5">
      <Button embedded accessibilityLabel={`Review: PR #${props.pr.prNumber}`}
        tooltip={repoActionTooltip(`Review PR #${props.pr.prNumber} in Devcroft`)}
        onPress={props.onReview} class={repoActionButton}>
        <Icon name="branch" size={13} />
      </Button>
      <Button embedded accessibilityLabel={`Terminal: PR #${props.pr.prNumber}`}
        accessibilityHint={hint("Terminal")} tooltip={repoActionTooltip(hint("Terminal"))}
        disabled={props.disabled} onPress={() => props.onTool("terminal")} class={repoActionButton}>
        <Icon name="terminal" size={13} />
      </Button>
      <Button embedded accessibilityLabel={`Editor: PR #${props.pr.prNumber}`}
        accessibilityHint={hint("Editor")} tooltip={repoActionTooltip(hint("Editor"))}
        disabled={props.disabled} onPress={() => props.onTool("editor")} class={repoActionButton}>
        <Icon name="fileCode" size={13} />
      </Button>
    </View>
  );
}

function CheckoutCard(props: {
  owner?: LockOwner;
  instances: readonly ProviderInstanceDto[];
  repo: SessionRepoDto;
  branch: string;
  pr?: CheckoutRow["pr"];
  onReview: () => void;
  onPrTool: (tool: BranchTool) => void;
  busy: boolean;
  editable: boolean;
  cursor?: boolean;
  rowRef?: (node: ViewRef | undefined) => void;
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
  const merged = () => props.pr?.state.toLowerCase() === "merged";
  const branchDetail = () => {
    const pr = props.pr;
    const status = failed() ? "Checkout failed" : "Checked out";
    return pr ? `${status} · #${pr.prNumber} ${pr.state}` : status;
  };
  const rawBaseRef = () => props.repo.baseRef.trim();
  const baseLabel = () => formatBranchRef(props.repo.baseRef) || "main";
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
      accessibilityHint={`${props.branch} based on ${props.repo.diffBaseRef || baseLabel()} · ${branchDetail()}`}
      class={`group relative min-w-0 flex-1 rounded-md ${
        props.cursor
          ? "bg-dev-cursor-fill"
          : "hover:bg-dev-glass-hover"
      }`}
    >
      <View class="h-8 min-w-0 flex-row items-center gap-1.5 pr-2">
        {props.repo.writeLockAttemptId ? (
          <View
            accessibilityLabel={`Write lock: ${props.repo.repoName}`}
            accessibilityHint={`${lockTitle()} ${lockDetail()}`.trim()}
            class="h-4 w-4 shrink-0 items-center justify-center rounded-full bg-dev-caution/10 hover:bg-dev-caution/16"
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
          <View
            accessibilityLabel={`${branchDetail()} · ${props.branch}`}
            class={`h-4 w-4 shrink-0 items-center justify-center rounded-full ${failed() ? "" : merged() ? "bg-dev-violet/10" : "bg-dev-link/10"}`}
          >
            <Icon name={failed() ? "alert" : "branch"}
              color={failed() ? token("dev-negative") : merged() ? token("dev-violet") : token("dev-link")} size={12} />
          </View>
        )}
        <View class="min-w-0 flex-1" tooltip={repoActionTooltip(`${props.repo.diffBaseRef || rawBaseRef() || "main"} → ${props.branch} · ${branchDetail()}`)}>
          <Text class={`${mono} font-medium line-clamp-1 text-dev-foreground`} style={{ textOverflow: "ellipsis-middle" }}>{props.branch}</Text>
        </View>
        <View class="shrink-0 flex-row items-center gap-1 group-hover:min-w-20 group-focus-within:min-w-20 group-hover:opacity-0 group-focus-within:opacity-0">
          {props.pr && <Text class={`${mono} ${merged() ? "text-dev-violet" : "text-dev-muted"}`}>#{props.pr.prNumber}</Text>}
          {!props.pr && props.repo.linesAdded > 0 && <Text class={`${mono} text-dev-positive`}>+{props.repo.linesAdded}</Text>}
          {!props.pr && props.repo.linesDeleted > 0 && <Text class={`${mono} text-dev-negative`}>-{props.repo.linesDeleted}</Text>}
        </View>
      </View>

      {editingBase() && (
        <View class="mb-1 ml-4 gap-1.5 rounded-md border border-dev-link/35 bg-dev-panel p-1.5">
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
        <Text class={`ml-4 line-clamp-2 ${mono} text-dev-error`}>
          {props.repo.checkoutError || "Checkout failed"}
        </Text>
      )}

      <View class={`${repoActions} top-1.5`}>
        {props.pr ? (
          <PrActions pr={props.pr} current disabled={!props.editable || failed() || props.busy}
            onReview={props.onReview} onTool={props.onPrTool} />
        ) : (
          <View class="flex-row items-center gap-0.5">
            {props.editable && !failed() && props.onUpdateBase && (
              <Button embedded
                accessibilityLabel={`Base branch: ${props.repo.repoName}`}
                accessibilityHint={`Change diff and PR base from ${baseLabel()}`}
                tooltip={repoActionTooltip(`Change base (${baseLabel()})`)}
                onPress={openBaseEditor}
                class={repoActionButton}
              >
                <Icon name="branch" size={13} />
              </Button>
            )}
            <Button embedded
              accessibilityLabel={`Diff: ${props.repo.repoName}`}
              tooltip={repoActionTooltip("Diff")}
              onPress={() => props.onOpenDiff(props.repo)}
              class={repoActionButton}
            >
              <Icon name="code" size={13} />
            </Button>
            <Button embedded
              accessibilityLabel={`Editor: ${props.repo.repoName}`}
              tooltip={repoActionTooltip("Editor")}
              onPress={() => props.onOpenEditor(props.repo)}
              class={repoActionButton}
            >
              <Icon name="fileCode" size={13} />
            </Button>
            <Button embedded
              accessibilityLabel={`Terminal: ${props.repo.repoName}`}
              tooltip={repoActionTooltip("Terminal")}
              onPress={() => props.onTerminal(props.repo)}
              class={repoActionButton}
            >
              <Icon name="terminal" size={13} />
            </Button>
          </View>
        )}
      </View>
    </View>
  );
}

function ThreadRow(props: {
  title: string;
  accessibilityLabel: string;
  summary?: ConversationSummaryDto | null;
  selected: boolean;
  cursor: boolean;
  rowRef: (node: ViewRef | undefined) => void;
  instances: readonly ProviderInstanceDto[];
  reviewRepos?: readonly SessionRepoDto[];
  onPress: () => void;
}) {
  const status = computed(() => threadStatusMeta(props.summary));
  const badge = computed(() => providerBadgeLabel(props.summary?.providerInstanceId, props.instances));
  const queued = () => props.summary?.queuedCount ?? 0;
  const pills = computed(() => props.reviewRepos
    ? buildReviewRepoPills(props.summary?.pinnedRefsJson, props.reviewRepos)
    : []);
  const activity = computed(() => [
    status().tone === "amber" && (props.summary?.blocked ? "Blocked" : "Approval"),
    hasBackgroundWork(props.summary) && "Background",
    queued() && `${queued()} queued`,
  ].filter(Boolean).join(" · "));
  const detail = () => [
    badge()?.name, status().label, queued() && `${queued()} queued`,
    hasBackgroundWork(props.summary) && status().label !== "Background" && "Background",
    ...pills().map(reviewPillText),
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
      class={`group min-h-7 min-w-0 flex-1 justify-center rounded-md border px-1 py-1 focus-visible:border-dev-focus ${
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
        {activity() ? (
          <Text class={`max-w-24 shrink line-clamp-1 text-(length:--text-meta) ${status().tone === "amber" || queued() ? "text-dev-caution" : "text-dev-link"}`}>
            {activity()}
          </Text>
        ) : badge() ? (
          <View testID="thread-provider-icon" class={`shrink-0 ${props.selected ? "opacity-100" : "opacity-45 group-hover:opacity-100"}`}>
            <ProviderIcon provider={badge()!.provider} size={12} />
          </View>
        ) : null}
      </View>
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
  taskRevision: number;
  onRunSubtask: (parent: TaskDetailDto, subtask: SubtaskDto) => void;
  onOpenArtifact: (artifact: ArtifactSummaryDto) => void;
  artifactVersion: number;
  onCheckoutRepo: (spec: CheckoutRepoInputDto) => Promise<void>;
  onOpenPullRequest?: (pullRequestId: string) => void;
  onOpenPrBranchTool: (pr: TaskPullRequestLinkDto, tool: BranchTool, checkoutId?: string) => Promise<void>;
  onOpenRepoDiff: (repo: SessionRepoDto) => void;
  onRepoTerminal: (repo: SessionRepoDto) => void;
  onOpenRepoEditor: (repo: SessionRepoDto) => void;
  onUpdateRepoBase?: (repo: SessionRepoDto, baseRef: string) => Promise<void>;
  onClose: () => void;
}) {
  const checkedOutRepos = computed(() =>
    props.session.repos.filter((repo) => repo.checkoutPhase === "ready" || repo.checkoutPhase === "failed"),
  );
  const trees = computed(() => checkoutGroups(checkedOutRepos(), props.activeRepos, props.session.pullRequests));
  const sessionId = computed(() => props.session.summary.sessionId);
  const toggledRows = linkedSignal(() => {
    sessionId();
    return new Set<string>();
  });
  const groups = computed(() => trees().map((tree) => ({
    ...tree, rows: visibleCheckoutRows(tree.rows, toggledRows()),
  })));
  const toggleRow = (id: string) => toggledRows.update((previous) => {
    const next = new Set(previous);
    if (!next.delete(id)) next.add(id);
    return next;
  });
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

  const canContinue = (id: string) => editable() && props.activeRepos.some((repo) => repo.workspaceRepoId === id);
  const runCheckout = async (action: () => Promise<void>) => {
    if (checkoutBusy()) return;
    checkoutBusy.set(true);
    checkoutError.set("");
    try {
      await action();
      additionalRepo.set("");
    } catch (error) {
      checkoutError.set(error instanceof Error ? error.message : String(error));
    } finally {
      checkoutBusy.set(false);
    }
  };

  const checkout = (repoId: string, branch = "", local = false) => runCheckout(() =>
    props.onCheckoutRepo({
      workspaceRepoId: repoId, baseRef: "", branchName: branch,
      ...(local ? { continueBranch: true, sourceSessionId: sessionId() } : {}),
    }));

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
  const hasRepos = () => trees().length > 0;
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
  const branches = computed(() =>
    [...props.session.childConversations, ...props.session.reviewConversations]
      .sort((a, b) => a.createdAtMs - b.createdAtMs)
  );
  const mainRowId = () => `thread:${props.session.mainConversationId}`;

  type InspectorNavItem = {
    id: string;
    isOpen?: boolean;
    activate: () => void;
  };

  const navItems = computed<InspectorNavItem[]>(() => {
    const list: InspectorNavItem[] = [];
    list.push({
      id: "section:threads",
      isOpen: threadsOpen(),
      activate: () => toggleSection("threads"),
    });
    if (threadsOpen()) {
      list.push({
        id: mainRowId(),
        activate: () => props.onSelectConversation(props.session.mainConversationId),
      });
      for (const thread of branches()) {
        list.push({
          id: `thread:${thread.conversationId}`,
          activate: () => props.onSelectConversation(thread.conversationId),
        });
      }
    }
    if (hasRepos()) {
      list.push({
        id: "section:repositories",
        isOpen: reposOpen(),
        activate: () => toggleSection("repositories"),
      });
      if (reposOpen()) {
        for (const group of groups()) {
          const open = !toggledRows().has(`source:${group.id}`);
          list.push({
            id: `source:${group.id}`,
            isOpen: open,
            activate: () => toggleRow(`source:${group.id}`),
          });
          if (!open) continue;
          for (const row of group.rows) {
            const { repo, pr } = row;
            if (pr) list.push({ id: row.id, activate: () => props.onOpenPullRequest?.(pr.pullRequestId) });
            else if (repo) list.push({ id: row.id, activate: () => props.onOpenRepoDiff(repo) });
            else if (row.foldedCount) list.push({
              id: row.id, isOpen: toggledRows().has(row.id), activate: () => toggleRow(row.id),
            });
            else if (row.local && canContinue(group.id)) list.push({
              id: row.id, activate: () => void checkout(group.id, row.label, true),
            });
          }
        }
      }
    }
    if (hasPrs()) {
      list.push({
        id: "section:prs",
        isOpen: prsOpen(),
        activate: () => toggleSection("prs"),
      });
      if (prsOpen()) {
        for (const pr of props.session.pullRequests) {
          list.push({
            id: `pr:${pr.pullRequestId}`,
            activate: () => props.onOpenPullRequest?.(pr.pullRequestId),
          });
        }
      }
    }
    if (hasArtifacts()) {
      list.push({
        id: "section:artifacts",
        isOpen: artifactsOpen(),
        activate: () => toggleSection("artifacts"),
      });
      if (artifactsOpen()) {
        for (const art of artifacts()) {
          list.push({
            id: `artifact:${art.artifactId}`,
            activate: () => props.onOpenArtifact(art),
          });
        }
      }
    }
    if (showTasks()) {
      list.push({
        id: "section:tasks",
        isOpen: tasksOpen(),
        activate: () => toggleSection("tasks"),
      });
      if (tasksOpen()) {
        for (const task of linkedTasks()) {
          list.push({
            id: `task:${task.taskId}`,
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
        if (item?.isOpen === true) {
          item.activate();
          return true;
        }
        return false;
      },
      expand: () => {
        const item = currentItem();
        if (item?.isOpen === false) {
          item.activate();
          return true;
        }
        return false;
      },
    });
  });

  function pressDisclosure(id: string) {
    setActivePane("inspector");
    setCursorByIndex(navItems().findIndex((item) => item.id === id));
    toggleRow(id);
  }

  function RepositoryGroup(item: { value: CheckoutGroup }) {
    const group = () => item.value;
    // Keep room for branch names and actions when a stack is several levels deep.
    const indent = computed(() => {
      const depth = Math.max(1, ...group().rows.map((row) => row.guides.length));
      return Math.min(16, 64 / depth);
    });
    const headerId = () => `source:${group().id}`;
    const open = () => !toggledRows().has(headerId());
    return (
      <View accessibilityLabel={`Repository: ${group().name}`}>
        <Button embedded
          ref={bindRowRef(headerId())}
          accessibilityLabel={`Branches: ${group().name}`}
          accessibilityState={{ expanded: open() }}
          class={`${rowFocus} h-7 flex-row items-center gap-1.5 rounded-md border px-1 ${isRowCursor(headerId()) ? "border-dev-cursor bg-dev-cursor-fill" : "border-transparent"}`}
          onPress={() => pressDisclosure(headerId())}
        >
          <Icon name={open() ? "chevron" : "right"} size={10} color={token("dev-muted")} />
          <View testID="repository-folder" class="shrink-0">
            <Icon name="folder" size={14} color={token("dev-muted")} />
          </View>
          <Text class={`${rowText} font-medium`}>{group().name}</Text>
          <Text class="shrink-0 text-(length:--text-meta) text-dev-subtle">
            {group().count} {group().count === 1 ? "branch" : "branches"}
          </Text>
        </Button>
        {open() && (
          <Each of={group().rows} key={(row) => row.id}>
            {(row) => {
              const repo = () => row().repo!;
              const pr = () => row().pr!;
              const merged = () => pr().state.toLowerCase() === "merged";
              const expanded = () => toggledRows().has(row().id);
              const review = () => props.onOpenPullRequest?.(pr().pullRequestId);
              const continueBranch = () => void checkout(group().id, row().label, true);
              const openTool = (tool: BranchTool) => void runCheckout(() =>
                props.onOpenPrBranchTool(pr(), tool, row().repo?.workspaceRepoId));
              return (
                <View class="min-w-0 flex-row pl-5">
                  <CheckoutGuides row={row()} indent={indent()} />
                  {row().repo ? (
                    <CheckoutCard
                      repo={repo()}
                      branch={row().label}
                      pr={row().pr}
                      onReview={review}
                      onPrTool={openTool}
                      busy={checkoutBusy()}
                      owner={repo().writeLockAttemptId ? props.lockOwner(repo().writeLockAttemptId) : undefined}
                      instances={props.instances}
                      editable={editable()}
                      cursor={isRowCursor(row().id)}
                      rowRef={bindRowRef(row().id)}
                      onOpenDiff={props.onOpenRepoDiff}
                      onTerminal={props.onRepoTerminal}
                      onOpenEditor={props.onOpenRepoEditor}
                      onUpdateBase={props.onUpdateRepoBase}
                    />
                  ) : row().foldedCount ? (
                    <Button embedded
                      ref={bindRowRef(row().id)}
                      accessibilityLabel={`Stacked PRs: ${row().label}`}
                      accessibilityState={{ expanded: expanded() }}
                      class={`h-6 min-w-0 flex-1 flex-row items-center gap-1.5 rounded-md ${isRowCursor(row().id) ? "bg-dev-cursor-fill" : ""}`}
                      onPress={() => pressDisclosure(row().id)}
                    >
                      <View class="w-4 items-center">
                        <Icon name={expanded() ? "chevron" : "right"} size={10} color={token("dev-muted")} />
                      </View>
                      <Text class="text-(length:--text-meta) text-dev-caption">
                        {expanded() ? `Hide ${row().foldedCount} PRs` : `Show ${row().label}`}
                      </Text>
                    </Button>
                  ) : row().pr || (row().local && canContinue(group().id)) ? (
                    <View class="group relative min-w-0 flex-1">
                      <Button embedded
                        ref={bindRowRef(row().id)}
                        accessibilityLabel={row().pr ? `Review PR #${pr().prNumber} for ${row().label}` : `Check out local branch ${row().label}`}
                        accessibilityHint={row().pr?.state ?? "Create a separate checkout from local commits"}
                        tooltip={repoActionTooltip(row().pr
                          ? `${pr().baseRef} → ${row().label} · #${pr().prNumber} ${pr().state} · ${pr().title}`
                          : `Check out ${row().label} separately`)}
                        class={`h-6 min-w-0 flex-row items-center gap-1.5 rounded-md pr-2 ${isRowCursor(row().id) ? "bg-dev-cursor-fill" : ""}`}
                        onPress={() => row().pr ? review() : continueBranch()}
                      >
                        <View class="w-4 items-center">
                          {row().pr && merged() ? <Icon name="checkCircle" size={11} color={token("dev-violet")} />
                            : <View class="h-2 w-2 rounded-full border border-dev-muted" />}
                        </View>
                        <Text class={`${mono} min-w-0 flex-1 line-clamp-1 text-dev-caption`} style={{ textOverflow: "ellipsis-middle" }}>{row().label}</Text>
                        <View class="shrink-0 flex-row items-center gap-1 group-hover:min-w-16 group-focus-within:min-w-16 group-hover:opacity-0 group-focus-within:opacity-0">
                          {row().pr ? (
                            <Text class={`${mono} ${merged() ? "text-dev-violet" : "text-dev-muted"}`}>#{pr().prNumber}</Text>
                          ) : <Text class={`${mono} text-dev-muted`}>local</Text>}
                        </View>
                      </Button>
                      <View class={`${repoActions} top-0.5`}>
                        {row().pr ? (
                          <PrActions pr={pr()} disabled={checkoutBusy() || !canContinue(group().id)}
                            onReview={review} onTool={openTool} />
                        ) : (
                          <Button embedded accessibilityLabel={`Check out branch ${row().label}`} disabled={checkoutBusy()}
                            tooltip={repoActionTooltip("Check out local branch separately")}
                            onPress={continueBranch} class={repoActionButton}>
                            <Icon name="plus" size={13} />
                          </Button>
                        )}
                      </View>
                    </View>
                  ) : (
                    <View class="h-6 min-w-0 flex-1 flex-row items-center gap-1.5 pr-2">
                      <View class="w-4 items-center"><View class="h-2 w-2 rounded-full border border-dev-muted" /></View>
                      <Text class={`${mono} min-w-0 flex-1 line-clamp-1 text-dev-muted`} style={{ textOverflow: "ellipsis-middle" }}>{row().label}</Text>
                      {row().local && <Text class={`${mono} shrink-0 text-dev-muted`}>local</Text>}
                    </View>
                  )}
                </View>
              );
            }}
          </Each>
        )}
      </View>
    );
  }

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
                <ThreadRow
                  title="Main"
                  accessibilityLabel="Inspector thread: Main Thread"
                  summary={props.mainSummary}
                  selected={props.activeConversationId === props.session.mainConversationId}
                  cursor={isRowCursor(mainRowId())}
                  rowRef={bindRowRef(mainRowId())}
                  instances={props.instances}
                  onPress={() => props.onSelectConversation(props.session.mainConversationId)}
                />
              </View>
              <Each of={branches()} key={(thread) => thread.conversationId}>
                {(thread) => {
                  const review = () => thread().kind === "session_review";
                  const title = () => thread().title || (review() ? "Independent Review" : "Child Thread");
                  const rowId = () => `thread:${thread().conversationId}`;
                  const last = () => thread().conversationId === branches().at(-1)?.conversationId;
                  return (
                    <View class="flex-row">
                      <View accessibilityElementsHidden class="ml-3 w-2 shrink-0">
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
                        instances={props.instances}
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
                <Each of={groups()} key={(group) => group.id}>
                  {(group) => <RepositoryGroup value={group()} />}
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
                  {groups().length}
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
                    cursor={isRowCursor(`artifact:${art.artifactId}`)}
                    rowRef={bindRowRef(`artifact:${art.artifactId}`)}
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
                {createOpen() && <CreateTaskDialog workspaceId={props.workspaceId} context={props.session.summary.title}
                  busy={taskBusy()} error={taskError()}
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
