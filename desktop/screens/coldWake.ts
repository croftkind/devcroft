import { Storage, signal } from "nsh";
import type { ConversationSnapshotDto } from "devcroft/native";

export const minimumColdTokens = 50_000;
// A short cache lifetime can warn sooner, but never shorten the idle minimum for a handoff.
export const autoIdleMs = 3_600_000;

export function isColdWake(wake: ConversationSnapshotDto["coldWake"], now: number) {
  return !!wake && wake.lastContextUsedTokens >= minimumColdTokens
    && wake.lastActivityAtMs > 0 && wake.cacheTtlMs > 0
    && (wake.cacheLikelyExpired || now - wake.lastActivityAtMs > wake.cacheTtlMs);
}

const key = "devcroft.ui.autoRolloverWorkspaces";
const enabled = signal<string[]>([]);
void Storage.getItem(key).then((value) => {
  const ids = JSON.parse(value || "[]");
  if (Array.isArray(ids)) enabled.set(ids.filter((id) => typeof id === "string"));
}).catch(() => {});

export function autoRollover(workspaceId: string) {
  return enabled().includes(workspaceId);
}

export function toggleAutoRollover(workspaceId: string) {
  enabled.update((ids) => ids.includes(workspaceId)
    ? ids.filter((id) => id !== workspaceId)
    : [...ids, workspaceId]);
  void Storage.setItem(key, JSON.stringify(enabled())).catch(() => {});
}
