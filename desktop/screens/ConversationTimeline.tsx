import { mentionParts, remainingAttachments } from "./conversation/mentions";
import { Clipboard, View, cleanup, computed, effect, signal, token, untracked, windowSize, type ViewRef } from "nsh";
import { Text, Input } from "./fontScale";
import { Button, Popover } from "../ui";
import type { JSX } from "nsh/jsx-runtime";
import type {
  ArtifactPublicationDto,
  AttemptDto,
  ConversationSummaryDto,
  InboxItemDto,
  ProviderInstanceDto,
  RuntimeRequestDto,
  SessionRepoDto,
  TimelineItemDto,
  WorkRequestDto,
} from "devcroft/native";
import { UserMediaStrip } from "./UserMediaStrip";
import { ArtifactAttachmentChips } from "./ArtifactAttachmentChips";
import { artifactFormat } from "./ArtifactView";
import { parseMessageAnchors, type MessageAnchor } from "./artifactAnchors";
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
import { parseTurnSteps } from "./conversationStream";
import { TurnActivityRail } from "./TurnActivityRail";
import {
  buildReviewRepoPills,
  parseCoordinationCard,
  parseMetadataObject,
  providerBadgeLabel,
  reviewPillText,
  threadStatusMeta,
  type CoordinationCardData,
  type ReviewRepoPill,
} from "./threadUiHelpers";
import { formatEffortLabel } from "./workspaceModels";
import { Icon, StatusDot } from "./workspaceUI";

const threadCardClass = "gap-1.5 rounded-(--radius-row) corner-squircle border border-dev-event-outline bg-dev-event px-3 py-2.5";
const threadCardActionBase = "h-5 shrink-0 items-center justify-center rounded-md border px-2 focus-visible:border-dev-focus";
const threadCardActionClass = `${threadCardActionBase} border-dev-outline bg-dev-card hover:bg-dev-hover`;
export const transcriptKey = (item: TimelineItemDto | ArtifactPublicationDto) =>
  "artifactId" in item ? `artifact:${item.artifactId}/${item.rev}` : item.itemId;

export type InboxFocus = { item: InboxItemDto };

function inboxTargetRef(target: () => InboxFocus | undefined) {
  let node: ViewRef | undefined;
  let frame = 0;
  effect(() => {
    cancelAnimationFrame(frame);
    if (!target()) return;
    frame = requestAnimationFrame(() => {
      node?.reveal({ vertical: "nearest", animated: false });
      node?.focus();
    });
  });
  cleanup(() => cancelAnimationFrame(frame));
  return (view: ViewRef) => { node = view; };
}

export function InboxTargetView(props: { target: InboxFocus; children: JSX.Element }) {
  return (
    <View ref={inboxTargetRef(() => props.target)} focusable testID="inbox-conversation-target"
      accessibilityLabel={props.target.item.title}
      class="rounded-lg border border-dev-link/35">
      {props.children}
    </View>
  );
}

export type AddressReviewRequest = {
  target: "main" | "child";
  reviewConversationId: string;
  reviewAttemptId?: string;
  reviewTitle: string;
  pills: readonly ReviewRepoPill[];
  fullFindings?: string;
  fallbackSummary?: string;
};

export function AddressReviewActions(props: {
  cardTitle?: string;
  onAddress: (target: AddressReviewRequest["target"]) => void;
}) {
  const suffix = () => props.cardTitle ? `: ${props.cardTitle}` : "";
  return (
    <>
      <Button embedded
        accessibilityLabel={`Address findings in Main${suffix()}`}
        onPress={() => props.onAddress("main")}
        class={`${threadCardActionBase} border-dev-violet/35 bg-dev-violet/10 hover:bg-dev-violet/16`}
      >
        <Text class="text-xs font-medium text-dev-violet">Address in Main</Text>
      </Button>
      <Button embedded
        accessibilityLabel={`Address findings in Child${suffix()}`}
        onPress={() => props.onAddress("child")}
        class={threadCardActionClass}
      >
        <Text class="text-xs font-medium text-dev-foreground">Address in Child</Text>
      </Button>
    </>
  );
}

