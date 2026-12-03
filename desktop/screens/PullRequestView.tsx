import {
  Scroll,
  Text,
  View,
  batch,
  cleanup,
  computed,
  effect,
  openUrl,
  signal,
  untracked,
} from "nsh";
import {
  Button,
  DiffView,
  Input,
  ResizablePanel,
  ResizablePanelGroup,
  Select,
  type DiffAnnotation,
  type DiffLayout,
  type DiffLineRange,
  type DiffViewRef,
} from "nsh/base";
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
  type PullRequestDiffDto,
  type PullRequestDto,
  type WorkspaceDto,
} from "devcroft-next/native";
import {
  formatPrDiffRange,
  maxArtifactAnchors,
  truncateAnchorQuote,
  type MessageAnchor,
  type PrDiffAnchor,
} from "./artifactAnchors";
import { nextCommandId, shortSha } from "./hostUtils";
import { WorkspaceConversation } from "./WorkspaceConversation";
import { type ThreadModelSelection } from "./workspaceModels";
import { Icon } from "./workspaceUI";

const timelinePageSize = 100;

export type PullRequestTarget = {
  pullRequestId: string;
  nonce: number;
};

type CheckStatus = "pending" | "passed" | "failed";
type CheckEntry = { name: string; status: CheckStatus };

const checkColors: Record<CheckStatus, string> = {
  pending: "#d9a441",
  passed: "#58b78f",
  failed: "#e16764",
};

