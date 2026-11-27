import type { ModelSelection } from "./workspaceModels";

export type Status = "To Do" | "In Progress" | "Done";
export type AgentStatus = "Blocked" | "Running" | "Completed";

export type Message = {
  id: string;
  author: "user" | "devcroft";
  authorName?: string;
  time: string;
  note?: string;
  markdown?: string;
  text?: string;
  model?: string;
  activity?: string;
  card?: string;
  artifact?: string;
};

export type InspectorSection = "repositories" | "artifacts" | "pull-requests" | "threads";

export type ReviewSnapshot = { repo: string; sha: string };

export type ReviewThreadData = {
  snapshots: ReviewSnapshot[];
  modelSelection: ModelSelection;
  messages: Message[];
};

export type InspectorItem = {
  id: string;
  section: InspectorSection;
  title: string;
  subtitle?: string;
  meta?: string;
  time?: string;
  source?: string;
  branch?: string;
  syncStatus?: string;
  watched?: boolean;
  additions?: string;
  deletions?: string;
  detail: string;
  status?: AgentStatus;
  checks?: string;
  checksDetail?: string;
  unresolved?: number;
  repository?: string;
  lockOwnerId?: string;
  checkpoint?: string;
  review?: ReviewThreadData;
};

export type Conversation = {
  id: string;
  number?: number;
  kind: "task" | "chat";
  title: string;
  time: string;
  description: string;
  badge?: string;
  status?: Status;
  readOnly?: boolean;
  modelSelection?: ModelSelection;
  messages: Message[];
  suggestions?: string[];
  items?: InspectorItem[];
};

export type PreviewWorkspace = {
  id: string;
  name: string;
  initials: string;
  category: "Work" | "Personal";
  color: string;
  repositoryCount: number;
  rootPath?: string;
  configuration?: {
    repositoryURLs: string[];
    defaultModel?: ModelSelection;
    generateIndex: boolean;
    indexingModel?: ModelSelection;
  };
};

export const workspaceBasePath = "~/devcroft/workspaces";

export function workspacePath(workspace: PreviewWorkspace) {
  return workspace.rootPath ?? `${workspaceBasePath}/${workspace.id}`;
}

export const repositorySnapshotShas: Record<string, string> = {
  "cluster-service": "f82c10e",
  "qdrant-cloud-config": "9f8e7d6",
  "shared-proto": "3b7a114",
};

export function snapshotShaFor(repoName: string) {
  return repositorySnapshotShas[repoName] ?? "a1b2c3d";
}

export const defaultReviewFocus =
  "Audit security boundaries, nonce handling, error paths, and cross-repo contract consistency across all modified task worktrees.";

export const previewWorkspaces: PreviewWorkspace[] = [
  { id: "cluster-service", name: "cluster-service", initials: "CS", category: "Work", color: "#059669", repositoryCount: 3 },
  { id: "devcroft", name: "devcroft", initials: "DC", category: "Personal", color: "#a52d59", repositoryCount: 2 },
  { id: "chezmoi", name: "chezmoi", initials: "CZ", category: "Personal", color: "#b86721", repositoryCount: 1 },
];