export function RuntimeRequestCard(props: {
  request: RuntimeRequestDto;
  busy: boolean;
  clipRef?: () => ViewRef | undefined;
  onAnswer: (requestId: string, decision: string, answerJson: string) => void;
}) {
  const answerText = signal("");
  const isQuestion = () => props.request.kind === "question";

  return (
    <View
      accessibilityLabel={`Pending ${props.request.kind}: ${props.request.title}`}
      class="gap-2.5 rounded-xl border border-dev-caution/35 bg-dev-caution/10 p-3.5"
    >
      <View class="flex-row items-center gap-2">
        <Icon name="alert" size={14} color={token("dev-caution")} />
        <Text class="flex-1 text-xs font-semibold text-dev-caution">
          {isQuestion() ? "Question from Agent" : "Permission Request"}
        </Text>
        <Text class="font-mono text-(length:--text-meta) text-dev-caution">{props.request.runtimeRequestId.slice(0, 10)}</Text>
      </View>
      <Text class="text-(length:--text-ui) font-semibold text-dev-foreground">{props.request.title}</Text>
      {props.request.detail ? (
        <Text class="text-xs leading-[18px] text-dev-body">{props.request.detail}</Text>
      ) : null}

      {isQuestion() ? (
        <View class="gap-2">
          {props.request.options.length > 0 && (
            <View class="flex-row flex-wrap gap-1.5">
              {props.request.options.map((opt) => (
                <Button embedded
                  accessibilityLabel={`Answer: ${opt}`}
                  disabled={props.busy}
                  onPress={() => props.onAnswer(props.request.runtimeRequestId, "answer", JSON.stringify(opt))}
                  class="h-7 items-center justify-center rounded-md border border-dev-caution/35 bg-dev-caution/10 px-2.5 hover:bg-dev-caution/16 disabled:opacity-45"
                >
                  <Text class="text-xs font-medium text-dev-caution">{opt}</Text>
                </Button>
              ))}
            </View>
          )}
          <View class="flex-row items-center gap-2">
            <Input
              accessibilityLabel="Question answer"
              value={answerText()}
              onChange={({ value }) => answerText.set(value)}
              placeholder="Type your response..."
              submitBehavior="submit"
              onSubmit={({ text }) => {
                if (text.trim()) {
                  props.onAnswer(props.request.runtimeRequestId, "answer", JSON.stringify(text.trim()));
                }
              }}
              class="h-8 min-w-0 flex-1 rounded-lg border border-dev-caution/35 bg-dev-panel px-2.5 text-xs text-dev-foreground placeholder:text-dev-placeholder"
            />
            <Button embedded
              accessibilityLabel="Submit answer"
              disabled={props.busy || !answerText().trim()}
              onPress={() => props.onAnswer(props.request.runtimeRequestId, "answer", JSON.stringify(answerText().trim()))}
              class="h-8 items-center justify-center rounded-lg bg-warning px-3 hover:bg-warning/90 disabled:opacity-45"
            >
              <Text class="text-xs font-semibold text-warning-foreground">Answer</Text>
            </Button>
          </View>
        </View>
      ) : (
        <View class="flex-row flex-wrap items-center gap-2">
          <Button embedded
            accessibilityLabel="Allow request"
            disabled={props.busy}
            onPress={() => props.onAnswer(props.request.runtimeRequestId, "allow", "{}")}
            class="h-7 items-center justify-center rounded-md bg-warning px-3 hover:bg-warning/90 disabled:opacity-45"
          >
            <Text class="text-xs font-semibold text-warning-foreground">Allow</Text>
          </Button>
          <Button embedded
            accessibilityLabel="Allow for session"
            disabled={props.busy}
            onPress={() => props.onAnswer(props.request.runtimeRequestId, "allow_session", "{}")}
            class="h-7 items-center justify-center rounded-md border border-dev-caution/35 bg-dev-caution/10 px-2.5 hover:bg-dev-caution/16 disabled:opacity-45"
          >
            <Text class="text-xs font-medium text-dev-caution">Allow Session</Text>
          </Button>
          <Button embedded
            accessibilityLabel="Deny request"
            disabled={props.busy}
            onPress={() => props.onAnswer(props.request.runtimeRequestId, "deny", "{}")}
            class="h-7 items-center justify-center rounded-md border border-dev-negative/35 bg-dev-negative/10 px-2.5 hover:bg-dev-negative/16 disabled:opacity-45"
          >
            <Text class="text-xs font-medium text-dev-error-label">Deny</Text>
          </Button>
        </View>
      )}
    </View>
  );
}

export function ArtifactPublicationCard(props: { artifact: ArtifactPublicationDto; onOpen: () => void }) {
  return (
    <Button embedded
      accessibilityLabel={`Open artifact: ${props.artifact.title}, revision ${props.artifact.rev}`}
      class={`my-1.5 ${threadCardClass} hover:bg-dev-hover focus-visible:border-dev-focus`}
      onPress={props.onOpen}
    >
      <View class="w-full flex-row items-center gap-2">
        <View class="h-5 w-5 shrink-0 items-center justify-center rounded-md bg-dev-violet/10">
          <Icon name="layers" size={13} color={token("dev-violet")} />
        </View>
        <View class="min-w-0 flex-1 gap-0.5">
          <Text class="line-clamp-1 text-(length:--text-ui) font-semibold text-dev-foreground">{props.artifact.title}</Text>
          <Text class="font-mono text-(length:--text-meta) text-dev-muted">{artifactFormat(props.artifact.mimeType)} · Revision {props.artifact.rev}</Text>
        </View>
        <Text class="shrink-0 rounded-md border border-dev-outline bg-dev-card px-2 py-0.5 text-xs font-medium text-dev-foreground">Open artifact</Text>
      </View>
      {!!props.artifact.summary && <Text class="self-start pl-7 text-xs leading-[19px] text-dev-secondary">{props.artifact.summary}</Text>}
    </Button>
  );
}

