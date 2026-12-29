import { Button as ActionButton, Tooltip } from "../ui";
import { transcriptKey, type InboxFocus, InboxTargetView, type AddressReviewRequest, RuntimeRequestCard, ArtifactPublicationCard, RETRYABLE_REQUEST_STATUSES, TimelineEntry } from "./ConversationTimeline";
export { type AddressReviewRequest } from "./ConversationTimeline";
import { compactConversation } from "./conversationAppearance";
import { Buffer } from "buffer";
import { Clipboard, Scroll, View, cleanup, computed, effect, signal, token, untracked, windowSize, type InputRef, type ScrollRef, type ViewRef } from "nsh";
import { Text, Input, TextView } from "./fontScale";
import { popupMotionProps, popupTransitionClass } from "../ui/motion";
import { Button, Popover } from "nsh/base";
import { pickFiles } from "./fileDialogs";
import type { JSX } from "nsh/jsx-runtime";
import {
  HostBridge,
  type ArtifactPublicationDto,
  type ArtifactSummaryDto,
  type AttemptDto,
  type ConversationSnapshotDto,
  type ConversationSummaryDto,
  type InboxItemDto,
  type ProviderInstanceDto,
  type RuntimeRequestDto,
  type SessionRepoDto,
  type TimelineItemDto,
  type WorkRequestDto,
} from "devcroft/native";
import { ArtifactAttachmentChips } from "./ArtifactAttachmentChips";
import { artifactFormat } from "./ArtifactView";
import { parseMessageAnchors, type MessageAnchor } from "./artifactAnchors";
import { ComposerStatus } from "./ComposerStatus";
import { formatRelativeTime } from "./hostUtils";
import {
  computeTurnUsageBreakdown,
  formatCompactTokens,
  formatCostUsd,
  formatDurationCompact,
  parseUsage,
  turnUsageLabels,
} from "./providerUsage";
import { RichMessage } from "./RichMessage";
import { parseTurnSteps, type TurnStep } from "./conversationStream";
import { TurnActivityRail } from "./TurnActivityRail";
import {
  buildReviewRepoPills,
  extractFullReviewFindings,
  parseCoordinationCard,
  parseMetadataObject,
  providerBadgeLabel,
  reviewPillText,
  hasBackgroundWork,
  threadStatusMeta,
  type CoordinationCardData,
  type ReviewRepoPill,
} from "./threadUiHelpers";
import { WorkspaceModelPicker } from "./WorkspaceModelPicker";
import {
  approvalPolicyOptionsForProvider,
  defaultExecutionOptionsForInstance,
  formatEffortLabel,
  providerMeta,
  providerRequiresNetworkAccess,
  type ApprovalPolicyId,
  type ThreadModelSelection,
  type TurnExecutionOptions,
} from "./workspaceModels";
import { Icon, StatusDot, runningColor, composerGlassClass, composerGlassStyle, glassPopupClass, glassStyle, popoverMacosProps, workspaceSurfaceClass, type IconName } from "./workspaceUI";
import {
  getPaneCursor,
  paneBorderStyle,
  registerPane,
  setPaneCursor,
} from "./navigation/paneRegistry";
import { registerShortcutScope, setActivePane, type PaneId } from "./navigation/navigationStore";