export const previewAgents: InspectorItem[] = [
  {
    id: "parity", section: "threads", status: "Blocked", title: "Fix AES-GCM cookie padding & parity tests",
    subtitle: "Codex · GPT-5.4 Codex · cluster-service", meta: "Permission needed", repository: "cluster-service",
    detail: "Verify AES-256-GCM cookie cipher parity against Python vectors and fix RawURLEncoding padding.",
  },
  {
    id: "proto", section: "threads", status: "Running", title: "Regenerate shared-proto Go & TS clients",
    subtitle: "Codex · shared-proto", meta: "55s", repository: "shared-proto",
    detail: "Regenerate the Go and TypeScript clients from the new service contract.",
  },
  {
    id: "helm", section: "threads", status: "Completed", title: "Update Traefik routing & Kustomize overlay",
    subtitle: "Claude · Sonnet 4.6 · qdrant-cloud-config", additions: "+24", deletions: "−4",
    detail: "Pointed EphemeralDashboardTokenService to cluster-service-grpc and verified helm template output.",
  },
  {
    id: "audit", section: "threads", status: "Completed", title: "Security & routing audit",
    subtitle: "Independent review · a1b2c3d", checkpoint: "a1b2c3d",
    detail: "Verified IAM checks and Helm routing. Suggests adding structured audit logging on PermissionDenied and boot-time 32-byte key length assertion.",
    review: {
      snapshots: [
        { repo: "cluster-service", sha: "a1b2c3d" },
        { repo: "qdrant-cloud-config", sha: "9f8e7d6" },
      ],
      modelSelection: { model: "codex", effort: "High" },
      messages: [
        {
          id: "audit-focus",
          author: "user",
          time: "22m ago",
          note: "fresh context @ a1b2c3d",
          text: "Review IAM permission checks, AES-GCM key initialization, and Traefik staging routing rules.",
        },
        {
          id: "audit-findings",
          author: "devcroft",
          authorName: "Codex (GPT-5.4 Codex) · Independent Reviewer",
          time: "18m ago",
          note: "Snapshot a1b2c3d",
          model: "gpt-5-4-codex · high",
          markdown: [
            "Audited fresh disposable snapshot across **cluster-service@a1b2c3d, qdrant-cloud-config@9f8e7d6** (no implementation chat history):",
            "",
            "1. **Medium** · Add structured audit logging on `codes.PermissionDenied` in `CreateEphemeralDashboardToken`.",
            "2. **Low** · Assert a 32-byte AES-256 key length at service boot so invalid keys fail fast.",
          ].join("\n"),
        },
      ],
    },
  },
  { id: "rate-limit", section: "threads", status: "Blocked", title: "Add per-account rate limiting", subtitle: "Codex · cluster-service", meta: "Uncertain lock", detail: "Waiting for confirmation that the previous checkout session is closed." },
  { id: "index", section: "threads", status: "Blocked", title: "Refresh workspace index", subtitle: "Claude · devcroft", meta: "Permission needed", detail: "Waiting to update the repository index." },
  { id: "main", section: "threads", status: "Running", title: "Main", subtitle: "Claude · Opus 4.6 · cluster-service", detail: "Coordinating the token migration and staging changes." },
  { id: "draft", section: "threads", status: "Completed", title: "Implement Read-Only Share Link for Drafts", subtitle: "Claude · cluster-service", detail: "Added read-only sharing and expiration coverage." },
  { id: "contract", section: "threads", status: "Completed", title: "Review the token service contract", subtitle: "Codex · shared-proto", detail: "Verified the RPC request and response schemas." },
];

export const previewRepositories: InspectorItem[] = [
  { id: "cluster-diff", section: "repositories", title: "cluster-service", subtitle: "Write lock · Fix AES-GCM cookie padding", lockOwnerId: "parity", checkpoint: "f82c10e", branch: "main", syncStatus: "↓3", additions: "+142", deletions: "−18", detail: "The token handler resolves permissions and adds payload encryption parity coverage." },
  { id: "config-diff", section: "repositories", title: "qdrant-cloud-config", checkpoint: "9f8e7d6", branch: "main", syncStatus: "↑1 ↓2", additions: "+24", deletions: "−4", detail: "Routes the staging endpoint to cluster-service." },
  { id: "shared-proto", section: "repositories", title: "shared-proto", checkpoint: "3b7a114", branch: "main", syncStatus: "✓ synced", detail: "Shared Go and TypeScript service definitions." },
];

export const previewArtifacts: InspectorItem[] = [
  { id: "token-flow", section: "artifacts", title: "Token Encryption Flow", subtitle: "Interactive HTML", meta: "v3", time: "2h ago", source: "Task #74 · Main", detail: "Interactive sequence diagram mapping cluster-service AES-256-GCM sealing to Traefik middleware validation." },
  { id: "cookie-inspector", section: "artifacts", title: "Cookie Payload Inspector", subtitle: "Interactive HTML", meta: "v2", time: "1h ago", source: "Task #74 · Fix AES-GCM cookie padding", detail: "Inspect the sample AES-256-GCM cookie payload, claims, and expiration TTL." },
  { id: "share-flow", section: "artifacts", title: "Share Modal Preview", subtitle: "Interactive HTML", meta: "v1", time: "2d ago", source: "Task #71 · Main", detail: "Preview a read-only link sharing flow for workspace drafts." },
];

