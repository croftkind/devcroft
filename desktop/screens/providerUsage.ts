import type { ConversationSnapshotDto } from "devcroft-next/native";

export type ProviderUsage = {
  plan?: string | null;
  windows?: { durationMinutes: number; usedPercent: number | null; resetsAtMs: number | null }[] | null;
  turn?: TurnUsage | null;
  context?: ContextUsage | null;
};

export type ContextUsage = {
  usedTokens?: number | null;
  capacityTokens: number;
  estimated?: boolean;
};

type TurnUsage = {
  inputTokens?: number | null;
  outputTokens?: number | null;
  cachedReadTokens?: number | null;
  cachedWriteTokens?: number | null;
  thinkingTokens?: number | null;
  totalTokens?: number | null;
  costUsd?: number | null;
};

const tokenMetrics = [
  ["inputTokens", "input tokens"],
  ["outputTokens", "output tokens"],
  ["thinkingTokens", "thinking tokens"],
  ["cachedReadTokens", "cache-read tokens"],
  ["cachedWriteTokens", "cache-write tokens"],
] as const;

const compactNumber = new Intl.NumberFormat("en", { notation: "compact", maximumFractionDigits: 1 });

export function formatCompactTokens(tokens: number): string {
  return compactNumber.format(tokens).toLowerCase();
}

export function parseUsage(json?: string | null): ProviderUsage {
  try {
    return json ? JSON.parse(json) ?? {} : {};
  } catch {
    return {};
  }
}

export function applyContextUpdate(
  snapshot: ConversationSnapshotDto | null,
  payloadJson: string,
): ConversationSnapshotDto | null {
  if (!snapshot) return snapshot;
  try {
    const { conversation_id, attempt_id, context } = JSON.parse(payloadJson);
    if (conversation_id !== snapshot.summary.conversationId || !context?.capacityTokens) return snapshot;
    const attempt = snapshot.attempts.find((item) => item.attemptId === attempt_id);
    if (!attempt) return snapshot;
    const usage = parseUsage(attempt.usageJson);
    return {
      ...snapshot,
      attempts: snapshot.attempts.map((item) => item === attempt
        ? { ...item, usageJson: JSON.stringify({ ...usage, context }) }
        : item),
    };
  } catch {
    return snapshot;
  }
}

export function turnUsageLabels(turn?: TurnUsage | null): string[] {
  if (!turn) return [];
  const labels = tokenMetrics.flatMap(([key, label]) => {
    const count = turn[key];
    return count == null ? [] : [`${count.toLocaleString()} ${label}`];
  });
  if (turn.totalTokens != null) labels.push(`${turn.totalTokens.toLocaleString()} total tokens`);
  if (turn.costUsd != null) labels.push(`$${turn.costUsd.toFixed(4)} estimated cost (USD)`);
  return labels;
}

