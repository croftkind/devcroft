import { computed, signal } from "nsh";
import { createStreamingBuffers } from "./conversationStream";
import { type TaskSummaryDto, type ConversationSnapshotDto, type ConversationSummaryDto, type SessionDto } from "devcroft-next/native";
import { type MessageAnchor } from "./artifactAnchors";
import { type DiffModeOption } from "./SessionDiff";
import { type ThreadModelSelection, type TurnExecutionOptions } from "./workspaceModels";

export function createSessionStore() {
  const sessionDraft = signal<{ focus: number; tasks: TaskSummaryDto[] } | null>(null);
  const selectedTaskId = signal("");
  const taskRevision = signal(0);

  const taskChoices = signal<TaskSummaryDto[]>([]);
  const taskChoiceError = signal("");
  const activeSession = signal<SessionDto | null>(null);
  const activeSessionThreadId = signal<string>("");
  const sessionMainSummary = signal<ConversationSummaryDto | null>(null);
  const activeSnapshot = signal<ConversationSnapshotDto | null>(null);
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
  const actionBusy = signal(false);
  const actionError = signal("");

  return { sessionDraft, selectedTaskId, taskRevision, taskChoices, taskChoiceError, activeSession, activeSessionThreadId, sessionMainSummary, activeSnapshot, conversationLoaded, tool, toolInitialRepoId, diffInitialMode, diffInitialAttemptId, diffRefreshToken, drafts, executionOptionsByConv, draftAnchors, enqueueReceipts, modelSelections, stream, actionBusy, actionError };
}
