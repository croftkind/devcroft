export type Status = "To Do" | "In Progress" | "Done";

export type Message = {
  id: string;
  author: "user" | "devcroft";
  time: string;
  note?: string;
  markdown?: string;
  text?: string;
  model?: string;
  activity?: string;
  reply?: string;
};

export type InspectorSection = "repositories" | "artifacts" | "pull-requests" | "threads";

export type InspectorItem = {
  id: string;
  section: InspectorSection;
  icon?: "code" | "shield" | "chip";
  title: string;
  subtitle?: string;
  meta?: string;
  additions?: string;
  deletions?: string;
  tone?: "green" | "amber";
  detail: string;
};

export type Conversation = {
  id: string;
  number?: number;
  kind: "task" | "chat";
  title: string;
  time: string;
  description: string;
  status?: Status;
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
  configuration?: {
    repositoryURLs: string[];
    generateIndex: boolean;
  };
};

export const workspaceBasePath = "~/devcroft/workspaces";

export const previewWorkspaces: PreviewWorkspace[] = [
  { id: "cluster-service", name: "cluster-service", initials: "CS", category: "Work", color: "#365bdc", repositoryCount: 3 },
  { id: "devcroft", name: "devcroft", initials: "DC", category: "Personal", color: "#a52d59", repositoryCount: 2 },
  { id: "chezmoi", name: "chezmoi", initials: "CZ", category: "Personal", color: "#b86721", repositoryCount: 1 },
];

export const previewConversations: Conversation[] = [
  {
    id: "rpc-migration",
    kind: "task",
    number: 74,
    title: "Migrate CreateEphemeralDashboardToken RPC",
    time: "1d",
    description: "2 repos · 2 PRs",
    status: "In Progress",
    messages: [
      {
        id: "request",
        author: "user",
        time: "1d ago",
        note: "started task",
        markdown: "We need to migrate `CreateEphemeralDashboardToken` RPC of `EphemeralDashboardTokenService` from `cluster-api` to `cluster-service`. Explore what is necessary across the workspace.",
      },
      {
        id: "summary",
        author: "devcroft",
        time: "1d ago",
        note: "Summary",
        model: "claude-opus-4-6 · high · ~$1.80",
        activity: "47 tool calls · 2 repos indexed · thinking",
        markdown: "Implementation is complete across `cluster-service` and `qdrant-cloud-config` in isolated worktrees. Both PRs and interactive artifacts are linked in the contextual task inspector on the right.\n\n1. **Handler & IAM:** wired `GetEffectivePermissions` and registered the RPC in `service.go:663`.\n2. **Encryption parity:** verified unpadded `RawURLEncoding` against Python test vectors.",
        reply: "implementation",
      },
      {
        id: "follow-up",
        author: "user",
        time: "15h ago",
        markdown: "> We should use GetEffectivePermissions. Let's make sure the staging routing patch is queued right after PR #74 merges.",
      },
    ],
    suggestions: [
      "Implement the RPC with tests now",
      "Compare permissions with Python DB",
      "Draft config and secrets changes",
    ],
    items: [
      {
        id: "cluster-diff", section: "repositories", title: "cluster-service", subtitle: "2 files changed",
        additions: "+142", deletions: "−18", meta: "View diff",
        detail: "The sample change registers the RPC handler and adds encryption parity coverage.",
      },
      {
        id: "config-diff", section: "repositories", title: "qdrant-cloud-config", subtitle: "1 file changed",
        additions: "+24", deletions: "−6", meta: "View diff",
        detail: "The sample change routes the staging endpoint to cluster-service.",
      },
      {
        id: "token-flow", section: "artifacts", title: "Token Encryption Flow", subtitle: "Interactive Diagram",
        detail: "The token flow resolves effective permissions, builds the payload, and returns an encoded token.",
      },
      {
        id: "cookie-inspector", section: "artifacts", icon: "code", title: "Cookie Payload Inspector", subtitle: "Interactive HTML",
        detail: "The sample artifact shows how the cookie payload is encoded and checked for parity.",
      },
      {
        id: "pr-74", section: "pull-requests", title: "PR #74 · cluster-service", subtitle: "CI Passing",
        meta: "1 comment", tone: "green", detail: "Migrates the token RPC and adds parity tests.",
      },
      {
        id: "pr-19", section: "pull-requests", title: "PR #19 · qdrant-cloud-config", subtitle: "Draft · CI Running",
        meta: "1 comment", tone: "amber", detail: "Updates staging routing after the service change merges.",
      },
      {
        id: "parity", section: "threads", icon: "shield", title: "Parity test verifier", meta: "40m", tone: "green",
        detail: "Checks the Go encoding against the Python test vectors.",
      },
      {
        id: "helm", section: "threads", icon: "chip", title: "Helm schema checker", meta: "40m",
        detail: "Checks the staging route against the Helm schema.",
      },
      {
        id: "implementation", section: "threads", title: "Implementation · 31 replies", meta: "15h ago",
        detail: "Use GetEffectivePermissions and queue the staging routing patch after PR #74 merges.",
      },
      {
        id: "summary-thread", section: "threads", title: "Summary discussion · 3 replies", meta: "1d ago",
        detail: "The service and routing changes are tracked in separate pull requests.",
      },
    ],
  },
  {
    id: "jwt-compatibility",
    kind: "chat",
    title: "Discuss JWT cookie encryption compatibility",
    time: "5h",
    description: "4 replies",
    messages: [
      { id: "question", author: "user", time: "5h ago", markdown: "Can the existing dashboard read cookies generated by the new service?" },
      { id: "answer", author: "devcroft", time: "5h ago", markdown: "Compare the payload encoding and padding with the existing Python test vectors." },
    ],
  },
  {
    id: "share-links",
    kind: "task",
    number: 71,
    title: "Add expiring share links to drafts",
    time: "2d",
    description: "1 repo · 1 artifact",
    status: "To Do",
    messages: [
      { id: "request", author: "user", time: "2d ago", note: "started task", markdown: "Explore how to share drafts with links that expire automatically." },
    ],
    items: [
      {
        id: "share-flow", section: "artifacts", title: "Share Link Flow", subtitle: "Interactive Diagram",
        detail: "Create a share link, select an expiration, and revoke the link when it is no longer needed.",
      },
    ],
  },
];
