import { batch, computed, effect, signal, untracked } from "nsh";
import {
  enqueueScopeKey,
  invalidateEnqueueReceiptByCommandId,
  queuedCancellation,
  getConversationSnapshot,
} from "../conversationStream";
import type { WorkRequestDto } from "devcroft/native";
import { parseMessageAnchors, type MessageAnchor } from "../artifactAnchors";
import type { WorkspaceConversationProps } from "./conversationController";

type Edit = {
  requestId: string;
  scopeKey: string;
  commandId: string;
  text: string;
  anchors: MessageAnchor[];
  priorAttempts: number;
  revision: number;
  state: "waiting" | "uncertain" | "confirmed" | "recover";
};

// The cancellation belongs to the conversation. Views can disappear while the
// host is processing it, or a different pane can mount the same conversation.
const edits = signal<Record<string, Edit>>({});
function update(key: string, edit?: Edit) {
  edits.update(all => {
    const next = { ...all };
    if (edit) next[key] = edit;
    else delete next[key];
    return next;
  });
}

export function queuedEdits(props: WorkspaceConversationProps, focus: () => void) {
  const key = () => JSON.stringify([props.workspaceId, props.snapshot?.summary.conversationId]);
  const current = computed(() => edits()[key()]);
  const occupied = () => !!props.draft || props.draftAnchors.length > 0;
  const changeText = (text: string) => {
    const edit = current();
    batch(() => {
      if (edit && text !== props.draft) update(key(), { ...edit, revision: edit.revision + 1 });
      props.onDraft(text);
    });
  };

  const restore = () => {
    const edit = current();
    if (!edit || occupied() || (edit.state !== "confirmed" && edit.state !== "recover") || !props.onRestoreDraft) return;
    batch(() => {
      update(key());
      props.onRestoreDraft!(edit.text, edit.anchors);
    });
    focus();
  };

  function finish(origin: string, id: string, confirmed: boolean | undefined) {
    const edit = edits()[origin];
    if (edit?.requestId !== id || (edit.state !== "waiting" && edit.state !== "uncertain")) return;
    if (confirmed === true && edit.commandId) {
      invalidateEnqueueReceiptByCommandId(edit.scopeKey, edit.commandId);
    }
    update(origin, confirmed === false ? undefined : { ...edit, state: confirmed ? "confirmed" : "uncertain" });
  }

  async function check() {
    const edit = current();
    const summary = props.snapshot?.summary;
    if (edit?.state !== "uncertain" || !summary) return;
    const origin = key();
    try {
      const snapshot = await getConversationSnapshot({
        workspaceId: props.workspaceId,
        profileId: summary.profileId,
        conversationId: summary.conversationId,
        limit: 1,
        beforeItemSeq: 0,
      });
      const status = queuedCancellation(snapshot, edit.requestId, edit.priorAttempts);
      if (status !== undefined) {
        finish(origin, edit.requestId, status);
        return;
      }
      const req = snapshot.workRequests.find(r => r.requestId === edit.requestId);
      if (req?.status === "queued" && props.onCancelQueuedWork) {
        const retried = await props.onCancelQueuedWork(edit.requestId, edit.priorAttempts);
        finish(origin, edit.requestId, retried);
      }
    } catch { /* Keep the edit recoverable while the host is offline. */ }
  }

  // Synchronize the mounted composer with the outstanding host operation.
  // Remember even a change followed by a clear before cancellation completes.
  effect(() => {
    const edit = current();
    if (!edit || props.inactive) return;
    const changed = occupied();
    if (edit.state === "waiting" || edit.state === "uncertain") {
      if (changed && !edit.revision) untracked(() => update(key(), { ...edit, revision: 1 }));
      if (edit.state === "uncertain" && props.snapshot) {
        const request = props.snapshot.workRequests.find(r => r.requestId === edit.requestId);
        if (request && request.status !== "queued") {
          const cancelled = queuedCancellation(props.snapshot, edit.requestId, edit.priorAttempts);
          untracked(() => finish(key(), edit.requestId, cancelled));
        }
      }
    } else if (edit.state === "confirmed") {
      if (changed || edit.revision) untracked(() => update(key(), { ...edit, state: "recover" }));
      else untracked(restore);
    }
  });

  async function begin(req: WorkRequestDto) {
    if (current() || occupied() || !props.onRestoreDraft || !props.onCancelQueuedWork) return false;
    const origin = key();
    const scopeKey = enqueueScopeKey(
      props.workspaceId,
      props.snapshot?.summary.profileId ?? "",
      req.conversationId || props.snapshot?.summary.conversationId || "",
    );
    const priorAttempts = (props.snapshot?.attempts ?? []).filter(a => a.requestId === req.requestId).length;
    const anchors = parseMessageAnchors(req.anchorsJson).map((anchor, index) =>
      anchor.kind === "file_attachment" ? { ...anchor, legacyRequestId: req.requestId, legacyIndex: index } : anchor);
    update(origin, {
      requestId: req.requestId,
      scopeKey,
      commandId: req.commandId,
      text: req.prompt,
      anchors,
      priorAttempts,
      revision: 0,
      state: "waiting",
    });
    const confirmed = await props.onCancelQueuedWork(req.requestId, priorAttempts);
    finish(origin, req.requestId, confirmed);
    return confirmed;
  }
  return {
    begin, restore, occupied, check, changeText,
    pending: () => !!current(),
    editing: () => current()?.state === "waiting",
    uncertain: () => current()?.state === "uncertain",
    recoverable: () => current()?.state === "recover",
  };
}