function CoordinationCard(props: {
  item: TimelineItemDto;
  card: CoordinationCardData;
  instances: readonly ProviderInstanceDto[];
  childConversations: readonly ConversationSummaryDto[];
  reviewConversations: readonly ConversationSummaryDto[];
  sessionRepos: readonly SessionRepoDto[];
  onOpenThread?: (conversationId: string) => void;
  onOpenCheckpointDiff?: (attemptId: string, repoName?: string) => void;
  onAddressReview?: (req: AddressReviewRequest) => void;
}) {
  return () => {
    const card = props.card;
    const timestamp = formatRelativeTime(props.item.createdAtMs);

    if (card.type === "delegation_created") {
      const liveChild = computed(() => props.childConversations.find((c) => c.conversationId === card.childConversationId));
      const status = () => threadStatusMeta(liveChild());
      const provider = computed(() => providerBadgeLabel(card.providerInstanceId || liveChild()?.providerInstanceId, props.instances));
      const metaLine = () => {
        const parts: string[] = [];
        if (provider()) parts.push(provider()!.name);
        if (card.model) parts.push(card.model);
        if (card.targetRepos.length > 0) parts.push(card.targetRepos.join(", "));
        return parts.join(" · ");
      };
      return (
        <View accessibilityLabel={`Delegated child card: ${card.childTitle}`} class="my-2 gap-1.5">
          <View class="flex-row items-center gap-1.5">
            <StatusDot color={token("dev-link")} />
            <Text class="text-xs text-dev-metadata">
              {timestamp ? `${timestamp} · ` : ""}Child delegated
            </Text>
          </View>
          <View class={threadCardClass}>
            <View class="flex-row items-center gap-2">
              <View class="h-5 w-5 shrink-0 items-center justify-center rounded-md bg-dev-card">
                <Icon name="chip" size={14} color={token("dev-link")} />
              </View>
              <Text class="min-w-0 flex-1 line-clamp-1 text-(length:--text-ui) font-semibold text-dev-foreground">
                {card.childTitle}
              </Text>
              <Text class="shrink-0 text-(length:--text-meta) text-dev-caption">{status().label}</Text>
              {card.childConversationId && props.onOpenThread && (
                <Button embedded
                  accessibilityLabel={`Open thread: ${card.childTitle}`}
                  onPress={() => props.onOpenThread?.(card.childConversationId)}
                  class={threadCardActionClass}
                >
                  <Text class="text-xs font-medium text-dev-foreground">Open thread</Text>
                </Button>
              )}
            </View>
            {metaLine() ? (
              <Text class="pl-7 font-mono text-(length:--text-meta) text-dev-muted">{metaLine()}</Text>
            ) : null}
            {card.content ? (
              <Text class="pl-7 text-xs leading-[19px] text-dev-secondary">{card.content}</Text>
            ) : null}
          </View>
        </View>
      );
    }

    if (card.type === "child_completed") {
      const hasStats = card.totalAdded > 0 || card.totalDeleted > 0;
      const liveChild = computed(() => props.childConversations.find((c) => c.conversationId === card.childConversationId));
      const provider = computed(() => providerBadgeLabel(liveChild()?.providerInstanceId, props.instances));
      const metaLine = () => {
        const parts: string[] = [];
        if (provider()) parts.push(provider()!.name);
        if (card.checkpointRepos.length > 0) parts.push(card.checkpointRepos.join(", "));
        return parts.join(" · ");
      };
      return (
        <View accessibilityLabel={`Child completion card: ${card.childTitle}`} class="my-2 gap-1.5">
          <View class="flex-row items-center gap-1.5">
            <StatusDot color={token("dev-positive")} />
            <Text class="text-xs text-dev-metadata">
              {timestamp ? `${timestamp} · ` : ""}Child completed
            </Text>
          </View>
          <View class={threadCardClass}>
            <View class="flex-row items-center gap-2">
              <View class="h-5 w-5 shrink-0 items-center justify-center rounded-md bg-dev-panel">
                <Icon name="check" size={13} color={token("dev-positive")} />
              </View>
              <Text class="min-w-0 shrink line-clamp-1 text-(length:--text-ui) font-semibold text-dev-foreground">
                {card.childTitle}
              </Text>
              {card.childAttemptId && props.onOpenCheckpointDiff ? (
                <Button embedded
                  accessibilityLabel={`View checkpoint diff: ${card.childTitle}`}
                  onPress={() => props.onOpenCheckpointDiff?.(card.childAttemptId, card.checkpointRepos[0])}
                  class="h-5 shrink-0 flex-row items-center gap-1 rounded px-1.5 hover:bg-dev-hover"
                >
                  {hasStats ? (
                    <>
                      <Text class="font-mono text-(length:--text-meta) font-medium tabular-nums text-dev-positive">+{card.totalAdded}</Text>
                      <Text class="font-mono text-(length:--text-meta) font-medium tabular-nums text-dev-negative">-{card.totalDeleted}</Text>
                    </>
                  ) : (
                    <Text class="font-mono text-(length:--text-meta) text-dev-positive">diff</Text>
                  )}
                </Button>
              ) : hasStats ? (
                <View class="shrink-0 flex-row items-center gap-1">
                  <Text class="font-mono text-(length:--text-meta) font-medium tabular-nums text-dev-positive">+{card.totalAdded}</Text>
                  <Text class="font-mono text-(length:--text-meta) font-medium tabular-nums text-dev-negative">-{card.totalDeleted}</Text>
                </View>
              ) : null}
              <View class="flex-1" />
              {card.childConversationId && props.onOpenThread && (
                <Button embedded
                  accessibilityLabel={`Open thread: ${card.childTitle}`}
                  onPress={() => props.onOpenThread?.(card.childConversationId)}
                  class={threadCardActionClass}
                >
                  <Text class="text-xs font-medium text-dev-foreground">Open thread</Text>
                </Button>
              )}
            </View>
            {metaLine() ? (
              <Text class="pl-7 font-mono text-(length:--text-meta) text-dev-muted">{metaLine()}</Text>
            ) : null}
            {card.summary ? (
              <Text class="pl-7 text-xs leading-[19px] text-dev-secondary">{card.summary}</Text>
            ) : null}
          </View>
        </View>
      );
    }

    if (card.type === "child_blocker" || card.type === "child_approval_needed") {
      const isBlocker = card.type === "child_blocker";
      return (
        <View
          accessibilityLabel={`${isBlocker ? "Child blocker" : "Child approval"} card: ${card.childTitle}`}
          class="my-1.5 gap-2 rounded-xl border border-dev-caution/35 bg-dev-caution/10 p-3"
        >
          <View class="flex-row items-center gap-2">
            <View class="h-5 w-5 shrink-0 items-center justify-center rounded-md bg-dev-caution/10">
              <Icon name="alert" size={12} color={token("dev-caution")} />
            </View>
            <Text class="min-w-0 flex-1 line-clamp-1 text-(length:--text-ui) font-semibold text-dev-caution">
              {isBlocker ? `Blocker · ${card.childTitle}` : `Approval Needed · ${card.childTitle}`}
            </Text>
            {card.childConversationId && props.onOpenThread && (
              <Button embedded
                accessibilityLabel={`Jump to child thread: ${card.childTitle}`}
                onPress={() => props.onOpenThread?.(card.childConversationId)}
                class="h-6 shrink-0 items-center justify-center rounded-md bg-warning px-2.5 hover:bg-warning/90"
              >
                <Text class="text-(length:--text-meta) font-semibold text-warning-foreground">Jump to child thread</Text>
              </Button>
            )}
          </View>
          <Text class="pl-7 text-xs leading-[18px] text-dev-caution">
            {isBlocker ? card.reason : `${card.title}${card.detail ? ` — ${card.detail}` : ""}`}
          </Text>
          {isBlocker && card.suggestedOptions.length > 0 && (
            <View class="flex-row flex-wrap gap-1.5 pl-7">
              {card.suggestedOptions.map((opt) => (
                <Text class="rounded border border-dev-caution/35 bg-dev-caution/10 px-2 py-0.5 text-(length:--text-meta) text-dev-caution">
                  {opt}
                </Text>
              ))}
            </View>
          )}
        </View>
      );
    }

    if (card.type === "child_failed" || card.type === "child_uncertain" || card.type === "child_cancelled") {
      const isRed = card.type === "child_failed" || card.type === "child_uncertain";
      return (
        <View
          accessibilityLabel={`Child status card: ${card.childTitle}`}
          class={`my-1.5 gap-1.5 rounded-xl border p-3 ${
            isRed ? "border-dev-negative/35 bg-dev-negative/10" : "border-dev-outline bg-dev-panel"
          }`}
        >
          <View class="flex-row items-center gap-2">
            <Icon name={isRed ? "alert" : "stop"} size={12} color={isRed ? token("dev-negative") : token("dev-muted")} />
            <Text class={`min-w-0 flex-1 line-clamp-1 text-xs font-semibold ${isRed ? "text-dev-negative" : "text-dev-body"}`}>
              {card.childTitle} · {card.type === "child_uncertain" ? "Uncertain" : card.type === "child_failed" ? "Failed" : "Cancelled"}
            </Text>
            {card.childConversationId && props.onOpenThread && (
              <Button embedded
                accessibilityLabel={`Open thread: ${card.childTitle}`}
                onPress={() => props.onOpenThread?.(card.childConversationId)}
                class="h-6 shrink-0 items-center justify-center rounded-md border border-dev-outline bg-dev-card px-2 hover:bg-dev-hover"
              >
                <Text class="text-(length:--text-meta) font-medium text-dev-body">Open thread</Text>
              </Button>
            )}
          </View>
          {card.message ? (
            <Text class={`pl-5 text-xs leading-[17px] ${isRed ? "text-dev-negative" : "text-dev-muted"}`}>
              {card.message}
            </Text>
          ) : null}
        </View>
      );
    }

    if (card.type === "review_started" || card.type === "review_completed" || card.type === "review_failed") {
      const pills = computed(() => buildReviewRepoPills(
        card.pinnedRefsRaw ?? props.reviewConversations.find((r) => r.conversationId === card.reviewConversationId)?.pinnedRefsJson,
        props.sessionRepos,
        true,
      ));
      const isFailed = card.type === "review_failed";
      const isCompleted = card.type === "review_completed";
      return (
        <View accessibilityLabel={`Review card: ${card.title}`} class="my-2 gap-1.5">
          <View class="flex-row items-center gap-1.5">
            <StatusDot color={isFailed ? token("dev-negative") : token("dev-violet")} />
            <Text class="text-xs text-dev-metadata">
              {timestamp ? `${timestamp} · ` : ""}
              {card.type === "review_started" ? "Independent review started" : isCompleted ? "Independent review completed" : "Independent review failed"}
            </Text>
          </View>
          <View
            class={
              isFailed
                ? "gap-1.5 rounded-(--radius-row) border border-dev-negative/35 bg-dev-card px-3 py-2.5"
                : threadCardClass
            }
          >
            <View class="flex-row items-center gap-2">
              <Icon name="shield" size={12} color={isFailed ? token("dev-negative") : token("dev-violet")} />
              <Text class={`min-w-0 shrink line-clamp-1 text-(length:--text-ui) font-semibold ${isFailed ? "text-dev-negative" : "text-dev-foreground"}`}>
                {card.title}
              </Text>
            </View>
            {pills().length > 0 && (
              <Text class="pl-5 font-mono text-(length:--text-meta) text-dev-link">
                {pills().map(reviewPillText).join(" · ")}
              </Text>
            )}
            {(isFailed ? card.errorMessage : card.summary) ? (
              <Text class={`pl-5 text-xs leading-[19px] ${isFailed ? "text-dev-negative" : "text-dev-secondary"}`}>
                {isFailed ? card.errorMessage : card.summary}
              </Text>
            ) : null}
            <View class="flex-row flex-wrap items-center gap-2 pl-5">
              {isCompleted && props.onAddressReview && (
                <AddressReviewActions
                  cardTitle={card.title}
                  onAddress={(target) =>
                    props.onAddressReview?.({
                      target,
                      reviewConversationId: card.reviewConversationId,
                      reviewAttemptId: card.reviewAttemptId || undefined,
                      reviewTitle: card.title,
                      pills: pills(),
                      fallbackSummary: card.summary,
                    })
                  }
                />
              )}
              {card.reviewConversationId && props.onOpenThread && (
                <Button embedded
                  accessibilityLabel={`Open review: ${card.title}`}
                  onPress={() => props.onOpenThread?.(card.reviewConversationId)}
                  class={threadCardActionClass}
                >
                  <Text class="text-xs font-medium text-dev-foreground">Open thread</Text>
                </Button>
              )}
            </View>
          </View>
        </View>
      );
    }

    if (card.type === "wake_limit_reached") {
      return (
        <View
          accessibilityLabel="Auto-wake limit reached"
          class="my-1.5 gap-1.5 rounded-xl border border-dev-caution/35 bg-dev-caution/10 p-3"
        >
          <View class="flex-row items-center gap-2">
            <Icon name="alert" size={12} color={token("dev-caution")} />
            <Text class="flex-1 text-xs font-semibold text-dev-caution">
              Auto-wake depth limit reached ({card.wakeDepth}/{card.maxWakeDepth})
            </Text>
          </View>
          <Text class="pl-5 text-xs leading-[17px] text-dev-caution">{card.body || card.message}</Text>
        </View>
      );
    }

    if (card.type === "child_completion_wake") {
      return (
        <View class="my-1 flex-row items-center gap-2 rounded-lg border border-dev-link/35 bg-dev-panel px-3 py-1.5">
          <Icon name="spark" size={11} color={token("dev-link")} />
          <Text class="min-w-0 flex-1 text-xs text-dev-link">
            Main thread auto-woke after child completion (depth {card.wakeDepth})
          </Text>
        </View>
      );
    }

    return null;
  };
}

