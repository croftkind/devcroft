import { mentionParts, remainingAttachments, represents, type Mention } from "./mentions";
import type { RichEditorFile } from "nsh/base";
import { queuedEdits } from "./queuedEdits";
import { InboxTargetView, type InboxFocus, type AddressReviewRequest, isRetryableRequest } from "../ConversationTimeline";
import { createAutocomplete, type Suggestion } from "../../ui/Autocomplete";
import { batch, cleanup, computed, effect, linkedSignal, signal, token, untracked, type ScrollRef, type ViewRef } from "nsh";
import { pickFiles } from "../fileDialogs";
import type { JSX } from "nsh/jsx-runtime";
import {
  HostBridge, WikiHost, type WikiSummaryDto, type DraftFileDto,
  type ArtifactPublicationDto,
  type ArtifactSummaryDto,
  type ConversationSnapshotDto,
  type ConversationSummaryDto,
  type ProviderInstanceDto,
  type SessionRepoDto,
  type TimelineItemDto,
  type WorkRequestDto,
} from "devcroft/native";
import { duplicateAnchor, isVisual, maxArtifactAnchors, type MessageAnchor } from "../artifactAnchors";
import { formatDurationCompact, parseUsage } from "../providerUsage";
import { parseTurnSteps, type TurnStep } from "../conversationStream";
import {
  buildReviewRepoPills,
  extractFullReviewFindings,
  parseCoordinationCard,
  parseMetadataObject,
  providerBadgeLabel,
  hasBackgroundWork,
} from "../threadUiHelpers";
import {
  approvalPolicyOptionsForProvider,
  defaultExecutionOptionsForInstance,
  formatEffortLabel,
  providerMeta,
  providerRequiresNetworkAccess,
  type ThreadModelSelection,
  type TurnExecutionOptions,
} from "../workspaceModels";
import type { IconName } from "../workspaceUI";
import { getPaneCursor, registerPane, setPaneCursor } from "../navigation/paneRegistry";
import { registerShortcutScope, type PaneId } from "../navigation/navigationStore";

export type WorkspaceConversationProps = {
  inactive?: boolean;
  unreadAttemptId?: string;
  onResultSeen?: (attemptId: string) => void;
  snapshot?: ConversationSnapshotDto;
  draftIdentity?: string;
  draftKind?: "general" | "session_child";
  inboxFocus?: InboxFocus;
  workspaceId: string;
  sidePane?: boolean;
  toolPane?: "diff";
  focusRingInColumn?: boolean;
  timelineHeader?: JSX.Element;
  toolbarInset?: number;
  startRequested?: boolean;
  onStartHandled?: () => void;
  onTimelineHeaderHiddenChange?: (hidden: boolean) => void;
  emptyState?: JSX.Element;
  composerActions?: JSX.Element;
  composerFocusRequest?: number;
  instances: ProviderInstanceDto[];
  selection: ThreadModelSelection;
  executionOptions?: TurnExecutionOptions;
  onExecutionOptionsChange?: (next: TurnExecutionOptions) => void;
  artifacts?: ArtifactSummaryDto[];
  onLoadMentionFiles?: (query?: string) => Promise<{ files: string[]; truncated: boolean }>;
  onAddDraftAnchor?: (anchor: MessageAnchor) => void;
  onRestoreDraft?: (text: string, anchors: MessageAnchor[]) => void;
  onClearDraft?: () => void;
  onOpenProviderLogin?: () => void;
  draft: string;
  draftAnchors: MessageAnchor[];
  onOpenArtifactAnchor: (anchor: MessageAnchor) => void;
  onRemoveArtifactAnchor: (anchor: MessageAnchor) => void;
  onOpenArtifact: (artifact: ArtifactPublicationDto) => void;
  onOpenArtifactRevision: (artifactId: string, rev: number) => void;
  onOpenFile?: (path: string) => void;
  onOpenWiki?: (slug: string) => void;
  onLoadEarlier: () => Promise<void>;
  liveSteps: readonly TurnStep[];
  actionBusy: boolean;
  actionError: string;
  sessionRepos?: SessionRepoDto[];
  childConversations?: ConversationSummaryDto[];
  reviewConversations?: ConversationSummaryDto[];
  onDraft: (draft: string) => void;
  onSubmit: (text: string) => void;
  warmCompaction?: { milestone: string; tokens: number };
  coldWake?: { tokens: number; automatic: boolean };
  onResumeFullContext?: () => void;
  onRollover?: () => void;
  onCompact: () => void;
  onSelectionChange: (selection: ThreadModelSelection) => void;
  onStopBackgroundWork: (ownerAttemptId: string) => void;
  onCancelAttempt: (attemptId: string) => void;
  onCancelQueuedWork?: (requestId: string, priorAttempts?: number) => Promise<boolean | undefined>;
  onRetryRequest: (requestId: string) => void;
  onResolveUncertain: (attemptId: string, resolution: string) => void;
  onAnswerRequest: (requestId: string, decision: string, answerJson: string) => void;
  onRetryCheckouts?: () => void;
  onBackToMain?: () => void;
  onOpenThread?: (conversationId: string) => void;
  onOpenCheckpointDiff?: (attemptId: string, repoName?: string) => void;
  onStartReview?: (targetRepos?: string[]) => void;
  onAddressReview?: (req: AddressReviewRequest) => void;
  onNewChildWithOtherProvider?: () => void;
};

export type ConversationController = ReturnType<typeof createConversationController>;

