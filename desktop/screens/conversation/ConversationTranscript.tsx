import { Button } from "../../ui";
import {
  transcriptKey,
  InboxTargetView,
  RuntimeRequestCard,
  ArtifactPublicationCard,
  TimelineEntry,
} from "../ConversationTimeline";
import { compactConversation } from "../conversationAppearance";
import { Scroll, View, cleanup, computed, token, untracked, type ViewRef } from "nsh";
import { Text } from "../fontScale";
import type { ArtifactPublicationDto, TimelineItemDto } from "devcroft/native";
import { TurnActivityRail } from "../TurnActivityRail";
import { parseMetadataObject } from "../threadUiHelpers";
import { Icon, StatusDot, runningColor } from "../workspaceUI";
import type { ConversationController } from "./conversationController";

export function createConversationTranscript(controller: ConversationController) {
  const {
    showEmptyState, scrolledAway, reportTimelineHeaderVisibility, props, chatColumnClass,
    toolbarAboveNotices, firstSeq, fallbackInboxFocus, inboxItem, historyRequest, loadEarlier,
    historyError, transcript, conversationId, turnRefs, attemptById, requestById, focusedTimelineId,
    providerDisplayName, activeAttempt, latestRetryableRequest, isGeneralChat, isSessionReview,
    isSessionChild, showLiveResponse, activeProviderName, activeRunMeta, activeRunStatus, background,
    effectiveLiveSteps, now, revealInboxTarget, focusedRequestId,
  } = controller;

  const ConversationTranscript = () => (
    <>
      <Scroll
        ref={(node) => { controller.timeline = node; }}
        accessibilityLabel="Conversation messages"
        class="min-h-0 flex-1"
        fadingEdgeLength={12}
        contentClass={showEmptyState() ? "grow items-center justify-center p-3" : undefined}
        onScroll={({ offset, contentSize, size }) => {
          controller.scheduleVisibilityCheck?.();
          controller.scrollOffset = offset.y;
          const atBottom = contentSize.height - offset.y - size.height <= 32;
          controller.followingLatest = atBottom;
          scrolledAway.set(!atBottom && contentSize.height > size.height + 64);
          reportTimelineHeaderVisibility();
        }}
      >
        {showEmptyState() && props.emptyState}
        <View
          class={showEmptyState() ? "hidden" : `${chatColumnClass()} gap-2 ${props.sidePane ? "pb-4 pt-1" : "pb-10 pt-3"}`}
          style={props.toolbarInset && !toolbarAboveNotices() ? { paddingTop: props.toolbarInset + 12 } : undefined}
          onLayout={({ bounds: { size: { height } } }) => {
            controller.scheduleVisibilityCheck?.();
            controller.transcriptHeight = height;
            if (controller.historyPosition && firstSeq() < controller.historyPosition.firstSeq) {
              const y = controller.scrollOffset + height - controller.historyPosition.height;
              controller.historyPosition = undefined;
              controller.followingLatest = false;
              controller.timeline?.scrollTo({ y: Math.max(0, y), animated: false });
            } else if (controller.followingLatest) {
              controller.timeline?.scrollToEnd({ animated: false });
            }
          }}
        >
          {props.timelineHeader && (
            <View onLayout={({ bounds }) => {
              controller.timelineHeaderHeight = bounds.size.height;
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
              <Button accessibilityLabel={historyRequest() ? "Loading earlier messages…" : "Load earlier messages"} embedded
                class="rounded-md border border-dev-outline px-3 py-1 hover:bg-dev-hover"
                disabled={!!historyRequest()}
                onPress={() => void loadEarlier()}
              >
                <Text class="text-[12px] text-dev-secondary">{historyRequest() ? "Loading earlier messages…" : "Load earlier messages"}</Text>
              </Button>
              {historyError() && <Text role="alert" class="text-[11px] text-dev-error-label">{historyError()}</Text>}
            </View>
          )}
          <Each of={transcript()} key={entry => `${conversationId()}:${transcriptKey(entry)}`}>
            {(entry) => {
              const item = untracked(entry);
              if ("artifactId" in item) {
                const artifact = () => entry() as ArtifactPublicationDto;
                return <ArtifactPublicationCard artifact={artifact()} onOpen={() => props.onOpenArtifact(artifact())} />;
              }
              const refs = untracked(turnRefs);
              let row: ViewRef | undefined;
              cleanup(() => {
                if (refs.get(item.itemId) === row) refs.delete(item.itemId);
              });
              const timelineItem = () => entry() as TimelineItemDto;
              const attempt = () => attemptById().get(timelineItem().attemptId);
              const request = computed(() => {
                const id = parseMetadataObject(timelineItem().metadataJson).request_id;
                return requestById().get(typeof id === "string" ? id : attempt()?.requestId ?? "");
              });
              const focus = computed(() => item.itemId === focusedTimelineId() ? props.inboxFocus : undefined);
              return (
                <View ref={(node) => { row = node; refs.set(item.itemId, node); }}>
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
                  <Button embedded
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
              <Button embedded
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
              clipRef={() => controller.timeline}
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

    </>
  );

  return {
    ConversationTranscript,
  };
}
