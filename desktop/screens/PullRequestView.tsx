import {
  Scroll,
  View,
  batch,
  cleanup,
  computed,
  effect,
  openUrl,
  signal,
  untracked,
  type InputRef,
  type ScrollRef,
  type ViewRef,
} from "nsh";
import { focusPane, isPaneFocused, paneBorderStyle, registerPane } from "./navigation/paneRegistry";
import { clearActiveDiffVisual, setActivePane } from "./navigation/navigationStore";
import { PaneFocusRing } from "./navigation/PaneFocusRing";
import { createDiffVisualController } from "./navigation/vimDiff";
import type { JSX } from "nsh/jsx-runtime";
import { Text, TextView, Input, appFontScale, scaleFont } from "./fontScale";
import { FileLanguageIcon } from "./FileIcon";
import { applyContextUpdate } from "./providerUsage";
import {
  TURN_END_EVENTS,
  CONVERSATION_LIFECYCLE_EVENTS,
  createConversationActions,
  createStreamingBuffers,
  listenHostEvents,
  parseEventPayload,
  parseTextDelta,
  parseThoughtDelta,
  parseToolCallEvent,
  payloadString,
} from "./conversationStream";
import { TaskLinkMenu } from "./TaskLinkMenu";
import {
  Button,
  DiffView,
  MenuButton,
  Popover,
  type DiffAnnotation,
  type DiffLayout,
  type DiffLineRange,
  type DiffViewRef,
} from "nsh/base";
import {
  ContentHost,
  TaskHost,
  type TaskSummaryDto,
  ThreadHost,
  type ConversationSnapshotDto,
  type EventEnvelopeDto,
  type EventSubscription,
  type PrDiffFileDto,
  type PrDraftCommentDto,
  type PrGitHubCommentDto,
  type ProviderInstanceDto,
  type PullRequestDiffDto,
  type PullRequestDto,
  type WorkspaceDto,
} from "devcroft-next/native";
import {
  maxArtifactAnchors,
  truncateAnchorQuote,
  type MessageAnchor,
  type PrDiffAnchor,
} from "./artifactAnchors";
import { formatRelativeTime, nextCommandId, shortSha, taskStateToLabel } from "./hostUtils";
import { buildFileTree, createFolderExpansion, FileTree } from "./FileTree";

import { createPrDiffLineMap, type PrFileLineRange } from "./prDiffLines";
import { WorkspaceConversation } from "./WorkspaceConversation";
import { type ThreadModelSelection } from "./workspaceModels";
import {
  Icon,
  IconButton,
  glassControlStyle,
  glassPopupClass,
  glassStyle,
  popoverMacosProps,
  headerIconButtonClass,
  headerPillButtonClass,
  sidebarFilterClass, inspectorBodyClass, inspectorCardClass,
  type CenterHeaderSlot,
  type RightPaneSlot,
  type SidebarSlot,
} from "./workspaceUI";

const timelinePageSize = 100;
const diffLineHeight = 21;
const controlClass = "h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-[#29292f] bg-[#161619] px-2 hover:bg-[#232328] selected:border-[#43434e] selected:bg-[#232328]";
const primaryClass = "h-6 shrink-0 flex-row items-center justify-center gap-1.5 rounded-md bg-[#ededf1] px-2.5 hover:bg-white disabled:opacity-50";
const controlText = "text-[11px] text-[#aeaeb9]";
type ListFilter = "all" | "open" | "draft" | "closed" | "merged";
function prStatus(pr: PullRequestDto) {
  const state = pr.state.toLowerCase();
  if (state === "open") return pr.isDraft ? "draft" : "open";
  if (state === "closed" || state === "merged") return state;
  return null;
}

const optionPopup = "overflow-hidden rounded-[10px] border border-[#ffffff30] bg-[#15151aee] shadow-xl";
const optionHeading = "px-1 py-1 text-[10.5px] font-medium text-[#838390]";
const optionRow = "h-[29px] flex-row items-center gap-2 rounded-md px-1.5 hover:bg-[#ffffff0e]";
const optionChip = "h-[23px] flex-row items-center rounded-md hover:bg-[#ffffff0e] selected:bg-[#ffffff29]";
const optionTrigger = "h-[23px] flex-row items-center gap-1.5 rounded-md border border-transparent px-2 hover:bg-[#ffffff0e] selected:border-[#ffffff30] selected:bg-[#ffffff1c]";

const prViews = [
  { id: "all", label: "All Pull Requests", icon: "branch", color: "#bcbcc7", matches: (_: PullRequestDto) => true },
  { id: "watched", label: "Watched", icon: "eye", color: "#699cf1", matches: (pr: PullRequestDto) => pr.watched },
  { id: "authored", label: "Authored by me", icon: "branch", color: "#858599", matches: (pr: PullRequestDto) => pr.authoredByMe },
  { id: "review", label: "Review requested", icon: "shield", color: "#a48ae7", matches: (pr: PullRequestDto) => pr.reviewRequested },
  { id: "unresolved", label: "Unresolved threads", icon: "alert", color: "#dfae41", matches: (pr: PullRequestDto) => pr.unresolvedThreads > 0 },
  { id: "merged", label: "Merged", icon: "branch", color: "#ab88dd", matches: (pr: PullRequestDto) => pr.state.toLowerCase() === "merged" },
] as const;

type FileSelection = { path: string; range: PrFileLineRange };
type FileRefs = {
  card?: ViewRef;
  diff?: DiffViewRef;
  lineMap: () => ReturnType<typeof createPrDiffLineMap>;
  jump: (range?: PrFileLineRange) => void;
  revealHunk?: (index: number) => Promise<void>;
  toggleCollapse?: () => void;
  setCollapsed: (value: boolean) => void;
  selectLines?: (range: DiffLineRange | null) => void;
};

function groupByFile<T extends { filePath: string }>(items: readonly T[]) {
  const byFile = new Map<string, T[]>();
  for (const item of items) {
    const group = byFile.get(item.filePath);
    if (group) group.push(item);
    else byFile.set(item.filePath, [item]);
  }
  return byFile;
}

function diffTotals(files: readonly PrDiffFileDto[]) {
  return files.reduce((totals, file) => ({
    additions: totals.additions + file.additions,
    deletions: totals.deletions + file.deletions,
  }), { additions: 0, deletions: 0 });
}

function DiffTotals(props: { additions: number; deletions: number }) {
  return (
    <View class="shrink-0 flex-row items-center gap-1">
      {props.additions > 0 && <Text class="font-mono text-[10px] text-[#66c29a]">+{props.additions}</Text>}
      {props.deletions > 0 && <Text class="font-mono text-[10px] text-[#ed7a7a]">-{props.deletions}</Text>}
    </View>
  );
}

function CountBadge(props: { count: number; label?: string }) {
  return (
    <Text class="shrink-0 font-mono text-[10.5px] text-[#edbc66]">
      {props.count}{props.label ? ` ${props.label}` : ""}
    </Text>
  );
}

export type PullRequestTarget = {
  pullRequestId: string;
  nonce: number;
};

type CheckStatus = "pending" | "passed" | "failed";
type CheckEntry = { name: string; status: CheckStatus; durationSeconds?: number };

const checkColors: Record<CheckStatus, string> = {
  pending: "#d9a441",
  passed: "#58b78f",
  failed: "#e16764",
};

const checkLabels: Record<CheckStatus, string> = {
  pending: "Running",
  passed: "Passing",
  failed: "Failing",
};

function parseChecks(json: string): CheckEntry[] {
  try {
    const entries: unknown = JSON.parse(json);
    if (!Array.isArray(entries)) return [];
    return entries.filter(
      (entry): entry is CheckEntry =>
        typeof entry?.name === "string"
        && (entry.status === "pending" || entry.status === "passed" || entry.status === "failed"),
    );
  } catch {
    return [];
  }
}

function checksRollup(checks: readonly CheckEntry[]): CheckStatus | undefined {
  if (checks.some((c) => c.status === "failed")) return "failed";
  if (checks.some((c) => c.status === "pending")) return "pending";
  return checks.length > 0 ? "passed" : undefined;
}

function reviewDecisionMeta(decision: string): { label: string; color: string; bg: string; border: string } | null {
  switch (decision.toUpperCase()) {
    case "APPROVED":
      return { label: "Approved", color: "#6ad3a6", bg: "#14271e", border: "#2c5742" };
    case "CHANGES_REQUESTED":
      return { label: "Changes requested", color: "#f09a9e", bg: "#2b161a", border: "#662f37" };
    case "REVIEW_REQUIRED":
      return { label: "Review required", color: "#f2be5c", bg: "#2c2112", border: "#6b4f1d" };
    default:
      return null;
  }
}

function stateBadgeMeta(state: string, isDraft: boolean): { label: string; color: string } {
  const normalized = state.toLowerCase();
  if (normalized === "merged") {
    return { label: "Merged", color: "#c2aff8" };
  }
  if (normalized === "closed") {
    return { label: "Closed", color: "#f09a9e" };
  }
  if (isDraft) {
    return { label: "Draft", color: "#9c9ca9" };
  }
  return { label: "Open", color: "#6ad3a6" };
}

function defaultSelection(instances: readonly ProviderInstanceDto[], preferredId?: string): ThreadModelSelection {
  const chosen =
    (preferredId ? instances.find((i) => i.providerInstanceId === preferredId) : undefined)
    ?? instances[0];
  return {
    providerInstanceId: chosen?.providerInstanceId ?? "",
    model: chosen?.defaultModel ?? "",
    effort: chosen?.defaultEffort ?? "",
  };
}

function toDiffSide(side: string): "old" | "new" {
  return side.toUpperCase() === "LEFT" ? "old" : "new";
}

function toGitHubSide(side: "old" | "new"): "LEFT" | "RIGHT" {
  return side === "old" ? "LEFT" : "RIGHT";
}

function formatLineLabel(side: "LEFT" | "RIGHT", lineStart: number, lineEnd: number): string {
  const prefix = side === "LEFT" ? "old " : "";
  return lineStart === lineEnd ? `${prefix}L${lineStart}` : `${prefix}L${lineStart}-L${lineEnd}`;
}

export function createPrTabState() {
  return {
    prs: signal<PullRequestDto[]>([]),
    activeRuleCount: signal(0),
    listLoaded: signal(false),
    search: signal(""),
    stateFilter: signal<ListFilter>("all"),
    activeView: signal<(typeof prViews)[number]>(prViews[0]),
    includeMerged: signal(true),
    repoFilter: signal(""),
    authorFilter: signal(""),
    ciFilter: signal<"" | CheckStatus>(""),
    groupBy: signal<"repo" | "status" | "flat">("repo"),
    sortBy: signal<"recent" | "unresolved" | "size">("recent"),
    collapsedGroups: signal<Record<string, boolean>>({}),
    handledTargetNonce: 0,
    prCursorId: signal(""),
    selectedPrId: signal(""),
    selectedPr: signal<PullRequestDto | null>(null),
    diff: signal<PullRequestDiffDto | null>(null),
    githubComments: signal<PrGitHubCommentDto[]>([]),
    draftComments: signal<PrDraftCommentDto[]>([]),
    activeFilePath: signal(""),
    diffLayout: signal<DiffLayout>("unified"),
    fileTab: signal<"files" | "unresolved">("files"),
    composer: signal<FileSelection | null>(null),
    composerBody: signal(""),
    queuedDraftIds: signal<Record<string, boolean>>({}),
  };
}

