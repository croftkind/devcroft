import { token, View, batch, openUrl } from "nsh";
import { Text, Input } from "../fontScale";
import type { DiffAnnotation } from "nsh/base";
import { Button } from "../../ui";
import { formatRelativeTime } from "../hostUtils";
import { Icon, IconButton } from "../workspaceUI";
import {
  formatLineLabel,
  prControlClass as controlClass,
  prControlText as controlText,
  prPrimaryClass as primaryClass,
  toGitHubSide,
} from "./prState";
import type { PrController } from "./prController";

export function createPrDiffAnnotations(controller: PrController) {
  const {
    selectedPr, selection, clearLineSelection, openDraftComposer, attachDiffAnchor, composer, draftBusy,
    composerBody, saveNewDraft, githubComments, threadActionBusy, replyingThreadKey, replyDraft,
    toggleThreadResolved, submitThreadReply, draftComments, queuedDraftIds, editingDraftId,
    editingDraftBody, saveEditedDraft, submittingReview, postSingleDraft, discardDraft,
  } = controller;

  const renderAnnotationCard = (ann: DiffAnnotation) => {
    const pr = selectedPr();
    if (ann.id === "selection") {
      const selected = selection();
      if (!selected) return <View />;
      const { path, range } = selected;
      return (
        <View accessibilityLabel="Selected diff lines" class="mx-2 my-1 flex-row flex-wrap items-center justify-end gap-1 rounded-md border border-dev-link/35 bg-dev-card px-2 py-1">
          <Text class="mr-auto font-mono text-(length:--text-meta) text-dev-link">
            Selected {formatLineLabel(toGitHubSide(range.side), range.startLine, range.endLine)}
          </Text>
          <Button embedded accessibilityLabel="Clear selected diff lines" onPress={clearLineSelection} class="h-6 items-center justify-center rounded px-1.5 hover:bg-dev-hover">
            <Text class={controlText}>Clear</Text>
          </Button>
          <Button embedded accessibilityLabel="Add draft comment on selected diff lines" onPress={() => openDraftComposer(selected)} class={controlClass}>
            <Icon name="edit" size={11} color={token("dev-secondary")} />
            <Text class={controlText}>Add line comment</Text>
          </Button>
          <Button embedded accessibilityLabel="Reference selected diff lines in chat" onPress={() => void attachDiffAnchor(path, range)} class={primaryClass}>
            <Icon name="clip" size={11} color={token("primary-foreground")} />
            <Text class="text-xs font-semibold text-primary-foreground">Reference in chat</Text>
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
        <View accessibilityLabel="Inline review comment composer" class="mx-2 my-1.5 gap-2 rounded-lg border border-dev-link/35 bg-dev-on-primary p-2.5">
          <View class="flex-row items-center justify-between gap-2">
            <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-(length:--text-meta) font-medium text-dev-link">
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
            class="min-h-[50px] rounded-md border border-dev-outline bg-dev-canvas px-2 py-1.5 text-xs text-dev-foreground placeholder:text-dev-caption"
          />
          <View class="flex-row items-center justify-end gap-1.5">
            <Button embedded
              accessibilityLabel="Cancel new draft comment"
              disabled={draftBusy()}
              class="h-6 items-center justify-center rounded px-1.5 hover:bg-dev-hover"
              onPress={() => batch(() => { composer.set(null); composerBody.set(""); })}
            >
              <Text class={controlText}>Cancel</Text>
            </Button>
            <Button embedded
              accessibilityLabel="Save draft comment"
              disabled={!composerBody().trim() || draftBusy()}
              onPress={() => void saveNewDraft()}
              class={primaryClass}
            >
              <Text class="text-xs font-semibold text-primary-foreground">Add Draft Comment</Text>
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
        <View class="mx-2 my-1.5 rounded-lg border border-dev-outline bg-dev-panel">
          <View class="flex-row flex-wrap items-center gap-1.5 border-b border-dev-outline px-2.5 py-1">
            <Text class="text-xs font-semibold text-dev-foreground">{root.author || "Reviewer"}</Text>
            {!isResolved && <Text class="font-mono text-(length:--text-meta) text-dev-caution">Unresolved</Text>}
            {isOutdated && (
              <Text class="rounded border border-dev-caution/35 bg-dev-caution/10 px-1.5 py-0.5 text-(length:--text-meta) text-dev-caution">Outdated</Text>
            )}
            {isResolved && (
              <Text class="rounded border border-dev-positive/35 bg-dev-positive/10 px-1.5 py-0.5 text-(length:--text-meta) text-dev-positive">Resolved</Text>
            )}
            {!!root.createdAtMs && <Text class="font-mono text-(length:--text-meta) text-dev-caption">{formatRelativeTime(root.createdAtMs)}</Text>}
            <View class="min-w-0 flex-1" />
            <Button embedded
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
              class="h-5 flex-row items-center gap-1 rounded px-1.5 hover:bg-dev-hover disabled:opacity-45"
            >
              <Text class="text-(length:--text-meta) text-dev-secondary">{isReplying ? "Cancel" : "Reply"}</Text>
            </Button>
            {!!threadId && (
              <Button embedded
                accessibilityLabel={isResolved ? "Unresolve review thread" : "Resolve review thread"}
                disabled={isBusy}
                onPress={() => void toggleThreadResolved(threadKey, threadId, !isResolved)}
                class="h-5 flex-row items-center gap-1 rounded border border-dev-outline px-1.5 hover:bg-dev-hover disabled:opacity-45"
              >
                <Icon name="check" size={10} color={isResolved ? token("dev-muted") : token("dev-positive")} />
                <Text class="text-(length:--text-meta) text-dev-body">
                  {isBusy ? "…" : isResolved ? "Unresolve" : "Resolve"}
                </Text>
              </Button>
            )}
            {!isOutdated && (
              <Button embedded
                accessibilityLabel={`Reference comment by ${root.author || "reviewer"}`}
                onPress={() => void attachDiffAnchor(root.filePath, { side: ann.side, startLine: root.line, endLine: root.line })}
                class="h-5 flex-row items-center gap-1 rounded px-1.5 hover:bg-dev-hover"
              >
                <Icon name="clip" size={11} color={token("dev-muted")} />
                <Text class="text-(length:--text-meta) text-dev-secondary">Ref</Text>
              </Button>
            )}
            {!!root.url && <IconButton label="Open comment on GitHub" icon="externalLink" iconSize={11} class="h-5 w-5" onPress={() => void openUrl(root.url).catch(() => {})} />}
          </View>
          {threadComments.map((comment, idx) => (
            <View class={idx > 0 ? "border-t border-dev-outline px-2.5 py-1.5" : "px-2.5 py-1.5"}>
              {idx > 0 && (
                <View class="mb-0.5 flex-row items-center gap-1.5">
                  <Text class="text-(length:--text-meta) font-semibold text-dev-body">{comment.author || "Reviewer"}</Text>
                  {!!comment.createdAtMs && <Text class="font-mono text-(length:--text-meta) text-dev-caption">{formatRelativeTime(comment.createdAtMs)}</Text>}
                </View>
              )}
              <Text class="text-xs leading-[18px] text-dev-body">{comment.body}</Text>
            </View>
          ))}
          {isReplying && (
            <View class="gap-1.5 border-t border-dev-outline px-2.5 py-2">
              <Input
                accessibilityLabel="Reply to review thread"
                multiline
                value={replyDraft()}
                onChange={({ value }) => replyDraft.set(value)}
                placeholder="Write a reply…"
                readonly={isBusy}
                class="h-14 rounded-md border border-dev-outline bg-dev-canvas p-2 text-xs text-dev-foreground placeholder:text-dev-caption"
              />
              <View class="flex-row items-center justify-end gap-1.5">
                <Button accessibilityLabel="Cancel" embedded
                  disabled={isBusy}
                  onPress={() => { replyingThreadKey.set(""); replyDraft.set(""); }}
                  class={controlClass}
                >
                  <Text class={controlText}>Cancel</Text>
                </Button>
                <Button embedded
                  accessibilityLabel="Send thread reply"
                  disabled={!replyDraft().trim() || isBusy}
                  onPress={() => void submitThreadReply(threadKey, threadId, root.commentId)}
                  class={primaryClass}
                >
                  <Text class="text-xs font-semibold text-primary-foreground">{isBusy ? "Sending…" : "Reply"}</Text>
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
          class="mx-2 my-1.5 rounded-md border border-l-2 border-dev-violet/35 border-l-dev-violet bg-dev-card"
        >
          <View class="flex-row flex-wrap items-center gap-1.5 border-b border-dev-violet/35 px-2.5 py-1">
            <Icon name="edit" size={11} color={token("dev-violet")} />
            <Text class="text-xs font-medium text-dev-violet">{isAgent ? "Agent draft" : "Your Draft"}</Text>
            <Text class="font-mono text-(length:--text-meta) text-dev-muted">{rangeLabel}</Text>
            {isQueued && !isSubmitting && (
              <Text class="rounded bg-dev-violet/10 px-1 font-mono text-(length:--text-meta) text-dev-violet">Queued for GitHub review</Text>
            )}
            {isOutdated && (
              <Text class="rounded border border-dev-caution/35 bg-dev-caution/10 px-1.5 py-0.5 text-(length:--text-meta) text-dev-caution">Outdated</Text>
            )}
            {isSubmitting && (
              <Text class="rounded border border-dev-link/35 bg-dev-link/10 px-1.5 py-0.5 text-(length:--text-meta) text-dev-link">Submitting…</Text>
            )}
          </View>

          {!!draft.submitError && (
            <Text role="alert" class="px-2.5 pt-1 text-xs text-dev-error">{draft.submitError}</Text>
          )}

          {isEditing ? (
            <View class="gap-1.5 p-2.5">
              <Input
                accessibilityLabel="Edit draft comment body"
                multiline
                value={editingDraftBody()}
                onChange={({ value }) => editingDraftBody.set(value)}
                class="min-h-[60px] rounded-md border border-dev-link/35 bg-dev-panel px-2 py-1.5 text-xs text-dev-foreground"
              />
              <View class="flex-row items-center justify-end gap-1.5">
                <Button accessibilityLabel="Cancel" embedded
                  class="h-6 items-center justify-center rounded border border-dev-outline px-2 hover:bg-dev-hover"
                  onPress={() => { editingDraftId.set(""); editingDraftBody.set(""); }}
                >
                  <Text class="text-xs text-dev-secondary">Cancel</Text>
                </Button>
                <Button embedded
                  accessibilityLabel="Save edited draft"
                  disabled={!editingDraftBody().trim() || draftBusy()}
                  class="h-6 items-center justify-center rounded bg-dev-link px-2.5 hover:bg-dev-link"
                  onPress={() => void saveEditedDraft(draft)}
                >
                  <Text class="text-xs font-medium text-dev-foreground">Save</Text>
                </Button>
              </View>
            </View>
          ) : (
            <Text class="px-2.5 py-1.5 text-xs leading-[18px] text-dev-foreground">{draft.body}</Text>
          )}
          {!isEditing && !isSubmitting && (
            <View class="flex-row flex-wrap items-center gap-1 border-t border-dev-violet/35 px-2.5 py-1">
              <Button embedded
                accessibilityLabel={`Edit draft ${draft.draftId}`}
                class="h-6 items-center justify-center rounded border border-dev-outline px-1.5 hover:bg-dev-hover"
                onPress={() => { editingDraftId.set(draft.draftId); editingDraftBody.set(draft.body); }}
              >
                <Text class={controlText}>Edit</Text>
              </Button>
              <Button embedded
                accessibilityLabel={isQueued ? `Unqueue draft ${draft.draftId}` : `Queue draft ${draft.draftId}`}
                selected={isQueued}
                class="h-6 items-center justify-center rounded border border-dev-outline px-1.5 hover:bg-dev-hover selected:border-dev-violet/35 selected:bg-dev-violet/10"
                onPress={() => queuedDraftIds.update((prev) => ({ ...prev, [draft.draftId]: !prev[draft.draftId] }))}
              >
                <Text class={isQueued ? "text-xs text-dev-violet" : controlText}>{isQueued ? "Unqueue" : "Queue"}</Text>
              </Button>
              <View class="min-w-0 flex-1" />
              <Button embedded
                accessibilityLabel={`Post draft ${draft.draftId} now`}
                disabled={submittingReview() || isOutdated}
                class="h-6 items-center justify-center rounded border border-dev-positive/35 bg-dev-positive/10 px-1.5 hover:bg-dev-positive/20 disabled:opacity-50"
                onPress={() => void postSingleDraft(draft)}
              >
                <Text class="text-xs text-dev-positive">Post to GitHub</Text>
              </Button>
              <Button embedded
                accessibilityLabel={`Discard draft ${draft.draftId}`}
                disabled={draftBusy()}
                class="h-6 items-center justify-center rounded px-1.5 hover:bg-dev-negative/20 disabled:opacity-50"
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

  return {
    renderAnnotationCard,
  };
}
