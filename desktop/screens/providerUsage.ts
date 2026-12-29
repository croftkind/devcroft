import type { ConversationSnapshotDto } from "devcroft/native";

export type ProviderUsage = {
  plan?: string | null;
  bankedResets?: { availableCount: number; expirationsMs: (number | null)[] };
  windows?: { group?: string; durationMinutes: number; usedPercent: number | null; resetsAtMs: number | null }[] | null;
  turn?: TurnUsage | null;
  context?: ContextUsage | null;
};

export function subscriptionQuota(provider: string | undefined, usage: ProviderUsage | null) {
  // Codex can still report a five-hour placeholder for weekly-only ChatGPT Pro plans.
  const weeklyOnly = provider === "codex" && ["pro", "prolite", "promax"].includes(usage?.plan?.toLowerCase() ?? "");
  const windows = usage?.windows ?? [];
  return {
    windows: weeklyOnly ? windows.filter((win) => win.durationMinutes === 10080) : windows,
    badgeDurationMinutes: weeklyOnly ? 10080 : 300,
  };
}

export type ContextUsage = {
  usedTokens?: number | null;
  capacityTokens: number;
  estimated?: boolean;
  systemTokens?: number | null;
  filesTokens?: number | null;
  historyTokens?: number | null;
};

export type TurnUsage = {
  inputTokens?: number | null;
  outputTokens?: number | null;
  cachedReadTokens?: number | null;
  cachedWriteTokens?: number | null;
  thinkingTokens?: number | null;
  totalTokens?: number | null;
  costUsd?: number | null;
};

export type TurnUsageBreakdown = {
  totalInputTokens: number | null;
  uncachedInputTokens: number | null;
  cachedReadTokens: number | null;
  cachedWriteTokens: number | null;
  cachedPercent: number | null;
  outputTokens: number | null;
  reasoningTokens: number | null;
  totalTokens: number | null;
  costUsd: number | null;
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

export function formatDurationCompact(durationMs?: number | null): string | null {
  if (durationMs == null || !Number.isFinite(durationMs) || durationMs <= 0) return null;
  if (durationMs < 1000) return `${Math.round(durationMs)}ms`;
  const seconds = durationMs / 1000;
  if (seconds < 60) return `${seconds.toFixed(1)}s`;
  const mins = Math.floor(seconds / 60);
  const remSec = Math.round(seconds % 60);
  return remSec > 0 ? `${mins}m ${remSec}s` : `${mins}m`;
}

export function formatCostUsd(costUsd?: number | null): string | null {
  if (costUsd == null || !Number.isFinite(costUsd) || costUsd < 0) return null;
  if (costUsd === 0) return "$0.00";
  if (costUsd < 0.01) return `$${costUsd.toFixed(4)}`;
  if (costUsd < 1) return `$${costUsd.toFixed(3)}`;
  return `$${costUsd.toFixed(2)}`;
}

export function computeTurnUsageBreakdown(turn?: TurnUsage | null): TurnUsageBreakdown | null {
  if (!turn) return null;
  const rawInput = turn.inputTokens ?? null;
  const cachedRead = turn.cachedReadTokens ?? null;
  const cachedWrite = turn.cachedWriteTokens ?? null;
  const output = turn.outputTokens ?? null;
  const reasoning = turn.thinkingTokens ?? null;
  const rawTotal = turn.totalTokens ?? null;

  let uncachedInput = rawInput;
  let totalInput = rawInput;
  if (rawInput != null && cachedRead != null && cachedRead > 0) {
    // Codex reports inputTokens inclusive of cachedReadTokens; Claude & Antigravity report uncached inputTokens separately.
    const inclusiveLooksRight =
      rawInput >= cachedRead &&
      rawTotal != null &&
      rawInput + cachedRead > rawTotal;
    if (inclusiveLooksRight) {
      uncachedInput = Math.max(0, rawInput - cachedRead);
      totalInput = rawInput;
    } else {
      uncachedInput = rawInput;
      totalInput = rawInput + cachedRead + (cachedWrite ?? 0);
    }
  } else if (rawInput != null && cachedWrite != null && cachedWrite > 0) {
    totalInput = rawInput + cachedWrite;
  }

  const cachedPercent =
    totalInput != null && totalInput > 0 && cachedRead != null && cachedRead > 0
      ? Math.min(100, Math.round((cachedRead / totalInput) * 100))
      : null;

  const computedTotal =
    rawTotal ??
    (totalInput != null || output != null || reasoning != null
      ? (totalInput ?? 0) + (output ?? 0) + (reasoning ?? 0)
      : null);

  if (
    totalInput == null &&
    output == null &&
    cachedRead == null &&
    cachedWrite == null &&
    reasoning == null &&
    computedTotal == null &&
    turn.costUsd == null
  ) {
    return null;
  }

  return {
    totalInputTokens: totalInput,
    uncachedInputTokens: uncachedInput,
    cachedReadTokens: cachedRead,
    cachedWriteTokens: cachedWrite,
    cachedPercent,
    outputTokens: output,
    reasoningTokens: reasoning,
    totalTokens: computedTotal,
    costUsd: turn.costUsd ?? null,
  };
}

export function formatWindowCountdown(resetsAtMs?: number | null, now = Date.now()): string | null {
  if (resetsAtMs == null || !Number.isFinite(resetsAtMs)) return null;
  const diffMs = resetsAtMs - now;
  if (diffMs <= 0) return null;
  const totalMins = Math.max(1, Math.round(diffMs / 60_000));
  const hours = Math.floor(totalMins / 60);
  const mins = totalMins % 60;
  if (hours <= 0) return `${mins}m`;
  return mins > 0 ? `${hours}h ${mins}m` : `${hours}h`;
}

export function formatWindowResetWeekday(resetsAtMs?: number | null): string | null {
  if (resetsAtMs == null || !Number.isFinite(resetsAtMs)) return null;
  const d = new Date(resetsAtMs);
  const weekday = d.toLocaleDateString("en-US", { weekday: "short" });
  return `${weekday} ${formatLocalClock(resetsAtMs)}`;
}

export function formatLocalClock(timestamp?: number | null): string | null {
  if (timestamp == null || !Number.isFinite(timestamp)) return null;
  const d = new Date(timestamp);
  const hh = String(d.getHours()).padStart(2, "0");
  const mm = String(d.getMinutes()).padStart(2, "0");
  return `${hh}:${mm}`;
}

export function bankedResetLabels(usage: ProviderUsage | null, now: number) {
  const resets = usage?.bankedResets;
  if (!resets) return null;
  const times = resets.expirationsMs.filter((time): time is number => time !== null && time > now);
  const perpetual = resets.expirationsMs.filter((time) => time === null).length;
  const unknown = Math.max(0, resets.availableCount - resets.expirationsMs.length);
  const count = times.length + perpetual + unknown;
  if (!count) return null;
  const details = times.sort((a, b) => a - b).map((time) => {
    const date = new Date(time).toLocaleDateString("en-US", { month: "short", day: "numeric", year: "numeric" });
    return `Expires ${date} · ${formatLocalClock(time)}`;
  });
  if (perpetual) details.push(perpetual === 1 ? "No expiration" : `${perpetual} without expiration`);
  if (unknown) details.push(unknown === 1 ? "Expiration unavailable" : `${unknown} expirations unavailable`);
  return { title: `${count} banked reset${count === 1 ? "" : "s"}`, details };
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

