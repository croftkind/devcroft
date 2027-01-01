import { autoIdleMs, autoRollover, isColdWake, minimumColdTokens } from "./coldWake";
import { cleanup, computed, effect, signal, type Signal } from "nsh";
import { createStreamingBuffers } from "./conversationStream";
import type { TaskSummaryDto, ConversationSnapshotDto, ConversationSummaryDto, SessionDto } from "devcroft/native";
import type { MessageAnchor } from "./artifactAnchors";
import type { DiffModeOption } from "./SessionDiff";
import type { ThreadModelSelection, TurnExecutionOptions } from "./workspaceModels";

export type SessionDraftTask = Pick<TaskSummaryDto, "taskId" | "taskNumber" | "title" | "status">;
export type ChildDraft = {
  session: SessionDto;
  returnConversationId: string;
  title: Signal<string>;
  targetRepos: Signal<string[]>;
  brief: Signal<import("devcroft/native").BriefSourceDto[]>;
};

export function createSessionStore() {
  const sessionDraft = signal<{ focus: number; tasks: SessionDraftTask[]; startTaskId?: string; child?: ChildDraft } | null>(null);
  const selectedTaskId = signal("");
  const taskRevision = signal(0);

  const taskChoices = signal<TaskSummaryDto[]>([]);
  const taskChoiceError = signal("");
  const activeSession = signal<SessionDto | null>(null);
  const activeSessionThreadId = signal<string>("");
  const sessionMainSummary = signal<ConversationSummaryDto | null>(null);
  const activeSnapshot = signal<ConversationSnapshotDto | null>(null);
  const resumedAt = signal<Record<string, number>>({});
  const wakeClock = signal(0);
  // Re-evaluate an open, idle composer at each deadline without polling.
  effect(() => {
    const wake = activeSnapshot()?.coldWake;
    if (!wake || wake.lastContextUsedTokens < minimumColdTokens) return;
    const now = Date.now();
    const timers = [...new Set([wake.cacheTtlMs, autoIdleMs])]
      .map((ttl) => wake.lastActivityAtMs + ttl + 1 - now)
      .filter((delay) => delay > 0)
      .map((delay) => setTimeout(() => wakeClock.set(Date.now()), delay));
    return () => timers.forEach((timer) => clearTimeout(timer));
  });
  const warmCompaction = computed(() => {
    wakeClock();
    const snap = activeSnapshot();
    const wake = snap?.coldWake;
    if (!snap?.warmCompactionMilestone || !wake || isColdWake(wake, Date.now())) return undefined;
    return { milestone: snap.warmCompactionMilestone, tokens: wake.lastContextUsedTokens };
  });
  const coldWake = (providerId: string) => {
    wakeClock();
    const now = Date.now();
    const snap = activeSnapshot();
    const wake = snap?.coldWake;
    if (!snap || !wake || providerId !== snap.summary.providerInstanceId
      || resumedAt()[snap.summary.conversationId] === wake.lastActivityAtMs
      || !isColdWake(wake, now)) return undefined;
    return {
      tokens: wake.lastContextUsedTokens,
      automatic: autoRollover(snap.summary.workspaceId) && now - wake.lastActivityAtMs > autoIdleMs,
    };
  };
  const resumeFullContext = () => {
    const snap = activeSnapshot();
    if (snap?.coldWake) {
      const at = snap.coldWake.lastActivityAtMs;
      resumedAt.update((prev) => ({ ...prev, [snap.summary.conversationId]: at }));
    }
  };
  const conversationLoaded = computed(() => activeSnapshot() !== null);
  const tool = signal<"diff" | undefined>();
  const toolInitialRepoId = signal<string | undefined>();
  const diffInitialMode = signal<DiffModeOption["id"] | undefined>();
  const diffInitialAttemptId = signal<string | undefined>();
  const diffRefreshToken = signal(0);

  // --- Conversation interaction state ---
  const drafts = signal<Record<string, string>>({});
  const executionOptionsByConv = signal<Record<string, TurnExecutionOptions>>({});
  const draftAnchors = signal<Record<string, MessageAnchor[]>>({});
  const enqueueReceipts = new Map<string, { key: string; commandId: string }>();
  const modelSelections = signal<Record<string, ThreadModelSelection>>({});
  const stream = createStreamingBuffers();
  cleanup(stream.dispose);
  const actionBusy = signal(false);
  const actionError = signal("");

  return { warmCompaction, coldWake, resumeFullContext, sessionDraft, selectedTaskId, taskRevision, taskChoices, taskChoiceError, activeSession, activeSessionThreadId, sessionMainSummary, activeSnapshot, conversationLoaded, tool, toolInitialRepoId, diffInitialMode, diffInitialAttemptId, diffRefreshToken, drafts, executionOptionsByConv, draftAnchors, enqueueReceipts, modelSelections, stream, actionBusy, actionError };
}
