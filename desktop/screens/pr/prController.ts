import { recordModelUse } from "../recentModels";
import { bindPrPanes } from "./prPanes";
import { batch, cleanup, computed, effect, signal, untracked, type InputRef, type ScrollRef, type ViewRef } from "nsh";
import { groupByFile, diffTotals } from "../PullRequestSummary";
import { focusPane } from "../navigation/paneRegistry";
import { clearActiveDiffVisual } from "../navigation/navigationStore";
import { applyContextUpdate } from "../providerUsage";
import {
  TURN_END_EVENTS,
  CONVERSATION_LIFECYCLE_EVENTS,
  enqueueWithReceipt,
  createStreamingBuffers,
  enqueueScopeKey,
  getOrCreateEnqueueReceipt,
  listenHostEvents,
  parseEventPayload,
  routeStreamEvent,
  createEventCursor,
  payloadString,
  getConversationSnapshot,
} from "../conversationStream";
import {
  ContentHost,
  ThreadHost,
  type ConversationSnapshotDto,
  type EventEnvelopeDto,
  type EventSubscription,
  type PrDiffFileDto,
  type PrDraftCommentDto,
  type PrGitHubCommentDto,
  type ProviderInstanceDto,
  type PullRequestDto,
  type WorkspaceDto,
} from "devcroft/native";
import { maxArtifactAnchors, serializeAnchors, truncateAnchorQuote, type MessageAnchor, type PrDiffAnchor } from "../artifactAnchors";
import { nextCommandId } from "../hostUtils";
import type { PrFileLineRange } from "../prDiffLines";
import type { ThreadModelSelection } from "../workspaceModels";
import { parseChecks, checksRollup } from "../ReviewChecks";
import {
  PR_TIMELINE_PAGE_SIZE as timelinePageSize,
  createPrTabState,
  defaultPrSelection as defaultSelection,
  prStatus,
  prViews,
  stateBadgeMeta,
  toDiffSide,
  toGitHubSide,
  type PrFileRefs as FileRefs,
  type PrFileSelection as FileSelection,
  type PullRequestTarget,
} from "./prState";

export type PullRequestViewProps = {
  tab: ReturnType<typeof createPrTabState>;
  workspace: WorkspaceDto;
  instances: readonly ProviderInstanceDto[];
  target?: PullRequestTarget;
  width: number;
  inspectorOpen: boolean;
  onInspectorOpen: (open: boolean) => void;
  sidebarOpen: boolean;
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
};

export type PrController = ReturnType<typeof createPrController>;

// PR chat drafts and anchors persist across PR navigation and tab switches until
// explicit discard or successful submission.
const prDraftsByKey = signal<Record<string, string>>({});
const prDraftAnchorsByKey = signal<Record<string, MessageAnchor[]>>({});

function prConvDraftKey(wsId: string, convId?: string, prId?: string) {
  if (!wsId) return "";
  if (convId) return JSON.stringify([wsId, "conv", convId]);
  if (prId) return JSON.stringify([wsId, "pr", prId]);
  return "";
}

function setPrDraftForKey(key: string, text: string) {
  if (!key) return;
  prDraftsByKey.update((prev) => {
    const next = { ...prev };
    if (text) next[key] = text;
    else delete next[key];
    return next;
  });
}

function setPrAnchorsForKey(key: string, anchors: MessageAnchor[]) {
  if (!key) return;
  prDraftAnchorsByKey.update((prev) => {
    const next = { ...prev };
    if (anchors.length > 0) next[key] = anchors;
    else delete next[key];
    return next;
  });
}

function migratePrDraftToConversation(wsId: string, prId: string, convId: string) {
  const from = prConvDraftKey(wsId, undefined, prId);
  const to = prConvDraftKey(wsId, convId);
  if (!from || !to) return;
  const pendingText = prDraftsByKey()[from];
  const pendingAnchors = prDraftAnchorsByKey()[from];
  if (!pendingText && !pendingAnchors?.length) return;
  batch(() => {
    if (pendingText) {
      if (!prDraftsByKey()[to]) setPrDraftForKey(to, pendingText);
      setPrDraftForKey(from, "");
    }
    if (pendingAnchors?.length) {
      const existing = prDraftAnchorsByKey()[to] ?? [];
      setPrAnchorsForKey(to, [...existing, ...pendingAnchors]);
      setPrAnchorsForKey(from, []);
    }
  });
}

