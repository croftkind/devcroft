import { signal, type ViewRef } from "nsh";
import type { DiffLayout, DiffLineRange, DiffViewRef } from "nsh/base";
import type {
  PrDraftCommentDto,
  PrGitHubCommentDto,
  ProviderInstanceDto,
  PullRequestDiffDto,
  PullRequestDto,
} from "devcroft-next/native";
import type { CheckStatus } from "../ReviewChecks";
import type { createPrDiffLineMap, PrFileLineRange } from "../prDiffLines";
import type { ThreadModelSelection } from "../workspaceModels";

export const PR_TIMELINE_PAGE_SIZE = 100;
export const PR_DIFF_LINE_HEIGHT = 21;

export const prControlClass =
  "min-h-6 shrink-0 flex-row items-center gap-1 rounded-md corner-squircle border border-[#29292f] bg-[#161619] px-2 hover:bg-[#232328] selected:border-[#43434e] selected:bg-[#232328]";
export const prPrimaryClass =
  "min-h-6 shrink-0 flex-row items-center justify-center gap-1.5 rounded-md corner-squircle bg-[#ededf1] px-2.5 hover:bg-white disabled:opacity-50";
export const prControlText = "text-[11px] text-[#aeaeb9]";

export const prOptionPopup = "overflow-hidden rounded-[10px] corner-squircle border border-[#ffffff30] bg-[#15151aee] shadow-xl";
export const prOptionHeading = "px-1 py-1 text-[10.5px] font-medium text-[#838390]";
export const prOptionRow = "min-h-[29px] flex-row items-center gap-2 rounded-md px-1.5 hover:bg-[#ffffff0e]";
export const prOptionChip = "min-h-[23px] flex-row items-center rounded-md hover:bg-[#ffffff0e] selected:bg-[#ffffff29]";
export const prOptionTrigger =
  "min-h-[23px] flex-row items-center gap-1.5 rounded-md border border-transparent px-2 hover:bg-[#ffffff0e] selected:border-[#ffffff30] selected:bg-[#ffffff1c]";

export type PrListFilter = "all" | "open" | "draft" | "closed" | "merged";

export function prStatus(pr: PullRequestDto) {
  const state = pr.state.toLowerCase();
  if (state === "open") return pr.isDraft ? "draft" : "open";
  if (state === "closed" || state === "merged") return state;
  return null;
}

export const prViews = [
  { id: "all", label: "All Pull Requests", icon: "branch", color: "#bcbcc7", matches: (_: PullRequestDto) => true },
  { id: "watched", label: "Watched", icon: "eye", color: "#699cf1", matches: (pr: PullRequestDto) => pr.watched },
  { id: "authored", label: "Authored by me", icon: "branch", color: "#858599", matches: (pr: PullRequestDto) => pr.authoredByMe },
  { id: "review", label: "Review requested", icon: "shield", color: "#a48ae7", matches: (pr: PullRequestDto) => pr.reviewRequested },
  { id: "unresolved", label: "Unresolved threads", icon: "alert", color: "#dfae41", matches: (pr: PullRequestDto) => pr.unresolvedThreads > 0 },
  { id: "merged", label: "Merged", icon: "branch", color: "#ab88dd", matches: (pr: PullRequestDto) => pr.state.toLowerCase() === "merged" },
] as const;

export type PrFileSelection = { path: string; range: PrFileLineRange };

export type PrFileRefs = {
  card?: ViewRef;
  diff?: DiffViewRef;
  lineMap: () => ReturnType<typeof createPrDiffLineMap>;
  jump: (range?: PrFileLineRange) => void;
  revealHunk?: (index: number) => Promise<void>;
  toggleCollapse?: () => void;
  setCollapsed: (value: boolean) => void;
  selectLines?: (range: DiffLineRange | null) => void;
};

export type PullRequestTarget = {
  pullRequestId: string;
  nonce: number;
};

export function reviewDecisionMeta(decision: string): { label: string; color: string; bg: string; border: string } | null {
  switch (decision.toUpperCase()) {
    case "APPROVED":
      return { label: "Approved", color: "#6ad3a6", bg: "#14271e", border: "#2c5742" };
    case "CHANGES_REQUESTED":
      return { label: "Changes requested", color: "#f09a9e", bg: "#2b161a", border: "#662f37" };
    case "REVIEW_REQUIRED":
      return { label: "Review required", color: "#f2be5c", bg: "#2c2112", border: "#6b4f1d" };
    default:
      return null;
  }
}

export function stateBadgeMeta(state: string, isDraft: boolean): { label: string; color: string } {
  const normalized = state.toLowerCase();
  if (normalized === "merged") {
    return { label: "Merged", color: "#c2aff8" };
  }
  if (normalized === "closed") {
    return { label: "Closed", color: "#f09a9e" };
  }
  if (isDraft) {
    return { label: "Draft", color: "#9c9ca9" };
  }
  return { label: "Open", color: "#6ad3a6" };
}

export function defaultPrSelection(instances: readonly ProviderInstanceDto[], preferredId?: string): ThreadModelSelection {
  const chosen =
    (preferredId ? instances.find((i) => i.providerInstanceId === preferredId) : undefined)
    ?? instances[0];
  return {
    providerInstanceId: chosen?.providerInstanceId ?? "",
    model: chosen?.defaultModel ?? "",
    effort: chosen?.defaultEffort ?? "",
  };
}

export function toDiffSide(side: string): "old" | "new" {
  return side.toUpperCase() === "LEFT" ? "old" : "new";
}

export function toGitHubSide(side: "old" | "new"): "LEFT" | "RIGHT" {
  return side === "old" ? "LEFT" : "RIGHT";
}

export function formatLineLabel(side: "LEFT" | "RIGHT", lineStart: number, lineEnd: number): string {
  const prefix = side === "LEFT" ? "old " : "";
  return lineStart === lineEnd ? `${prefix}L${lineStart}` : `${prefix}L${lineStart}-L${lineEnd}`;
}

export function createPrTabState() {
  return {
    prs: signal<PullRequestDto[]>([]),
    activeRuleCount: signal(0),
    listLoaded: signal(false),
    search: signal(""),
    stateFilter: signal<PrListFilter>("all"),
    activeView: signal<(typeof prViews)[number]>(prViews[0]),
    includeMerged: signal(true),
    repoFilter: signal(""),
    authorFilter: signal(""),
    ciFilter: signal<"" | CheckStatus>(""),
    groupBy: signal<"repo" | "status" | "flat">("repo"),
    sortBy: signal<"recent" | "unresolved" | "size">("recent"),
    collapsedGroups: signal<Record<string, boolean>>({}),
    handledTargetNonce: 0,
    prCursorId: signal(""),
    selectedPrId: signal(""),
    selectedPr: signal<PullRequestDto | null>(null),
    diff: signal<PullRequestDiffDto | null>(null),
    githubComments: signal<PrGitHubCommentDto[]>([]),
    draftComments: signal<PrDraftCommentDto[]>([]),
    activeFilePath: signal(""),
    diffLayout: signal<DiffLayout>("unified"),
    fileTab: signal<"files" | "unresolved">("files"),
    composer: signal<PrFileSelection | null>(null),
    composerBody: signal(""),
    queuedDraftIds: signal<Record<string, boolean>>({}),
  };
}