export function isRetryableRequest(request: WorkRequestDto) {
  return request.retryable ?? ["failed", "interrupted", "cancelled"].includes(request.status);
}

type TimelineEntryProps = {
  item: TimelineItemDto;
  inboxFocus?: InboxFocus;
  workspaceId: string;
  requestingConversationId?: string;
  compact: boolean;
  attempt?: AttemptDto;
  request?: WorkRequestDto;
  providerName?: string;
  instances: readonly ProviderInstanceDto[];
  childConversations: readonly ConversationSummaryDto[];
  reviewConversations: readonly ConversationSummaryDto[];
  sessionRepos: readonly SessionRepoDto[];
  onRetry?: (requestId: string) => void;
  onOpenArtifactAnchor: (anchor: MessageAnchor) => void;
  onOpenArtifactRevision: (artifactId: string, rev: number) => void;
  onOpenFile?: (path: string) => void;
  onOpenWiki?: (slug: string) => void;
  onOpenThread?: (conversationId: string) => void;
  onOpenCheckpointDiff?: (attemptId: string, repoName?: string) => void;
  onAddressReview?: (req: AddressReviewRequest) => void;
};

function createCopyAction(content: () => string) {
  const copied = signal(false);

  let copyTimer: ReturnType<typeof setTimeout> | undefined;
  let disposed = false;
  cleanup(() => {
    disposed = true;
    clearTimeout(copyTimer);
  });
  const copyContent = () => {
    const text = content();
    if (!text) return;
    void Clipboard.writeText(text).then(() => {
      if (disposed) return;
      clearTimeout(copyTimer);
      copied.set(true);
      copyTimer = setTimeout(() => copied.set(false), 1500);
    }).catch(() => {});
  };

  return { copied, copyContent };
}