export const previewPullRequests: InspectorItem[] = [
  { id: "pr-74", section: "pull-requests", title: "#74 · cluster-service", subtitle: "Migrate CreateEphemeralDashboardToken RPC", meta: "Open", time: "2h", watched: true, repository: "cluster-service", branch: "devcroft-next/task-74 → main", checkpoint: "d4e5f6a", checks: "Passing", checksDetail: "CI Passing · 14 tests", unresolved: 2, additions: "+142", deletions: "−18", detail: "Moves the dashboard token RPC and verifies cookie encryption parity." },
  { id: "pr-19", section: "pull-requests", title: "#19 · qdrant-cloud-config", subtitle: "Route EphemeralDashboardTokenService", meta: "Draft", time: "1h", watched: false, repository: "qdrant-cloud-config", branch: "devcroft-next/task-74 → main", checkpoint: "9b42e10", checks: "Running", checksDetail: "CI Running · 6 tests", unresolved: 1, additions: "+24", deletions: "−4", detail: "Updates staging routing after the service change merges." },
  { id: "pr-69", section: "pull-requests", title: "#69 · cluster-service", subtitle: "Fix AES-GCM cookie padding mismatch", meta: "Merged", time: "1d", watched: false, repository: "cluster-service", branch: "fix/aes-gcm-padding → main", checkpoint: "7a19c04", checks: "Passing", checksDetail: "CI Passing · 14 tests", additions: "+28", deletions: "−9", detail: "Ships unpadded RawURLEncoding compatibility for Traefik middleware." },
];

export type InboxNotification = {
  id: string;
  workspace: string;
  category: PreviewWorkspace["category"];
  time: string;
  title: string;
  detail: string;
  unread?: boolean;
  pullRequestId?: string;
};

export const previewInbox: InboxNotification[] = [
  { id: "pr-74-ci", category: "Work", workspace: "cluster-service", time: "12m", unread: true, pullRequestId: "pr-74",
    title: "PR #74 · 2 draft comments ready & CI green", detail: "Watched PR in cluster-service passed all 14 unit tests; ready for review submission." },
  { id: "pr-74-comment", category: "Work", workspace: "cluster-service", time: "34m", unread: true, pullRequestId: "pr-74",
    title: "PR #74 · alex-k left a review comment", detail: "Asked to distinguish IAM upstream failure from explicit PermissionDenied." },
  { id: "chromatic", category: "Work", workspace: "qdrant-web-ui", time: "48m", unread: true,
    title: "qdrant-web-ui · Storybook Chromatic build passed", detail: "Visual regression check completed with 0 unexpected snapshots on main." },
  { id: "main-advanced", category: "Work", workspace: "cluster-service", time: "1h", unread: true,
    title: "origin/main advanced +2 commits in cluster-service", detail: "New commits landed on internal/iam/client.go since your last fetch." },
  { id: "shared-proto-release", category: "Work", workspace: "cluster-service", time: "2h", unread: true,
    title: "shared-proto · v1.18.4 release published", detail: "Buf schema registry published updated EphemeralDashboardToken definitions." },
  { id: "surface-rfc", category: "Work", workspace: "qdrant-web-ui", time: "3h", unread: true,
    title: "cloud-design-system · dark surface token RFC approved", detail: "Design systems team signed off on the new monospace syntax color palette." },
  { id: "pr-19-checks", category: "Work", workspace: "cluster-service", time: "4h", pullRequestId: "pr-19",
    title: "PR #19 · staging checks started", detail: "The routing update is running through the staging validation suite." },
  { id: "share-link", category: "Work", workspace: "cluster-service", time: "6h", pullRequestId: "pr-69",
    title: "PR #69 · read-only share links merged", detail: "The draft sharing flow is now on the main branch." },
  { id: "ui-tokens", category: "Work", workspace: "qdrant-web-ui", time: "8h",
    title: "qdrant-web-ui · theme token tests passed", detail: "The theme snapshot suite passed on both light and dark surfaces." },
  { id: "workspace-index", category: "Personal", workspace: "devcroft", time: "12h",
    title: "devcroft · workspace index refreshed", detail: "The index picked up the updated desktop package layout." },
  { id: "dotfiles", category: "Personal", workspace: "chezmoi", time: "1d",
    title: "chezmoi · dotfiles sync completed", detail: "The local workspace is up to date with its remote branch." },
  { id: "contract", category: "Work", workspace: "cluster-service", time: "1d",
    title: "Token service contract review completed", detail: "The review verified the RPC request and response schemas." },
  { id: "helm", category: "Work", workspace: "cluster-service", time: "2d",
    title: "qdrant-cloud-config · Helm templates validated", detail: "The staging overlay renders the updated service route." },
  { id: "design-release", category: "Work", workspace: "qdrant-web-ui", time: "2d",
    title: "cloud-design-system · component release published", detail: "The release includes updates to the input and tooltip primitives." },
];

