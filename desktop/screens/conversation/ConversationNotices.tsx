import { Button } from "../../ui";
import { View, token } from "nsh";
import { Text } from "../fontScale";
import { reviewPillText } from "../threadUiHelpers";
import { Icon, StatusDot } from "../workspaceUI";
import type { ConversationController } from "./conversationController";

export function createConversationNotices(controller: ConversationController) {
  const {
    background, isGeneralChat, isSessionChild, props, threadProviderBadge, childLockedRepos,
    childQueuedRepos, childTargetRepos, isSessionReview, reviewPills, latestReviewFindings, failedRepos,
    uncertainAttempts, revealInboxTarget, focusedUncertainId,
  } = controller;

  const ConversationNotices = () => (
    <>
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
            <Button embedded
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
            <Button embedded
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
            <Button embedded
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
            <Button embedded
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
            <Button embedded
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
            <Button embedded
              accessibilityLabel="Resolve uncertain as interrupted"
              disabled={props.actionBusy}
              onPress={() => props.onResolveUncertain(att.attemptId, "interrupted")}
              class="h-7 items-center justify-center rounded-md bg-warning px-3 hover:bg-warning/90 disabled:opacity-45"
            >
              <Text class="text-[11.5px] font-semibold text-warning-foreground">Mark Interrupted &amp; Release Locks</Text>
            </Button>
            <Button embedded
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

    </>
  );

  return {
    ConversationNotices,
  };
}
