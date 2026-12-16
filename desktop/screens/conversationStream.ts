import { batch, host, signal, type Signal } from "nsh";
import { ThreadHost, type EventEnvelopeDto } from "devcroft-next/native";
import { nextCommandId } from "./hostUtils";

export const CONVERSATION_LIFECYCLE_EVENTS = new Set<string>([
  "attempt_started",
  "attempt_running",
  "attempt_background_running",
  "background_tasks_updated",
  "attempt_acknowledged",
  "attempt_cancelling",
  "attempt_settled",
  "attempt_uncertain",
  "attempt_uncertain_resolved",
  "timeline_item_added",
  "runtime_request_created",
  "runtime_request_answered",
  "work_request_enqueued",
  "work_request_retried",
]);

export const TURN_END_EVENTS = new Set<string>([
  "attempt_background_running",
  "attempt_settled",
  "attempt_uncertain",
  "attempt_uncertain_resolved",
]);

export function parseEventPayload(raw: string): Record<string, unknown> {
  if (!raw) return {};
  try {
    const parsed: unknown = JSON.parse(raw);
    return parsed && typeof parsed === "object" && !Array.isArray(parsed)
      ? (parsed as Record<string, unknown>)
      : {};
  } catch {
    return {};
  }
}

export function payloadString(payload: Record<string, unknown>, key: string): string {
  return typeof payload[key] === "string" ? payload[key] : "";
}

export function parseTextDelta(
  payload: Record<string, unknown>,
): { conversationId: string; text: string } | null {
  const conversationId = payloadString(payload, "conversation_id");
  const text = payloadString(payload, "text");
  if (!conversationId || !text) return null;
  return { conversationId, text };
}

export function parseToolActivity(
  payload: Record<string, unknown>,
): { conversationId: string; summary: string } | null {
  const conversationId = payloadString(payload, "conversation_id");
  const summary = payloadString(payload, "summary");
  if (!conversationId || !summary) return null;
  return { conversationId, summary };
}

export function listenHostEvents(onEvent: (env: EventEnvelopeDto) => void): () => void {
  try {
    return host.on("devcroft:event", (payload: unknown) => {
      if (payload && typeof payload === "object") {
        onEvent(payload as EventEnvelopeDto);
      }
    });
  } catch {
    return () => {};
  }
}

export type StreamingBuffers = {
  streamingByConv: Signal<Record<string, string>>;
  toolActivityByConv: Signal<Record<string, string>>;
  pushTextDelta: (conversationId: string, text: string) => void;
  setToolActivity: (conversationId: string, summary: string) => void;
  clearConversation: (conversationId: string) => void;
  resetAll: () => void;
  textFor: (conversationId: string) => string;
  toolFor: (conversationId: string) => string;
  dispose: () => void;
};

export function createStreamingBuffers(): StreamingBuffers {
  const streamingByConv = signal<Record<string, string>>({});
  const toolActivityByConv = signal<Record<string, string>>({});
  const pendingText = new Map<string, string>();
  let textFrame: number | undefined;

  const flushPendingText = () => {
    textFrame = undefined;
    if (!pendingText.size) return;
    streamingByConv.update((previous) => {
      const next = { ...previous };
      for (const [id, delta] of pendingText) {
        next[id] = (previous[id] ?? "") + delta;
      }
      return next;
    });
    pendingText.clear();
  };

  const dispose = () => {
    if (textFrame !== undefined && typeof cancelAnimationFrame === "function") {
      cancelAnimationFrame(textFrame);
    }
    textFrame = undefined;
  };

  return {
    streamingByConv,
    toolActivityByConv,
    pushTextDelta: (conversationId: string, text: string) => {
      if (!conversationId || !text) return;
      pendingText.set(conversationId, (pendingText.get(conversationId) ?? "") + text);
      if (typeof requestAnimationFrame === "function") {
        textFrame ??= requestAnimationFrame(flushPendingText);
      } else {
        flushPendingText();
      }
    },
    setToolActivity: (conversationId: string, summary: string) => {
      if (!conversationId) return;
      toolActivityByConv.update((prev) => ({
        ...prev,
        [conversationId]: summary,
      }));
    },
    clearConversation: (conversationId: string) => {
      if (!conversationId) return;
      pendingText.delete(conversationId);
      batch(() => {
        streamingByConv.update((prev) => ({ ...prev, [conversationId]: "" }));
        toolActivityByConv.update((prev) => ({ ...prev, [conversationId]: "" }));
      });
    },
    resetAll: () => {
      dispose();
      pendingText.clear();
      batch(() => {
        streamingByConv.set({});
        toolActivityByConv.set({});
      });
    },
    textFor: (conversationId: string): string =>
      conversationId ? (streamingByConv()[conversationId] ?? "") : "",
    toolFor: (conversationId: string): string =>
      conversationId ? (toolActivityByConv()[conversationId] ?? "") : "",
    dispose,
  };
}