export function WorkspaceConversation(props: {
  inactive?: boolean;
  unreadAttemptId?: string;
  onResultSeen?: (attemptId: string) => void;
  snapshot?: ConversationSnapshotDto;
  draftKind?: "general";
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
  onCancelQueuedWork?: (requestId: string) => void;
  onRetryRequest: (requestId: string) => void;
  onResolveUncertain: (attemptId: string, resolution: string) => void;
  onAnswerRequest: (requestId: string, decision: string, answerJson: string) => void;
  onRetryCheckouts?: () => void;
  onBackToMain?: () => void;
  onOpenThread?: (conversationId: string) => void;
  onOpenCheckpointDiff?: (attemptId: string, repoName?: string) => void;
  onStartReview?: (targetRepos?: string[]) => void;
  onAddressReviewInMain?: (req: AddressReviewRequest) => void;
  onNewChildWithOtherProvider?: () => void;
}) {
  let input: InputRef | undefined;
  let timeline: ScrollRef | undefined;
  let followingLatest = true;
  const scrolledAway = signal(false);
  let scrollOffset = 0;
  let timelineHeaderHeight = 0;
  let transcriptHeight = 0;
  let historyPosition: { firstSeq: number; height: number } | undefined;
  const turnRefs = new Map<string, ViewRef>();
  // A selected conversation can be hidden, scrolled back, or still loading its final turn.
  const viewportRevision = signal(0);
  effect(() => {
    const attemptId = props.unreadAttemptId;
    if (!attemptId || props.inactive) return;
    const item = props.snapshot?.items.findLast(entry => entry.attemptId === attemptId &&
      entry.role === "assistant" && (entry.kind === "message" || entry.kind === "assistant_message"));
    if (!item) return;
    viewportRevision();
    let cancelled = false;
    const timer = setTimeout(async () => {
      const row = turnRefs.get(item.itemId);
      if (!row || !timeline) return;
      try {
        const [message, viewport] = await Promise.all([row.measure(), timeline.measure()]);
        if (cancelled || !message || !viewport) return;
        const visible = Math.min(message.pagePosition.y + message.bounds.size.height, viewport.pagePosition.y + viewport.bounds.size.height)
          - Math.max(message.pagePosition.y, viewport.pagePosition.y);
        if (visible >= Math.min(24, message.bounds.size.height) && visible > 0) props.onResultSeen?.(attemptId);
      } catch { /* The view was removed during measurement. */ }
    }, 300);
    cleanup(() => { cancelled = true; clearTimeout(timer); });
  });
  const turnCursor = signal<number>(-1);
  const historyRequest = signal<Promise<void> | null>(null);
  const historyError = signal("");
  const conversationId = computed(() => props.snapshot?.summary.conversationId ?? "");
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
    followingLatest = true;
    scrolledAway.set(false);
    scrollOffset = 0;
    untracked(() => props.onTimelineHeaderHiddenChange?.(false));
    historyPosition = undefined;
    turnCursor.set(-1);
    historyRequest.set(null);
    historyError.set("");
    timeline?.scrollToEnd({ animated: false });
    if (untracked(() => !props.inactive && !props.emptyState && (props.snapshot?.items.length ?? 0) === 0)) input?.focus();
  });
  effect(() => {
    if (props.inboxFocus) followingLatest = false;
  });
  effect(() => {
    if (props.composerFocusRequest) input?.focus();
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
    return latest && RETRYABLE_REQUEST_STATUSES.has(latest.status) ? latest : undefined;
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
  const attachError = signal("");

  type AutocompleteTrigger = {
    kind: "slash" | "file" | "artifact";
    query: string;
    rawQuery: string;
    start: number;
    end: number;
  };

  type AutocompleteItem = {
    id: string;
    label: string;
    detail: string;
    onSelect: () => void;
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
    void props.snapshot?.summary.conversationId;
    attachError.set("");
  });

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

  const guessMimeType = (filePath: string): string => {
    const lower = filePath.toLowerCase();
    if (lower.endsWith(".png")) return "image/png";
    if (lower.endsWith(".jpg") || lower.endsWith(".jpeg")) return "image/jpeg";
    if (lower.endsWith(".gif")) return "image/gif";
    if (lower.endsWith(".webp")) return "image/webp";
    if (lower.endsWith(".svg")) return "image/svg+xml";
    if (lower.endsWith(".pdf")) return "application/pdf";
    return "application/octet-stream";
  };

  const attachLocalPaths = (paths: string[]) => {
    if (!props.onAddDraftAnchor) return;
    attachError.set("");
    for (const rawPath of paths) {
      const trimmed = rawPath.trim();
      if (!trimmed) continue;
      const name = trimmed.split("/").pop() || trimmed;
      props.onAddDraftAnchor({
        kind: "file_attachment",
        path: trimmed,
        name,
        mime_type: guessMimeType(trimmed),
      });
    }
  };

  const attachFiles = async () => {
    if (!props.onAddDraftAnchor) return;
    const originConvId = props.snapshot?.summary.conversationId;
    const originWorkspaceId = props.workspaceId;
    attachError.set("");
    try {
      const picked = await pickFiles("Attach Files or Images");
      if (
        props.snapshot?.summary.conversationId !== originConvId
        || props.workspaceId !== originWorkspaceId
      ) {
        return;
      }
      if (picked && picked.length > 0) {
        attachLocalPaths(picked);
      }
    } catch (err) {
      if (
        props.snapshot?.summary.conversationId === originConvId
        && props.workspaceId === originWorkspaceId
      ) {
        attachError.set(err instanceof Error ? err.message : String(err));
      }
    }
  };

  const pendingPastes = signal(0);
  let mounted = true;
  cleanup(() => { mounted = false; });

  const pasteFiles = async (files: File[]) => {
    const images = files.filter(file => file.type.startsWith("image/"));
    if (!props.onAddDraftAnchor || !images.length) return;
    const conversation = props.snapshot?.summary.conversationId;
    const workspace = props.workspaceId;
    const current = () => mounted && conversation === props.snapshot?.summary.conversationId
      && workspace === props.workspaceId;
    pendingPastes.set(pendingPastes() + 1);
    attachError.set("");
    try {
      for (const file of images) {
        const data = Buffer.from(await file.arrayBuffer()).toString("base64");
        const path = await HostBridge.savePastedImage({ mime: file.type, data });
        if (!current()) return;
        attachLocalPaths([path]);
      }
    } catch (error) {
      if (current()) attachError.set(error instanceof Error ? error.message : String(error));
    } finally {
      pendingPastes.set(pendingPastes() - 1);
    }
  };

  const pasteImage = async () => {
    if (!props.onAddDraftAnchor) return;
    const originConvId = props.snapshot?.summary.conversationId;
    const originWorkspaceId = props.workspaceId;
    attachError.set("");
    try {
      const path = await HostBridge.pasteClipboardImage();
      if (
        props.snapshot?.summary.conversationId !== originConvId
        || props.workspaceId !== originWorkspaceId
      ) {
        return;
      }
      if (path) {
        attachLocalPaths([path]);
      } else {
        attachError.set("Clipboard does not contain an image.");
      }
    } catch (err) {
      if (
        props.snapshot?.summary.conversationId === originConvId
        && props.workspaceId === originWorkspaceId
      ) {
        attachError.set(err instanceof Error ? err.message : String(err));
      }
    }
  };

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

  const autocompleteItems = computed<AutocompleteItem[]>(() => {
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
    if (trig.kind === "file") {
      return mentionFiles()
        .filter((path) => path.toLowerCase().includes(trig.query))
        .slice(0, 8)
        .map((path) => ({
          id: `file:${path}`,
          label: `@${path}`,
          detail: "File mention",
          onSelect: () => {
            const next = `${props.draft.slice(0, trig.start)}@${path} `;
            props.onDraft(next);
          },
        }));
    }
    const artifacts = props.artifacts ?? [];
    return artifacts
      .filter((art) =>
        art.title.toLowerCase().includes(trig.query)
        || art.artifactId.toLowerCase().includes(trig.query),
      )
      .slice(0, 8)
      .map((art) => ({
        id: `art:${art.artifactId}`,
        label: `$${art.title || art.artifactId}`,
        detail: `r${art.latestRev} · ${art.artifactId}`,
        onSelect: () => {
          const next = `${props.draft.slice(0, trig.start)}$${art.title || art.artifactId} `;
          props.onDraft(next);
          if (props.onAddDraftAnchor && art.latestRev >= 1) {
            props.onAddDraftAnchor({
              kind: "artifact",
              artifact_id: art.artifactId,
              rev: art.latestRev,
              selection: {
                kind: "document",
                quote: art.title || art.artifactId,
              },
            });
          }
        },
      }));
  });

  const submit = (text: string) => {
    const trimmed = text.trim();
    if (props.actionBusy || pendingPastes()) return;
    if (trimmed && runSlashCommand(trimmed)) return;
    if (!trimmed && props.draftAnchors.length === 0) return;
    const effectiveText = trimmed || "Please inspect the attached file(s).";
    followingLatest = true;
    props.onSubmit(effectiveText);
    timeline?.scrollToEnd({ animated: false });
  };
  const sendDisabled = () =>
    props.actionBusy || pendingPastes() > 0 || (!props.draft.trim() && props.draftAnchors.length === 0) || !props.selection.providerInstanceId;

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
      return `Steer "${props.snapshot?.summary.title || "Child thread"}"...`;
    }
    if (props.toolPane) return "Ask your agent about this diff or request edits…";
    return "Ask anything. @ files, $ artifacts, [[wiki]], / commands";
  };

  const editQueuedRequest = (req: WorkRequestDto) => {
    if (!props.onCancelQueuedWork) return;
    const anchors = parseMessageAnchors(req.anchorsJson);
    props.onDraft(req.prompt);
    for (const anchor of anchors) {
      props.onAddDraftAnchor?.(anchor);
    }
    props.onCancelQueuedWork(req.requestId);
    input?.focus();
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
    turnRefs.get(ids[next])?.reveal({ vertical: "center", animated: false });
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
  effect(() => {
    if (props.inactive || !composerFocused()) return;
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

  return (
    <View
      ref={(node) => { paneContainerRef = node; }}
      focusable
      class="min-h-0 min-w-0 flex-1 border border-transparent"
      style={{
        ...(props.focusRingInColumn ? undefined : paneBorderStyle(paneId())),
        paddingTop: toolbarAboveNotices() ? props.toolbarInset : undefined,
      }}
      onFocusIn={() => setActivePane(paneId())}
    >
      {background() && !isGeneralChat() && (
        <Text class="shrink-0 bg-dev-caution/10 px-3 py-1.5 text-[11.5px] text-dev-caution">
          Provisional diff · Turns share a checkpoint until background work ends.
        </Text>
      )}
      {isSessionChild() && (
        <View
          accessibilityLabel="Pinned child thread header"
          class="shrink-0 flex-row flex-wrap items-center gap-2 border-b border-dev-divider bg-dev-field px-3 py-2"
        >
          {props.onBackToMain && (
            <Button
              accessibilityLabel="Back to Main"
              onPress={props.onBackToMain}
              class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-dev-divider bg-dev-panel px-2 hover:bg-dev-hover"
            >
              <Icon name="arrowLeft" size={11} color={token("dev-muted")} />
              <Text class="text-[11px] font-medium text-dev-body">Main</Text>
            </Button>
          )}
          <Text class="min-w-0 shrink line-clamp-1 text-[12px] font-semibold text-dev-foreground">
            {props.snapshot?.summary.title || "Child Thread"}
          </Text>
          {threadProviderBadge() && (
            <View class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-dev-outline bg-dev-panel px-2">
              <StatusDot color={threadProviderBadge()!.color} />
              <Text class="font-mono text-[10.5px] text-dev-secondary">{threadProviderBadge()!.name}</Text>
            </View>
          )}
          {childLockedRepos().map((repo) => (
            <View
              accessibilityLabel={`Child write lock: ${repo}`}
              class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-dev-caution/35 bg-dev-caution/10 px-2"
            >
              <Icon name="lock" size={10} color={token("dev-caution")} />
              <Text class="font-mono text-[10.5px] font-medium text-dev-caution">Write lock: {repo}</Text>
            </View>
          ))}
          {childQueuedRepos().map((repo) => (
            <View
              accessibilityLabel={`Child queued for: ${repo}`}
              class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-dev-caution/35 bg-dev-caution/10 px-2"
            >
              <Icon name="clock" size={10} color={token("dev-caution")} />
              <Text class="font-mono text-[10.5px] text-dev-caution">Queued for {repo}</Text>
            </View>
          ))}
          <View class="flex-1" />
          {props.onStartReview && (
            <Button
              accessibilityLabel="Start review from child"
              onPress={() => props.onStartReview?.(childTargetRepos())}
              class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-dev-violet/35 bg-dev-violet/10 px-2 hover:bg-dev-violet/16"
            >
              <Icon name="shield" size={11} color={token("dev-violet")} />
              <Text class="text-[11px] font-medium text-dev-violet">Review</Text>
            </Button>
          )}
        </View>
      )}

      {isSessionReview() && (
        <View
          accessibilityLabel="Pinned review thread header"
          class="shrink-0 flex-row flex-wrap items-center gap-2 border-b border-dev-violet/35 bg-dev-panel px-3 py-2"
        >
          {props.onBackToMain && (
            <Button
              accessibilityLabel="Back to Main"
              onPress={props.onBackToMain}
              class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-dev-violet/35 bg-dev-card px-2 hover:bg-dev-violet/16"
            >
              <Icon name="arrowLeft" size={11} color={token("dev-violet")} />
              <Text class="text-[11px] font-medium text-dev-violet">Main</Text>
            </Button>
          )}
          <View class="flex-row items-center gap-1.5">
            <Icon name="shield" size={12} color={token("dev-violet")} />
            <Text class="text-[11.5px] font-semibold text-dev-violet">
              Independent Review (no impl history)
            </Text>
          </View>
          <View class="min-w-0 flex-1 flex-row flex-wrap items-center gap-1.5">
            {reviewPills().map((pill) => (
              <Text
                accessibilityLabel={`Review pin: ${pill.repoName}`}
                class={`rounded-md border px-2 py-0.5 font-mono text-[10.5px] ${
                  pill.stale
                    ? "border-dev-caution/35 bg-dev-caution/10 text-dev-caution"
                    : "border-dev-violet/35 bg-dev-violet/10 text-dev-violet"
                }`}
              >
                {reviewPillText(pill)}
              </Text>
            ))}
          </View>
          {props.onAddressReviewInMain && (
            <Button
              accessibilityLabel="Address findings in Main"
              onPress={() =>
                props.onAddressReviewInMain?.({
                  reviewConversationId: props.snapshot?.summary.conversationId ?? "",
                  reviewTitle: props.snapshot?.summary.title || "Independent Review",
                  pills: reviewPills(),
                  fullFindings: latestReviewFindings(),
                })
              }
              class="h-6 shrink-0 items-center justify-center rounded-md border border-dev-violet/35 bg-dev-violet/10 px-2.5 hover:bg-dev-violet/16"
            >
              <Text class="text-[11px] font-medium text-dev-violet">Address findings in Main</Text>
            </Button>
          )}
        </View>
      )}

      {!isSessionReview() && failedRepos().length > 0 && (
        <View class="shrink-0 flex-row items-center justify-between gap-2 border-b border-dev-negative/35 bg-dev-negative/10 px-4 py-2">
          <Text class="min-w-0 flex-1 text-[11.5px] text-dev-error-label">
            Checkout preparation failed for {failedRepos().map((r) => r.repoName).join(", ")}.
          </Text>
          {props.onRetryCheckouts && (
            <Button
              accessibilityLabel="Retry checkouts"
              onPress={props.onRetryCheckouts}
              class="h-6 shrink-0 items-center justify-center rounded-md border border-dev-negative/35 bg-dev-negative/10 px-2.5 hover:bg-dev-negative/16"
            >
              <Text class="text-[11px] font-medium text-dev-negative">Retry Checkouts</Text>
            </Button>
          )}
        </View>
      )}

      {uncertainAttempts().map((att) => revealInboxTarget(att.attemptId === focusedUncertainId(), (
        <View
          accessibilityLabel="Uncertain attempt warning"
          class="shrink-0 gap-2 border-b border-dev-negative/35 bg-dev-negative/10 px-4 py-2.5"
        >
          <View class="flex-row items-center gap-2">
            <Icon name="alert" size={14} color={token("dev-negative")} />
            <Text class="flex-1 text-[12px] font-semibold text-dev-negative">
              Uncertain write attempt ({att.attemptId.slice(0, 10)}) — repo locks retained until resolved
            </Text>
          </View>
          <Text class="text-[11.5px] text-dev-negative">
            {att.errorMessage || "The previous run stopped unexpectedly or could not be confirmed dead. Confirm no external process is writing, then resolve to release repo locks."}
            {att.lockedRepos.length > 0 ? ` Locked: ${att.lockedRepos.join(", ")}.` : ""}
          </Text>
          <View class="flex-row flex-wrap items-center gap-2">
            <Button
              accessibilityLabel="Resolve uncertain as interrupted"
              disabled={props.actionBusy}
              onPress={() => props.onResolveUncertain(att.attemptId, "interrupted")}
              class="h-7 items-center justify-center rounded-md bg-warning px-3 hover:bg-warning/90 disabled:opacity-45"
            >
              <Text class="text-[11.5px] font-semibold text-warning-foreground">Mark Interrupted &amp; Release Locks</Text>
            </Button>
            <Button
              accessibilityLabel="Resolve uncertain as failed"
              disabled={props.actionBusy}
              onPress={() => props.onResolveUncertain(att.attemptId, "failed")}
              class="h-7 items-center justify-center rounded-md border border-dev-negative/35 bg-dev-negative/10 px-2.5 hover:bg-dev-negative/16 disabled:opacity-45"
            >
              <Text class="text-[11.5px] font-medium text-dev-negative">Mark Failed &amp; Release Locks</Text>
            </Button>
          </View>
        </View>
      )))}

      <Scroll
        ref={(node) => { timeline = node; }}
        accessibilityLabel="Conversation messages"
        class="min-h-0 flex-1"
        fadingEdgeLength={12}
        contentClass={showEmptyState() ? "grow items-center justify-center p-3" : undefined}
        onScroll={({ offset, contentSize, size }) => {
          viewportRevision.update(n => n + 1);
          scrollOffset = offset.y;
          const atBottom = contentSize.height - offset.y - size.height <= 32;
          followingLatest = atBottom;
          scrolledAway.set(!atBottom && contentSize.height > size.height + 64);
          reportTimelineHeaderVisibility();
        }}
      >
        {showEmptyState() && props.emptyState}
        <View
          class={showEmptyState() ? "hidden" : `${chatColumnClass()} gap-2 ${props.sidePane ? "pb-4 pt-1" : "pb-10 pt-3"}`}
          style={props.toolbarInset && !toolbarAboveNotices() ? { paddingTop: props.toolbarInset + 12 } : undefined}
          onLayout={({ bounds: { size: { height } } }) => {
            viewportRevision.update(n => n + 1);
            transcriptHeight = height;
            if (historyPosition && firstSeq() < historyPosition.firstSeq) {
              const y = scrollOffset + height - historyPosition.height;
              historyPosition = undefined;
              followingLatest = false;
              timeline?.scrollTo({ y: Math.max(0, y), animated: false });
            } else if (followingLatest) {
              timeline?.scrollToEnd({ animated: false });
            }
          }}
        >
          {props.timelineHeader && (
            <View onLayout={({ bounds }) => {
              timelineHeaderHeight = bounds.size.height;
              reportTimelineHeaderVisibility();
            }}>
              {props.timelineHeader}
            </View>
          )}
          {fallbackInboxFocus() && (
            <InboxTargetView target={props.inboxFocus!}>
              <View class="gap-1 p-3">
                <Text class="text-[12px] font-semibold text-dev-foreground">{inboxItem()!.title}</Text>
                {inboxItem()!.body && <Text class="text-[12px] text-dev-secondary">{inboxItem()!.body}</Text>}
              </View>
            </InboxTargetView>
          )}
          {firstSeq() > 1 && (
            <View class="items-center gap-1 py-2">
              <Button
                class="rounded-md border border-dev-outline px-3 py-1 hover:bg-dev-hover"
                disabled={!!historyRequest()}
                onPress={() => void loadEarlier()}
              >
                <Text class="text-[12px] text-dev-secondary">{historyRequest() ? "Loading earlier messages…" : "Load earlier messages"}</Text>
              </Button>
              {historyError() && <Text role="alert" class="text-[11px] text-dev-error-label">{historyError()}</Text>}
            </View>
          )}
          <Each of={transcript()} key={transcriptKey}>
            {(entry) => {
              const item = untracked(entry);
              if ("artifactId" in item) {
                const artifact = () => entry() as ArtifactPublicationDto;
                return <ArtifactPublicationCard artifact={artifact()} onOpen={() => props.onOpenArtifact(artifact())} />;
              }
              const timelineItem = () => entry() as TimelineItemDto;
              const attempt = () => attemptById().get(timelineItem().attemptId);
              const request = computed(() => {
                const id = parseMetadataObject(timelineItem().metadataJson).request_id;
                return requestById().get(typeof id === "string" ? id : attempt()?.requestId ?? "");
              });
              const focus = computed(() => item.itemId === focusedTimelineId() ? props.inboxFocus : undefined);
              return (
                <View ref={(node) => { turnRefs.set(item.itemId, node); }}>
                  <TimelineEntry
                    item={timelineItem()}
                    inboxFocus={focus()}
                    workspaceId={props.workspaceId}
                    compact={compactConversation()}
                    attempt={attempt()}
                    request={request()}
                    providerName={providerDisplayName(request()?.providerInstanceId || props.snapshot?.summary.providerInstanceId)}
                    instances={props.instances}
                    childConversations={props.childConversations ?? []}
                    reviewConversations={props.reviewConversations ?? []}
                    sessionRepos={props.sessionRepos ?? []}
                    onRetry={
                      !activeAttempt() &&
                      latestRetryableRequest() != null &&
                      latestRetryableRequest()?.requestId === request()?.requestId
                        ? props.onRetryRequest
                        : undefined
                    }
                    onOpenArtifactAnchor={props.onOpenArtifactAnchor}
                    onOpenFile={props.onOpenFile}
                    onOpenWiki={props.onOpenWiki}
                    onOpenArtifactRevision={props.onOpenArtifactRevision}
                    onOpenThread={props.onOpenThread}
                    onOpenCheckpointDiff={props.onOpenCheckpointDiff}
                    onAddressReviewInMain={props.onAddressReviewInMain}
                  />
                </View>
              );
            }}
          </Each>
          {transcript().length === 0 && !props.emptyState && (
            <Text class="py-5 text-[13px] text-dev-muted">
              {isGeneralChat()
                ? "Start a general chat with full host access (no workspace repository context; actions require approval)."

                  : isSessionReview()
                    ? "This independent review runs in a disposable snapshot with no implementation history."
                    : isSessionChild()
                      ? "Send a focused prompt to run this child thread asynchronously."
                      : "Send a message to start the session."}
            </Text>
          )}

          {showLiveResponse() && (
            <View class={`gap-2 ${compactConversation() ? "py-2" : "py-3"}`}>
              <View class="flex-row items-center gap-1.5">
                <StatusDot color={activeAttempt()?.status === "waiting_for_input" ? token("dev-caution") : runningColor()} />
                <Text class="shrink-0 text-[11.5px] font-medium text-dev-link">{activeProviderName()}</Text>
                {activeRunMeta() ? (
                  <>
                    <Text class="text-[11.5px] text-dev-caption">·</Text>
                    <Text class="shrink-0 font-mono text-[11px] text-dev-link">{activeRunMeta()}</Text>
                  </>
                ) : null}
                {activeRunStatus() ? (
                  <>
                    <Text class="text-[11.5px] text-dev-caption">·</Text>
                    <Text class="min-w-0 flex-1 line-clamp-1 text-[11.5px] text-dev-link">
                      {activeRunStatus()}
                    </Text>
                  </>
                ) : (
                  <View class="flex-1" />
                )}
                {activeAttempt() && !background() && (
                  <Button
                    accessibilityLabel="Cancel active run"
                    tooltip="Stop active run"
                    disabled={props.actionBusy || activeAttempt()?.status === "cancelling"}
                    onPress={() => {
                      const attempt = activeAttempt();
                      if (attempt) props.onCancelAttempt(attempt.attemptId);
                    }}
                    class="h-6 w-6 shrink-0 items-center justify-center rounded-md border border-dev-negative/35 bg-dev-negative/10 hover:bg-dev-negative/20 focus-visible:border-dev-error-label disabled:opacity-45"
                  >
                    <Icon name="stop" size={12} color={token("dev-negative")} />
                  </Button>
                )}
              </View>
              {effectiveLiveSteps().length > 0 && (
                <TurnActivityRail
                  steps={effectiveLiveSteps()}
                  workspaceId={props.workspaceId}
                  live={true}
                  nowMs={now()}
                  onOpenFile={props.onOpenFile}
                  onOpenWiki={props.onOpenWiki}
                  onOpenArtifact={props.onOpenArtifactRevision}
                />
              )}
            </View>
          )}

          {!activeAttempt() && latestRetryableRequest() && (
            <View class="flex-row items-center justify-between gap-2 rounded-xl border border-dev-negative/35 bg-dev-card px-3 py-2">
              <Text class="min-w-0 flex-1 text-[11.5px] text-dev-negative">
                Last work request ended with status "{latestRetryableRequest()!.status}".
              </Text>
              <Button
                accessibilityLabel="Retry last request"
                disabled={props.actionBusy}
                onPress={() => props.onRetryRequest(latestRetryableRequest()!.requestId)}
                class="h-7 shrink-0 flex-row items-center gap-1 rounded-md border border-dev-link/35 bg-dev-link/10 px-2.5 hover:bg-dev-link/16"
              >
                <Icon name="refresh" size={11} color={token("dev-link")} />
                <Text class="text-[11px] font-medium text-dev-link">Retry</Text>
              </Button>
            </View>
          )}

          {(props.snapshot?.pendingRequests ?? []).map((req) => revealInboxTarget(req.runtimeRequestId === focusedRequestId(), (
            <RuntimeRequestCard
              request={req}
              busy={props.actionBusy}
              clipRef={() => timeline}
              onAnswer={props.onAnswerRequest}
            />
          )))}
        </View>
      </Scroll>
      {!showEmptyState() && !props.sidePane && (
        <View class="pointer-events-none -mt-8 h-8 shrink-0"
          style={{ backgroundImage: `linear-gradient(to top, ${token("dev-conversation")}, transparent)` }} />
      )}

      {props.toolbarInset && !toolbarAboveNotices() && !showEmptyState() ? (
        <View
          class="pointer-events-none absolute left-0 right-0 top-0"
          style={{
            height: props.toolbarInset + 12,
            backgroundImage: `linear-gradient(to bottom, ${token("dev-conversation")} 50%, transparent 100%)`,
          }}
        />
      ) : null}

      <View class={`${chatColumnClass()} shrink-0 gap-2 pt-2 ${props.sidePane ? "pb-2.5" : "pb-4"}`}>
        {scrolledAway() && (showLiveResponse() || (props.snapshot?.pendingRequests?.length ?? 0) > 0) && (
          <View class="items-center">
            <Button
              accessibilityLabel={(props.snapshot?.pendingRequests?.length ?? 0) > 0 ? "Jump to pending approval" : "Jump to latest activity"}
              onPress={jumpToLatest}
              class={`h-7 flex-row items-center gap-1.5 rounded-full border px-3 shadow-lg ${
                (props.snapshot?.pendingRequests?.length ?? 0) > 0
                  ? "border-dev-caution/35 bg-dev-caution/10 hover:bg-dev-caution/16"
                  : "border-dev-link/35 bg-dev-panel hover:bg-dev-link/16"
              }`}
            >
              <Icon
                name="chevron"
                size={12}
                color={(props.snapshot?.pendingRequests?.length ?? 0) > 0 ? token("dev-caution") : token("dev-link")}
              />
              <Text
                class={`text-[11.5px] font-medium ${
                  (props.snapshot?.pendingRequests?.length ?? 0) > 0 ? "text-dev-caution" : "text-dev-link"
                }`}
              >
                {(props.snapshot?.pendingRequests?.length ?? 0) > 0 ? "Approval needed" : "Jump to live output"}
              </Text>
            </Button>
          </View>
        )}
        {props.actionError || attachError() ? (
          <Text role="alert" class="text-[11.5px] text-dev-error">{props.actionError || attachError()}</Text>
        ) : null}
        {queuedRequests().length > 0 && (
          <View
            testID="queued-messages-tray"
            accessibilityLabel={`Queued messages (${queuedRequests().length})`}
            class="gap-1.5 rounded-xl border border-dev-link/35 bg-dev-panel px-3 py-2"
          >
            <View class="flex-row items-center justify-between gap-2">
              <View class="flex-row items-center gap-1.5">
                <Icon name="clock" size={11.5} color={token("dev-link")} />
                <Text class="text-[11.5px] font-medium text-dev-link">
                  Queued ({queuedRequests().length})
                </Text>
              </View>
              <Text class="text-[11px] text-dev-link">Runs next when the current turn finishes</Text>
            </View>
            <View class="gap-1">
              {queuedRequests().map((req, idx) => {
                const anchors = parseMessageAnchors(req.anchorsJson);
                const metaParts = [
                  req.model?.trim(),
                  req.effort?.trim() ? formatEffortLabel(req.effort.trim()) : "",
                  anchors.length > 0 ? `${anchors.length} ${anchors.length === 1 ? "attachment" : "attachments"}` : "",
                ].filter(Boolean);
                return (
                  <View
                    testID={`queued-request-${req.requestId}`}
                    class="flex-row items-center gap-2 rounded-lg border border-dev-link/35 bg-dev-link/10 px-2.5 py-1.5"
                  >
                    <Text class="shrink-0 font-mono text-[10.5px] text-dev-link">{idx + 1}.</Text>
                    <View class="min-w-0 flex-1 gap-0.5">
                      <Text class="line-clamp-2 text-[12.5px] leading-[17px] text-dev-body">
                        {req.prompt}
                      </Text>
                      {metaParts.length > 0 && (
                        <Text class="font-mono text-[10.5px] text-dev-link">{metaParts.join(" · ")}</Text>
                      )}
                    </View>
                    {idx === 0 && activeAttempt() && activeAttempt()?.status !== "cancelling" && (
                      <Button
                        accessibilityLabel="Interrupt active run and send now"
                        tooltip="Stop current run and send this now"
                        disabled={props.actionBusy}
                        onPress={() => {
                          const attempt = activeAttempt();
                          if (attempt) props.onCancelAttempt(attempt.attemptId);
                        }}
                        class="h-6 shrink-0 items-center justify-center rounded-md border border-dev-link/35 bg-dev-link/10 px-2 hover:bg-dev-link/16 disabled:opacity-45"
                      >
                        <Text class="text-[10.5px] font-medium text-dev-link">Send now</Text>
                      </Button>
                    )}
                    {props.onCancelQueuedWork && (
                      <>
                        <Button
                          accessibilityLabel="Edit queued message"
                          tooltip="Move back to composer"
                          disabled={props.actionBusy}
                          onPress={() => editQueuedRequest(req)}
                          class="h-6 w-6 shrink-0 items-center justify-center rounded-md hover:bg-dev-link/16 disabled:opacity-45"
                        >
                          <Icon name="edit" size={11.5} color={token("dev-link")} />
                        </Button>
                        <Button
                          accessibilityLabel="Remove queued message"
                          tooltip="Remove from queue"
                          disabled={props.actionBusy}
                          onPress={() => props.onCancelQueuedWork?.(req.requestId)}
                          class="h-6 w-6 shrink-0 items-center justify-center rounded-md hover:bg-dev-negative/16 disabled:opacity-45"
                        >
                          <Icon name="close" size={11.5} color={token("dev-negative")} />
                        </Button>
                      </>
                    )}
                  </View>
                );
              })}
            </View>
          </View>
        )}
        {background() && (
          <View class="gap-1 rounded-lg border border-dev-link/35 bg-dev-link/10 px-3 py-2">
            <View class="flex-row flex-wrap items-center justify-between gap-2">
              <Text class="text-[12px] font-medium text-dev-link">Background work</Text>
              <Button
                accessibilityLabel={stopLabel()}
                disabled={props.actionBusy || !backgroundOwner() || backgroundOwner()?.status === "cancelling"}
                onPress={() => {
                  const owner = backgroundOwner();
                  if (owner) props.onStopBackgroundWork(owner.attemptId);
                }}
                class="rounded-md bg-dev-negative/10 px-2 py-1 hover:bg-dev-negative/20 disabled:opacity-45"
              >
                <Text class="text-[11.5px] text-dev-negative">{stopLabel()}</Text>
              </Button>
            </View>
            <Scroll class="max-h-[112px]" contentClass="gap-1">
              {(props.snapshot?.backgroundTasks ?? []).map((task) => (
                <View class="min-w-0 flex-row items-center gap-2">
                  <Text class="min-w-0 flex-1 line-clamp-1 text-[11.5px] text-dev-body">
                    {task.title || task.taskId}{task.detail ? ` · ${task.detail}` : ""}
                  </Text>
                  <Text class="font-mono text-[11px] text-dev-link">
                    {formatDurationCompact(now() - task.startedAtMs) || "0s"}
                  </Text>
                </View>
              ))}
            </Scroll>
          </View>
        )}
        {props.warmCompaction && canCompact() && !activeAttempt() && !background()
          && !queuedRequests().length && !props.snapshot?.pendingRequests.length && (
          <View class="flex-row flex-wrap items-center gap-2 px-2">
            <Text class="text-xs text-muted-foreground">
              {`${props.warmCompaction.milestone} · ~${formatCompactTokens(props.warmCompaction.tokens)} tokens in context`}
            </Text>
            <ActionButton size="xs" variant="ghost" accessibilityLabel="Compact while cache is warm" onPress={props.onCompact}>
              <Text class="text-xs text-dev-link">Compact while cache is warm</Text>
            </ActionButton>
          </View>
        )}
        {props.coldWake && (
          <View testID="cold-wake" class="gap-2 rounded-lg border border-border bg-muted px-3 py-2">
            <Text class="text-xs text-muted-foreground">
              {`Cache likely expired · ~${Math.round(props.coldWake.tokens / 1000)}k tokens in context. ${props.coldWake.automatic
                ? "Sending will start fresh with a handoff." : "Resuming may re-bill the full context."}`}
            </Text>
            <View class="flex-row flex-wrap gap-2">
              <ActionButton size="xs" variant="primary" accessibilityLabel="Continue Fresh with Handoff" onPress={props.onRollover}>
                <Text class="text-xs text-primary-foreground">Continue Fresh with Handoff</Text>
              </ActionButton>
              <ActionButton size="xs" variant="ghost" accessibilityLabel="Resume Full Context" onPress={props.onResumeFullContext}>
                <Text class="text-xs text-foreground">Resume Full Context</Text>
              </ActionButton>
            </View>
          </View>
        )}
        {!showEmptyState() && props.composerActions}
        {autocompleteItems().length > 0 && (
          <View
            accessibilityLabel="Composer autocomplete"
            class={`${workspaceSurfaceClass} gap-0.5 rounded-xl p-1.5 shadow-xl`}
          >
            {autocompleteItems().map((item) => (
              <Button
                accessibilityLabel={`Autocomplete ${item.label}`}
                onPress={item.onSelect}
                class="flex-row items-center justify-between gap-3 rounded-lg px-2.5 py-1.5 hover:bg-dev-hover"
              >
                <Text class="min-w-0 shrink line-clamp-1 font-mono text-[11.5px] text-dev-foreground">{item.label}</Text>
                <Text class="shrink-0 text-[10.5px] text-dev-muted">{item.detail}</Text>
              </Button>
            ))}
          </View>
        )}
        <View
          testID="conversation-composer"
          class={`gap-0.5 px-3.5 pb-2 pt-2.5 ${props.sidePane
            ? "rounded-[14px] corner-squircle border border-dev-divider bg-dev-row"
            : composerGlassClass}`}
          style={props.sidePane ? { borderCurve: "continuous" } : composerGlassStyle()}
        >
          {props.draftAnchors.length > 0 && (
            <ArtifactAttachmentChips
              anchors={props.draftAnchors}
              onOpen={props.onOpenArtifactAnchor}
              onRemove={props.onRemoveArtifactAnchor}
            />
          )}
          <Input
            ref={(node) => { input = node; }}
            autoFocus={Boolean(props.composerFocusRequest)}
            class="min-h-8 max-h-[200px] text-[14px] leading-[20px] text-dev-foreground placeholder:text-dev-placeholder"
            accessibilityLabel="Message"
            placeholder={composerPlaceholder()}
            value={props.draft}
            onFocus={() => composerFocused.set(true)}
            onBlur={() => composerFocused.set(false)}
            onChange={(event) => props.onDraft(event.value)}
            onPaste={({ files }) => { void pasteFiles(files); }}
            onSubmit={(event) => submit(event.text)}
            multiline
            submitBehavior="submit"
          />
          <View class="flex-row flex-wrap items-center gap-x-2 gap-y-1.5">
            <View class="min-w-0 max-w-full flex-row items-center gap-1">
              <Popover
                open={insertMenuOpen()}
                onOpenChange={({ open: next }) => insertMenuOpen.set(next)}
                placement="top"
                align="start"
                offset={8}
                popupClass={`${glassPopupClass} p-1.5`}
                popupStyle={{ ...glassStyle(), width: Math.min(248, windowSize().width - 24) }}
                popupMacos={popoverMacosProps}
                {...popupMotionProps("top")}
                trigger={
                  <Button
                    accessibilityLabel="Add context or attachment"
                    selected={insertMenuOpen()}
                    class="h-6 w-6 shrink-0 items-center justify-center rounded-lg border border-transparent hover:bg-dev-row-hover selected:border-dev-outline selected:bg-dev-selected focus-visible:border-dev-focus"
                  >
                    <Icon name="plus" size={14} color={insertMenuOpen() ? token("dev-foreground") : token("dev-muted")} />
                  </Button>
                }
              >
                <View class="gap-0.5">
                  {!isGeneralChat() && (
                    <Button
                      accessibilityLabel="Workspace File"
                      onPress={() => {
                        insertMenuOpen.set(false);
                        insertComposerToken("@");
                      }}
                      class="h-9 flex-row items-center gap-2.5 rounded-lg px-2.5 hover:bg-dev-hover focus-visible:bg-dev-hover"
                    >
                      <Icon name="fileCode" size={14} color={token("dev-muted")} />
                      <Text class="flex-1 text-[12.5px] text-dev-body">Workspace File</Text>
                      <Text class="font-mono text-[11px] text-dev-caption">@</Text>
                      <Icon name="right" size={11} color={token("dev-caption")} />
                    </Button>
                  )}
                  {props.onAddDraftAnchor && (
                    <Button
                      accessibilityLabel="Upload files or images"
                      onPress={() => {
                        insertMenuOpen.set(false);
                        void attachFiles();
                      }}
                      class="h-9 flex-row items-center gap-2.5 rounded-lg px-2.5 hover:bg-dev-hover focus-visible:bg-dev-hover"
                    >
                      <Icon name="clip" size={14} color={token("dev-muted")} />
                      <Text class="flex-1 text-[12.5px] text-dev-body">Upload files or images</Text>
                    </Button>
                  )}
                  <Button
                    accessibilityLabel="Wiki Page"
                    onPress={() => {
                      insertMenuOpen.set(false);
                      insertComposerToken("[[");
                    }}
                    class="h-9 flex-row items-center gap-2.5 rounded-lg px-2.5 hover:bg-dev-hover focus-visible:bg-dev-hover"
                  >
                    <Icon name="book" size={14} color={token("dev-muted")} />
                    <Text class="flex-1 text-[12.5px] text-dev-body">Wiki Page</Text>
                    <Text class="font-mono text-[11px] text-dev-caption">[[</Text>
                    <Icon name="right" size={11} color={token("dev-caption")} />
                  </Button>
                  {!isGeneralChat() && (
                    <Button
                      accessibilityLabel="Artifact"
                      onPress={() => {
                        insertMenuOpen.set(false);
                        insertComposerToken("$");
                      }}
                      class="h-9 flex-row items-center gap-2.5 rounded-lg px-2.5 hover:bg-dev-hover focus-visible:bg-dev-hover"
                    >
                      <Icon name="layers" size={14} color={token("dev-muted")} />
                      <Text class="flex-1 text-[12.5px] text-dev-body">Artifact</Text>
                      <Text class="font-mono text-[11px] text-dev-caption">$</Text>
                      <Icon name="right" size={11} color={token("dev-caption")} />
                    </Button>
                  )}
                </View>
              </Popover>

              {props.onExecutionOptionsChange && (
                <Popover
                  open={approvalMenuOpen()}
                  onOpenChange={({ open: next }) => approvalMenuOpen.set(next)}
                  placement="top"
                  align="start"
                  offset={8}
                  popupClass={`overflow-hidden rounded-xl corner-squircle border border-dev-outline bg-dev-panel shadow-2xl ${popupTransitionClass}`}
                  popupStyle={{ width: Math.min(304, windowSize().width - 24) }}
                  {...popupMotionProps("top")}
                  trigger={
                    <Button
                      accessibilityLabel="Turn approval policy"
                      tooltip={props.toolPane ? (
                        <Tooltip><Text class="text-xs text-foreground">{currentApprovalOption().label}</Text></Tooltip>
                      ) : undefined}
                      selected={approvalMenuOpen()}
                      class="h-6 shrink-0 flex-row items-center gap-1.5 rounded-lg bg-transparent px-2 hover:bg-dev-hover active:bg-dev-selected selected:bg-dev-selected focus-visible:outline-2 focus-visible:outline-ring"
                    >
                      <Icon name={currentApprovalOption().icon} size={14} color={currentApprovalOption().iconColor} />
                      {!props.toolPane && (
                        <>
                          <Text class="text-[12px] font-medium text-dev-foreground">
                            {currentApprovalOption().label}
                          </Text>
                          <Icon name={approvalMenuOpen() ? "chevronUp" : "chevron"} size={11} color={token("dev-caption")} />
                        </>
                      )}
                    </Button>
                  }
                >
                  <View>
                    <View class="flex-row items-center justify-between gap-2 border-b border-dev-divider px-3.5 py-2.5">
                      <Text class="text-[12px] font-medium text-dev-body">Approval Mode</Text>
                      <Text class="font-mono text-[11px] text-dev-subtle">{approvalScopeLabel()}</Text>
                    </View>
                    <View class="gap-1 p-1.5">
                      {activeApprovalOptions().map((opt) => {
                        const selected = opt.value === resolvedExecutionOptions().approvalPolicy;
                        return (
                          <Button
                            accessibilityLabel={opt.label}
                            selected={selected}
                            onPress={() => {
                              approvalMenuOpen.set(false);
                              props.onExecutionOptionsChange?.({
                                ...resolvedExecutionOptions(),
                                approvalPolicy: opt.value,
                              });
                            }}
                            class="flex-row items-start gap-2.5 rounded-lg border border-transparent px-2.5 py-2 hover:bg-dev-hover selected:border-dev-outline selected:bg-dev-selected focus-visible:border-dev-focus"
                          >
                            <View class="pt-0.5">
                              <Icon name={opt.icon} size={14} color={opt.iconColor} />
                            </View>
                            <View class="min-w-0 flex-1 gap-0.5">
                              <Text class={`text-[12.5px] font-medium ${selected ? "text-dev-foreground" : "text-dev-body"}`}>
                                {opt.label}
                              </Text>
                              <Text class="text-[11px] leading-[15px] text-dev-caption">
                                {opt.description}
                              </Text>
                            </View>
                            {selected && (
                              <View class="pt-0.5">
                                <Icon name="check" size={12} color={token("dev-positive")} />
                              </View>
                            )}
                          </Button>
                        );
                      })}
                    </View>
                    {!isNetworkLockedOn() && (
                      <View class="flex-row items-center justify-between gap-2 border-t border-dev-divider px-3.5 py-2">
                        <Text class="text-[11.5px] text-dev-muted">Network access</Text>
                        <Button
                          accessibilityLabel="Toggle turn network access"
                          selected={resolvedExecutionOptions().networkAccess}
                          onPress={() =>
                            props.onExecutionOptionsChange?.({
                              ...resolvedExecutionOptions(),
                              networkAccess: !resolvedExecutionOptions().networkAccess,
                            })}
                          class={`h-6 flex-row items-center gap-1.5 rounded-md border px-2 ${
                            resolvedExecutionOptions().networkAccess
                              ? "border-dev-positive/35 bg-dev-positive/10 hover:bg-dev-positive/16"
                              : "border-dev-caution/35 bg-dev-caution/10 hover:bg-dev-caution/16"
                          }`}
                        >
                          <StatusDot color={resolvedExecutionOptions().networkAccess ? token("dev-positive") : token("dev-caution")} />
                          <Text
                            class={`font-mono text-[10.5px] font-medium ${
                              resolvedExecutionOptions().networkAccess ? "text-dev-positive" : "text-dev-caution"
                            }`}
                          >
                            {resolvedExecutionOptions().networkAccess ? "On" : "Off"}
                          </Text>
                        </Button>
                      </View>
                    )}
                  </View>
                </Popover>
              )}
            </View>

            <View class="ml-auto min-w-0 max-w-full flex-row items-center gap-1.5">
              {isSwitchingProvider() && (
                <View class="shrink-0 rounded-md border border-dev-caution/35 bg-dev-caution/10 px-1.5 py-0.5">
                  <Text class="text-[10.5px] text-dev-caution">Handoff</Text>
                </View>
              )}
              <ComposerStatus
                ringOnly={!!props.toolPane || isPrReview()}
                context={composerContext()}
                onCompact={canCompact() ? props.onCompact : undefined}
              />
              {!!composerContext()?.capacityTokens && <View class="h-3.5 w-px shrink-0 bg-dev-divider" />}
              <WorkspaceModelPicker
                openState={modelPickerOpen}
                instances={props.instances}
                compact={props.sidePane}
                variant="composer"
                align="end"
                value={props.selection}
                onChange={props.onSelectionChange}
              />
              <Button
                accessibilityLabel="Send message"
                tooltip={activeAttempt() ? "Queue follow-up message" : "Send message"}
                disabled={sendDisabled()}
                class="h-6 w-6 shrink-0 items-center justify-center rounded-full border border-transparent bg-dev-foreground hover:bg-dev-action-hover focus-visible:border-dev-focus disabled:border-dev-outline disabled:bg-dev-selected"
                onPress={() => submit(props.draft)}
              >
                <Icon name={activeAttempt() ? "clock" : "send"} size={13} color={sendDisabled() ? token("dev-caption") : token("dev-on-primary")} />
              </Button>
            </View>
          </View>
        </View>
      </View>
    </View>
  );
}