function handoffDetail(meta: Record<string, unknown>): string {
  if (typeof meta.fallback_reason === "string" && meta.fallback_reason.trim()) {
    const model = typeof meta.requested_model === "string" && meta.requested_model.trim() || "Local Ollama";
    return `Deterministic · ${model} · ${meta.fallback_reason}`;
  }
  if (meta.source === "ollama") return typeof meta.model === "string" ? `Local Ollama · ${meta.model}` : "Local Ollama";
  if (meta.source === "deterministic") return "Deterministic summary";
  switch (meta.reason) {
    case "provider_switch": return "Provider changed";
    case "cwd_change": return "Working directory changed";
    case "coverage_gap": return "Native session missing recent context";
    case "resume_fallback": return "Couldn’t resume native session";
    default: return "Conversation context";
  }
}

function HandoffDivider(props: TimelineEntryProps) {
  const expanded = signal(false);
  const meta = computed(() => parseMetadataObject(props.item.metadataJson));
  const handoff = computed(() => {
    const text = meta().handoff;
    return typeof text === "string" && text.trim() ? text : "";
  });
  const title = computed(() => {
    if (!handoff()) return props.item.content;
    const size = meta().chars;
    const chars = typeof size === "number" && size > 0 ? size : Array.from(handoff()).length;
    return `${props.item.content} · ${chars >= 1000 ? "~" : ""}${formatCompactTokens(chars)} chars`;
  });
  const { copied, copyContent } = createCopyAction(handoff);
  return (
    <View testID={props.item.kind === "context_checkpoint" ? "context-checkpoint" : "context-handoff"} class="w-full gap-2 py-2">
      <View class="flex-row items-center gap-2">
        <View class="h-px flex-1 bg-dev-divider" />
        {handoff() ? (
          <Button embedded
            accessibilityLabel={`${expanded() ? "Hide" : "Show"} handoff: ${props.item.content}`}
            onPress={() => expanded.set(!expanded())}
            class="min-w-0 shrink flex-row items-center gap-1 rounded-md px-2 py-1 hover:bg-dev-hover"
          >
            <Icon name={expanded() ? "chevronUp" : "chevron"} size={12} color={token("dev-muted")} />
            <Text class="min-w-0 shrink text-xs font-medium text-dev-muted">{title()}</Text>
          </Button>
        ) : (
          <Text class="text-xs font-medium text-dev-muted">{title()}</Text>
        )}
        <View class="h-px flex-1 bg-dev-divider" />
      </View>
      {expanded() && handoff() && (
        <View class="gap-2 border-l-2 border-dev-divider pl-3">
          <View class="flex-row items-center gap-2">
            <Text class="min-w-0 flex-1 text-xs text-dev-muted">{handoffDetail(meta())}</Text>
            <Button variant="ghost" size="xs" accessibilityLabel="Copy handoff" onPress={copyContent}>
              <Icon name={copied() ? "check" : "copy"} size={12} color={token("dev-muted")} />
              <Text class="text-xs text-dev-muted">{copied() ? "Copied" : "Copy"}</Text>
            </Button>
          </View>
          <RichMessage
            markdown={handoff()}
            workspaceId={props.workspaceId}
            requestingConversationId={props.requestingConversationId}
            onOpenFile={props.onOpenFile}
            onOpenWiki={props.onOpenWiki}
            onOpenArtifact={props.onOpenArtifactRevision}
          />
        </View>
      )}
    </View>
  );
}

