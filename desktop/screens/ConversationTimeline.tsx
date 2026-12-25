import { Clipboard, View, cleanup, computed, effect, signal, token, untracked, windowSize, type ViewRef } from "nsh";
import { Text, Input } from "./fontScale";
import { Button, Popover } from "nsh/base";
import type { JSX } from "nsh/jsx-runtime";
import { type ArtifactPublicationDto, type AttemptDto, type ConversationSummaryDto, type InboxItemDto, type ProviderInstanceDto, type RuntimeRequestDto, type SessionRepoDto, type TimelineItemDto, type WorkRequestDto } from "devcroft-next/native";
import { ArtifactAttachmentChips } from "./ArtifactAttachmentChips";
import { artifactFormat } from "./ArtifactView";
import { parseMessageAnchors, type MessageAnchor } from "./artifactAnchors";
import { formatRelativeTime } from "./hostUtils";
import { computeTurnUsageBreakdown, formatCompactTokens, formatCostUsd, formatDurationCompact, parseUsage, turnUsageLabels } from "./providerUsage";
import { RichMessage } from "./RichMessage";
import { parseTurnSteps } from "./conversationStream";
import { TurnActivityRail } from "./TurnActivityRail";
import { buildReviewRepoPills, parseCoordinationCard, parseMetadataObject, providerBadgeLabel, reviewPillText, threadStatusMeta, type CoordinationCardData, type ReviewRepoPill } from "./threadUiHelpers";
import { formatEffortLabel } from "./workspaceModels";
import { Icon, StatusDot } from "./workspaceUI";

const threadCardClass = "gap-1.5 rounded-[10px] corner-squircle border border-dev-event-outline bg-dev-event px-3 py-2.5";
const threadCardActionClass = "h-5 shrink-0 items-center justify-center rounded-md border border-[#34343b] bg-[#18181d] px-2 hover:bg-[#24242b] focus-visible:border-dev-focus";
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
      class="rounded-lg border border-[#6499fc]">
      {props.children}
    </View>
  );
}

