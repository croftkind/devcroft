import { token } from "nsh";
import type {
  ConversationSnapshotDto,
  ConversationSummaryDto,
  ProviderInstanceDto,
  SessionRepoDto,
  TimelineItemDto,
} from "devcroft/native";
import { runningColor } from "./workspaceUI";
import { shortSha } from "./hostUtils";
import { providerMeta } from "./workspaceModels";

export type PinnedReviewRepoEntry = {
  workspaceRepoId: string;
  repoName: string;
  canonicalRelPath: string;
  baseOid: string;
  pinnedOid: string;
  baselineCheckpointOid?: string;
  modified: boolean;
  targeted: boolean;
  dirty: boolean;
  lockedAtPin: boolean;
  pinSource: string;
};

export type ReviewRepoPill = {
  workspaceRepoId: string;
  repoName: string;
  reviewedSha: string;
  latestSha: string;
  stale: boolean;
  dirty: boolean;
  lockedAtPin: boolean;
  targeted: boolean;
};

export type ThreadStatusMeta = {
  dotColor: string;
  label: string;
  tone: "running" | "amber" | "red" | "done" | "idle";
  isActive: boolean;
};

export function hasBackgroundWork(summary?: ConversationSummaryDto | null): boolean {
  return summary?.activeAttemptStatus === "background_running" || (summary?.activeBackgroundTaskCount ?? 0) > 0;
}

export function threadStatusMeta(summary?: ConversationSummaryDto | null): ThreadStatusMeta {
  if (!summary) {
    return { dotColor: token("dev-caption"), label: "Idle", tone: "idle", isActive: false };
  }
  const status = summary.activeAttemptStatus;
  if (status === "uncertain") {
    return { dotColor: token("dev-negative"), label: "Uncertain", tone: "red", isActive: false };
  }
  if (status === "failed") {
    return { dotColor: token("dev-negative"), label: "Failed", tone: "red", isActive: false };
  }
  if (summary.blocked) {
    return { dotColor: token("dev-caution"), label: "Blocked", tone: "amber", isActive: false };
  }
  if (status === "waiting_for_input" || summary.pendingRequestCount > 0) {
    return { dotColor: token("dev-caution"), label: "Needs approval", tone: "amber", isActive: true };
  }
  if (status === "cancelling") {
    return { dotColor: runningColor(), label: "Stopping", tone: "running", isActive: true };
  }
  if (status === "background_running") {
    return { dotColor: runningColor(), label: "Background", tone: "running", isActive: true };
  }
  if (status === "dispatching" || status === "running") {
    return { dotColor: runningColor(), label: "Running", tone: "running", isActive: true };
  }
  if (status === "completed") {
    return { dotColor: token("dev-positive"), label: "Done", tone: "done", isActive: false };
  }
  if (status === "cancelled" || status === "interrupted") {
    return { dotColor: token("dev-muted"), label: status === "cancelled" ? "Cancelled" : "Interrupted", tone: "idle", isActive: false };
  }
  return { dotColor: token("dev-caption"), label: "Idle", tone: "idle", isActive: false };
}

export function providerBadgeLabel(
  providerInstanceId: string | undefined,
  instances: readonly ProviderInstanceDto[],
): { provider: string; name: string; color: string } | null {
  if (!providerInstanceId) return null;
  const inst = instances.find((entry) => entry.providerInstanceId === providerInstanceId);
  if (!inst) return null;
  const meta = providerMeta(inst.provider);
  return {
    provider: inst.provider,
    name: inst.displayName || meta.name,
    color: meta.color,
  };
}