export function TimelineEntry(props: TimelineEntryProps) {
  if (untracked(() => props.item.kind === "context_checkpoint" || props.item.kind === "context_handoff")) {
    return <HandoffDivider {...props} />;
  }
  const card = computed(() => parseCoordinationCard(props.item));
  if (untracked(card)) {
    return (
      <CoordinationCard
        item={props.item}
        card={card()!}
        instances={props.instances}
        childConversations={props.childConversations}
        reviewConversations={props.reviewConversations}
        sessionRepos={props.sessionRepos}
        onOpenThread={props.onOpenThread}
        onOpenCheckpointDiff={props.onOpenCheckpointDiff}
        onAddressReview={props.onAddressReview}
      />
    );
  }

  const role = untracked(() => props.item.role);
  const isUser = role === "user";
  const hasContent = computed(() => !!props.item.content);
  const anchors = computed(() => isUser ? parseMessageAnchors(props.item.anchorsJson) : []);
  const isSystem = role === "system";
  const canRetry = () =>
    !!props.request &&
    !!props.onRetry &&
    isRetryableRequest(props.request);
  const isFocused = () => !!props.inboxFocus;
  const { copied, copyContent } = createCopyAction(() => props.item.content);

  if (isUser) {
    const parts = computed(() => mentionParts(props.item.content, anchors(), !!props.onOpenFile, !!props.onOpenWiki));
    const attachments = computed(() => remainingAttachments(anchors(), parts()));
    const maxWidthClass = () => props.compact ? "max-w-[90%]" : "max-w-[82%]";
    return (
      <View
        ref={inboxTargetRef(() => props.inboxFocus)}
        focusable={isFocused()}
        testID={isFocused() ? "inbox-conversation-target" : undefined}
        accessibilityLabel={props.inboxFocus?.item.title}
        class={`w-full items-end gap-1.5 ${isFocused() ? "rounded-2xl border border-dev-link/35 p-1" : ""} ${props.compact ? "py-1.5" : "py-2"}`}
      >
        {attachments().length > 0 && (
          <View class={maxWidthClass()}>
            <UserMediaStrip anchors={anchors()} conversationId={props.requestingConversationId ?? ""}
              workspaceId={props.workspaceId} timelineItemSeq={props.item.itemSeq} />
            <ArtifactAttachmentChips anchors={attachments()} onOpen={props.onOpenArtifactAnchor} />
          </View>
        )}
        <If when={hasContent()}>
          <View testID={`user-bubble-${props.item.itemId}`} class={`${maxWidthClass()} rounded-[16px] border border-dev-message-outline bg-dev-message px-3.5 py-2.5`} style={{ borderCurve: "continuous" }}>
            <RichMessage
              markdown={props.item.content}
              workspaceId={props.workspaceId} requestingConversationId={props.requestingConversationId}
              variant="user"
              parts={parts()}
              onOpenFile={props.onOpenFile}
              onOpenWiki={props.onOpenWiki}
              onOpenArtifact={props.onOpenArtifactRevision}
            />
          </View>
        </If>
      </View>
    );
  }

  if (isSystem) {
    return (
      <View
        ref={inboxTargetRef(() => props.inboxFocus)}
        focusable={isFocused()}
        testID={isFocused() ? "inbox-conversation-target" : undefined}
        accessibilityLabel={props.inboxFocus?.item.title}
        class={`gap-1 ${isFocused() ? "rounded-lg border border-dev-link/35 px-2" : ""} py-1.5`}
      >
        <View class="flex-row items-center gap-1.5">
          <StatusDot color={token("dev-caption")} />
          <Text class="text-xs text-dev-metadata">
            {formatRelativeTime(props.item.createdAtMs)}
            {props.item.kind && props.item.kind !== "message" ? ` · ${props.item.kind}` : " · System"}
          </Text>
        </View>
        <If when={hasContent()}>
          <RichMessage
            markdown={props.item.content}
            workspaceId={props.workspaceId} requestingConversationId={props.requestingConversationId}
            onOpenFile={props.onOpenFile}
            onOpenWiki={props.onOpenWiki}
            onOpenArtifact={props.onOpenArtifactRevision}
            class="text-dev-muted"
          />
        </If>
      </View>
    );
  }

  const progressOpen = signal(false);
  const itemMeta = computed(() => parseMetadataObject(props.item.metadataJson));
  const turnSteps = computed(() => parseTurnSteps(itemMeta().steps));
  const turnCheckpoints = computed(() => {
    const raw = itemMeta().checkpoints;
    if (!raw || typeof raw !== "object" || Array.isArray(raw)) return undefined;
    const rec = raw as Record<string, unknown>;
    const added = typeof rec.total_added === "number" ? rec.total_added : 0;
    const deleted = typeof rec.total_deleted === "number" ? rec.total_deleted : 0;
    const repos = Array.isArray(rec.repos)
      ? rec.repos.filter((r): r is string => typeof r === "string")
      : [];
    if (added === 0 && deleted === 0 && repos.length === 0) return undefined;
    return { added, deleted, repos };
  });
  const progress = computed(() => {
    const text = itemMeta().progress;
    return typeof text === "string" ? text.trim() : "";
  });
  const usageOpen = signal(false);
  const footerTime = () => {
    const parts: string[] = [];
    const rel = formatRelativeTime(props.item.createdAtMs);
    if (rel) parts.push(rel);
    if (props.item.kind && props.item.kind !== "message" && props.item.kind !== "assistant_message") {
      parts.push(props.item.kind);
    }
    return parts.join(" · ");
  };
  const isReply = () =>
    role === "assistant" && (props.item.kind === "message" || props.item.kind === "assistant_message");
  const triggerTask = computed(() => {
    const id = parseMetadataObject(props.request?.optionsJson ?? "{}").trigger_task_id;
    return typeof id === "string" ? id : "";
  });
  const replySettings = computed(() => {
    if (!isReply()) return "";
    const model = props.request?.model.trim();
    const effort = props.request?.effort.trim();
    return [model, effort && formatEffortLabel(effort)].filter(Boolean).join(" · ");
  });
  const turnUsage = computed(() =>
    isReply()
      ? parseUsage(props.attempt?.usageJson).turn
      : undefined,
  );
  const usageDetails = computed(() => turnUsageLabels(turnUsage()));
  const usageBreakdown = computed(() => computeTurnUsageBreakdown(turnUsage()));
  const turnDurationText = computed(() => {
    const att = props.attempt;
    if (!att || !att.createdAtMs || !att.completedAtMs || att.completedAtMs <= att.createdAtMs) return null;
    return formatDurationCompact(att.completedAtMs - att.createdAtMs);
  });
  const turnHeaderMeta = computed(() => {
    const parts: string[] = [];
    const dur = turnDurationText();
    if (dur) parts.push(dur);
    const cost = formatCostUsd(usageBreakdown()?.costUsd);
    if (cost) parts.push(cost);
    return parts.join(" · ");
  });
  return (
    <View
      ref={inboxTargetRef(() => props.inboxFocus)}
      focusable={isFocused()}
      testID={isFocused() ? "inbox-conversation-target" : undefined}
      accessibilityLabel={props.inboxFocus?.item.title}
      class={`gap-2.5 ${isFocused() ? "rounded-lg border border-dev-link/35 px-2.5" : ""} ${props.compact ? "py-2" : "py-3"}`}
    >
      {isReply() && props.request?.sourceKind === "provider_proactive" && (
        <Text class="line-clamp-1 text-xs font-medium text-dev-link">
          Background update{triggerTask() ? ` · ${triggerTask()}` : ""}
        </Text>
      )}
      {turnSteps().length > 0 ? (
        <TurnActivityRail
          steps={turnSteps()}
          workspaceId={props.workspaceId} requestingConversationId={props.requestingConversationId}
          live={false}
          durationText={turnDurationText()}
          onOpenFile={props.onOpenFile}
          onOpenWiki={props.onOpenWiki}
          onOpenArtifact={props.onOpenArtifactRevision}
        />
      ) : progress() ? (
        <View class="gap-1.5">
          <Button embedded
            accessibilityLabel={progressOpen() ? "Hide progress updates" : "Show progress updates"}
            onPress={() => progressOpen.set(!progressOpen())}
            class="self-start flex-row items-center gap-1.5 rounded-md px-1.5 py-1 hover:bg-dev-hover focus-visible:bg-dev-hover"
          >
            <Icon name={progressOpen() ? "chevronUp" : "chevron"} size={12} color={token("dev-muted")} />
            <Text class={`text-xs ${progressOpen() ? "font-medium text-dev-muted" : "font-normal text-dev-metadata"}`}>Progress updates</Text>
          </Button>
          {progressOpen() && (
            <View class="ml-2 border-l-2 border-dev-link/35 py-1 pl-3">
              <RichMessage
                markdown={progress()}
                workspaceId={props.workspaceId} requestingConversationId={props.requestingConversationId}
                onOpenFile={props.onOpenFile}
                onOpenWiki={props.onOpenWiki}
                onOpenArtifact={props.onOpenArtifactRevision}
              />
            </View>
          )}
        </View>
      ) : null}
      <If when={hasContent()}>
        <RichMessage
          markdown={props.item.content}
          workspaceId={props.workspaceId} requestingConversationId={props.requestingConversationId}
          onOpenFile={props.onOpenFile}
          onOpenWiki={props.onOpenWiki}
          onOpenArtifact={props.onOpenArtifactRevision}
        />
      </If>
      {props.attempt?.errorMessage ? (
        <View class="flex-row items-center justify-between gap-2 rounded-lg border border-dev-negative/35 bg-dev-negative/10 px-3 py-2">
          <Text class="min-w-0 flex-1 text-xs text-dev-error-label">{props.attempt.errorMessage}</Text>
          {canRetry() && (
            <Button embedded
              accessibilityLabel="Retry request"
              onPress={() => props.onRetry?.(props.request!.requestId)}
              class="h-6 shrink-0 items-center justify-center rounded-md border border-dev-negative/35 bg-dev-negative/10 px-2 hover:bg-dev-negative/16"
            >
              <Text class="text-xs font-medium text-dev-negative">Retry</Text>
            </Button>
          )}
        </View>
      ) : canRetry() && (props.request?.retryable === true || props.attempt?.status !== "completed") ? (
        <View class="flex-row items-center gap-2">
          <Text class="font-mono text-(length:--text-meta) text-dev-muted">Status: {props.request!.status}</Text>
          <Button embedded
            accessibilityLabel="Retry request"
            onPress={() => props.onRetry?.(props.request!.requestId)}
            class="h-6 items-center justify-center rounded-md border border-dev-link/35 bg-dev-link/10 px-2 hover:bg-dev-link/16"
          >
            <Text class="text-xs font-medium text-dev-link">Retry</Text>
          </Button>
        </View>
      ) : null}
      <View class="flex-row items-center justify-between gap-2 pt-0.5">
        <View class="min-w-0 flex-1 flex-row flex-wrap items-center gap-x-2.5 gap-y-0.5">
          {footerTime() ? (
            <Text class="shrink-0 font-mono text-(length:--text-meta) text-dev-muted">
              {footerTime()}
            </Text>
          ) : null}
          {replySettings() ? (
            <Text class="font-mono text-(length:--text-meta) text-dev-muted">{replySettings()}</Text>
          ) : null}
          {() => {
            const cp = turnCheckpoints();
            if (!cp || !props.attempt?.attemptId) return null;
            const hasDiffStats = cp.added > 0 || cp.deleted > 0;
            const content = (
              <View class="flex-row items-center gap-1">
                {hasDiffStats ? (
                  <>
                    <Text class="font-mono text-(length:--text-meta) font-medium text-dev-positive">+{cp.added}</Text>
                    <Text class="font-mono text-(length:--text-meta) font-medium text-dev-negative">-{cp.deleted}</Text>
                  </>
                ) : (
                  <Text class="font-mono text-(length:--text-meta) text-dev-positive">diff</Text>
                )}
              </View>
            );
            if (!props.onOpenCheckpointDiff) return content;
            return (
              <Button embedded
                accessibilityLabel="Inspect turn diff"
                tooltip={cp.repos.length > 0 ? `View diff (${cp.repos.join(", ")})` : "View turn diff"}
                onPress={() => props.onOpenCheckpointDiff?.(props.attempt!.attemptId, cp.repos[0])}
                class="h-5 shrink-0 flex-row items-center rounded border border-dev-divider bg-dev-panel px-1.5 hover:bg-dev-hover"
              >
                {content}
              </Button>
            );
          }}
          {() => {
            const b = usageBreakdown();
            if (!b) return null;
            const hasIn = b.totalInputTokens != null;
            const hasOut = b.outputTokens != null;
            const hasCached = b.cachedPercent != null && b.cachedPercent > 0;
            return (
              <Popover
                open={usageOpen()}
                onOpenChange={({ open: next }) => usageOpen.set(next)}
                placement="top"
                align="start"
                offset={6}
                flush
                popupWidth={Math.min(264, windowSize().width - 24)}
                trigger={
                  <Button embedded
                    accessibilityLabel="Turn token usage"
                    accessibilityHint={usageDetails().join(", ")}
                    selected={usageOpen()}
                    class="max-w-full flex-row items-center gap-1.5 rounded-md border border-transparent px-1.5 py-0.5 hover:border-dev-outline hover:bg-dev-hover selected:border-dev-outline selected:bg-dev-card focus-visible:border-dev-focus"
                  >
                    {hasIn && (
                      <Text class="font-mono text-(length:--text-meta) text-dev-muted">
                        {formatCompactTokens(b.totalInputTokens!)} in
                      </Text>
                    )}
                    {hasIn && hasOut && (
                      <Text class="font-mono text-(length:--text-meta) text-dev-subtle">·</Text>
                    )}
                    {hasOut && (
                      <Text class="font-mono text-(length:--text-meta) text-dev-muted">
                        {formatCompactTokens(b.outputTokens!)} out
                      </Text>
                    )}
                    {hasCached && (hasIn || hasOut) && (
                      <Text class="font-mono text-(length:--text-meta) text-dev-subtle">·</Text>
                    )}
                    {hasCached && (
                      <Text class="font-mono text-(length:--text-meta) text-dev-cache">
                        {b.cachedPercent}% cached
                      </Text>
                    )}
                    {!hasIn && !hasOut && b.totalTokens != null && (
                      <Text class="font-mono text-(length:--text-meta) text-dev-muted">
                        {formatCompactTokens(b.totalTokens)} tokens
                      </Text>
                    )}
                  </Button>
                }
              >
                <View>
                  <View class="flex-row items-center justify-between gap-2 border-b border-dev-divider px-3.5 py-2.5">
                    <Text class="text-xs font-medium text-dev-body">Turn Usage</Text>
                    {turnHeaderMeta() ? (
                      <Text class="font-mono text-(length:--text-meta) text-dev-muted">{turnHeaderMeta()}</Text>
                    ) : null}
                  </View>
                  <View class="gap-2 px-3.5 py-2.5">
                    {b.uncachedInputTokens != null && (
                      <View class="flex-row items-center justify-between gap-2">
                        <Text class="font-mono text-(length:--text-meta) text-dev-caption">Input (uncached)</Text>
                        <Text class="font-mono text-xs text-dev-body">
                          {b.uncachedInputTokens.toLocaleString()}
                        </Text>
                      </View>
                    )}
                    {b.cachedReadTokens != null && b.cachedReadTokens > 0 && (
                      <View class="flex-row items-center justify-between gap-2">
                        <View class="flex-row items-center gap-1.5">
                          <Text class="font-mono text-(length:--text-meta) text-dev-caption">Cache read</Text>
                          {b.cachedPercent != null && (
                            <Text class="font-mono text-(length:--text-meta) text-dev-cache">{b.cachedPercent}%</Text>
                          )}
                        </View>
                        <Text class="font-mono text-xs text-dev-cache">
                          {b.cachedReadTokens.toLocaleString()}
                        </Text>
                      </View>
                    )}
                    {b.cachedWriteTokens != null && b.cachedWriteTokens > 0 && (
                      <View class="flex-row items-center justify-between gap-2">
                        <Text class="font-mono text-(length:--text-meta) text-dev-caption">Cache write</Text>
                        <Text class="font-mono text-xs text-dev-body">
                          {b.cachedWriteTokens.toLocaleString()}
                        </Text>
                      </View>
                    )}
                    {b.outputTokens != null && (
                      <View class="flex-row items-center justify-between gap-2">
                        <Text class="font-mono text-(length:--text-meta) text-dev-caption">Output</Text>
                        <Text class="font-mono text-xs text-dev-body">
                          {b.outputTokens.toLocaleString()}
                        </Text>
                      </View>
                    )}
                    {b.reasoningTokens != null && b.reasoningTokens > 0 && (
                      <View class="flex-row items-center justify-between gap-2">
                        <Text class="font-mono text-(length:--text-meta) text-dev-caption">Reasoning</Text>
                        <Text class="font-mono text-xs text-dev-violet">
                          {b.reasoningTokens.toLocaleString()}
                        </Text>
                      </View>
                    )}
                  </View>
                  {b.totalTokens != null && (
                    <View class="flex-row items-center justify-between gap-2 border-t border-dev-divider px-3.5 py-2.5">
                      <Text class="font-mono text-(length:--text-meta) text-dev-muted">Total tokens</Text>
                      <Text class="font-mono text-(length:--text-ui) font-semibold text-dev-foreground">
                        {b.totalTokens.toLocaleString()}
                      </Text>
                    </View>
                  )}
                </View>
              </Popover>
            );
          }}
        </View>
        {hasContent() && (
          <Button iconOnly embedded
            accessibilityLabel="Copy message"
            onPress={copyContent}
            class="h-6 w-6 shrink-0 items-center justify-center rounded hover:bg-dev-hover"
          >
            <Icon name={copied() ? "check" : "copy"} size={12} color={copied() ? token("dev-positive") : token("dev-caption")} />
          </Button>
        )}
      </View>
    </View>
  );
}