export function createPrController(props: PullRequestViewProps) {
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
  const convDraftKey = computed(() =>
    prConvDraftKey(
      props.workspace.summary.workspaceId,
      convSnapshot()?.summary.conversationId,
      selectedPrId(),
    ),
  );
  const convDraft = computed(() => {
    const key = convDraftKey();
    return key ? (prDraftsByKey()[key] ?? "") : "";
  });
  const convDraftAnchors = computed(() => {
    const key = convDraftKey();
    return key ? (prDraftAnchorsByKey()[key] ?? []) : [];
  });
  const setConvDraft = (text: string) => setPrDraftForKey(convDraftKey(), text);
  const setConvDraftAnchors = (anchors: MessageAnchor[]) => setPrAnchorsForKey(convDraftKey(), anchors);
  const updateConvDraftAnchors = (fn: (prev: MessageAnchor[]) => MessageAnchor[]) => {
    const key = convDraftKey();
    if (!key) return;
    setPrAnchorsForKey(key, fn(prDraftAnchorsByKey()[key] ?? []));
  };
  const restoreConvDraft = (text: string, anchors: MessageAnchor[]) => {
    const key = convDraftKey();
    if (!key) return;
    batch(() => {
      setPrDraftForKey(key, text);
      setPrAnchorsForKey(key, anchors);
    });
  };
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
  const chatOpen = computed(() => props.inspectorOpen);
  const selectionIsCurrent = (scope: number) => !disposed && scope === reviewScope;

  effect(() => props.onVisibleReview(selectedPr()?.pullRequestId ?? "",
    chatOpen() ? convSnapshot()?.summary.conversationId ?? "" : ""));
  cleanup(() => props.onVisibleReview("", ""));
  const setChatOpen = props.onInspectorOpen;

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
        ContentHost.listPullRequests({
          workspaceId: wsId,
          state: "",
          watchedOnly: false,
          sessionId: "",
          author: "",
          participatingOnly: false,
          workspaceRepoId: "",
        }),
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
      await ContentHost.syncPullRequests({ workspaceId: wsId, sessionId: "" });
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
      const drafts = await ContentHost.listPrDraftComments({ workspaceId: wsId, pullRequestId: prId });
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
      void getConversationSnapshot({
        workspaceId: wsId,
        profileId: "",
        conversationId: convId,
        limit: timelinePageSize,
        beforeItemSeq: 0,
      })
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
    const accept = createEventCursor(afterSeq);
    const handleConvEvent = (event: EventEnvelopeDto, source: "host" | "subscription") => {
      if (disposed || gen !== convGen || selectedPrId() !== prId) return;
      if (event.scope.startsWith("conversation:") && event.scope !== `conversation:${convId}`) return;
      if (event.scope.startsWith("workspace:") && event.scope !== `workspace:${wsId}`) return;
      if (event.resnapshotRequired) {
        convStream.clearConversation(convId);
        scheduleConvRefresh(wsId, prId, convId, gen);
        scheduleDraftRefresh(wsId, prId, gen);
        return;
      }
      if (event.scope === "host:profiles" || !accept(event.seq, source)) return;
      if (event.kind === "attempt_context_updated") {
        convSnapshot.update((snapshot) => applyContextUpdate(snapshot, event.payloadJson));
        return;
      }
      const payload = parseEventPayload(event.payloadJson);
      if (routeStreamEvent(convStream, event.kind, payload, convId, tool => {
        if (/draft|checkout|comment/i.test(`${tool.title ?? ""} ${tool.target ?? ""}`)) {
          scheduleDraftRefresh(wsId, prId, gen);
        }
      })) return;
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
    stopHostEvents = listenHostEvents(event => handleConvEvent(event, "host"));
    try {
      const sub = await ThreadHost.subscribeEvents({
        workspaceId: wsId,
        profileId: "",
        scope: convId,
        afterSeq,
      }, event => handleConvEvent(event, "subscription"), () => {});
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
      const existingList = await ThreadHost.listConversations({
        workspaceId: wsId,
        profileId: "",
        sessionId: "",
        kind: "pr_review",
      });
      if (disposed || gen !== convGen) return null;
      const existing = existingList.find((c) => c.pullRequestId === pr.pullRequestId);
      let snap: ConversationSnapshotDto | null = null;
      if (existing) {
        snap = await getConversationSnapshot({
          workspaceId: wsId,
          profileId: "",
          conversationId: existing.conversationId,
          limit: timelinePageSize,
          beforeItemSeq: 0,
        });
      } else {
        const sel = convSelection();
        const piId = sel.providerInstanceId || props.instances[0]?.providerInstanceId || "";
        snap = await ThreadHost.createConversation({
          workspaceId: wsId,
          profileId: "",
          sessionId: "",
          parentConversationId: "",
          pullRequestId: pr.pullRequestId,
          kind: "pr_review",
          title: `PR #${pr.prNumber}: ${pr.title}`,
          providerInstanceId: piId,
        }
        );
      }
      if (disposed || gen !== convGen) return null;
      if (snap) {
        migratePrDraftToConversation(wsId, pr.pullRequestId, snap.summary.conversationId);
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
        ContentHost.getPullRequest({ workspaceId: wsId, pullRequestId: prId }),
        ContentHost.getPullRequestDiff({ workspaceId: wsId, pullRequestId: prId })
          .then((value) => ({ value, error: "" }))
          .catch((err) => ({ value: null, error: err instanceof Error ? err.message : String(err) })),
        ContentHost.listPullRequestComments({ workspaceId: wsId, pullRequestId: prId }).catch(() => [] as PrGitHubCommentDto[]),
        ContentHost.listPrDraftComments({ workspaceId: wsId, pullRequestId: prId }).catch(() => [] as PrDraftCommentDto[]),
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
    nextThread = 0;
    if (!prId) ++detailGen;
    ++reviewScope;
    ++convGen;
    unsubscribe();
    batch(() => {
      reviewScrolled.set(false);
      descriptionOpen.set(true);
      allCollapsed.set(false);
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
      if (!chatDocked()) setChatOpen(false);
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
      const updated = await ContentHost.setPullRequestWatched({
        workspaceId: wsId,
        pullRequestId: pr.pullRequestId,
        watched: !pr.watched,
      }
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
      const res = await ContentHost.materializePrCheckout({
        workspaceId: wsId,
        pullRequestId: pr.pullRequestId,
      }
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
      updateConvDraftAnchors((prev) => {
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
      if (!chatDocked()) setChatOpen(false);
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
      const saved = await ContentHost.upsertPrDraftComment({
        workspaceId: wsId,
        pullRequestId: pr.pullRequestId,
        draftId: "",
        authorKind: "user",
        headOid: revision.headOid,
        filePath: path,
        lineStart: range.startLine,
        lineEnd: range.endLine,
        side: toGitHubSide(range.side),
        body,
      }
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
      const saved = await ContentHost.upsertPrDraftComment({
        workspaceId: wsId,
        pullRequestId: pr.pullRequestId,
        draftId: draft.draftId,
        authorKind: draft.authorKind || "user",
        headOid: draft.headOid,
        filePath: draft.filePath,
        lineStart: draft.lineStart,
        lineEnd: draft.lineEnd,
        side: draft.side || "RIGHT",
        body,
      }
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
      const updated = await ContentHost.discardPrDraftComment({
        workspaceId: wsId,
        pullRequestId: pr.pullRequestId,
        draftId: draft.draftId,
      }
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
      const res = await ContentHost.submitPrReview({
        commandId: nextCommandId("submit-single-comment"),
        workspaceId: wsId,
        pullRequestId: pr.pullRequestId,
        draftIds: [draft.draftId],
        event: "COMMENT",
        body: "",
        mode: "single_comment",
      }
      );
      if (!selectionIsCurrent(scope)) return;
      draftComments.set(res.drafts);
      reviewBanner.set("Posted comment to GitHub.");
      const comments = await ContentHost.listPullRequestComments({ workspaceId: wsId, pullRequestId: pr.pullRequestId }).catch(() => null);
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
      await ContentHost.replyToPrComment({
        workspaceId: wsId,
        pullRequestId: pr.pullRequestId,
        threadId,
        commentId,
        body,
      });
      if (!selectionIsCurrent(scope)) return;
      batch(() => {
        replyingThreadKey.set("");
        replyDraft.set("");
        reviewBanner.set("Posted reply to review thread.");
      });
      const comments = await ContentHost.listPullRequestComments({ workspaceId: wsId, pullRequestId: pr.pullRequestId }).catch(() => null);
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
      const nextResolved = await ContentHost.setPrThreadResolved({
        workspaceId: wsId,
        pullRequestId: pr.pullRequestId,
        threadId,
        resolved,
      });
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
      const updated = await ContentHost.mergePullRequest({
        workspaceId: wsId,
        pullRequestId: pr.pullRequestId,
        method: mergeMethod(),
        deleteBranch: mergeDeleteBranch(),
      }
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
      const res = await ContentHost.rerunPrChecks({ workspaceId: wsId, pullRequestId: pr.pullRequestId, failedOnly });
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
      const res = await ContentHost.submitPrReview({
        commandId: nextCommandId("submit-pr-review"),
        workspaceId: wsId,
        pullRequestId: pr.pullRequestId,
        draftIds: queued.map((d) => d.draftId),
        event,
        body,
        mode,
      }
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
        ContentHost.getPullRequest({ workspaceId: wsId, pullRequestId: pr.pullRequestId }).catch(() => null),
        ContentHost.listPullRequestComments({ workspaceId: wsId, pullRequestId: pr.pullRequestId }).catch(() => null),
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
    if (!wsId || !pr || (!trimmed && !convDraftAnchors().length) || convActionBusy()) return;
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
      const inst = props.instances.find((item) => item.providerInstanceId === piId);
      const id = snap.summary.conversationId;
      const draftKey = prConvDraftKey(wsId, id);
      const anchors = sendAnchors ? (prDraftAnchorsByKey()[draftKey] ?? []) : [];
      const anchorsJson = anchors.length > 0 ? serializeAnchors(anchors) : "[]";
      const scopeKey = enqueueScopeKey(wsId, "", id);
      const payloadKey = JSON.stringify([piId, sel, trimmed, anchorsJson]);
      const receipt = getOrCreateEnqueueReceipt(scopeKey, payloadKey, () => ({
        commandId: nextCommandId("pr-enqueue"),
      }));
      await enqueueWithReceipt(scopeKey, {
        commandId: receipt.commandId,
        workspaceId: wsId,
        profileId: "",
        conversationId: snap.summary.conversationId,
        providerInstanceId: piId,
        model: sel.model,
        effort: sel.effort,
        optionsJson: "{}",
        prompt: trimmed,
        targetRepos: [],
        anchorsJson,
        expectedRevision: 0,
      });
      recordModelUse(inst, sel);
      if (sendAnchors) {
        batch(() => {
          if ((prDraftsByKey()[draftKey] ?? "").trim() === trimmed) setPrDraftForKey(draftKey, "");
          setPrAnchorsForKey(
            draftKey,
            (prDraftAnchorsByKey()[draftKey] ?? []).filter((anchor) => !anchors.includes(anchor)),
          );
        });
      }
      if (!selectionIsCurrent(scope)) return;
      const updated = await getConversationSnapshot({
        workspaceId: wsId,
        profileId: "",
        conversationId: snap.summary.conversationId,
        limit: timelinePageSize,
        beforeItemSeq: 0,
      });
      if (selectionIsCurrent(scope)) convSnapshot.set(updated);
    } catch (err) {
      if (selectionIsCurrent(scope)) convActionError.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (selectionIsCurrent(scope)) convActionBusy.set(false);
    }
  };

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

  let listScroll: ScrollRef | undefined;
  const listScrolled = signal(false);

  let diffScroll: ScrollRef | undefined;
  let diffOffset = 0;

  const controller = {
    prSidebarItems, prSidebarCursor, prCursorId, fileCursorPath,
    selectedPr, selection, clearLineSelection, openDraftComposer, attachDiffAnchor, composer, draftBusy,
    composerBody, saveNewDraft, githubComments, threadActionBusy, replyingThreadKey, replyDraft,
    toggleThreadResolved, submitThreadReply, draftComments, queuedDraftIds, editingDraftId,
    editingDraftBody, saveEditedDraft, submittingReview, postSingleDraft, discardDraft, watchBusy,
    toggleWatched, diff, viewedFiles, revisionKey, viewedByRevision, filteredDiffFiles, selectedPrId,
    fileSearchOpen, fileSearch, fileTab, unresolvedThreads, totals, unresolvedByFile, draftsByFile,
    effectiveFileCursorPath, activeFile, jumpToFile, commentsByFile, fileRefs, activeFilePath,
    diffLayout, convActionError, reviewScrolled, descriptionOpen, showGeneralComments, generalComments,
    diffCardVersion, loadingDetail, detailError, loadPrDetail, queuedDrafts, reviewOptions, syncing,
    syncWorkspacePrs, materializingCheckout, materializeCheckout, checkoutPath, mergeBarOpen, mergingPr,
    rerunningChecks, submitRerunChecks, workspaceId, prs, mergeMethod, mergeDeleteBranch, submitMergePr,
    reviewBarOpen, reviewSummaryBody, submitReview, reviewBanner, props, showChecks, allCollapsed,
    navigablePrs, effectivePrCursorId, openThreads, chatOpen, effectivePrSidebarCursor, prSidebarRowRefs,
    activeView, selectView, activeRepos, repoFilter, activeRuleCount, visiblePrs, listOptions,
    stateFilter, authorFilter, ciFilter, includeMerged, statusOptions, statusCounts, checkOptions,
    authors, ownAuthorNames, groupBy, sortBy, listError, listScrolled, loadingList, listLoaded,
    groupedPrs, collapsedGroups, prRowRefs, selectPreview, convSnapshot, submitPrMessage, convActionBusy,
    selectionIsCurrent, convSelection, convDraft, convDraftAnchors, setConvDraft, setConvDraftAnchors,
    updateConvDraftAnchors, restoreConvDraft, composerFocusRequest, openDiffAnchor,
    convStream, loadOrCreatePrConversation, resetReview, chatDocked, setChatOpen, search,
    get fileNavContainerRef() { return fileNavContainerRef; },
    set fileNavContainerRef(value: ViewRef | undefined) { fileNavContainerRef = value; },
    get fileSearchInput() { return fileSearchInput; },
    set fileSearchInput(value: InputRef | undefined) { fileSearchInput = value; },
    get diffScroll() { return diffScroll; },
    set diffScroll(value: ScrollRef | undefined) { diffScroll = value; },
    get diffOffset() { return diffOffset; },
    set diffOffset(value: number) { diffOffset = value; },
    get disposed() { return disposed; },
    get nextThread() { return nextThread; },
    set nextThread(value: number) { nextThread = value; },
    get prDiffContainerRef() { return prDiffContainerRef; },
    set prDiffContainerRef(value: ViewRef | undefined) { prDiffContainerRef = value; },
    get prListContainerRef() { return prListContainerRef; },
    set prListContainerRef(value: ViewRef | undefined) { prListContainerRef = value; },
    get listScroll() { return listScroll; },
    set listScroll(value: ScrollRef | undefined) { listScroll = value; },
    get reviewScope() { return reviewScope; },
    get prSearchInput() { return prSearchInput; },
    set prSearchInput(value: InputRef | undefined) { prSearchInput = value; },
  };
  bindPrPanes(controller);
  return controller;
}