export function parsePinnedReviewManifest(raw: string | Record<string, unknown> | undefined): PinnedReviewRepoEntry[] {
  if (!raw) return [];
  let obj: Record<string, unknown> | null = null;
  if (typeof raw === "string") {
    const trimmed = raw.trim();
    if (!trimmed || trimmed === "{}") return [];
    try {
      const parsed = JSON.parse(trimmed) as unknown;
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
        obj = parsed as Record<string, unknown>;
      }
    } catch {
      return [];
    }
  } else if (typeof raw === "object" && !Array.isArray(raw)) {
    obj = raw;
  }
  if (!obj) return [];

  const entries: PinnedReviewRepoEntry[] = [];
  for (const [workspaceRepoId, value] of Object.entries(obj)) {
    if (!value || typeof value !== "object" || Array.isArray(value)) continue;
    const rec = value as Record<string, unknown>;
    const repoName = typeof rec.repo_name === "string" ? rec.repo_name : workspaceRepoId;
    const pinnedOid = typeof rec.pinned_oid === "string" ? rec.pinned_oid : "";
    if (!pinnedOid) continue;
    entries.push({
      workspaceRepoId,
      repoName,
      canonicalRelPath: typeof rec.canonical_rel_path === "string" ? rec.canonical_rel_path : "",
      baseOid: typeof rec.base_oid === "string" ? rec.base_oid : "",
      pinnedOid,
      baselineCheckpointOid:
        typeof rec.baseline_checkpoint_oid === "string" ? rec.baseline_checkpoint_oid : undefined,
      modified: Boolean(rec.modified),
      targeted: rec.targeted === undefined ? Boolean(rec.modified) : Boolean(rec.targeted),
      dirty: Boolean(rec.dirty),
      lockedAtPin: Boolean(rec.locked_at_pin),
      pinSource: typeof rec.pin_source === "string" ? rec.pin_source : "",
    });
  }

  entries.sort((a, b) => {
    if (a.targeted !== b.targeted) return a.targeted ? -1 : 1;
    if (a.modified !== b.modified) return a.modified ? -1 : 1;
    return a.repoName.localeCompare(b.repoName);
  });
  return entries;
}

export function buildReviewRepoPills(
  manifestRaw: string | Record<string, unknown> | undefined,
  sessionRepos: readonly SessionRepoDto[] = [],
  targetedOnly = true,
): ReviewRepoPill[] {
  const entries = parsePinnedReviewManifest(manifestRaw);
  const filtered = targetedOnly
    ? (() => {
        const targeted = entries.filter((entry) => entry.targeted);
        return targeted.length > 0 ? targeted : entries;
      })()
    : entries;

  return filtered.map((entry) => {
    const canonical = sessionRepos.find(
      (repo) => repo.workspaceRepoId === entry.workspaceRepoId || repo.repoName === entry.repoName,
    );
    const latestOid = canonical?.latestCheckpointOid ?? "";
    const stale = Boolean(
      latestOid
      && latestOid !== entry.pinnedOid
      && (entry.baselineCheckpointOid === undefined || latestOid !== entry.baselineCheckpointOid),
    );
    return {
      workspaceRepoId: entry.workspaceRepoId,
      repoName: entry.repoName,
      reviewedSha: shortSha(entry.pinnedOid),
      latestSha: stale ? shortSha(latestOid) : "",
      stale,
      dirty: entry.dirty,
      lockedAtPin: entry.lockedAtPin,
      targeted: entry.targeted,
    };
  });
}

export function reviewPillText(pill: ReviewRepoPill): string {
  const dirtySuffix = pill.dirty ? " (dirty)" : "";
  if (pill.stale && pill.latestSha) {
    return `${pill.repoName} · Reviewed @ ${pill.reviewedSha}${dirtySuffix} · Latest @ ${pill.latestSha}`;
  }
  return `${pill.repoName} @ ${pill.reviewedSha}${dirtySuffix}`;
}

export function primaryReviewShortSha(
  pinnedRefsJson: string,
  sessionRepos: readonly SessionRepoDto[] = [],
): string {
  const pills = buildReviewRepoPills(pinnedRefsJson, sessionRepos, true);
  if (pills.length === 0) return "";
  return pills[0].reviewedSha;
}