export type ConversationActionKind = "cancel" | "retry" | "resolve" | "answer";

export type ConversationActionScope = {
  workspaceId: string;
  profileId: string;
  conversationId?: string;
  sessionId?: string;
};

export type ConversationActionsOptions = {
  scope: () => ConversationActionScope;
  prefix: string;
  onAfter?: (action: ConversationActionKind, scope: ConversationActionScope) => Promise<void> | void;
  onError: (msg: string, scope: ConversationActionScope) => void;
  setBusy?: (busy: boolean) => void;
  isBusy?: () => boolean;
  isCurrent?: () => boolean;
  resolveNote?: string;
};

export type ConversationActions = {
  stopBackgroundWork: (ownerAttemptId: string) => Promise<void>;
  cancelAttempt: (attemptId: string) => Promise<void>;
  retryRequest: (requestId: string) => Promise<void>;
  resolveUncertain: (attemptId: string, resolution: string) => Promise<void>;
  answerRequest: (runtimeRequestId: string, decision: string, answerJson: string) => Promise<void>;
};

export function createConversationActions(opts: ConversationActionsOptions): ConversationActions {
  const run = async (
    action: ConversationActionKind,
    id: string,
    call: (scope: ConversationActionScope) => Promise<unknown>,
  ) => {
    if (opts.isBusy?.()) return;
    const scope = opts.scope();
    if ((!scope.workspaceId && !scope.profileId) || !id) return;
    const isCurrent = opts.isCurrent ?? (() => true);
    opts.setBusy?.(true);
    opts.onError("", scope);
    try {
      await call(scope);
      if (isCurrent()) {
        await opts.onAfter?.(action, scope);
      }
    } catch (error) {
      if (isCurrent()) {
        opts.onError(String(error), scope);
      }
    } finally {
      if (isCurrent()) {
        opts.setBusy?.(false);
      }
    }
  };

  return {
    stopBackgroundWork: (ownerAttemptId) =>
      run("cancel", ownerAttemptId, ({ workspaceId, profileId }) =>
        ThreadHost.stopBackgroundWork(nextCommandId(`${opts.prefix}-stop`), workspaceId, profileId, ownerAttemptId),
      ),
    cancelAttempt: (attemptId: string) =>
      run("cancel", attemptId, ({ workspaceId, profileId }) =>
        ThreadHost.cancelAttempt(nextCommandId(`${opts.prefix}-cancel`), workspaceId, profileId, attemptId),
      ),
    retryRequest: (requestId: string) =>
      run("retry", requestId, ({ workspaceId, profileId }) =>
        ThreadHost.retryAttempt(nextCommandId(`${opts.prefix}-retry`), workspaceId, profileId, requestId),
      ),
    resolveUncertain: (attemptId: string, resolution: string) =>
      run("resolve", attemptId, ({ workspaceId, profileId }) =>
        ThreadHost.resolveUncertainAttempt(
          nextCommandId(`${opts.prefix}-resolve`),
          workspaceId,
          profileId,
          attemptId,
          resolution,
          opts.resolveNote ?? "",
        ),
      ),
    answerRequest: (runtimeRequestId: string, decision: string, answerJson: string) =>
      run("answer", runtimeRequestId, ({ workspaceId, profileId }) =>
        ThreadHost.answerRequest(
          nextCommandId(`${opts.prefix}-answer`),
          workspaceId,
          profileId,
          runtimeRequestId,
          decision,
          answerJson,
        ),
      ),
  };
}