const checkLabels: Record<CheckStatus, string> = {
  pending: "Pending",
  passed: "Passed",
  failed: "Failed",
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

function stateBadgeMeta(state: string, isDraft: boolean): { label: string; color: string; bg: string; border: string } {
  const normalized = state.toLowerCase();
  if (normalized === "merged") {
    return { label: "Merged", color: "#c2aff8", bg: "#221b36", border: "#493b70" };
  }
  if (normalized === "closed") {
    return { label: "Closed", color: "#f09a9e", bg: "#2b161a", border: "#662f37" };
  }
  if (isDraft) {
    return { label: "Draft", color: "#9c9ca9", bg: "#1c1c23", border: "#343440" };
  }
  return { label: "Open", color: "#6ad3a6", bg: "#14271e", border: "#2c5742" };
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

export function PullRequestView(props: {
  workspace: WorkspaceDto;
  instances: readonly ProviderInstanceDto[];
  target?: PullRequestTarget;
  onOpenWiki?: (slug: string) => void;
  onOpenArtifactRevision?: (artifactId: string, rev: number) => void;
}) {
  // List & filter state
  const prs = signal<PullRequestDto[]>([]);
  const loadingList = signal(false);
  const syncing = signal(false);
  const listError = signal("");
  const stateFilter = signal<"open" | "closed" | "merged" | "all">("open");
  const participatingOnly = signal(false);
  const watchedOnly = signal(false);
  const repoFilter = signal("");
  const authorFilter = signal("");

  // Selected PR review state
  const selectedPrId = signal("");
  const selectedPr = signal<PullRequestDto | null>(null);
  const diff = signal<PullRequestDiffDto | null>(null);
  const githubComments = signal<PrGitHubCommentDto[]>([]);
  const draftComments = signal<PrDraftCommentDto[]>([]);
  const loadingDetail = signal(false);
  const detailError = signal("");
  const activeFilePath = signal("");
  const diffLayout = signal<DiffLayout>("split");
  const showChecks = signal(false);
  const showGeneralComments = signal(false);
  const checkoutPath = signal("");
  const materializingCheckout = signal(false);
  const watchBusy = signal<Record<string, boolean>>({});

  // Diff selection & inline draft composer state
  const selectedRange = signal<DiffLineRange | null>(null);
  const composerRange = signal<DiffLineRange | null>(null);
  const composerBody = signal("");
  const editingDraftId = signal("");
  const editingDraftBody = signal("");
  const queuedDraftIds = signal<Record<string, boolean>>({});
  const draftBusy = signal(false);

  // Pending review submission bar state
  const reviewBarOpen = signal(false);
  const reviewSummaryBody = signal("");
  const submittingReview = signal(false);
  const reviewBanner = signal("");

  // PR review conversation state (right pane)
  const convSnapshot = signal<ConversationSnapshotDto | null>(null);
  const convDraft = signal("");
  const convDraftAnchors = signal<MessageAnchor[]>([]);
  const convCompact = signal(false);
  const convStreamingText = signal("");
  const convToolActivity = signal("");
  const convActionBusy = signal(false);
  const convActionError = signal("");
  const convSelection = signal<ThreadModelSelection>(defaultSelection(props.instances));

  let diffRef: DiffViewRef | undefined;
  let disposed = false;
  let listGen = 0;
  let detailGen = 0;
  let convGen = 0;
  let subscription: EventSubscription | undefined;
  let handledTargetNonce = 0;
  let lastWorkspaceId = "";

  const unsubscribe = () => {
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
  });

  const workspaceId = computed(() => props.workspace.summary.workspaceId);
  const activeRepos = computed(() => props.workspace.repos.filter((r) => r.removedAtMs === 0));

  const activeFile = computed<PrDiffFileDto | null>(() => {
    const files = diff()?.files ?? [];
    if (files.length === 0) return null;
    const chosen = activeFilePath();
    return files.find((f) => f.path === chosen) ?? files[0] ?? null;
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

  const fileLineComments = computed(() => {
    const file = activeFile();
    if (!file) return [];
    return githubComments().filter((c) => c.filePath === file.path && c.line > 0);
  });

  const fileDrafts = computed(() => {
    const file = activeFile();
    if (!file) return [];
    return activeDrafts().filter((d) => d.filePath === file.path);
  });

  const activeFileAnnotations = computed<DiffAnnotation[]>(() => {
    const anns: DiffAnnotation[] = [];
    for (const c of fileLineComments()) {
      anns.push({
        id: `gh:${c.commentId}`,
        side: toDiffSide(c.side),
        line: Math.max(0, c.line - 1),
      });
    }
    for (const d of fileDrafts()) {
      anns.push({
        id: `draft:${d.draftId}`,
        side: toDiffSide(d.side),
        line: Math.max(0, (d.lineEnd || d.lineStart || 1) - 1),
      });
    }
    const comp = composerRange();
    if (comp) {
      anns.push({
        id: "composer",
        side: comp.side,
        line: comp.end,
      });
    }
    return anns;
  });

  const loadList = async () => {
    const wsId = workspaceId();
    if (!wsId) return;
    const gen = ++listGen;
    loadingList.set(true);
    listError.set("");
    try {
      const stateArg = stateFilter() === "all" ? "" : stateFilter();
      const loaded = await ContentHost.listPullRequests(
        wsId,
        stateArg,
        watchedOnly(),
        "",
        authorFilter().trim(),
        participatingOnly(),
        repoFilter(),
      );
      if (disposed || gen !== listGen) return;
      prs.set(loaded);
      const currentId = selectedPrId();
      if (currentId) {
        const updated = loaded.find((p) => p.pullRequestId === currentId);
        if (updated) selectedPr.set(updated);
      }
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
      if (disposed) return;
      await loadList();
      if (selectedPrId()) {
        await loadPrDetail(selectedPrId());
      }
    } catch (err) {
      if (!disposed) listError.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (!disposed) syncing.set(false);
    }
  };

  const refreshDrafts = async (wsId: string, prId: string) => {
    try {
      const drafts = await ContentHost.listPrDraftComments(wsId, prId);
      if (disposed || selectedPrId() !== prId) return;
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

  const subscribeToConversation = async (wsId: string, prId: string, convId: string, afterSeq: number) => {
    unsubscribe();
    const gen = convGen;
    try {
      const sub = await ThreadHost.subscribeEvents(
        wsId,
        "",
        convId,
        afterSeq,
        (event: EventEnvelopeDto) => {
          if (disposed || gen !== convGen || selectedPrId() !== prId) return;
          if (event.kind === "assistant_delta") {
            try {
              const payload = JSON.parse(event.payloadJson) as { delta?: string };
              if (payload.delta) convStreamingText.update((prev) => prev + payload.delta);
            } catch {}
            return;
          }
          if (event.kind === "tool_started") {
            try {
              const payload = JSON.parse(event.payloadJson) as { tool?: string };
              if (payload.tool) convToolActivity.set(`Running ${payload.tool}…`);
            } catch {}
            return;
          }
          if (event.kind === "tool_finished") {
            convToolActivity.set("");
            // Agent may have called draft_pr_comment or materialize_pr_checkout
            void refreshDrafts(wsId, prId);
            return;
          }
          if (
            event.kind === "timeline_item_created"
            || event.kind === "attempt_status_changed"
            || event.kind === "runtime_request_created"
            || event.kind === "runtime_request_resolved"
            || event.kind === "work_request_status_changed"
          ) {
            if (event.kind === "attempt_status_changed") {
              convStreamingText.set("");
              convToolActivity.set("");
              void refreshDrafts(wsId, prId);
            }
            void ThreadHost.getConversation(wsId, "", convId, timelinePageSize, 0)
              .then((snap) => {
                if (!disposed && gen === convGen && selectedPrId() === prId) {
                  convSnapshot.set(snap);
                }
              })
              .catch(() => {});
          }
        },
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

  const loadOrCreatePrConversation = async (wsId: string, pr: PullRequestDto, createIfMissing: boolean): Promise<ConversationSnapshotDto | null> => {
    const gen = ++convGen;
    unsubscribe();
    try {
      const existingList = await ThreadHost.listConversations(wsId, "", "", "pr_review");
      if (disposed || gen !== convGen) return null;
      const existing = existingList.find((c) => c.pullRequestId === pr.pullRequestId);
      let snap: ConversationSnapshotDto | null = null;
      if (existing) {
        snap = await ThreadHost.getConversation(wsId, "", existing.conversationId, timelinePageSize, 0);
      } else if (createIfMissing) {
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
    batch(() => {
      selectedPrId.set(prId);
      loadingDetail.set(true);
      detailError.set("");
      reviewBanner.set("");
      selectedRange.set(null);
      composerRange.set(null);
      composerBody.set("");
      editingDraftId.set("");
      editingDraftBody.set("");
      convStreamingText.set("");
      convToolActivity.set("");
      convActionError.set("");
    });

    try {
      const [prRecord, prDiff, comments, drafts] = await Promise.all([
        ContentHost.getPullRequest(wsId, prId),
        ContentHost.getPullRequestDiff(wsId, prId).catch((err) => {
          detailError.set(err instanceof Error ? err.message : String(err));
          return null;
        }),
        ContentHost.listPullRequestComments(wsId, prId).catch(() => [] as PrGitHubCommentDto[]),
        ContentHost.listPrDraftComments(wsId, prId).catch(() => [] as PrDraftCommentDto[]),
      ]);
      if (disposed || gen !== detailGen) return;

      batch(() => {
        selectedPr.set(prRecord);
        diff.set(prDiff);
        githubComments.set(comments);
        draftComments.set(drafts);
        const queued: Record<string, boolean> = {};
        for (const d of drafts) {
          if (d.status === "draft") queued[d.draftId] = true;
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

      await loadOrCreatePrConversation(wsId, prRecord, true);
    } catch (err) {
      if (!disposed && gen === detailGen) {
        detailError.set(err instanceof Error ? err.message : String(err));
      }
    } finally {
      if (!disposed && gen === detailGen) loadingDetail.set(false);
    }
  };

  // Reload list when workspace or filters change
  effect(() => {
    const wsId = workspaceId();
    stateFilter();
    participatingOnly();
    watchedOnly();
    repoFilter();
    authorFilter();
    untracked(() => {
      if (lastWorkspaceId !== wsId) {
        lastWorkspaceId = wsId;
        unsubscribe();
        batch(() => {
          selectedPrId.set("");
          selectedPr.set(null);
          diff.set(null);
          githubComments.set([]);
          draftComments.set([]);
          convSnapshot.set(null);
          checkoutPath.set("");
          convDraftAnchors.set([]);
        });
      }
      void loadList();
    });
  });

  // Handle deep-link targets (from TaskPullRequests or Global Inbox)
  effect(() => {
    const target = props.target;
    const wsId = workspaceId();
    if (!target || !target.pullRequestId || !wsId || target.nonce === handledTargetNonce) return;
    untracked(() => {
      handledTargetNonce = target.nonce;
      void loadPrDetail(target.pullRequestId);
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
      if (disposed) return;
      prs.update((list) => list.map((item) => item.pullRequestId === updated.pullRequestId ? updated : item));
      if (selectedPr()?.pullRequestId === updated.pullRequestId) {
        selectedPr.set(updated);
      }
    } catch (err) {
      if (!disposed) {
        const msg = err instanceof Error ? err.message : String(err);
        if (selectedPrId()) detailError.set(msg);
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
    materializingCheckout.set(true);
    detailError.set("");
    try {
      const res = await ContentHost.materializePrCheckout(
        nextCommandId("materialize-pr"),
        wsId,
        pr.pullRequestId,
      );
      if (!disposed) checkoutPath.set(res.checkoutPath);
    } catch (err) {
      if (!disposed) detailError.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (!disposed) materializingCheckout.set(false);
    }
  };

  const attachDiffAnchor = async (range: DiffLineRange) => {
    const pr = selectedPr();
    const file = activeFile();
    if (!pr || !file) return;
    let quote = "";
    try {
      if (diffRef) {
        diffRef.setSelectedLines(range);
        quote = truncateAnchorQuote(await diffRef.selectedText());
      }
    } catch {
      quote = "";
    }
    const anchor: PrDiffAnchor = {
      kind: "pr_diff",
      pull_request_id: pr.pullRequestId,
      head_oid: pr.headOid,
      file_path: file.path,
      side: toGitHubSide(range.side),
      line_start: range.start + 1,
      line_end: range.end + 1,
      quote,
    };
    convDraftAnchors.update((prev) => {
      const duplicate = prev.some(
        (existing) =>
          existing.kind === "pr_diff"
          && existing.pull_request_id === anchor.pull_request_id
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
  };

  const openDiffAnchor = (anchor: MessageAnchor) => {
    if (anchor.kind === "artifact") {
      props.onOpenArtifactRevision?.(anchor.artifact_id, anchor.rev);
      return;
    }
    const files = diff()?.files ?? [];
    if (files.some((f) => f.path === anchor.file_path)) {
      activeFilePath.set(anchor.file_path);
      const range: DiffLineRange = {
        side: toDiffSide(anchor.side),
        start: Math.max(0, anchor.line_start - 1),
        end: Math.max(0, anchor.line_end - 1),
      };
      selectedRange.set(range);
      queueMicrotask(() => {
        try {
          diffRef?.setSelectedLines(range);
        } catch {}
      });
    }
  };

  const openDraftComposer = (range: DiffLineRange) => {
    batch(() => {
      composerRange.set(range);
      composerBody.set("");
      editingDraftId.set("");
    });
  };

  const saveNewDraft = async () => {
    const wsId = workspaceId();
    const pr = selectedPr();
    const file = activeFile();
    const range = composerRange();
    const body = composerBody().trim();
    if (!wsId || !pr || !file || !range || !body || draftBusy()) return;
    draftBusy.set(true);
    detailError.set("");
    try {
      const saved = await ContentHost.upsertPrDraftComment(
        nextCommandId("upsert-pr-draft"),
        wsId,
        pr.pullRequestId,
        "",
        "user",
        pr.headOid,
        file.path,
        range.start + 1,
        range.end + 1,
        toGitHubSide(range.side),
        body,
      );
      if (disposed) return;
      batch(() => {
        draftComments.update((prev) => [...prev.filter((d) => d.draftId !== saved.draftId), saved]);
        queuedDraftIds.update((prev) => ({ ...prev, [saved.draftId]: true }));
        composerRange.set(null);
        composerBody.set("");
      });
    } catch (err) {
      if (!disposed) detailError.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (!disposed) draftBusy.set(false);
    }
  };

  const saveEditedDraft = async (draft: PrDraftCommentDto) => {
    const wsId = workspaceId();
    const pr = selectedPr();
    const body = editingDraftBody().trim();
    if (!wsId || !pr || !body || draftBusy()) return;
    draftBusy.set(true);
    detailError.set("");
    try {
      const saved = await ContentHost.upsertPrDraftComment(
        nextCommandId("edit-pr-draft"),
        wsId,
        pr.pullRequestId,
        draft.draftId,
        draft.authorKind || "user",
        pr.headOid,
        draft.filePath,
        draft.lineStart,
        draft.lineEnd,
        draft.side || "RIGHT",
        body,
      );
      if (disposed) return;
      batch(() => {
        draftComments.update((prev) => prev.map((d) => d.draftId === saved.draftId ? saved : d));
        editingDraftId.set("");
        editingDraftBody.set("");
      });
    } catch (err) {
      if (!disposed) detailError.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (!disposed) draftBusy.set(false);
    }
  };

  const discardDraft = async (draft: PrDraftCommentDto) => {
    const wsId = workspaceId();
    const pr = selectedPr();
    if (!wsId || !pr || draftBusy()) return;
    draftBusy.set(true);
    detailError.set("");
    try {
      const updated = await ContentHost.discardPrDraftComment(
        nextCommandId("discard-pr-draft"),
        wsId,
        pr.pullRequestId,
        draft.draftId,
      );
      if (disposed) return;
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
      if (!disposed) detailError.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (!disposed) draftBusy.set(false);
    }
  };

  const postSingleDraft = async (draft: PrDraftCommentDto) => {
    const wsId = workspaceId();
    const pr = selectedPr();
    if (!wsId || !pr || submittingReview()) return;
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
      if (disposed) return;
      draftComments.set(res.drafts);
      reviewBanner.set("Posted comment to GitHub.");
      const comments = await ContentHost.listPullRequestComments(wsId, pr.pullRequestId).catch(() => null);
      if (!disposed && comments) githubComments.set(comments);
    } catch (err) {
      if (!disposed) detailError.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (!disposed) submittingReview.set(false);
    }
  };

  const submitReview = async (event: "COMMENT" | "REQUEST_CHANGES" | "APPROVE") => {
    const wsId = workspaceId();
    const pr = selectedPr();
    if (!wsId || !pr || submittingReview()) return;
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
      if (disposed) return;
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
      if (!disposed) {
        if (updatedPr) selectedPr.set(updatedPr);
        if (comments) githubComments.set(comments);
      }
    } catch (err) {
      if (!disposed) detailError.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (!disposed) submittingReview.set(false);
    }
  };

  // Conversation actions
  const submitPrMessage = async (text: string) => {
    const wsId = workspaceId();
    const pr = selectedPr();
    const trimmed = text.trim();
    if (!wsId || !pr || !trimmed || convActionBusy()) return;
    convActionBusy.set(true);
    convActionError.set("");
    try {
      let snap = convSnapshot();
      if (!snap) {
        snap = await loadOrCreatePrConversation(wsId, pr, true);
      }
      if (!snap || disposed) return;
      const sel = convSelection();
      const piId = sel.providerInstanceId || snap.summary.providerInstanceId || props.instances[0]?.providerInstanceId || "";
      const anchors = convDraftAnchors();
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
      if (disposed) return;
      batch(() => {
        convDraft.set("");
        convDraftAnchors.set([]);
      });
      const updated = await ThreadHost.getConversation(wsId, "", snap.summary.conversationId, timelinePageSize, 0);
      if (!disposed) convSnapshot.set(updated);
    } catch (err) {
      if (!disposed) convActionError.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (!disposed) convActionBusy.set(false);
    }
  };

  const renderAnnotationCard = (ann: DiffAnnotation) => {
    const pr = selectedPr();
    if (ann.id === "composer") {
      const range = composerRange();
      const label = range
        ? formatLineLabel(toGitHubSide(range.side), range.start + 1, range.end + 1)
        : `L${ann.line + 1}`;
      return (
        <View class="my-1.5 gap-2 rounded-lg border border-[#3a4a6e] bg-[#141925] p-2.5">
          <View class="flex-row items-center justify-between gap-2">
            <Text class="font-mono text-[11px] font-medium text-[#9bb8f5]">New draft comment · {label}</Text>
            <Button
              accessibilityLabel="Cancel new draft comment"
              class="h-5 rounded px-1.5 hover:bg-[#22293b]"
              onPress={() => { composerRange.set(null); composerBody.set(""); }}
            >
              <Text class="text-[11px] text-[#9b9ba9]">Cancel</Text>
            </Button>
          </View>
          <Input
            accessibilityLabel="Draft comment body"
            multiline
            value={composerBody()}
            onChange={({ value }) => composerBody.set(value)}
            placeholder="Write a review comment…"
            class="min-h-[64px] rounded-md border border-[#2c3347] bg-[#0e1118] px-2 py-1.5 text-[12px] text-[#ececf2] placeholder:text-[#6f7485]"
          />
          <View class="flex-row items-center justify-end gap-1.5">
            <Button
              accessibilityLabel="Save draft comment"
              disabled={!composerBody().trim() || draftBusy()}
              onPress={() => void saveNewDraft()}
              class="h-6 items-center justify-center rounded-md bg-[#2f5496] px-2.5 hover:bg-[#3a65b0]"
            >
              <Text class="text-[11px] font-medium text-[#f2f6ff]">Save draft</Text>
            </Button>
          </View>
        </View>
      );
    }

    if (ann.id.startsWith("gh:")) {
      const commentId = ann.id.slice(3);
      const comment = githubComments().find((c) => c.commentId === commentId);
      if (!comment) return <View />;
      return (
        <View class="my-1.5 gap-1 rounded-lg border border-[#2a2a33] bg-[#14141a] p-2.5">
          <View class="flex-row flex-wrap items-center gap-1.5">
            <Text class="text-[11.5px] font-semibold text-[#e6e6ee]">@{comment.author || "reviewer"}</Text>
            {comment.outdated && (
              <Text class="rounded border border-[#6e4e1e] bg-[#2e2212] px-1.5 py-0.5 text-[10px] text-[#f2be5c]">Outdated</Text>
            )}
            {comment.resolved && (
              <Text class="rounded border border-[#2c5742] bg-[#14271e] px-1.5 py-0.5 text-[10px] text-[#6ad3a6]">Resolved</Text>
            )}
          </View>
          <Text class="text-[12px] leading-[18px] text-[#d5d5df]">{comment.body}</Text>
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
          class={`my-1.5 gap-2 rounded-lg border p-2.5 ${isAgent ? "border-[#493b70] bg-[#1a1626]" : "border-[#344956] bg-[#131d24]"}`}
        >
          <View class="flex-row flex-wrap items-center justify-between gap-1.5">
            <View class="flex-row flex-wrap items-center gap-1.5">
              <Text class={`rounded border px-1.5 py-0.5 text-[10px] font-medium ${isAgent ? "border-[#5d4b91] bg-[#261f3d] text-[#cbb8ff]" : "border-[#3a5566] bg-[#1a2b36] text-[#9ad1ee]"}`}>
                {isAgent ? "Agent draft" : "Draft"}
              </Text>
              <Text class="font-mono text-[10.5px] text-[#8a8a9a]">{rangeLabel}</Text>
              {isOutdated && (
                <Text class="rounded border border-[#6e4e1e] bg-[#2e2212] px-1.5 py-0.5 text-[10px] text-[#f2be5c]">
                  Outdated
                </Text>
              )}
              {isSubmitting && (
                <Text class="rounded border border-[#3a4a6e] bg-[#1a2438] px-1.5 py-0.5 text-[10px] text-[#9bb8f5]">
                  Submitting…
                </Text>
              )}
            </View>
            {!isEditing && !isSubmitting && (
              <View class="flex-row items-center gap-1">
                <Button
                  accessibilityLabel={`Edit draft ${draft.draftId}`}
                  class="h-5 rounded border border-[#2d2d38] bg-[#181820] px-1.5 hover:bg-[#23232e]"
                  onPress={() => { editingDraftId.set(draft.draftId); editingDraftBody.set(draft.body); }}
                >
                  <Text class="text-[10.5px] text-[#c8c8d4]">Edit</Text>
                </Button>
                <Button
                  accessibilityLabel={isQueued ? `Unqueue draft ${draft.draftId}` : `Queue draft ${draft.draftId}`}
                  selected={isQueued}
                  class="h-5 rounded border border-[#2d2d38] bg-[#181820] px-1.5 hover:bg-[#23232e] selected:border-[#2c5742] selected:bg-[#14271e]"
                  onPress={() => queuedDraftIds.update((prev) => ({ ...prev, [draft.draftId]: !prev[draft.draftId] }))}
                >
                  <Text class={`text-[10.5px] ${isQueued ? "text-[#74d6af]" : "text-[#c8c8d4]"}`}>
                    {isQueued ? "Queued" : "Queue"}
                  </Text>
                </Button>
                <Button
                  accessibilityLabel={`Post draft ${draft.draftId} now`}
                  disabled={submittingReview() || isOutdated}
                  class="h-5 rounded border border-[#38527d] bg-[#1b2942] px-1.5 hover:bg-[#243759]"
                  onPress={() => void postSingleDraft(draft)}
                >
                  <Text class="text-[10.5px] text-[#b9d0ff]">Post now</Text>
                </Button>
                <Button
                  accessibilityLabel={`Discard draft ${draft.draftId}`}
                  disabled={draftBusy()}
                  class="h-5 rounded border border-[#4a262c] bg-[#241316] px-1.5 hover:bg-[#331a1f]"
                  onPress={() => void discardDraft(draft)}
                >
                  <Text class="text-[10.5px] text-[#f09a9e]">Discard</Text>
                </Button>
              </View>
            )}
          </View>

          {!!draft.submitError && (
            <Text role="alert" class="text-[11px] text-[#f09a9e]">{draft.submitError}</Text>
          )}

          {isEditing ? (
            <View class="gap-1.5">
              <Input
                accessibilityLabel="Edit draft comment body"
                multiline
                value={editingDraftBody()}
                onChange={({ value }) => editingDraftBody.set(value)}
                class="min-h-[60px] rounded-md border border-[#2c3347] bg-[#0e1118] px-2 py-1.5 text-[12px] text-[#ececf2]"
              />
              <View class="flex-row items-center justify-end gap-1.5">
                <Button
                  class="h-6 rounded border border-[#2d2d38] px-2 hover:bg-[#23232e]"
                  onPress={() => { editingDraftId.set(""); editingDraftBody.set(""); }}
                >
                  <Text class="text-[11px] text-[#a5a5b3]">Cancel</Text>
                </Button>
                <Button
                  accessibilityLabel="Save edited draft"
                  disabled={!editingDraftBody().trim() || draftBusy()}
                  class="h-6 rounded bg-[#2f5496] px-2.5 hover:bg-[#3a65b0]"
                  onPress={() => void saveEditedDraft(draft)}
                >
                  <Text class="text-[11px] font-medium text-[#f2f6ff]">Save</Text>
                </Button>
              </View>
            </View>
          ) : (
            <Text class="text-[12px] leading-[18px] text-[#e4e4ee]">{draft.body}</Text>
          )}
        </View>
      );
    }

    return <View />;
  };

  // --- RENDER: PR LIST VIEW ---
  const renderListView = () => (
    <View class="min-h-0 flex-1 bg-[#111114]">
      <View class="flex-row items-center justify-between gap-3 border-b border-[#1f1f24] px-5 py-3">
        <View class="min-w-0 flex-1 flex-row items-center gap-2">
          <Icon name="branch" size={15} color="#6ad3a6" />
          <Text class="text-[14px] font-semibold text-[#ececf0]">Pull Requests</Text>
          <Text class="rounded border border-[#26262f] bg-[#17171d] px-1.5 py-0.5 text-[11px] text-[#8f8f9e]">
            {props.workspace.summary.name}
          </Text>
        </View>
        <Button
          accessibilityLabel="Sync pull requests"
          disabled={syncing()}
          onPress={() => void syncWorkspacePrs()}
          class="h-7 flex-row items-center gap-1.5 rounded-md border border-[#2b2b34] bg-[#18181f] px-2.5 hover:bg-[#23232c]"
        >
          <Text class="text-[11.5px] font-medium text-[#e2e2ec]">{syncing() ? "Syncing…" : "Sync PRs"}</Text>
        </Button>
      </View>

      <View class="flex-row flex-wrap items-center gap-2 border-b border-[#1d1d23] bg-[#131318] px-5 py-2">
        <View class="flex-row items-center gap-1">
          {(["open", "closed", "merged", "all"] as const).map((st) => (
            <Button
              accessibilityLabel={`Filter PRs: ${st}`}
              selected={stateFilter() === st}
              onPress={() => stateFilter.set(st)}
              class="h-6 rounded-md border border-transparent px-2 hover:bg-[#1e1e26] selected:border-[#343442] selected:bg-[#22222c]"
            >
              <Text class={`text-[11px] capitalize ${stateFilter() === st ? "font-medium text-[#ececf2]" : "text-[#8e8e9c]"}`}>
                {st}
              </Text>
            </Button>
          ))}
        </View>

        <Button
          accessibilityLabel="Filter participating PRs"
          selected={participatingOnly()}
          onPress={() => participatingOnly.update((v) => !v)}
          class="h-6 rounded-md border border-[#282832] px-2 hover:bg-[#1e1e26] selected:border-[#384d7a] selected:bg-[#182338]"
        >
          <Text class={`text-[11px] ${participatingOnly() ? "text-[#9bb8f5]" : "text-[#9292a0]"}`}>Participating</Text>
        </Button>

        <Button
          accessibilityLabel="Filter watched PRs"
          selected={watchedOnly()}
          onPress={() => watchedOnly.update((v) => !v)}
          class="h-6 rounded-md border border-[#282832] px-2 hover:bg-[#1e1e26] selected:border-[#2c5742] selected:bg-[#14271e]"
        >
          <Text class={`text-[11px] ${watchedOnly() ? "text-[#74d6af]" : "text-[#9292a0]"}`}>Watched</Text>
        </Button>

        {activeRepos().length > 1 && (
          <Select
            accessibilityLabel="Filter PR repository"
            items={[
              { value: "", title: "All repos" },
              ...activeRepos().map((r) => ({ value: r.workspaceRepoId, title: r.repoName })),
            ]}
            value={repoFilter()}
            onChange={({ value }) => repoFilter.set(value ?? "")}
            cover={false}
            offset={4}
            popupClass="min-w-[140px] rounded-lg border border-[#303039] bg-[#151518] p-1"
            itemClass="rounded-md px-2 py-1.5 text-[11px] text-[#e5e5ef] hover:bg-[#24242c]"
            trigger={(
              <View class="h-6 flex-row items-center gap-1.5 rounded-md border border-[#282832] bg-[#17171d] px-2">
                <Text class="text-[11px] text-[#c4c4d0]">
                  {activeRepos().find((r) => r.workspaceRepoId === repoFilter())?.repoName ?? "All repos"}
                </Text>
                <Icon name="chevron" size={10} color="#7d7d8c" />
              </View>
            )}
          />
        )}

        <Input
          accessibilityLabel="Filter PR author"
          value={authorFilter()}
          onChange={({ value }) => authorFilter.set(value)}
          placeholder="Filter by author…"
          autoCorrect={false}
          autoCapitalize="none"
          class="h-6 w-[160px] rounded-md border border-[#282832] bg-[#15151a] px-2 text-[11px] text-[#ececf0] placeholder:text-[#6f6f7d]"
        />
      </View>

      {!!listError() && (
        <View class="border-b border-[#4a262c] bg-[#241316] px-5 py-2">
          <Text role="alert" class="text-[11.5px] text-[#f09a9e]">{listError()}</Text>
        </View>
      )}

      <Scroll class="min-h-0 flex-1">
        <View class="gap-1.5 p-4">
          {loadingList() && prs().length === 0 && (
            <Text class="px-2 py-6 text-center text-[12px] text-[#7c7c8a]">Loading pull requests…</Text>
          )}
          {!loadingList() && prs().length === 0 && (
            <View class="items-center gap-2 py-10">
              <Text class="text-[13px] font-medium text-[#c8c8d4]">No pull requests match the current filters.</Text>
              <Text class="text-[11.5px] text-[#7c7c8a]">Sync PRs from GitHub or adjust the filters above.</Text>
            </View>
          )}
          {prs().map((pr) => {
            const stateBadge = stateBadgeMeta(pr.state, pr.isDraft);
            const decision = reviewDecisionMeta(pr.reviewDecision);
            const checks = parseChecks(pr.checksJson);
            const rollup = checksRollup(checks);
            return (
              <View class="flex-row items-center gap-3 rounded-lg border border-[#22222a] bg-[#15151b] px-3.5 py-2.5 hover:border-[#323240]">
                <Button
                  accessibilityLabel={`Open PR #${pr.prNumber} ${pr.title}`}
                  onPress={() => void loadPrDetail(pr.pullRequestId)}
                  class="min-w-0 flex-1 gap-1"
                >
                  <View class="flex-row flex-wrap items-center gap-1.5">
                    <Text
                      class="rounded border px-1.5 py-0.5 text-[10px] font-medium"
                      style={{ color: stateBadge.color, backgroundColor: stateBadge.bg, borderColor: stateBadge.border }}
                    >
                      {stateBadge.label}
                    </Text>
                    <Text class="font-mono text-[11.5px] text-[#7c7c8c]">#{pr.prNumber}</Text>
                    <Text class="min-w-0 flex-1 line-clamp-1 text-[13px] font-medium text-[#ececf2]">{pr.title}</Text>
                  </View>
                  <View class="flex-row flex-wrap items-center gap-2">
                    {!!pr.repoName && <Text class="font-mono text-[11px] text-[#8d8d9c]">{pr.repoName}</Text>}
                    {!!pr.author && <Text class="text-[11px] text-[#7c7c8c]">@{pr.author}</Text>}
                    <Text class="font-mono text-[10.5px] text-[#6d6d7c]">
                      {pr.headRef} → {pr.baseRef}
                    </Text>
                    {decision && (
                      <Text
                        class="rounded border px-1.5 py-0.5 text-[10px]"
                        style={{ color: decision.color, backgroundColor: decision.bg, borderColor: decision.border }}
                      >
                        {decision.label}
                      </Text>
                    )}
                    {rollup && (
                      <Text class="text-[10.5px]" style={{ color: checkColors[rollup] }}>
                        CI {rollup}
                      </Text>
                    )}
                  </View>
                </Button>

                <Button
                  accessibilityLabel={pr.watched ? `Unwatch PR #${pr.prNumber}` : `Watch PR #${pr.prNumber}`}
                  selected={pr.watched}
                  disabled={!!watchBusy()[pr.pullRequestId]}
                  onPress={() => void toggleWatched(pr)}
                  class="h-6 shrink-0 rounded-md border border-[#2b2b34] bg-[#191921] px-2 hover:bg-[#23232d] selected:border-[#2c5742] selected:bg-[#14271e]"
                >
                  <Text class={`text-[11px] ${pr.watched ? "text-[#74d6af]" : "text-[#a4a4b2]"}`}>
                    {pr.watched ? "Watching" : "Watch"}
                  </Text>
                </Button>
              </View>
            );
          })}
        </View>
      </Scroll>
    </View>
  );

  // --- RENDER: PR REVIEW SPLIT VIEW ---
  const renderReviewView = () => {
    const pr = selectedPr();
    if (!pr) {
      return (
        <View class="flex-1 items-center justify-center bg-[#111114]">
          <Text class="text-[12.5px] text-[#8b8b99]">Loading pull request…</Text>
        </View>
      );
    }

    const stateBadge = stateBadgeMeta(pr.state, pr.isDraft);
    const decision = reviewDecisionMeta(pr.reviewDecision);
    const checks = parseChecks(pr.checksJson);
    const rollup = checksRollup(checks);
    const files = diff()?.files ?? [];
    const currentFile = activeFile();
    const selRange = selectedRange();
    const snap = convSnapshot();

    return (
      <View class="min-h-0 flex-1 bg-[#111114]">
        {/* Top PR Review Header */}
        <View class="gap-1.5 border-b border-[#1f1f24] bg-[#131318] px-4 py-2.5">
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <View class="min-w-0 flex-1 flex-row items-center gap-2">
              <Button
                accessibilityLabel="Back to pull requests list"
                onPress={() => {
                  unsubscribe();
                  batch(() => {
                    selectedPrId.set("");
                    selectedPr.set(null);
                    diff.set(null);
                    convSnapshot.set(null);
                  });
                }}
                class="h-6 rounded-md border border-[#2a2a33] bg-[#18181f] px-2 hover:bg-[#23232c]"
              >
                <Text class="text-[11px] text-[#c4c4d0]">← PRs</Text>
              </Button>
              <Text
                class="shrink-0 rounded border px-1.5 py-0.5 text-[10px] font-medium"
                style={{ color: stateBadge.color, backgroundColor: stateBadge.bg, borderColor: stateBadge.border }}
              >
                {stateBadge.label}
              </Text>
              <Text class="shrink-0 font-mono text-[12px] text-[#888896]">#{pr.prNumber}</Text>
              <Text class="min-w-0 flex-1 line-clamp-1 text-[13.5px] font-semibold text-[#ececf2]">{pr.title}</Text>
            </View>

            <View class="flex-row flex-wrap items-center gap-1.5">
              {rollup && (
                <Button
                  accessibilityLabel="Toggle PR CI checks"
                  onPress={() => showChecks.update((v) => !v)}
                  class="h-6 rounded-md border border-[#2a2a33] bg-[#18181f] px-2 hover:bg-[#23232c]"
                >
                  <Text class="text-[11px]" style={{ color: checkColors[rollup] }}>
                    CI {rollup} ({checks.length})
                  </Text>
                </Button>
              )}

              <Button
                accessibilityLabel={pr.watched ? `Unwatch PR #${pr.prNumber}` : `Watch PR #${pr.prNumber}`}
                selected={pr.watched}
                disabled={!!watchBusy()[pr.pullRequestId]}
                onPress={() => void toggleWatched(pr)}
                class="h-6 rounded-md border border-[#2a2a33] bg-[#18181f] px-2 hover:bg-[#23232c] selected:border-[#2c5742] selected:bg-[#14271e]"
              >
                <Text class={`text-[11px] ${pr.watched ? "text-[#74d6af]" : "text-[#b6b6c4]"}`}>
                  {pr.watched ? "Watching" : "Watch"}
                </Text>
              </Button>

              <Button
                accessibilityLabel="Materialize read-only PR checkout"
                disabled={materializingCheckout()}
                onPress={() => void materializeCheckout()}
                class="h-6 rounded-md border border-[#2a2a33] bg-[#18181f] px-2 hover:bg-[#23232c]"
              >
                <Text class="text-[11px] text-[#b6b6c4]">
                  {materializingCheckout() ? "Checking out…" : checkoutPath() ? "Checkout ready" : "Checkout"}
                </Text>
              </Button>

              {!!pr.url && (
                <Button
                  accessibilityLabel="Open PR on GitHub"
                  onPress={() => void openUrl(pr.url).catch(() => detailError.set("Could not open PR in browser."))}
                  class="h-6 rounded-md border border-[#2a2a33] bg-[#18181f] px-2 hover:bg-[#23232c]"
                >
                  <Text class="text-[11px] text-[#b6b6c4]">GitHub</Text>
                </Button>
              )}

              <Button
                accessibilityLabel="Open submit review bar"
                selected={reviewBarOpen()}
                onPress={() => reviewBarOpen.update((v) => !v)}
                class="h-6 rounded-md border border-[#38527d] bg-[#1b2942] px-2.5 hover:bg-[#243759]"
              >
                <Text class="text-[11px] font-medium text-[#d8e5ff]">
                  Review{queuedDrafts().length > 0 ? ` (${queuedDrafts().length})` : ""}
                </Text>
              </Button>
            </View>
          </View>

          <View class="flex-row flex-wrap items-center gap-2 text-[11px]">
            {!!pr.repoName && <Text class="font-mono text-[11px] text-[#8d8d9c]">{pr.repoName}</Text>}
            {!!pr.author && <Text class="text-[11px] text-[#7c7c8c]">@{pr.author}</Text>}
            <Text class="font-mono text-[11px] text-[#6d6d7c]">
              {pr.headRef} → {pr.baseRef} · {shortSha(pr.headOid)}
            </Text>
            {decision && (
              <Text
                class="rounded border px-1.5 py-0.5 text-[10px]"
                style={{ color: decision.color, backgroundColor: decision.bg, borderColor: decision.border }}
              >
                {decision.label}
              </Text>
            )}
            {generalComments().length > 0 && (
              <Button
                accessibilityLabel="Toggle general PR comments"
                onPress={() => showGeneralComments.update((v) => !v)}
                class="h-5 rounded px-1.5 hover:bg-[#22222c]"
              >
                <Text class="text-[10.5px] text-[#9bb8f5]">
                  {showGeneralComments() ? "Hide" : "Show"} {generalComments().length} general {generalComments().length === 1 ? "comment" : "comments"}
                </Text>
              </Button>
            )}
          </View>

          {showChecks() && checks.length > 0 && (
            <View class="gap-1 rounded-lg border border-[#24242d] bg-[#101014] p-2">
              {checks.map((c) => (
                <View class="flex-row items-center justify-between gap-2">
                  <Text class="text-[11px] text-[#c8c8d4]">{c.name}</Text>
                  <Text class="text-[10.5px]" style={{ color: checkColors[c.status] }}>{checkLabels[c.status]}</Text>
                </View>
              ))}
            </View>
          )}

          {reviewBarOpen() && (
            <View class="gap-2 rounded-lg border border-[#344261] bg-[#141824] p-2.5">
              <View class="flex-row items-center justify-between gap-2">
                <Text class="text-[11.5px] font-medium text-[#dbe6ff]">
                  Submit GitHub Review · {queuedDrafts().length} queued {queuedDrafts().length === 1 ? "draft" : "drafts"}
                </Text>
                <Button class="h-5 rounded px-1.5 hover:bg-[#22293b]" onPress={() => reviewBarOpen.set(false)}>
                  <Text class="text-[10.5px] text-[#9b9ba9]">Close</Text>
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
                  class="h-6 rounded-md border border-[#343442] bg-[#1d1d26] px-2.5 hover:bg-[#272733]"
                >
                  <Text class="text-[11px] text-[#e0e0ea]">Comment</Text>
                </Button>
                <Button
                  accessibilityLabel="Submit request changes"
                  disabled={submittingReview()}
                  onPress={() => void submitReview("REQUEST_CHANGES")}
                  class="h-6 rounded-md border border-[#662f37] bg-[#2b161a] px-2.5 hover:bg-[#3a1d23]"
                >
                  <Text class="text-[11px] text-[#f09a9e]">Request Changes</Text>
                </Button>
                <Button
                  accessibilityLabel="Submit approve review"
                  disabled={submittingReview()}
                  onPress={() => void submitReview("APPROVE")}
                  class="h-6 rounded-md border border-[#2c5742] bg-[#14271e] px-2.5 hover:bg-[#1b3629]"
                >
                  <Text class="text-[11px] font-medium text-[#74d6af]">Approve</Text>
                </Button>
              </View>
            </View>
          )}

          {!!detailError() && (
            <Text role="alert" class="text-[11.5px] text-[#f09a9e]">{detailError()}</Text>
          )}
          {!!reviewBanner() && (
            <Text class="text-[11.5px] text-[#74d6af]">{reviewBanner()}</Text>
          )}
        </View>

        {/* Main Resizable Split Surface: Diff + PR Review Chat */}
        <ResizablePanelGroup
          axis="horizontal"
          class="min-h-0 flex-1"
          handleClass="w-[1px] bg-[#1f1f26] group-hover:w-[2px] group-hover:bg-[#49639c]"
        >
          {/* Left/Center Panel: File List + DiffView */}
          <ResizablePanel minSize={420} class="min-h-0 flex-1 flex-row">
            {/* Compact File List */}
            <View class="w-[220px] shrink-0 border-r border-[#1f1f24] bg-[#121216]">
              <View class="flex-row items-center justify-between border-b border-[#1d1d23] px-3 py-2">
                <Text class="text-[11px] font-semibold uppercase tracking-[0.5px] text-[#7c7c8a]">
                  Files ({files.length})
                </Text>
                <Button
                  accessibilityLabel="Toggle diff layout"
                  onPress={() => diffLayout.update((l) => l === "split" ? "unified" : "split")}
                  class="h-5 rounded border border-[#2a2a33] px-1.5 hover:bg-[#1f1f28]"
                >
                  <Text class="text-[10px] text-[#a5a5b3]">{diffLayout() === "split" ? "Split" : "Unified"}</Text>
                </Button>
              </View>
              <Scroll class="min-h-0 flex-1">
                <View class="gap-0.5 p-1.5">
                  {files.map((file) => {
                    const isSelected = currentFile?.path === file.path;
                    const ghCount = githubComments().filter((c) => c.filePath === file.path && c.line > 0).length;
                    const dCount = activeDrafts().filter((d) => d.filePath === file.path).length;
                    const name = file.path.split("/").pop() || file.path;
                    return (
                      <Button
                        accessibilityLabel={`View diff file ${file.path}`}
                        selected={isSelected}
                        onPress={() => {
                          batch(() => {
                            activeFilePath.set(file.path);
                            selectedRange.set(null);
                            composerRange.set(null);
                          });
                        }}
                        class="gap-0.5 rounded-md px-2 py-1.5 hover:bg-[#1b1b22] selected:bg-[#22222c]"
                      >
                        <View class="flex-row items-center justify-between gap-1">
                          <Text class={`min-w-0 flex-1 line-clamp-1 font-mono text-[11px] ${isSelected ? "font-medium text-[#ececf2]" : "text-[#b6b6c4]"}`}>
                            {name}
                          </Text>
                          <View class="flex-row items-center gap-1">
                            {file.additions > 0 && <Text class="font-mono text-[10px] text-[#58b78f]">+{file.additions}</Text>}
                            {file.deletions > 0 && <Text class="font-mono text-[10px] text-[#e16764]">-{file.deletions}</Text>}
                          </View>
                        </View>
                        <View class="flex-row items-center gap-1.5">
                          <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[10px] text-[#6d6d7c]">{file.path}</Text>
                          {ghCount > 0 && <Text class="font-mono text-[9.5px] text-[#f2be5c]">{ghCount}c</Text>}
                          {dCount > 0 && <Text class="font-mono text-[9.5px] text-[#c2aff8]">{dCount}d</Text>}
                        </View>
                      </Button>
                    );
                  })}
                </View>
              </Scroll>
            </View>

            {/* Diff Area */}
            <View class="min-h-0 min-w-0 flex-1 bg-[#0e0e12]">
              {showGeneralComments() && generalComments().length > 0 && (
                <View class="max-h-[180px] border-b border-[#1f1f24] bg-[#131318]">
                  <Scroll class="min-h-0 flex-1">
                    <View class="gap-1.5 p-3">
                      {generalComments().map((c) => (
                        <View class="gap-0.5 rounded-md border border-[#24242d] bg-[#17171e] px-2.5 py-2">
                          <Text class="text-[11px] font-semibold text-[#dcdce6]">@{c.author || "reviewer"}</Text>
                          <Text class="text-[11.5px] text-[#c4c4d0]">{c.body}</Text>
                        </View>
                      ))}
                    </View>
                  </Scroll>
                </View>
              )}

              {currentFile ? (
                <>
                  <View class="flex-row items-center justify-between gap-2 border-b border-[#1d1d23] bg-[#121217] px-3 py-1.5">
                    <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11.5px] text-[#dcdce6]">{currentFile.path}</Text>
                    {selRange && (
                      <View class="flex-row items-center gap-1.5">
                        <Text class="font-mono text-[10.5px] text-[#8d8d9c]">
                          {formatLineLabel(toGitHubSide(selRange.side), selRange.start + 1, selRange.end + 1)}
                        </Text>
                        <Button
                          accessibilityLabel="Ask agent about selected diff lines"
                          onPress={() => void attachDiffAnchor(selRange)}
                          class="h-6 rounded border border-[#344956] bg-[#16232b] px-2 hover:bg-[#1f323d]"
                        >
                          <Text class="text-[10.5px] text-[#8ad9bc]">Ask agent</Text>
                        </Button>
                        <Button
                          accessibilityLabel="Add draft comment on selected diff lines"
                          onPress={() => openDraftComposer(selRange)}
                          class="h-6 rounded border border-[#3a4a6e] bg-[#192338] px-2 hover:bg-[#23314f]"
                        >
                          <Text class="text-[10.5px] text-[#b9d0ff]">Add draft comment</Text>
                        </Button>
                      </View>
                    )}
                  </View>

                  <DiffView
                    ref={(node) => { diffRef = node; }}
                    class="min-h-0 flex-1"
                    patch={currentFile.patch}
                    language={currentFile.path}
                    layout={diffLayout()}
                    inline="wordAlt"
                    annotations={activeFileAnnotations()}
                    renderAnnotation={renderAnnotationCard}
                    renderAddAnnotation={(range: DiffLineRange) => (
                      <View class="flex-row items-center gap-0.5">
                        <Button
                          accessibilityLabel={`Add draft comment at line ${range.end + 1}`}
                          onPress={() => openDraftComposer(range)}
                          class="h-5 w-5 items-center justify-center rounded bg-[#2f5496] hover:bg-[#3d68b5]"
                        >
                          <Text class="text-[11px] font-bold text-[#ffffff]">+</Text>
                        </Button>
                        <Button
                          accessibilityLabel={`Ask agent about line ${range.end + 1}`}
                          onPress={() => void attachDiffAnchor(range)}
                          class="h-5 items-center justify-center rounded bg-[#1d3a33] px-1 hover:bg-[#264d44]"
                        >
                          <Text class="text-[9.5px] font-medium text-[#8ad9bc]">Ask</Text>
                        </Button>
                      </View>
                    )}
                    onLineSelectionChange={({ range }) => selectedRange.set(range)}
                  />
                </>
              ) : (
                <View class="flex-1 items-center justify-center p-6">
                  <Text class="text-[12.5px] text-[#7c7c8a]">
                    {loadingDetail() ? "Loading pull request diff…" : "No diff files available for this pull request."}
                  </Text>
                </View>
              )}
            </View>
          </ResizablePanel>

          {/* Right Panel: Live pr_review Conversation */}
          <ResizablePanel size={380} minSize={280} maxSize={640} class="min-h-0 bg-[#111114]">
            {snap ? (
              <WorkspaceConversation
                snapshot={snap}
                workspaceId={workspaceId()}
                sidePane
                instances={[...props.instances]}
                selection={convSelection()}
                draft={convDraft()}
                draftAnchors={convDraftAnchors()}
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
                  if (!disposed) {
                    convSnapshot.update((prev) =>
                      prev
                        ? { ...prev, items: [...earlier.items, ...prev.items] }
                        : earlier,
                    );
                  }
                }}
                compact={convCompact()}
                streamingText={convStreamingText()}
                toolActivity={convToolActivity()}
                actionBusy={convActionBusy()}
                actionError={convActionError()}
                onDraft={(text) => convDraft.set(text)}
                onSubmit={(text) => void submitPrMessage(text)}
                onCompact={() => convCompact.update((v) => !v)}
                onSelectionChange={(sel) => convSelection.set(sel)}
                onCancelAttempt={(attemptId) => {
                  void ThreadHost.cancelAttempt(nextCommandId("pr-cancel"), workspaceId(), "", attemptId)
                    .catch((err) => { if (!disposed) convActionError.set(String(err)); });
                }}
                onRetryRequest={(requestId) => {
                  void ThreadHost.retryAttempt(nextCommandId("pr-retry"), workspaceId(), "", requestId)
                    .catch((err) => { if (!disposed) convActionError.set(String(err)); });
                }}
                onResolveUncertain={(attemptId, resolution) => {
                  void ThreadHost.resolveUncertainAttempt(nextCommandId("pr-resolve"), workspaceId(), "", attemptId, resolution, "")
                    .catch((err) => { if (!disposed) convActionError.set(String(err)); });
                }}
                onAnswerRequest={(requestId, decision, answerJson) => {
                  void ThreadHost.answerRequest(nextCommandId("pr-answer"), workspaceId(), "", requestId, decision, answerJson)
                    .catch((err) => { if (!disposed) convActionError.set(String(err)); });
                }}
                onCreateTaskFromDraft={async () => ""}
                onOpenDraftTask={async () => {}}
              />
            ) : (
              <View class="flex-1 items-center justify-center p-4">
                <Text class="text-[12px] text-[#7c7c8a]">Preparing PR review thread…</Text>
              </View>
            )}
          </ResizablePanel>
        </ResizablePanelGroup>
      </View>
    );
  };

  return (
    <View class="min-h-0 flex-1">
      {selectedPrId() ? renderReviewView() : renderListView()}
    </View>
  );
}