export type CoordinationCardData =
  | {
      type: "delegation_created";
      childConversationId: string;
      childTitle: string;
      targetRepos: string[];
      providerInstanceId: string;
      model: string;
      effort: string;
      wakeParent: boolean;
      content: string;
    }
  | {
      type: "child_completed";
      childConversationId: string;
      childAttemptId: string;
      childTitle: string;
      summary: string;
      totalAdded: number;
      totalDeleted: number;
      checkpointRepos: string[];
    }
  | {
      type: "child_blocker";
      childConversationId: string;
      childTitle: string;
      reason: string;
      suggestedOptions: string[];
    }
  | {
      type: "child_approval_needed";
      childConversationId: string;
      childTitle: string;
      runtimeRequestId: string;
      requestKind: string;
      title: string;
      detail: string;
    }
  | {
      type: "child_failed" | "child_uncertain" | "child_cancelled";
      childConversationId: string;
      childTitle: string;
      message: string;
    }
  | {
      type: "review_started" | "review_completed" | "review_failed";
      reviewConversationId: string;
      reviewAttemptId: string;
      title: string;
      summary: string;
      errorMessage: string;
      pinnedRefsRaw: Record<string, unknown> | undefined;
      targetRepos: string[];
      providerInstanceId: string;
      model: string;
      effort: string;
    }
  | {
      type: "wake_limit_reached";
      message: string;
      body: string;
      wakeDepth: number;
      maxWakeDepth: number;
    }
  | {
      type: "child_completion_wake";
      content: string;
      wakeDepth: number;
    };

export function parseMetadataObject(raw: string): Record<string, unknown> {
  if (!raw || !raw.trim()) return {};
  try {
    const parsed = JSON.parse(raw) as unknown;
    if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
      return parsed as Record<string, unknown>;
    }
  } catch {
    // Ignore malformed metadata JSON.
  }
  return {};
}

function asString(value: unknown): string {
  return typeof value === "string" ? value : "";
}

function asNumber(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) ? value : 0;
}

function asStringArray(value: unknown): string[] {
  return Array.isArray(value) ? value.filter((item): item is string => typeof item === "string") : [];
}

