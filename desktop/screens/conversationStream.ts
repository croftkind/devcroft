import { batch, host, signal, type Signal } from "nsh";
import { ThreadHost, type EventEnvelopeDto } from "devcroft/native";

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
  "work_request_cancelled",
]);

export const TURN_END_EVENTS = new Set<string>([
  "attempt_background_running",
  "attempt_settled",
  "attempt_uncertain",
  "attempt_uncertain_resolved",
]);

export type ToolCallKind =
  | "shell"
  | "read"
  | "edit"
  | "search"
  | "mcp"
  | "web"
  | "subagent"
  | "other";

export type ToolCallStatus = "running" | "completed" | "failed" | "cancelled";

export type ThoughtStep = {
  type: "thought";
  id: string;
  text: string;
  started_at_ms: number;
  completed_at_ms?: number;
};

export type CommentaryStep = {
  type: "commentary";
  id: string;
  text: string;
  started_at_ms: number;
  completed_at_ms?: number;
};

export type ToolCallStep = {
  type: "tool_call";
  tool_call_id: string;
  kind: ToolCallKind;
  title: string;
  target: string;
  status: ToolCallStatus;
  started_at_ms: number;
  completed_at_ms?: number;
  exit_code?: number;
  output?: string;
};

export type TurnStep = ThoughtStep | CommentaryStep | ToolCallStep;

export type ToolCallStreamEvent = {
  conversationId: string;
  phase: "started" | "updated" | "finished";
  toolCallId: string;
  kind?: ToolCallKind;
  title?: string;
  target?: string;
  detail?: string;
  status?: ToolCallStatus;
  exitCode?: number;
  output?: string;
  timestampMs: number;
};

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

function payloadNumber(payload: Record<string, unknown>, key: string): number | undefined {
  return typeof payload[key] === "number" && Number.isFinite(payload[key])
    ? (payload[key] as number)
    : undefined;
}

const VALID_TOOL_KINDS = new Set<string>([
  "shell",
  "read",
  "edit",
  "search",
  "mcp",
  "web",
  "subagent",
  "other",
]);

const VALID_TOOL_STATUSES = new Set<string>([
  "running",
  "completed",
  "failed",
  "cancelled",
]);

function normalizeToolKind(raw: unknown): ToolCallKind {
  return typeof raw === "string" && VALID_TOOL_KINDS.has(raw)
    ? (raw as ToolCallKind)
    : "other";
}

function normalizeToolStatus(raw: unknown): ToolCallStatus {
  return typeof raw === "string" && VALID_TOOL_STATUSES.has(raw)
    ? (raw as ToolCallStatus)
    : "running";
}

export function parseTurnSteps(raw: unknown): TurnStep[] {
  let list: unknown = raw;
  if (typeof raw === "string") {
    const trimmed = raw.trim();
    if (!trimmed) return [];
    try {
      list = JSON.parse(trimmed);
    } catch {
      return [];
    }
  }
  if (!Array.isArray(list)) return [];
  const steps: TurnStep[] = [];
  for (const entry of list) {
    if (!entry || typeof entry !== "object" || Array.isArray(entry)) continue;
    const rec = entry as Record<string, unknown>;
    const type = rec.type;
    const startedAt = typeof rec.started_at_ms === "number" ? rec.started_at_ms : 0;
    const completedAt = typeof rec.completed_at_ms === "number" ? rec.completed_at_ms : undefined;
    if (type === "thought" && typeof rec.text === "string") {
      steps.push({
        type: "thought",
        id: typeof rec.id === "string" && rec.id ? rec.id : `thought-${steps.length + 1}`,
        text: rec.text,
        started_at_ms: startedAt,
        completed_at_ms: completedAt,
      });
    } else if (type === "commentary" && typeof rec.text === "string") {
      steps.push({
        type: "commentary",
        id: typeof rec.id === "string" && rec.id ? rec.id : `commentary-${steps.length + 1}`,
        text: rec.text,
        started_at_ms: startedAt,
        completed_at_ms: completedAt,
      });
    } else if (type === "tool_call" && typeof rec.tool_call_id === "string") {
      steps.push({
        type: "tool_call",
        tool_call_id: rec.tool_call_id,
        kind: normalizeToolKind(rec.kind),
        title: typeof rec.title === "string" ? rec.title : "Tool call",
        target: typeof rec.target === "string" ? rec.target : "",
        status: normalizeToolStatus(rec.status),
        started_at_ms: startedAt,
        completed_at_ms: completedAt,
        exit_code: typeof rec.exit_code === "number" ? rec.exit_code : undefined,
        output: typeof rec.output === "string" ? rec.output : undefined,
      });
    }
  }
  return steps;
}