export function createConversationController(props: WorkspaceConversationProps) {
  let input: { focus(): void; complete(query: string, mention: Mention): void } | undefined;
  const draftParts = computed(() => mentionParts(props.draft, props.draftAnchors, !!props.onOpenFile, !!props.onOpenWiki));
  const attachments = computed(() => remainingAttachments(props.draftAnchors, draftParts()));
  let timeline: ScrollRef | undefined;
  let followingLatest = true;
  const scrolledAway = signal(false);
  let scrollOffset = 0;
  let timelineHeaderHeight = 0;
  let transcriptHeight = 0;
  // Only the floating part of the footer occludes the scroll viewport.
  const footerHeight = signal(0);
  let historyPosition: { firstSeq: number; height: number } | undefined;
  const conversationId = computed(() => props.snapshot?.summary.conversationId ?? "");
  const turnRefs = computed(() => {
    conversationId();
    return new Map<string, ViewRef>();
  });
  // A selected conversation can be hidden, scrolled back, or still loading its final turn.
  let scheduleVisibilityCheck: (() => void) | undefined;
  effect(() => {
    const attemptId = props.unreadAttemptId;
    if (!attemptId || props.inactive) return;
    const item = props.snapshot?.items.findLast(entry => entry.attemptId === attemptId &&
      entry.role === "assistant" && (entry.kind === "message" || entry.kind === "assistant_message"));
    if (!item) return;
    let revision = 0;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const check = async (current: number) => {
      const row = turnRefs().get(item.itemId);
      if (!row || !timeline) return;
      try {
        const [message, viewport] = await Promise.all([row.measure(), timeline.measure()]);
        if (current !== revision || turnRefs().get(item.itemId) !== row || !message || !viewport) return;
        const visible = Math.min(message.pagePosition.y + message.bounds.size.height, viewport.pagePosition.y + viewport.bounds.size.height - composerInset())
          - Math.max(message.pagePosition.y, viewport.pagePosition.y + (toolbarAboveNotices() ? 0 : props.toolbarInset ?? 0));
        if (visible >= Math.min(24, message.bounds.size.height) && visible > 0) props.onResultSeen?.(attemptId);
      } catch { /* The view was removed during measurement. */ }
    };
    scheduleVisibilityCheck = () => {
      clearTimeout(timer);
      const current = ++revision;
      timer = setTimeout(() => void check(current), 300);
    };
    scheduleVisibilityCheck();
    return () => {
      revision++;
      scheduleVisibilityCheck = undefined;
      clearTimeout(timer);
    };
  });
  const turnCursor = signal<number>(-1);
  const historyRequest = signal<Promise<void> | null>(null);
  const historyError = signal("");
  const firstSeq = computed(() => props.snapshot?.items[0]?.itemSeq ?? 0);
  const chatColumnClass = () => {
    if (props.sidePane) return "w-full max-w-[780px] self-center px-2.5";
    // Include the 20px gutters on each side of the reading column.
    return "w-full max-w-[780px] self-center px-5";
  };
  const reportTimelineHeaderVisibility = () =>
    props.onTimelineHeaderHiddenChange?.(timelineHeaderHeight > 0 && scrollOffset > 44);

  effect(() => {
    conversationId();
    batch(() => {
      followingLatest = true;
      scrolledAway.set(false);
      scrollOffset = 0;
      untracked(() => props.onTimelineHeaderHiddenChange?.(false));
      historyPosition = undefined;
      turnCursor.set(-1);
      historyRequest.set(null);
      historyError.set("");
    });
    timeline?.scrollToEnd({ animated: false });
  });
  effect(() => {
    if (props.inboxFocus) followingLatest = false;
  });

  const loadEarlier = (preservePosition = true) => {
    const pending = historyRequest();
    if (pending) return pending;
    const before = firstSeq();
    historyPosition = preservePosition ? { firstSeq: before, height: transcriptHeight } : undefined;
    historyError.set("");
    const request: Promise<void> = props.onLoadEarlier().catch((error) => {
      if (historyRequest() === request) historyError.set(String(error));
    }).finally(() => {
      if (historyRequest() !== request) return;
      if (firstSeq() >= before) historyPosition = undefined;
      historyRequest.set(null);
    });
    historyRequest.set(request);
    return request;
  };

  const goToStart = async () => {
    const id = conversationId();
    followingLatest = false;
    historyPosition = undefined;
    timeline?.scrollTo({ y: 0, animated: false });
    while (firstSeq() > 1) {
      const before = firstSeq();
      await loadEarlier(false);
      if (conversationId() !== id || firstSeq() >= before) break;
      historyPosition = undefined;
      timeline?.scrollTo({ y: 0, animated: false });
    }
  };
  effect(() => {
    if (!props.startRequested) return;
    untracked(() => {
      props.onStartHandled?.();
      void goToStart();
    });
  });

  const kind = () => props.snapshot?.summary.kind ?? props.draftKind ?? "session_main";
  const isGeneralChat = () => kind() === "general";
  const queuedRequests = computed(() =>
    (props.snapshot?.workRequests ?? []).filter((req) => req.status === "queued"),
  );
  const queuedRequestIds = computed(() => new Set(queuedRequests().map((req) => req.requestId)));
  const transcript = computed(() => {
    const snap = props.snapshot;
    if (!snap) return [];
    const queuedIds = queuedRequestIds();
    const entries: Array<TimelineItemDto | ArtifactPublicationDto> = [];
    const publications = snap.artifactPublications;
    const pendingChildRequests = new Set(snap.pendingChildRequestIds);
    let next = 0;
    for (const item of snap.items) {
      if (item.role === "user" && queuedIds.size > 0) {
        const reqId = parseMetadataObject(item.metadataJson).request_id;
        if (typeof reqId === "string" && queuedIds.has(reqId)) continue;
      }
      if (item.kind === "child_approval_needed") {
        const card = parseCoordinationCard(item);
        if (card?.type === "child_approval_needed" && !pendingChildRequests.has(card.runtimeRequestId)) continue;
      }
      while (next < publications.length && publications[next].createdAtMs < item.createdAtMs) {
        entries.push(publications[next++]);
      }
      entries.push(item);
    }
    return entries.concat(publications.slice(next));
  });
  const isSessionChild = () => kind() === "session_child";
  const isSessionReview = () => kind() === "session_review";
  const isPrReview = () => kind() === "pr_review";
  const activeAttempt = computed(() =>
    [...(props.snapshot?.attempts ?? [])]
      .reverse()
      .find((att) => ["dispatching", "running", "waiting_for_input", "cancelling"].includes(att.status)),
  );
  const background = computed(() => hasBackgroundWork(props.snapshot?.summary));
  const backgroundOwner = computed(() => activeAttempt() ??
    props.snapshot?.attempts.find((att) => att.status === "background_running"));
  const stopLabel = () => activeAttempt() ? "Stop turn & background work" : "Stop background work";
  const now = signal(Date.now());
  effect(() => {
    if (!background() && !activeAttempt()) return;
    let timer: ReturnType<typeof setTimeout>;
    const tick = () => {
      now.set(Date.now());
      timer = setTimeout(tick, 1000);
    };
    tick();
    return () => clearTimeout(timer);
  });
  const insertMenuOpen = signal(false);
  const approvalMenuOpen = signal(false);
  const composerProvider = computed(() => {
    const id = props.selection.providerInstanceId || props.snapshot?.summary.providerInstanceId;
    return props.instances.find((instance) => instance.providerInstanceId === id);
  });
  const isSwitchingProvider = computed(() => {
    const current = props.snapshot?.summary.providerInstanceId;
    const next = props.selection.providerInstanceId;
    return !!current && !!next && current !== next;
  });
  const requestById = computed(() => new Map((props.snapshot?.workRequests ?? []).map((r) => [r.requestId, r])));
  const isNetworkLockedOn = computed(() =>
    isGeneralChat() || providerRequiresNetworkAccess(composerProvider()?.provider),
  );
  const approvalScopeLabel = computed(() =>
    isGeneralChat() ? "Host" : "Session",
  );
  const activeApprovalOptions = computed(() => {
    const hostMode = isGeneralChat();
    return approvalPolicyOptionsForProvider(composerProvider()?.provider).map((opt) => {
      if (opt.value === "on-request") {
        return {
          value: opt.value,
          label: "Ask",
          icon: "shield" as IconName,
          iconColor: token("dev-muted"),
          description: "Confirm before file edits & shell commands",
        };
      }
      if (opt.value === "untrusted") {
        return {
          value: opt.value,
          label: "Auto-edit",
          icon: "edit" as IconName,
          iconColor: token("dev-link"),
          description: hostMode
            ? "Auto-approve safe edits; ask on shell"
            : "Auto-approve session checkout edits; ask on shell",
        };
      }
      return {
        value: opt.value,
        label: "Auto-approve",
        icon: "bot" as IconName,
        iconColor: token("dev-caution"),
        description: hostMode
          ? "Auto-approve edits & commands on host"
          : "Auto-approve edits & commands in session checkout",
      };
    });
  });
  const resolvedExecutionOptions = computed<TurnExecutionOptions>(() => {
    const base = props.executionOptions ?? defaultExecutionOptionsForInstance(composerProvider());
    return isNetworkLockedOn() ? { ...base, networkAccess: true } : base;
  });
  const currentApprovalOption = computed(() =>
    activeApprovalOptions().find((opt) => opt.value === resolvedExecutionOptions().approvalPolicy)
    ?? activeApprovalOptions()[0],
  );
  const insertComposerToken = (token: string) => {
    const cur = props.draft;
    const prefix = cur.length > 0 && !/\s$/.test(cur) ? `${cur} ` : cur;
    props.onDraft(`${prefix}${token}`);
    input?.focus();
  };

  const composerContext = computed(() => {
    const attempts = props.snapshot?.attempts ?? [];
    const checkpoint = props.snapshot?.items.findLast((item) => item.kind === "context_checkpoint");
    const latest = attempts.findLast((attempt) => !!attempt.nativeConversationId &&
      (!checkpoint || attempt.createdAtMs > checkpoint.createdAtMs));
    if (!latest) return;
    const latestRequest = requestById().get(latest.requestId);
    const model = props.selection.model;
    if (!latestRequest || latestRequest.providerInstanceId !== composerProvider()?.providerInstanceId ||
        (model && latestRequest.model && latestRequest.model !== model)) return;
    for (let index = attempts.length - 1; index >= 0; index--) {
      const attempt = attempts[index];
      if (checkpoint && attempt.createdAtMs <= checkpoint.createdAtMs) break;
      if (attempt.nativeConversationId !== latest.nativeConversationId) continue;
      const request = requestById().get(attempt.requestId);
      if (request?.providerInstanceId !== latestRequest.providerInstanceId || request.model !== latestRequest.model) continue;
      const context = parseUsage(attempt.usageJson).context;
      if (context) return context;
    }
  });
  const hydratedLiveSteps = computed(() =>
    activeAttempt() ? parseTurnSteps(props.snapshot?.liveTraceJson ?? "") : [],
  );
  const effectiveLiveSteps = computed(() =>
    props.liveSteps.length > 0 ? props.liveSteps : hydratedLiveSteps(),
  );
  const showLiveResponse = computed(() => !!activeAttempt() || effectiveLiveSteps().length > 0);
  const showEmptyState = computed(() => !!props.emptyState && transcript().length === 0 && !showLiveResponse());
  const activeRunRequest = computed(() => {
    const attempt = activeAttempt();
    if (!attempt) return undefined;
    return props.snapshot?.workRequests.find((req) =>
      req.ownerAttemptId === attempt.attemptId && req.status === "running",
    ) ?? requestById().get(attempt.requestId);
  });
  const activeRunMeta = computed(() => {
    const req = activeRunRequest();
    const parts: string[] = [];
    if (req?.model?.trim()) parts.push(req.model.trim());
    if (req?.effort?.trim()) parts.push(formatEffortLabel(req.effort.trim()));
    const startedAt = activeAttempt()?.createdAtMs;
    if (startedAt && startedAt > 0) {
      const elapsed = formatDurationCompact(Math.max(0, now() - startedAt)) || "0s";
      parts.push(elapsed);
    }
    return parts.join(" · ");
  });
  const activeRunStatus = computed(() => {
    switch (activeAttempt()?.status) {
      case "dispatching": return "Starting…";
      case "waiting_for_input": return "Waiting for your approval or answer…";
      case "cancelling": return "Stopping active run…";
      default: {
        const steps = effectiveLiveSteps();
        if (steps.length === 0) return "Working…";
        const runningTool = [...steps].reverse().find((s) => s.type === "tool_call" && s.status === "running");
        if (runningTool && runningTool.type === "tool_call") {
          if (runningTool.kind === "shell") return "";
          return runningTool.title || "Running tool…";
        }
        const last = steps[steps.length - 1];
        if (last.type === "thought" && last.completed_at_ms === undefined) return "Thinking…";
        return "Responding…";
      }
    }
  });
  const uncertainAttempts = computed(() =>
    (props.snapshot?.attempts ?? []).filter((att) => att.status === "uncertain"),
  );
  const latestRetryableRequest = computed(() => {
    const requests = props.snapshot?.workRequests ?? [];
    const latest = requests[requests.length - 1];
    if (!latest || !isRetryableRequest(latest)) return undefined;
    if (latest.retryable === true) return latest;
    if (latest.status === "cancelled" && latest.sourceKind === "user") {
      const previouslyAdmitted = !!latest.ownerAttemptId ||
        !!props.snapshot?.attempts.some(a => a.requestId === latest.requestId);
      if (!previouslyAdmitted) return undefined;
    }
    return latest;
  });
  const failedRepos = computed(() =>
    (props.sessionRepos ?? []).filter((repo) => repo.checkoutPhase === "failed"),
  );

  // Child header write-lock and queued-repo derivation
  const childLockedRepos = computed(() => {
    const active = activeAttempt();
    if (active && active.lockedRepos.length > 0) return active.lockedRepos;
    const uncertain = uncertainAttempts().flatMap((att) => att.lockedRepos);
    if (uncertain.length > 0) return [...new Set(uncertain)];
    return [];
  });
  const childQueuedRepos = computed(() => {
    const locked = new Set(childLockedRepos());
    const queued = (props.snapshot?.workRequests ?? [])
      .filter((req) => req.status === "queued")
      .flatMap((req) => req.targetRepos)
      .filter((repo) => !locked.has(repo));
    return [...new Set(queued)];
  });
  const childTargetRepos = computed(() => {
    const locked = childLockedRepos();
    if (locked.length > 0) return locked;
    const queued = childQueuedRepos();
    if (queued.length > 0) return queued;
    const lastTargets = [...(props.snapshot?.workRequests ?? [])]
      .reverse()
      .find((req) => req.targetRepos.length > 0)?.targetRepos;
    return lastTargets ?? [];
  });

  // Review header pinned repo pills (comparing reviewed pinned_oid vs canonical latestCheckpointOid)
  const reviewPills = computed(() =>
    isSessionReview() && props.snapshot
      ? buildReviewRepoPills(props.snapshot?.summary.pinnedRefsJson, props.sessionRepos ?? [], true)
      : [],
  );
  const latestReviewFindings = computed(() => props.snapshot ? extractFullReviewFindings(props.snapshot) : "");

  const attemptById = computed(() => new Map((props.snapshot?.attempts ?? []).map((a) => [a.attemptId, a])));
  const inboxItem = () => props.inboxFocus?.item;
  const focusedRequestId = () => inboxItem()?.sourceKind === "runtime_request" ? inboxItem()?.sourceId : undefined;
  const focusedUncertainId = () => inboxItem()?.sourceKind === "uncertain_attempt" ? inboxItem()?.sourceId : undefined;
  const focusedTimelineId = computed(() => {
    const item = inboxItem();
    const snap = props.snapshot;
    if (!item || !snap) return undefined;
    const findLast = (match: (entry: TimelineItemDto) => boolean) => snap.items.findLast(match)?.itemId;
    switch (item.sourceKind) {
      case "attempt_completion":
        return findLast((entry) => entry.attemptId === item.sourceId && entry.role === "assistant" && entry.kind === "message");
      case "child_blocker":
        return findLast((entry) => entry.kind === "blocker" && entry.attemptId === item.sourceId);
      case "delegation_blocker": {
        const request = snap.delegations.find((entry) => entry.delegationId === item.sourceId)?.childRequestId;
        return request ? findLast((entry) => entry.kind === "blocker" && attemptById().get(entry.attemptId)?.requestId === request) : undefined;
      }
      default:
        return undefined;
    }
  });
  const fallbackInboxFocus = () => props.inboxFocus
    && !focusedTimelineId()
    && !(props.snapshot?.pendingRequests ?? []).some((entry) => entry.runtimeRequestId === focusedRequestId())
    && !uncertainAttempts().some((entry) => entry.attemptId === focusedUncertainId());

  const revealInboxTarget = (matches: boolean, content: JSX.Element) =>
    matches && props.inboxFocus ? <InboxTargetView target={props.inboxFocus}>{content}</InboxTargetView> : content;

  const providerDisplayName = (providerInstanceId?: string) => {
    const inst = props.instances.find((i) => i.providerInstanceId === providerInstanceId);
    if (!inst) return undefined;
    return inst.displayName || providerMeta(inst.provider).name;
  };
  const activeProviderName = () => {
    const attempt = activeAttempt();
    const request = attempt && (props.snapshot?.workRequests.find((req) =>
      req.ownerAttemptId === attempt.attemptId && req.status === "running",
    ) ?? requestById().get(attempt.requestId));
    return providerDisplayName(request?.providerInstanceId || props.snapshot?.summary.providerInstanceId) || "Devcroft";
  };
  const threadProviderBadge = computed(() =>
    providerBadgeLabel(props.snapshot?.summary.providerInstanceId, props.instances),
  );

  const mentionFiles = signal<string[]>([]);
  const mentionFilesLoadedFor = signal("");
  const mentionFilesTruncated = signal(false);
  const mentionQueryFetched = signal<Record<string, boolean>>({});
  const identity = () => JSON.stringify([props.workspaceId, conversationId(), props.draftIdentity]);
  const attachmentIssue = signal<{ draft: string; message: string }>();
  const attachError = computed(() => attachmentIssue()?.draft === identity() ? attachmentIssue()!.message : "");
  const reportAttachmentIssue = (message: string) => attachmentIssue.set(message ? { draft: identity(), message } : undefined);

  type AutocompleteTrigger = {
    kind: "slash" | "file" | "artifact" | "wiki";
    query: string;
    rawQuery: string;
    start: number;
    end: number;
  };

  const detectAutocompleteTrigger = (text: string): AutocompleteTrigger | null => {
    const slashMatch = /^\/([^\s]*)$/.exec(text);
    if (slashMatch) {
      return {
        kind: "slash",
        query: slashMatch[1].toLowerCase(),
        rawQuery: slashMatch[1],
        start: 0,
        end: text.length,
      };
    }
    const wiki = /\[\[([^\[\]\n]*)$/.exec(text);
    if (wiki && props.onOpenWiki) return { kind: "wiki", query: wiki[1].toLowerCase(), rawQuery: wiki[1], start: wiki.index, end: text.length };
    const tokenMatch = /(?:^|\s)([@$])([^\s]*)$/.exec(text);
    if (tokenMatch) {
      const sigil = tokenMatch[1];
      const rawQuery = tokenMatch[2];
      const query = rawQuery.toLowerCase();
      const start = text.length - rawQuery.length - 1;
      return {
        kind: sigil === "@" ? "file" : "artifact",
        query,
        rawQuery,
        start,
        end: text.length,
      };
    }
    return null;
  };

  const activeTrigger = computed(() => detectAutocompleteTrigger(props.draft));

  effect(() => {
    const trig = activeTrigger();
    const key = `${props.workspaceId}:${props.snapshot?.summary.sessionId}`;
    if (trig?.kind !== "file" || !props.onLoadMentionFiles) return;
    if (mentionFilesLoadedFor() !== key) {
      mentionFilesLoadedFor.set(key);
      mentionFilesTruncated.set(false);
      mentionQueryFetched.set({});
      void props.onLoadMentionFiles("").then(({ files, truncated }) => {
        if (mentionFilesLoadedFor() !== key) return;
        mentionFiles.set(files);
        mentionFilesTruncated.set(truncated);
      }).catch(() => {});
      return;
    }
    if (mentionFilesTruncated() && trig.rawQuery.length > 0) {
      const queryKey = `${key}:${trig.query}`;
      if (!mentionQueryFetched()[queryKey]) {
        const rawQuery = trig.rawQuery;
        let cancelled = false;
        const timer = setTimeout(() => {
          if (cancelled || mentionFilesLoadedFor() !== key) return;
          mentionQueryFetched.update((prev) => ({ ...prev, [queryKey]: true }));
          void props.onLoadMentionFiles?.(rawQuery).then(({ files }) => {
            if (cancelled || mentionFilesLoadedFor() !== key || files.length === 0) return;
            mentionFiles.update((prev) => {
              const seen = new Set(prev);
              const merged = [...prev];
              for (const f of files) {
                if (!seen.has(f)) {
                  seen.add(f);
                  merged.push(f);
                }
              }
              return merged;
            });
          }).catch(() => {});
        }, 120);
        return () => {
          cancelled = true;
          clearTimeout(timer);
        };
      }
    }
  });

  const wikiEntries = linkedSignal((): WikiSummaryDto[] => { activeTrigger(); return []; });
  effect(() => {
    const trig = activeTrigger();
    if (trig?.kind !== "wiki") return;
    let current = true;
    const timer = setTimeout(() => {
      const request = trig.rawQuery ? WikiHost.search(trig.rawQuery, "", 8) : WikiHost.list("");
      void request.then(entries => { if (current) wikiEntries.set(entries.slice(0, 8)); }).catch(() => {});
    }, 100);
    return () => { current = false; clearTimeout(timer); };
  });

  const pendingPastes = signal(0);
  const edits = queuedEdits(props, () => input?.focus());
  const editing = edits.editing;
  let mounted = true;
  cleanup(() => { mounted = false; });
  const ingest = async (load: () => Promise<Array<DraftFileDto & { selectedPath?: string }>>) => {
    if (!props.onAddDraftAnchor || editing()) return;
    const origin = identity();
    const current = () => mounted && origin === identity();
    batch(() => { pendingPastes.update(n => n + 1); reportAttachmentIssue(""); });
    try {
      const files = await load();
      if (!current()) return;
      batch(() => {
        const draft = [...props.draftAnchors];
        for (const file of files) {
          const anchor: MessageAnchor = { kind: "file_attachment", path: file.path, name: file.name,
            mime_type: file.mimeType, width: file.width, height: file.height, thumbnailDataUrl: file.thumbnailDataUrl,
            selectedPath: file.selectedPath };
          if (duplicateAnchor(draft, anchor)) continue;
          if (draft.length >= maxArtifactAnchors) { reportAttachmentIssue("A message can have up to eight attachments."); break; }
          props.onAddDraftAnchor?.(anchor);
          draft.push(anchor);
        }
      });
    } catch (err) {
      if (current()) reportAttachmentIssue(String(err));
    } finally {
      if (mounted) pendingPastes.update(n => n - 1);
    }
  };
  const prepareFiles = async (paths: string[]) => {
    if (paths.length > maxArtifactAnchors) throw new Error("Select up to eight files.");
    const result = [];
    for (const raw of paths) {
      if (!raw.startsWith("/") && !/^file:\/\/\/[^?#]*$/.test(raw)) throw new Error("Select local files only.");
      const path = raw.startsWith("/") ? raw : decodeURIComponent(raw.slice(7));
      if (path.startsWith("//") || path.includes("\0")) throw new Error("Invalid file URL.");
      result.push({ ...await HostBridge.prepareDraftFile(path), selectedPath: path });
    }
    return result;
  };
  const attachFiles = () => ingest(async () => prepareFiles(await pickFiles("Attach Files or Images")));
  const dropFiles = (uris: string[]) => ingest(() => prepareFiles(uris));
  const captureScreenshot = () => ingest(async () => {
    const file = await HostBridge.captureScreenshot();
    return file ? [file] : [];
  });
  const pasteFiles = (files: RichEditorFile[], uris: string[], tooLarge: boolean) => ingest(async () => {
    if (tooLarge) throw new Error("Images must be 12 MiB or smaller.");
    if (uris.length) return prepareFiles(uris);
    if (files.length > maxArtifactAnchors) throw new Error("Paste up to eight images.");
    const results = [];
    for (const file of files) {
      if (!file.mime.startsWith("image/")) continue;
      results.push(await HostBridge.savePastedImage({ mime: file.mime, data: file.data }));
    }
    return results;
  });
  const pasteImage = () => ingest(async () => {
    const file = await HostBridge.pasteClipboardImage();
    if (!file) throw new Error("Clipboard does not contain an image.");
    return [file];
  });

  const canCompact = () =>
    !!props.snapshot?.attempts.length && !props.actionBusy && !isSwitchingProvider() &&
    !!composerProvider() && composerProvider()?.provider !== "scripted";

  const runSlashCommand = (cmd: string): boolean => {
    switch (cmd) {
      case "/login":
        if (!props.onOpenProviderLogin) return false;
        props.onDraft("");
        props.onOpenProviderLogin();
        return true;
      case "/rollover":
        if (props.onRollover) {
          props.onDraft("");
          props.onRollover();
        }
        return true;
      case "/compact":
        if (!canCompact()) return true;
        props.onDraft("");
        props.onCompact();
        return true;
      case "/network":
        if (isNetworkLockedOn() || !props.onExecutionOptionsChange) return false;
        props.onDraft("");
        {
          const cur = resolvedExecutionOptions();
          props.onExecutionOptionsChange({ ...cur, networkAccess: !cur.networkAccess });
        }
        return true;
      case "/attach":
        if (!props.onAddDraftAnchor) return false;
        props.onDraft("");
        void attachFiles();
        return true;
      case "/paste":
        if (!props.onAddDraftAnchor) return false;
        props.onDraft("");
        void pasteImage();
        return true;
      case "/clear":
        props.onDraft("");
        props.onClearDraft?.();
        return true;
      default:
        return false;
    }
  };

  const autocompleteItems = computed<Suggestion[]>(() => {
    const trig = activeTrigger();
    if (!trig) return [];
    if (trig.kind === "slash") {
      const commands = [
        ...(props.onOpenProviderLogin
          ? [{ cmd: "/login", detail: "Sign in to the active provider" }]
          : []),
        ...(props.onRollover ? [{ cmd: "/rollover", detail: "Start fresh with a handoff on the same checkouts" }] : []),
        ...(canCompact() ? [{ cmd: "/compact", detail: "Compact session context" }] : []),
        ...(props.onExecutionOptionsChange && !isNetworkLockedOn()
          ? [{ cmd: "/network", detail: "Toggle network access for the next turn" }]
          : []),
        ...(props.onAddDraftAnchor
          ? [
              { cmd: "/attach", detail: "Attach local files or images" },
              { cmd: "/paste", detail: "Paste image from clipboard" },
            ]
          : []),
        { cmd: "/clear", detail: "Clear draft and attachments" },
      ];
      return commands
        .filter((c) => c.cmd.slice(1).includes(trig.query))
        .map((c) => ({
          id: c.cmd,
          label: c.cmd,
          detail: c.detail,
          onSelect: () => {
            runSlashCommand(c.cmd);
          },
        }));
    }
    const complete = (mention: Mention) => {
      if (mention.kind === "artifact" && props.onAddDraftAnchor && props.draftAnchors.length >= maxArtifactAnchors
        && !props.draftAnchors.some(anchor => represents(mention, anchor))) {
        reportAttachmentIssue("A message can have up to eight attachments.");
        return;
      }
      input?.complete(props.draft.slice(trig.start, trig.end), mention);
    };
    if (trig.kind === "wiki") {
      return wikiEntries().map(({ slug, title }) => ({
        id: `wiki:${slug}`, label: `[[${slug}]]`, detail: title,
        onSelect: () => complete({ kind: "wiki", slug, title: slug.split("/").pop()! }),
      }));
    }
    if (trig.kind === "file") {
      return mentionFiles()
        .filter((path) => path.toLowerCase().includes(trig.query))
        .slice(0, 8)
        .map((path) => ({
          id: `file:${path}`,
          label: `@${path}`,
          detail: "File mention",
          onSelect: () => complete({ kind: "file", path, title: path.split("/").pop()! }),
        }));
    }
    const artifacts = props.artifacts ?? [];
    return artifacts
      .filter((art) => !art.archived && art.latestRev >= 1 && (
        art.title.toLowerCase().includes(trig.query)
        || art.artifactId.toLowerCase().includes(trig.query)),
      )
      .slice(0, 8)
      .map((art) => ({
        id: `art:${art.artifactId}`,
        label: `$${art.title || art.artifactId}`,
        detail: `r${art.latestRev} · ${art.artifactId}`,
        onSelect: () => complete({ kind: "artifact", title: art.title || art.artifactId, id: art.artifactId, rev: art.latestRev }),
      }));
  });

  const submit = (text: string) => {
    const trimmed = text.trim();
    if (editing() || props.actionBusy || pendingPastes()) return;
    if (trimmed && runSlashCommand(trimmed)) return;
    if (!trimmed && props.draftAnchors.length === 0) return;
    const effectiveText = trimmed || (props.draftAnchors.some(isVisual) ? "" : "Please inspect the attached file(s).");
    followingLatest = true;
    props.onSubmit(effectiveText);
    timeline?.scrollToEnd({ animated: false });
  };
  const sendDisabled = () =>
    editing() || props.actionBusy || pendingPastes() > 0 || (!props.draft.trim() && props.draftAnchors.length === 0) || !props.selection.providerInstanceId;

  const composerPlaceholder = () => {
    if (activeAttempt()) return "Queue a follow-up message…";
    if (isPrReview()) return "Ask about this PR or draft comments…";
    if (isGeneralChat()) {
      return "Ask anything on this machine…";
    }
    if (isSessionReview()) {
      return `Follow up on ${props.snapshot?.summary.title || "Independent Review"}...`;
    }
    if (isSessionChild()) {
      if (!props.snapshot) return "Describe the work for this child thread…";
      return `Steer "${props.snapshot?.summary.title || "Child thread"}"...`;
    }
    if (props.toolPane) return "Ask your agent about this diff or request edits…";
    return "Ask anything. @ files, $ artifacts, [[wiki]], / commands";
  };

  const editQueuedRequest = async (req: WorkRequestDto) => {
    if (edits.pending() || pendingPastes()) return;
    if (edits.occupied()) {
      reportAttachmentIssue("Send or clear your current draft before editing a queued message.");
      return;
    }
    const origin = identity();
    reportAttachmentIssue("");
    if (await edits.begin(req) === false && mounted && origin === identity()) {
      reportAttachmentIssue("The queued message could not be cancelled. Your draft is unchanged.");
    }
  };

  const jumpToLatest = () => {
    followingLatest = true;
    scrolledAway.set(false);
    timeline?.scrollToEnd({ animated: false });
  };

  const paneId = computed<PaneId>(() => {
    if (isPrReview()) return "pr-chat";
    if (props.sidePane) return "inspector";
    return "center";
  });

  const messageTurnIds = computed(() =>
    (props.snapshot?.items ?? [])
      .filter((item) => item.kind === "message" || item.role === "user" || item.role === "assistant")
      .map((item) => item.itemId),
  );

  const jumpMessageTurn = (delta: 1 | -1): boolean => {
    const ids = messageTurnIds();
    if (!ids.length) return false;
    const current = turnCursor();
    const next = current < 0
      ? (delta > 0 ? 0 : ids.length - 1)
      : Math.max(0, Math.min(ids.length - 1, current + delta));
    turnCursor.set(next);
    setPaneCursor(paneId(), next);
    followingLatest = false;
    turnRefs().get(ids[next])?.reveal({ vertical: "center", animated: false });
    return true;
  };

  const findFocusedApproval = () => {
    if (props.actionBusy) return undefined;
    const approvals = (props.snapshot?.pendingRequests ?? []).filter((r) => r.kind !== "question");
    if (!approvals.length) return undefined;
    const selectedInbox = inboxItem();
    if (selectedInbox) {
      if (selectedInbox.sourceKind !== "runtime_request") return undefined;
      return approvals.find((r) => r.runtimeRequestId === selectedInbox.sourceId);
    }
    if (approvals.length === 1 && followingLatest) {
      return approvals[0];
    }
    return undefined;
  };

  const resolveFocusedApproval = (decision: "allow" | "allow_session" | "deny"): boolean => {
    const target = findFocusedApproval();
    if (!target) return false;
    props.onAnswerRequest(target.runtimeRequestId, decision, "{}");
    return true;
  };

  const modelPickerOpen = signal(false);
  let paneContainerRef: ViewRef | undefined;

  effect(() => {
    if (props.inactive) return;
    const id = paneId();
    const saved = getPaneCursor<number>(id);
    if (typeof saved === "number" && turnCursor() < 0) {
      turnCursor.set(saved);
    }
    return registerPane({
      id,
      focusTarget: () => paneContainerRef,
      openModelPicker: () => modelPickerOpen.set(true),
      move: (delta) => {
        followingLatest = false;
        const nextY = Math.max(0, scrollOffset + delta * 72);
        scrollOffset = nextY;
        timeline?.scrollTo({ y: nextY, animated: false });
      },
      halfPage: (direction) => {
        followingLatest = false;
        const nextY = Math.max(0, scrollOffset + direction * 260);
        scrollOffset = nextY;
        timeline?.scrollTo({ y: nextY, animated: false });
      },
      top: () => {
        followingLatest = false;
        scrollOffset = 0;
        timeline?.scrollTo({ y: 0, animated: false });
      },
      bottom: () => {
        followingLatest = true;
        timeline?.scrollToEnd({ animated: false });
      },
      primaryInput: () => {
        if (!input) return false;
        input.focus();
        return true;
      },
      nextSemantic: () => jumpMessageTurn(1),
      prevSemantic: () => jumpMessageTurn(-1),
      itemShortcutLabels: {
        y: "Allow once",
        a: "Allow session",
        N: "Deny",
      },
      canItemAction: {
        y: () => Boolean(findFocusedApproval()),
        a: () => Boolean(findFocusedApproval()),
        N: () => Boolean(findFocusedApproval()),
      },
      itemActions: {
        y: () => resolveFocusedApproval("allow"),
        a: () => resolveFocusedApproval("allow_session"),
        N: () => resolveFocusedApproval("deny"),
      },
    });
  });

  const composerFocused = signal(false);
  const autocomplete = createAutocomplete(autocompleteItems, () => composerFocused() && !props.inactive
    && !insertMenuOpen() && !approvalMenuOpen() && !modelPickerOpen());
  effect(() => {
    if (props.inactive || !composerFocused()) return;
    if (autocomplete.visible()) return registerShortcutScope({
      id: "composer-autocomplete",
      shortcuts: () => ({
        left: [{ key: "↑/↓", label: "Move" }, { key: "↵", label: "Accept" }, { key: "Tab", label: "Accept" }],
        right: [{ key: "esc", label: "Dismiss" }],
      }),
    });
    return registerShortcutScope({
      id: "conversation-composer-insert",
      blocksGlobal: false,
      shortcuts: () => ({
        left: [
          { key: "↵", label: "Send" },
          { key: "⇧↵", label: "Newline" },
          ...(isGeneralChat() ? [] : [{ key: "@", label: "File" }, { key: "$", label: "Artifact" }]),
        ],
        right: [{ key: "esc", label: "Normal" }],
      }),
    });
  });

  effect(() => {
    if (!insertMenuOpen() && !approvalMenuOpen()) return;
    return registerShortcutScope({
      id: insertMenuOpen() ? "composer-insert-menu" : "composer-approval-menu",
      shortcuts: () => ({
        left: [],
        right: [{ key: "esc", label: "Close" }],
      }),
    });
  });

  // Keep pinned notices below the floating toolbar. Otherwise let the transcript scroll beneath it.
  const toolbarAboveNotices = () =>
    (background() && !isGeneralChat()) || isSessionChild() || isSessionReview() || failedRepos().length > 0 || uncertainAttempts().length > 0;

  const composerInset = computed(() => !props.sidePane && !showEmptyState()
    && !props.actionError && !attachError() && !queuedRequests().length && !background()
    && !props.warmCompaction && !props.coldWake && !props.composerActions && !autocomplete.visible()
    ? footerHeight() : 0);

  return {
    background, isGeneralChat, isSessionChild, props, threadProviderBadge, childLockedRepos,
    childQueuedRepos, childTargetRepos, isSessionReview, reviewPills, latestReviewFindings, failedRepos,
    uncertainAttempts, revealInboxTarget, focusedUncertainId, showEmptyState, scrolledAway,
    footerHeight, composerInset, reportTimelineHeaderVisibility, chatColumnClass, toolbarAboveNotices, firstSeq, fallbackInboxFocus,
    inboxItem, historyRequest, loadEarlier, historyError, transcript, conversationId, turnRefs,
    attemptById, requestById, focusedTimelineId, providerDisplayName, activeAttempt,
    latestRetryableRequest, showLiveResponse, activeProviderName, activeRunMeta, activeRunStatus,
    effectiveLiveSteps, now, focusedRequestId, jumpToLatest, attachError, queuedRequests,
    edits, editQueuedRequest, stopLabel, backgroundOwner, canCompact, autocomplete, composerPlaceholder,
    composerFocused, pasteFiles, dropFiles, captureScreenshot, editing, submit, insertMenuOpen, insertComposerToken, attachFiles,
    approvalMenuOpen, currentApprovalOption, approvalScopeLabel, activeApprovalOptions,
    resolvedExecutionOptions, isNetworkLockedOn, isSwitchingProvider, isPrReview, composerContext,
    modelPickerOpen, sendDisabled, paneId,
    get timeline() { return timeline; },
    set timeline(value: ScrollRef | undefined) { timeline = value; },
    get scheduleVisibilityCheck() { return scheduleVisibilityCheck; },
    get scrollOffset() { return scrollOffset; },
    set scrollOffset(value: number) { scrollOffset = value; },
    get followingLatest() { return followingLatest; },
    set followingLatest(value: boolean) { followingLatest = value; },
    get transcriptHeight() { return transcriptHeight; },
    set transcriptHeight(value: number) { transcriptHeight = value; },
    get historyPosition() { return historyPosition; },
    set historyPosition(value: { firstSeq: number; height: number } | undefined) { historyPosition = value; },
    get timelineHeaderHeight() { return timelineHeaderHeight; },
    set timelineHeaderHeight(value: number) { timelineHeaderHeight = value; },
    draftParts, attachments, identity,
    get input() { return input; },
    set input(value: typeof input) { input = value; },
    get paneContainerRef() { return paneContainerRef; },
    set paneContainerRef(value: ViewRef | undefined) { paneContainerRef = value; },
  };
}