export function parseCoordinationCard(item: TimelineItemDto): CoordinationCardData | null {
  if (item.role !== "system") return null;
  const meta = parseMetadataObject(item.metadataJson);

  switch (item.kind) {
    case "delegation_created":
      return {
        type: "delegation_created",
        childConversationId: asString(meta.child_conversation_id),
        childTitle: asString(meta.title) || "Child thread",
        targetRepos: asStringArray(meta.target_repos),
        providerInstanceId: asString(meta.provider_instance_id),
        model: asString(meta.model),
        effort: asString(meta.effort),
        wakeParent: Boolean(meta.wake_parent),
        content: item.content,
      };
    case "child_completed": {
      const checkpoints = Array.isArray(meta.checkpoints) ? meta.checkpoints : [];
      const checkpointRepos = checkpoints
        .map((entry) =>
          entry && typeof entry === "object" ? asString((entry as Record<string, unknown>).repo_name) : "",
        )
        .filter(Boolean);
      return {
        type: "child_completed",
        childConversationId: asString(meta.child_conversation_id),
        childAttemptId: asString(meta.child_attempt_id),
        childTitle: asString(meta.child_title) || "Child thread",
        summary: asString(meta.summary) || item.content,
        totalAdded: asNumber(meta.total_lines_added),
        totalDeleted: asNumber(meta.total_lines_deleted),
        checkpointRepos,
      };
    }
    case "child_blocker":
      return {
        type: "child_blocker",
        childConversationId: asString(meta.child_conversation_id),
        childTitle: asString(meta.child_title) || "Child thread",
        reason: asString(meta.reason) || item.content,
        suggestedOptions: asStringArray(meta.suggested_options),
      };
    case "child_approval_needed":
      return {
        type: "child_approval_needed",
        childConversationId: asString(meta.child_conversation_id),
        childTitle: asString(meta.child_title) || "Child thread",
        runtimeRequestId: asString(meta.runtime_request_id),
        requestKind: asString(meta.request_kind) || "permission",
        title: asString(meta.title) || "Pending approval",
        detail: asString(meta.detail) || item.content,
      };
    case "child_failed":
    case "child_uncertain":
    case "child_cancelled":
      return {
        type: item.kind,
        childConversationId: asString(meta.child_conversation_id),
        childTitle: asString(meta.child_title) || "Child thread",
        message: asString(meta.error_message) || item.content,
      };
    case "review_started":
    case "review_completed":
    case "review_failed": {
      const pinned =
        meta.pinned_refs && typeof meta.pinned_refs === "object" && !Array.isArray(meta.pinned_refs)
          ? (meta.pinned_refs as Record<string, unknown>)
          : undefined;
      return {
        type: item.kind,
        reviewConversationId: asString(meta.review_conversation_id),
        reviewAttemptId: asString(meta.review_attempt_id),
        title: asString(meta.title) || "Independent Review",
        summary: asString(meta.summary) || item.content,
        errorMessage: asString(meta.error_message) || (item.kind === "review_failed" ? item.content : ""),
        pinnedRefsRaw: pinned,
        targetRepos: asStringArray(meta.target_repos),
        providerInstanceId: asString(meta.provider_instance_id),
        model: asString(meta.model),
        effort: asString(meta.effort),
      };
    }
    case "wake_limit_reached":
      return {
        type: "wake_limit_reached",
        message: item.content,
        body: asString(meta.body),
        wakeDepth: asNumber(meta.wake_depth),
        maxWakeDepth: asNumber(meta.max_wake_depth),
      };
    case "child_completion_wake":
      return {
        type: "child_completion_wake",
        content: item.content,
        wakeDepth: asNumber(meta.wake_depth),
      };
    default:
      return null;
  }
}

export function extractFullReviewFindings(
  snapshot: ConversationSnapshotDto,
  attemptId?: string,
): string {
  const assistantItems = snapshot.items.filter(
    (item) => item.role === "assistant" && item.content.trim().length > 0,
  );
  if (attemptId) {
    const forAttempt = assistantItems.filter((item) => item.attemptId === attemptId);
    if (forAttempt.length > 0) {
      return forAttempt.map((item) => item.content.trim()).join("\n\n");
    }
    const matchedAttempt = snapshot.attempts.find(
      (att) => att.attemptId === attemptId && att.summary.trim().length > 0,
    );
    // An older card can outlive its attempt in the loaded snapshot. Let the
    // caller use that card's summary instead of a later review's findings.
    return matchedAttempt?.summary.trim() ?? "";
  }
  const latestAttemptId =
    [...assistantItems].reverse().find((item) => item.attemptId)?.attemptId ?? "";
  if (latestAttemptId) {
    const forLatest = assistantItems.filter((item) => item.attemptId === latestAttemptId);
    if (forLatest.length > 0) {
      return forLatest.map((item) => item.content.trim()).join("\n\n");
    }
  }
  if (assistantItems.length > 0) {
    return assistantItems[assistantItems.length - 1].content.trim();
  }
  const lastCompleted = [...snapshot.attempts]
    .reverse()
    .find((att) => att.summary.trim().length > 0);
  return lastCompleted?.summary.trim() ?? "";
}

export function buildAddressReviewPrompt(
  reviewTitle: string,
  pills: readonly ReviewRepoPill[],
  findings: string,
): string {
  const refLine = pills.length > 0
    ? pills.map((pill) => `${pill.repoName} @ ${pill.reviewedSha}`).join(", ")
    : "pinned snapshot";
  const trimmedFindings = findings.trim();
  return trimmedFindings
    ? `Address the findings from "${reviewTitle}" (${refLine}):\n\n${trimmedFindings}`
    : `Address the findings from "${reviewTitle}" (${refLine}).`;
}