export function parseTextDelta(
  payload: Record<string, unknown>,
): { conversationId: string; text: string; timestampMs: number } | null {
  const conversationId = payloadString(payload, "conversation_id");
  const text = payloadString(payload, "text");
  if (!conversationId || !text) return null;
  return {
    conversationId,
    text,
    timestampMs: payloadNumber(payload, "timestamp_ms") ?? Date.now(),
  };
}

export function parseToolCallEvent(
  payload: Record<string, unknown>,
): ToolCallStreamEvent | null {
  const conversationId = payloadString(payload, "conversation_id");
  const toolCallId = payloadString(payload, "tool_call_id");
  const phase = payloadString(payload, "phase");
  if (!conversationId || !toolCallId) return null;
  if (phase !== "started" && phase !== "updated" && phase !== "finished") return null;
  return {
    conversationId,
    phase,
    toolCallId,
    kind: payload.kind !== undefined ? normalizeToolKind(payload.kind) : undefined,
    title: typeof payload.title === "string" ? payload.title : undefined,
    target: typeof payload.target === "string" ? payload.target : undefined,
    detail: typeof payload.detail === "string" ? payload.detail : undefined,
    status: payload.status !== undefined ? normalizeToolStatus(payload.status) : undefined,
    exitCode: payloadNumber(payload, "exit_code"),
    output: typeof payload.output === "string" ? payload.output : undefined,
    timestampMs: payloadNumber(payload, "timestamp_ms") ?? Date.now(),
  };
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

const MAX_THOUGHT_CHARS = 8000;
const MAX_TOOL_OUTPUT_CHARS = 4000;

function closeOpenNarrative(steps: TurnStep[], now: number): TurnStep[] {
  if (steps.length === 0) return steps;
  const last = steps[steps.length - 1];
  if ((last.type === "thought" || last.type === "commentary") && last.completed_at_ms === undefined) {
    return [...steps.slice(0, -1), { ...last, completed_at_ms: now }];
  }
  return steps;
}

function appendThoughtToSteps(steps: TurnStep[], delta: string, now: number): TurnStep[] {
  if (!delta) return steps;
  const last = steps[steps.length - 1];
  if (last && last.type === "thought" && last.completed_at_ms === undefined) {
    const remaining = Math.max(0, MAX_THOUGHT_CHARS - last.text.length);
    if (remaining === 0) return steps;
    return [
      ...steps.slice(0, -1),
      { ...last, text: last.text + delta.slice(0, remaining) },
    ];
  }
  const closed = closeOpenNarrative(steps, now);
  return [
    ...closed,
    {
      type: "thought",
      id: `thought-${closed.length + 1}`,
      text: delta.slice(0, MAX_THOUGHT_CHARS),
      started_at_ms: now,
    },
  ];
}

function appendTextToSteps(steps: TurnStep[], delta: string, now: number): TurnStep[] {
  if (!delta) return steps;
  const last = steps[steps.length - 1];
  if (last && last.type === "commentary" && last.completed_at_ms === undefined) {
    return [...steps.slice(0, -1), { ...last, text: last.text + delta }];
  }
  const closed = closeOpenNarrative(steps, now);
  const cleaned = delta.replace(/^\n+/, "");
  if (!cleaned) return closed;
  return [
    ...closed,
    {
      type: "commentary",
      id: `commentary-${closed.length + 1}`,
      text: cleaned,
      started_at_ms: now,
    },
  ];
}

function applyToolCallToSteps(steps: TurnStep[], event: ToolCallStreamEvent): TurnStep[] {
  const now = event.timestampMs;
  if (event.phase === "started") {
    const closed = closeOpenNarrative(steps, now);
    const existingIdx = closed.findLastIndex(
      (s) => s.type === "tool_call" && s.tool_call_id === event.toolCallId,
    );
    if (existingIdx >= 0) {
      const prev = closed[existingIdx] as ToolCallStep;
      const updated: ToolCallStep = {
        ...prev,
        kind: event.kind ?? prev.kind,
        title: event.title || prev.title,
        target: event.target || prev.target,
        status: "running",
      };
      return [...closed.slice(0, existingIdx), updated, ...closed.slice(existingIdx + 1)];
    }
    return [
      ...closed,
      {
        type: "tool_call",
        tool_call_id: event.toolCallId,
        kind: event.kind ?? "other",
        title: event.title || "Tool call",
        target: event.target || "",
        status: "running",
        started_at_ms: now,
      },
    ];
  }

  const idx = steps.findLastIndex(
    (s) => s.type === "tool_call" && s.tool_call_id === event.toolCallId,
  );
  if (idx < 0) return steps;
  const prev = steps[idx] as ToolCallStep;
  if (event.phase === "updated") {
    const updated: ToolCallStep = {
      ...prev,
      title: event.title || prev.title,
      target: event.target || prev.target,
      output: event.detail ? event.detail.slice(0, MAX_TOOL_OUTPUT_CHARS) : prev.output,
    };
    return [...steps.slice(0, idx), updated, ...steps.slice(idx + 1)];
  }
  const finished: ToolCallStep = {
    ...prev,
    status: event.status ?? "completed",
    completed_at_ms: now,
    exit_code: event.exitCode !== undefined ? event.exitCode : prev.exit_code,
    output: event.output ? event.output.slice(0, MAX_TOOL_OUTPUT_CHARS) : prev.output,
  };
  return [...steps.slice(0, idx), finished, ...steps.slice(idx + 1)];
}

export type StreamingBuffers = {
  stepsByConv: Signal<Record<string, TurnStep[]>>;
  pushThoughtDelta: (conversationId: string, text: string, timestampMs?: number) => void;
  pushTextDelta: (conversationId: string, text: string, timestampMs?: number) => void;
  applyToolCall: (event: ToolCallStreamEvent) => void;
  hydrateFromSnapshot: (conversationId: string, liveTraceJson: string, hasActiveAttempt: boolean) => void;
  clearConversation: (conversationId: string) => void;
  resetAll: () => void;
  stepsFor: (conversationId: string) => TurnStep[];
  dispose: () => void;
};

/** Persisted events replay from the snapshot cursor. Live deltas have seq=0,
 * so use one transport per subscription, preserving repeated identical tokens. */
export function createEventCursor(afterSeq: number) {
  let lastSeq = afterSeq;
  let liveSource: "host" | "subscription" | undefined;
  return (seq: number, source: "host" | "subscription") => {
    if (seq === 0) {
      liveSource ??= source;
      return liveSource === source;
    }
    if (seq <= lastSeq) return false;
    lastSeq = seq;
    return true;
  };
}

export function routeStreamEvent(
  stream: StreamingBuffers,
  kind: string,
  payload: Record<string, unknown>,
  conversationId?: string,
  onTool?: (tool: ToolCallStreamEvent) => void,
): boolean {
  if (kind === "text_delta" || kind === "thought_delta") {
    const delta = parseTextDelta(payload);
    if (delta && (conversationId === undefined || conversationId === delta.conversationId)) {
      const push = kind === "text_delta" ? stream.pushTextDelta : stream.pushThoughtDelta;
      push(delta.conversationId, delta.text, delta.timestampMs);
    }
    return true;
  }
  if (kind !== "tool_call") return false;
  const tool = parseToolCallEvent(payload);
  if (tool && (conversationId === undefined || conversationId === tool.conversationId)) {
    stream.applyToolCall(tool);
    onTool?.(tool);
  }
  return true;
}

export function createStreamingBuffers(): StreamingBuffers {
  const stepsByConv = signal<Record<string, TurnStep[]>>({});
  const pendingDeltas = new Map<string, Array<{ kind: "text" | "thought"; text: string; ts: number }>>();
  let deltaFrame: number | undefined;

  const flushPendingDeltas = () => {
    deltaFrame = undefined;
    if (!pendingDeltas.size) return;
    stepsByConv.update((previous) => {
      const next = { ...previous };
      for (const [id, list] of pendingDeltas) {
        let steps = next[id] ?? [];
        for (const item of list) {
          steps = item.kind === "thought"
            ? appendThoughtToSteps(steps, item.text, item.ts)
            : appendTextToSteps(steps, item.text, item.ts);
        }
        next[id] = steps;
      }
      return next;
    });
    pendingDeltas.clear();
  };

  const enqueueDelta = (conversationId: string, kind: "text" | "thought", text: string, ts: number) => {
    if (!conversationId || !text) return;
    const queue = pendingDeltas.get(conversationId) ?? [];
    const last = queue[queue.length - 1];
    if (last && last.kind === kind) {
      last.text += text;
    } else {
      queue.push({ kind, text, ts });
    }
    pendingDeltas.set(conversationId, queue);
    if (typeof requestAnimationFrame === "function") {
      deltaFrame ??= requestAnimationFrame(flushPendingDeltas);
    } else {
      flushPendingDeltas();
    }
  };

  const dispose = () => {
    pendingDeltas.clear();
    if (deltaFrame !== undefined && typeof cancelAnimationFrame === "function") {
      cancelAnimationFrame(deltaFrame);
    }
    deltaFrame = undefined;
  };

  return {
    stepsByConv,
    pushThoughtDelta: (conversationId, text, timestampMs = Date.now()) => {
      enqueueDelta(conversationId, "thought", text, timestampMs);
    },
    pushTextDelta: (conversationId, text, timestampMs = Date.now()) => {
      enqueueDelta(conversationId, "text", text, timestampMs);
    },
    applyToolCall: (event) => {
      if (!event.conversationId) return;
      flushPendingDeltas();
      stepsByConv.update((prev) => ({
        ...prev,
        [event.conversationId]: applyToolCallToSteps(prev[event.conversationId] ?? [], event),
      }));
    },
    hydrateFromSnapshot: (conversationId, liveTraceJson, hasActiveAttempt) => {
      if (!conversationId) return;
      if (!hasActiveAttempt) {
        pendingDeltas.delete(conversationId);
        stepsByConv.update((prev) => (prev[conversationId]?.length ? { ...prev, [conversationId]: [] } : prev));
        return;
      }
      const parsed = parseTurnSteps(liveTraceJson);
      if (parsed.length === 0) return;
      pendingDeltas.delete(conversationId);
      stepsByConv.update((prev) => ({ ...prev, [conversationId]: parsed }));
    },
    clearConversation: (conversationId) => {
      if (!conversationId) return;
      pendingDeltas.delete(conversationId);
      batch(() => {
        stepsByConv.update((prev) => ({ ...prev, [conversationId]: [] }));
      });
    },
    resetAll: () => {
      dispose();
      stepsByConv.set({});
    },
    stepsFor: (conversationId) => (conversationId ? (stepsByConv()[conversationId] ?? []) : []),
    dispose,
  };
}

export type EnqueueReceipt = {
  commandId: string;
  expectedRevision?: number;
};

const enqueueReceiptsByScope = new Map<string, Map<string, EnqueueReceipt>>();

export function enqueueScopeKey(workspaceId: string, profileId: string, conversationId: string) {
  return JSON.stringify([workspaceId, workspaceId ? "" : profileId, conversationId]);
}

// Reconcile before view-specific freshness checks. A cancellation can commit
// after a lost response, even after the initiating composer has unmounted.
export async function getConversationSnapshot(input: import("devcroft/native").ThreadGetConversationInput) {
  const snapshot = await ThreadHost.getConversation(input);
  const scope = enqueueScopeKey(input.workspaceId, input.profileId || snapshot.summary.profileId, input.conversationId);
  const receipts = enqueueReceiptsByScope.get(scope);
  if (receipts) {
    const cancelled = new Set(snapshot.workRequests
      .filter(request => request.status === "cancelled" && request.cancelledWhileQueued === true)
      .map(request => request.commandId));
    for (const [key, receipt] of receipts) {
      if (cancelled.has(receipt.commandId)) clearEnqueueReceipt(scope, key);
    }
  }
  return snapshot;
}

export function getOrCreateEnqueueReceipt(
  scopeKey: string,
  payloadKey: string,
  create: () => EnqueueReceipt,
): EnqueueReceipt {
  let bucket = enqueueReceiptsByScope.get(scopeKey);
  if (!bucket) {
    bucket = new Map();
    enqueueReceiptsByScope.set(scopeKey, bucket);
  }
  const existing = bucket.get(payloadKey);
  if (existing) return existing;
  const created = create();
  bucket.set(payloadKey, created);
  return created;
}

export class QueuedMessageCancelled extends Error {
  constructor() {
    super("This queued message was cancelled. Send again to submit your draft.");
  }
}

// A replay can confirm cancellation before the corresponding snapshot arrives.
// Retire only this command, and let the composer keep its draft on cancellation.
export async function enqueueWithReceipt(scopeKey: string, input: import("devcroft/native").ThreadEnqueueWorkInput) {
  const result = await ThreadHost.enqueueWork(input);
  invalidateEnqueueReceiptByCommandId(scopeKey, input.commandId);
  const request = result.workRequest;
  if (request?.status === "cancelled" && request.cancelledWhileQueued) {
    throw new QueuedMessageCancelled();
  }
}

export function clearEnqueueReceipt(scopeKey: string, payloadKey: string) {
  const bucket = enqueueReceiptsByScope.get(scopeKey);
  if (!bucket) return;
  bucket.delete(payloadKey);
  if (bucket.size === 0) enqueueReceiptsByScope.delete(scopeKey);
}

export function invalidateEnqueueReceiptByCommandId(scopeKey: string, commandId?: string) {
  if (!commandId) return;
  const bucket = enqueueReceiptsByScope.get(scopeKey);
  if (!bucket) return;
  for (const [payloadKey, receipt] of bucket.entries()) {
    if (receipt.commandId === commandId) {
      bucket.delete(payloadKey);
    }
  }
  if (bucket.size === 0) enqueueReceiptsByScope.delete(scopeKey);
}

export type ConversationActionKind = "cancel" | "cancel_queued" | "retry" | "resolve" | "answer";

export type ConversationActionScope = {
  workspaceId: string;
  profileId: string;
  conversationId?: string;
  sessionId?: string;
};

export type ConversationActionsOptions = {
  scope: () => ConversationActionScope;
  prefix: string;
  onAfter?: (
    action: ConversationActionKind,
    scope: ConversationActionScope,
  ) => Promise<void> | void;
  onError: (msg: string, scope: ConversationActionScope) => void;
  setBusy?: (busy: boolean) => void;
  isBusy?: () => boolean;
  isCurrent?: () => boolean;
  resolveNote?: string;
};

export type ConversationActions = {
  stopBackgroundWork: (ownerAttemptId: string) => Promise<boolean>;
  cancelAttempt: (attemptId: string) => Promise<boolean>;
  cancelQueuedWork: (requestId: string, priorAttempts?: number) => Promise<boolean | undefined>;
  retryRequest: (requestId: string) => Promise<boolean>;
  resolveUncertain: (attemptId: string, resolution: string) => Promise<boolean>;
  answerRequest: (runtimeRequestId: string, decision: string, answerJson: string) => Promise<boolean>;
};

export function queuedCancellation(
  snapshot: import("devcroft/native").ConversationSnapshotDto,
  id: string,
  priorAttempts = 0,
): boolean | undefined {
  const request = snapshot.workRequests.find(r => r.requestId === id);
  if (!request || request.status === "queued") return undefined;
  if (request.status === "cancelled") {
    if (typeof request.cancelledWhileQueued === "boolean") {
      return request.cancelledWhileQueued;
    }
    const attempts = snapshot.attempts.filter(a => a.requestId === id).length;
    return priorAttempts === 0
      ? !request.ownerAttemptId && attempts === 0
      : attempts <= priorAttempts;
  }
  return false;
}

export function createConversationActions(opts: ConversationActionsOptions): ConversationActions {
  const run = async (
    action: ConversationActionKind,
    id: string,
    call: (scope: ConversationActionScope) => Promise<unknown>,
  ) => {
    if (opts.isBusy?.()) return false;
    const scope = opts.scope();
    if ((!scope.workspaceId && !scope.profileId) || !id) return false;
    const isCurrent = opts.isCurrent ?? (() => true);
    opts.setBusy?.(true);
    opts.onError("", scope);
    let confirmed = false;
    try {
      const result = await call(scope);
      if (result === false) return false;
      // A failed snapshot refresh cannot undo a confirmed cancellation.
      confirmed = true;
      if (isCurrent()) {
        await opts.onAfter?.(action, scope);
      }
      return true;
    } catch (error) {
      if (isCurrent()) {
        opts.onError(String(error), scope);
      }
      return confirmed;
    } finally {
      if (isCurrent()) {
        opts.setBusy?.(false);
      }
    }
  };

  return {
    stopBackgroundWork: (ownerAttemptId) =>
      run("cancel", ownerAttemptId, ({ workspaceId, profileId }) =>
        ThreadHost.stopBackgroundWork({
          workspaceId,
          profileId,
          ownerAttemptId,
        }),
      ),
    cancelAttempt: (attemptId: string) =>
      run("cancel", attemptId, ({ workspaceId, profileId }) =>
        ThreadHost.cancelAttempt({
          workspaceId,
          profileId,
          attemptId,
        }),
      ),
    cancelQueuedWork: async (requestId: string, priorAttempts = 0) => {
      let uncertain = false;
      const confirmed = await run(
        "cancel_queued",
        requestId,
        async ({ workspaceId, profileId, conversationId }) => {
          try {
            const result = await ThreadHost.cancelQueuedWork({ workspaceId, profileId, requestId });
            if (result.workRequest?.requestId === requestId && result.workRequest.status === "cancelled") {
              const targetConvId = conversationId || result.workRequest.conversationId;
              if (targetConvId) {
                invalidateEnqueueReceiptByCommandId(
                  enqueueScopeKey(workspaceId, profileId, targetConvId),
                  result.workRequest.commandId || undefined,
                );
              }
              return true;
            }
            return false;
          } catch {
            // A transport failure can arrive before or after the transaction commits.
          }
          if (!conversationId) return false;
          uncertain = true;
          const snapshot = await getConversationSnapshot({
            workspaceId,
            profileId,
            conversationId,
            limit: 1,
            beforeItemSeq: 0,
          });
          const req = snapshot.workRequests.find(r => r.requestId === requestId);
          const result = queuedCancellation(snapshot, requestId, priorAttempts);
          uncertain = result === undefined;
          if (result === true) {
            invalidateEnqueueReceiptByCommandId(
              enqueueScopeKey(workspaceId, profileId, conversationId),
              req?.commandId || undefined,
            );
            return true;
          }
          return false;
        },
      );
      return uncertain ? undefined : confirmed;
    },
    retryRequest: (requestId: string) =>
      run("retry", requestId, ({ workspaceId, profileId }) =>
        ThreadHost.retryAttempt({
          workspaceId,
          profileId,
          requestId,
        }),
      ),
    resolveUncertain: (attemptId: string, resolution: string) =>
      run("resolve", attemptId, ({ workspaceId, profileId }) =>
        ThreadHost.resolveUncertainAttempt({
          workspaceId,
          profileId,
          attemptId,
          resolution,
          note: opts.resolveNote ?? "",
        }
        ),
      ),
    answerRequest: (runtimeRequestId: string, decision: string, answerJson: string) =>
      run("answer", runtimeRequestId, ({ workspaceId, profileId }) =>
        ThreadHost.answerRequest({
          workspaceId,
          profileId,
          runtimeRequestId,
          decision,
          answerJson,
        }
        ),
      ),
  };
}
