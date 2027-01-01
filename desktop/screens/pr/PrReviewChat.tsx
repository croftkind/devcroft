import { duplicateAnchor, maxArtifactAnchors } from "../artifactAnchors";
import { token, View, computed } from "nsh";
import { Text } from "../fontScale";
import { createConversationActions, getConversationSnapshot } from "../conversationStream";
import { Button } from "../../ui";
import { shortSha } from "../hostUtils";
import { WorkspaceConversation } from "../WorkspaceConversation";
import { Icon } from "../workspaceUI";
import {
  PR_TIMELINE_PAGE_SIZE as timelinePageSize,
  prControlClass as controlClass,
  prControlText as controlText,
} from "./prState";
import type { PrController } from "./prController";

export function createPrReviewChat(controller: PrController) {
  const {
    selectedPr, convSnapshot, submitPrMessage, convActionBusy, props, workspaceId, selectionIsCurrent,
    convActionError, diff, unresolvedThreads, convSelection, convDraft, convDraftAnchors,
    setConvDraft, setConvDraftAnchors, updateConvDraftAnchors, restoreConvDraft,
    composerFocusRequest, openDiffAnchor, convStream, loadOrCreatePrConversation,
  } = controller;

  const hasSnapshot = computed(() => !!convSnapshot());
  const sendPrompt = (prompt: string) => void submitPrMessage(prompt, false);
  const ReviewPrompts = () => (
    <View class="w-full gap-1.5">
      <Button accessibilityLabel="Review PR and draft line comments" embedded
        class="h-[30px] w-full flex-row items-center gap-2 rounded-md border border-dev-outline px-2 hover:bg-dev-glass-hover"
        disabled={convActionBusy() || props.instances.length === 0}
        onPress={() => sendPrompt("Review this pull request and draft inline comments for actionable findings.")}
      >
        <Icon name="right" size={11} /><Text class={controlText}>Review PR &amp; draft line comments</Text>
      </Button>
      <Button accessibilityLabel="Check unresolved comments" embedded
        class="h-[30px] w-full flex-row items-center gap-2 rounded-md border border-dev-outline px-2 hover:bg-dev-glass-hover"
        disabled={convActionBusy() || props.instances.length === 0}
        onPress={() => sendPrompt("Check the unresolved GitHub review threads and summarize what still needs attention.")}
      >
        <Icon name="right" size={11} /><Text class={controlText}>Check unresolved comments</Text>
      </Button>
    </View>
  );

  const renderChat = () => {
    const pr = selectedPr();
    if (!pr) return null;
    const scope = controller.reviewScope;

    const convActions = createConversationActions({
      scope: () => ({ workspaceId: workspaceId(), profileId: "", conversationId: convSnapshot()?.summary.conversationId }),
      prefix: "pr",
      onAfter: async () => {
        const active = convSnapshot();
        if (!active) return;
        const updated = await getConversationSnapshot({
          workspaceId: workspaceId(),
          profileId: "",
          conversationId: active.summary.conversationId,
          limit: timelinePageSize,
          beforeItemSeq: 0,
        });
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
        {hasSnapshot() ? (
          <WorkspaceConversation
            unreadAttemptId={props.unreadAttempt(convSnapshot()!.summary.conversationId)}
            onResultSeen={(attemptId) => props.onResultSeen(convSnapshot()!.summary.conversationId, attemptId)}
            snapshot={convSnapshot()!}
            workspaceId={workspaceId()}
            sidePane
            composerActions={<ReviewPrompts />}
            emptyState={(
              <View class="w-full max-w-[264px] items-center gap-2">
                <View class="h-8 w-8 items-center justify-center rounded-xl border border-dev-violet/35 bg-dev-card">
                  <Icon name="branch" size={17} color={token("dev-violet")} />
                </View>
                <Text class="text-center text-(length:--text-ui) font-semibold text-dev-foreground">PR #{pr.prNumber} AI Review Session</Text>
                <Text class="text-center text-xs leading-[18px] text-dev-muted">Summarize this pull request or ask below to review changes and draft inline comments.</Text>
                <Button embedded
                  accessibilityLabel="Summarize PR"
                  class="mt-2 h-7 w-full flex-row items-center justify-center gap-2 rounded-md border border-transparent bg-dev-row-selected hover:bg-dev-glass-hover"
                  disabled={convActionBusy() || props.instances.length === 0}
                  onPress={() => sendPrompt("Summarize this pull request, including its purpose, major changes, and relevant test or review risks.")}
                >
                  <Icon name="spark" size={12} color={token("dev-violet")} />
                  <Text class="text-xs font-medium text-dev-foreground">Summarize PR</Text>
                </Button>
                <ReviewPrompts />
                <Text class="mt-1 border-t border-dev-outline pt-2 font-mono text-(length:--text-meta) text-dev-muted">
                  {diff()?.files.length ?? 0} files · {unresolvedThreads().length} unresolved · {shortSha(pr.headOid)}
                </Text>
              </View>
            )}
            instances={[...props.instances]}
            selection={convSelection()}
            draftIdentity={convSnapshot()!.summary.conversationId}
            onRestoreDraft={(text, anchors) => restoreConvDraft(text, anchors)}
            onAddDraftAnchor={anchor => updateConvDraftAnchors(list =>
              list.length >= maxArtifactAnchors || duplicateAnchor(list, anchor) ? list : [...list, anchor])}
            onClearDraft={() => setConvDraftAnchors([])}
            draft={convDraft()}
            draftAnchors={convDraftAnchors()}
            composerFocusRequest={composerFocusRequest()}
            onOpenArtifactAnchor={openDiffAnchor}
            onRemoveArtifactAnchor={(anchor) =>
              updateConvDraftAnchors((prev) => prev.filter((item) => item !== anchor))
            }
            onOpenArtifact={(artifact) => props.onOpenArtifactRevision?.(artifact.artifactId, artifact.rev)}
            onOpenArtifactRevision={(id, rev) => props.onOpenArtifactRevision?.(id, rev)}
            onOpenWiki={props.onOpenWiki}
            onLoadEarlier={async () => {
              const firstSeq = convSnapshot()!.items[0]?.itemSeq ?? 0;
              if (!firstSeq) return;
              const earlier = await getConversationSnapshot({
                workspaceId: workspaceId(),
                profileId: "",
                conversationId: convSnapshot()!.summary.conversationId,
                limit: timelinePageSize,
                beforeItemSeq: firstSeq,
              });
              if (selectionIsCurrent(scope)) {
                convSnapshot.update((prev) => prev ? { ...prev, items: [...earlier.items, ...prev.items] } : earlier);
              }
            }}
            liveSteps={convStream.stepsFor(convSnapshot()!.summary.conversationId)}
            actionBusy={convActionBusy()}
            actionError={convActionError()}
            onDraft={(text) => setConvDraft(text)}
            onSubmit={(text) => void submitPrMessage(text)}
            onCompact={() => void submitPrMessage("/compact", false)}
            onSelectionChange={(selection) => convSelection.set(selection)}
            onStopBackgroundWork={(owner) => void convActions.stopBackgroundWork(owner)}
            onCancelAttempt={(attemptId) => void convActions.cancelAttempt(attemptId)}
            onCancelQueuedWork={(requestId, priorAttempts) => convActions.cancelQueuedWork(requestId, priorAttempts)}
            onRetryRequest={(requestId) => void convActions.retryRequest(requestId)}
            onResolveUncertain={(attemptId, resolution) => void convActions.resolveUncertain(attemptId, resolution)}
            onAnswerRequest={(requestId, decision, answerJson) => void convActions.answerRequest(requestId, decision, answerJson)}
          />
        ) : (
          <View class="flex-1 items-center justify-center gap-2 p-4">
            {convActionError() ? (
              <>
                <Text role="alert" class="text-center text-xs text-dev-error">{convActionError()}</Text>
                <Button accessibilityLabel="Retry review chat" embedded
                  class={controlClass}
                  onPress={() => {
                    convActionError.set("");
                    void loadOrCreatePrConversation(workspaceId(), pr);
                  }}
                >
                  <Text class={controlText}>Retry review chat</Text>
                </Button>
              </>
            ) : <Text class="text-xs text-dev-muted">Preparing PR review thread…</Text>}
          </View>
        )}
      </>
    );
  };

  return {
    renderChat,
  };
}
