import { cleanup, signal } from "nsh";
import type { WorkspaceCleanupPolicyDto } from "devcroft/native";

type GeneralDraft = {
  name: string;
  profileId: string;
  idleCompaction: boolean;
  warmTokens: string;
};

export type WatchRuleKind = "authored_by_me" | "review_requested" | "all_in_repo" | "author" | "label";

type PendingClone = {
  id: string;
  repoName: string;
  cloneUrl: string;
  error?: string;
};

// The settings window owns these signals. Switching tabs can dispose a page and
// its requests without losing edits or reusing them for a different workspace.
function createDraft(isDisposed: () => boolean) {
  const general = signal<GeneralDraft | null>(null);
  const url = signal("");
  const clones = signal<PendingClone[]>([]);
  const policy = signal<WorkspaceCleanupPolicyDto | null>(null);
  const rule = {
    kind: signal<WatchRuleKind>("authored_by_me"),
    repoId: signal(""),
    match: signal(""),
    autoWatch: signal(true),
    includeDrafts: signal(false),
  };
  const ruleDirty = () => rule.kind() !== "authored_by_me" || !!rule.repoId() || !!rule.match()
    || !rule.autoWatch() || rule.includeDrafts();
  const dirty = () => !!general() || !!url() || !!policy() || ruleDirty();
  return { isDisposed, general, url, clones, policy, rule, ruleDirty, dirty };
}

export type WorkspaceSettingsDraft = ReturnType<typeof createDraft>;

export function createWorkspaceSettingsDrafts() {
  let disposed = false;
  cleanup(() => { disposed = true; });
  const drafts = new Map<string, WorkspaceSettingsDraft>();
  return (id: string) => {
    let draft = drafts.get(id);
    if (!draft) {
      draft = createDraft(() => disposed);
      drafts.set(id, draft);
    }
    return draft;
  };
}