export type AddressReviewRequest = {
  reviewConversationId: string;
  reviewAttemptId?: string;
  reviewTitle: string;
  pills: readonly ReviewRepoPill[];
  fullFindings?: string;
  fallbackSummary?: string;
};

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
      class="gap-2.5 rounded-xl border border-[#775218] bg-[#241b0e] p-3.5"
    >
      <View class="flex-row items-center gap-2">
        <Icon name="alert" size={14} color="#f6b64b" />
        <Text class="flex-1 text-[12px] font-semibold text-[#f8d084]">
          {isQuestion() ? "Question from Agent" : "Permission Request"}
        </Text>
        <Text class="font-mono text-[10px] text-[#c7a163]">{props.request.runtimeRequestId.slice(0, 10)}</Text>
      </View>
      <Text class="text-[13px] font-semibold text-[#f5f2ec]">{props.request.title}</Text>
      {props.request.detail ? (
        <Text class="text-[12px] leading-[18px] text-[#d8cfc2]">{props.request.detail}</Text>
      ) : null}

      {isQuestion() ? (
        <View class="gap-2">
          {props.request.options.length > 0 && (
            <View class="flex-row flex-wrap gap-1.5">
              {props.request.options.map((opt) => (
                <Button
                  accessibilityLabel={`Answer: ${opt}`}
                  disabled={props.busy}
                  onPress={() => props.onAnswer(props.request.runtimeRequestId, "answer", JSON.stringify(opt))}
                  class="h-7 items-center justify-center rounded-md border border-[#6e5225] bg-[#332613] px-2.5 hover:bg-[#423219] disabled:opacity-45"
                >
                  <Text class="text-[11.5px] font-medium text-[#f6deb0]">{opt}</Text>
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
              class="h-8 min-w-0 flex-1 rounded-lg border border-[#5c441e] bg-[#16110a] px-2.5 text-[12px] text-[#f5f2ec] placeholder:text-[#8f7b5d]"
            />
            <Button
              accessibilityLabel="Submit answer"
              disabled={props.busy || !answerText().trim()}
              onPress={() => props.onAnswer(props.request.runtimeRequestId, "answer", JSON.stringify(answerText().trim()))}
              class="h-8 items-center justify-center rounded-lg bg-[#eaa02a] px-3 hover:bg-[#f5af41] disabled:opacity-45"
            >
              <Text class="text-[11.5px] font-semibold text-[#181107]">Answer</Text>
            </Button>
          </View>
        </View>
      ) : (
        <View class="flex-row flex-wrap items-center gap-2">
          <Button
            accessibilityLabel="Allow request"
            disabled={props.busy}
            onPress={() => props.onAnswer(props.request.runtimeRequestId, "allow", "{}")}
            class="h-7 items-center justify-center rounded-md bg-[#eaa02a] px-3 hover:bg-[#f5af41] disabled:opacity-45"
          >
            <Text class="text-[11.5px] font-semibold text-[#181107]">Allow</Text>
          </Button>
          <Button
            accessibilityLabel="Allow for session"
            disabled={props.busy}
            onPress={() => props.onAnswer(props.request.runtimeRequestId, "allow_session", "{}")}
            class="h-7 items-center justify-center rounded-md border border-[#6e5225] bg-[#332613] px-2.5 hover:bg-[#423219] disabled:opacity-45"
          >
            <Text class="text-[11.5px] font-medium text-[#f6deb0]">Allow Session</Text>
          </Button>
          <Button
            accessibilityLabel="Deny request"
            disabled={props.busy}
            onPress={() => props.onAnswer(props.request.runtimeRequestId, "deny", "{}")}
            class="h-7 items-center justify-center rounded-md border border-[#5f3134] bg-[#2a1517] px-2.5 hover:bg-[#3a1c1f] disabled:opacity-45"
          >
            <Text class="text-[11.5px] font-medium text-dev-error-label">Deny</Text>
          </Button>
        </View>
      )}
    </View>
  );
}

export function ArtifactPublicationCard(props: { artifact: ArtifactPublicationDto; onOpen: () => void }) {
  return (
    <Button
      accessibilityLabel={`Open artifact: ${props.artifact.title}, revision ${props.artifact.rev}`}
      class={`my-1.5 ${threadCardClass} hover:bg-dev-hover focus-visible:border-[#ae93eb]`}
      onPress={props.onOpen}
    >
      <View class="w-full flex-row items-center gap-2">
        <View class="h-5 w-5 shrink-0 items-center justify-center rounded-md bg-[#20192c]">
          <Icon name="layers" size={13} color="#b89bf5" />
        </View>
        <View class="min-w-0 flex-1 gap-0.5">
          <Text class="line-clamp-1 text-[12.5px] font-semibold text-[#ececf4]">{props.artifact.title}</Text>
          <Text class="font-mono text-[11px] text-[#92929f]">{artifactFormat(props.artifact.mimeType)} · Revision {props.artifact.rev}</Text>
        </View>
        <Text class="shrink-0 rounded-md border border-[#34343b] bg-[#18181d] px-2 py-0.5 text-[11px] font-medium text-[#ededf4]">Open artifact</Text>
      </View>
      {!!props.artifact.summary && <Text class="self-start pl-7 text-[12px] leading-[19px] text-[#c6c6d2]">{props.artifact.summary}</Text>}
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
  onAddressReviewInMain?: (req: AddressReviewRequest) => void;
}) {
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
          <StatusDot color="#6c9af5" />
          <Text class="text-[11.5px] text-dev-metadata">
            {timestamp ? `${timestamp} · ` : ""}Child delegated
          </Text>
        </View>
        <View class={threadCardClass}>
          <View class="flex-row items-center gap-2">
            <View class="h-5 w-5 shrink-0 items-center justify-center rounded-md bg-[#191922]">
              <Icon name="chip" size={14} color="#7ea9f4" />
            </View>
            <Text class="min-w-0 flex-1 line-clamp-1 text-[12.5px] font-semibold text-[#ececf4]">
              {card.childTitle}
            </Text>
            <Text class="shrink-0 text-[10.5px] text-[#7c7c8c]">{status().label}</Text>
            {card.childConversationId && props.onOpenThread && (
              <Button
                accessibilityLabel={`Open thread: ${card.childTitle}`}
                onPress={() => props.onOpenThread?.(card.childConversationId)}
                class={threadCardActionClass}
              >
                <Text class="text-[11px] font-medium text-[#ededf4]">Open thread</Text>
              </Button>
            )}
          </View>
          {metaLine() ? (
            <Text class="pl-7 font-mono text-[11px] text-[#92929f]">{metaLine()}</Text>
          ) : null}
          {card.content ? (
            <Text class="pl-7 text-[12px] leading-[19px] text-[#c6c6d2]">{card.content}</Text>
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
          <StatusDot color="#4ec493" />
          <Text class="text-[11.5px] text-dev-metadata">
            {timestamp ? `${timestamp} · ` : ""}Child completed
          </Text>
        </View>
        <View class={threadCardClass}>
          <View class="flex-row items-center gap-2">
            <View class="h-5 w-5 shrink-0 items-center justify-center rounded-md bg-[#13211d]">
              <Icon name="check" size={13} color="#58b78f" />
            </View>
            <Text class="min-w-0 shrink line-clamp-1 text-[12.5px] font-semibold text-[#ececf4]">
              {card.childTitle}
            </Text>
            {card.childAttemptId && props.onOpenCheckpointDiff ? (
              <Button
                accessibilityLabel={`View checkpoint diff: ${card.childTitle}`}
                onPress={() => props.onOpenCheckpointDiff?.(card.childAttemptId, card.checkpointRepos[0])}
                class="h-5 shrink-0 flex-row items-center gap-1 rounded px-1.5 hover:bg-dev-hover"
              >
                {hasStats ? (
                  <>
                    <Text class="font-mono text-[11px] font-medium tabular-nums text-[#58b78f]">+{card.totalAdded}</Text>
                    <Text class="font-mono text-[11px] font-medium tabular-nums text-[#e16764]">-{card.totalDeleted}</Text>
                  </>
                ) : (
                  <Text class="font-mono text-[10.5px] text-[#84b8a1]">diff</Text>
                )}
              </Button>
            ) : hasStats ? (
              <View class="shrink-0 flex-row items-center gap-1">
                <Text class="font-mono text-[11px] font-medium tabular-nums text-[#58b78f]">+{card.totalAdded}</Text>
                <Text class="font-mono text-[11px] font-medium tabular-nums text-[#e16764]">-{card.totalDeleted}</Text>
              </View>
            ) : null}
            <View class="flex-1" />
            {card.childConversationId && props.onOpenThread && (
              <Button
                accessibilityLabel={`Open thread: ${card.childTitle}`}
                onPress={() => props.onOpenThread?.(card.childConversationId)}
                class={threadCardActionClass}
              >
                <Text class="text-[11px] font-medium text-[#ededf4]">Open thread</Text>
              </Button>
            )}
          </View>
          {metaLine() ? (
            <Text class="pl-7 font-mono text-[11px] text-[#92929f]">{metaLine()}</Text>
          ) : null}
          {card.summary ? (
            <Text class="pl-7 text-[12px] leading-[19px] text-[#c6c6d2]">{card.summary}</Text>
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
        class="my-1.5 gap-2 rounded-xl border border-[#775218] bg-[#241b0e] p-3"
      >
        <View class="flex-row items-center gap-2">
          <View class="h-5 w-5 shrink-0 items-center justify-center rounded-md bg-[#3a2811]">
            <Icon name="alert" size={12} color="#f6b64b" />
          </View>
          <Text class="min-w-0 flex-1 line-clamp-1 text-[12.5px] font-semibold text-[#f8d58f]">
            {isBlocker ? `Blocker · ${card.childTitle}` : `Approval Needed · ${card.childTitle}`}
          </Text>
          {card.childConversationId && props.onOpenThread && (
            <Button
              accessibilityLabel={`Jump to child thread: ${card.childTitle}`}
              onPress={() => props.onOpenThread?.(card.childConversationId)}
              class="h-6 shrink-0 items-center justify-center rounded-md bg-[#eaa02a] px-2.5 hover:bg-[#f5af41]"
            >
              <Text class="text-[10.5px] font-semibold text-[#181107]">Jump to child thread</Text>
            </Button>
          )}
        </View>
        <Text class="pl-7 text-[12px] leading-[18px] text-[#eadbc0]">
          {isBlocker ? card.reason : `${card.title}${card.detail ? ` — ${card.detail}` : ""}`}
        </Text>
        {isBlocker && card.suggestedOptions.length > 0 && (
          <View class="flex-row flex-wrap gap-1.5 pl-7">
            {card.suggestedOptions.map((opt) => (
              <Text class="rounded border border-[#6e5225] bg-[#302311] px-2 py-0.5 text-[10.5px] text-[#f5d9a1]">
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
          isRed ? "border-[#632f33] bg-[#221315]" : "border-[#2f2f38] bg-[#15151a]"
        }`}
      >
        <View class="flex-row items-center gap-2">
          <Icon name={isRed ? "alert" : "stop"} size={12} color={isRed ? "#f07178" : "#9696a4"} />
          <Text class={`min-w-0 flex-1 line-clamp-1 text-[12px] font-semibold ${isRed ? "text-[#ffb5ba]" : "text-[#d2d2dc]"}`}>
            {card.childTitle} · {card.type === "child_uncertain" ? "Uncertain" : card.type === "child_failed" ? "Failed" : "Cancelled"}
          </Text>
          {card.childConversationId && props.onOpenThread && (
            <Button
              accessibilityLabel={`Open thread: ${card.childTitle}`}
              onPress={() => props.onOpenThread?.(card.childConversationId)}
              class="h-6 shrink-0 items-center justify-center rounded-md border border-[#3a3a45] bg-[#1c1c24] px-2 hover:bg-[#272733]"
            >
              <Text class="text-[10.5px] font-medium text-[#dcdce6]">Open thread</Text>
            </Button>
          )}
        </View>
        {card.message ? (
          <Text class={`pl-5 text-[11.5px] leading-[17px] ${isRed ? "text-[#e3b2b6]" : "text-[#a4a4b2]"}`}>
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
          <StatusDot color={isFailed ? "#f07178" : "#a78bfa"} />
          <Text class="text-[11.5px] text-dev-metadata">
            {timestamp ? `${timestamp} · ` : ""}
            {card.type === "review_started" ? "Independent review started" : isCompleted ? "Independent review completed" : "Independent review failed"}
          </Text>
        </View>
        <View
          class={
            isFailed
              ? "gap-1.5 rounded-[10px] border border-[#542a2e] bg-[#1c1113] px-3 py-2.5"
              : threadCardClass
          }
        >
          <View class="flex-row items-center gap-2">
            <Icon name="shield" size={12} color={isFailed ? "#f07178" : "#a78bfa"} />
            <Text class={`min-w-0 shrink line-clamp-1 text-[12.5px] font-semibold ${isFailed ? "text-[#ffb5ba]" : "text-[#ececf4]"}`}>
              {card.title}
            </Text>
          </View>
          {pills().length > 0 && (
            <Text class="pl-5 font-mono text-[10.5px] text-[#78788a]">
              {pills().map(reviewPillText).join(" · ")}
            </Text>
          )}
          {(isFailed ? card.errorMessage : card.summary) ? (
            <Text class={`pl-5 text-[12px] leading-[19px] ${isFailed ? "text-[#e3b2b6]" : "text-[#c6c6d2]"}`}>
              {isFailed ? card.errorMessage : card.summary}
            </Text>
          ) : null}
          <View class="flex-row flex-wrap items-center gap-2 pl-5">
            {isCompleted && props.onAddressReviewInMain && (
              <Button
                accessibilityLabel={`Address findings in Main: ${card.title}`}
                onPress={() =>
                  props.onAddressReviewInMain?.({
                    reviewConversationId: card.reviewConversationId,
                    reviewAttemptId: card.reviewAttemptId || undefined,
                    reviewTitle: card.title,
                    pills: pills(),
                    fallbackSummary: card.summary,
                  })
                }
                class="h-6 shrink-0 items-center justify-center rounded-md border border-[#4c3d73] bg-[#241d38] px-2.5 hover:bg-[#31274c]"
              >
                <Text class="text-[10.5px] font-medium text-[#d4c3ff]">Address in Main</Text>
              </Button>
            )}
            {card.reviewConversationId && props.onOpenThread && (
              <Button
                accessibilityLabel={`Open review: ${card.title}`}
                onPress={() => props.onOpenThread?.(card.reviewConversationId)}
                class={threadCardActionClass}
              >
                <Text class="text-[11px] font-medium text-[#ededf4]">Open thread</Text>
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
        class="my-1.5 gap-1.5 rounded-xl border border-[#775218] bg-[#241b0e] p-3"
      >
        <View class="flex-row items-center gap-2">
          <Icon name="alert" size={12} color="#f6b64b" />
          <Text class="flex-1 text-[12px] font-semibold text-[#f8d58f]">
            Auto-wake depth limit reached ({card.wakeDepth}/{card.maxWakeDepth})
          </Text>
        </View>
        <Text class="pl-5 text-[11.5px] leading-[17px] text-[#eadbc0]">{card.body || card.message}</Text>
      </View>
    );
  }

  if (card.type === "child_completion_wake") {
    return (
      <View class="my-1 flex-row items-center gap-2 rounded-lg border border-[#242c3d] bg-[#11151f] px-3 py-1.5">
        <Icon name="spark" size={11} color="#7ea9f4" />
        <Text class="min-w-0 flex-1 text-[11px] text-[#a9c3f5]">
          Main thread auto-woke after child completion (depth {card.wakeDepth})
        </Text>
      </View>
    );
  }

  return null;
}

export const RETRYABLE_REQUEST_STATUSES = new Set(["failed", "interrupted", "cancelled"]);

export function TimelineEntry(props: {
  item: TimelineItemDto;
  inboxFocus?: InboxFocus;
  workspaceId: string;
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
  onOpenWiki?: (slug: string) => void;
  onOpenThread?: (conversationId: string) => void;
  onOpenCheckpointDiff?: (attemptId: string, repoName?: string) => void;
  onAddressReviewInMain?: (req: AddressReviewRequest) => void;
}) {
  const card = untracked(() => parseCoordinationCard(props.item));
  if (card) {
    return (
      <CoordinationCard
        item={props.item}
        card={card}
        instances={props.instances}
        childConversations={props.childConversations}
        reviewConversations={props.reviewConversations}
        sessionRepos={props.sessionRepos}
        onOpenThread={props.onOpenThread}
        onOpenCheckpointDiff={props.onOpenCheckpointDiff}
        onAddressReviewInMain={props.onAddressReviewInMain}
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
    RETRYABLE_REQUEST_STATUSES.has(props.request.status);
  const isFocused = () => !!props.inboxFocus;
  const copied = signal(false);

  const copyContent = () => {
    if (!props.item.content) return;
    void Clipboard.writeText(props.item.content).then(() => {
      copied.set(true);
      setTimeout(() => copied.set(false), 1500);
    }).catch(() => {});
  };

  if (isUser) {
    return (
      <View
        ref={inboxTargetRef(() => props.inboxFocus)}
        focusable={isFocused()}
        testID={isFocused() ? "inbox-conversation-target" : undefined}
        accessibilityLabel={props.inboxFocus?.item.title}
        class={`w-full items-end gap-1.5 ${isFocused() ? "rounded-2xl border border-[#6499fc] p-1" : ""} ${props.compact ? "py-1.5" : "py-2"}`}
      >
        {anchors().length > 0 && (
          <View class={props.compact ? "max-w-[90%]" : "max-w-[72%]"}>
            <ArtifactAttachmentChips anchors={anchors()} onOpen={props.onOpenArtifactAnchor} />
          </View>
        )}
        <If when={hasContent()}>
          <View testID={`user-bubble-${props.item.itemId}`} class={`${props.compact ? "max-w-[90%]" : "max-w-[72%]"} rounded-[16px] border border-dev-message-outline bg-dev-message px-3.5 py-2.5`} style={{ borderCurve: "continuous" }}>
            <RichMessage
              markdown={props.item.content}
              workspaceId={props.workspaceId}
              variant="user"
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
        class={`gap-1 ${isFocused() ? "rounded-lg border border-[#6499fc] px-2" : ""} py-1.5`}
      >
        <View class="flex-row items-center gap-1.5">
          <StatusDot color="#7c7c8c" />
          <Text class="text-[11.5px] text-dev-metadata">
            {formatRelativeTime(props.item.createdAtMs)}
            {props.item.kind && props.item.kind !== "message" ? ` · ${props.item.kind}` : " · System"}
          </Text>
        </View>
        <If when={hasContent()}>
          <RichMessage
            markdown={props.item.content}
            workspaceId={props.workspaceId}
            onOpenWiki={props.onOpenWiki}
            onOpenArtifact={props.onOpenArtifactRevision}
            class="text-[#a6a6b4]"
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
      class={`gap-2.5 ${isFocused() ? "rounded-lg border border-[#6499fc] px-2.5" : ""} ${props.compact ? "py-2" : "py-3"}`}
    >
      {isReply() && props.request?.sourceKind === "provider_proactive" && (
        <Text class="line-clamp-1 text-[11px] font-medium text-[#9cb3db]">
          Background update{triggerTask() ? ` · ${triggerTask()}` : ""}
        </Text>
      )}
      {turnSteps().length > 0 ? (
        <TurnActivityRail
          steps={turnSteps()}
          workspaceId={props.workspaceId}
          live={false}
          durationText={turnDurationText()}
          onOpenWiki={props.onOpenWiki}
          onOpenArtifact={props.onOpenArtifactRevision}
        />
      ) : progress() ? (
        <View class="gap-1.5">
          <Button
            accessibilityLabel={progressOpen() ? "Hide progress updates" : "Show progress updates"}
            onPress={() => progressOpen.set(!progressOpen())}
            class="self-start flex-row items-center gap-1.5 rounded-md px-1.5 py-1 hover:bg-[#202029] focus-visible:bg-[#252530]"
          >
            <Icon name={progressOpen() ? "chevronUp" : "chevron"} size={12} color="#9898ac" />
            <Text class={`text-[12px] ${progressOpen() ? "font-medium text-[#a6a6b4]" : "font-normal text-dev-metadata"}`}>Progress updates</Text>
          </Button>
          {progressOpen() && (
            <View class="ml-2 border-l-2 border-[#353545] py-1 pl-3">
              <RichMessage
                markdown={progress()}
                workspaceId={props.workspaceId}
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
          workspaceId={props.workspaceId}
          onOpenWiki={props.onOpenWiki}
          onOpenArtifact={props.onOpenArtifactRevision}
        />
      </If>
      {props.attempt?.errorMessage ? (
        <View class="flex-row items-center justify-between gap-2 rounded-lg border border-[#5f3134] bg-[#241315] px-3 py-2">
          <Text class="min-w-0 flex-1 text-[12px] text-dev-error-label">{props.attempt.errorMessage}</Text>
          {canRetry() && (
            <Button
              accessibilityLabel="Retry request"
              onPress={() => props.onRetry?.(props.request!.requestId)}
              class="h-6 shrink-0 items-center justify-center rounded-md border border-[#6e3b3f] bg-[#361b1e] px-2 hover:bg-[#492529]"
            >
              <Text class="text-[11px] font-medium text-[#ffd0d2]">Retry</Text>
            </Button>
          )}
        </View>
      ) : canRetry() && props.attempt?.status !== "completed" ? (
        <View class="flex-row items-center gap-2">
          <Text class="font-mono text-[11px] text-[#a6a6b4]">Status: {props.request!.status}</Text>
          <Button
            accessibilityLabel="Retry request"
            onPress={() => props.onRetry?.(props.request!.requestId)}
            class="h-6 items-center justify-center rounded-md border border-[#30384e] bg-[#161c2c] px-2 hover:bg-[#1e273d]"
          >
            <Text class="text-[11px] font-medium text-[#9ec0ff]">Retry</Text>
          </Button>
        </View>
      ) : null}
      <View class="flex-row items-center justify-between gap-2 pt-0.5">
        <View class="min-w-0 flex-1 flex-row flex-wrap items-center gap-x-2.5 gap-y-0.5">
          {footerTime() ? (
            <Text class="shrink-0 font-mono text-[11px] text-dev-muted">
              {footerTime()}
            </Text>
          ) : null}
          {replySettings() ? (
            <Text class="font-mono text-[11px] text-dev-muted">{replySettings()}</Text>
          ) : null}
          {() => {
            const cp = turnCheckpoints();
            if (!cp || !props.attempt?.attemptId) return null;
            const hasDiffStats = cp.added > 0 || cp.deleted > 0;
            const content = (
              <View class="flex-row items-center gap-1">
                {hasDiffStats ? (
                  <>
                    <Text class="font-mono text-[11px] font-medium text-[#58b78f]">+{cp.added}</Text>
                    <Text class="font-mono text-[11px] font-medium text-[#e16764]">-{cp.deleted}</Text>
                  </>
                ) : (
                  <Text class="font-mono text-[11px] text-[#84b8a1]">diff</Text>
                )}
              </View>
            );
            if (!props.onOpenCheckpointDiff) return content;
            return (
              <Button
                accessibilityLabel="Inspect turn diff"
                tooltip={cp.repos.length > 0 ? `View diff (${cp.repos.join(", ")})` : "View turn diff"}
                onPress={() => props.onOpenCheckpointDiff?.(props.attempt!.attemptId, cp.repos[0])}
                class="h-5 shrink-0 flex-row items-center rounded border border-[#2a2e38] bg-[#15171e] px-1.5 hover:bg-[#1f222c]"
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
                popupClass="overflow-hidden rounded-xl border border-[#2f2f38] bg-dev-panel shadow-2xl"
                popupStyle={{ width: Math.min(264, windowSize().width - 24) }}
                trigger={
                  <Button
                    accessibilityLabel="Turn token usage"
                    accessibilityHint={usageDetails().join(", ")}
                    selected={usageOpen()}
                    class="max-w-full flex-row items-center gap-1.5 rounded-md border border-transparent px-1.5 py-0.5 hover:border-[#2e2e38] hover:bg-[#17171d] selected:border-[#343440] selected:bg-dev-card focus-visible:border-dev-focus"
                  >
                    {hasIn && (
                      <Text class="font-mono text-[11px] text-dev-muted">
                        {formatCompactTokens(b.totalInputTokens!)} in
                      </Text>
                    )}
                    {hasIn && hasOut && (
                      <Text class="font-mono text-[11px] text-dev-subtle">·</Text>
                    )}
                    {hasOut && (
                      <Text class="font-mono text-[11px] text-dev-muted">
                        {formatCompactTokens(b.outputTokens!)} out
                      </Text>
                    )}
                    {hasCached && (hasIn || hasOut) && (
                      <Text class="font-mono text-[11px] text-dev-subtle">·</Text>
                    )}
                    {hasCached && (
                      <Text class="font-mono text-[11px] text-dev-cache">
                        {b.cachedPercent}% cached
                      </Text>
                    )}
                    {!hasIn && !hasOut && b.totalTokens != null && (
                      <Text class="font-mono text-[11px] text-dev-muted">
                        {formatCompactTokens(b.totalTokens)} tokens
                      </Text>
                    )}
                  </Button>
                }
              >
                <View>
                  <View class="flex-row items-center justify-between gap-2 border-b border-[#24242d] px-3.5 py-2.5">
                    <Text class="text-[12px] font-medium text-[#dcdce5]">Turn Usage</Text>
                    {turnHeaderMeta() ? (
                      <Text class="font-mono text-[11px] text-[#8a8a98]">{turnHeaderMeta()}</Text>
                    ) : null}
                  </View>
                  <View class="gap-2 px-3.5 py-2.5">
                    {b.uncachedInputTokens != null && (
                      <View class="flex-row items-center justify-between gap-2">
                        <Text class="font-mono text-[11.5px] text-dev-caption">Input (uncached)</Text>
                        <Text class="font-mono text-[12px] text-[#dcdce5]">
                          {b.uncachedInputTokens.toLocaleString()}
                        </Text>
                      </View>
                    )}
                    {b.cachedReadTokens != null && b.cachedReadTokens > 0 && (
                      <View class="flex-row items-center justify-between gap-2">
                        <View class="flex-row items-center gap-1.5">
                          <Text class="font-mono text-[11.5px] text-dev-caption">Cache read</Text>
                          {b.cachedPercent != null && (
                            <Text class="font-mono text-[11px] text-dev-cache">{b.cachedPercent}%</Text>
                          )}
                        </View>
                        <Text class="font-mono text-[12px] text-dev-cache">
                          {b.cachedReadTokens.toLocaleString()}
                        </Text>
                      </View>
                    )}
                    {b.cachedWriteTokens != null && b.cachedWriteTokens > 0 && (
                      <View class="flex-row items-center justify-between gap-2">
                        <Text class="font-mono text-[11.5px] text-dev-caption">Cache write</Text>
                        <Text class="font-mono text-[12px] text-[#dcdce5]">
                          {b.cachedWriteTokens.toLocaleString()}
                        </Text>
                      </View>
                    )}
                    {b.outputTokens != null && (
                      <View class="flex-row items-center justify-between gap-2">
                        <Text class="font-mono text-[11.5px] text-dev-caption">Output</Text>
                        <Text class="font-mono text-[12px] text-[#dcdce5]">
                          {b.outputTokens.toLocaleString()}
                        </Text>
                      </View>
                    )}
                    {b.reasoningTokens != null && b.reasoningTokens > 0 && (
                      <View class="flex-row items-center justify-between gap-2">
                        <Text class="font-mono text-[11.5px] text-dev-caption">Reasoning</Text>
                        <Text class="font-mono text-[12px] text-[#a78bfa]">
                          {b.reasoningTokens.toLocaleString()}
                        </Text>
                      </View>
                    )}
                  </View>
                  {b.totalTokens != null && (
                    <View class="flex-row items-center justify-between gap-2 border-t border-[#24242d] px-3.5 py-2.5">
                      <Text class="font-mono text-[11.5px] text-[#9b9ba8]">Total tokens</Text>
                      <Text class="font-mono text-[12.5px] font-semibold text-[#f2f2f6]">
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
          <Button
            accessibilityLabel="Copy message"
            onPress={copyContent}
            class="h-6 w-6 shrink-0 items-center justify-center rounded hover:bg-[#1b1b22]"
          >
            <Icon name={copied() ? "check" : "copy"} size={12} color={copied() ? "#44c797" : "#666674"} />
          </Button>
        )}
      </View>
    </View>
  );
}