export function PullRequestView(props: {
  tab: ReturnType<typeof createPrTabState>;
  workspace: WorkspaceDto;
  instances: readonly ProviderInstanceDto[];
  target?: PullRequestTarget;
  width: number;
  sidebarOpen: boolean;
  onSidebar?: (slot: SidebarSlot | null, owner?: SidebarSlot) => void;
  onCenterHeader?: (slot: CenterHeaderSlot | null, owner?: CenterHeaderSlot) => void;
  onRightPane?: (slot: RightPaneSlot | null, owner?: RightPaneSlot) => void;
  onSidebarOpen: (open: boolean) => void;
  onOpenWiki?: (slug: string) => void;
  unreadAttempt: (conversationId: string) => string | undefined;
  onResultSeen: (conversationId: string, attemptId: string) => void;
  onVisibleReview: (prId: string, id: string) => void;
  onOpenArtifactRevision?: (artifactId: string, rev: number) => void;
  onOpenTask: (taskId: string) => void;
  onOpenSession: (sessionId: string) => void;
  onAddPullRequest?: () => void;
  onOpenWatchRules?: () => void;
  onSelectedChange?: (pullRequestId: string) => void;
}) {
  const {
    prs, activeRuleCount, listLoaded, search, stateFilter, activeView, includeMerged,
    repoFilter, authorFilter, ciFilter, groupBy, sortBy, collapsedGroups,
    selectedPrId, selectedPr, diff, githubComments, draftComments, activeFilePath,
    diffLayout, fileTab, composer, composerBody, queuedDraftIds,
  } = props.tab;

  // List & filter state
  const loadingList = signal(false);
  const syncing = signal(false);
  const listError = signal("");
  const statusCounts = computed(() => {
    const counts = { open: 0, draft: 0, merged: 0, closed: 0 };
    for (const pr of prs()) {
      const status = prStatus(pr);
      if (status) counts[status]++;
    }
    return counts;
  });
  const listOptions = signal<"filter" | "view" | null>(null);
  const reviewOptions = signal(false);
  const fileSearchOpen = signal(false);
  const fileSearch = signal("");
  let prSearchInput: InputRef | undefined;
  let fileSearchInput: InputRef | undefined;
  let prListContainerRef: ViewRef | undefined;
  let fileNavContainerRef: ViewRef | undefined;
  let prDiffContainerRef: ViewRef | undefined;
  const prRowRefs = new Map<string, ViewRef>();
  const prCursorId = props.tab.prCursorId;
  const fileCursorPath = signal("");

  // Selected PR review state
  effect(() => {
    props.onSelectedChange?.(selectedPrId());
  });
  const loadingDetail = signal(false);
  const detailError = signal("");
  const diffCardVersion = signal(0);
  const viewedByRevision = signal(new Map<string, ReadonlySet<string>>());
  const chatOverride = signal<boolean | undefined>();
  const chatDrawerOpen = signal(false);
  const showChecks = signal(false);
  const showGeneralComments = signal(false);
  const checkoutPath = signal("");
  const materializingCheckout = signal(false);
  const watchBusy = signal<Record<string, boolean>>({});

  // Diff selection & inline draft composer state
  const selection = signal<FileSelection | null>(null);
  const editingDraftId = signal("");
  const editingDraftBody = signal("");
  const draftBusy = signal(false);

  // Pending review submission bar state
  const reviewBarOpen = signal(false);
  const reviewSummaryBody = signal("");
  const submittingReview = signal(false);
  const reviewBanner = signal("");

  // Review thread reply / resolution, merge, and CI re-run state
  const replyingThreadKey = signal("");
  const replyDraft = signal("");
  const threadActionBusy = signal("");
  const mergeBarOpen = signal(false);
  const mergeMethod = signal<"squash" | "merge" | "rebase">("squash");
  const mergeDeleteBranch = signal(false);
  const mergingPr = signal(false);
  const rerunningChecks = signal(false);

  // PR review conversation state (right pane)
  const convSnapshot = signal<ConversationSnapshotDto | null>(null);
  const convDraft = signal("");
  const convDraftAnchors = signal<MessageAnchor[]>([]);
  const composerFocusRequest = signal(0);
  const convStream = createStreamingBuffers();
  const convActionBusy = signal(false);
  const convActionError = signal("");
  const convSelection = signal<ThreadModelSelection>(defaultSelection(props.instances));

  const fileRefs = new Map<string, FileRefs>();
  let disposed = false;
  let listGen = 0;
  let detailGen = 0;
  let convGen = 0;
  let subscription: EventSubscription | undefined;
  let stopHostEvents: (() => void) | undefined;
  let convRefreshTimer: ReturnType<typeof setTimeout> | undefined;
  let draftRefreshTimer: ReturnType<typeof setTimeout> | undefined;
  let reviewScope = 0;

  const clearPendingConvRefreshes = () => {
    if (convRefreshTimer !== undefined) {
      clearTimeout(convRefreshTimer);
      convRefreshTimer = undefined;
    }
    if (draftRefreshTimer !== undefined) {
      clearTimeout(draftRefreshTimer);
      draftRefreshTimer = undefined;
    }
  };

  const unsubscribe = () => {
    clearPendingConvRefreshes();
    convStream.resetAll();
    stopHostEvents?.();
    stopHostEvents = undefined;
    const current = subscription;
    subscription = undefined;
    if (current) {
      try {
        current.close();
      } catch {
        // Ignore teardown errors.
      }
    }
  };

  cleanup(() => {
    disposed = true;
    unsubscribe();
    convStream.dispose();
  });

  const workspaceId = computed(() => props.workspace.summary.workspaceId);
  const activeRepos = computed(() => props.workspace.repos.filter((r) => r.removedAtMs === 0));
  const statusOptions = computed(() => (["all", "open", "draft", "merged", "closed"] as const)
    .filter(status => status !== "closed" || statusCounts().closed > 0 || stateFilter() === status));
  const checkOptions = computed(() => (["", "passed", "pending", "failed"] as const)
    .filter(ci => ci !== "failed" || ciFilter() === ci || prs().some(pr => checksRollup(parseChecks(pr.checksJson)) === ci)));
  const ownAuthorNames = computed(() => new Set(prs().filter(pr => pr.authoredByMe).map(pr => pr.author)));
  const authors = computed(() => {
    const unique = new Set<string>();
    for (const pr of prs()) {
      if (pr.author) unique.add(pr.author);
    }
    return [...unique].sort((a, b) => Number(ownAuthorNames().has(b)) - Number(ownAuthorNames().has(a)) || a.localeCompare(b));
  });
  const visiblePrs = computed(() => {
    const query = search().trim().toLowerCase();
    const filter = stateFilter();
    const author = authorFilter();
    const ci = ciFilter();
    const repo = repoFilter();
    const view = activeView();
    const filtered = prs().filter((pr) => {
      if (!view.matches(pr)) return false;
      const status = prStatus(pr);
      if (filter !== "all" && status !== filter) return false;
      if (!includeMerged() && status === "merged") return false;
      if (repo && pr.workspaceRepoId !== repo) return false;
      if (author && pr.author !== author) return false;
      if (ci) {
        const rollup = checksRollup(parseChecks(pr.checksJson));
        if (rollup !== ci) return false;
      }
      if (query && !`#${pr.prNumber} ${pr.title} ${pr.repoName} ${pr.author} ${pr.headRef} ${pr.baseRef} ${pr.labels.join(" ")}`.toLowerCase().includes(query)) {
        return false;
      }
      return true;
    });
    const order = sortBy();
    return filtered.sort((a, b) => {
      const difference = order === "unresolved" ? b.unresolvedThreads - a.unresolvedThreads
        : order === "size" ? (b.additions + b.deletions) - (a.additions + a.deletions) : 0;
      return difference || b.updatedAtMs - a.updatedAtMs || b.prNumber - a.prNumber;
    });
  });
  const groupedPrs = computed(() => {
    const list = visiblePrs();
    const mode = groupBy();
    if (mode === "flat") {
      return [{ id: "flat", title: "", kind: "flat" as const, items: list }];
    }
    const map = new Map<string, { id: string; title: string; kind: "repo" | "status"; items: PullRequestDto[] }>();
    for (const pr of list) {
      if (mode === "repo") {
        const key = pr.repoName || pr.workspaceRepoId || "Repository";
        const group = map.get(key) ?? { id: `repo:${key}`, title: key, kind: "repo" as const, items: [] };
        group.items.push(pr);
        map.set(key, group);
      } else {
        const meta = stateBadgeMeta(pr.state, pr.isDraft);
        const key = meta.label;
        const group = map.get(key) ?? { id: `status:${key}`, title: key, kind: "status" as const, items: [] };
        group.items.push(pr);
        map.set(key, group);
      }
    }
    return [...map.values()];
  });
  const revisionKey = computed(() => {
    const pr = selectedPr();
    const currentDiff = diff();
    return pr && currentDiff ? JSON.stringify([pr.pullRequestId, currentDiff.baseOid, currentDiff.headOid]) : "";
  });
  const viewedFiles = computed(() => viewedByRevision().get(revisionKey()));
  const chatDocked = computed(() => props.width >= 1024);
  const sidebarDocked = computed(() => props.width >= 1024);
  const chatOpen = computed(() => chatDocked() ? chatOverride() ?? true : chatDrawerOpen());
  const selectionIsCurrent = (scope: number) => !disposed && scope === reviewScope;

  effect(() => props.onVisibleReview(selectedPr()?.pullRequestId ?? "",
    chatOpen() ? convSnapshot()?.summary.conversationId ?? "" : ""));
  cleanup(() => props.onVisibleReview("", ""));
  const setChatOpen = (open: boolean) => {
    if (chatDocked()) chatOverride.set(open);
    else if (open) {
      if (!sidebarDocked() && props.sidebarOpen) props.onSidebarOpen(false);
      chatDrawerOpen.set(true);
    }
    else chatDrawerOpen.set(false);
  };
  effect(() => {
    if (!sidebarDocked() && props.sidebarOpen) chatDrawerOpen.set(false);
  });

  const activeFile = computed<PrDiffFileDto | null>(() => {
    const files = diff()?.files ?? [];
    if (files.length === 0) return null;
    const chosen = activeFilePath();
    return files.find((f) => f.path === chosen) ?? files[0] ?? null;
  });
  const filteredDiffFiles = computed(() => {
    const q = fileSearch().trim().toLowerCase();
    const files = diff()?.files ?? [];
    if (!q) return files;
    return files.filter((file) => file.path.toLowerCase().includes(q));
  });

  const activeDrafts = computed(() =>
    draftComments().filter((d) => d.status === "draft" || d.status === "submitting"),
  );

  const queuedDrafts = computed(() => {
    const queued = queuedDraftIds();
    return activeDrafts().filter((d) => d.status === "draft" && queued[d.draftId]);
  });

  const generalComments = computed(() =>
    githubComments().filter((c) => !c.filePath || c.line <= 0),
  );

  const lineComments = computed(() => githubComments().filter((comment) => comment.filePath && comment.line > 0));
  const commentsByFile = computed(() => groupByFile(lineComments()));
  const draftsByFile = computed(() => groupByFile(activeDrafts()));
  const openThreads = (comments: PrGitHubCommentDto[]) => {
    const threads = new Map<string, PrGitHubCommentDto>();
    for (const comment of comments) {
      if (comment.resolved) continue;
      const id = comment.threadId || comment.commentId;
      const previous = threads.get(id);
      if (!previous || comment.createdAtMs < previous.createdAtMs) threads.set(id, comment);
    }
    return [...threads.values()];
  };
  const unresolvedThreads = computed(() => openThreads(lineComments()));
  const unresolvedByFile = computed(() => groupByFile(unresolvedThreads()));
  const totals = computed(() => diffTotals(diff()?.files ?? []));

  const loadList = async () => {
    const wsId = workspaceId();
    if (!wsId) return;
    const gen = ++listGen;
    loadingList.set(true);
    listError.set("");
    try {
      const [loaded, rules] = await Promise.all([
        ContentHost.listPullRequests(wsId, "", false, "", "", false, ""),
        ContentHost.listPrWatchRules(wsId).catch(() => []),
      ]);
      if (disposed || gen !== listGen) return;
      prs.set(loaded);
      listLoaded.set(true);
      activeRuleCount.set(rules.filter((rule) => rule.enabled).length);
    } catch (err) {
      if (!disposed && gen === listGen) {
        listError.set(err instanceof Error ? err.message : String(err));
      }
    } finally {
      if (!disposed && gen === listGen) loadingList.set(false);
    }
  };

  const syncWorkspacePrs = async () => {
    const wsId = workspaceId();
    if (!wsId || syncing()) return;
    syncing.set(true);
    listError.set("");
    try {
      await ContentHost.syncPullRequests(nextCommandId("sync-prs"), wsId, "");
      if (disposed || workspaceId() !== wsId) return;
      await loadList();
      if (!disposed && workspaceId() === wsId && selectedPrId()) {
        await loadPrDetail(selectedPrId());
      }
    } catch (err) {
      if (!disposed && workspaceId() === wsId) listError.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (!disposed && workspaceId() === wsId) syncing.set(false);
    }
  };

  const refreshDrafts = async (wsId: string, prId: string) => {
    const scope = reviewScope;
    try {
      const drafts = await ContentHost.listPrDraftComments(wsId, prId);
      if (!selectionIsCurrent(scope) || selectedPrId() !== prId) return;
      draftComments.set(drafts);
      // Auto-queue newly discovered user/agent drafts unless explicitly unqueued
      queuedDraftIds.update((prev) => {
        const next = { ...prev };
        for (const d of drafts) {
          if (d.status === "draft" && !(d.draftId in next)) {
            next[d.draftId] = true;
          }
        }
        return next;
      });
    } catch {
      // Keep existing drafts if background refresh fails.
    }
  };

  const PR_REFRESH_COALESCE_MS = 60;

  const scheduleConvRefresh = (wsId: string, prId: string, convId: string, gen: number) => {
    if (convRefreshTimer !== undefined) clearTimeout(convRefreshTimer);
    convRefreshTimer = setTimeout(() => {
      convRefreshTimer = undefined;
      if (disposed || gen !== convGen || selectedPrId() !== prId) return;
      void ThreadHost.getConversation(wsId, "", convId, timelinePageSize, 0)
        .then((snap) => {
          if (!disposed && gen === convGen && selectedPrId() === prId) {
            convSnapshot.set(snap);
          }
        })
        .catch(() => {});
    }, PR_REFRESH_COALESCE_MS);
  };

  const scheduleDraftRefresh = (wsId: string, prId: string, gen: number) => {
    if (draftRefreshTimer !== undefined) clearTimeout(draftRefreshTimer);
    draftRefreshTimer = setTimeout(() => {
      draftRefreshTimer = undefined;
      if (disposed || gen !== convGen || selectedPrId() !== prId) return;
      void refreshDrafts(wsId, prId);
    }, PR_REFRESH_COALESCE_MS);
  };

  const subscribeToConversation = async (wsId: string, prId: string, convId: string, afterSeq: number) => {
    unsubscribe();
    const gen = convGen;
    const handleConvEvent = (event: EventEnvelopeDto) => {
      if (disposed || gen !== convGen || selectedPrId() !== prId) return;
      if (event.kind === "attempt_context_updated") {
        convSnapshot.update((snapshot) => applyContextUpdate(snapshot, event.payloadJson));
        return;
      }
      const payload = parseEventPayload(event.payloadJson);
      if (event.kind === "thought_delta") {
        const delta = parseThoughtDelta(payload);
        if (delta && delta.conversationId === convId) {
          convStream.pushThoughtDelta(convId, delta.text, delta.timestampMs);
        }
        return;
      }
      if (event.kind === "text_delta") {
        const delta = parseTextDelta(payload);
        if (delta && delta.conversationId === convId) {
          convStream.pushTextDelta(convId, delta.text, delta.timestampMs);
        }
        return;
      }
      if (event.kind === "tool_call") {
        const toolEvent = parseToolCallEvent(payload);
        if (toolEvent && toolEvent.conversationId === convId) {
          convStream.applyToolCall(toolEvent);
          const text = `${toolEvent.title ?? ""} ${toolEvent.target ?? ""}`;
          if (/draft|checkout|comment/i.test(text)) {
            scheduleDraftRefresh(wsId, prId, gen);
          }
        }
        return;
      }
      if (event.kind.startsWith("pr_draft_")) {
        scheduleDraftRefresh(wsId, prId, gen);
        return;
      }
      if (CONVERSATION_LIFECYCLE_EVENTS.has(event.kind)) {
        const eventConvId = payloadString(payload, "conversation_id");
        if (eventConvId && eventConvId !== convId) return;
        if (TURN_END_EVENTS.has(event.kind)) {
          convStream.clearConversation(convId);
          scheduleDraftRefresh(wsId, prId, gen);
        } else if (event.kind === "timeline_item_added") {
          scheduleDraftRefresh(wsId, prId, gen);
        }
        scheduleConvRefresh(wsId, prId, convId, gen);
      }
    };
    stopHostEvents = listenHostEvents(handleConvEvent);
    try {
      const sub = await ThreadHost.subscribeEvents(
        wsId,
        "",
        convId,
        afterSeq,
        handleConvEvent,
        () => {},
      );
      if (disposed || gen !== convGen) {
        sub.close();
        return;
      }
      subscription = sub;
    } catch {
      // Subscription errors are non-fatal; actions still reload snapshot.
    }
  };

  const loadOrCreatePrConversation = async (wsId: string, pr: PullRequestDto): Promise<ConversationSnapshotDto | null> => {
    const gen = ++convGen;
    unsubscribe();
    try {
      const existingList = await ThreadHost.listConversations(wsId, "", "", "pr_review");
      if (disposed || gen !== convGen) return null;
      const existing = existingList.find((c) => c.pullRequestId === pr.pullRequestId);
      let snap: ConversationSnapshotDto | null = null;
      if (existing) {
        snap = await ThreadHost.getConversation(wsId, "", existing.conversationId, timelinePageSize, 0);
      } else {
        const sel = convSelection();
        const piId = sel.providerInstanceId || props.instances[0]?.providerInstanceId || "";
        snap = await ThreadHost.createConversation(
          nextCommandId("create-pr-review"),
          wsId,
          "",
          "",
          "",
          pr.pullRequestId,
          "pr_review",
          `PR #${pr.prNumber}: ${pr.title}`,
          piId,
        );
      }
      if (disposed || gen !== convGen) return null;
      if (snap) {
        batch(() => {
          convSnapshot.set(snap);
          convSelection.set(defaultSelection(props.instances, snap!.summary.providerInstanceId));
        });
        void subscribeToConversation(wsId, pr.pullRequestId, snap.summary.conversationId, snap.highWaterSeq);
      } else {
        convSnapshot.set(null);
      }
      return snap;
    } catch (err) {
      if (!disposed && gen === convGen) {
        convActionError.set(err instanceof Error ? err.message : String(err));
      }
      return null;
    }
  };

  const loadPrDetail = async (prId: string) => {
    const wsId = workspaceId();
    if (!wsId || !prId) return;
    const gen = ++detailGen;
    if (prId !== selectedPrId()) resetReview(prId);
    batch(() => {
      loadingDetail.set(true);
      detailError.set("");
    });

    try {
      const [prRecord, diffResult, comments, drafts] = await Promise.all([
        ContentHost.getPullRequest(wsId, prId),
        ContentHost.getPullRequestDiff(wsId, prId)
          .then((value) => ({ value, error: "" }))
          .catch((err) => ({ value: null, error: err instanceof Error ? err.message : String(err) })),
        ContentHost.listPullRequestComments(wsId, prId).catch(() => [] as PrGitHubCommentDto[]),
        ContentHost.listPrDraftComments(wsId, prId).catch(() => [] as PrDraftCommentDto[]),
      ]);
      if (disposed || gen !== detailGen) return;
      const prDiff = diffResult.value;

      batch(() => {
        const previousDiff = diff();
        if (previousDiff && prDiff && (previousDiff.headOid !== prDiff.headOid || previousDiff.baseOid !== prDiff.baseOid)) {
          selection.set(null);
          composer.set(null);
          composerBody.set("");
          checkoutPath.set("");
          diffCardVersion.update((value) => value + 1);
        }
        selectedPr.set(prRecord);
        diff.set(prDiff);
        detailError.set(diffResult.error);
        githubComments.set(comments);
        draftComments.set(drafts);
        const previousQueue = queuedDraftIds();
        const queued: Record<string, boolean> = {};
        for (const d of drafts) {
          if (d.status === "draft") queued[d.draftId] = previousQueue[d.draftId] ?? true;
        }
        queuedDraftIds.set(queued);
        if (prDiff && prDiff.files.length > 0) {
          const current = activeFilePath();
          if (!prDiff.files.some((f) => f.path === current)) {
            activeFilePath.set(prDiff.files[0]!.path);
          }
        } else {
          activeFilePath.set("");
        }
      });

      if (!convSnapshot()) await loadOrCreatePrConversation(wsId, prRecord);
    } catch (err) {
      if (!disposed && gen === detailGen) {
        detailError.set(err instanceof Error ? err.message : String(err));
      }
    } finally {
      if (!disposed && gen === detailGen) loadingDetail.set(false);
    }
  };

  const descriptionOpen = signal(true);
  const reviewScrolled = signal(false);
  const allCollapsed = signal(false);
  let nextThread = 0;
  const resetReview = (prId: string) => {
    reviewScrolled.set(false);
    descriptionOpen.set(true);
    allCollapsed.set(false);
    nextThread = 0;
    if (!prId) ++detailGen;
    ++reviewScope;
    ++convGen;
    unsubscribe();
    batch(() => {
      reviewOptions.set(false);
      fileSearchOpen.set(false);
      fileSearch.set("");
      if (prId) prCursorId.set(prId);
      selectedPrId.set(prId);
      selectedPr.set(null);
      diff.set(null);
      githubComments.set([]);
      draftComments.set([]);
      queuedDraftIds.set({});
      activeFilePath.set("");
      fileTab.set("files");
      chatDrawerOpen.set(false);
      showChecks.set(false);
      showGeneralComments.set(false);
      checkoutPath.set("");
      materializingCheckout.set(false);
      selection.set(null);
      composer.set(null);
      composerBody.set("");
      editingDraftId.set("");
      editingDraftBody.set("");
      draftBusy.set(false);
      reviewBarOpen.set(false);
      reviewSummaryBody.set("");
      submittingReview.set(false);
      reviewBanner.set("");
      replyingThreadKey.set("");
      replyDraft.set("");
      threadActionBusy.set("");
      mergeBarOpen.set(false);
      mergingPr.set(false);
      rerunningChecks.set(false);
      convSnapshot.set(null);
      convDraft.set("");
      convDraftAnchors.set([]);
      composerFocusRequest.set(0);
      convActionBusy.set(false);
      convActionError.set("");
    });
  };

  // The workspace owns this list. Refresh it in place whenever the tab opens.
  untracked(() => {
    void loadList();
    if (selectedPrId() && (!props.target || props.target.nonce === props.tab.handledTargetNonce)) {
      void loadPrDetail(selectedPrId());
    }
  });

  const navigablePrs = computed(() => groupedPrs().flatMap((group) =>
    collapsedGroups()[group.id] ? [] : group.items,
  ));
  const effectivePrCursorId = computed(() => {
    const list = navigablePrs();
    const cur = prCursorId();
    if (cur && list.some((p) => p.pullRequestId === cur)) return cur;
    const sel = selectedPrId();
    if (sel && list.some((p) => p.pullRequestId === sel)) return sel;
    return list[0]?.pullRequestId ?? "";
  });

  const effectiveFileCursorPath = computed(() => {
    const files = filteredDiffFiles();
    const cur = fileCursorPath();
    if (cur && files.some((f) => f.path === cur)) return cur;
    const active = activeFile()?.path;
    if (active && files.some((f) => f.path === active)) return active;
    return files[0]?.path ?? "";
  });

  const prSidebarCursor = signal<string>("");
  const prSidebarRowRefs = new Map<string, ViewRef>();
  const prSidebarItems = computed(() => {
    const out: { key: string; activate: () => void }[] = [
      ...prViews.map((view) => ({
        key: `view:${view.id}`,
        activate: () => { selectView(view); focusPane("pr-list"); },
      })),
      ...activeRepos().map((repo) => ({
        key: `repo:${repo.workspaceRepoId}`,
        activate: () => {
          const active = repoFilter() === repo.workspaceRepoId;
          repoFilter.set(active ? "" : repo.workspaceRepoId);
          focusPane("pr-list");
        },
      })),
    ];
    if (props.onOpenWatchRules) {
      out.push({ key: "watch-rules", activate: () => props.onOpenWatchRules?.() });
    }
    return out;
  });
  const effectivePrSidebarCursor = computed(() => {
    const items = prSidebarItems();
    const cur = prSidebarCursor();
    if (cur && items.some((item) => item.key === cur)) return cur;
    const activeKey = `view:${activeView().id}`;
    if (items.some((item) => item.key === activeKey)) return activeKey;
    return items[0]?.key ?? "";
  });

  // Register Pull Request Home sidebar, list (dashboard only), review changed-files sidebar, and diff panes
  effect(() => {
    const unregHomeSidebar = registerPane({
      id: "sidebar",
      isVisible: () => !selectedPrId() && props.sidebarOpen,
      move: (delta) => {
        const items = prSidebarItems();
        if (!items.length) return;
        const idx = Math.max(0, items.findIndex((item) => item.key === effectivePrSidebarCursor()));
        const next = items[Math.max(0, Math.min(items.length - 1, idx + delta))];
        if (next) {
          prSidebarCursor.set(next.key);
          prSidebarRowRefs.get(next.key)?.reveal({ vertical: "nearest", animated: false });
        }
      },
      top: () => {
        const first = prSidebarItems()[0];
        if (first) {
          prSidebarCursor.set(first.key);
          prSidebarRowRefs.get(first.key)?.reveal({ vertical: "nearest", animated: false });
        }
      },
      bottom: () => {
        const items = prSidebarItems();
        const last = items[items.length - 1];
        if (last) {
          prSidebarCursor.set(last.key);
          prSidebarRowRefs.get(last.key)?.reveal({ vertical: "nearest", animated: false });
        }
      },
      activate: () => {
        prSidebarItems().find((item) => item.key === effectivePrSidebarCursor())?.activate();
      },
      focusFilter: () => {
        props.onSidebarOpen(true);
        setTimeout(() => prSearchInput?.focus(), 0);
        return true;
      },
    });
    const unregList = registerPane({
      id: "pr-list",
      isVisible: () => !selectedPrId(),
      focusTarget: () => prListContainerRef,
      move: (delta) => {
        const list = navigablePrs();
        if (!list.length) return;
        const cur = effectivePrCursorId();
        const idx = Math.max(0, list.findIndex((p) => p.pullRequestId === cur));
        const next = list[Math.max(0, Math.min(list.length - 1, idx + delta))];
        if (next) {
          prCursorId.set(next.pullRequestId);
          prRowRefs.get(next.pullRequestId)?.reveal({ vertical: "nearest", animated: false });
        }
      },
      top: () => {
        const first = navigablePrs()[0];
        if (first) {
          prCursorId.set(first.pullRequestId);
          prRowRefs.get(first.pullRequestId)?.reveal({ vertical: "nearest", animated: false });
        }
      },
      bottom: () => {
        const list = navigablePrs();
        const last = list[list.length - 1];
        if (last) {
          prCursorId.set(last.pullRequestId);
          prRowRefs.get(last.pullRequestId)?.reveal({ vertical: "nearest", animated: false });
        }
      },
      activate: () => {
        const list = navigablePrs();
        const target = list.find((p) => p.pullRequestId === effectivePrCursorId()) ?? list[0];
        if (target) {
          void loadPrDetail(target.pullRequestId);
          focusPane("pr-diff");
        }
      },
      focusFilter: () => {
        props.onSidebarOpen(true);
        setTimeout(() => prSearchInput?.focus(), 0);
        return true;
      },
    });
    const unregDiffFiles = registerPane({
      id: "diff-files",
      isVisible: () => Boolean(selectedPrId()) && props.sidebarOpen,
      focusTarget: () => fileNavContainerRef,
      move: (delta) => {
        const files = filteredDiffFiles();
        if (!files.length) return;
        const cur = effectiveFileCursorPath();
        const idx = Math.max(0, files.findIndex((f) => f.path === cur));
        const next = files[Math.max(0, Math.min(files.length - 1, idx + delta))];
        if (next) {
          fileCursorPath.set(next.path);
        }
      },
      top: () => {
        const first = filteredDiffFiles()[0];
        if (first) fileCursorPath.set(first.path);
      },
      bottom: () => {
        const files = filteredDiffFiles();
        const last = files[files.length - 1];
        if (last) fileCursorPath.set(last.path);
      },
      activate: () => {
        const files = filteredDiffFiles();
        const target = files.find((f) => f.path === effectiveFileCursorPath()) ?? files[0];
        if (target) {
          jumpToFile(target.path);
          focusPane("pr-diff");
        }
      },
      focusFilter: () => {
        if (fileSearchOpen()) fileSearchInput?.focus();
        else fileSearchOpen.set(true);
        return true;
      },
    });
    const getActivePrDiffRefs = () => {
      const path = activeFile()?.path ?? filteredDiffFiles()[0]?.path;
      return path ? { path, refs: fileRefs.get(path) } : null;
    };

    const prDiffVisual = createDiffVisualController({
      paneId: "pr-diff",
      getDiffRef: () => getActivePrDiffRefs()?.refs?.diff,
      getPatch: () => activeFile()?.patch ?? filteredDiffFiles()[0]?.patch ?? "",
      onSelectionChange: (range) => {
        getActivePrDiffRefs()?.refs?.selectLines?.(range);
      },
    });

    const stepPrDiffFile = (delta: number) => {
      const files = filteredDiffFiles();
      if (!files.length) return;
      const cur = activeFile()?.path ?? files[0].path;
      const idx = Math.max(0, files.findIndex((f) => f.path === cur));
      const next = files[Math.max(0, Math.min(files.length - 1, idx + delta))];
      if (next) {
        prDiffVisual.clear();
        jumpToFile(next.path);
      }
    };

    const unregDiff = registerPane({
      id: "pr-diff",
      isVisible: () => Boolean(selectedPrId()),
      focusTarget: () => prDiffContainerRef,
      move: (delta) => {
        if (prDiffVisual.isActive()) {
          prDiffVisual.move(delta);
        } else {
          diffOffset = Math.max(0, diffOffset + delta * 66);
          diffScroll?.scrollTo({ y: diffOffset, animated: false });
        }
      },
      halfPage: (direction) => {
        if (prDiffVisual.isActive()) {
          prDiffVisual.move(direction * 8);
        } else {
          diffOffset = Math.max(0, diffOffset + direction * 280);
          diffScroll?.scrollTo({ y: diffOffset, animated: false });
        }
      },
      top: () => {
        if (prDiffVisual.isActive()) {
          prDiffVisual.top();
        } else {
          diffOffset = 0;
          diffScroll?.scrollTo({ y: 0, animated: false });
        }
      },
      bottom: () => {
        if (prDiffVisual.isActive()) {
          prDiffVisual.bottom();
        } else {
          diffScroll?.scrollToEnd({ animated: false });
        }
      },
      nextChange: () => {
        const active = getActivePrDiffRefs();
        const diffNode = active?.refs?.diff;
        if (!diffNode) return;
        void diffNode.nextHunk().then((idx) => {
          if (idx !== null) void active?.refs?.revealHunk?.(idx);
        });
      },
      prevChange: () => {
        const active = getActivePrDiffRefs();
        const diffNode = active?.refs?.diff;
        if (!diffNode) return;
        void diffNode.previousHunk().then((idx) => {
          if (idx !== null) void active?.refs?.revealHunk?.(idx);
        });
      },
      nextFile: () => stepPrDiffFile(1),
      prevFile: () => stepPrDiffFile(-1),
      toggleFold: () => {
        const active = getActivePrDiffRefs();
        active?.refs?.toggleCollapse?.();
      },
      itemShortcutLabels: { v: "Select lines", c: "Attach" },
      canItemAction: {
        v: () => Boolean(activeFile()?.patch ?? filteredDiffFiles()[0]?.patch),
        c: () => Boolean(selection()),
      },
      itemActions: {
        v: () => prDiffVisual.start(),
        V: () => prDiffVisual.start(),
        c: () => {
          if (prDiffVisual.isActive()) {
            prDiffVisual.commit((nativeRange) => {
              const active = getActivePrDiffRefs();
              const fileRange = active?.refs?.lineMap().toFileRange(nativeRange);
              if (active && fileRange) {
                void attachDiffAnchor(active.path, fileRange);
              }
            });
          } else {
            const sel = selection();
            if (sel) {
              void attachDiffAnchor(sel.path, sel.range);
            }
          }
        },
        y: () => prDiffVisual.yank(),
        escape: () => prDiffVisual.clear(),
      },
    });
    return () => {
      prDiffVisual.dispose();
      unregDiff();
      unregDiffFiles();
      unregList();
      unregHomeSidebar();
    };
  });

  // Handle deep-link targets (from SessionPullRequests, Global Inbox, or Jumplist)
  effect(() => {
    const target = props.target;
    const wsId = workspaceId();
    if (!target || !wsId || target.nonce === props.tab.handledTargetNonce) return;
    untracked(() => {
      props.tab.handledTargetNonce = target.nonce;
      if (target.pullRequestId) {
        void loadList();
        void loadPrDetail(target.pullRequestId);
      } else {
        resetReview("");
      }
    });
  });

  // Keep default selection in sync with provider instances
  effect(() => {
    const instances = props.instances;
    untracked(() => {
      const current = convSelection();
      if (!current.providerInstanceId && instances.length > 0) {
        convSelection.set(defaultSelection(instances));
      }
    });
  });

  const toggleWatched = async (pr: PullRequestDto) => {
    const wsId = workspaceId();
    if (!wsId || watchBusy()[pr.pullRequestId]) return;
    watchBusy.update((prev) => ({ ...prev, [pr.pullRequestId]: true }));
    try {
      const updated = await ContentHost.setPullRequestWatched(
        nextCommandId("watch-pr"),
        wsId,
        pr.pullRequestId,
        !pr.watched,
      );
      if (disposed || workspaceId() !== wsId) return;
      prs.update((list) => list.map((item) => item.pullRequestId === updated.pullRequestId ? updated : item));
      selectedPr.update((current) => current?.pullRequestId === updated.pullRequestId
        ? { ...current, watched: updated.watched }
        : current);
    } catch (err) {
      if (!disposed && workspaceId() === wsId) {
        const msg = err instanceof Error ? err.message : String(err);
        if (selectedPrId() === pr.pullRequestId) detailError.set(msg);
        else listError.set(msg);
      }
    } finally {
      if (!disposed) {
        watchBusy.update((prev) => ({ ...prev, [pr.pullRequestId]: false }));
      }
    }
  };

  const materializeCheckout = async () => {
    const wsId = workspaceId();
    const pr = selectedPr();
    if (!wsId || !pr || materializingCheckout()) return;
    const scope = reviewScope;
    materializingCheckout.set(true);
    detailError.set("");
    try {
      const res = await ContentHost.materializePrCheckout(
        nextCommandId("materialize-pr"),
        wsId,
        pr.pullRequestId,
      );
      if (selectionIsCurrent(scope) && selectedPr()?.headOid === res.headOid) checkoutPath.set(res.checkoutPath);
    } catch (err) {
      if (selectionIsCurrent(scope)) detailError.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (selectionIsCurrent(scope)) materializingCheckout.set(false);
    }
  };

  const attachDiffAnchor = async (path: string, range: PrFileLineRange) => {
    const pr = selectedPr();
    const revision = diff();
    if (!pr || !revision) return;
    const scope = reviewScope;
    const key = revisionKey();
    const file = fileRefs.get(path);
    const node = file?.diff;
    const diffRange = file?.lineMap().toDiffRange(range);
    let quote = "";
    try {
      if (node && diffRange) {
        node.setSelectedLines(diffRange);
        quote = truncateAnchorQuote(await node.selectedText());
      }
    } catch {
      quote = "";
    }
    if (!selectionIsCurrent(scope) || revisionKey() !== key) return;
    const anchor: PrDiffAnchor = {
      kind: "pr_diff",
      pull_request_id: pr.pullRequestId,
      head_oid: revision.headOid,
      file_path: path,
      side: toGitHubSide(range.side),
      line_start: range.startLine,
      line_end: range.endLine,
      quote,
    };
    batch(() => {
      convDraftAnchors.update((prev) => {
        const duplicate = prev.some(
          (existing) =>
            existing.kind === "pr_diff"
            && existing.pull_request_id === anchor.pull_request_id
            && existing.head_oid === anchor.head_oid
            && existing.file_path === anchor.file_path
            && existing.side === anchor.side
            && existing.line_start === anchor.line_start
            && existing.line_end === anchor.line_end,
        );
        if (duplicate) return prev;
        if (prev.length >= maxArtifactAnchors) {
          convActionError.set(`A message can attach up to ${maxArtifactAnchors} selections.`);
          return prev;
        }
        return [...prev, anchor];
      });
      setChatOpen(true);
      composerFocusRequest.update((request) => request + 1);
    });
  };

  const jumpToFile = (path: string, requestedRange?: PrFileLineRange) => {
    clearActiveDiffVisual();
    const file = fileRefs.get(path);
    if (!file) return;
    const range = requestedRange && file.lineMap().toDiffRange(requestedRange) ? requestedRange : undefined;
    const previous = selection();
    if (previous && (previous.path !== path || !range)) fileRefs.get(previous.path)?.diff?.setSelectedLines(null);
    batch(() => {
      activeFilePath.set(path);
      selection.set(range ? { path, range } : null);
      chatDrawerOpen.set(false);
    });
    file.jump(range);
  };

  const openDiffAnchor = (anchor: MessageAnchor) => {
    if (anchor.kind === "artifact") {
      props.onOpenArtifactRevision?.(anchor.artifact_id, anchor.rev);
      return;
    }
    if (anchor.kind !== "pr_diff") return;
    if (anchor.pull_request_id === selectedPrId()) {
      jumpToFile(anchor.file_path, {
        side: toDiffSide(anchor.side),
        startLine: anchor.line_start,
        endLine: anchor.line_end,
      });
    }
  };

  const clearLineSelection = () => {
    const selected = selection();
    if (!selected) return;
    fileRefs.get(selected.path)?.diff?.setSelectedLines(null);
    selection.set(null);
  };

  const openDraftComposer = (selected: FileSelection) => {
    if (selection() !== selected || composer() || draftBusy()) return;
    batch(() => {
      composer.set(selected);
      composerBody.set("");
      editingDraftId.set("");
    });
  };

  const saveNewDraft = async () => {
    const wsId = workspaceId();
    const pr = selectedPr();
    const revision = diff();
    const pending = composer();
    const body = composerBody().trim();
    if (!wsId || !pr || !revision || !pending || !body || draftBusy()) return;
    const { path, range } = pending;
    const scope = reviewScope;
    draftBusy.set(true);
    detailError.set("");
    try {
      const saved = await ContentHost.upsertPrDraftComment(
        nextCommandId("upsert-pr-draft"),
        wsId,
        pr.pullRequestId,
        "",
        "user",
        revision.headOid,
        path,
        range.startLine,
        range.endLine,
        toGitHubSide(range.side),
        body,
      );
      if (!selectionIsCurrent(scope)) return;
      batch(() => {
        draftComments.update((prev) => [...prev.filter((d) => d.draftId !== saved.draftId), saved]);
        queuedDraftIds.update((prev) => ({ ...prev, [saved.draftId]: true }));
        if (composer() === pending) {
          composer.set(null);
          composerBody.set("");
          if (selection() === pending) clearLineSelection();
        }
      });
    } catch (err) {
      if (selectionIsCurrent(scope)) detailError.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (selectionIsCurrent(scope)) draftBusy.set(false);
    }
  };

  const saveEditedDraft = async (draft: PrDraftCommentDto) => {
    const wsId = workspaceId();
    const pr = selectedPr();
    const body = editingDraftBody().trim();
    if (!wsId || !pr || !body || draftBusy()) return;
    const scope = reviewScope;
    draftBusy.set(true);
    detailError.set("");
    try {
      const saved = await ContentHost.upsertPrDraftComment(
        nextCommandId("edit-pr-draft"),
        wsId,
        pr.pullRequestId,
        draft.draftId,
        draft.authorKind || "user",
        draft.headOid,
        draft.filePath,
        draft.lineStart,
        draft.lineEnd,
        draft.side || "RIGHT",
        body,
      );
      if (!selectionIsCurrent(scope)) return;
      batch(() => {
        draftComments.update((prev) => prev.map((d) => d.draftId === saved.draftId ? saved : d));
        editingDraftId.set("");
        editingDraftBody.set("");
      });
    } catch (err) {
      if (selectionIsCurrent(scope)) detailError.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (selectionIsCurrent(scope)) draftBusy.set(false);
    }
  };

  const discardDraft = async (draft: PrDraftCommentDto) => {
    const wsId = workspaceId();
    const pr = selectedPr();
    if (!wsId || !pr || draftBusy()) return;
    const scope = reviewScope;
    draftBusy.set(true);
    detailError.set("");
    try {
      const updated = await ContentHost.discardPrDraftComment(
        nextCommandId("discard-pr-draft"),
        wsId,
        pr.pullRequestId,
        draft.draftId,
      );
      if (!selectionIsCurrent(scope)) return;
      batch(() => {
        draftComments.update((prev) => prev.map((d) => d.draftId === updated.draftId ? updated : d));
        queuedDraftIds.update((prev) => {
          const next = { ...prev };
          delete next[draft.draftId];
          return next;
        });
        if (editingDraftId() === draft.draftId) {
          editingDraftId.set("");
          editingDraftBody.set("");
        }
      });
    } catch (err) {
      if (selectionIsCurrent(scope)) detailError.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (selectionIsCurrent(scope)) draftBusy.set(false);
    }
  };

  const postSingleDraft = async (draft: PrDraftCommentDto) => {
    const wsId = workspaceId();
    const pr = selectedPr();
    if (!wsId || !pr || submittingReview()) return;
    const scope = reviewScope;
    submittingReview.set(true);
    detailError.set("");
    reviewBanner.set("");
    try {
      const res = await ContentHost.submitPrReview(
        nextCommandId("submit-single-comment"),
        wsId,
        pr.pullRequestId,
        [draft.draftId],
        "COMMENT",
        "",
        "single_comment",
      );
      if (!selectionIsCurrent(scope)) return;
      draftComments.set(res.drafts);
      reviewBanner.set("Posted comment to GitHub.");
      const comments = await ContentHost.listPullRequestComments(wsId, pr.pullRequestId).catch(() => null);
      if (selectionIsCurrent(scope) && comments) githubComments.set(comments);
    } catch (err) {
      if (selectionIsCurrent(scope)) detailError.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (selectionIsCurrent(scope)) submittingReview.set(false);
    }
  };

  const submitThreadReply = async (threadKey: string, threadId: string, commentId: string) => {
    const wsId = workspaceId();
    const pr = selectedPr();
    const body = replyDraft().trim();
    if (!wsId || !pr || !body || threadActionBusy()) return;
    const scope = reviewScope;
    threadActionBusy.set(threadKey);
    detailError.set("");
    try {
      await ContentHost.replyToPrComment(wsId, pr.pullRequestId, threadId, commentId, body);
      if (!selectionIsCurrent(scope)) return;
      batch(() => {
        replyingThreadKey.set("");
        replyDraft.set("");
        reviewBanner.set("Posted reply to review thread.");
      });
      const comments = await ContentHost.listPullRequestComments(wsId, pr.pullRequestId).catch(() => null);
      if (selectionIsCurrent(scope) && comments) githubComments.set(comments);
    } catch (err) {
      if (selectionIsCurrent(scope)) detailError.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (selectionIsCurrent(scope)) threadActionBusy.set("");
    }
  };

  const toggleThreadResolved = async (threadKey: string, threadId: string, resolved: boolean) => {
    const wsId = workspaceId();
    const pr = selectedPr();
    if (!wsId || !pr || !threadId || threadActionBusy()) return;
    const scope = reviewScope;
    threadActionBusy.set(threadKey);
    detailError.set("");
    try {
      const nextResolved = await ContentHost.setPrThreadResolved(wsId, pr.pullRequestId, threadId, resolved);
      if (!selectionIsCurrent(scope)) return;
      githubComments.update((list) =>
        list.map((c) => (c.threadId === threadId ? { ...c, resolved: nextResolved } : c)),
      );
      const count = new Set(githubComments().filter((c) => c.threadId && !c.resolved).map((c) => c.threadId)).size;
      prs.update((list) => list.map((item) => item.pullRequestId === pr.pullRequestId ? { ...item, unresolvedThreads: count } : item));
      reviewBanner.set(nextResolved ? "Resolved review thread." : "Reopened review thread.");
    } catch (err) {
      if (selectionIsCurrent(scope)) detailError.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (selectionIsCurrent(scope)) threadActionBusy.set("");
    }
  };

  const submitMergePr = async () => {
    const wsId = workspaceId();
    const pr = selectedPr();
    if (!wsId || !pr || mergingPr()) return;
    const scope = reviewScope;
    mergingPr.set(true);
    detailError.set("");
    reviewBanner.set("");
    try {
      const updated = await ContentHost.mergePullRequest(
        wsId,
        pr.pullRequestId,
        mergeMethod(),
        mergeDeleteBranch(),
      );
      if (!selectionIsCurrent(scope)) return;
      batch(() => {
        prs.update((list) => list.map((item) => item.pullRequestId === updated.pullRequestId ? updated : item));
        mergeBarOpen.set(false);
        reviewBanner.set(`Merged #${updated.prNumber}.`);
      });
    } catch (err) {
      if (selectionIsCurrent(scope)) detailError.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (selectionIsCurrent(scope)) mergingPr.set(false);
    }
  };

  const submitRerunChecks = async (failedOnly: boolean) => {
    const wsId = workspaceId();
    const pr = selectedPr();
    if (!wsId || !pr || rerunningChecks()) return;
    const scope = reviewScope;
    rerunningChecks.set(true);
    detailError.set("");
    reviewBanner.set("");
    try {
      const res = await ContentHost.rerunPrChecks(wsId, pr.pullRequestId, failedOnly);
      if (!selectionIsCurrent(scope)) return;
      batch(() => {
        if (res.pullRequest) {
          const updated = res.pullRequest;
          prs.update((list) => list.map((item) => item.pullRequestId === updated.pullRequestId ? updated : item));
        }
        reviewBanner.set(
          `Re-ran ${res.rerunCount} GitHub Actions ${res.rerunCount === 1 ? "workflow" : "workflows"}.`,
        );
      });
    } catch (err) {
      if (selectionIsCurrent(scope)) detailError.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (selectionIsCurrent(scope)) rerunningChecks.set(false);
    }
  };

  const submitReview = async (event: "COMMENT" | "REQUEST_CHANGES" | "APPROVE") => {
    const wsId = workspaceId();
    const pr = selectedPr();
    if (!wsId || !pr || submittingReview()) return;
    const scope = reviewScope;
    const queued = queuedDrafts();
    const body = reviewSummaryBody().trim();
    if (event === "REQUEST_CHANGES" && !body && queued.length === 0) {
      detailError.set("Add a review summary or queue at least one draft comment to request changes.");
      return;
    }
    if (event === "COMMENT" && !body && queued.length === 0) {
      detailError.set("Add a review summary or queue at least one draft comment.");
      return;
    }
    submittingReview.set(true);
    detailError.set("");
    reviewBanner.set("");
    try {
      const mode = queued.length > 0 ? "pending_review" : "direct_review";
      const res = await ContentHost.submitPrReview(
        nextCommandId("submit-pr-review"),
        wsId,
        pr.pullRequestId,
        queued.map((d) => d.draftId),
        event,
        body,
        mode,
      );
      if (!selectionIsCurrent(scope)) return;
      batch(() => {
        draftComments.set(res.drafts);
        reviewSummaryBody.set("");
        reviewBarOpen.set(false);
        const actionLabel =
          event === "APPROVE" ? "Approved pull request"
            : event === "REQUEST_CHANGES" ? "Requested changes"
              : "Submitted review";
        reviewBanner.set(
          queued.length > 0
            ? `${actionLabel} with ${queued.length} ${queued.length === 1 ? "comment" : "comments"}.`
            : `${actionLabel}.`,
        );
      });
      const [updatedPr, comments] = await Promise.all([
        ContentHost.getPullRequest(wsId, pr.pullRequestId).catch(() => null),
        ContentHost.listPullRequestComments(wsId, pr.pullRequestId).catch(() => null),
      ]);
      if (selectionIsCurrent(scope)) {
        if (updatedPr) {
          selectedPr.update((current) => current
            ? { ...current, reviewDecision: updatedPr.reviewDecision }
            : current);
          prs.update((list) => list.map((item) => item.pullRequestId === updatedPr.pullRequestId ? updatedPr : item));
        }
        if (comments) githubComments.set(comments);
      }
    } catch (err) {
      if (selectionIsCurrent(scope)) detailError.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (selectionIsCurrent(scope)) submittingReview.set(false);
    }
  };

  // Conversation actions
  const submitPrMessage = async (text: string, sendAnchors = true) => {
    const wsId = workspaceId();
    const pr = selectedPr();
    const trimmed = text.trim();
    if (!wsId || !pr || !trimmed || convActionBusy()) return;
    const scope = reviewScope;
    convActionBusy.set(true);
    convActionError.set("");
    try {
      let snap = convSnapshot();
      if (!snap) {
        snap = await loadOrCreatePrConversation(wsId, pr);
      }
      if (!snap || !selectionIsCurrent(scope)) return;
      const sel = convSelection();
      const piId = sel.providerInstanceId || snap.summary.providerInstanceId || props.instances[0]?.providerInstanceId || "";
      const anchors = sendAnchors ? convDraftAnchors() : [];
      const anchorsJson = anchors.length > 0 ? JSON.stringify(anchors) : "[]";
      await ThreadHost.enqueueWork(
        nextCommandId("pr-enqueue"),
        wsId,
        "",
        snap.summary.conversationId,
        piId,
        sel.model,
        sel.effort,
        "{}",
        trimmed,
        [],
        anchorsJson,
        0,
      );
      if (!selectionIsCurrent(scope)) return;
      if (sendAnchors) {
        batch(() => {
          if (convDraft().trim() === trimmed) convDraft.set("");
          convDraftAnchors.update((items) => items.filter((anchor) => !anchors.includes(anchor)));
        });
      }
      const updated = await ThreadHost.getConversation(wsId, "", snap.summary.conversationId, timelinePageSize, 0);
      if (selectionIsCurrent(scope)) convSnapshot.set(updated);
    } catch (err) {
      if (selectionIsCurrent(scope)) convActionError.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (selectionIsCurrent(scope)) convActionBusy.set(false);
    }
  };

  const renderAnnotationCard = (ann: DiffAnnotation) => {
    const pr = selectedPr();
    if (ann.id === "selection") {
      const selected = selection();
      if (!selected) return <View />;
      const { path, range } = selected;
      return (
        <View accessibilityLabel="Selected diff lines" class="mx-2 my-1 flex-row flex-wrap items-center justify-end gap-1 rounded-md border border-[#33476e] bg-[#17181e] px-2 py-1">
          <Text class="mr-auto font-mono text-[10.5px] text-[#a7bcde]">
            Selected {formatLineLabel(toGitHubSide(range.side), range.startLine, range.endLine)}
          </Text>
          <Button accessibilityLabel="Clear selected diff lines" onPress={clearLineSelection} class="h-6 items-center justify-center rounded px-1.5 hover:bg-[#25252d]">
            <Text class={controlText}>Clear</Text>
          </Button>
          <Button accessibilityLabel="Add draft comment on selected diff lines" onPress={() => openDraftComposer(selected)} class={controlClass}>
            <Icon name="edit" size={11} color="#b5b5c0" />
            <Text class={controlText}>Add line comment</Text>
          </Button>
          <Button accessibilityLabel="Reference selected diff lines in chat" onPress={() => void attachDiffAnchor(path, range)} class={primaryClass}>
            <Icon name="clip" size={11} color="#252530" />
            <Text class="text-[11px] font-semibold text-[#18181d]">Reference in chat</Text>
          </Button>
        </View>
      );
    }

    if (ann.id === "composer") {
      const pending = composer();
      if (!pending) return <View />;
      const { path, range } = pending;
      const label = formatLineLabel(toGitHubSide(range.side), range.startLine, range.endLine);
      return (
        <View accessibilityLabel="Inline review comment composer" class="mx-2 my-1.5 gap-2 rounded-lg border border-[#3a4a6e] bg-dev-on-primary p-2.5">
          <View class="flex-row items-center justify-between gap-2">
            <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] font-medium text-[#9bb8f5]">
              New review draft · {path.split("/").pop()}:{label}
            </Text>
          </View>
          <Input
            accessibilityLabel="Draft comment body"
            multiline
            autoFocus
            readonly={draftBusy()}
            value={composerBody()}
            onChange={({ value }) => composerBody.set(value)}
            placeholder="Write an inline review comment…"
            class="min-h-[50px] rounded-md border border-[#2a2a31] bg-[#101013] px-2 py-1.5 text-[12px] text-[#ececf2] placeholder:text-[#6f7485]"
          />
          <View class="flex-row items-center justify-end gap-1.5">
            <Button
              accessibilityLabel="Cancel new draft comment"
              disabled={draftBusy()}
              class="h-6 items-center justify-center rounded px-1.5 hover:bg-[#25252d]"
              onPress={() => batch(() => { composer.set(null); composerBody.set(""); })}
            >
              <Text class={controlText}>Cancel</Text>
            </Button>
            <Button
              accessibilityLabel="Save draft comment"
              disabled={!composerBody().trim() || draftBusy()}
              onPress={() => void saveNewDraft()}
              class={primaryClass}
            >
              <Text class="text-[11px] font-semibold text-[#18181d]">Add Draft Comment</Text>
            </Button>
          </View>
        </View>
      );
    }

    if (ann.id.startsWith("thread:")) {
      const threadKey = ann.id.slice(7);
      const threadComments = githubComments().filter(
        (c) => (c.threadId || c.commentId) === threadKey,
      );
      if (threadComments.length === 0) return <View />;
      const root = threadComments[0];
      const threadId = root.threadId;
      const isResolved = root.resolved;
      const isOutdated = root.outdated;
      const isBusy = threadActionBusy() === threadKey;
      const isReplying = replyingThreadKey() === threadKey;
      return (
        <View class="mx-2 my-1.5 rounded-lg border border-[#2b2b32] bg-[#121218]">
          <View class="flex-row flex-wrap items-center gap-1.5 border-b border-[#28282d] px-2.5 py-1">
            <Text class="text-[11px] font-semibold text-[#e6e6ee]">{root.author || "Reviewer"}</Text>
            {!isResolved && <Text class="font-mono text-[10px] text-[#edbc66]">Unresolved</Text>}
            {isOutdated && (
              <Text class="rounded border border-[#6e4e1e] bg-[#2e2212] px-1.5 py-0.5 text-[10px] text-[#f2be5c]">Outdated</Text>
            )}
            {isResolved && (
              <Text class="rounded border border-[#2c5742] bg-[#14271e] px-1.5 py-0.5 text-[10px] text-[#6ad3a6]">Resolved</Text>
            )}
            {!!root.createdAtMs && <Text class="font-mono text-[10px] text-[#797984]">{formatRelativeTime(root.createdAtMs)}</Text>}
            <View class="min-w-0 flex-1" />
            <Button
              accessibilityLabel={`Reply to review thread by ${root.author || "reviewer"}`}
              disabled={isBusy}
              onPress={() => {
                if (isReplying) {
                  replyingThreadKey.set("");
                  replyDraft.set("");
                } else {
                  replyingThreadKey.set(threadKey);
                  replyDraft.set("");
                }
              }}
              class="h-5 flex-row items-center gap-1 rounded px-1.5 hover:bg-[#26262c] disabled:opacity-45"
            >
              <Text class="text-[10.5px] text-[#aaaab5]">{isReplying ? "Cancel" : "Reply"}</Text>
            </Button>
            {!!threadId && (
              <Button
                accessibilityLabel={isResolved ? "Unresolve review thread" : "Resolve review thread"}
                disabled={isBusy}
                onPress={() => void toggleThreadResolved(threadKey, threadId, !isResolved)}
                class="h-5 flex-row items-center gap-1 rounded border border-[#2c2c34] px-1.5 hover:bg-[#26262c] disabled:opacity-45"
              >
                <Icon name="check" size={10} color={isResolved ? "#9b9ba9" : "#6ad3a6"} />
                <Text class="text-[10.5px] text-[#c8c8d4]">
                  {isBusy ? "…" : isResolved ? "Unresolve" : "Resolve"}
                </Text>
              </Button>
            )}
            {!isOutdated && (
              <Button
                accessibilityLabel={`Reference comment by ${root.author || "reviewer"}`}
                onPress={() => void attachDiffAnchor(root.filePath, { side: ann.side, startLine: root.line, endLine: root.line })}
                class="h-5 flex-row items-center gap-1 rounded px-1.5 hover:bg-[#26262c]"
              >
                <Icon name="clip" size={11} color="#81818e" />
                <Text class="text-[10.5px] text-[#aaaab5]">Ref</Text>
              </Button>
            )}
            {!!root.url && <IconButton label="Open comment on GitHub" icon="externalLink" size={11} class="h-5 w-5" onPress={() => void openUrl(root.url).catch(() => {})} />}
          </View>
          {threadComments.map((comment, idx) => (
            <View class={idx > 0 ? "border-t border-[#24242b] px-2.5 py-1.5" : "px-2.5 py-1.5"}>
              {idx > 0 && (
                <View class="mb-0.5 flex-row items-center gap-1.5">
                  <Text class="text-[10.5px] font-semibold text-[#d5d5df]">{comment.author || "Reviewer"}</Text>
                  {!!comment.createdAtMs && <Text class="font-mono text-[9.5px] text-[#797984]">{formatRelativeTime(comment.createdAtMs)}</Text>}
                </View>
              )}
              <Text class="text-[12px] leading-[18px] text-[#d5d5df]">{comment.body}</Text>
            </View>
          ))}
          {isReplying && (
            <View class="gap-1.5 border-t border-[#28282d] px-2.5 py-2">
              <Input
                accessibilityLabel="Reply to review thread"
                multiline
                value={replyDraft()}
                onChange={({ value }) => replyDraft.set(value)}
                placeholder="Write a reply…"
                readonly={isBusy}
                class="h-14 rounded-md border border-[#30303a] bg-[#0f0f13] p-2 text-[12px] text-[#ececf2] placeholder:text-[#727280]"
              />
              <View class="flex-row items-center justify-end gap-1.5">
                <Button
                  disabled={isBusy}
                  onPress={() => { replyingThreadKey.set(""); replyDraft.set(""); }}
                  class={controlClass}
                >
                  <Text class={controlText}>Cancel</Text>
                </Button>
                <Button
                  accessibilityLabel="Send thread reply"
                  disabled={!replyDraft().trim() || isBusy}
                  onPress={() => void submitThreadReply(threadKey, threadId, root.commentId)}
                  class={primaryClass}
                >
                  <Text class="text-[11px] font-semibold text-[#18181d]">{isBusy ? "Sending…" : "Reply"}</Text>
                </Button>
              </View>
            </View>
          )}
        </View>
      );
    }

    if (ann.id.startsWith("draft:")) {
      const draftId = ann.id.slice(6);
      const draft = draftComments().find((d) => d.draftId === draftId);
      if (!draft) return <View />;
      const isAgent = draft.authorKind === "agent";
      const isOutdated = !!pr && !!draft.headOid && draft.headOid !== pr.headOid;
      const isSubmitting = draft.status === "submitting";
      const isQueued = !!queuedDraftIds()[draft.draftId];
      const isEditing = editingDraftId() === draft.draftId;
      const rangeLabel = formatLineLabel(
        draft.side.toUpperCase() === "LEFT" ? "LEFT" : "RIGHT",
        draft.lineStart,
        draft.lineEnd || draft.lineStart,
      );

      return (
        <View
          accessibilityLabel={`Draft comment ${draft.draftId}`}
          class="mx-2 my-1.5 rounded-md border border-l-2 border-[#493b70] border-l-[#9d82dc] bg-[#17151e]"
        >
          <View class="flex-row flex-wrap items-center gap-1.5 border-b border-[#2b2735] px-2.5 py-1">
            <Icon name="edit" size={11} color="#cbb8ff" />
            <Text class="text-[11px] font-medium text-[#cbb8ff]">{isAgent ? "Agent draft" : "Your Draft"}</Text>
            <Text class="font-mono text-[10.5px] text-[#8a8a9a]">{rangeLabel}</Text>
            {isQueued && !isSubmitting && (
              <Text class="rounded bg-[#302543] px-1 font-mono text-[10px] text-[#cbb8ff]">Queued for GitHub review</Text>
            )}
            {isOutdated && (
              <Text class="rounded border border-[#6e4e1e] bg-[#2e2212] px-1.5 py-0.5 text-[10px] text-[#f2be5c]">Outdated</Text>
            )}
            {isSubmitting && (
              <Text class="rounded border border-[#3a4a6e] bg-[#1a2438] px-1.5 py-0.5 text-[10px] text-[#9bb8f5]">Submitting…</Text>
            )}
          </View>

          {!!draft.submitError && (
            <Text role="alert" class="px-2.5 pt-1 text-[11px] text-dev-error">{draft.submitError}</Text>
          )}

          {isEditing ? (
            <View class="gap-1.5 p-2.5">
              <Input
                accessibilityLabel="Edit draft comment body"
                multiline
                value={editingDraftBody()}
                onChange={({ value }) => editingDraftBody.set(value)}
                class="min-h-[60px] rounded-md border border-[#2c3347] bg-[#0e1118] px-2 py-1.5 text-[12px] text-[#ececf2]"
              />
              <View class="flex-row items-center justify-end gap-1.5">
                <Button
                  class="h-6 items-center justify-center rounded border border-[#2d2d38] px-2 hover:bg-[#23232e]"
                  onPress={() => { editingDraftId.set(""); editingDraftBody.set(""); }}
                >
                  <Text class="text-[11px] text-[#a5a5b3]">Cancel</Text>
                </Button>
                <Button
                  accessibilityLabel="Save edited draft"
                  disabled={!editingDraftBody().trim() || draftBusy()}
                  class="h-6 items-center justify-center rounded bg-[#2f5496] px-2.5 hover:bg-[#3a65b0]"
                  onPress={() => void saveEditedDraft(draft)}
                >
                  <Text class="text-[11px] font-medium text-[#f2f6ff]">Save</Text>
                </Button>
              </View>
            </View>
          ) : (
            <Text class="px-2.5 py-1.5 text-[12px] leading-[18px] text-[#e4e4ee]">{draft.body}</Text>
          )}
          {!isEditing && !isSubmitting && (
            <View class="flex-row flex-wrap items-center gap-1 border-t border-[#2b2735] px-2.5 py-1">
              <Button
                accessibilityLabel={`Edit draft ${draft.draftId}`}
                class="h-6 items-center justify-center rounded border border-[#2d2d38] px-1.5 hover:bg-[#23232e]"
                onPress={() => { editingDraftId.set(draft.draftId); editingDraftBody.set(draft.body); }}
              >
                <Text class={controlText}>Edit</Text>
              </Button>
              <Button
                accessibilityLabel={isQueued ? `Unqueue draft ${draft.draftId}` : `Queue draft ${draft.draftId}`}
                selected={isQueued}
                class="h-6 items-center justify-center rounded border border-[#2d2d38] px-1.5 hover:bg-[#23232e] selected:border-[#553e78] selected:bg-[#2b223c]"
                onPress={() => queuedDraftIds.update((prev) => ({ ...prev, [draft.draftId]: !prev[draft.draftId] }))}
              >
                <Text class={isQueued ? "text-[11px] text-[#cbb8ff]" : controlText}>{isQueued ? "Unqueue" : "Queue"}</Text>
              </Button>
              <View class="min-w-0 flex-1" />
              <Button
                accessibilityLabel={`Post draft ${draft.draftId} now`}
                disabled={submittingReview() || isOutdated}
                class="h-6 items-center justify-center rounded border border-[#2c5742] bg-[#14271e] px-1.5 hover:bg-[#203c30] disabled:opacity-50"
                onPress={() => void postSingleDraft(draft)}
              >
                <Text class="text-[11px] text-[#74d6af]">Post to GitHub</Text>
              </Button>
              <Button
                accessibilityLabel={`Discard draft ${draft.draftId}`}
                disabled={draftBusy()}
                class="h-6 items-center justify-center rounded px-1.5 hover:bg-[#331a1f] disabled:opacity-50"
                onPress={() => void discardDraft(draft)}
              >
                <Text class={controlText}>Discard</Text>
              </Button>
            </View>
          )}
        </View>
      );
    }

    return <View />;
  };

  const renderWatchButton = (pr: PullRequestDto, iconOnly = false) => (
    <Button
      accessibilityLabel={pr.watched ? `Unwatch PR #${pr.prNumber}` : `Watch PR #${pr.prNumber}`}
      selected={pr.watched}
      disabled={!!watchBusy()[pr.pullRequestId]}
      onPress={() => void toggleWatched(pr)}
      class={iconOnly ? "h-6 w-6 shrink-0 items-center justify-center rounded hover:bg-[#232328]" : controlClass}
    >
      <Icon name="eye" size={12} color={pr.watched ? "#86b0fa" : "#848491"} />
      {!iconOnly && (
        <Text class={pr.watched ? "text-[11px] text-[#86b0fa]" : controlText}>{pr.watched ? "Watching" : "Watch"}</Text>
      )}
    </Button>
  );

  const selectView = (view: (typeof prViews)[number]) => batch(() => {
    activeView.set(view);
    stateFilter.set("all");
    repoFilter.set("");
    if (view.id === "merged") includeMerged.set(true);
  });

  let lastPress: { id: string; time: number } | undefined;
  const selectPreview = (id: string) => {
    const time = Date.now();
    prCursorId.set(id);
    if (lastPress?.id === id && time - lastPress.time < 400) {
      lastPress = undefined;
      void loadPrDetail(id);
    } else {
      lastPress = { id, time };
      setChatOpen(true);
    }
  };

  const PrInspector = () => {
    const tasks = signal<TaskSummaryDto[]>([]);
    const hasLinkedTasks = computed(() => prs().some((pr) => pr.taskIds.length > 0));
    effect(() => {
      const ws = workspaceId();
      if (!hasLinkedTasks()) return;
      let current = true;
      void TaskHost.list(ws, true).then((list) => {
        if (current) tasks.set(list);
      }).catch(() => { /* Linked tasks can still be opened by ID. */ });
      return () => { current = false; };
    });
    const preview = computed(() => navigablePrs().find((pr) => pr.pullRequestId === effectivePrCursorId()));
    const files = signal<PrDiffFileDto[]>([]);
    const threads = signal<PrGitHubCommentDto[]>([]);
    const error = signal("");
    const pending = signal(false);
    effect(() => {
      const id = preview()?.pullRequestId;
      const ws = workspaceId();
      files.set([]);
      threads.set([]);
      error.set("");
      if (!id) return;
      let current = true;
      pending.set(true);
      void Promise.allSettled([
        ContentHost.getPullRequestDiff(ws, id),
        ContentHost.listPullRequestComments(ws, id),
      ]).then(([changes, comments]) => {
        if (!current) return;
        if (changes.status === "fulfilled") files.set(changes.value.files);
        if (comments.status === "fulfilled") threads.set(openThreads(comments.value.filter((c) => c.filePath && c.line > 0)));
        if (changes.status === "rejected" || comments.status === "rejected") error.set("Some review details could not be loaded.");
        pending.set(false);
      });
      return () => { current = false; };
    });

    const open = async (id: string, path?: string, range?: PrFileLineRange) => {
      await loadPrDetail(id);
      if (!disposed && id === selectedPrId() && path) jumpToFile(path, range);
    };
    let inspectorContainerRef: ViewRef | undefined;
    let inspectorScrollRef: ScrollRef | undefined;
    let inspectorScrollY = 0;
    effect(() => registerPane({
      id: "inspector",
      isVisible: () => !selectedPrId() && chatOpen(),
      focusTarget: () => inspectorContainerRef,
      move: (delta) => {
        inspectorScrollY = Math.max(0, inspectorScrollY + delta * 72);
        inspectorScrollRef?.scrollTo({ y: inspectorScrollY, animated: false });
      },
      halfPage: (dir) => {
        inspectorScrollY = Math.max(0, inspectorScrollY + dir * 240);
        inspectorScrollRef?.scrollTo({ y: inspectorScrollY, animated: false });
      },
      top: () => {
        inspectorScrollY = 0;
        inspectorScrollRef?.scrollTo({ y: 0, animated: false });
      },
      bottom: () => {
        inspectorScrollRef?.scrollToEnd({ animated: false });
      },
      activate: () => {
        const pr = preview();
        if (pr) {
          void open(pr.pullRequestId).then(() => focusPane("pr-diff"));
        }
      },
    }));
    const workRow = "min-w-0 flex-row items-start gap-2 rounded-md px-1 py-1 hover:bg-[#ffffff0e]";
    const workTitle = "min-w-0 line-clamp-1 text-[12px] text-dev-body";
    const workMeta = "line-clamp-1 font-mono text-[10px] text-dev-subtle";
    const Section = (section: { title: string; count: string | number; color?: string; hint?: string; children: JSX.Element }) => {
      const expanded = signal(true);
      return (
        <View class={inspectorCardClass}>
          <Button accessibilityLabel={`PR inspector ${section.title}`} accessibilityState={{ expanded: expanded() }}
            class="h-7 flex-row items-center gap-1.5 px-2 hover:bg-[#ffffff0a]" onPress={() => expanded.update((v) => !v)}>
            <Icon name={expanded() ? "chevron" : "right"} size={10} />
            <Text class="text-[10.5px] font-semibold tracking-[0.6px] text-dev-caption">{section.title}</Text>
            <Text class="font-mono text-[10px]" style={{ color: section.color ?? "#777785" }}>{section.count}</Text>
            {section.hint && <Text class="ml-auto font-mono text-[10px] text-dev-subtle">{section.hint}</Text>}
          </Button>
          {expanded() && <View class="gap-1 px-1.5 pb-1.5">{section.children}</View>}
        </View>
      );
    };
    return () => {
      const pr = preview();
      if (!pr) return (
        <View
          ref={(node) => { inspectorContainerRef = node; }}
          focusable
          onFocusIn={() => setActivePane("inspector")}
          class="relative min-h-0 flex-1 gap-2 px-3 py-2"
        >
          <PaneFocusRing pane="inspector" />
          <Text class="text-[12px] text-dev-muted">Select a pull request to see its details.</Text>
          <Button class={controlClass} onPress={props.onOpenWatchRules}><Text class={controlText}>Manage watch rules</Text></Button>
        </View>
      );
      const badge = stateBadgeMeta(pr.state, pr.isDraft);
      const checks = parseChecks(pr.checksJson);
      const rollup = checksRollup(checks);
      const id = pr.pullRequestId;
      const sessions = props.workspace.sessions.filter((session) => session.sessionId === pr.sessionId
        || session.linkedTasks.some((task) => pr.taskIds.includes(task.taskId)));
      const linkedCount = pr.taskIds.length + sessions.length;
      return (
        <View
          ref={(node) => { inspectorContainerRef = node; }}
          focusable
          onFocusIn={() => setActivePane("inspector")}
          class="relative min-h-0 flex-1"
        >
          <PaneFocusRing pane="inspector" />
        <Scroll ref={(node) => { inspectorScrollRef = node; }} onScroll={({ offset }) => { inspectorScrollY = offset.y; }} class="min-h-0 flex-1" contentClass={inspectorBodyClass} scrollbar={false}>
          <View class={`${inspectorCardClass} gap-2 p-2.5`}>
            <View class="flex-row items-center gap-1.5">
              <Icon name="branch" color={badge.color} size={12} />
              <Text class="flex-1 font-mono text-[11px] text-dev-muted">#{pr.prNumber} · {badge.label} · {formatRelativeTime(pr.updatedAtMs)}</Text>
              <IconButton label="Toggle watch selected PR" icon="eye" selected={pr.watched} color={pr.watched ? "#60a5fa" : "#7c808e"}
                disabled={!!watchBusy()[id]} onPress={() => void toggleWatched(pr)} />
            </View>
            <Text class="text-[13px] font-semibold leading-[18px] text-dev-foreground">{pr.title}</Text>
            <View class="flex-row items-center gap-2">
              <Text class="min-w-0 shrink line-clamp-1 font-mono text-[10.5px] text-dev-muted">{pr.repoName} · @{pr.author}</Text>
              <DiffTotals additions={pr.additions} deletions={pr.deletions} />
            </View>
            <View class="min-w-0 flex-row items-center gap-1">
              <Icon name="branch" size={10} color="#777785" />
              <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[10.5px] text-dev-subtle">{pr.headRef} → {pr.baseRef}</Text>
            </View>
            {!!pr.labels.length && <View class="flex-row flex-wrap gap-1">{pr.labels.map((label) => (
              <Text class="rounded border border-dev-divider bg-dev-panel px-1 font-mono text-[10px] text-dev-caption">{label}</Text>
            ))}</View>}
            {!!pr.body && <Text class="line-clamp-3 text-[11.5px] leading-[17px] text-dev-muted">{pr.body}</Text>}
            <View class="flex-row items-center gap-1.5">
              <Button accessibilityLabel="Open Review" class="h-7 flex-1 flex-row items-center justify-center gap-1 rounded-lg bg-[#ffffff1c] hover:bg-[#ffffff26]"
                onPress={() => void open(id)}>
                <Text class="text-[12px] font-medium text-dev-foreground">Open Review</Text><Icon name="right" size={11} />
              </Button>
              {pr.state === "open" && !pr.isDraft && (
                <Button accessibilityLabel="Review approval" class={controlClass} onPress={() => {
                  void open(id);
                  reviewBarOpen.set(true);
                }}><Icon name="check" size={12} /><Text class={controlText}>Approve</Text></Button>
              )}
            </View>
          </View>
          {rollup && (
            <Section title="Checks" hint={shortSha(pr.headOid)} color={checkColors[rollup]} count={`${checks.filter((c) => c.status === "passed").length}/${checks.length}`}>
              {checks.map((check) => (
                <View class="h-6 flex-row items-center gap-1.5">
                  <Icon name={check.status === "passed" ? "check" : check.status === "pending" ? "refresh" : "close"} size={11} color={checkColors[check.status]} />
                  <Text class="min-w-0 flex-1 line-clamp-1 text-[11.5px] text-dev-body">{check.name}</Text>
                  <Text class="font-mono text-[10px] text-dev-subtle">{check.durationSeconds != null ? `${check.durationSeconds}s` : checkLabels[check.status]}</Text>
                </View>
              ))}
            </Section>
          )}
          {pending() && <Text class="p-2 text-[11px] text-dev-muted">Loading review details…</Text>}
          {!!error() && <Text class="p-2 text-[11px] text-dev-error">{error()}</Text>}
          {!!threads().length && (
            <Section title="Open Threads" color="#eab854" count={threads().length}>
              {threads().map((comment) => (
                <Button class="gap-1 rounded-md px-1 py-1.5 hover:bg-[#ffffff0e]"
                  onPress={() => void open(id, comment.filePath, { side: toDiffSide(comment.side), startLine: comment.line, endLine: comment.line })}>
                  <View class="min-w-0 flex-row items-center gap-2">
                    <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[10px] text-[#fbbf24]">{comment.filePath.split("/").pop()}:{comment.line}</Text>
                    <Text class={workMeta}>{formatRelativeTime(comment.createdAtMs)}</Text>
                  </View>
                  <Text class={controlText}>{comment.author}</Text>
                  <Text class="line-clamp-2 text-[11px] leading-[16px] text-dev-caption">{comment.body}</Text>
                </Button>
              ))}
            </Section>
          )}
          {!!files().length && (
            <Section title="Changed Files" count={files().length}>
              {files().map((file) => (
                <Button class="flex-row items-center gap-2 rounded-md px-1 py-1.5 hover:bg-[#ffffff0e]" onPress={() => void open(id, file.path)}>
                  <FileLanguageIcon name={file.path} size={12} />
                  <View class="min-w-0 flex-1 gap-0.5">
                    <Text class="line-clamp-1 font-mono text-[11px] text-dev-body">{file.path.split("/").pop()}</Text>
                    {file.path.includes("/") && <Text class={workMeta}>{file.path.slice(0, file.path.lastIndexOf("/"))}</Text>}
                  </View>
                  <DiffTotals additions={file.additions} deletions={file.deletions} />
                </Button>
              ))}
            </Section>
          )}
          {linkedCount > 0 && (
            <Section title="Linked Work" count={linkedCount}>
              {pr.taskIds.map((id) => {
                const task = tasks().find((item) => item.taskId === id);
                const title = task ? `#${task.taskNumber} ${task.title}` : "Linked task";
                return (
                  <Button accessibilityLabel={`Open linked task ${title}`} class={workRow} onPress={() => props.onOpenTask(id)}>
                    <Icon name="checkCircle" size={12} color="#49c89b" />
                    <View class="min-w-0 flex-1 gap-0.5">
                      <Text class={workTitle}>{title}</Text>
                      <Text class={workMeta}>{task ? `Task · ${task.archivedAtMs ? "Archived" : taskStateToLabel(task.status)}` : "Task"}</Text>
                    </View>
                  </Button>
                );
              })}
              {sessions.map((session) => (
                <Button accessibilityLabel={`Open linked session ${session.title}`} class={workRow} onPress={() => props.onOpenSession(session.sessionId)}>
                  <Icon name="bubble" size={12} color="#70a7ea" />
                  <View class="min-w-0 flex-1 gap-0.5">
                    <Text class={workTitle}>{session.title}</Text>
                    <Text class={workMeta}>Session · {formatRelativeTime(session.updatedAtMs)}</Text>
                  </View>
                </Button>
              ))}
            </Section>
          )}
        </Scroll>
        </View>
      );
    };
  };

  const renderIndexSidebar = () => (
    <Scroll class="min-h-0 flex-1" scrollbar={false} contentClass="gap-3 px-1.5 py-2.5">
          <View class="gap-0.5">
            <Text class="px-2 pb-1 text-[10px] font-semibold uppercase tracking-[0.6px] text-[#6d6d7b]">Views</Text>
            {prViews.map((view) => {
              const rowKey = `view:${view.id}`;
              const rowCursor = () => isPaneFocused("sidebar") && effectivePrSidebarCursor() === rowKey;
              return (
              <Button
                ref={(node) => { if (node) prSidebarRowRefs.set(rowKey, node); else prSidebarRowRefs.delete(rowKey); }}
                accessibilityLabel={`Filter PRs: ${view.id}`}
                selected={activeView().id === view.id}
                onPress={() => selectView(view)}
                class={`h-7 flex-row items-center gap-2 rounded-[9px] border px-2 hover:bg-[#ffffff0e] selected:bg-[#ffffff1c] ${
                  rowCursor() && activeView().id !== view.id ? "border-[#4b679e] bg-[#192030]" : "border-transparent"
                }`}
              >
                <Icon name={view.icon} size={12} color={view.color} />
                <Text class={`min-w-0 flex-1 line-clamp-1 text-[12px] ${activeView().id === view.id ? "font-medium text-[#f0f0f5]" : "text-[#b6b6c4]"}`}>
                  {view.label}
                </Text>
                <Text class="font-mono text-[10.5px] text-[#6d6d7b]">{prs().filter(view.matches).length}</Text>
              </Button>
              );
            })}
          </View>

          {activeRepos().length > 0 && (
            <View class="gap-0.5">
              <Text class="px-2 pb-1 text-[10px] font-semibold uppercase tracking-[0.6px] text-[#6d6d7b]">Repositories</Text>
              {activeRepos().map((repo) => {
                const active = repoFilter() === repo.workspaceRepoId;
                const count = prs().filter((p) => p.workspaceRepoId === repo.workspaceRepoId).length;
                const rowKey = `repo:${repo.workspaceRepoId}`;
                const rowCursor = () => isPaneFocused("sidebar") && effectivePrSidebarCursor() === rowKey;
                return (
                  <Button
                    ref={(node) => { if (node) prSidebarRowRefs.set(rowKey, node); else prSidebarRowRefs.delete(rowKey); }}
                    accessibilityLabel={`Filter PR repo ${repo.repoName}`}
                    selected={active}
                    onPress={() => repoFilter.set(active ? "" : repo.workspaceRepoId)}
                    class={`h-7 flex-row items-center gap-2 rounded-[9px] border px-2 hover:bg-[#ffffff0e] selected:bg-[#ffffff1c] ${
                      rowCursor() && !active ? "border-[#4b679e] bg-[#192030]" : "border-transparent"
                    }`}
                  >
                    <Icon name="folder" size={12} color={active ? "#7aa2f7" : "#7c7c8a"} />
                    <Text class={`min-w-0 flex-1 line-clamp-1 font-mono text-[11.5px] ${active ? "font-medium text-[#f0f0f5]" : "text-[#a9a9b7]"}`}>
                      {repo.repoName}
                    </Text>
                    <Text class="font-mono text-[10.5px] text-[#6d6d7b]">{count}</Text>
                  </Button>
                );
              })}
            </View>
          )}

          {props.onOpenWatchRules && (
            <View class="border-t border-[#1f1f26] pt-2">
              <Button
                ref={(node) => { if (node) prSidebarRowRefs.set("watch-rules", node); else prSidebarRowRefs.delete("watch-rules"); }}
                accessibilityLabel="Open PR watch rules"
                onPress={props.onOpenWatchRules}
                class={`h-7 flex-row items-center gap-2 rounded-lg border px-2 hover:bg-[#16161c] ${
                  isPaneFocused("sidebar") && effectivePrSidebarCursor() === "watch-rules"
                    ? "border-[#4b679e] bg-[#192030]"
                    : "border-transparent"
                }`}
              >
                <Icon name="eye" size={12} color="#7c7c8a" />
                <Text class="min-w-0 flex-1 text-[11.5px] text-[#9a9aa8]">
                  {activeRuleCount()} active watch {activeRuleCount() === 1 ? "rule" : "rules"}
                </Text>
                <Icon name="right" size={11} color="#6d6d7b" />
              </Button>
            </View>
          )}
        </Scroll>
  );

  let listScroll: ScrollRef | undefined;
  const listScrolled = signal(false);
  const renderPrDashboard = () => {
    return (
      <View
        ref={(node) => { prListContainerRef = node; }}
        focusable
        onFocusIn={() => setActivePane("pr-list")}
        class="min-h-0 min-w-0 flex-1 bg-dev-canvas"
      >
        {/* Filter & grouping toolbar */}
        <View class="shrink-0 flex-row flex-wrap items-center justify-between gap-2 border-b border-[#1b1b21] bg-dev-canvas px-4 py-2">
          <View class="min-w-0 max-w-full flex-row flex-wrap items-center gap-1.5">
            <View class="flex-row items-center gap-1.5 border-r border-[#24242b] pr-2">
              <Text class="text-[12px] font-medium text-dev-foreground">{activeView().label}</Text>
              <Text class="font-mono text-[11px] text-[#757584]">{visiblePrs().length}</Text>
            </View>
            <Popover placement="bottom" align="start" offset={6}
              open={listOptions() === "filter"}
              onOpenChange={({ open }) => listOptions.set(open ? "filter" : null)}
              popupClass={optionPopup} popupStyle={{ ...glassStyle, width: 256 }} popupMacos={popoverMacosProps}
              trigger={
                <Button accessibilityLabel="Filter pull requests" selected={listOptions() === "filter"} class={optionTrigger}>
                  <Icon name="sliders" size={12} />
                  <Text class={listOptions() === "filter" ? "text-[11.5px] text-white" : controlText}>Filter{stateFilter() !== "all" || authorFilter() || ciFilter() || !includeMerged() ? " •" : ""}</Text>
                </Button>
              }>
              <View class="gap-0.5 p-2">
                <Text class={optionHeading}>Status</Text>
                <View class="flex-row flex-wrap gap-y-0.5 pb-1.5">
                  {statusOptions().map((status) => (
                    <Button accessibilityLabel={`Filter PR status: ${status}`} selected={stateFilter() === status}
                      class={`${optionChip} w-1/2 justify-start px-1.5`}
                      onPress={() => batch(() => {
                        if (activeView().id === "merged") activeView.set(prViews[0]);
                        if (status === "merged") includeMerged.set(true);
                        stateFilter.set(status);
                      })}>
                      <Text class={stateFilter() === status ? "text-[11px] text-white" : controlText}>
                        {status === "all" ? "All" : `${status[0].toUpperCase()}${status.slice(1)} (${statusCounts()[status]})`}
                      </Text>
                    </Button>
                  ))}
                </View>
                <Text class={optionHeading}>CI Checks</Text>
                <View class="flex-row gap-1 pb-1.5">
                  {checkOptions().map((ci) => (
                    <Button accessibilityLabel={`Filter PR checks: ${ci || "all"}`} class={`${optionChip} flex-1 justify-center`}
                      selected={ciFilter() === ci} onPress={() => ciFilter.set(ci)}>
                      <Text class={ciFilter() === ci ? "text-[11px] text-white" : controlText}>{ci ? checkLabels[ci] : "All"}</Text>
                    </Button>
                  ))}
                </View>
                <Text class={optionHeading}>Author</Text>
                <Scroll class="max-h-[140px]" scrollbar={false}>
                  {["", ...authors()].map((author) => (
                    <Button accessibilityLabel={`Filter PR author: ${author || "all"}`} class="h-[25px] flex-row items-center rounded-md px-1.5 hover:bg-[#ffffff0e]"
                      selected={authorFilter() === author} onPress={() => authorFilter.set(author)}>
                      <Text class={`min-w-0 flex-1 line-clamp-1 ${author ? "font-mono text-[11px]" : "text-[12px]"} ${authorFilter() === author ? "text-white" : "text-[#aaaab8]"}`}>
                        {author ? `@${author}${ownAuthorNames().has(author) ? " (me)" : ""}` : "All authors"}
                      </Text>
                      {authorFilter() === author && <Icon name="check" size={11} />}
                    </Button>
                  ))}
                </Scroll>
                <Button accessibilityLabel="Include merged pull requests" selected={includeMerged()}
                  class="mt-1.5 flex-row items-center border-t border-[#ffffff18] px-1 pt-2"
                  onPress={() => batch(() => {
                    if (activeView().id === "merged") activeView.set(prViews[0]);
                    if (stateFilter() === "merged") stateFilter.set("all");
                    includeMerged.set(!includeMerged());
                  })}>
                  <Text class="flex-1 text-[11.5px] text-[#d6d6de]">Show merged ({statusCounts().merged})</Text>
                  <View class={`h-[13px] w-[23px] flex-row items-center rounded-full px-0.5 ${includeMerged() ? "justify-end bg-[#1084ff]" : "bg-[#51515c]"}`}>
                    <View class="h-[10px] w-[10px] rounded-full bg-white" />
                  </View>
                </Button>
              </View>
            </Popover>
          </View>
          <Popover placement="bottom" align="end" offset={6}
            open={listOptions() === "view"}
            onOpenChange={({ open }) => listOptions.set(open ? "view" : null)}
            popupClass={optionPopup} popupStyle={{ ...glassStyle, width: 228 }} popupMacos={popoverMacosProps}
            trigger={
              <Button accessibilityLabel="View pull requests" selected={listOptions() === "view"} class={optionTrigger}>
                <Icon name="listView" size={12} />
                <Text class={listOptions() === "view" ? "text-[11.5px] text-white" : controlText}>View</Text>
              </Button>
            }>
            <View class="p-2">
              <Text class={optionHeading}>Grouping</Text>
              {([["repo", "Repository", "folder"], ["status", "Status", "branch"], ["flat", "No grouping", "bubble"]] as const).map(([id, label, icon]) => (
                <Button accessibilityLabel={`Group PRs: ${label}`} selected={groupBy() === id} class={optionRow} onPress={() => groupBy.set(id)}>
                  <Icon name={icon} size={11} />
                  <Text class={`flex-1 text-[11.5px] ${groupBy() === id ? "text-white" : "text-[#aaaab8]"}`}>{label}</Text>
                  {groupBy() === id && <Icon name="check" size={11} />}
                </Button>
              ))}
              <View class="mt-2 border-t border-[#ffffff18] pt-1">
                <Text class={optionHeading}>Ordering</Text>
                {([["recent", "Recently updated"], ["unresolved", "Most unresolved"], ["size", "Largest diff"]] as const).map(([id, label]) => (
                  <Button accessibilityLabel={`Order PRs: ${label}`} selected={sortBy() === id} class={optionRow} onPress={() => sortBy.set(id)}>
                    <Text class={`flex-1 text-[11.5px] ${sortBy() === id ? "text-white" : "text-[#aaaab8]"}`}>{label}</Text>
                    {sortBy() === id && <Icon name="check" size={11} />}
                  </Button>
                ))}
              </View>
            </View>
          </Popover>
        </View>

        {!!listError() && (
          <Text role="alert" class="border-b border-[#4a262c] bg-[#241316] px-4 py-2 text-[11.5px] text-dev-error">{listError()}</Text>
        )}

        <Scroll accessibilityLabel="Pull request list" class="min-h-0 flex-1"
          ref={(node) => { listScroll = node; }}
          onScroll={({ offset }) => listScrolled.set(offset.y > 44)}>
          <View class="w-full">
            {visiblePrs().length === 0 ? (
              <View class="items-center gap-2 rounded-xl border border-[#22222a] bg-[#111115] px-6 py-10">
                <Icon name="branch" size={20} color="#666674" />
                <Text class="text-[12.5px] text-[#9595a1]">
                  {loadingList() && !listLoaded() ? "Loading pull requests…" : "No pull requests match these filters."}
                </Text>
              </View>
            ) : (
              groupedPrs().map((group) => {
                const unresolved = group.items.reduce((sum, pr) => sum + pr.unresolvedThreads, 0);
                const collapsed = () => !!collapsedGroups()[group.id];
                return (
                  <View>
                    {group.kind !== "flat" && (
                      <Button
                        accessibilityLabel={`Toggle PR group ${group.title}`}
                        onPress={() => collapsedGroups.update((prev) => ({ ...prev, [group.id]: !prev[group.id] }))}
                        class="h-[33px] flex-row items-center gap-2 border-b border-[#1b1b20] bg-[#0d0d11] px-4 hover:bg-dev-on-primary"
                      >
                        <Icon name={collapsed() ? "right" : "chevron"} size={11} color="#757584" />
                        <Icon name={group.kind === "repo" ? "folder" : "branch"} size={12} color="#77aaf9" />
                        <Text class="min-w-0 shrink line-clamp-1 text-[12px] font-medium text-[#e4e4ea]">{group.title}</Text>
                        <Text class="font-mono text-[10px] text-dev-subtle">
                          {group.items.length}
                        </Text>
                        <View class="flex-1" />
                        {unresolved > 0 && <Text class="font-mono text-[11px] text-[#777785]">{unresolved} unresolved</Text>}
                      </Button>
                    )}

                    {!collapsed() && (
                      <View>
                        {group.items.map((pr) => {
                          const badge = stateBadgeMeta(pr.state, pr.isDraft);
                          const decision = reviewDecisionMeta(pr.reviewDecision);
                          const checks = parseChecks(pr.checksJson);
                          const rollup = checksRollup(checks);
                          const isCursor = () => effectivePrCursorId() === pr.pullRequestId;
                          return (
                            <View
                              ref={(node) => {
                                if (node) prRowRefs.set(pr.pullRequestId, node);
                                else prRowRefs.delete(pr.pullRequestId);
                              }}
                              class={`group min-h-[55px] min-w-0 flex-row flex-wrap items-center gap-2 border-b px-4 py-2 hover:bg-[#ffffff0e] ${isCursor() ? "border-dev-divider bg-[#ffffff18]" : "border-[#19191e] bg-dev-canvas"}`}
                            >
                              <Button
                                accessibilityLabel={`Open PR #${pr.prNumber} ${pr.title}`}
                                selected={isCursor()}
                                onPress={() => selectPreview(pr.pullRequestId)}
                                class="min-w-[220px] flex-1 gap-1"
                              >
                                <View class="min-w-0 flex-row items-center gap-2">
                                  <View class="min-w-[56px] shrink-0 flex-row items-center gap-1" accessibilityLabel={badge.label}>
                                    <Icon name="branch" size={12} color={badge.color} />
                                    <Text class="font-mono text-[11px] text-[#808090]">#{pr.prNumber}</Text>
                                  </View>
                                  <Text class="min-w-0 shrink line-clamp-1 text-[13px] font-medium text-dev-foreground">
                                    {pr.title}
                                  </Text>
                                </View>

                                <View class="min-w-0 flex-row flex-wrap items-center gap-2 pl-16">
                                  {pr.author ? (
                                    <Text class="font-mono text-[11px] text-dev-caption">@{pr.author}</Text>
                                  ) : null}
                                  {pr.reviewRequested ? <Text class="text-[11px] text-[#76aafa]">Review requested</Text> : decision && (
                                    <Text class="text-[11px] font-medium" style={{ color: decision.color }}>
                                      {decision.label}
                                    </Text>
                                  )}
                                  {pr.taskIds.length ? (
                                    <View class="flex-row items-center gap-1">
                                      <Text class="text-[11px] text-[#5cc494]">Linked task</Text>
                                    </View>
                                  ) : null}
                                  {pr.updatedAtMs ? (
                                    <Text class="font-mono text-[10.5px] text-dev-placeholder">
                                      · {formatRelativeTime(pr.updatedAtMs)}
                                    </Text>
                                  ) : null}
                                </View>
                              </Button>

                              <View class="min-w-0 flex-row flex-wrap items-center gap-2">
                                <View class="w-9 flex-row items-center justify-end gap-1">
                                  {pr.unresolvedThreads > 0
                                    ? <><Icon name="bubble" size={10} color="#edbc51" /><Text accessibilityLabel={`${pr.unresolvedThreads} unresolved threads`} class="font-mono text-[11px] text-[#edbc51]">{pr.unresolvedThreads}</Text></>
                                    : <Text class="text-[11px] text-[#555563]">—</Text>}
                                </View>
                                <View class="w-[76px] flex-row items-center justify-end gap-1">
                                  {rollup && (
                                    <>
                                      <Icon name={rollup === "passed" ? "check" : rollup === "failed" ? "close" : "refresh"} size={11} color={checkColors[rollup]} />
                                      <Text class="font-mono text-[11px]" style={{ color: rollup === "passed" ? "#9292a0" : checkColors[rollup] }}>{checkLabels[rollup]}</Text>
                                    </>
                                  )}
                                </View>
                                <View class="min-w-[62px] items-end">
                                  <DiffTotals additions={pr.additions} deletions={pr.deletions} />
                                </View>
                                <Button
                                  accessibilityLabel={pr.watched ? `Unwatch PR #${pr.prNumber}` : `Watch PR #${pr.prNumber}`}
                                  selected={pr.watched}
                                  disabled={!!watchBusy()[pr.pullRequestId]}
                                  onPress={() => void toggleWatched(pr)}
                                  class="h-6 w-6 shrink-0 items-center justify-center rounded-md opacity-0 selected:opacity-100 group-hover:opacity-100 group-focus-within:opacity-100 hover:bg-[#23232c] disabled:opacity-50"
                                >
                                  <Icon name="eye" size={13} color={pr.watched ? "#6ea0f7" : "#5e5e6c"} />
                                </Button>
                                {pr.url ? (
                                  <IconButton
                                    label={`Open PR #${pr.prNumber} on GitHub`}
                                    icon="externalLink"
                                    size={11}
                                    class="h-6 w-6 opacity-0 group-hover:opacity-100 group-focus-within:opacity-100"
                                    onPress={() => void openUrl(pr.url).catch(() => {})}
                                  />
                                ) : null}
                              </View>
                            </View>
                          );
                        })}
                      </View>
                    )}
                  </View>
                );
              })
            )}
          </View>
        </Scroll>
      </View>
    );
  };

  const viewedCount = computed(() => (diff()?.files ?? []).filter((file) => viewedFiles()?.has(file.path)).length);
  const toggleViewed = (path: string): boolean => {
    const key = revisionKey();
    if (!key) return false;
    const viewed = new Set(viewedFiles());
    const nextViewed = !viewed.has(path);
    if (nextViewed) viewed.add(path);
    else viewed.delete(path);
    viewedByRevision.update((revisions) => new Map(revisions).set(key, viewed));
    return nextViewed;
  };

  const fileTree = computed(() => buildFileTree(filteredDiffFiles(), (file) => file.path));
  const folderExpansion = createFolderExpansion(selectedPrId);

  const renderFileNavigator = () => (
    <View
      ref={(node) => { fileNavContainerRef = node; }}
      focusable
      class="relative min-h-0 flex-1"
    >
      {fileSearchOpen() && (
        <View class="shrink-0 px-2 pb-2">
          <View class="h-[29px] flex-row items-center gap-1.5 rounded-lg border border-[#24242b] bg-[#0a0a0c] px-2">
            <Icon name="search" size={12} color="#797987" />
            <Input
              ref={(node) => { fileSearchInput = node; }}
              autoFocus
              accessibilityLabel="Filter changed files"
              value={fileSearch()}
              onChange={({ value }) => fileSearch.set(value)}
              placeholder="Filter changed files…"
              autoCorrect={false}
              autoCapitalize="none"
              class="h-full min-w-0 flex-1 text-[11.5px] text-[#e5e5ec] placeholder:text-[#777782]"
            />
            {fileSearch() ? (
              <IconButton label="Clear file filter" icon="close" size={10} class="h-5 w-5" onPress={() => fileSearch.set("")} />
            ) : null}
          </View>
        </View>
      )}
      <View class="shrink-0 gap-3 px-1.5 pb-1">
        <View class="flex-row items-center gap-0.5 rounded-lg border border-[#29292e] bg-[#19191f] p-0.5">
          <Button
            accessibilityLabel="Changed files"
            selected={fileTab() === "files"}
            onPress={() => fileTab.set("files")}
            class="h-6 flex-1 flex-row items-center justify-center gap-1 rounded-md hover:bg-[#23232a] selected:bg-[#323238]"
          >
            <Text class="text-[11px] font-medium text-[#e1e1e7]">Files</Text>
            <Text class="font-mono text-[10px] text-[#91919d]">{diff()?.files.length ?? 0}</Text>
          </Button>
          <Button
            accessibilityLabel="Unresolved threads"
            selected={fileTab() === "unresolved"}
            onPress={() => fileTab.set("unresolved")}
            class="h-6 flex-1 flex-row items-center justify-center gap-1 rounded-md hover:bg-[#23232a] selected:bg-[#323238]"
          >
            <Text class="text-[11px] text-[#b4b4bf]">Unresolved</Text>
            {unresolvedThreads().length > 0 && <CountBadge count={unresolvedThreads().length} />}
          </Button>
        </View>
        <View class="gap-1.5 rounded-lg border border-dev-divider bg-[#0c0d11] p-2">
          <View class="flex-row items-center justify-between gap-1">
            <Text class="text-[10.5px] text-[#a1a1ad]">Review progress</Text>
            <Text class="font-mono text-[10px] text-[#9696a1]">{viewedCount()}/{diff()?.files.length ?? 0} viewed</Text>
          </View>
          <View class="h-[3px] overflow-hidden rounded-full bg-[#28282e]">
            <View class="h-full rounded-full bg-[#65bc96]" style={{ width: `${100 * viewedCount() / Math.max(1, diff()?.files.length ?? 0)}%` }} />
          </View>
        </View>
      </View>

      <Scroll class="min-h-0 flex-1">
        {fileTab() === "files" ? (
          <View class="gap-1 p-2">
            <View class="flex-row items-center gap-1.5 px-1 py-1">
              <Icon name="folder" size={12} color="#83a9eb" />
              <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[10.5px] text-[#d5d5df]">{selectedPr()?.repoName || "Changed files"}</Text>
              <DiffTotals additions={totals().additions} deletions={totals().deletions} />
            </View>
            <FileTree
              branch={fileTree()}
              expansion={folderExpansion}
              folderLabel="PR folder"
              renderFile={(file, name) => {
                const viewed = () => viewedFiles()?.has(file.path);
                const unresolvedCount = () => unresolvedByFile().get(file.path)?.length ?? 0;
                const draftCount = () => draftsByFile().get(file.path)?.length ?? 0;
                const isCursor = () => isPaneFocused("diff-files") && effectiveFileCursorPath() === file.path;
                return (
                  <Button
                    accessibilityLabel={`View diff file ${file.path}`}
                    selected={activeFile()?.path === file.path || isCursor()}
                    onPress={() => jumpToFile(file.path)}
                    class={`h-[26px] min-w-0 flex-row items-center gap-1 rounded-md border pl-[14px] pr-1 hover:bg-[#1b1b20] ${
                      isCursor()
                        ? "border-dev-cursor bg-dev-cursor-fill"
                        : "border-transparent selected:bg-[#26262d]"
                    }`}
                  >
                    {viewed()
                      ? <Icon name="checkCircle" size={12} color="#44c797" />
                      : <FileLanguageIcon name={name} size={13} />}
                    <Text class={`min-w-0 flex-1 line-clamp-1 font-mono text-[10.5px] ${viewed() ? "text-[#8e9b95]" : "text-[#d1d1da]"}`}>{name}</Text>
                    {unresolvedCount() > 0 && <><Icon name="bubble" size={10} color="#edbc66" /><CountBadge count={unresolvedCount()} /></>}
                    {draftCount() > 0 && <Text class="shrink-0 rounded bg-[#302543] px-1 font-mono text-[10px] text-[#cbb8ff]">{draftCount()}</Text>}
                    <DiffTotals additions={file.additions} deletions={file.deletions} />
                  </Button>
                );
              }}
            />
          </View>
        ) : (
          <View class="gap-1 p-2">
            {unresolvedThreads().length === 0 && <Text class="px-1 py-2 text-[11.5px] text-[#92929e]">No unresolved threads.</Text>}
            <Each of={unresolvedThreads()} key={(comment) => comment.threadId || comment.commentId}>
              {(comment) => {
                const inDiff = () => diff()?.files.some((file) => file.path === comment().filePath);
                return (
                  <Button
                    accessibilityLabel={`Open thread by ${comment().author || "reviewer"} in ${comment().filePath}`}
                    disabled={!inDiff() && !comment().url}
                    onPress={() => {
                      const item = comment();
                      if (inDiff() && !item.outdated) {
                        jumpToFile(item.filePath, { side: toDiffSide(item.side), startLine: item.line, endLine: item.line });
                      } else if (item.url) void openUrl(item.url).catch(() => {});
                      else jumpToFile(item.filePath);
                    }}
                    class="gap-0.5 rounded-md border border-[#30281b] bg-[#181512] px-2 py-1.5 hover:bg-[#242017]"
                  >
                    <Text class="line-clamp-1 font-mono text-[10px] text-[#edbc66]">{comment().filePath}:{comment().line}</Text>
                    <Text class="line-clamp-1 text-[10px] font-semibold text-[#d4d4dc]">{comment().author || "Reviewer"}</Text>
                    <Text class="line-clamp-2 text-[11px] text-[#a8a8b2]">{comment().body}</Text>
                  </Button>
                );
              }}
            </Each>
          </View>
        )}
      </Scroll>
    </View>
  );

  let diffScroll: ScrollRef | undefined;
  let diffOffset = 0;

  function ReviewDiffFile(props: { file: PrDiffFileDto }) {
    const path = props.file.path;
    const collapsed = signal(!!viewedFiles()?.has(path));
    const showResolved = signal(false);
    const maxHeight = 1600;
    const contentHeight = signal(120);
    const height = computed(() => Math.max(25, Math.min(maxHeight, contentHeight())));
    const hasHunks = computed(() => /^@@ /m.test(props.file.patch));
    const lineMap = computed(() => createPrDiffLineMap(props.file.patch));
    const resolvedCount = computed(() => (commentsByFile().get(path) ?? []).filter((comment) => comment.resolved).length);
    const fileDraftCount = computed(() => draftsByFile().get(path)?.length ?? 0);
    const annotations = computed<DiffAnnotation[]>(() => {
      const map = lineMap();
      const atFileLine = (id: string, side: DiffLineRange["side"], fileLine: number) => {
        const line = map.toDiffLine(side, fileLine);
        return line === undefined ? [] : [{ id, side, line }];
      };
      const threadSeen = new Set<string>();
      const github = (commentsByFile().get(path) ?? []).flatMap((comment) => {
        const key = comment.threadId || comment.commentId;
        if (threadSeen.has(key)) return [];
        threadSeen.add(key);
        if (comment.resolved && !showResolved()) return [];
        return atFileLine(`thread:${key}`, toDiffSide(comment.side), comment.line);
      });
      const drafts = (draftsByFile().get(path) ?? []).flatMap((draft) =>
        atFileLine(`draft:${draft.draftId}`, toDiffSide(draft.side), draft.lineEnd || draft.lineStart));
      const pending = composer();
      const inline = pending ?? selection();
      if (inline?.path !== path) return [...github, ...drafts];
      return [...github, ...drafts, ...atFileLine(pending ? "composer" : "selection", inline.range.side, inline.range.endLine)];
    });
    let jumpRange: PrFileLineRange | undefined;
    let selectingWithPointer = false;
    let pointerSelection: DiffLineRange | null | undefined;
    const selectLines = (nativeRange: DiffLineRange | null) => {
      const range = nativeRange && lineMap().toFileRange(nativeRange);
      if (range) {
        const oldPath = selection()?.path;
        if (oldPath && oldPath !== path) fileRefs.get(oldPath)?.diff?.setSelectedLines(null);
        batch(() => {
          activeFilePath.set(path);
          selection.set({ path, range });
        });
      } else if (selection()?.path === path) {
        selection.set(null);
      }
    };

    const refs: FileRefs = {
      lineMap,
      selectLines,
      async revealHunk(hunkIndex) {
        const node = refs.diff;
        if (!node || collapsed()) return;
        try {
          const [bounds, position, viewport] = await Promise.all([
            node.hunkBounds(), node.node.measure(), diffScroll?.measure(),
          ]);
          if (fileRefs.get(path) !== refs) return;
          const hunk = bounds.find((item) => item.index === hunkIndex);
          if (hunk && position && viewport) {
            const rowY = hunk.bounds.origin.y;
            const innerOffset = Math.min(rowY, Math.max(0, contentHeight() - height()));
            node.setScrollOffset({ x: 0, y: innerOffset });
            const fileTop = diffOffset + position.pagePosition.y - viewport.pagePosition.y;
            const nextOuterY = Math.max(0, fileTop + rowY - innerOffset - 36);
            diffOffset = nextOuterY;
            diffScroll?.scrollTo({ y: nextOuterY, animated: false });
          } else {
            refs.card?.reveal({ animated: false });
          }
        } catch {
          refs.card?.reveal({ animated: false });
        }
      },
      setCollapsed: collapsed.set,
      toggleCollapse() {
        if (!collapsed()) refs.diff = undefined;
        collapsed.update((value) => !value);
      },
      jump(range) {
        const wasCollapsed = collapsed();
        collapsed.set(false);
        if (range && hasHunks()) {
          jumpRange = range;
          if (!wasCollapsed && refs.diff) void applyJump(refs.diff);
        } else {
          refs.card?.reveal({ animated: false });
        }
      },
    };
    fileRefs.set(path, refs);
    cleanup(() => {
      if (fileRefs.get(path) === refs) fileRefs.delete(path);
    });

    const finishPointerSelection = () => {
      selectingWithPointer = false;
      if (pointerSelection === undefined) return;
      const range = pointerSelection;
      pointerSelection = undefined;
      selectLines(range);
    };

    const applyJump = async (node: DiffViewRef) => {
      const requested = jumpRange;
      if (!requested) return;
      jumpRange = undefined;
      const range = lineMap().toDiffRange(requested);
      if (!range) return;
      node.setSelectedLines(range);
      try {
        const [hunks, bounds, position, viewport] = await Promise.all([
          node.hunks(), node.hunkBounds(), node.node.measure(), diffScroll?.measure(),
        ]);
        if (fileRefs.get(path) !== refs || selection()?.range !== requested) return;
        const next = hunks.find((hunk) =>
          (range.side === "new" ? hunk.newStart + hunk.newLines : hunk.oldStart + hunk.oldLines) > range.start);
        const target = next ?? hunks[hunks.length - 1];
        const hunk = bounds.find((item) => item.index === target?.index);
        if (target && hunk && position && viewport) {
          const start = range.side === "new" ? target.newStart : target.oldStart;
          const preceding = range.side === "new" && diffLayout() === "unified" ? target.oldLines : 0;
          const rowsIntoHunk = range.start < start ? 0 : preceding + range.start - start;
          const rowY = hunk.bounds.origin.y + Math.min(Math.max(0, hunk.bounds.size.height - diffLineHeight), rowsIntoHunk * diffLineHeight);
          const innerOffset = Math.min(rowY, Math.max(0, contentHeight() - height()));
          node.setScrollOffset({ x: 0, y: innerOffset });
          const fileTop = diffOffset + position.pagePosition.y - viewport.pagePosition.y;
          diffScroll?.scrollTo({ y: Math.max(0, fileTop + rowY - innerOffset - 36), animated: false });
        } else {
          refs.card?.reveal({ animated: false });
        }
      } catch {
        refs.card?.reveal({ animated: false });
      }
    };

    const referenceFile = async () => {
      const node = refs.diff;
      if (!node || collapsed()) return;
      const first = (await node.hunks())[0];
      if (!first || fileRefs.get(path) !== refs) return;
      const side = first.newLines > 0 ? "new" : "old";
      const line = side === "new" ? first.newStart : first.oldStart;
      const range = lineMap().toFileRange({ side, start: line, end: line });
      if (range) await attachDiffAnchor(path, range);
    };

    return (
      <View
        ref={(card) => { refs.card = card; }}
        accessibilityLabel={`File diff ${path}`}
        onTouchStartCapture={() => { selectingWithPointer = true; }}
        onTouchEndCapture={finishPointerSelection}
        onTouchCancelCapture={finishPointerSelection}
        onMouseUp={finishPointerSelection}
        class={`shrink-0 overflow-hidden rounded-[10px] border bg-[#0d0e11] ${activeFile()?.path === path ? "border-[#3a3a42]" : "border-[#28282e]"}`}
      >
        <View class={`flex-row flex-wrap items-center justify-between gap-1 bg-[#121317] px-2 py-1 ${collapsed() ? "" : "border-b border-[#29292e]"}`}>
          <Button
            accessibilityLabel={`${collapsed() ? "Expand" : "Collapse"} diff ${path}`}
            onPress={() => {
              if (!collapsed()) refs.diff = undefined;
              collapsed.update((value) => !value);
            }}
            class="h-6 min-w-0 flex-1 flex-row items-center gap-1.5 rounded px-1 hover:bg-[#202024]"
          >
            <Icon name={collapsed() ? "right" : "chevron"} size={12} color="#878794" />
            <Text class="min-w-0 shrink line-clamp-1 font-mono text-[11.5px] font-medium text-[#e5e5eb]">{path}</Text>
            <DiffTotals additions={props.file.additions} deletions={props.file.deletions} />
            {(unresolvedByFile().get(path)?.length ?? 0) > 0 && <CountBadge count={unresolvedByFile().get(path)!.length} label="unresolved" />}
            {fileDraftCount() > 0 && (
              <Text class="shrink-0 rounded border border-[#40345c] bg-[#272138] px-1 font-mono text-[10px] text-[#cbb8ff]">
                {fileDraftCount()} {fileDraftCount() === 1 ? "draft" : "drafts"}
              </Text>
            )}
          </Button>
          <View class="shrink-0 flex-row items-center gap-1">
            {resolvedCount() > 0 && (
              <Button
                accessibilityLabel={`${showResolved() ? "Hide" : "Show"} resolved comments in ${path}`}
                selected={showResolved()}
                class="h-6 justify-center rounded-md px-1.5 hover:bg-[#232328]"
                onPress={() => showResolved.update((value) => !value)}
              >
                <Text class={controlText}>{showResolved() ? "Hide" : "Show"} {resolvedCount()} resolved</Text>
              </Button>
            )}
            {hasHunks() && !collapsed() && (
              <Button
                accessibilityLabel={`Reference first change in ${path}`}
                class="h-6 flex-row items-center gap-1 rounded-md px-2 hover:bg-[#232328]"
                onPress={() => void referenceFile().catch((error) => {
                  if (!disposed && fileRefs.get(path) === refs) convActionError.set(String(error));
                })}
              >
                <Icon name="clip" size={11} color="#86a7df" />
                <Text class={controlText}>Reference</Text>
              </Button>
            )}
            <Button
              accessibilityLabel={`Mark ${path} as ${viewedFiles()?.has(path) ? "unviewed" : "viewed"}`}
              selected={viewedFiles()?.has(path)}
              class="h-6 shrink-0 flex-row items-center gap-1 rounded-md px-1.5 hover:bg-[#232328]"
              onPress={() => {
                const nowViewed = toggleViewed(path);
                if (nowViewed) {
                  refs.diff = undefined;
                  collapsed.set(true);
                } else {
                  collapsed.set(false);
                }
              }}
            >
              <View
                class={`h-[11px] w-[11px] items-center justify-center rounded-[2px] border ${
                  viewedFiles()?.has(path)
                    ? "border-[#44c797] bg-[#44c797]"
                    : "border-[#686873]"
                }`}
              >
                {viewedFiles()?.has(path) && <Icon name="check" size={9} color="#0d1b15" />}
              </View>
              <Text class={viewedFiles()?.has(path) ? "text-[11px] font-medium text-[#6ad3a6]" : controlText}>Viewed</Text>
            </Button>
          </View>
        </View>

        {!collapsed() && (hasHunks() ? (
            <DiffView
              ref={(node) => {
                refs.diff = node;
                const selected = selection();
                if (selected?.path === path) node.setSelectedLines(lineMap().toDiffRange(selected.range) ?? null);
              }}
              class="w-full shrink-0"
              style={{ height: height() }}
              patch={props.file.patch}
              language={path}
              layout={diffLayout()}
              fontSize={scaleFont(12)}
              lineHeight={Math.round(diffLineHeight * appFontScale())}
              indicators="classic"
              inline="wordAlt"
              classes={{
                lineAdded: "bg-[#12201c]",
                lineDeleted: "bg-[#251519]",
                separator: "border-y border-[#25252a] bg-[#0f0f13] font-mono text-[10.5px] text-[#669be7]",
              }}
              annotations={annotations()}
              renderAnnotation={renderAnnotationCard}
              onScroll={({ contentSize }) => contentHeight.set(Math.ceil(contentSize.height))}
              onHunkBoundsChange={() => {
                if (jumpRange && refs.diff) void applyJump(refs.diff);
              }}
              onLineSelectionChange={({ range }) => {
                // Inserting the action row during a drag would move the lines under the pointer.
                if (selectingWithPointer) pointerSelection = range;
                else selectLines(range);
              }}
            />
        ) : (
          <Text class="px-3 py-2 text-[11.5px] text-[#92929e]">No textual changes in this file.</Text>
        ))}
      </View>
    );
  }

  const renderChat = () => {
    const pr = selectedPr();
    const snap = convSnapshot();
    if (!pr) return null;
    const scope = reviewScope;

    const sendPrompt = (prompt: string) => void submitPrMessage(prompt, false);
    const ReviewPrompts = () => (
      <View class="w-full gap-1.5">
        <Button
          class="h-[30px] w-full flex-row items-center gap-2 rounded-md border border-[#24242a] px-2 hover:bg-[#1b1b22]"
          disabled={convActionBusy() || props.instances.length === 0}
          onPress={() => sendPrompt("Review this pull request and draft inline comments for actionable findings.")}
        >
          <Icon name="right" size={11} /><Text class={controlText}>Review PR &amp; draft line comments</Text>
        </Button>
        <Button
          class="h-[30px] w-full flex-row items-center gap-2 rounded-md border border-[#24242a] px-2 hover:bg-[#1b1b22]"
          disabled={convActionBusy() || props.instances.length === 0}
          onPress={() => sendPrompt("Check the unresolved GitHub review threads and summarize what still needs attention.")}
        >
          <Icon name="right" size={11} /><Text class={controlText}>Check unresolved comments</Text>
        </Button>
      </View>
    );
    const convActions = createConversationActions({
      scope: () => ({ workspaceId: workspaceId(), profileId: "" }),
      prefix: "pr",
      onAfter: async () => {
        const active = convSnapshot();
        if (!active) return;
        const updated = await ThreadHost.getConversation(
          workspaceId(),
          "",
          active.summary.conversationId,
          timelinePageSize,
          0,
        );
        if (selectionIsCurrent(scope)) convSnapshot.set(updated);
      },
      onError: (msg) => {
        if (selectionIsCurrent(scope)) convActionError.set(msg);
      },
      setBusy: (busy) => {
        if (selectionIsCurrent(scope)) convActionBusy.set(busy);
      },
      isBusy: () => convActionBusy(),
      isCurrent: () => selectionIsCurrent(scope),
    });
    return (
      <>
        {snap ? (
          <WorkspaceConversation
            unreadAttemptId={props.unreadAttempt(snap.summary.conversationId)}
            onResultSeen={(attemptId) => props.onResultSeen(snap.summary.conversationId, attemptId)}
            snapshot={snap}
            workspaceId={workspaceId()}
            sidePane
            composerActions={<ReviewPrompts />}
            emptyState={(
              <View class="w-full max-w-[264px] items-center gap-2">
                <View class="h-8 w-8 items-center justify-center rounded-xl border border-[#353040] bg-[#1b1821]">
                  <Icon name="branch" size={17} color="#bba6f3" />
                </View>
                <Text class="text-center text-[13px] font-semibold text-[#eeeef2]">PR #{pr.prNumber} AI Review Session</Text>
                <Text class="text-center text-[12px] leading-[18px] text-[#9a9aaa]">Summarize this pull request or ask below to review changes and draft inline comments.</Text>
                <Button
                  accessibilityLabel="Summarize PR"
                  class="mt-2 h-7 w-full flex-row items-center justify-center gap-2 rounded-md border border-transparent bg-[#ffffff22] hover:bg-[#303038]"
                  disabled={convActionBusy() || props.instances.length === 0}
                  onPress={() => sendPrompt("Summarize this pull request, including its purpose, major changes, and relevant test or review risks.")}
                >
                  <Icon name="spark" size={12} color="#bba6f3" />
                  <Text class="text-[12px] font-medium text-dev-foreground">Summarize PR</Text>
                </Button>
                <ReviewPrompts />
                <Text class="mt-1 border-t border-[#28282d] pt-2 font-mono text-[10px] text-[#8c8c9a]">
                  {diff()?.files.length ?? 0} files · {unresolvedThreads().length} unresolved · {shortSha(pr.headOid)}
                </Text>
              </View>
            )}
            instances={[...props.instances]}
            selection={convSelection()}
            draft={convDraft()}
            draftAnchors={convDraftAnchors()}
            composerFocusRequest={composerFocusRequest()}
            onOpenArtifactAnchor={openDiffAnchor}
            onRemoveArtifactAnchor={(anchor) =>
              convDraftAnchors.update((prev) => prev.filter((item) => item !== anchor))
            }
            onOpenArtifact={(artifact) => props.onOpenArtifactRevision?.(artifact.artifactId, artifact.rev)}
            onOpenArtifactRevision={(id, rev) => props.onOpenArtifactRevision?.(id, rev)}
            onOpenWiki={props.onOpenWiki}
            onLoadEarlier={async () => {
              const firstSeq = snap.items[0]?.itemSeq ?? 0;
              if (!firstSeq) return;
              const earlier = await ThreadHost.getConversation(workspaceId(), "", snap.summary.conversationId, timelinePageSize, firstSeq);
              if (selectionIsCurrent(scope)) {
                convSnapshot.update((prev) => prev ? { ...prev, items: [...earlier.items, ...prev.items] } : earlier);
              }
            }}
            liveSteps={convStream.stepsFor(snap.summary.conversationId)}
            actionBusy={convActionBusy()}
            actionError={convActionError()}
            onDraft={(text) => convDraft.set(text)}
            onSubmit={(text) => void submitPrMessage(text)}
            onCompact={() => void submitPrMessage("/compact", false)}
            onSelectionChange={(selection) => convSelection.set(selection)}
            onStopBackgroundWork={(owner) => void convActions.stopBackgroundWork(owner)}
            onCancelAttempt={(attemptId) => void convActions.cancelAttempt(attemptId)}
            onCancelQueuedWork={(requestId) => void convActions.cancelQueuedWork(requestId)}
            onRetryRequest={(requestId) => void convActions.retryRequest(requestId)}
            onResolveUncertain={(attemptId, resolution) => void convActions.resolveUncertain(attemptId, resolution)}
            onAnswerRequest={(requestId, decision, answerJson) => void convActions.answerRequest(requestId, decision, answerJson)}
          />
        ) : (
          <View class="flex-1 items-center justify-center gap-2 p-4">
            {convActionError() ? (
              <>
                <Text role="alert" class="text-center text-[11.5px] text-dev-error">{convActionError()}</Text>
                <Button
                  class={controlClass}
                  onPress={() => {
                    convActionError.set("");
                    void loadOrCreatePrConversation(workspaceId(), pr);
                  }}
                >
                  <Text class={controlText}>Retry review chat</Text>
                </Button>
              </>
            ) : <Text class="text-[12px] text-[#9494a2]">Preparing PR review thread…</Text>}
          </View>
        )}
      </>
    );
  };

  const renderDiff = () => (
    <Scroll
      ref={(node) => { diffScroll = node; }}
      accessibilityLabel="Pull request diff"
      class="min-h-0 min-w-0 flex-1 bg-dev-canvas"
      onScroll={({ offset }) => {
        diffOffset = offset.y;
        reviewScrolled.set(offset.y > 44);
      }}
    >
      <View class="min-w-0 gap-2.5 px-4 py-2.5">
        {!!selectedPr()?.body && (
          <View class="overflow-hidden rounded-[10px] border border-dev-divider bg-[#111216]">
            <Button accessibilityLabel="Toggle PR description" class="h-8 flex-row items-center gap-2 px-3" onPress={() => descriptionOpen.update((v) => !v)}>
              <Icon name={descriptionOpen() ? "chevron" : "right"} size={11} />
              <Text class="text-[12px] font-medium text-dev-body">Description</Text>
              <Text class="font-mono text-[10.5px] text-dev-subtle">@{selectedPr()?.author} · {formatRelativeTime(selectedPr()?.updatedAtMs ?? 0)}</Text>
            </Button>
            {descriptionOpen() && <View class="border-t border-dev-divider p-3">
              <TextView classes={{
                root: "gap-2 text-[12.5px] leading-[19px] text-dev-secondary",
                paragraph: "m-0 text-[12.5px] leading-[19px] text-dev-secondary",
                code: "rounded bg-dev-inline-code px-1 font-mono text-[11.5px] text-dev-body",
              }} markdown={selectedPr()!.body} options={{ html: false, images: false }} selectable links="report" />
            </View>}
          </View>
        )}
        {showGeneralComments() && generalComments().length > 0 && (
          <View class="gap-1.5">
            {generalComments().map((comment) => (
              <View class="gap-0.5 rounded-md border border-[#28282e] bg-[#17171b] px-2.5 py-2">
                <Text class="text-[11px] font-semibold text-[#dcdce6]">@{comment.author || "reviewer"}</Text>
                <Text class="text-[11.5px] text-dev-secondary">{comment.body}</Text>
              </View>
            ))}
          </View>
        )}
        <Each of={diff()?.files ?? []} key={(file) => `${diffCardVersion()}:${file.path}`}>
          {(file) => <ReviewDiffFile file={file()} />}
        </Each>
        {(diff()?.files.length ?? 0) === 0 && (
          <Text class="px-3 py-5 text-center text-[12px] text-[#9494a2]">
            {loadingDetail() ? "Loading pull request diff…" : "No diff files available for this pull request."}
          </Text>
        )}
      </View>
    </Scroll>
  );

  const renderReview = () => {
    const pr = selectedPr();
    if (!pr) {
      return (
        <View class="min-w-0 flex-1 items-center justify-center gap-2 p-4">
          {detailError() ? (
            <>
              <Text role="alert" class="text-center text-[12px] text-dev-error">{detailError()}</Text>
              <Button class={controlClass} onPress={() => void loadPrDetail(selectedPrId())}><Text class={controlText}>Retry pull request</Text></Button>
            </>
          ) : (
            <Text class="text-[12px] text-[#9292a0]">{selectedPrId() ? "Loading pull request…" : "Select a pull request to review."}</Text>
          )}
        </View>
      );
    }

    const badge = stateBadgeMeta(pr.state, pr.isDraft);
    const decision = reviewDecisionMeta(pr.reviewDecision);
    const checks = parseChecks(pr.checksJson);
    const rollup = checksRollup(checks);
    const queuedCount = () => queuedDrafts().length;

    const renderReviewSubHeader = () => (
      <>
        <View class="shrink-0 gap-1.5 bg-dev-canvas px-2.5">
          {reviewOptions() && (
            <View class="min-w-0 flex-row flex-wrap items-center gap-x-2 gap-y-1 pb-2">
              <IconButton
                label="Sync pull requests"
                icon="refresh"
                size={12}
                class="h-6 w-6"
                disabled={syncing()}
                onPress={() => void syncWorkspacePrs()}
              />
              <Button
                accessibilityLabel="Materialize read-only PR checkout"
                disabled={materializingCheckout()}
                onPress={() => void materializeCheckout()}
                class={controlClass}
              >
                <Icon name="folder" size={12} color="#868692" />
                <Text class={controlText}>{materializingCheckout() ? "Checking out…" : checkoutPath() ? "Checkout ready" : "Checkout"}</Text>
              </Button>
              {renderWatchButton(pr)}
              {pr.state === "open" && !pr.isDraft && (
                <Button
                  accessibilityLabel="Open merge PR bar"
                  selected={mergeBarOpen()}
                  disabled={mergingPr()}
                  onPress={() => mergeBarOpen.update((v) => !v)}
                  class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-[#2c5742] bg-[#14271e] px-2 hover:bg-[#1a3428] selected:bg-[#1f3f30] disabled:opacity-45"
                >
                  <Icon name="check" size={11} color="#6ad3a6" />
                  <Text class="text-[11px] font-medium text-[#8ee3be]">Merge</Text>
                </Button>
              )}
              {rollup && (
                <View class="flex-row items-center gap-1">
                  {checks.some((c) => c.status === "failed") && (
                    <Button
                      accessibilityLabel="Re-run failed CI checks"
                      disabled={rerunningChecks()}
                      onPress={() => void submitRerunChecks(true)}
                      class="h-5 rounded border border-[#4f3235] bg-[#241517] px-1.5 hover:bg-[#311b1e] disabled:opacity-45"
                    >
                      <Text class="text-[10px] text-dev-error-label">{rerunningChecks() ? "Re-running…" : "Re-run failed"}</Text>
                    </Button>
                  )}
                  <Button
                    accessibilityLabel="Re-run all CI checks"
                    disabled={rerunningChecks()}
                    onPress={() => void submitRerunChecks(false)}
                    class="h-5 rounded border border-dev-outline bg-[#18181f] px-1.5 hover:bg-[#23232c] disabled:opacity-45"
                  >
                    <Text class="text-[10px] text-dev-secondary">{rerunningChecks() ? "Re-running…" : "Re-run CI"}</Text>
                  </Button>
                </View>
              )}
              <Text class="text-[11px]" style={{ color: badge.color }}>{badge.label}</Text>
              {!!pr.repoName && <Text class="font-mono text-[10.5px] text-[#aaaab5]">{pr.repoName}</Text>}
              {!!pr.author && <Text class="text-[10.5px] text-[#8c8c99]">@{pr.author}</Text>}
              <Text class="min-w-0 line-clamp-1 rounded border border-[#28282d] bg-[#17171a] px-1 font-mono text-[10px] text-[#9d9daa]">{pr.headRef} → {pr.baseRef}</Text>
              <TaskLinkMenu workspaceId={workspaceId()} entityId={pr.pullRequestId} kind="pull request"
                linkedTaskIds={pr.taskIds} onLinked={(taskId) => {
                  const addTask = (record: PullRequestDto) => record.taskIds.includes(taskId)
                    ? record : { ...record, taskIds: [...record.taskIds, taskId] };
                  selectedPr.update((record) => record?.pullRequestId === pr.pullRequestId ? addTask(record) : record);
                  prs.update((records) => records.map((record) => record.pullRequestId === pr.pullRequestId ? addTask(record) : record));
                }} />
              {decision && <Text class="rounded border px-1 text-[10px]" style={{ color: decision.color, backgroundColor: decision.bg, borderColor: decision.border }}>{decision.label}</Text>}
              {!!pr.url && <IconButton label="Open PR on GitHub" icon="externalLink" size={12} class="h-5 w-5" onPress={() => void openUrl(pr.url).catch(() => detailError.set("Could not open PR in browser."))} />}
              {generalComments().length > 0 && (
                <Button accessibilityLabel="Toggle general PR comments" onPress={() => showGeneralComments.update((value) => !value)} class="h-5 items-center justify-center rounded px-1 hover:bg-[#222228]">
                  <Text class="text-[10.5px] text-[#9bb8f5]">{showGeneralComments() ? "Hide" : "Show"} {generalComments().length} general {generalComments().length === 1 ? "comment" : "comments"}</Text>
                </Button>
              )}
              <View class="min-w-0 flex-1" />
              <Button accessibilityLabel="Toggle diff layout" onPress={() => diffLayout.update((layout) => layout === "split" ? "unified" : "split")} class="h-5 items-center justify-center rounded border border-[#29292f] px-1.5 hover:bg-[#232328]">
                <Text class={controlText}>{diffLayout() === "split" ? "Split" : "Unified"}</Text>
              </Button>
            </View>
          )}

          {mergeBarOpen() && pr.state === "open" && !pr.isDraft && (
            <View class="flex-row flex-wrap items-center gap-2 rounded-lg border border-[#2c5742] bg-[#111f19] px-2.5 py-2">
              <Text class="text-[11.5px] font-medium text-[#9ce5c4]">Merge #{pr.prNumber}</Text>
              <View class="flex-row items-center rounded-md border border-[#293d33] bg-[#0d1612] p-0.5">
                {(["squash", "merge", "rebase"] as const).map((method) => (
                  <Button
                    accessibilityLabel={`Merge method ${method}`}
                    selected={mergeMethod() === method}
                    disabled={mergingPr()}
                    onPress={() => mergeMethod.set(method)}
                    class="h-5 rounded px-2 hover:bg-[#192b22] selected:bg-[#213b2e]"
                  >
                    <Text class={`text-[10.5px] ${mergeMethod() === method ? "font-semibold text-[#c5f5de]" : "text-[#84a696]"}`}>
                      {method === "squash" ? "Squash" : method === "merge" ? "Merge" : "Rebase"}
                    </Text>
                  </Button>
                ))}
              </View>
              <Button
                accessibilityLabel="Delete head branch after merge"
                selected={mergeDeleteBranch()}
                disabled={mergingPr()}
                onPress={() => mergeDeleteBranch.update((v) => !v)}
                class="h-6 rounded border border-[#293d33] px-2 hover:bg-[#192b22] selected:border-[#3e6b54] selected:bg-[#1c3328]"
              >
                <Text class="text-[10.5px] text-[#b8d8c8]">
                  {mergeDeleteBranch() ? "Delete branch: On" : "Delete branch: Off"}
                </Text>
              </Button>
              <View class="flex-1" />
              <Button
                accessibilityLabel="Confirm merge pull request"
                disabled={mergingPr()}
                onPress={() => void submitMergePr()}
                class="h-6 rounded-md bg-[#56c396] px-2.5 hover:bg-[#6bd1a6] disabled:opacity-45"
              >
                <Text class="text-[11px] font-semibold text-[#0e1a15]">
                  {mergingPr() ? "Merging…" : "Confirm Merge"}
                </Text>
              </Button>
              <Button
                disabled={mergingPr()}
                onPress={() => mergeBarOpen.set(false)}
                class="h-6 rounded px-2 hover:bg-[#1a2c24]"
              >
                <Text class="text-[10.5px] text-[#9bb3a7]">Cancel</Text>
              </Button>
            </View>
          )}
          {reviewBarOpen() && (
            <View class="gap-2 rounded-lg border border-[#344261] bg-[#141824] p-2.5">
              <View class="flex-row items-center justify-between gap-2">
                <Text class="text-[11.5px] font-medium text-[#dbe6ff]">
                  Submit GitHub Review · {queuedDrafts().length} queued {queuedDrafts().length === 1 ? "draft" : "drafts"}
                </Text>
                <Button class="h-5 items-center justify-center rounded px-1.5 hover:bg-[#22293b]" onPress={() => reviewBarOpen.set(false)}>
                  <Text class="text-[10.5px] text-dev-muted">Close</Text>
                </Button>
              </View>
              <Input
                accessibilityLabel="PR review summary"
                multiline
                value={reviewSummaryBody()}
                onChange={({ value }) => reviewSummaryBody.set(value)}
                placeholder="Optional review summary comment…"
                class="min-h-[54px] rounded-md border border-[#2a3245] bg-[#0e1118] px-2 py-1.5 text-[12px] text-[#ececf2] placeholder:text-[#6f7485]"
              />
              <View class="flex-row items-center justify-end gap-1.5">
                <Button
                  accessibilityLabel="Submit review comment"
                  disabled={submittingReview()}
                  onPress={() => void submitReview("COMMENT")}
                  class="h-6 items-center justify-center rounded-md border border-[#343442] bg-[#1d1d26] px-2.5 hover:bg-[#272733]"
                >
                  <Text class="text-[11px] text-[#e0e0ea]">Comment</Text>
                </Button>
                <Button
                  accessibilityLabel="Submit request changes"
                  disabled={submittingReview()}
                  onPress={() => void submitReview("REQUEST_CHANGES")}
                  class="h-6 items-center justify-center rounded-md border border-[#662f37] bg-[#2b161a] px-2.5 hover:bg-[#3a1d23]"
                >
                  <Text class="text-[11px] text-dev-error">Request Changes</Text>
                </Button>
                <Button
                  accessibilityLabel="Submit approve review"
                  disabled={submittingReview()}
                  onPress={() => void submitReview("APPROVE")}
                  class="h-6 items-center justify-center rounded-md border border-[#2c5742] bg-[#14271e] px-2.5 hover:bg-[#1b3629]"
                >
                  <Text class="text-[11px] font-medium text-[#74d6af]">Approve</Text>
                </Button>
              </View>
            </View>
          )}

          {!!detailError() && (
            <Text role="alert" class="text-[11.5px] text-dev-error">{detailError()}</Text>
          )}
          {!!reviewBanner() && (
            <Text class="text-[11.5px] text-[#74d6af]">{reviewBanner()}</Text>
          )}
        </View>

        {queuedCount() > 0 && (
          <View class="shrink-0 border-b border-[#322940] bg-[#1c1825] px-2.5 py-1.5">
            <Text class="text-[11px] text-[#dacbf3]">
              {queuedCount()} {queuedCount() === 1 ? "comment" : "comments"} queued for GitHub review
            </Text>
          </View>
        )}
      </>
    );

    return (
      <View class="min-h-0 min-w-0 flex-1">
        <View class="shrink-0 gap-2 border-b border-dev-divider px-4 pb-2 pt-1">
          {!reviewScrolled() && (
            <View class="gap-1.5">
              <View class="flex-row items-start gap-2">
                <Text class="pt-1 font-mono text-[15px] text-dev-caption">#{pr.prNumber}</Text>
                <Text class="min-w-0 flex-1 line-clamp-2 text-[19px] font-semibold text-dev-foreground">{pr.title}</Text>
              </View>
              <View class="min-w-0 flex-row flex-wrap items-center gap-2">
                <Icon name="branch" size={13} color={badge.color} /><Text class={controlText}>{badge.label}</Text>
                <ReviewChecks />
                <Text class="min-w-0 shrink line-clamp-1 font-mono text-[10.5px] text-dev-muted">{pr.repoName}  ·  {pr.headRef} → {pr.baseRef}</Text>
                <DiffTotals additions={totals().additions} deletions={totals().deletions} />
                <Text class="text-[11px] text-dev-subtle">{diff()?.files.length ?? 0} files</Text>
              </View>
            </View>
          )}
          <View class="flex-row flex-wrap items-center gap-1.5">
            {!!unresolvedThreads().length && (
              <Button accessibilityLabel="Next unresolved thread" class="h-6 justify-center rounded-md border border-[#fbbf2433] bg-[#fbbf2414] px-2" onPress={() => {
                const comment = unresolvedThreads()[nextThread++ % unresolvedThreads().length];
                jumpToFile(comment.filePath, { side: toDiffSide(comment.side), startLine: comment.line, endLine: comment.line });
              }}>
                <Text class="text-[11px] text-[#fbbf24]">Next unresolved  {unresolvedThreads().length}</Text>
              </Button>
            )}
            <Button class="h-6 justify-center px-1" onPress={() => {
              allCollapsed.update((value) => !value);
              for (const file of fileRefs.values()) file.setCollapsed(allCollapsed());
            }}><Text class={controlText}>{allCollapsed() ? "Expand all" : "Collapse all"}</Text></Button>
            <View class="flex-1" />
            {reviewScrolled() && <ReviewChecks />}
            <ReviewActions />
          </View>
        </View>
        {renderReviewSubHeader()}
        <View
          ref={(node) => { prDiffContainerRef = node; }}
          focusable
          onFocusIn={() => setActivePane("pr-diff")}
          class="min-h-0 min-w-0 flex-1"
        >
          {renderDiff()}
        </View>
      </View>
    );
  };

  const centerHeaderSlot: CenterHeaderSlot = {
    sidebarToggleLabel: () => (selectedPrId()
      ? { hide: "Hide changed files", show: "Show changed files" }
      : { hide: "Hide pull request views", show: "Show pull request views" }),
    primary: () => () => selectedPrId() ? (
      <Button accessibilityLabel="Back to pull requests" onPress={() => resetReview("")} class={headerPillButtonClass} style={glassControlStyle}>
        <Icon name="arrowLeft" size={12} /><Text class={controlText}>All PRs</Text>
      </Button>
    ) : props.onAddPullRequest && (
      <Button accessibilityLabel="Add PR" onPress={props.onAddPullRequest} class={headerPillButtonClass} style={glassControlStyle}>
        <Icon name="plus" size={12} /><Text class="text-[12px] font-medium text-dev-foreground">Add PR</Text>
      </Button>
    ),
    utilities: () => () => !selectedPrId() && (
      <MenuButton accessibilityLabel="Pull request actions" class={headerIconButtonClass} style={glassControlStyle}
        items={[{ id: "sync", label: syncing() ? "Syncing…" : "Sync pull requests" }, { id: "rules", label: "Watch Rules" }]}
        onSelect={({ id }) => id === "sync" ? void syncWorkspacePrs() : props.onOpenWatchRules?.()}>
        <Icon name="more" size={15} />
      </MenuButton>
    ),
    scrolledTitle: () => selectedPrId()
      ? reviewScrolled() && selectedPr() ? `#${selectedPr()!.prNumber} ${selectedPr()!.title}` : undefined
      : listScrolled() ? `Pull Requests · ${props.workspace.summary.name}` : undefined,
    scrollToTop: () => (selectedPrId() ? diffScroll : listScroll)?.scrollTo({ y: 0, animated: true }),
  };

  const ReviewChecks = () => () => {
    const pr = selectedPr();
    if (!pr) return null;
    const checks = parseChecks(pr.checksJson);
    const rollup = checksRollup(checks);
    if (!rollup) return null;
    return (
      <Popover
        open={showChecks()}
        onOpenChange={({ open }) => showChecks.set(open)}
        placement="bottom"
        align="start"
        offset={2}
        popupClass={glassPopupClass}
        popupStyle={{ ...glassStyle, width: Math.min(270, props.width - 24) }}
        popupMacos={popoverMacosProps}
        trigger={
          <Button accessibilityLabel="Toggle PR CI checks" selected={showChecks()}
            class="h-5 shrink-0 flex-row items-center gap-1 rounded-md border px-1.5"
            style={{ borderColor: checkColors[rollup] + "55", backgroundColor: checkColors[rollup] + "14" }}>
            {rollup === "pending"
              ? <View class="h-1 w-1 rounded-full" style={{ backgroundColor: checkColors[rollup] }} />
              : <Icon name={rollup === "passed" ? "check" : "close"} size={11} color={checkColors[rollup]} />}
            <Text class="text-[11px] font-medium" style={{ color: checkColors[rollup] }}>
              CI {checkLabels[rollup]} · {checks.length} {checks.length === 1 ? "check" : "checks"}
            </Text>
            <Icon name="chevron" size={10} color={checkColors[rollup]} />
          </Button>
        }
      >
        <View class="px-3 pb-1">
          <View class="h-[28px] flex-row items-center justify-between">
            <Text class="text-[10px] uppercase tracking-[0.6px] text-[#777785]">GitHub checks</Text>
            <Text class="font-mono text-[10px] text-[#777785]">{shortSha(pr.headOid).toUpperCase()}</Text>
          </View>
          <Scroll class="max-h-[224px]">
            {checks.map((check) => (
              <View class="h-7 flex-row items-center gap-1.5" accessibilityLabel={`${check.name} · ${checkLabels[check.status]}`}>
                {check.status === "pending"
                  ? <View class="mr-1 h-1.5 w-1.5 rounded-full bg-[#e9a43e]" />
                  : <Icon name={check.status === "passed" ? "check" : "close"} size={11} color={checkColors[check.status]} />}
                <Text class="min-w-0 flex-1 line-clamp-1 text-[11.5px] text-[#d3d3dd]">{check.name}</Text>
                <Text class="shrink-0 font-mono text-[11px] text-dev-caption">
                  {check.status === "pending" ? "running" : check.durationSeconds != null
                    ? `${check.durationSeconds}s` : check.status}
                </Text>
              </View>
            ))}
          </Scroll>
        </View>
      </Popover>
    );
  };

  const ReviewActions = () => () => {
    const pr = selectedPr();
    if (!pr) return null;
    const badge = stateBadgeMeta(pr.state, pr.isDraft);
    return (
      <>
        <Button
          accessibilityLabel="Open submit review bar"
          selected={reviewBarOpen()}
          onPress={() => reviewBarOpen.update((value) => !value)}
          class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-dev-outline bg-[#ffffff12] px-2 hover:bg-[#ffffff1a]"
        >
          <Icon name="check" size={13} color="#e8eaf0" />
          <Text class="text-[11px] font-medium text-dev-foreground">
            {badge.label === "Open" || badge.label === "Draft" ? "Approve" : "Review"}{queuedDrafts().length > 0 ? ` (${queuedDrafts().length})` : ""}
          </Text>
        </Button>
        <Button accessibilityLabel="PR review actions" selected={reviewOptions()} class="h-6 w-6 items-center justify-center rounded-md border border-dev-outline bg-[#ffffff0c] hover:bg-[#ffffff1a] selected:bg-[#ffffff22]"
          onPress={() => reviewOptions.update((open) => !open)}>
          <Icon name="more" size={14} />
        </Button>
      </>
    );
  };
  props.onCenterHeader?.(centerHeaderSlot);
  cleanup(() => props.onCenterHeader?.(null, centerHeaderSlot));

  const rightPaneSlot: RightPaneSlot = {
    available: () => !selectedPrId() || !!selectedPr(),
    toggle: () => setChatOpen(!chatOpen()),
    open: () => rightPaneSlot.available() && chatOpen(),
    docked: chatDocked,
    label: () => selectedPrId() ? "PR review chat" : "Pull request inspector",
    width: () => selectedPrId() && props.width >= 1280 ? 340 : 320,
    resizable: {
      size: () => selectedPrId() && props.width >= 1280 ? 340 : 320,
      minSize: 255,
      maxSize: 640,
      handleLabel: "Resize PR review chat",
    },
    header: () => () => {
      if (!selectedPrId()) return (
        <>
          <Text class="flex-1 text-[13px] font-semibold text-dev-foreground">Pull Request</Text>
          {!chatDocked() && <IconButton label="Close PR inspector" icon="close" onPress={() => setChatOpen(false)} />}
        </>
      );
      const pr = selectedPr();
      if (!pr) return null;
      return (
        <>
          <Icon name="spark" size={13} color="#bba6f3" />
          <Text class="min-w-0 flex-1 line-clamp-1 text-[12px] font-medium text-[#ebebf0]">PR #{pr.prNumber} Review</Text>
          <Text class="font-mono text-[10.5px] text-[#777785]">{diff()?.files.length ?? 0} files</Text>
          {!chatDocked() && (
            <IconButton label="Hide PR review chat" icon="panelRight" size={13} class="h-6 w-6" onPress={() => setChatOpen(false)} />
          )}
        </>
      );
    },
    render: () => () => selectedPrId() ? renderChat() : <PrInspector />,
  };
  props.onRightPane?.(rightPaneSlot);
  cleanup(() => props.onRightPane?.(null, rightPaneSlot));

  const sidebarSlot: SidebarSlot = {
    pane: () => (selectedPrId() ? "diff-files" : "sidebar"),
    searchAction: () => () => selectedPrId() ? (
      <View class="h-9 flex-row items-center justify-between px-3">
        <Text class="text-[11px] font-semibold tracking-[0.8px] text-dev-muted">PR #{selectedPr()?.prNumber}</Text>
        <IconButton label="Search changed files" icon="search" selected={fileSearchOpen()} onPress={() => {
          if (fileSearchOpen()) fileSearch.set("");
          fileSearchOpen.update((open) => !open);
        }} />
      </View>
    ) : (
      <View class="shrink-0 flex-row px-2 pb-2 pt-0.5">
            <View class={sidebarFilterClass}>
              <Icon name="search" size={12} color="#797987" />
              <Input
                ref={(node) => { prSearchInput = node; }}
                accessibilityLabel="Search pull requests"
                value={search()}
                onChange={({ value }) => search.set(value)}
                placeholder="Filter pull requests…"
                autoCorrect={false}
                autoCapitalize="none"
                class="h-full min-w-0 flex-1 text-[11.5px] text-[#e5e5ec] placeholder:text-[#777782]"
              />
              {search() ? (
                <IconButton label="Clear PR search" icon="close" size={10} class="h-5 w-5" onPress={() => search.set("")} />
              ) : <Text class="font-mono text-[10px] text-dev-placeholder">⌘K</Text>}
            </View>
      </View>
    ),
    render: () => () => selectedPrId() ? renderFileNavigator() : renderIndexSidebar(),
  };
  props.onSidebar?.(sidebarSlot);
  cleanup(() => props.onSidebar?.(null, sidebarSlot));

  return (
    <View
      class="relative min-h-0 min-w-0 flex-1 border border-transparent bg-[#101012]"
      style={paneBorderStyle(selectedPrId() ? "pr-diff" : "pr-list")}
    >
      {selectedPrId() ? renderReview() : renderPrDashboard()}
    </View>
  );
}