export const previewConversations: Conversation[] = [
  {
    id: "rpc-migration", kind: "task", number: 74, title: "Migrate “CreateEphemeralDashboardToken” RPC",
    time: "12m", description: "2 repos · 2 PRs", status: "In Progress", badge: "1 approval",
    messages: [
      { id: "request", author: "user", time: "2h ago", note: "spawned from Workspace Chat", artifact: "token-flow",
        markdown: "Migrate `CreateEphemeralDashboardToken` from `cluster-api` into `cluster-service` and update Traefik routing in `qdrant-cloud-config`. Run backend cipher verification in parallel with Codex while updating Helm routing rules." },
      { id: "delegation", author: "devcroft", time: "2h ago", note: "Main", model: "claude-opus-4-6 · high · ~$0.42",
        activity: "8 tool calls · materialized isolated task workspace · delegated 2 children", card: "parity",
        markdown: "I wired up `GetEffectivePermissions` in `cluster-service` (checkpoint `a1b2c3d`) and delegated two parallel child threads with disjoint per-repo write locks:" },
      { id: "child", author: "devcroft", time: "1h ago", note: "Child completed", card: "helm",
        markdown: "**Update Traefik routing & Kustomize overlay** finished updating Traefik routing and Kustomize overlays and released its write lock on `qdrant-cloud-config`." },
      { id: "audit", author: "devcroft", time: "18m ago", note: "Independent review completed", card: "audit",
        markdown: "An independent fresh-context review (**Security & routing audit**) ran in a disposable snapshot (`a1b2c3d`) and flagged 1 security hardening recommendation before merge." },
    ],
    suggestions: ["Start independent review on latest commits", "Inspect pending approval in cluster-service child", "Draft PR #74 rollout checklist"],
    items: [...previewRepositories.slice(0, 2), ...[6, 0, 1, 2, 3].map((index) => previewAgents[index]), ...previewArtifacts.slice(0, 2), ...previewPullRequests.slice(0, 2)],
  },
  {
    id: "rate-limiting", kind: "task", number: 72, title: "Add per-account rate limiting to token RPC", time: "18m", description: "1 repo · uncertain lock", badge: "uncertain", status: "In Progress",
    messages: [{ id: "request", author: "user", time: "18m ago", text: "Add per-account limits for the dashboard token RPC." }],
    items: [{ id: "rate-limiting-repo", section: "repositories", title: "cluster-service", detail: "Dashboard token RPC rate limiting." }, previewAgents[4], previewAgents[8]],
  },
  {
    id: "share-links", kind: "task", number: 71, title: "Implement Read-Only Share Link for Drafts", time: "2d", description: "1 repo · Done", status: "Done",
    messages: [{ id: "request", author: "user", time: "2d ago", text: "Implement a read-only share link for drafts with optional expiration." }],
    items: [{ id: "share-links-repo", section: "repositories", title: "cluster-service", detail: "Read-only draft links and expiration coverage." }, previewAgents[7], previewArtifacts[2], previewPullRequests[2]],
  },
  {
    id: "architecture", kind: "chat", title: "Architecture brainstorm: ephemeral dashboard tokens", time: "3h", description: "Workspace Chat · 3 repos",
    messages: [{ id: "request", author: "user", time: "3h ago", text: "Can the existing dashboard read cookies generated by the new service?" }, { id: "answer", author: "devcroft", time: "3h ago", text: "Yes, if the token format, payload encoding, and padding match the existing implementation." }],
  },
];

export const generalConversations: Conversation[] = [
  { id: "ideas", kind: "chat", title: "Plan a smoother local development loop", time: "2h", description: "Work", messages: [{ id: "request", author: "user", time: "2h ago", text: "How can I make the feedback loop for local development faster?" }] },
  { id: "notes", kind: "chat", title: "Organize my dotfiles", time: "1d", description: "Personal", messages: [{ id: "request", author: "user", time: "1d ago", text: "Help me decide how to organize my shell and editor configuration." }] },
];


export const devcroftConversations: Conversation[] = [
  { id: "workspace-index", kind: "task", number: 32, title: "Refresh workspace index", time: "25m", description: "2 repos", badge: "1 approval", status: "In Progress",
    messages: [{ id: "index-request", author: "user", time: "25m ago", text: "Refresh the workspace index after adding the desktop package." }],
    items: [previewAgents[5]] },
];
