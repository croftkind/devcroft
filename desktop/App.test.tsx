import { mentionParts, mentionSource, remainingAttachments } from "./screens/conversation/mentions";
import { checkoutGroups, visibleCheckoutRows } from "./screens/checkoutTree";
import { materialMode } from "./ui/materialPolicy";
import { createEventCursor } from "./screens/conversationStream";
import { fileLinkPath, resolveFileLink } from "./screens/fileLinks";
import { isColdWake } from "./screens/coldWake";
import { providerTabLayout } from "./screens/providerTabLayout";
import { expect, open, test } from "nsh/test";
import {
  findCharOnLine,
  findMatchingBracket,
  findTextObjectRange,
  moveParagraph,
  moveWordBackward,
  moveWordEnd,
  moveWordForward,
  splitLines,
  wordAtPosition,
} from "./screens/navigation/vimEditor";
import { createDiffVisualController, extractDiffSideLines } from "./screens/navigation/vimDiff";
import { collectRichTextblocks } from "./screens/navigation/vimRichEditor";
import {
  keyEventToKeystroke,
  navigationMode,
  setNavigationPreset,
  validateTerminalEscapeKey,
} from "./screens/navigation/navigationStore";
import type { DiffLineRange, DiffViewRef } from "nsh/base";
import type {
  ArtifactBodyDto,
  ArtifactRevisionDto,
  ArtifactSummaryDto,
  AttemptDto,
  CleanupSessionResultDto,
  ConversationSnapshotDto,
  TimelineItemDto,
  DataDirectoryInfoDto,
  EventEnvelopeDto,
  InboxItemDto,
  PrDraftCommentDto,
  PrGitHubCommentDto,
  ProfileDto,
  ProviderModelsResultDto,
  PullRequestDiffDto,
  PullRequestDto,
  SessionDiffResultDto,
  SessionDto,
  TaskDetailDto,
  TaskSummaryDto,
  TerminalInfoDto,
  WorkspaceDto,
  WikiEntryDto,
  WikiSummaryDto,
} from "devcroft/native";
import {
  markdownEditorRange,
  markdownPreviewRange,
  parseArtifactAnchors,
  parseMessageAnchors,
  revealMarkdownRange,
} from "./screens/artifactAnchors";
import { buildSafeNotificationContent } from "./screens/notificationCenter";
import { renderWikiLinks, suggestWikiSlug, wikiLinkTarget } from "./screens/wikiLinks";
import { extractHunkPatch, parseUnifiedPatch } from "./screens/hostUtils";
import { ensureModelsLoadedForConfig, getCachedModelsForConfig, resetModelCatalogCache } from "./screens/workspaceModels";

type MockState = {
  dataDir: DataDirectoryInfoDto;
  profiles: ProfileDto[];
  workspaces: WorkspaceDto[];
  sessions: Record<string, SessionDto>;
  tickets: TaskSummaryDto[];
  conversations: Record<string, ConversationSnapshotDto>;
  diffs: Record<string, SessionDiffResultDto>;
  files: Record<string, { content: string; sha: string; readOnly?: boolean; lockedByAttemptId?: string }>;
  terminals: TerminalInfoDto[];
  eventHandler?: (env: EventEnvelopeDto) => void;
  calls: { name: string; args: unknown[] }[];
};

function createFixtureState(): MockState {
  const now = Date.now();
  const profile: ProfileDto = {
    profileId: "prof-work",
    name: "Work",
    ghConfigDir: "/tmp/gh-work",
    useManagedGithubConfig: false,
    githubHost: "",
    gitAuthorName: "Dev User",
    gitAuthorEmail: "dev@example.com",
    sshCommand: "",
    gitSigningFormat: "",
    gitSigningKey: "",
    mcpServersJson: "[]", handoffModel: "",
    instructionsMd: "",
    skillsDir: "",
    providerInstances: [
      {
        providerInstanceId: "pi-codex-1",
        profileId: "prof-work",
        provider: "codex",
        displayName: "Codex Work",
        defaultModel: "gpt-6.2-sol",
        defaultEffort: "high",
        configJson: "{}",
        createdAtMs: now,
        updatedAtMs: now,
      },
      {
        providerInstanceId: "pi-scripted-1",
        profileId: "prof-work",
        provider: "scripted",
        displayName: "Scripted Local",
        defaultModel: "scripted-v1",
        defaultEffort: "",
        configJson: "{}",
        createdAtMs: now,
        updatedAtMs: now,
      },
    ],
    createdAtMs: now,
    updatedAtMs: now,
  };

  const ws: WorkspaceDto = {
    summary: {
      idleCompaction: false, warmCompactionTokens: 80_000,
      workspaceId: "ws-1",
      profileId: "prof-work",
      name: "cluster-platform",
      repoCount: 2,
      activeSessionCount: 1,
      openTaskCount: 1,
      attentionCount: 1,
      runningThreadCount: 1,
      createdAtMs: now,
      updatedAtMs: now,
      accentColor: "#2563eb",
    },
    repoIndexMd: "# cluster-platform\n- api\n- web\n",
    repoIndexUpdatedAtMs: now,
    repos: [
      {
        workspaceRepoId: "repo-api",
        repoName: "api",
        cloneUrl: "/repos/api",
        discoveryRelPath: "repos/api",
        defaultBranch: "main",
        indexedCommitSha: "1111111aaaaaaa",
        removedAtMs: 0,
        createdAtMs: now,
      },
      {
        workspaceRepoId: "repo-web",
        repoName: "web",
        cloneUrl: "/repos/web",
        discoveryRelPath: "repos/web",
        defaultBranch: "main",
        indexedCommitSha: "2222222bbbbbbb",
        removedAtMs: 0,
        createdAtMs: now,
      },
    ],
    sessions: [
      {
        sessionId: "session-1",
        workspaceId: "ws-1",
        title: "Add rate limiting",
        linkedTasks: [],
        cleanupOp: "",
        cleanupPhase: "active",
        checkoutReadyCount: 2,
        checkoutTotalCount: 2,
        checkoutFailedCount: 0,
        runningThreadCount: 1,
        pendingApprovalCount: 1,
        blockerCount: 0,
        uncertainCount: 0, latestAttemptStatus: "", pinned: false, openPrStatus: "",
        createdAtMs: now,
        updatedAtMs: now,
      },
    ],
  };

  const task1: SessionDto = {
    summary: ws.sessions[0],
    linkedTasks: [],
    sessionRelPath: "sessions/session-1",
    mainConversationId: "conv-session-1",
    childConversations: [],
    reviewConversations: [],
    repos: [
      {
        workspaceRepoId: "repo-api",
        sourceRepoId: "repo-api",
        repoName: "api",
        strategy: "cow_clone",
        canonicalRelPath: "sessions/session-1/repos/api",
        branchName: "devcroft/session-1",
        baseRef: "main",
        baseOid: "aaaa1111",
        checkoutPhase: "ready",
        checkoutError: "",
        writeLockAttemptId: "att-1",
        latestCheckpointOid: "cccc3333",
        modified: true,
        linesAdded: 12,
        linesDeleted: 2,
        updatedAtMs: now,
        upstream: "",
        localBranches: ["main", "devcroft/session-1"],
      },
      {
        workspaceRepoId: "repo-web",
        sourceRepoId: "repo-web",
        repoName: "web",
        strategy: "cow_clone",
        canonicalRelPath: "sessions/session-1/repos/web",
        branchName: "devcroft/session-1",
        baseRef: "main",
        baseOid: "bbbb2222",
        checkoutPhase: "ready",
        checkoutError: "",
        writeLockAttemptId: "",
        latestCheckpointOid: "",
        modified: false,
        linesAdded: 0,
        linesDeleted: 0,
        updatedAtMs: now,
        upstream: "",
        localBranches: ["main", "devcroft/session-1"],
      },
    ],
    pullRequests: [],
  };

  const taskConv: ConversationSnapshotDto = {
    warmCompactionMilestone: "",
    summary: {
      conversationId: "conv-session-1",
      workspaceId: "ws-1",
      profileId: "",
      sessionId: "session-1",
      parentConversationId: "",
      pullRequestId: "",
      kind: "session_main",
      title: "Add rate limiting",
      providerInstanceId: "pi-codex-1",
      pinnedRefsJson: "{}",
      activeBackgroundTaskCount: 0,
      activeAttemptStatus: "waiting_for_input",
      queuedCount: 0,
      pendingRequestCount: 1,
      blocked: false,
      revision: 3,
      createdAtMs: now,
      updatedAtMs: now,
    },
    highWaterSeq: 10,
    items: [
      {
        itemId: "item-1",
        conversationId: "conv-session-1",
        itemSeq: 1,
        role: "user",
        kind: "message",
        content: "Implement per-account rate limiting in api.",
        anchorsJson: "[]",
        attemptId: "att-1",
        metadataJson: "{}",
        createdAtMs: now - 10000,
      },
      {
        itemId: "item-2",
        conversationId: "conv-session-1",
        itemSeq: 2,
        role: "assistant",
        kind: "message",
        content: "Adding token bucket limiter in `src/limiter.rs`.",
        anchorsJson: "[]",
        attemptId: "att-1",
        metadataJson: "{}",
        createdAtMs: now - 5000,
      },
    ],
    workRequests: [
      {
        requestId: "req-1",
        commandId: "cmd-1",
        conversationId: "conv-session-1",
        ownerAttemptId: "",
        sourceKind: "user",
        providerInstanceId: "pi-codex-1",
        model: "gpt-6.2-sol",
        effort: "high",
        optionsJson: "{}",
        targetRepos: [],
        anchorsJson: "[]",
        prompt: "Implement per-account rate limiting in api.",
        wakeDepth: 0,
        status: "running",
        createdAtMs: now - 10000,
        updatedAtMs: now - 5000,
        cancelledWhileQueued: false,
        retryable: false,
      },
    ],
    attempts: [
      {
        attemptId: "att-1",
        requestId: "req-1",
        attemptNo: 1,
        status: "waiting_for_input",
        cwd: "/tmp/ws/sessions/session-1/repos",
        lockedRepos: ["api"],
        processPid: 1234,
        processStartMs: now,
        nativeConversationId: "nat-1",
        nativeTurnId: "turn-1",
        summary: "",
        errorMessage: "",
        createdAtMs: now - 10000,
        acknowledgedAtMs: now - 9000,
        completedAtMs: 0,
      },
    ],
    pendingChildRequestIds: [],
    pendingRequests: [
      {
        runtimeRequestId: "rr-perm-1",
        attemptId: "att-1",
        conversationId: "conv-session-1",
        nativeRequestId: "nat-req-1",
        kind: "permission",
        status: "pending",
        title: "Run cargo test in api",
        detail: "Agent requests permission to execute unit tests.",
        options: [],
        decision: "",
        answerJson: "",
        createdAtMs: now - 2000,
        resolvedAtMs: 0,
      },
    ],
    backgroundTasks: [],
    artifactPublications: [],
    liveTraceJson: "",
    delegations: [],
  };

  const chatConv: ConversationSnapshotDto = {
    warmCompactionMilestone: "",
    summary: {
      ...taskConv.summary,
      conversationId: "conv-chat-1",
      sessionId: "session-explore",
      title: "Architecture exploration",
      activeBackgroundTaskCount: 0,
      activeAttemptStatus: "completed",
      pendingRequestCount: 0,
      blocked: false,
      createdAtMs: now - 60000,
      updatedAtMs: now - 30000,
    },
    highWaterSeq: 5,
    items: [
      {
        itemId: "chat-item-1",
        conversationId: "conv-chat-1",
        itemSeq: 1,
        role: "user",
        kind: "message",
        content: "Where should rate limiting live?",
        anchorsJson: "[]",
        attemptId: "chat-att-1",
        metadataJson: "{}",
        createdAtMs: now - 40000,
      },
    ],
    workRequests: [],
    attempts: [],
    pendingChildRequestIds: [],
    pendingRequests: [],
    backgroundTasks: [],
    artifactPublications: [],
    liveTraceJson: "",
    delegations: [],
  };

  const exploration: SessionDto = {
    summary: {
      ...task1.summary, sessionId: "session-explore", title: chatConv.summary.title,
      runningThreadCount: 0, pendingApprovalCount: 0, checkoutReadyCount: 0, checkoutTotalCount: 0,
      linkedTasks: [], createdAtMs: chatConv.summary.createdAtMs, updatedAtMs: chatConv.summary.updatedAtMs,
    },
    linkedTasks: [],
    sessionRelPath: "sessions/session-explore",
    mainConversationId: chatConv.summary.conversationId,
    childConversations: [],
    reviewConversations: [],
    repos: [],
    pullRequests: [],
  };
  ws.sessions.push(exploration.summary);
  const ticket: TaskSummaryDto = {
    taskId: "ticket-7", taskNumber: 7, updatedAtMs: now, title: "Limit account requests", status: "in_progress", parentTaskId: "", archivedAtMs: 0,
    progress: { subtaskDone: 0, subtaskTotal: 0, checklistDone: 0, checklistTotal: 0, prMerged: 0, prTotal: 0, activeSessionCount: 0, sessionCount: 0 },
  };

  const diffPatch = [
    "diff --git a/src/limiter.rs b/src/limiter.rs",
    "--- a/src/limiter.rs",
    "+++ b/src/limiter.rs",
    "@@ -1,3 +1,4 @@",
    " pub fn check_limit() -> bool {",
    "-    true",
    "+    // Enforce per-account quota",
    "+    true",
    " }",
  ].join("\n");

  return {
    dataDir: {
      activeDir: "/Users/dev/devcroft",
      savedDir: "",
      defaultDir: "/Users/dev/devcroft",
      overriddenByEnv: false,
      restartRequired: false,
    },
    profiles: [profile],
    workspaces: [ws],
    sessions: { "session-1": task1, "session-explore": exploration },
    tickets: [ticket],
    conversations: { "conv-session-1": taskConv, "conv-chat-1": chatConv },
    diffs: {
      "against_base:": {
        sessionId: "session-1",
        mode: "against_base",
        repos: [
          {
            workspaceRepoId: "repo-api",
            repoName: "api",
            baseOid: "aaaa1111",
            headOid: "cccc3333",
            unifiedPatch: diffPatch,
            linesAdded: 2,
            linesDeleted: 1,
            dirty: false,
            baseRef: "main",
            branchName: "devcroft/session-1",
          },
        ],
      },
      "uncommitted:": {
        sessionId: "session-1",
        mode: "uncommitted",
        repos: [],
      },
      "attempt_checkpoint:att-1": {
        sessionId: "session-1",
        mode: "attempt_checkpoint",
        repos: [
          {
            workspaceRepoId: "repo-api",
            repoName: "api",
            baseOid: "aaaa1111",
            headOid: "cccc3333",
            unifiedPatch: diffPatch,
            linesAdded: 2,
            linesDeleted: 1,
            dirty: false,
            baseRef: "main",
            branchName: "devcroft/session-1",
          },
        ],
      },
    },
    files: {
      "session_repo:session-1:repo-api:src/limiter.rs": {
        content: "pub fn check_limit() -> bool {\n    true\n}\n",
        sha: "sha-api-v1",
        readOnly: true,
        lockedByAttemptId: "att-1",
      },
      "session_repo:session-1:repo-web:src/app.ts": {
        content: "export const version = 1;\n",
        sha: "sha-web-v1",
        readOnly: false,
        lockedByAttemptId: "",
      },
      "workspace_root::repo-api:src/limiter.rs": {
        content: "// workspace root copy\npub fn check_limit() -> bool { true }\n",
        sha: "sha-ws-v1",
      },
    },
    terminals: [],
    calls: [],
  };
}

const clone = <T,>(v: T): T => JSON.parse(JSON.stringify(v));

function buildNativeMocks(state: MockState) {
  resetModelCatalogCache();
  const record = (name: string, args: unknown[]) => state.calls.push({ name, args });
  const enqueueWork = async (args: unknown[]): Promise<import("devcroft/native").EnqueueWorkResultDto> => {
  const [, , , convId, providerInstanceId, model, effort, , prompt, targetRepos, anchorsJson] = args as [
    string,
    string,
    string,
    string,
    string,
    string,
    string,
    string,
    string,
    string[],
    string,
  ];
  const conv = state.conversations[convId];
  if (conv) {
    conv.summary.providerInstanceId = providerInstanceId;
    conv.items = [
      ...conv.items,
      {
        itemId: `item-${conv.items.length + 1}`,
        conversationId: convId,
        itemSeq: conv.items.length + 1,
        role: "user",
        kind: "message",
        content: prompt,
        anchorsJson,
        attemptId: "att-new",
        metadataJson: "{}",
        createdAtMs: Date.now(),
      },
    ];
    conv.workRequests = [
      ...conv.workRequests,
      {
        requestId: `req-${conv.workRequests.length + 1}`,
        commandId: "cmd",
        conversationId: convId,
        ownerAttemptId: "",
        sourceKind: "user",
        providerInstanceId,
        model,
        effort,
        optionsJson: "{}",
        targetRepos: targetRepos ?? [],
        anchorsJson,
        prompt,
        wakeDepth: 0,
        status: "running",
        createdAtMs: Date.now(),
        updatedAtMs: Date.now(),
        cancelledWhileQueued: false,
        retryable: false,
      },
    ];
  }
  return { workRequest: null, attempt: null, userItem: null, conversationRevision: 1, deduplicated: false };
  };
  return {
    "WikiHost.list": async () => [],
    "WikiHost.search": async () => [],
    "WikiHost.subscribe": async () => ({ close: () => {} }),
    "InboxHost.list": async () => ({ items: [], unreadCount: 0, highWaterSeq: 0 }),
    "InboxHost.listAgentSessions": async () => ({ sessions: [], attention: [] }),
    "InboxHost.subscribe": async () => ({ close: () => {} }),
    "HostBridge.toolbarSymbol": () => null,
    "HostBridge.prefersOpaqueSurfaces": false,
    "HostBridge.observeDisplayOptions": () => ({ close() {} }),
    "HostBridge.connect": async () => {
      record("HostBridge.connect", []);
      return {
        hostId: "host-test-1",
        channel: "stable",
        protocolMajor: 6,
        checkoutStrategy: "cow_clone",
        dataDir: state.dataDir.activeDir,
        dataDirOverriddenByEnv: state.dataDir.overriddenByEnv,
        hostUpdateAvailable: false,
        devMode: state.dataDir.overriddenByEnv,
        hostLogPath: `${state.dataDir.activeDir}/logs/host.log`,
      };
    },
    "HostBridge.getDataDirectory": async () => clone(state.dataDir),
    "HostBridge.setDataDirectory": async (dir: string) => {
      record("HostBridge.setDataDirectory", [dir]);
      state.dataDir = {
        ...state.dataDir,
        savedDir: dir,
        restartRequired: dir.length > 0 && dir !== state.dataDir.activeDir,
      };
      return clone(state.dataDir);
    },
    "HostBridge.stopHost": async () => {
      record("HostBridge.stopHost", []);
      return true;
    },
    "HostBridge.listProfiles": async () => clone(state.profiles),
    "HostBridge.getUsageSummary": async ({ profileId: _profileId }: import("devcroft/native").AppGetUsageSummaryInput) => [],
    "HostBridge.getGitHubAccount": async (profileId: string) => {
      const profile = state.profiles.find((item) => item.profileId === profileId);
      return profile?.useManagedGithubConfig ? "" : "current-user";
    },
    "HostBridge.upsertProfile": async (request: import("devcroft/native").AppUpsertProfileInput) => {
      const args: unknown[] = [undefined, request.profileId, request.name, request.ghConfigDir, request.gitAuthorName, request.gitAuthorEmail, request.sshCommand, request.instructionsMd, request.skillsDir, request.providerInstances, request.useManagedGithubConfig, request.githubHost, request.gitSigningFormat, request.gitSigningKey, request.mcpServersJson];
      record("HostBridge.upsertProfile", args);
      const [
        ,
        profileId,
        name,
        ghConfigDir,
        gitAuthorName,
        gitAuthorEmail,
        sshCommand,
        instructionsMd,
        skillsDir,
        instances,
        useManagedGithubConfig,
        githubHost,
        gitSigningFormat,
        gitSigningKey,
        mcpServersJson,
      ] = args as [
        string,
        string,
        string,
        string,
        string,
        string,
        string,
        string,
        string,
        Array<{
          providerInstanceId: string;
          provider: string;
          displayName: string;
          defaultModel: string;
          defaultEffort: string;
          configJson: string;
        }>,
        boolean,
        string | undefined,
        string | undefined,
        string | undefined,
        string | undefined,
      ];
      const existing = state.profiles.find((p) => p.profileId === profileId);
      const now = Date.now();
      const id = existing?.profileId ?? `prof-${state.profiles.length + 1}`;
      const saved: ProfileDto = {
        profileId: id,
        name,
        ghConfigDir: ghConfigDir ?? "",
        useManagedGithubConfig,
        githubHost: githubHost ?? "",
        gitAuthorName: gitAuthorName ?? "",
        gitAuthorEmail: gitAuthorEmail ?? "",
        sshCommand: sshCommand ?? "",
        gitSigningFormat: gitSigningFormat ?? "",
        gitSigningKey: gitSigningKey ?? "",
        mcpServersJson: mcpServersJson ?? "[]", handoffModel: request.handoffModel,
        instructionsMd: instructionsMd ?? "",
        skillsDir: skillsDir ?? "",
        providerInstances: (instances ?? []).map((inst, idx) => ({
          providerInstanceId: inst.providerInstanceId || `pi-${id}-${idx + 1}`,
          profileId: id,
          provider: inst.provider,
          displayName: inst.displayName,
          defaultModel: inst.defaultModel,
          defaultEffort: inst.defaultEffort,
          configJson: inst.configJson || "{}",
          createdAtMs: now,
          updatedAtMs: now,
        })),
        createdAtMs: existing?.createdAtMs ?? now,
        updatedAtMs: now,
      };
      state.profiles = existing
        ? state.profiles.map((p) => (p.profileId === saved.profileId ? saved : p))
        : [...state.profiles, saved];
      return clone(saved);
    },
    "HostBridge.deleteProfile": async (request: import("devcroft/native").AppDeleteProfileInput) => {
      const args: unknown[] = [undefined, request.profileId];
      record("HostBridge.deleteProfile", args);
      throw new Error("profile is still referenced by workspace 'cluster-platform'");
    },
    "HostBridge.listProviderModels": async (request: import("devcroft/native").AppListProviderModelsInput) => {
      const args: unknown[] = [request.providerInstanceId, request.provider, request.forceRefresh];
      record("HostBridge.listProviderModels", args);
      const [, provider] = args as [string, string];
      if (provider === "scripted") {
        return {
          provider: "scripted",
          live: true,
          note: "",
          models: [
            {
              slug: "scripted-v1",
              displayName: "Scripted v1",
              description: "Deterministic local test provider",
              isDefault: true,
              defaultEffort: "",
              supportedEfforts: [],
            },
          ],
        };
      }
      if (provider === "codex" || provider === "") {
        return {
          provider: "codex",
          live: true,
          note: "",
          models: [
            {
              slug: "gpt-6.2-sol",
              displayName: "GPT-6.2-Sol",
              description: "Fast, go-to model for coding.",
              isDefault: true,
              defaultEffort: "low",
              supportedEfforts: [
                { value: "low", description: "Fast responses with lighter reasoning" },
                { value: "medium", description: "Balanced speed and depth" },
                { value: "high", description: "Greater reasoning depth" },
                { value: "xhigh", description: "Extra high reasoning depth" },
                { value: "max", description: "Maximum reasoning depth" },
                { value: "ultra", description: "Maximum reasoning with automatic task delegation" },
                { value: "persistent", description: "Extended reasoning" },
              ],
            },
            {
              slug: "gpt-6.2-astra",
              displayName: "GPT-6.2-Astra",
              description: "Most capable model for complex coding.",
              isDefault: false,
              defaultEffort: "high",
              supportedEfforts: [
                { value: "low", description: "Fast responses" },
                { value: "high", description: "Greater reasoning depth" },
                { value: "ultra", description: "Maximum reasoning with automatic task delegation" },
              ],
            },
          ],
        };
      }
      return {
        provider,
        live: false,
        note: `Live ${provider} model discovery is scheduled for Milestone 3.`,
        models: [],
      };
    },
    "HostBridge.openExternalEditor": async (request: import("devcroft/native").AppOpenExternalEditorInput) => {
      const args: unknown[] = [request.editor, request.workspaceId, request.relPath];
      record("HostBridge.openExternalEditor", args);
      return true;
    },
    "HostBridge.prepareDraftFile": async (path: string) => draftImage(path),
    "HostBridge.captureScreenshot": async () => draftImage("/tmp/captured.png"),
    "HostBridge.draftOriginal": async (path: string) => {
      record("HostBridge.draftOriginal", [path]);
      return draftImage(path).thumbnailDataUrl;
    },
    "HostBridge.savePastedImage": async (request: import("devcroft/native").AppSavePastedImageInput) => {
      const args: unknown[] = [request.mime, request.data];
      record("HostBridge.savePastedImage", args);
      return draftImage("/tmp/direct-paste.png");
    },
    "HostBridge.pasteClipboardImage": async (...args: unknown[]) => {
      record("HostBridge.pasteClipboardImage", args);
      return draftImage("/tmp/clipboard-pasted.png");
    },
    "HostBridge.detectEnvironment": async () => ({
      gitUserName: "Ada Lovelace",
      gitUserEmail: "ada@example.com",
      codexAvailable: true,
      claudeAvailable: true,
      antigravityAvailable: false,
      opencodeAvailable: false,
      defaultCodexHome: "/Users/dev/.codex",
      defaultClaudeDir: "/Users/dev/.claude",
      defaultGhConfigDir: "/Users/dev/.config/gh",
    }),

    "WorkspaceHost.list": async () => clone(state.workspaces.map((w) => w.summary)),
    "WorkspaceHost.listDirtySessions": async () => [],
    "WorkspaceHost.get": async (wsId: string) => {
      const ws = state.workspaces.find((w) => w.summary.workspaceId === wsId);
      if (!ws) throw new Error(`workspace ${wsId} not found`);
      return clone(ws);
    },
    "WorkspaceHost.create": async (request: import("devcroft/native").WorkspaceCreateInput) => {
      const args: unknown[] = [request.commandId, request.profileId, request.name, request.cloneUrls, request.accentColor];
      record("WorkspaceHost.create", args);
      const [, profileId, name, urls, accentColor] = args as [string, string, string, string[], string];
      const ws: WorkspaceDto = {
        summary: {
          idleCompaction: false, warmCompactionTokens: 80_000,
          workspaceId: `ws-${state.workspaces.length + 1}`,
          profileId,
          name,
          repoCount: urls.length,
          activeSessionCount: 0,
          openTaskCount: 1,
          attentionCount: 0,
          runningThreadCount: 0,
          createdAtMs: Date.now(),
          updatedAtMs: Date.now(),
          accentColor,
        },
        repoIndexMd: "",
        repoIndexUpdatedAtMs: 0,
        repos: urls.map((u, idx) => ({
          workspaceRepoId: `repo-new-${idx}`,
          repoName: u.split("/").pop()?.replace(/\.git$/, "") || `repo-${idx}`,
          cloneUrl: u,
          discoveryRelPath: `repos/repo-${idx}`,
          defaultBranch: "main",
          indexedCommitSha: "",
          removedAtMs: 0,
          createdAtMs: Date.now(),
        })),
        sessions: [],

      };
      state.workspaces = [...state.workspaces, ws];
      return ws;
    },
    "WorkspaceHost.update": async (request: import("devcroft/native").WorkspaceUpdateInput) => {
      const args: unknown[] = [undefined, request.workspaceId, request.name, request.profileId, request.accentColor];
      record("WorkspaceHost.update", args);
      const [, wsId, name, profileId, accentColor] = args as [string, string, string, string, string];
      const ws = state.workspaces.find((w) => w.summary.workspaceId === wsId);
      if (!ws) throw new Error(`workspace ${wsId} not found`);
      ws.summary.name = name;
      ws.summary.profileId = profileId;
      ws.summary.accentColor = accentColor;
      ws.summary.idleCompaction = request.idleCompaction;
      ws.summary.warmCompactionTokens = request.warmCompactionTokens;
      ws.summary.updatedAtMs = Date.now();
      return clone(ws);
    },
    "WorkspaceHost.delete": async () => true,
    "WorkspaceHost.addRepo": async ({ workspaceId: wsId, cloneUrl }: import("devcroft/native").WorkspaceAddRepoInput) => {
      const ws = state.workspaces.find((w) => w.summary.workspaceId === wsId)!;
      ws.repos = [
        ...ws.repos,
        {
          workspaceRepoId: `repo-added-${ws.repos.length}`,
          repoName: cloneUrl.split("/").pop()?.replace(/\.git$/, "") || "added",
          cloneUrl,
          discoveryRelPath: "repos/added",
          defaultBranch: "main",
          indexedCommitSha: "",
          removedAtMs: 0,
          createdAtMs: Date.now(),
        },
      ];
      return { ...ws };
    },
    "WorkspaceHost.repoUsage": async (_id: string) => ({ agentRepoIds: [] as string[], terminalRepoIds: [] as string[] }),
    "WorkspaceHost.removeRepo": async ({ workspaceId: wsId, workspaceRepoId: repoId }: import("devcroft/native").WorkspaceRemoveRepoInput) => {
      const ws = state.workspaces.find((w) => w.summary.workspaceId === wsId)!;
      record("WorkspaceHost.removeRepo", [wsId, repoId]);
      ws.repos = ws.repos.filter((r) => r.workspaceRepoId !== repoId);
      return { ...ws };
    },
    "WorkspaceHost.refreshRepoIndex": async ({ workspaceId: wsId }: import("devcroft/native").WorkspaceRefreshRepoIndexInput) => {
      const ws = state.workspaces.find((w) => w.summary.workspaceId === wsId)!;
      ws.repoIndexMd = "# Refreshed Index";
      return { ...ws };
    },
    "WorkspaceHost.createSession": async (request: import("devcroft/native").WorkspaceCreateSessionInput) => {
      const args: unknown[] = [request.commandId, request.workspaceId, request.taskIds, request.providerInstanceId, request.initialPrompt, request.model, request.effort, request.optionsJson, request.anchorsJson, request.continuation];
      record("WorkspaceHost.createSession", args);
      const [command, wsId, ticketIds, provider, prompt, model, effort, options, anchors] =
        args as [string, string, string[], string, string, string, string, string, string];
      const id = `session-${Object.keys(state.sessions).length + 1}`;
      const conversationId = `conv-${id}`;
      const title = prompt.slice(0, 60);
      const now = Date.now();
      const linkedTasks = state.tickets.filter((ticket) => ticketIds.includes(ticket.taskId))
        .map((ticket) => ({ ...ticket, implementation: true }));
      const summary = {
        sessionId: id, workspaceId: wsId, title, linkedTasks, cleanupOp: "", cleanupPhase: "active",
        checkoutReadyCount: 0, checkoutTotalCount: 0, checkoutFailedCount: 0, runningThreadCount: 0,
        pendingApprovalCount: 0, blockerCount: 0, uncertainCount: 0, latestAttemptStatus: "", pinned: false, openPrStatus: "", createdAtMs: now, updatedAtMs: now,
      };
      const session: SessionDto = {
        summary, sessionRelPath: `sessions/${id}`, mainConversationId: conversationId,
        repos: [], childConversations: [], reviewConversations: [], linkedTasks, pullRequests: [],
      };
      state.sessions[id] = session;
      state.conversations[conversationId] = {
        warmCompactionMilestone: "",
        summary: {
          conversationId, workspaceId: wsId, profileId: "", sessionId: id, parentConversationId: "",
          pullRequestId: "", kind: "session_main", title, providerInstanceId: provider, pinnedRefsJson: "{}",
          activeBackgroundTaskCount: 0,
          activeAttemptStatus: "unspecified", queuedCount: 0, pendingRequestCount: 0, blocked: false,
          revision: 1, createdAtMs: now, updatedAtMs: now,
        },
        highWaterSeq: 1, items: [], workRequests: [], attempts: [], pendingChildRequestIds: [],
        backgroundTasks: [],
        pendingRequests: [], artifactPublications: [], delegations: [], liveTraceJson: "",
      };
      await enqueueWork([command, wsId, "", conversationId, provider, model, effort, options, prompt, [], anchors]);
      const workspace = state.workspaces.find((entry) => entry.summary.workspaceId === wsId)!;
      workspace.sessions = [summary, ...workspace.sessions];
      return clone(session);
    },
    "WorkspaceHost.getSession": async ({ workspaceId: _wsId, sessionId }: import("devcroft/native").WorkspaceGetSessionInput) => clone(state.sessions[sessionId]),
    "WorkspaceHost.retrySessionCheckouts": async ({ workspaceId: _wsId, sessionId }: import("devcroft/native").WorkspaceRetrySessionCheckoutsInput) => clone(state.sessions[sessionId]),
    "WorkspaceHost.setSessionPinned": async ({ workspaceId, sessionId, pinned }: import("devcroft/native").WorkspaceSetSessionPinnedInput) => {
      const session = state.sessions[sessionId];
      session.summary.pinned = pinned;
      const workspace = state.workspaces.find((entry) => entry.summary.workspaceId === workspaceId)!;
      workspace.sessions = workspace.sessions.map((entry) => entry.sessionId === sessionId ? session.summary : entry);
      return clone(session.summary);
    },
    "WorkspaceHost.renameSession": async ({ workspaceId, sessionId, title }: import("devcroft/native").WorkspaceRenameSessionInput) => {
      record("WorkspaceHost.renameSession", [undefined, workspaceId, sessionId, title]);
      const session = state.sessions[sessionId];
      session.summary.title = title;
      const workspace = state.workspaces.find((entry) => entry.summary.workspaceId === workspaceId)!;
      workspace.sessions = workspace.sessions.map((entry) => entry.sessionId === sessionId ? session.summary : entry);
      return clone(session);
    },
    "WorkspaceHost.checkoutSessionRepos": async ({ workspaceId, sessionId, repos }: import("devcroft/native").WorkspaceCheckoutSessionReposInput) => {
      record("WorkspaceHost.checkoutSessionRepos", [undefined, workspaceId, sessionId, repos]);
      const session = state.sessions[sessionId];
      session.repos = repos.flatMap(({ workspaceRepoId }) => {
        const repo = state.sessions["session-1"].repos.find((entry) => entry.workspaceRepoId === workspaceRepoId);
        return repo ? [{ ...repo, canonicalRelPath: `sessions/${sessionId}/repos/${repo.repoName}`, modified: false, writeLockAttemptId: "" }] : [];
      });
      return clone(session);
    },
    "WorkspaceHost.updateSessionRepoBase": async ({ workspaceId, sessionId, workspaceRepoId, baseRef }: import("devcroft/native").WorkspaceUpdateSessionRepoBaseInput) => {
      record("WorkspaceHost.updateSessionRepoBase", [workspaceId, sessionId, workspaceRepoId, baseRef]);
      const session = state.sessions[sessionId];
      session.repos = session.repos.map((entry) =>
        entry.workspaceRepoId === workspaceRepoId ? { ...entry, baseRef } : entry,
      );
      for (const diff of Object.values(state.diffs)) {
        diff.repos = diff.repos.map((entry) =>
          entry.workspaceRepoId === workspaceRepoId ? { ...entry, baseRef } : entry,
        );
      }
      return clone(session);
    },
    "TaskHost.list": async () => clone(state.tickets),
    "TaskHost.get": async ({ taskId }: import("devcroft/native").TaskGetInput): Promise<TaskDetailDto> => ({
      summary: clone(state.tickets.find((task) => task.taskId === taskId)!),
      description: "", subtasks: [], comments: [], sessions: [], artifacts: [], pullRequests: [],
    }),
    "TaskHost.linkSession": async ({ workspaceId: _workspaceId, sessionId, taskId: ticketId }: import("devcroft/native").TaskLinkSessionInput) => {
      const ticket = state.tickets.find((entry) => entry.taskId === ticketId)!;
      const session = state.sessions[sessionId];
      session.linkedTasks = [...session.linkedTasks, { ...ticket, implementation: false }];
      session.summary.linkedTasks = session.linkedTasks;
    },
    "TaskHost.unlinkSession": async ({ workspaceId: _workspaceId, sessionId, taskId: ticketId }: import("devcroft/native").TaskUnlinkSessionInput) => {
      const session = state.sessions[sessionId];
      session.linkedTasks = session.linkedTasks.filter((entry) => entry.taskId !== ticketId);
      session.summary.linkedTasks = session.linkedTasks;
    },
    "WorkspaceHost.inspectSessionCleanup": async ({ workspaceId: _wsId, sessionId }: import("devcroft/native").WorkspaceInspectSessionCleanupInput): Promise<CleanupSessionResultDto> => {
      record("WorkspaceHost.inspectSessionCleanup", [sessionId]);
      return {sessionId, cleanupOp: "", cleanupPhase: "active", deleted: false,
        warnings: [{workspaceRepoId: "repo-api", repoName: "api", uncommittedFileCount: 1, localOnlyCommitCount: 1}],
        artifacts: []};
    },
    "WorkspaceHost.archiveSession": async ({ workspaceId: _wsId, sessionId, deleteArtifacts }: import("devcroft/native").WorkspaceArchiveSessionInput) => {
      record("WorkspaceHost.archiveSession", [sessionId, deleteArtifacts]);
      return {sessionId, cleanupOp: "archive", cleanupPhase: "archived", deleted: false, warnings: [], artifacts: []};
    },
    "WorkspaceHost.deleteSession": async ({ workspaceId: wsId, sessionId, deleteArtifacts }: import("devcroft/native").WorkspaceDeleteSessionInput) => {
      record("WorkspaceHost.deleteSession", [sessionId, deleteArtifacts]);
      const ws = state.workspaces.find((w) => w.summary.workspaceId === wsId)!;
      ws.sessions = ws.sessions.filter((task) => task.sessionId !== sessionId);
      delete state.sessions[sessionId];
      return {sessionId, cleanupOp: "delete", cleanupPhase: "deleted", deleted: true, warnings: [], artifacts: []};
    },
    "WorkspaceHost.getSessionDiff": async ({ workspaceId: _wsId, sessionId: _sessionId, mode, attemptId }: import("devcroft/native").WorkspaceGetSessionDiffInput) => {
      record("WorkspaceHost.getSessionDiff", [mode, attemptId]);
      const diff = state.diffs[`${mode}:${attemptId}`];
      return diff?.sessionId === _sessionId ? diff : { sessionId: _sessionId, mode, repos: [] };
    },
    "WorkspaceHost.inspectWorkspaceStorage": async (workspaceId: string): Promise<import("devcroft/native").WorkspaceStorageReportDto> => {
      record("WorkspaceHost.inspectWorkspaceStorage", [workspaceId]);
      return {
        workspaceId,
        totalSessionBytes: 0,
        totalBuildArtifactBytes: 0,
        prCheckoutsBytes: 0,
        discoveryReposBytes: 0,
        prCheckoutCount: 0,
        orphanedSessionDirCount: 0,
        sessions: [],
        policy: {
          autoArchiveMergedPrs: false,
          mergedPrGraceHours: 24,
          autoArchiveIdleEnabled: false,
          idleDays: 14,
          pruneStalePrCheckoutsEnabled: true,
          prCheckoutIdleDays: 14,
          updatedAtMs: 0,
        },
      };
    },
    "WorkspaceHost.updateWorkspaceCleanupPolicy": async (input: import("devcroft/native").WorkspaceUpdateCleanupPolicyInput): Promise<import("devcroft/native").WorkspaceCleanupPolicyDto> => {
      record("WorkspaceHost.updateWorkspaceCleanupPolicy", [input]);
      return {
        autoArchiveMergedPrs: input.autoArchiveMergedPrs,
        mergedPrGraceHours: input.mergedPrGraceHours,
        autoArchiveIdleEnabled: input.autoArchiveIdleEnabled,
        idleDays: input.idleDays,
        pruneStalePrCheckoutsEnabled: input.pruneStalePrCheckoutsEnabled,
        prCheckoutIdleDays: input.prCheckoutIdleDays,
        updatedAtMs: Date.now(),
      };
    },
    "WorkspaceHost.bulkCleanupWorkspace": async (input: import("devcroft/native").WorkspaceBulkCleanupInput): Promise<import("devcroft/native").BulkCleanupWorkspaceResultDto> => {
      record("WorkspaceHost.bulkCleanupWorkspace", [input]);
      return {
        archivedSessionCount: 0,
        cleanedBuildDirCount: 0,
        prunedPrCheckoutCount: 0,
        skippedSessionCount: 0,
        reclaimedBytes: 0,
        archivedSessionIds: [],
        skippedReasons: [],
      };
    },
    "ThreadHost.deleteGeneralChat": async (request: import("devcroft/native").ThreadDeleteGeneralChatInput) => {
      const args: unknown[] = [undefined, request.profileId, request.conversationId];
      record("ThreadHost.deleteGeneralChat", args);
      const [, , convId] = args as string[];
      delete state.conversations[convId];
      return true;
    },
    "ThreadHost.renameConversation": async (request: import("devcroft/native").ThreadRenameConversationInput) => {
      const args: unknown[] = [undefined, request.workspaceId, request.profileId, request.conversationId, request.title];
      record("ThreadHost.renameConversation", args);
      const [, , , convId, title] = args as string[];
      const snap = state.conversations[convId];
      snap.summary = { ...snap.summary, title, revision: snap.summary.revision + 1 };
      return clone(snap.summary);
    },
    "ThreadHost.listConversations": async ({ workspaceId: wsId, profileId: profId, sessionId, kind }: import("devcroft/native").ThreadListConversationsInput) =>
      clone(
        Object.values(state.conversations)
          .map((c) => c.summary)
          .filter(
            (s) =>
              (!wsId || s.workspaceId === wsId)
              && (!profId || s.profileId === profId)
              && (!sessionId || s.sessionId === sessionId)
              && (!kind || s.kind === kind),
          ),
      ),
    "ThreadHost.getConversation": async ({ workspaceId: _wsId, profileId: _profId, conversationId: convId, limit, beforeItemSeq: before }: import("devcroft/native").ThreadGetConversationInput) => {
      const snap = clone(state.conversations[convId]);
      snap.items = snap.items.filter((item) => !before || item.itemSeq < before).slice(-(limit ?? 100));
      return snap;
    },
    "ThreadHost.createConversation": async (request: import("devcroft/native").ThreadCreateConversationInput) => {
      const args: unknown[] = [undefined, request.workspaceId, request.profileId, request.sessionId, request.parentConversationId, request.pullRequestId, request.kind, request.title, request.providerInstanceId];
      record("ThreadHost.createConversation", args);
      const [, wsId, profId, sessionId, parentConversationId, pullRequestId, kind, title, providerInstanceId] = args as string[];
      const convId = `conv-new-${Object.keys(state.conversations).length + 1}`;
      const snap: ConversationSnapshotDto = {
        warmCompactionMilestone: "",
        summary: {
          conversationId: convId,
          workspaceId: wsId,
          profileId: profId || "",
          sessionId: sessionId || "",
          parentConversationId: parentConversationId || "",
          pullRequestId: pullRequestId || "",
          kind,
          title,
          providerInstanceId,
          pinnedRefsJson: "{}",
          activeBackgroundTaskCount: 0,
          activeAttemptStatus: "unspecified",
          queuedCount: 0,
          pendingRequestCount: 0,
          blocked: false,
          revision: 0,
          createdAtMs: Date.now(),
          updatedAtMs: Date.now(),
        },
        highWaterSeq: 1,
        items: [],
        workRequests: [],
        attempts: [],
        pendingChildRequestIds: [],
        pendingRequests: [],
        backgroundTasks: [],
        artifactPublications: [],
    liveTraceJson: "",
        delegations: [],
      };
      state.conversations[convId] = snap;
      if (kind === "session_child" && sessionId && state.sessions[sessionId]) {
        state.sessions[sessionId].childConversations = [...state.sessions[sessionId].childConversations, snap.summary];
      }
      return clone(snap);
    },
    "ThreadHost.enqueueWork": async (request: import("devcroft/native").ThreadEnqueueWorkInput) => {
      const args: unknown[] = [request.commandId, request.workspaceId, request.profileId, request.conversationId, request.providerInstanceId, request.model, request.effort, request.optionsJson, request.prompt, request.targetRepos, request.anchorsJson, request.expectedRevision];
      record("ThreadHost.enqueueWork", args);
      return enqueueWork(args);
    },
    "ThreadHost.listBriefSources": async () => [{sourceId:"i-1",excerpt:"Keep CSV headers"}],
    "ThreadHost.delegateChild": async (request: import("devcroft/native").ThreadDelegateChildInput) => {
      const args: unknown[] = [request.commandId, request.workspaceId, request.sessionId, request.title, request.prompt, request.providerInstanceId, request.model, request.effort, request.optionsJson, request.targetRepos, request.briefSourceIds];
      record("ThreadHost.delegateChild", args);
      const [, wsId, sessionId, title, prompt, providerInstanceId, model, effort, optionsJson, targetRepos] = args as [
        string,
        string,
        string,
        string,
        string,
        string,
        string,
        string,
        string,
        string[],
      ];
      const task = state.sessions[sessionId];
      const convId = `conv-child-${Object.keys(state.conversations).length + 1}`;
      const reqId = `req-${convId}`;
      const delId = `del-${convId}`;
      const now = Date.now();
      const childSnap: ConversationSnapshotDto = {
        warmCompactionMilestone: "",
        summary: {
          conversationId: convId,
          workspaceId: wsId,
          profileId: "",
          sessionId,
          parentConversationId: task?.mainConversationId ?? "",
          pullRequestId: "",
          kind: "session_child",
          title,
          providerInstanceId,
          pinnedRefsJson: "{}",
          activeBackgroundTaskCount: 0,
          activeAttemptStatus: "running",
          queuedCount: 0,
          pendingRequestCount: 0,
          blocked: false,
          revision: 1,
          createdAtMs: now,
          updatedAtMs: now,
        },
        highWaterSeq: 1,
        items: [
          {
            itemId: `item-${convId}-1`,
            conversationId: convId,
            itemSeq: 1,
            role: "user",
            kind: "message",
            content: prompt,
            anchorsJson: "[]",
            attemptId: `att-${convId}`,
            metadataJson: "{}",
            createdAtMs: now,
          },
        ],
        workRequests: [
          {
            requestId: reqId,
            commandId: "cmd-del-req",
            conversationId: convId,
            ownerAttemptId: "",
            sourceKind: "parent_delegation",
            providerInstanceId,
            model,
            effort,
            optionsJson: optionsJson || "{}",
            targetRepos: targetRepos ?? [],
            anchorsJson: "[]",
            prompt,
            wakeDepth: 0,
            status: "running",
            createdAtMs: now,
            updatedAtMs: now,
            cancelledWhileQueued: false,
            retryable: false,
          },
        ],
        attempts: [
          {
            attemptId: `att-${convId}`,
            requestId: reqId,
            attemptNo: 1,
            status: "running",
            cwd: `/tmp/ws/tasks/${sessionId}/repos`,
            lockedRepos: targetRepos ?? [],
            processPid: 3210,
            processStartMs: now,
            nativeConversationId: "nat-child",
            nativeTurnId: "turn-child",
            summary: "",
            errorMessage: "",
            createdAtMs: now,
            acknowledgedAtMs: now,
            completedAtMs: 0,
          },
        ],
        pendingChildRequestIds: [],
        pendingRequests: [],
        backgroundTasks: [],
        artifactPublications: [],
    liveTraceJson: "",
        delegations: [
          {
            delegationId: delId,
            sessionId,
            parentConversationId: task?.mainConversationId ?? "",
            parentAttemptId: "",
            childConversationId: convId,
            childRequestId: reqId,
            batchId: `ui-${delId}`,
            wakeParent: false,
            status: "active",
            resultSummary: "",
            createdAtMs: now,
            settledAtMs: 0,
          },
        ],
      };
      state.conversations[convId] = childSnap;
      if (task) {
        task.childConversations = [...task.childConversations, childSnap.summary];
      }
      return {
        conversation: clone(childSnap),
        workRequest: clone(childSnap.workRequests[0]),
        delegation: clone(childSnap.delegations[0]),
        deduplicated: false,
      };
    },
    "ThreadHost.startReview": async (request: import("devcroft/native").ThreadStartReviewInput) => {
      const args: unknown[] = [request.commandId, request.workspaceId, request.sessionId, request.prompt, request.providerInstanceId, request.model, request.effort, request.targetRepos];
      record("ThreadHost.startReview", args);
      const [, wsId, sessionId, prompt, providerInstanceId, model, effort, targetRepos] = args as [
        string,
        string,
        string,
        string,
        string,
        string,
        string,
        string[],
      ];
      const task = state.sessions[sessionId];
      const convId = `conv-review-${Object.keys(state.conversations).length + 1}`;
      const manifest: Record<string, unknown> = {};
      for (const repo of task?.repos ?? []) {
        const targeted =
          targetRepos && targetRepos.length > 0
            ? targetRepos.includes(repo.repoName)
            : repo.modified;
        manifest[repo.workspaceRepoId] = {
          repo_name: repo.repoName,
          canonical_rel_path: repo.canonicalRelPath,
          base_oid: repo.baseOid,
          pinned_oid: repo.latestCheckpointOid || repo.baseOid,
          baseline_checkpoint_oid: repo.latestCheckpointOid || "",
          modified: repo.modified,
          targeted,
          dirty: false,
          locked_at_pin: !!repo.writeLockAttemptId,
          pin_source: repo.latestCheckpointOid ? "checkpoint" : "head",
        };
      }
      const now = Date.now();
      const reviewSnap: ConversationSnapshotDto = {
        warmCompactionMilestone: "",
        summary: {
          conversationId: convId,
          workspaceId: wsId,
          profileId: "",
          sessionId,
          parentConversationId: task?.mainConversationId ?? "",
          pullRequestId: "",
          kind: "session_review",
          title: `Review (${targetRepos?.length ? targetRepos.join(", ") : "modified"})`,
          providerInstanceId,
          pinnedRefsJson: JSON.stringify(manifest),
          activeBackgroundTaskCount: 0,
          activeAttemptStatus: "running",
          queuedCount: 0,
          pendingRequestCount: 0,
          blocked: false,
          revision: 1,
          createdAtMs: now,
          updatedAtMs: now,
        },
        highWaterSeq: 1,
        items: [
          {
            itemId: `item-${convId}-1`,
            conversationId: convId,
            itemSeq: 1,
            role: "user",
            kind: "message",
            content: prompt,
            anchorsJson: "[]",
            attemptId: `att-${convId}`,
            metadataJson: "{}",
            createdAtMs: now,
          },
        ],
        workRequests: [
          {
            requestId: `req-${convId}`,
            commandId: "cmd-review",
            conversationId: convId,
            ownerAttemptId: "",
            sourceKind: "user",
            providerInstanceId,
            model,
            effort,
            optionsJson: "{}",
            targetRepos: targetRepos ?? [],
            anchorsJson: "[]",
            prompt,
            wakeDepth: 0,
            status: "running",
            createdAtMs: now,
            updatedAtMs: now,
            cancelledWhileQueued: false,
            retryable: false,
          },
        ],
        attempts: [
          {
            attemptId: `att-${convId}`,
            requestId: `req-${convId}`,
            attemptNo: 1,
            status: "running",
            cwd: `/tmp/ws/tasks/${sessionId}/reviews/${convId}/repos`,
            lockedRepos: [],
            processPid: 4321,
            processStartMs: now,
            nativeConversationId: "nat-rev-1",
            nativeTurnId: "turn-rev-1",
            summary: "",
            errorMessage: "",
            createdAtMs: now,
            acknowledgedAtMs: now,
            completedAtMs: 0,
          },
        ],
        pendingChildRequestIds: [],
        pendingRequests: [],
        backgroundTasks: [],
        artifactPublications: [],
    liveTraceJson: "",
        delegations: [],
      };
      state.conversations[convId] = reviewSnap;
      if (task) {
        task.reviewConversations = [...task.reviewConversations, reviewSnap.summary];
      }
      return {
        conversation: clone(reviewSnap),
        workRequest: clone(reviewSnap.workRequests[0]),
        deduplicated: false,
      };
    },
    "ThreadHost.stopBackgroundWork": async (request: import("devcroft/native").ThreadStopBackgroundWorkInput) => {
      const args: unknown[] = [undefined, request.workspaceId, request.profileId, request.ownerAttemptId];
      record("ThreadHost.stopBackgroundWork", args);
      return { attempt: null, deduplicated: false };
    },
    "ThreadHost.cancelAttempt": async (request: import("devcroft/native").ThreadCancelAttemptInput) => {
      const args: unknown[] = [undefined, request.workspaceId, request.profileId, request.attemptId];
      record("ThreadHost.cancelAttempt", args);
      return { attempt: null, deduplicated: false };
    },
    "ThreadHost.cancelQueuedWork": async (request: import("devcroft/native").ThreadCancelQueuedWorkInput) => {
      const args: unknown[] = [undefined, request.workspaceId, request.profileId, request.requestId];
      record("ThreadHost.cancelQueuedWork", args);
      const [, , , requestId] = args as string[];
      for (const conv of Object.values(state.conversations)) {
        const req = conv.workRequests.find((r) => r.requestId === requestId);
        if (req && req.status === "queued") {
          req.status = "cancelled";
          req.cancelledWhileQueued = true;
          conv.summary.queuedCount = Math.max(0, conv.summary.queuedCount - 1);
          conv.items = conv.items.filter((item) => {
            if (item.role !== "user") return true;
            try {
              const meta = JSON.parse(item.metadataJson) as Record<string, unknown>;
              return meta.request_id !== requestId;
            } catch {
              return true;
            }
          });
          return { workRequest: req, deduplicated: false };
        }
      }
      return { workRequest: null, deduplicated: false };
    },
    "ThreadHost.retryAttempt": async (request: import("devcroft/native").ThreadRetryAttemptInput) => {
      const args: unknown[] = [undefined, request.workspaceId, request.profileId, request.requestId];
      record("ThreadHost.retryAttempt", args);
      return { workRequest: null, attempt: null, deduplicated: false };
    },
    "ThreadHost.resolveUncertainAttempt": async (request: import("devcroft/native").ThreadResolveUncertainAttemptInput) => {
      const args: unknown[] = [undefined, request.workspaceId, request.profileId, request.attemptId, request.resolution, request.note];
      record("ThreadHost.resolveUncertainAttempt", args);
      const conv = state.conversations["conv-session-1"];
      if (conv) {
        conv.attempts = conv.attempts.map((a) => ({ ...a, status: "interrupted", lockedRepos: [] }));
      }
      state.sessions["session-1"].repos[0].writeLockAttemptId = "";
      return { attempt: null, releasedRepos: ["api"], deduplicated: false };
    },
    "ThreadHost.answerRequest": async (request: import("devcroft/native").ThreadAnswerRequestInput) => {
      const args: unknown[] = [undefined, request.workspaceId, request.profileId, request.runtimeRequestId, request.decision, request.answerJson];
      record("ThreadHost.answerRequest", args);
      const [, , , rrId, decision, answerJson] = args as string[];
      const conv = state.conversations["conv-session-1"];
      const req = conv.pendingRequests.find((r) => r.runtimeRequestId === rrId);
      conv.pendingRequests = conv.pendingRequests.filter((r) => r.runtimeRequestId !== rrId);
      return { ...(req ?? {}), status: "answered", decision, answerJson };
    },
    "ThreadHost.subscribeEvents": async ({ workspaceId: wsId, profileId: _profId, scope, afterSeq }: import("devcroft/native").ThreadSubscribeEventsInput, onEvent: (env: EventEnvelopeDto) => void
    ) => {
      record("ThreadHost.subscribeEvents", [wsId, scope, afterSeq]);
      state.eventHandler = onEvent;
      return { close: () => {} };
    },

    "ContentHost.listFiles": async ({ workspaceId: _wsId, scope, sessionId, workspaceRepoId: repoId, relPrefix: _relPrefix, maxEntries: _maxEntries, query }: import("devcroft/native").ContentListFilesInput
    ) => {
      const prefix = `${scope}:${sessionId}:${repoId}:`;
      const q = (query || "").toLowerCase();
      const entries = Object.keys(state.files)
        .filter((k) => k.startsWith(prefix))
        .map((k) => ({ relPath: k.slice(prefix.length), isDir: false, sizeBytes: state.files[k].content.length }))
        .filter((e) => !q || e.relPath.toLowerCase().includes(q));
      const taskRepo = scope === "session_repo" ? state.sessions[sessionId]?.repos.find((r) => r.workspaceRepoId === repoId) : undefined;
      return {
        entries,
        truncated: false,
        readOnly: !!taskRepo?.writeLockAttemptId,
        lockedByAttemptId: taskRepo?.writeLockAttemptId ?? "",
        lockedByConversationId: "",
      };
    },
    "ContentHost.searchFiles": async ({ workspaceId: wsId, scope, sessionId, workspaceRepoId: repoId, query, caseSensitive }: import("devcroft/native").ContentSearchFilesInput
    ) => {
      record("ContentHost.searchFiles", [wsId, scope, sessionId, repoId, query, caseSensitive]);
      const ws = state.workspaces.find((w) => w.summary.workspaceId === wsId);
      const needle = caseSensitive ? query : query.toLowerCase();
      const matches: Array<{ workspaceRepoId: string; repoName: string; relPath: string; lineNumber: number; lineText: string }> = [];
      for (const [k, f] of Object.entries(state.files)) {
        const parts = k.split(":");
        if (parts[0] !== scope || parts[1] !== sessionId) continue;
        if (repoId && parts[2] !== repoId) continue;
        const rId = parts[2];
        const relPath = parts.slice(3).join(":");
        const repoName = ws?.repos.find((r) => r.workspaceRepoId === rId)?.repoName ?? rId;
        const lines = f.content.split("\n");
        lines.forEach((line, idx) => {
          const hay = caseSensitive ? line : line.toLowerCase();
          if (needle && hay.includes(needle)) {
            matches.push({ workspaceRepoId: rId, repoName, relPath, lineNumber: idx + 1, lineText: line.trim() });
          }
        });
      }
      return { matches, truncated: false };
    },
    "ContentHost.createEntry": async ({ workspaceId: _wsId, scope, sessionId, workspaceRepoId: repoId, relPath, isDir, initialContent }: import("devcroft/native").ContentCreateEntryInput
    ) => {
      record("ContentHost.createEntry", [scope, sessionId, repoId, relPath, isDir]);
      if (!isDir) {
        const key = `${scope}:${sessionId}:${repoId}:${relPath}`;
        state.files[key] = { content: initialContent ?? "", sha: `sha-${Date.now()}` };
      }
      return { relPath, isDir };
    },
    "ContentHost.renameEntry": async ({ workspaceId: _wsId, scope, sessionId, workspaceRepoId: repoId, fromRelPath, newRelPath }: import("devcroft/native").ContentRenameEntryInput
    ) => {
      record("ContentHost.renameEntry", [scope, sessionId, repoId, fromRelPath, newRelPath]);
      const oldKey = `${scope}:${sessionId}:${repoId}:${fromRelPath}`;
      const newKey = `${scope}:${sessionId}:${repoId}:${newRelPath}`;
      if (state.files[oldKey]) {
        state.files[newKey] = state.files[oldKey];
        delete state.files[oldKey];
      }
      return { relPath: newRelPath };
    },
    "ContentHost.deleteEntry": async ({ workspaceId: _wsId, scope, sessionId, workspaceRepoId: repoId, relPath, recursive }: import("devcroft/native").ContentDeleteEntryInput
    ) => {
      record("ContentHost.deleteEntry", [scope, sessionId, repoId, relPath, recursive]);
      const key = `${scope}:${sessionId}:${repoId}:${relPath}`;
      delete state.files[key];
      return { relPath, deleted: true };
    },
    "ContentHost.readFile": async ({ workspaceId: _wsId, scope, sessionId, workspaceRepoId: repoId, relPath }: import("devcroft/native").ContentReadFileInput) => {
      const key = `${scope}:${sessionId}:${repoId}:${relPath}`;
      const f = state.files[key];
      if (!f) throw new Error(`file ${relPath} not found`);
      return {
        relPath,
        content: f.content,
        contentSha256: f.sha,
        readOnly: !!f.readOnly,
        lockedByAttemptId: f.lockedByAttemptId ?? "",
        lockedByConversationId: "",
      };
    },
    "ContentHost.saveFile": async ({scope, sessionId, workspaceRepoId: repoId, relPath, content, expectedContentSha256: expectedSha}: {
      scope: string; sessionId: string; workspaceRepoId: string; relPath: string; content: string; expectedContentSha256: string;
    }) => {
      record("ContentHost.saveFile", [scope, sessionId, repoId, relPath, expectedSha]);
      const key = `${scope}:${sessionId}:${repoId}:${relPath}`;
      const existing = state.files[key];
      if (existing?.readOnly) throw new Error("repo_locked_by_agent");
      if (existing && expectedSha && existing.sha !== expectedSha) {
        throw new Error("content_sha256_mismatch");
      }
      const nextSha = `sha-saved-${Date.now()}`;
      state.files[key] = { content, sha: nextSha, readOnly: false, lockedByAttemptId: "" };
      return { relPath, contentSha256: nextSha };
    },
    "ContentHost.listArtifacts": async () => [],
    "ContentHost.listPullRequests": async () => [],
    "ContentHost.getPullRequest": async () => { throw new Error("PR not found"); },
    "ContentHost.syncPullRequests": async () => [],
    "ContentHost.setPullRequestWatched": async () => { throw new Error("PR not found"); },
    "ContentHost.addPullRequest": async () => { throw new Error("Not mocked"); },
    "ContentHost.discoverOpenPullRequests": async () => ({ pullRequests: [], viewerLogin: "" }),
    "ContentHost.listPrWatchRules": async () => [],
    "ContentHost.upsertPrWatchRule": async () => { throw new Error("Not mocked"); },
    "ContentHost.deletePrWatchRule": async () => false,
    "ContentHost.syncPrWatchRules": async () => ({ pullRequests: [], addedCount: 0, watchedCount: 0 }),
    "ContentHost.getPullRequestDiff": async () => ({ pullRequestId: "", baseOid: "", headOid: "", diffText: "", files: [] }),
    "ContentHost.listPullRequestComments": async () => [],
    "ContentHost.listPrDraftComments": async () => [],
    "ContentHost.upsertPrDraftComment": async () => { throw new Error("Not mocked"); },
    "ContentHost.discardPrDraftComment": async () => { throw new Error("Not mocked"); },
    "ContentHost.submitPrReview": async () => ({ drafts: [], githubReviewId: "", deduplicated: false }),
    "ContentHost.materializePrCheckout": async () => ({ checkoutPath: "", headOid: "", alreadyMaterialized: false }),

    "TerminalHost.open": async ({ scope, workspaceId, sessionId, repoName, cwd: _cwd, cols, rows, label }: import("devcroft/native").TerminalOpenInput
    ) => {
      record("TerminalHost.open", [scope, workspaceId, sessionId, repoName, label]);
      const fallsBack = scope === "session_scoped" && !repoName
        && !state.sessions[sessionId]?.repos.some((repo) => repo.checkoutPhase === "ready");
      const info: TerminalInfoDto = {
        terminalId: `term-${state.terminals.length + 1}`,
        scope: fallsBack ? "workspace_root" : scope,
        workspaceId,
        sessionId,
        repoName,
        cwd: _cwd || `${sessionId && !fallsBack ? `/tmp/ws/sessions/${sessionId}/repos` : "/tmp/ws/repos"}${repoName ? `/${repoName}` : ""}`,
        cols: cols ?? 100,
        rows: rows ?? 28,
        label,
        alive: true,
      };
      state.terminals = [...state.terminals, info];
      return info;
    },
    "TerminalHost.openProviderLogin": async ({ profileId, providerInstanceId: instanceId }: import("devcroft/native").TerminalOpenProviderLoginInput) => {
      record("TerminalHost.openProviderLogin", [profileId, instanceId]);
      return {
        terminalId: "provider-login", scope: "", workspaceId: "", sessionId: "", repoName: "",
        cwd: "/tmp/ws/profiles", cols: 100, rows: 28, label: "Provider sign-in", alive: true,
      };
    },
    "TerminalHost.openGitHubLogin": async (profileId: string) => {
      record("TerminalHost.openGitHubLogin", [profileId]);
      return {
        terminalId: "github-login", scope: "", workspaceId: "", sessionId: "", repoName: "",
        cwd: "/tmp/ws/profiles/work/gh", cols: 100, rows: 28, label: "GitHub sign-in", alive: true,
      };
    },
    "TerminalHost.list": async ({ workspaceId, sessionId }: import("devcroft/native").TerminalListInput) =>
      state.terminals.filter(
        (t) => (!workspaceId || t.workspaceId === workspaceId) && (!sessionId || t.sessionId === sessionId),
      ),
    "TerminalHost.close": async (terminalId: string) => {
      record("TerminalHost.close", [terminalId]);
      state.terminals = state.terminals.filter((t) => t.terminalId !== terminalId);
      return true;
    },
  };
}

test("window materials respect OS support, accessibility and activation", () => {
  for (const version of ["14.6", "15.7", "unknown"]) {
    expect(materialMode("macos", version, false, true)).toBe("vibrancy");
  }
  expect(materialMode("macos", "26.3", false, true)).toBe("glass");
  expect(materialMode("macos", "27.0", false, true)).toBe("interactive");
  for (const version of ["15", "26", "27"]) {
    expect(materialMode("macos", version, true, true)).toBe("solid");
    expect(materialMode("macos", version, false, false)).toBe("solid");
  }
  expect(materialMode("linux", "27", false, true)).toBe("solid");
});

test("the workspace toolbar keeps navigation and utilities reachable at each font preset", async () => {
  for (const size of [12, 13, 14, 15, 16, 18]) {
    const app = await open("./App.tsx", {
      width: 1440, height: 900, platform: "macos", clock: { time: Date.now() },
      modules: {
        "devcroft/native": buildNativeMocks(createFixtureState()),
        "nsh": { "Storage.getItem": async (key: string) => key === "devcroft.ui.fontScale" ? String(size) : null },
      },
    });
    await app.waitFor("label:Workspace sections");
    for (const width of [1440, 900, 540]) {
      await app.setViewport(width, 800);
      const tabs = app.layout("label:Workspace sections")!;
      const utilities = app.layout("label:Workspace utilities")!;
      expect(tabs.x).toBeGreaterThanOrEqual(0);
      expect(tabs.x + tabs.width).toBeLessThanOrEqual(width);
      expect(utilities.x + utilities.width).toBeLessThanOrEqual(width);
      expect(tabs.y >= utilities.y + utilities.height || tabs.x + tabs.width <= utilities.x).toBe(true);
    }
  }
});

test("compact toolbar keeps common actions accessible without the sidebar", async () => {
  const app = await open("./App.tsx", {
    width: 540, height: 720, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(createFixtureState()) },
  });
  await app.waitFor("label:Workspace sections");
  const tabs = app.layout("label:Workspace sections")!;
  const add = app.layout("label:New Session")!;
  const picker = app.layout("label:Workspace")!;
  const toggle = app.layout("label:Show sidebar")!;
  expect(toggle.x - picker.x - picker.width).toBeGreaterThanOrEqual(12);
  expect(tabs.x).toBeGreaterThan(add.x + add.width);
  expect(tabs.y).toBeLessThan(add.y + add.height);
  const more = "label:More toolbar actions";
  await app.press("id:navigation-status-bar >> label:Usage & Limits");
  await app.waitFor("id:usage-limits-popover");
  await app.keyboard.press("escape");
  await app.press(more);
  await app.press("Settings");
  await app.waitFor("label:Search Settings");
  await app.keyboard.press("escape");
  await app.press(more);
  await app.press("Open terminal");
  await app.waitFor("label:Hide terminal");
});

test("session controls and composer follow system appearance changes", async () => {
  const app = await open("./App.tsx", {
    width: 1600,
    height: 900,
    platform: "macos", clock: { time: Date.now() },
    colorScheme: "light",
    modules: { "devcroft/native": buildNativeMocks(createFixtureState()) },
  });
  await app.waitFor("Add rate limiting");
  await app.waitFor("id:conversation-composer");
  expect(app.spanStyle("label:Workspace sections >> text:Sessions").color).toBe("#14161aff");
  expect(app.spanStyle("text:Architecture exploration").color).toBe("#3b4252ff");
  expect(app.spanStyle("text:Main").color).toBe("#14161aff");
  expect(app.viewStyle("id:conversation-composer")?.backgroundColor).toBe("#f4f6fad4");
  expect(app.viewStyle("id:conversation-composer")?.boxShadow?.[1]?.color).toBe("#1829411c");

  await app.setColorScheme("dark");
  expect(app.spanStyle("label:Workspace sections >> text:Sessions").color).toBe("#f4f5f8ff");
  expect(app.spanStyle("text:Architecture exploration").color).toBe("#c8ccd6ff");
  expect(app.spanStyle("text:Main").color).toBe("#f4f5f8ff");
  expect(app.viewStyle("id:conversation-composer")?.backgroundColor).toBe("#16171cd4");
  expect(app.viewStyle("id:conversation-composer")?.boxShadow?.[1]?.color).toBe("#00000040");
});

test("macOS accessibility preferences override translucent materials", async () => {
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": { ...buildNativeMocks(createFixtureState()), "HostBridge.prefersOpaqueSurfaces": true } },
  });
  await app.waitFor("id:conversation-composer");
  expect(app.viewStyle("id:workspace-sidebar")?.backgroundColor).toBe("#eef0f4ff");
  expect(app.viewStyle("id:conversation-composer")?.backgroundColor).toBe("#ffffffff");
  await app.press("label:Settings");
  await app.press("label:Appearance");
  await app.waitFor("Enabled by macOS accessibility settings.");
});

test("edge-to-edge sidebar, floating composer and opaque appearance stay aligned", async () => {
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(createFixtureState()) },
  });
  await app.waitFor("id:conversation-composer");
  const sidebar = app.layout("id:workspace-sidebar")!;
  const dock = app.layout("id:navigation-status-bar")!;
  expect([sidebar.x, sidebar.y, sidebar.height]).toEqual([0, 0, 900]);
  expect(Math.abs(dock.x - sidebar.width)).toBeLessThanOrEqual(1);
  const composer = app.layout("id:conversation-composer")!;
  const timeline = app.layout("label:Conversation messages")!;
  expect(timeline.y + timeline.height).toBeGreaterThan(composer.y);
  expect(composer.y + composer.height).toBeLessThanOrEqual(dock.y);

  await app.press("label:Settings");
  await app.type("label:Search Settings", "appearance");
  await app.waitFor("label:Appearance");
  expect(app.shows("label:Data Directory")).toBe(false);
  await app.press("label:Clear Settings search");
  await app.waitFor("label:Data Directory");
  await app.press("label:Appearance");
  await app.press("label:Reduce transparency");
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("label:Search Settings"));
  expect(app.viewStyle("id:conversation-composer")?.backgroundColor).toBe("#ffffffff");
  expect(app.viewStyle("id:workspace-sidebar")?.backgroundColor).toBe("#eef0f4ff");
  await app.setColorScheme("dark");
  expect(app.viewStyle("id:conversation-composer")?.backgroundColor).toBe("#18191eff");
});

test("connects to host, renders task main with fixed provider pill, approval card, and cancel action", async () => {
  const state = createFixtureState();
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });

  await app.waitFor("Add rate limiting");
  await app.waitFor("Run cargo test in api");
  await app.waitFor("Waiting for your approval or answer…");
  expect(app.shows("Codex Work")).toBe(true);

  await app.press("label:Allow request");
  await app.waitFor("label:Cancel active run");
  expect(state.calls.some((c) => c.name === "ThreadHost.answerRequest")).toBe(true);

  await app.press("label:Cancel active run");
  expect(state.calls.some((c) => c.name === "ThreadHost.cancelAttempt")).toBe(true);
});

test("background turns share one stop action and attribute proactive replies by request", async () => {
  const state = createFixtureState();
  const conv = state.conversations["conv-session-1"]!;
  conv.pendingRequests = [];
  conv.summary.pendingRequestCount = 0;
  conv.summary.activeBackgroundTaskCount = 1;
  conv.summary.activeAttemptStatus = conv.attempts[0]!.status = "running";
  conv.backgroundTasks = [{
    taskId: "build", title: "Compile API", kind: "bash", status: "running",
    startedAtMs: Date.now() - 5000, detail: "Linking",
  }];
  conv.workRequests.push({
    ...conv.workRequests[0]!, requestId: "wake", ownerAttemptId: "att-1", sourceKind: "provider_proactive",
    optionsJson: JSON.stringify({ trigger_task_id: "lint" }), prompt: "", status: "completed",
  });
  conv.items[1]!.metadataJson = JSON.stringify({ request_id: "wake" });
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });
  await app.waitFor("label:Stop turn & background work");
  await app.waitFor("Compile API · Linking");
  await app.waitFor("Background update · lint");
  conv.backgroundTasks[0]!.detail = "Packaging";
  await app.host.send("devcroft:event", {
    seq: 0, scope: "conversation:conv-session-1", kind: "background_tasks_updated",
    payloadJson: JSON.stringify({ conversation_id: "conv-session-1" }), resnapshotRequired: false,
  });
  await app.waitFor("Compile API · Packaging");
  expect(app.shows("label:Cancel active run")).toBe(false);
  conv.summary.activeAttemptStatus = conv.attempts[0]!.status = "background_running";
  await app.host.send("devcroft:event", {
    seq: 0, scope: "conversation:conv-session-1", kind: "attempt_background_running",
    payloadJson: JSON.stringify({ conversation_id: "conv-session-1" }), resnapshotRequired: false,
  });
  await app.waitFor("label:Stop background work");
  await app.press("label:Stop background work");
  await app.waitUntil(() => state.calls.some((call) => call.name === "ThreadHost.stopBackgroundWork"
    && call.args[1] === "ws-1" && call.args[3] === "att-1"));
  await app.keyboard.press("mod+shift+d");
  await app.waitFor("Provisional diff · Background work can still change files in this checkout.");
});

test("shows the host restart message when either Inbox feed is unavailable", async () => {
  const state = createFixtureState();
  const message = "This Devcroft host is out of date. Restart the host and reopen the app.";
  const mocks = {
    ...buildNativeMocks(state),
    "InboxHost.list": async () => { throw new Error(message); },
  };
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos", clock: { time: Date.now() }, modules: { "devcroft/native": mocks },
  });
  await app.waitFor("Add rate limiting");
  expect(app.shows("label:Agents")).toBe(false);
  await app.press("label:Inbox");
  await app.waitFor(message);
  expect(app.shows("No unread notifications")).toBe(false);
});

test("unifies agent activity and global updates in one Inbox with cross-workspace indicators and safe workspace switching", async () => {
  const state = createFixtureState();
  const first = state.workspaces[0];
  const task = state.sessions["session-1"];
  const taskSnapshot = state.conversations["conv-session-1"];
  const request = taskSnapshot.pendingRequests[0];
  const second = {
    ...first,
    summary: { ...first.summary, workspaceId: "ws-inbox", name: "Inbox destination" },
    sessions: [{ ...task.summary, workspaceId: "ws-inbox" }],

  };
  first.sessions = first.sessions.filter((entry) => entry.sessionId !== task.summary.sessionId);
  state.workspaces.push(second);
  task.summary = second.sessions[0];
  taskSnapshot.summary.workspaceId = "ws-inbox";
  taskSnapshot.pendingRequests.unshift({ ...request, runtimeRequestId: "rr-other", title: "Other approval" });
  const approval: InboxItemDto = {
    inboxItemId: "inb-approval", workspaceId: "ws-inbox", sessionId: "session-1", conversationId: "conv-session-1",
    sourceKind: "runtime_request", sourceId: request.runtimeRequestId, severity: "attention",
    title: "Approve workspace test run", body: request.detail, readAtMs: 0, resolvedAtMs: 0,
    createdAtMs: 20, updatedAtMs: 20,
  };
  const currentWsApproval: InboxItemDto = {
    ...approval, inboxItemId: "inb-current-ws", workspaceId: "ws-1", sessionId: "session-explore", conversationId: "conv-chat-1",
    title: "Current workspace approval", createdAtMs: 21, updatedAtMs: 21,
  };
  const history: InboxItemDto = {
    ...approval, inboxItemId: "inb-history", sourceKind: "attempt_completion", conversationId: "removed", title: "Previous run",
    readAtMs: 12, resolvedAtMs: 12, createdAtMs: 10, updatedAtMs: 12,
  };
  const older = { createdAtMs: 20, inboxItemId: "inb-approval" };
  let committed = approval;
  const noon = new Date(2026, 0, 1, 12).getTime();
  let completion: InboxItemDto = {
    ...approval, inboxItemId: "inb-completion", sourceKind: "attempt_completion", sourceId: "att-1",
    title: task.summary.title, body: "The **result** is [ready](https://example.org).", createdAtMs: noon, updatedAtMs: 19, readAtMs: 0,
  };
  let notification = {
    ...approval, inboxItemId: "inb-pr", sourceKind: "pull_request_check", conversationId: "",
    title: "PR checks passed", createdAtMs: new Date(2025, 11, 31, 23, 59).getTime(),
  };
  const running = {
    workspaceId: "ws-inbox", sessionId: "session-1", conversationId: "conv-session-1", title: "Run workspace checks",
    attemptId: "att-other", status: "running", providerInstanceId: "codex", model: "gpt-6",
    lockedRepos: ["api"], createdAtMs: 25,
  };
  let agentSubscriptions = 0;
  const mocks = {
    ...buildNativeMocks(state),
    "InboxHost.list": async ({ globalNotifications: global, before }: import("devcroft/native").InboxListInput) => global
      ? { items: [notification], unreadCount: notification.readAtMs ? 0 : 1, highWaterSeq: 5 }
      : { items: before ? [history, {
          ...notification, inboxItemId: "old-check", sourceId: "old-check", title: "Previous checks passed",
          createdAtMs: new Date(2025, 11, 30, 23, 59).getTime(), readAtMs: 15,
        }] : [committed, completion,
          { ...completion, inboxItemId: "prior", sourceId: "prior", createdAtMs: 15, body: "Superseded result" }], unreadCount: (committed.readAtMs ? 0 : 1) + (completion.readAtMs ? 0 : 1),
        highWaterSeq: 5, nextPage: before ? undefined : older },
    "InboxHost.listAgentSessions": async () => ({ sessions: [running], attention: [committed, currentWsApproval] }),
    "InboxHost.subscribe": async ({ globalNotifications: global, afterSeq: cursor }: import("devcroft/native").InboxSubscribeInput) => {
      state.calls.push({ name: "InboxHost.subscribe", args: [global, cursor] });
      if (!global && ++agentSubscriptions === 1) throw new Error("Fixture host disconnected");
      return { close: () => {} };
    },
    "InboxHost.markRead": async ({ inboxItemId: id, read }: import("devcroft/native").InboxMarkReadInput) => {
      if (id === approval.inboxItemId) {
        committed = { ...approval, readAtMs: read ? 30 : 0, updatedAtMs: 30 };
        return committed;
      }
      if (id === completion.inboxItemId) {
        completion = { ...completion, readAtMs: read ? 31 : 0, updatedAtMs: 31 };
        return completion;
      }
      notification = { ...notification, readAtMs: read ? 32 : 0, updatedAtMs: 32 };
      return notification;
    },
    "ContentHost.listArtifacts": async () => [],
    "ContentHost.listPullRequests": async () => [],
    "ContentHost.getPullRequest": async () => { throw new Error("PR not found"); },
    "ContentHost.syncPullRequests": async () => [],
    "ContentHost.setPullRequestWatched": async () => { throw new Error("PR not found"); },
    "ContentHost.addPullRequest": async () => { throw new Error("Not mocked"); },
    "ContentHost.discoverOpenPullRequests": async () => ({ pullRequests: [], viewerLogin: "" }),
    "ContentHost.listPrWatchRules": async () => [],
    "ContentHost.upsertPrWatchRule": async () => { throw new Error("Not mocked"); },
    "ContentHost.deletePrWatchRule": async () => false,
    "ContentHost.syncPrWatchRules": async () => ({ pullRequests: [], addedCount: 0, watchedCount: 0 }),
    "ContentHost.getPullRequestDiff": async () => ({ pullRequestId: "", baseOid: "", headOid: "", diffText: "", files: [] }),
    "ContentHost.listPullRequestComments": async () => [],
    "ContentHost.listPrDraftComments": async () => [],
    "ContentHost.upsertPrDraftComment": async () => { throw new Error("Not mocked"); },
    "ContentHost.discardPrDraftComment": async () => { throw new Error("Not mocked"); },
    "ContentHost.submitPrReview": async () => ({ drafts: [], githubReviewId: "", deduplicated: false }),
    "ContentHost.materializePrCheckout": async () => ({ checkoutPath: "", headOid: "", alreadyMaterialized: false }),
  };
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos", clock: { time: noon }, modules: { "devcroft/native": mocks },
  });
  await app.waitFor("Architecture exploration");
  await app.waitFor("label:Inbox");
  expect(app.shows("label:Agents")).toBe(false);
  const inboxTrigger = app.layout("label:Inbox")!;
  const workspaceTerminal = app.layout("label:Open terminal")!;
  expect(inboxTrigger.x + inboxTrigger.width).toBeLessThanOrEqual(workspaceTerminal.x);
  expect(inboxTrigger.y).toBeLessThan(52);
  expect(Math.abs(inboxTrigger.y - workspaceTerminal.y)).toBeLessThan(6);

  await app.clock!.fastForward(1100);
  await app.waitUntil(() => agentSubscriptions === 2, { timeout: 2500 });
  expect(state.calls.filter((call) => call.name === "InboxHost.subscribe" && call.args[0] === false)
    .map((call) => call.args[1])).toEqual([5, 5]);

  await app.keyboard.press("mod+shift+i");
  // Only the latest turn appears in its local calendar group.
  await app.waitFor("PR checks passed");
  await app.waitFor("Approve workspace test run");
  await app.waitFor("The result is ready.");
  expect(app.shows("Superseded result")).toBe(false);
  const inboxTitle = app.spanStyle(`label:Jump to thread: ${task.summary.title} >> text:${task.summary.title}`);
  expect(inboxTitle.fontSize).toBe(13);
  expect(inboxTitle.fontWeight).toBe(500);
  expect(app.spanStyle(`label:Jump to thread: ${task.summary.title} >> text:Inbox destination`).fontSize).toBe(12);
  await app.waitFor("label:Collapse Running now >> text:1");
  expect(app.spanStyle("id:inbox-popover >> text:Inbox >> nth=0").fontSize).toBe(15);
  expect(app.texts().includes("2 urgent · 1 running")).toBe(false);
  await app.waitFor("label:Mark visible Inbox updates read");
  await app.waitFor("label:Open next");
  const updatesHeading = app.layout("Today")!;
  const inboxLeft = app.layout("id:inbox-popover >> text:Inbox")!.x;
  const inbox = app.layout("id:inbox-popover")!;
  const checkHeader = (heading: string) => {
    const toggle = app.layout(`label:Collapse ${heading}`)!;
    const chevron = app.layout(`id:inbox-chevron-${heading}`)!;
    expect(app.layout(`text:${heading}`)!.x).toBe(inboxLeft);
    expect(toggle.width).toBe(inbox.width);
    expect(chevron.x + chevron.width).toBe(inbox.x + inbox.width - (inboxLeft - inbox.x));
  };
  for (const heading of ["Needs attention", "Running now", "Today", "Yesterday"]) checkHeader(heading);
  expect(app.layout("id:inbox-running-spinner")!.x).toBe(inboxLeft);
  const titleLeft = app.layout("text:Run workspace checks")!.x;
  expect(titleLeft).toBeGreaterThan(inboxLeft);
  expect(app.layout("label:PR checks passed >> id:inbox-unread-dot")!.x).toBeLessThan(titleLeft);
  expect(app.shows("text:Inbox destination / api")).toBe(true);
  for (const title of ["Approve workspace test run", task.summary.title, "PR checks passed"]) {
    expect(app.layout(`id:inbox-popover >> text:${title}`)!.x).toBe(titleLeft);
  }
  expect(app.layout("Running now")!.y).toBeGreaterThan(app.layout("Needs attention")!.y);
  expect(updatesHeading.y).toBeGreaterThan(app.layout("Run workspace checks")!.y);
  expect(updatesHeading.y).toBeGreaterThan(app.layout("Approve workspace test run")!.y);
  expect(app.layout("The result is ready.")!.y).toBeGreaterThan(updatesHeading.y);
  expect(app.layout("Yesterday")!.y).toBeGreaterThan(app.layout("The result is ready.")!.y);
  expect(app.shows("id:inbox-unread-dot")).toBe(true);
  await app.press("label:Collapse Today");
  await app.waitUntil(() => !app.shows("The result is ready."));
  await app.press("label:Expand Today");
  await app.waitFor("The result is ready.");
  expect(app.shows("Current workspace approval")).toBe(true);
  const inboxScrollHeight = app.layout("label:Inbox notifications")!.height;

  await app.hover("label:PR checks passed");
  await app.press("label:Mark PR checks passed as read");
  await app.waitUntil(() => notification.readAtMs === 32);
  await app.host.send("devcroft:inbox_event", {
    seq: 6,
    scope: "global-inbox",
    kind: "inbox_item_updated",
    payloadJson: inboxEventJson({ item: notification, unreadCount: 0 }),
    resnapshotRequired: false,
  });
  await app.waitFor("label:Mark PR checks passed as unread");
  expect(app.shows("The result is ready.")).toBe(true);

  expect(app.shows("label:Running tab")).toBe(false);
  expect(app.layout("label:Inbox notifications")!.height).toBeLessThanOrEqual(inboxScrollHeight);
  expect(app.shows("Current workspace approval")).toBe(true);
  await app.hover("label:Jump to thread: Run workspace checks");
  await app.waitFor("label:Stop Run workspace checks");
  expect(app.shows("PR checks passed")).toBe(true);
  await app.press("label:Stop Run workspace checks");
  await app.waitUntil(() => state.calls.some((call) => call.name === "ThreadHost.cancelAttempt" &&
    call.args[1] === "ws-inbox" && call.args[3] === "att-other"));
  await app.press("label:Load older Inbox items");
  await app.waitFor("label:Collapse Older");
  await app.waitFor("Previous checks passed");
  checkHeader("Older");
  expect(app.layout("text:Previous checks passed")!.x).toBe(titleLeft);
  expect(app.shows("label:Jump to thread: Previous run")).toBe(false);

  // Jumping to an approval in another workspace switches workspaces cleanly without null-snapshot crashes.
  await app.keyboard.press("escape");
  await app.keyboard.press("mod+shift+i");
  await app.waitFor("label:Review: Approve workspace test run");
  // The current workspace comes first within the approval group.
  expect(app.layout("Current workspace approval")!.y).toBeLessThan(app.layout("Approve workspace test run")!.y);
  await app.keyboard.press("j");
  await app.keyboard.press("k");
  await app.keyboard.press("j");
  await app.keyboard.press("enter");
  await app.waitFor("id:inbox-conversation-target >> text:Run cargo test in api");
  expect(committed.readAtMs).toBe(30);

  await app.press("label:Inbox");
  // Switching workspaces does not hide a result whose response has not been seen.
  await app.waitFor(`label:Jump to thread: ${task.summary.title}`);
  await app.hover(`label:Jump to thread: ${task.summary.title}`);
  await app.press(`label:Mark ${task.summary.title} as read`);
  await app.waitUntil(() => completion.readAtMs === 31 && !app.shows("id:inbox-unread-dot"));
  await app.waitFor(`label:Mark ${task.summary.title} as unread`);
  expect(app.shows("The result is ready.")).toBe(false);
});

test("Inbox deduplicates live requests and checks permission status before Allow or Deny", async () => {
  const state = createFixtureState();
  const snapshot = state.conversations["conv-session-1"];
  const request = snapshot.pendingRequests[0];
  snapshot.pendingRequests = ["allow", "deny", "stale", "question", "error"].map(id => ({
    ...request, runtimeRequestId: id, kind: id === "question" ? "question" : "permission",
  }));
  const attention = () => snapshot.pendingRequests.map(r => ({
    inboxItemId: "inb-" + r.runtimeRequestId, workspaceId: "ws-1", sessionId: "session-1",
    conversationId: "conv-session-1", sourceKind: "runtime_request", sourceId: r.runtimeRequestId,
    title: "Request " + r.runtimeRequestId, body: "", severity: "attention", readAtMs: 0,
    resolvedAtMs: 0, createdAtMs: 1, updatedAtMs: 1,
  }));
  const answered: string[] = [];
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos",
    modules: { "devcroft/native": {
      ...buildNativeMocks(state),
      "InboxHost.list": async ({ globalNotifications: global }: import("devcroft/native").InboxListInput) => ({ items: global ? [] : attention(), unreadCount: 0, highWaterSeq: 1 }),
      "InboxHost.listAgentSessions": async () => ({ sessions: [], attention: attention() }),
      "ThreadHost.answerRequest": async ({ workspaceId: ws, profileId: _profile, runtimeRequestId: id, decision }: import("devcroft/native").ThreadAnswerRequestInput) => {
        if (id === "error") throw new Error("Cannot submit decision");
        answered.push([ws, id, decision].join("/"));
        snapshot.pendingRequests = snapshot.pendingRequests.filter(r => r.runtimeRequestId !== id);
        return { ...request, decision };
      },
    } },
  });
  await app.waitFor("Add rate limiting");
  await app.press("label:Inbox");
  await app.waitFor("label:Collapse Needs attention >> text:5");
  await app.waitFor("label:Allow: Request allow");
  expect(app.shows("label:Allow: Request question")).toBe(false);
  await app.press("label:Allow: Request allow");
  await app.waitFor("label:Collapse Needs attention >> text:4");
  await app.press("label:Deny: Request deny");
  await app.waitFor("label:Collapse Needs attention >> text:3");
  snapshot.pendingRequests = snapshot.pendingRequests.filter(r => r.runtimeRequestId !== "stale");
  await app.press("label:Allow: Request stale");
  await app.waitFor("This permission is no longer pending.");
  await app.waitFor("label:Collapse Needs attention >> text:2");
  await app.press("label:Deny: Request error");
  await app.waitUntil(() => app.texts().some(text => text.includes("Cannot submit decision")));
  expect(answered).toEqual(["ws-1/allow/allow", "ws-1/deny/deny"]);
});

test("Inbox hides a thread's previous result while it runs and keeps same-titled threads separate", async () => {
  const now = new Date(2026, 0, 1, 12).getTime();
  const thread = { workspaceId: "ws-other", sessionId: "session-a", conversationId: "conv-a", title: "Implement activity page" };
  const previous: InboxItemDto = {
    ...thread, inboxItemId: "result-a", sourceKind: "attempt_completion", sourceId: "previous", severity: "info",
    body: "Previous result", readAtMs: now - 1000, resolvedAtMs: 0, createdAtMs: now - 2000, updatedAtMs: now - 1000,
  };
  const other = {
    ...previous, inboxItemId: "result-b", sourceId: "other", sessionId: "session-b", conversationId: "conv-b",
    body: "Another thread's reply", readAtMs: 0,
  };
  const running = {
    ...thread, attemptId: "next", status: "running", providerInstanceId: "codex", model: "gpt-6",
    lockedRepos: [], createdAtMs: now,
  };
  let active = true;
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos", clock: { time: now },
    modules: { "devcroft/native": {
      ...buildNativeMocks(createFixtureState()),
      "InboxHost.list": async ({ globalNotifications }: import("devcroft/native").InboxListInput) => ({
        items: globalNotifications ? [] : [previous, other], unreadCount: globalNotifications ? 0 : 1, highWaterSeq: 1,
      }),
      "InboxHost.listAgentSessions": async () => ({ sessions: active ? [running] : [], attention: [] }),
    } },
  });
  await app.waitFor("label:1 running");
  await app.press("label:Inbox");
  await app.waitFor("label:Collapse Running now");
  await app.waitFor(other.body);
  expect(app.shows("label:Collapse Today >> text:1")).toBe(true);
  await app.press("label:Collapse Running now");
  expect(app.shows("label:Collapse Today >> text:1")).toBe(true);

  active = false;
  await app.host.send("devcroft:inbox_event", {
    seq: 0, scope: "inbox", kind: "agent_sessions_changed", payloadJson: "{}", resnapshotRequired: false,
  });
  await app.waitFor("label:Collapse Today >> text:2");
  expect(app.shows("label:Expand Running now")).toBe(false);
});

test("Inbox shows live running totals across workspaces, prioritizes locks over PR reviews, and expands running agents", async () => {
  const state = createFixtureState();
  const lock: InboxItemDto = {
    inboxItemId: "lock", workspaceId: "ws-1", sessionId: "session-1", conversationId: "conv-session-1",
    sourceKind: "uncertain_attempt", sourceId: "att-1", severity: "error", title: "Check repository lock",
    body: "Inspect the run", readAtMs: 0, resolvedAtMs: 0, createdAtMs: 10, updatedAtMs: 10,
  };
  const review = { ...lock, inboxItemId: "review", sourceKind: "pull_request_update",
    sourceId: "pr-1:review_requested:abcdef", severity: "attention", title: "Review PR #1", createdAtMs: 20 };
  const sessions = ["running", "dispatching", "cancelling", "background_running", "waiting_for_input"].map((status, i) => ({
    workspaceId: i < 2 ? "ws-1" : "ws-2", sessionId: "session-1", conversationId: "conv-session-1",
    title: `Running job ${i + 1}`, attemptId: `job-${i + 1}`, status, providerInstanceId: "pi-codex-1",
    model: "gpt-6", lockedRepos: i === 0 ? ["Cluster-Platform"] : [], createdAtMs: Date.now(),
  }));
  let active = sessions.slice(0, 4);
  const opened: string[] = [];
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": {
      ...buildNativeMocks(state),
      "InboxHost.list": async ({ globalNotifications: global }: import("devcroft/native").InboxListInput) => ({ items: global ? [review] : [lock], unreadCount: 1, highWaterSeq: 1 }),
      "InboxHost.listAgentSessions": async () => ({ sessions: active, attention: [lock] }),
      "InboxHost.markRead": async ({ inboxItemId: id }: import("devcroft/native").InboxMarkReadInput) => {
        opened.push(id);
        return { ...lock, readAtMs: 30 };
      },
    } },
  });
  const changed = () => app.host.send("devcroft:inbox_event", {
    seq: 0, scope: "inbox", kind: "agent_sessions_changed", payloadJson: "{}", resnapshotRequired: false,
  });
  await app.waitFor("Add rate limiting");
  await app.waitFor("label:4 running");
  expect(app.texts().includes("4 running")).toBe(false);
  expect(app.shows("Running now")).toBe(false);

  await app.press("label:Inbox");
  await app.waitFor("label:Collapse Needs attention >> text:2");
  await app.waitFor("label:Collapse Running now >> text:4");
  expect(app.shows("label:Mark visible Inbox updates read")).toBe(false);
  expect(app.shows("label:Jump to thread: Running job 1 >> text:cluster-platform")).toBe(true);
  expect(app.texts().includes("cluster-platform / Cluster-Platform")).toBe(false);
  expect(app.layout(lock.title)!.y).toBeLessThan(app.layout(review.title)!.y);
  expect(app.shows("label:Collapse Older")).toBe(false);
  expect(app.shows("Running job 4")).toBe(false);
  await app.press("Show 1 more running");
  await app.waitFor("Running job 4");
  expect(app.shows("id:inbox-popover >> text:Running")).toBe(false);
  expect(app.shows("id:inbox-popover >> text:Starting")).toBe(true);
  expect(app.shows("id:inbox-popover >> text:Stopping")).toBe(true);
  await app.press("Show fewer running");
  expect(app.shows("Running job 4")).toBe(false);
  await app.press("label:Open next");
  await app.waitUntil(() => !app.shows("label:Inbox notifications"));
  expect(opened).toEqual(["lock"]);

  active = sessions.slice(3);
  await changed();
  await app.waitFor("label:1 running");
  await app.waitUntil(() => {
    const texts = app.texts();
    return texts.some((text, i) => text === "1" && texts[i - 1] === "1");
  });
  const terminalX = app.layout("label:Open terminal")!.x;
  const inboxWidth = app.layout("label:Inbox")!.width;
  active = sessions.slice(4);
  await changed();
  await app.waitUntil(() => !app.shows("label:1 running"));
  expect(app.layout("label:Inbox")!.width).toBeLessThan(inboxWidth);
  expect(app.layout("label:Open terminal")!.x).toBe(terminalX);
  expect(app.shows("label:0 running")).toBe(false);
  expect(app.shows("Running now")).toBe(false);
});

test("renders uncertain attempt resolution banner and releases locks via ResolveUncertainAttempt", async () => {
  const state = createFixtureState();
  state.conversations["conv-session-1"].attempts[0].status = "uncertain";
  state.conversations["conv-session-1"].pendingRequests = [];

  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });

  await app.waitFor("label:Uncertain attempt warning");
  await app.press("label:Resolve uncertain as interrupted");
  expect(state.calls.some((c) => c.name === "ThreadHost.resolveUncertainAttempt")).toBe(true);
});

test("global editor switches between locked, canonical, and writable checkouts", async () => {
  const state = createFixtureState();
  state.files["session_repo:session-1:repo-api:src/generated/schema.rs"] = { content: "", sha: "sha-schema" };
  const app = await open("./App.tsx", {
    width: 1600,
    height: 900,
    platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });

  await app.waitFor("Add rate limiting");
  await app.keyboard.press("mod+shift+e");
  await app.waitFor("label:Repository editor");
  await app.waitFor("label:Write lock warning");
  await app.type("label:Filter files", "limiter");
  await app.waitFor("label:Open file limiter.rs >> text:+2");
  expect(app.shows("label:Open file schema.rs")).toBe(false);
  await app.press("label:Clear search");
  await app.waitFor("label:Folder src");
  expect(app.shows("label:Open file limiter.rs")).toBe(false);
  expect(app.shows("label:Open file schema.rs")).toBe(false);
  await app.press("label:Folder src");
  await app.waitFor("label:Open file limiter.rs");
  await app.waitFor("label:Folder src/generated");
  expect(app.shows("label:Open file schema.rs")).toBe(false);
  await app.press("label:Folder src/generated");
  await app.waitFor("label:Open file schema.rs");
  await app.press("label:Folder src");
  await app.waitUntil(() => !app.shows("label:Folder src/generated"));
  await app.press("label:Folder src");
  await app.waitFor("label:Open file schema.rs");
  await app.waitFor("label:Open file limiter.rs");
  await app.press("label:Open file limiter.rs");
  await app.waitFor("Read-only");
  await app.waitFor("label:Open lock owner thread");
  await app.waitFor("Rust · 3 lines");
  expect(app.layout("label:Write lock warning")!.y).toBeGreaterThan(app.layout("label:Ask about file")!.y);
  expect(app.layout("label:Editor checkout")!.y).toBeGreaterThan(app.layout("label:Select repository")!.y);
  await app.drag("pub fn check_limit() -> bool {", { x: 10 });
  await app.keyboard.press("mod+a");
  await app.press("label:Ask about file");
  await app.waitFor("label:Message");
  expect(String(app.value("label:Message")).includes("src/limiter.rs:L1–3")).toBe(true);
  await app.press("label:Sessions");
  await app.press("Add rate limiting");
  await app.keyboard.press("mod+shift+e");
  expect(app.shows("label:New file")).toBe(false);
  expect(app.shows("label:Session chat pane")).toBe(false);
  await app.waitFor("label:Back to session");
  await app.press("label:Editor checkout");
  await app.press("label:Editor canonical checkout");
  await app.waitFor("label:Repo folder src");
  expect(app.shows("label:Remove code selection")).toBe(false);
  expect(app.shows("label:Back to session")).toBe(false);
  expect(app.shows("label:Write lock warning")).toBe(false);
  await app.press("label:Editor checkout");
  await app.press("label:Editor checkout: Add rate limiting");
  await app.waitFor("label:Tab limiter.rs");
  await app.waitFor("Read-only");
  await app.press("label:Open lock owner thread");
  await app.waitFor("label:Conversation messages");
  await app.hover("label:Repository card: web");
  await app.press("label:Editor: web");
  await app.waitFor("label:Folder src");
  await app.press("label:Folder src");
  await app.waitFor("label:Open file app.ts");
  await app.press("label:Open file app.ts");
  await app.waitFor("Writable");
});

test("session diff opens the global editor and returns to the conversation", async () => {
  const app = await open("./App.tsx", {
    width: 1506, height: 900, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(createFixtureState()) },
  });
  for (const width of [1506, 1505, 1200, 760]) {
    if (width !== 1506) await app.setViewport(width, 900);
    await app.waitFor("label:Workspace sections");
    expect(app.shows("label:Session view")).toBe(false);
    expect(app.shows("label:Terminal")).toBe(false);
    expect(app.shows("label:Session actions")).toBe(false);
    const initial = app.layout("label:Workspace sections")!;
    for (const view of ["Diff", "Editor", "Chat"]) {
      if (view === "Diff") await app.keyboard.press("mod+shift+d");
      else await app.press(view === "Chat" ? "label:Back to session" : `label:${view}`);
      await app.waitFor(view === "Chat" ? "label:Conversation messages" : view === "Editor" ? "label:Repository editor" : "label:Session diff");
      if (view === "Diff") {
        await app.waitFor("label:Session diff toolbar");
        const popup = app.layout("id:workspace-frame")!;
        expect([popup.x, popup.y, width - popup.x - popup.width, 900 - popup.y - popup.height]).toEqual([0, 0, 0, 0]);
        expect(app.shows("label:Workspace sections")).toBe(false);
        expect(app.layout("label:Against base")!.x).toBeLessThan(width / 2);
        expect(app.layout("label:Uncommitted")!.x).toBeGreaterThan(width / 2 - 12);
        continue;
      }
      if (view === "Editor") {
        await app.waitFor("label:Workspace sections");
        await app.waitFor("label:Back to session");
        await app.waitFor("label:Open repository in external editor");
        continue;
      }
      const current = app.layout("label:Workspace sections")!;
      expect(Math.abs(current.x - initial.x)).toBeLessThan(24);
      expect(current.width).toBe(initial.width);
      expect(current.y).toBe(initial.y + (view === "Chat" ? 0 : 13));
    }
  }
});

test("the session diff toolbar keeps the mode switch and actions separate at minimum width", async () => {
  const app = await open("./App.tsx", {
    width: 540, height: 640, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(createFixtureState()) },
  });
  await app.waitFor("Add rate limiting");
  await app.keyboard.press("mod+shift+d");
  await app.waitFor("label:Session diff toolbar");
  const mode = app.layout("label:Diff mode")!;
  const editor = app.layout("label:Editor")!;
  const close = app.layout("label:Close session tools")!;
  expect(editor.x).toBeGreaterThanOrEqual(mode.x + mode.width);
  expect(close.x + close.width).toBeLessThanOrEqual(540);

  await app.press("label:Toggle session inspector");
  await app.waitFor("label:Session chat pane");
  await app.type("label:Message", "/net");
  await app.waitFor("label:Composer autocomplete");
  expect(app.viewStyle("label:Composer autocomplete")?.boxShadow).toBe(undefined);
  await app.keyboard.press("escape");
  expect(app.shows("label:Composer autocomplete")).toBe(false);
  expect(app.shows("label:Session chat pane")).toBe(true);
  await app.press("label:Toggle session inspector");
  await app.press("label:Close session tools");
  await app.waitFor("label:Conversation messages");
});

test("opens grouped SessionDiff and switches between Against base, Uncommitted, and Checkpoints", async () => {
  const state = createFixtureState();
  const app = await open("./App.tsx", {
    width: 1600,
    height: 900,
    platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });

  await app.waitFor("Add rate limiting");
  await app.keyboard.press("mod+shift+d");
  await app.waitFor("label:Session diff");
  await app.waitFor("label:Diff file limiter.rs");

  await app.type("label:Filter changed files", "missing-file");
  await app.waitFor("No matching files.");
  await app.press("label:Clear file filter");
  await app.waitFor("label:Diff viewer: limiter.rs");
  await app.press("label:Toggle session inspector");
  await app.waitUntil(() => !app.shows("label:Session chat pane"));
  await app.press("label:Ask about src/limiter.rs");
  await app.waitFor("label:Session chat pane");
  await app.waitUntil(() => String(app.value("label:Message")).includes("@api/src/limiter.rs"));
  await app.press("label:Uncommitted");
  await app.waitFor("No uncommitted changes in this session.");
  await app.waitFor("label:Choose external editor");

  await app.press("label:Diff options");
  await app.press("label:Checkpoints");
  await app.waitFor("label:Select checkpoint attempt");
  await app.waitFor("label:Diff file limiter.rs");
  expect(
    state.calls.some((c) => c.name === "WorkspaceHost.getSessionDiff" && c.args[0] === "attempt_checkpoint" && c.args[1] === "att-1"),
  ).toBe(true);
});

function buildDesktopMocks(state: MockState) {
  return {
    "FileDialog.openFolder": async (options?: { title?: string | null; directory?: string | null } | null) => {
      state.calls.push({ name: "FileDialog.openFolder", args: [options] });
      const title = options?.title ?? "";
      if (title.includes("Repository")) return "/Users/dev/repos/solo-app";
      if (title.includes("CODEX_HOME")) return "/Users/dev/.codex-work";
      return "/Users/dev/CustomDevcroft";
    },
    "FileDialog.openFiles": async (options?: { title?: string | null; directory?: string | null } | null) => {
      state.calls.push({ name: "FileDialog.openFiles", args: [options] });
      return ["/tmp/mock-screenshot.png"];
    },
  };
}

test("workspace switcher highlights only the hovered row, including the current workspace", async () => {
  const state = createFixtureState();
  const first = state.workspaces[0];
  state.workspaces.push({ ...first, summary: { ...first.summary, workspaceId: "ws-2", name: "Billing" }, sessions: [] });
  const rows = ["General", first.summary.name, "Billing", "New Workspace"];
  for (const [colorScheme, scale, highlight] of [
    ["dark", "default", "#ffffff2b"],
    ["light", "xlarge", "#285cae2e"],
  ] as const) {
    const app = await open("./App.tsx", {
      width: 1440, height: 900, platform: "macos", colorScheme,
      modules: {
        "devcroft/native": buildNativeMocks(state),
        "nsh": { "Storage.getItem": async (key: string) => key === "devcroft.ui.fontScale" ? scale : null },
      },
    });
    await app.waitFor("Add rate limiting");
    await app.press("label:Workspace");
    await app.waitFor("label:New Workspace");
    await app.keyboard.press("down");
    expect(app.viewStyle("label:General")?.backgroundColor).toBe(highlight);
    for (const row of rows) {
      await app.hover(`label:${row}`);
      for (const name of rows) {
        expect(app.viewStyle(`label:${name}`)?.backgroundColor).toBe(name === row ? highlight : undefined);
      }
    }
    expect(app.accessibility(`label:${first.summary.name}`)?.checked).toBe("true");
  }
});

test("Settings edits another workspace without switching the main session", async () => {
  const state = createFixtureState();
  const first = state.workspaces[0];
  state.profiles.push({ ...state.profiles[0], profileId: "prof-personal", name: "Personal", providerInstances: [] });
  state.workspaces.push({ ...first, summary: { ...first.summary, workspaceId: "ws-2", name: "Billing" }, sessions: [] });
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos",
    modules: {
      "nsh": { "Storage.getItem": async (key: string) => key === "devcroft.nav.preset" ? "neovim" : null },
      "nsh/desktop": buildDesktopMocks(state),
      "devcroft/native": buildNativeMocks(state),
    },
  });
  await app.waitFor("Add rate limiting");
  await app.press("label:Workspace");
  await app.waitFor("label:New Workspace");
  expect(app.shows("label:Workspace Settings")).toBe(false);
  expect(app.shows("Global Settings")).toBe(false);
  await app.keyboard.press("escape");
  await app.press("label:Settings");
  await app.waitFor("App Settings");
  expect(app.shows("label:Settings workspace")).toBe(false);
  await app.waitFor("label:Settings for cluster-platform >> text:Active");
  await app.press("label:Settings for Billing");
  await app.waitFor("label:Workspace name");
  expect(app.value("label:Workspace name")).toBe("Billing");
  await app.waitFor("label:Workspace bound profile >> text:Work");
  await app.press("label:Workspace bound profile");
  await app.press("Personal");
  await app.waitFor("label:Workspace bound profile >> text:Personal");
  await app.clear("label:Workspace name");
  await app.type("label:Workspace name", "Payments");
  await app.press("label:Settings for cluster-platform");
  await app.waitUntil(() => app.value("label:Workspace name") === first.summary.name);
  await app.clear("label:Workspace name");
  await app.type("label:Workspace name", "Discard this");
  await app.press("label:Settings for Billing");
  await app.waitUntil(() => app.value("label:Workspace name") === "Payments");
  await app.press("label:Settings for cluster-platform");
  await app.waitUntil(() => app.value("label:Workspace name") === "Discard this");
  await app.press("label:Discard workspace changes");
  expect(app.value("label:Workspace name")).toBe(first.summary.name);
  await app.press("label:Settings for Billing");
  await app.waitUntil(() => app.value("label:Workspace name") === "Payments");
  await app.press("label:Save workspace settings");
  await app.waitFor("Workspace settings saved.");
  expect(state.workspaces[1].summary.name).toBe("Payments");
  expect(state.workspaces[1].summary.profileId).toBe("prof-personal");
  expect(first.summary.profileId).toBe("prof-work");
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("label:Settings window"));
  await app.waitFor("Add rate limiting");
  await app.press("label:Settings");
  await app.press("label:Settings for cluster-platform");
  await app.waitFor("label:Workspace name");
  expect(app.value("label:Workspace name")).toBe(first.summary.name);
});

test("Workspace repositories keep the selected tab, isolate URL drafts, and confirm removal for the edited workspace", async () => {
  const state = createFixtureState();
  const first = state.workspaces[0];
  state.workspaces.push({ ...clone(first), summary: { ...first.summary, workspaceId: "ws-2", name: "Billing" }, sessions: [] });
  const app = await open("./App.tsx", {
    width: 1100, height: 780, platform: "macos",
    modules: { "nsh/desktop": buildDesktopMocks(state), "devcroft/native": buildNativeMocks(state) },
  });
  const removals = () => state.calls.filter((call) => call.name === "WorkspaceHost.removeRepo");
  await app.waitFor("Add rate limiting");
  await app.press("label:Settings");
  await app.press("label:Settings for cluster-platform");
  await app.press("label:Repositories");
  await app.waitFor("label:Remove repository api");
  expect(app.shows("label:Delete Workspace")).toBe(false);
  expect(app.shows("# cluster-platform")).toBe(false);
  await app.press("label:Add repository");
  await app.type("label:Add repository URL", "/repos/example");
  await app.press("label:Settings for Billing");
  await app.waitFor("Editing settings only · cluster-platform stays active");
  expect(app.shows("label:Add repository URL")).toBe(false);
  await app.press("label:Remove repository web");
  await app.waitFor("Remove web from Billing?");
  await app.press("label:Cancel repository removal");
  expect(removals()).toHaveLength(0);
  await app.press("label:Remove repository web");
  await app.waitFor("label:Confirm repository removal");
  await app.press("label:Confirm repository removal");
  await app.waitUntil(() => !app.shows("label:Remove repository web"));
  expect(removals().map((call) => call.args)).toEqual([["ws-2", "repo-web"]]);
  expect(first.repos.length).toBe(2);
  await app.press("label:Settings for cluster-platform");
  await app.waitFor("label:Remove repository web");
  expect(app.value("label:Add repository URL")).toBe("/repos/example");
  await app.press("label:Attach Repository");
  await app.waitFor("label:Remove repository example");
  await app.press("label:PR Watch Rules");
  await app.press("label:Include Draft PRs");
  await app.waitFor("label:Discard watch rule");
  await app.press("label:Settings for Billing");
  await app.waitFor("Editing settings only · cluster-platform stays active");
  expect(app.shows("label:Discard watch rule")).toBe(false);
  await app.press("label:Settings for cluster-platform");
  await app.press("label:Discard watch rule");
  expect(app.shows("label:Discard watch rule")).toBe(false);
});

test("Workspace repositories check for active agents and terminals before removal and handle new locks", async () => {
  const state = createFixtureState();
  let busy = true;
  let usageFailed = false;
  let attempts = 0;
  const app = await open("./App.tsx", {
    width: 1100, height: 780, platform: "macos",
    modules: {
      "nsh": { "Storage.getItem": async (key: string) => key === "devcroft.ui.fontScale" ? "xlarge" : null },
      "nsh/desktop": buildDesktopMocks(state),
      "devcroft/native": {
        ...buildNativeMocks(state),
        "WorkspaceHost.repoUsage": async () => {
          if (usageFailed) throw new Error("Host unavailable");
          return { agentRepoIds: busy ? ["repo-api"] : [], terminalRepoIds: busy ? ["repo-web"] : [] };
        },
        "WorkspaceHost.removeRepo": async () => {
          attempts++;
          busy = true;
          throw new Error("An active terminal now references this repository.");
        },
      },
    },
  });
  await app.waitFor("Add rate limiting");
  await app.press("label:Settings");
  await app.press("label:Settings for cluster-platform");
  await app.press("label:Repositories");
  await app.waitFor("In use");
  for (const [repo, reason] of [["api", "Wait for the agent"], ["web", "Close the terminal"]]) {
    await app.press(`label:Remove repository ${repo}`);
    await app.waitUntil(() => app.texts().some((text) => text.includes(reason)));
    expect(app.shows("label:Confirm repository removal")).toBe(false);
    await app.press("label:Cancel repository removal");
  }
  expect(attempts).toBe(0);
  busy = false;
  usageFailed = true;
  await app.press("label:Remove repository web");
  await app.waitFor("label:Retry usage check");
  expect(app.shows("label:Confirm repository removal")).toBe(false);
  usageFailed = false;
  await app.press("label:Retry usage check");
  await app.waitFor("label:Confirm repository removal");
  await app.press("label:Confirm repository removal");
  await app.waitFor("An active terminal now references this repository.");
  await app.press("label:Cancel repository removal");
  expect(attempts).toBe(1);
  expect(app.shows("label:Remove repository web")).toBe(true);
});

test("handoff summarizer validates saves and clears the local model", async () => {
  const state = createFixtureState();
  const app = await open("./App.tsx", { width: 1440, height: 900, platform: "macos",
    modules: { "devcroft/native": buildNativeMocks(state) } });
  await app.waitFor("Add rate limiting");
  await app.press("label:Settings");
  await app.waitFor("label:Profile Instructions");
  await app.press("label:Profile Instructions");
  await app.press("label:Handoff Summarizer");
  await app.press("Local Ollama");
  await app.waitFor("label:Local Ollama model");
  await app.press("label:Save Profile");
  await app.waitFor("Enter an installed local Ollama model.");
  await app.type("label:Local Ollama model", "test-model");
  await app.press("label:Save Profile");
  await app.waitUntil(() => state.profiles[0].handoffModel === "test-model");
  await app.press("label:Handoff Summarizer");
  await app.press("Deterministic");
  await app.press("label:Save Profile");
  await app.waitUntil(() => state.profiles[0].handoffModel === "");
});

test("settings add providers from the menu and keep font presets in balanced rows", async () => {
  const state = createFixtureState();
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });
  await app.waitFor("Add rate limiting");
  await app.press("label:Settings");
  await app.waitFor("Git & GitHub");
  await app.press("label:Add provider");
  await app.press("label:Add Claude provider");
  await app.waitFor("label:Provider display name 3");
  expect(app.value("label:Provider display name 3")).toBe("Claude");
  await app.press("label:Profile Instructions");
  await app.waitFor("label:Handoff Summarizer");
  await app.press("label:Handoff Summarizer");
  await app.press("Local Ollama");
  await app.waitFor("label:Local Ollama model");
  await app.press("label:Profile Accounts & models");
  expect(app.value("label:Provider display name 3")).toBe("Claude");

  await app.press("label:Appearance");
  const preset = (label: string) => app.layout(`label:Font size preset: ${label}`)!;
  await app.waitFor("label:Font size preset: Small");
  expect(preset("Extra Large").y).toBe(preset("Small").y);
  await app.press("label:Font size preset: Extra Large");
  await app.setViewport(680, 840);
  expect(preset("Default").y).toBe(preset("Small").y);
  expect(preset("Comfortable").y).toBeGreaterThan(preset("Small").y);
  expect(preset("Extra Large").y).toBe(preset("Comfortable").y);
  expect(preset("Extra Large").width).toBe(preset("Default").width);
});

test("opens Data Directory and Profile Settings and saves a custom data directory", async () => {
  const state = createFixtureState();
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos", clock: { time: Date.now() },
    modules: {
      "nsh/desktop": buildDesktopMocks(state),
      "devcroft/native": buildNativeMocks(state),
    },
  });

  await app.waitFor("Add rate limiting");
  await app.press("label:Settings");
  await app.waitFor("label:Profiles & Providers");
  await app.waitFor("label:Profile Name");
  await app.press("label:Settings for cluster-platform");
  await app.waitFor("label:Workspace name");
  await app.press("label:Data Directory");
  await app.waitFor("label:Data directory path");
  await app.waitFor("label:Settings window");
  expect(app.shows("Implement per-account rate limiting in api.")).toBe(true);
  await app.press("label:Choose data directory");
  await app.waitFor("label:Restart host and app");
  expect(state.calls.some((c) => c.name === "FileDialog.openFolder")).toBe(true);
  expect(
    state.calls.some((c) => c.name === "HostBridge.setDataDirectory" && c.args[0] === "/Users/dev/CustomDevcroft"),
  ).toBe(true);

  await app.press("label:Profiles & Providers");
  await app.waitFor("label:Profile Name");
  await app.press("label:Delete Profile");
  await app.waitFor("profile is still referenced by workspace 'cluster-platform'");
});

test("streams live text_delta events, retries a failed request, and hides retry once a newer message is sent", async () => {
  const state = createFixtureState();
  const conv = state.conversations["conv-session-1"];
  conv.workRequests[0].status = "failed";
  conv.workRequests[0].retryable = true;
  conv.attempts[0].status = "failed";
  conv.attempts[0].errorMessage = "provider exited unexpectedly";
  conv.pendingRequests = [];

  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos",
    clock: {},
    host: {},
    modules: { "devcroft/native": buildNativeMocks(state) },
  });

  await app.waitFor("Add rate limiting");
  await app.waitFor("provider exited unexpectedly");
  await app.waitFor("label:Retry last request");
  await app.waitFor("label:Retry request");
  await app.press("label:Retry last request");
  expect(state.calls.some((c) => c.name === "ThreadHost.retryAttempt")).toBe(true);

  conv.attempts[0].status = "running";
  await app.host.send("devcroft:event", {
    seq: 0,
    scope: "workspace:ws-1",
    kind: "attempt_started",
    payloadJson: "{}",
    resnapshotRequired: false,
  });
  await app.waitFor("Working…");
  await app.waitFor("label:Cancel active run");

  await app.host.send("devcroft:event", {
    seq: 0,
    scope: "conversation:conv-session-1",
    kind: "text_delta",
    payloadJson: JSON.stringify({ conversation_id: "conv-session-1", text: "Streaming live output" }),
    resnapshotRequired: false,
  });
  await app.waitFor("Streaming live output");
  await app.waitFor("Responding…");

  // Restore failed state, then verify sending a newer message (even while queued) hides retry options.
  conv.attempts[0].status = "failed";
  await app.host.send("devcroft:event", {
    seq: 0,
    scope: "conversation:conv-session-1",
    kind: "attempt_settled",
    payloadJson: JSON.stringify({ conversation_id: "conv-session-1", attempt_id: "att-1" }),
    resnapshotRequired: false,
  });
  await app.waitFor("label:Retry last request");

  const now = Date.now();
  conv.workRequests.push({
    ...conv.workRequests[0],
    requestId: "req-2",
    commandId: "cmd-2",
    prompt: "Try a different approach.",
    status: "queued",
    retryable: false,
    createdAtMs: now,
    updatedAtMs: now,
  });
  conv.items.push({
    itemId: "item-3",
    conversationId: "conv-session-1",
    itemSeq: 3,
    role: "user",
    kind: "message",
    content: "Try a different approach.",
    anchorsJson: "[]",
    attemptId: "",
    metadataJson: "{}",
    createdAtMs: now,
  });

  await app.host.send("devcroft:event", {
    seq: 0,
    scope: "conversation:conv-session-1",
    kind: "work_request_queued",
    payloadJson: JSON.stringify({ conversation_id: "conv-session-1", request_id: "req-2" }),
    resnapshotRequired: false,
  });

  await app.waitFor("Try a different approach.");
  expect(app.shows("label:Retry last request")).toBe(false);
  expect(app.shows("label:Retry request")).toBe(false);
  expect(app.shows("provider exited unexpectedly")).toBe(true);

  // After the newer message completes, retry remains hidden even though an earlier request failed.
  conv.workRequests[1].status = "completed";
  conv.attempts.push({
    ...conv.attempts[0],
    attemptId: "att-2",
    requestId: "req-2",
    status: "completed",
    errorMessage: "",
    createdAtMs: now + 100,
    acknowledgedAtMs: now + 200,
    completedAtMs: now + 500,
  });
  conv.items.push({
    itemId: "item-4",
    conversationId: "conv-session-1",
    itemSeq: 4,
    role: "assistant",
    kind: "message",
    content: "Completed the follow-up request.",
    anchorsJson: "[]",
    attemptId: "att-2",
    metadataJson: "{}",
    createdAtMs: now + 500,
  });

  await app.host.send("devcroft:event", {
    seq: 0,
    scope: "conversation:conv-session-1",
    kind: "attempt_completed",
    payloadJson: JSON.stringify({ conversation_id: "conv-session-1", attempt_id: "att-2" }),
    resnapshotRequired: false,
  });

  await app.waitFor("Completed the follow-up request.");
  expect(app.shows("label:Retry last request")).toBe(false);
  expect(app.shows("label:Retry request")).toBe(false);
  expect(app.shows("provider exited unexpectedly")).toBe(true);
});

test("chat file links stay within the conversation's repositories", () => {
  const state = createFixtureState();
  const ws = state.workspaces[0];
  const session = state.sessions["session-1"];
  const resolve = (url: string) => {
    const path = fileLinkPath(url);
    return path ? resolveFileLink(path, state.dataDir.activeDir, ws, session) : undefined;
  };
  const root = "file:///Users/dev/devcroft/workspaces/ws-1";
  expect(resolve("./api/src/my%20file.rs#L23")?.relPath).toBe("src/my file.rs");
  expect(resolve(root + "/sessions/session-1/repos/web/src/app.ts:42")?.repoId).toBe("repo-web");
  expect(resolve(root + "/repos/api/README.md")?.session).toBe(null);
  for (const url of ["file:///private/tmp/test.txt", root + "/sessions/session-2/repos/api/file",
    "api/../file", "api/%2E%2E/file", "api/%5cfile", "api/%00", "//server/file", "javascript:alert(1)", "src/app.ts"]) {
    expect(resolve(url)).toBe(undefined);
  }
});

test("opens an agent file link in the session editor", async () => {
  const state = createFixtureState();
  const snap = state.conversations["conv-session-1"];
  snap.items = [{ ...snap.items[0], role: "assistant", content: "[Limiter source](api/src/limiter.rs)" }];
  const app = await open("./App.tsx", {
    width: 1440, height: 1000, platform: "macos", clock: { time: Date.now() },
    host: {}, modules: { "devcroft/native": buildNativeMocks(state) },
  });
  await app.waitFor("Limiter source");
  await app.press("Limiter source");
  await app.waitFor("label:Tab limiter.rs");
  await app.waitFor("pub fn check_limit() -> bool {");
  expect(app.openedUrls()).toEqual([]);
});

test("renders the same safe rich content in task and workspace transcripts", async () => {
  const state = createFixtureState();
  // 1200 × 600 PNG, larger than the inline image bounds.
  const png = "iVBORw0KGgoAAAANSUhEUgAABLAAAAJYAQAAAABanSK3AAAAb0lEQVR4nO3BgQAAAADDoPlTX+EAVQEAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACvAWH3AAGvCOHAAAAAAElFTkSuQmCC";
  const mermaid = "flowchart LR\n  Queue --> Worker";
  const markdown = [
    "## Queue overview",
    "",
    "Normal paragraph",
    "",
    "**Queue status**",
    "",
    "| Repo | Result |",
    "| --- | --- |",
    "| api | Checks passed |",
    "",
    "![Scoped image](devcroft:media/med-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa)",
    "",
    "![Same image](devcroft:media/med-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa)",
    "",
    "![Release chart](devcroft:artifact/art-rich/2/img/chart.png)",
    "",
    "![Unavailable screenshot](devcroft:artifact/art-rich/2/missing.png)",
    "",
    "![Remote image blocked](https://example.test/tracker.png)",
    "",
    "[View chart](devcroft:artifact/art-rich/2/img/chart.png)",
    "",
    "[External docs](https://example.test/docs)",
    "",
    "[Blocked file](file:///private/tmp/test.txt)",
    "",
    "<b>Literal provider HTML</b>",
    "",
    "```mermaid",
    mermaid,
    "```",
  ].join("\n");
  const task = state.conversations["conv-session-1"];
  const chatId = "conv-chat-1";
  const chat = state.conversations[chatId];
  for (const snap of [task, chat]) {
    const id = snap.summary.conversationId;
    snap.items = [{ ...task.items[0], itemId: `${id}-rich`, role: "assistant", conversationId: id, content: markdown }];
  }
  const mediaScopes: string[] = [];
  let diagramRenders = 0;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 2000,
    platform: "macos", clock: { time: Date.now() },
    host: {},
    modules: { "devcroft/native": {
      ...buildNativeMocks(state),
      "ContentHost.getConversationMedia": async ({ requestingConversationId }: { requestingConversationId: string }) => {
        mediaScopes.push(requestingConversationId);
        return { src: `data:image/png;base64,${png}`, width: 1200, height: 600, filename: "chart.png" };
      },
      "DiagramRenderer.renderMermaid": async (source: string) => {
        expect(source.trim()).toBe(mermaid);
        diagramRenders += 1;
        return `data:image/png;base64,${png}`;
      },
      "ContentHost.getArtifactAssets": async ({ workspaceId, artifactId, rev, paths }: import("devcroft/native").ContentGetArtifactAssetsInput) => {
        if (paths[0] === "missing.png") throw new Error("Missing asset");
        expect([workspaceId, artifactId, rev, paths]).toEqual(["ws-1", "art-rich", 2, ["img/chart.png"]]);
        return [{ path: paths[0], mimeType: "image/png", contentBase64: png }];
      },
    } },
  });

  await app.waitFor("Add rate limiting");
  await app.waitFor("Checks passed");
  expect(app.spanStyle("text:Result").color).toBe("#3b4252ff");
  const body = app.spanStyle("Normal paragraph");
  expect(body.fontSize).toBe(14);
  expect(body.fontWeight).toBe(400);
  expect(body.lineHeight).toBe(22);
  expect(app.spanStyle("Queue overview").fontWeight).toBe(600);
  await app.waitFor("label:Mermaid diagram");
  await app.waitFor("label:Release chart");
  await app.waitFor("Unavailable screenshot");
  expect(app.shows("label:Enlarge Unavailable screenshot")).toBe(false);
  expect(app.shows("label:Enlarge Remote image blocked")).toBe(false);
  await app.waitFor("label:Enlarge Release chart");
  await app.press("label:Enlarge Release chart");
  await app.waitFor("label:Image preview Release chart");
  expect(app.viewStyle("id:image-preview-frame")!.backgroundColor ?? null).toBe(null);
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("label:Close image preview"));
  await app.keyboard.press("enter");
  await app.waitFor("label:Image preview Release chart");
  await app.press("label:Close image preview");
  await app.waitFor("<b>Literal provider HTML</b>");
  await app.press("View chart");
  await app.waitFor("label:Image preview chart.png");
  await app.press("label:Close image preview");
  await app.press("External docs");
  await app.press("Blocked file");
  expect(app.openedUrls()).toEqual(["https://example.test/docs"]);
  expect(app.requests().some(({ url }) => url.includes("tracker.png"))).toBe(false);

  await app.host.send("devcroft:event", {
    seq: 0, scope: "workspace:ws-1", kind: "attempt_started", payloadJson: "{}", resnapshotRequired: false,
  });
  await app.waitFor("label:Mermaid diagram");
  expect(diagramRenders).toBe(1);

  await app.press(chat.summary.title);
  await app.waitFor("label:Mermaid diagram");
  await app.waitFor("Checks passed");
  expect(diagramRenders).toBe(1);
  await app.waitFor("label:Enlarge Scoped image");
  expect(mediaScopes).toEqual(["conv-session-1", chatId]);
  await app.press("label:Add rate limiting");
  await app.waitFor("label:Enlarge Release chart");
  await app.press("label:Enlarge Release chart");
  await app.waitFor("label:Image preview Release chart");
  await app.press("label:Close image preview");
});

test("loads historical messages, jumps to beginning from Diff, and keeps history on tail refresh", async () => {
  const state = createFixtureState();
  const snap = state.conversations["conv-session-1"];
  snap.pendingRequests = [];
  snap.items = Array.from({ length: 103 }, (_, index): TimelineItemDto => ({
    ...snap.items[0],
    itemId: `history-${index + 1}`,
    itemSeq: index + 1,
    kind: "message",
    content: `Fixture entry ${index + 1}`,
  }));
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos",
    clock: {},
    host: {},
    modules: { "devcroft/native": buildNativeMocks(state) },
  });

  await app.waitFor("Load earlier messages");
  await app.scroll("label:Conversation messages", -10000);
  const sessionTitle = "label:Rename session Add rate limiting";
  const stickyTitle = "id:sticky-chat-title";
  await app.waitFor(sessionTitle);
  expect(app.shows(stickyTitle)).toBe(false);
  await app.scroll("label:Conversation messages", 500);
  await app.waitFor(stickyTitle);
  expect(app.shows("label:Workspace sections")).toBe(true);
  const pinnedY = app.layout(stickyTitle)!.y;
  await app.scroll("label:Conversation messages", 500);
  expect(app.layout(stickyTitle)!.y).toBe(pinnedY);
  await app.scroll("label:Conversation messages", -10000);
  await app.waitUntil(() => !app.shows(stickyTitle));
  const before = app.layout("text:Fixture entry 4")!.y;
  await app.press("Load earlier messages");
  await app.waitFor("Fixture entry 1");
  const after = app.layout("text:Fixture entry 4")!.y;
  expect(Math.abs(after - before)).toBeLessThan(2);
  snap.items.push({ ...snap.items[102], itemId: "history-104", itemSeq: 104, content: "New committed entry" });
  await app.host.send("devcroft:event", {
    seq: 2, scope: "conversation:conv-session-1", kind: "attempt_settled", payloadJson: "{}", resnapshotRequired: false,
  });
  await app.waitFor("New committed entry");
  await app.waitFor("Fixture entry 1");
  await app.scroll("label:Conversation messages", 1000);
  await app.waitFor(stickyTitle);
  await app.press("label:Sessions");
  await app.waitUntil(() => !app.shows(stickyTitle));

  // Verify jumping to beginning of paginated chat from Diff closes Diff and clears sticky title.
  await app.keyboard.press("mod+shift+d");
  await app.press("label:Go to beginning of chat");
  await app.waitFor("text:Fixture entry 1");
  expect(app.shows("Load earlier messages")).toBe(false);
  expect(app.shows("id:sticky-chat-title")).toBe(false);
  expect(app.shows("label:Session diff")).toBe(false);
});

test("auto-reloads clean checkout buffer on lock release and shows conflict banner for dirty draft", async () => {
  const state = createFixtureState();
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos",
    clock: {},
    host: {},
    modules: { "devcroft/native": buildNativeMocks(state) },
  });

  await app.waitFor("Add rate limiting");
  await app.keyboard.press("mod+shift+e");
  await app.waitFor("label:Repository editor");
  await app.waitFor("label:Folder src");
  await app.press("label:Folder src");
  await app.waitFor("label:Open file limiter.rs");
  await app.press("label:Open file limiter.rs");
  await app.waitFor("Read-only");

  // Simulate lock release + updated file content on disk -> clean buffer auto-reloads & becomes editable.
  state.sessions["session-1"].repos[0].writeLockAttemptId = "";
  state.files["session_repo:session-1:repo-api:src/limiter.rs"] = {
    content: "pub fn check_limit() -> bool {\n    false\n}\n",
    sha: "sha-api-v2",
    readOnly: false,
    lockedByAttemptId: "",
  };
  await app.host.send("devcroft:event", {
    seq: 11,
    scope: "workspace:ws-1",
    kind: "session_repo_locks_changed",
    payloadJson: JSON.stringify({ session_id: "session-1" }),
    resnapshotRequired: false,
  });
  await app.waitFor("Writable");

  // Edit buffer locally (dirty) while disk changes again -> non-destructive Compare/Reload/Keep banner appears.
  await app.type("label:Repository code editor: limiter.rs", "// local draft\n");
  await app.waitFor("Modified");
  state.files["session_repo:session-1:repo-api:src/limiter.rs"] = {
    content: "pub fn check_limit() -> bool {\n    // disk v3\n    false\n}\n",
    sha: "sha-api-v3",
    readOnly: false,
    lockedByAttemptId: "",
  };
  await app.host.send("devcroft:event", {
    seq: 12,
    scope: "workspace:ws-1",
    kind: "file_saved",
    payloadJson: JSON.stringify({ session_id: "session-1" }),
    resnapshotRequired: false,
  });
  await app.waitFor("label:Repository dirty draft conflict banner");
  await app.press("label:Reload repository file from disk");
  await app.waitFor("Writable");
});

test("opens a local session draft and creates the session with its first message", async () => {
  const state = createFixtureState();
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });

  await app.waitFor("Add rate limiting");
  await app.press("label:New Session");
  await app.keyboard.press("a");
  expect(app.value("label:Message")).toBe("a");
  expect(state.calls.filter(({ name }) => name === "WorkspaceHost.createSession")).toEqual([]);
  await app.type("label:Message", "udit quotas");
  await app.press("label:Hide sidebar");
  await app.waitFor("label:Show sidebar");
  const picker = app.layout("label:Workspace")!;
  const toggle = app.layout("label:Show sidebar")!;
  expect(picker.x >= 70).toBe(true);
  expect(toggle.x).toBeGreaterThanOrEqual(picker.x + picker.width);
  expect(app.layout("label:Attach Task")!.y).toBeGreaterThan(toggle.y + toggle.height);
  await app.press("label:Attach Task");
  await app.chooseMenuItem("#7 Limit account requests");
  await app.press("label:Turn approval policy");
  await app.press("label:Auto-edit");
  await app.press("label:Workspace Tasks");
  await app.waitFor("label:Edit task title");
  await app.press("label:Sessions");
  await app.waitFor("label:Attach Task");
  expect(app.value("label:Message")).toBe("audit quotas");
  await app.press("label:Send message");
  await app.waitFor("label:Rename session audit quotas");
  const creates = state.calls.filter(({ name }) => name === "WorkspaceHost.createSession");
  expect(creates.length).toBe(1);
  expect(creates[0].args.slice(1, 5)).toEqual(["ws-1", ["ticket-7"], "pi-codex-1", "audit quotas"]);
  expect(state.sessions["session-3"].repos).toEqual([]);
  expect(JSON.parse(String(creates[0].args[7])).approval_policy).toBe("untrusted");
  expect(state.calls.filter(({ name }) => name === "ThreadHost.enqueueWork")).toEqual([]);

  await app.type("label:Message", "Start with API quotas");
  await app.press("label:Send message");
  const followup = state.calls.find(({ name }) => name === "ThreadHost.enqueueWork");
  expect(followup?.args[3]).toBe("conv-session-3");
  expect(followup?.args[7]).toBe(creates[0].args[7]);
});

test("session creation moves only later text and screenshots into the follow-up draft", async () => {
  const state = createFixtureState();
  const mocks = buildNativeMocks(state);
  const create = mocks["WorkspaceHost.createSession"];
  let finish: (() => void) | undefined;
  mocks["WorkspaceHost.createSession"] = async request => {
    await new Promise<void>(resolve => { finish = resolve; });
    return create(request);
  };
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos", clock: {}, host: {},
    modules: { "devcroft/native": mocks },
  });
  await app.waitFor("Add rate limiting");
  await app.press("label:New Session");
  await app.type("label:Message", "First prompt");
  await app.dropFiles("id:conversation-composer", ["file:///tmp/first.png"]);
  await app.waitFor("label:Remove attachment first.png");
  await app.press("label:Send message");
  await app.waitUntil(() => !!finish);
  await app.clear("label:Message");
  await app.type("label:Message", "Follow-up");
  await app.dropFiles("id:conversation-composer", ["file:///tmp/next.png"]);
  await app.waitFor("label:Remove attachment next.png");
  finish!();
  await app.waitFor("label:Rename session First prompt");
  await app.waitFor("label:Remove attachment next.png");
  expect(app.shows("label:Remove attachment first.png")).toBe(false);
  expect(app.value("label:Message")).toBe("Follow-up");
  const initial = state.calls.find(c => c.name === "WorkspaceHost.createSession")!;
  expect(JSON.parse(String(initial.args[8])).map((a: { name: string }) => a.name)).toEqual(["first.png"]);
  await app.press("label:Send message");
  await app.waitUntil(() => state.calls.some(c => c.name === "ThreadHost.enqueueWork"));
  const sent = state.calls.find(c => c.name === "ThreadHost.enqueueWork")!;
  expect(sent.args[3]).toBe("conv-session-3");
  expect(JSON.parse(String(sent.args[10])).map((a: { name: string }) => a.name)).toEqual(["next.png"]);
});

test("a session created while viewing Tasks leaves no submitted draft behind", async () => {
  const state = createFixtureState();
  const mocks = buildNativeMocks(state);
  const create = mocks["WorkspaceHost.createSession"];
  let finish: (() => void) | undefined;
  mocks["WorkspaceHost.createSession"] = async (request) => {
    await new Promise<void>((resolve) => { finish = resolve; });
    return create(request);
  };
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": mocks },
  });

  await app.waitFor("Add rate limiting");
  await app.press("label:New Session");
  await app.type("label:Message", "Check quotas");
  await app.press("label:Send message");
  await app.waitUntil(() => !!finish);
  await app.press("label:Workspace Tasks");
  await app.waitFor("label:Edit task title");
  finish!();
  await app.waitUntil(() => !!state.sessions["session-3"]);
  expect(app.shows("label:Edit task title")).toBe(true);
  await app.press("label:Sessions");
  await app.waitFor("label:Message");
  expect(app.shows("label:Attach Task")).toBe(false);
  expect(app.value("label:Message")).toBe("");
});

test("task inspector only shows populated link groups and hides the last unlinked item", async () => {
  const state = createFixtureState();
  const task = state.tickets[0];
  const session = state.workspaces[0].sessions[0];
  const detail: TaskDetailDto = {
    summary: task, description: "Task details", comments: [], sessions: [],
    subtasks: [
      { taskId: "done", taskNumber: 8, title: "Finished", status: "done", description: "Finished body" },
      { taskId: "todo", taskNumber: 9, title: "Remaining", status: "todo", description: "Remaining body" },
    ],
    artifacts: [{ artifactId: "plan", title: "Rollout plan", latestRev: 3, relation: "related", mimeType: "text/markdown" }],
    pullRequests: [{ pullRequestId: "pr-1", workspaceRepoId: "repo-api", repoName: "api", prNumber: 74,
      title: "Roll out limits", state: "open", isDraft: false, author: "", baseRef: "", headRef: "", watched: false,
      checksJson: "[]", syncedAtMs: 0, url: "" }],
  };
  const app = await open("./App.tsx", {
    width: 1600, height: 900, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": {
      ...buildNativeMocks(state),
      "TaskHost.get": async () => clone(detail),
      "TaskHost.linkSession": async ({ workspaceId: _ws, sessionId: id, taskId }: import("devcroft/native").TaskLinkSessionInput) => {
        expect(id).toBe(session.sessionId);
        expect(taskId).toBe(task.taskId);
        detail.sessions = [{ ...session, implementation: false }];
      },
      "TaskHost.unlinkSession": async () => { detail.sessions = []; },
    } },
  });
  await app.press("label:Workspace Tasks");
  await app.waitFor("Remaining body");
  expect(app.shows("Finished body")).toBe(false);
  expect(app.shows("label:Task inspector Subtasks")).toBe(false);
  expect(app.shows("label:Task inspector Sessions")).toBe(false);
  await app.waitFor("label:Task inspector Pull Requests");
  await app.waitFor("label:Task inspector Artifacts");
  await app.waitFor("Rollout plan");
  await app.press("label:Task inspector Artifacts");
  await app.waitUntil(() => !app.shows("Rollout plan"));
  await app.press("label:Task actions");
  await app.chooseMenuItem("Link…");
  await app.press("label:Link session to task");
  await app.chooseMenuItem(session.title);
  await app.waitFor("label:Task inspector Sessions");
  await app.waitFor("label:New linked session");
  await app.hover(session.title);
  await app.press(`label:Unlink session ${session.title}`);
  await app.waitUntil(() => !app.shows("label:Task inspector Sessions"));
  await app.waitFor("label:Task inspector Pull Requests");
});

test("task edits preserve title selection and mid-line description typing with rich text and screenshots", async () => {
  const state = createFixtureState();
  const task = state.tickets[0];
  task.title = "before after";
  const detail: TaskDetailDto = {
    summary: task, description: "", comments: [], sessions: [], subtasks: [], artifacts: [], pullRequests: [],
  };
  const name = "a".repeat(64) + ".png";
  let imageData = "";
  let reads = 0;
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": {
      ...buildNativeMocks(state),
      "TaskHost.get": async () => clone(detail),
      "TaskHost.update": async ({ changes }: import("devcroft/native").TaskUpdateInput) => {
        if (changes.title) task.title = changes.title;
        if (changes.description != null) detail.description = changes.description;
        return clone(detail);
      },
      "TaskHost.putImage": async (workspace: string, data: string) => {
        expect(workspace).toBe("ws-1");
        imageData = data;
        return name;
      },
      "TaskHost.image": async (workspace: string, asset: string) => {
        expect(workspace).toBe("ws-1");
        expect(asset).toBe(name);
        reads++;
        return "data:image/png;base64," + imageData;
      },
    } },
  });
  await app.press("label:Workspace Tasks");
  await app.waitFor("label:Edit task title");
  await app.press("label:Edit task title");
  for (const key of ["mod+a", "x", "y"]) await app.keyboard.press(key);
  await app.press("Save title");
  expect(task.title).toBe("xy");
  await app.press("label:Edit description");
  for (const key of ["a", "b", "left", "x", "y", "right", "mod+b", "z", "mod+b"]) await app.keyboard.press(key);
  await app.paste("label:Task description", { files: ["fixtures/paste.png"] });
  await app.waitUntil(() => !!imageData);
  await app.press("Save description");
  await app.waitUntil(() => !!detail.description);
  expect(detail.description.includes("axyb**z**")).toBe(true);
  expect(detail.description.includes("task-images/" + name)).toBe(true);
  expect(detail.description.includes("base64")).toBe(false);
  await app.waitFor("label:Enlarge paste.png");
  await app.press("label:Enlarge paste.png");
  await app.waitFor("label:Image preview paste.png");
  await app.press("label:Close image preview");
  const beforeEdit = reads;
  await app.press("label:Edit description");
  await app.waitUntil(() => reads > beforeEdit);
});

test("editing a task keeps linked images inline with the surrounding Markdown", async () => {
  const state = createFixtureState();
  const inline = "before [![Chart](chart.png)](https://example.org/chart) after";
  const detail: TaskDetailDto = {
    summary: state.tickets[0], description: inline, comments: [], sessions: [], subtasks: [], artifacts: [], pullRequests: [],
  };
  let saved = "";
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos", clock: {},
    modules: { "devcroft/native": {
      ...buildNativeMocks(state),
      "TaskHost.get": async () => clone(detail),
      "TaskHost.update": async ({ changes }: import("devcroft/native").TaskUpdateInput) => {
        saved = changes.description ?? "";
        return { ...detail, description: saved };
      },
    } },
  });
  await app.press("label:Workspace Tasks");
  await app.waitFor("label:Edit description");
  await app.press("label:Edit description");
  await app.keyboard.press("mod+right");
  await app.keyboard.press("x");
  await app.press("Save description");
  await app.waitUntil(() => !!saved);
  expect(saved).toBe(inline + "x");
});

test("new task dialog stays centered and keeps the draft when the window shrinks", async () => {
  const state = createFixtureState();
  const app = await open("./App.tsx", {
    width: 1852, height: 900, platform: "macos",
    modules: {
      "nsh": { "Storage.getItem": async (key: string) => key === "devcroft.ui.fontScale" ? "xlarge" : null },
      "devcroft/native": buildNativeMocks(state),
    },
  });
  await app.press("label:Workspace Tasks");
  await app.waitFor("label:Edit task title");
  await app.press("label:New Task");
  await app.waitFor("label:Create task dialog");
  expect(app.enabled("label:Create task")).toBe(false);
  await app.keyboard.press("a");
  expect(app.value("label:New task title")).toBe("a");
  expect(app.enabled("label:Create task")).toBe(true);

  for (const [width, height] of [[1852, 900], [540, 420]]) {
    await app.setViewport(width, height);
    const form = app.layout("label:Create task form")!;
    expect(form.x).toBeGreaterThan(0);
    expect(form.y).toBeGreaterThan(0);
    expect(Math.abs(form.x * 2 + form.width - width)).toBeLessThan(2);
    expect(Math.abs(form.y * 2 + form.height - height)).toBeLessThan(2);
    const description = app.layout("label:New task description")!;
    const create = app.layout("label:Create task")!;
    if (width === 1852) {
      const textInset = description.x - form.x;
      expect(form.width - 2 * textInset).toBe(668);
      expect(create.y - description.y).toBeGreaterThan(340);
    } else {
      expect(create.y - description.y).toBeGreaterThan(160);
    }
    expect(create.y + create.height).toBeLessThan(form.y + form.height);
  }
  expect(app.value("label:New task title")).toBe("a");
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("label:Create task dialog"));
});

test("manages tasks and subtasks and opens a prelinked session draft", async () => {
  const state = createFixtureState();
  const parent = state.tickets[0];
  parent.title = "Limit account requests across all workspaces and show remaining quota in the account settings panel";
  const descriptions = new Map<string, string>();
  const comments: TaskDetailDto["comments"] = [];
  const detail = (taskId: string): TaskDetailDto => ({
    summary: state.tickets.find((task) => task.taskId === taskId)!,
    description: descriptions.get(taskId) ?? "",
    subtasks: state.tickets.filter((task) => task.parentTaskId === taskId && !task.archivedAtMs)
      .map((task) => ({ ...task, description: descriptions.get(task.taskId) ?? "" })),
    comments, sessions: [], artifacts: [], pullRequests: [],
  });
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos", clock: { time: Date.now() }, host: {},
    modules: { "devcroft/native": {
      ...buildNativeMocks(state),
      "TaskHost.get": async ({ workspaceId: _ws, taskId: id }: import("devcroft/native").TaskGetInput) => clone(detail(id)),
      "TaskHost.addComment": async ({ workspaceId: _ws, taskId: _id, body }: import("devcroft/native").TaskAddCommentInput) => {
        comments.push({ commentId: "comment-1", authorKind: "user", authorLabel: "You", sessionId: "", conversationId: "", body, createdAtMs: Date.now() });
        return clone(comments[0]);
      },
      "TaskHost.create": async ({ workspaceId: _ws, title, description, sessionIds: _sessions, parentTaskId }: import("devcroft/native").TaskCreateInput) => {
        expect(description).toBe(parentTaskId ? "Add tests" : "Write docs");
        const task: TaskSummaryDto = {
          ...parent, taskId: `ticket-${state.tickets.length + 7}`, taskNumber: state.tickets.length + 7,
          title, parentTaskId: parentTaskId ?? "", status: "todo", progress: { ...parent.progress },
        };
        state.tickets.push(task);
        if (parentTaskId) parent.progress.subtaskTotal++;
        return { ...task };
      },
      "TaskHost.update": async ({ workspaceId: _ws, taskId: id, changes }: import("devcroft/native").TaskUpdateInput) => {
        const { summary } = detail(id);
        if (changes.status) summary.status = changes.status;
        if (changes.title) summary.title = changes.title;
        if (changes.description != null) descriptions.set(id, changes.description);
        parent.progress.subtaskDone = detail(parent.taskId).subtasks.filter((task) => task.status === "done").length;
        return clone(detail(id));
      },
      "TaskHost.archive": async ({ workspaceId: _ws, taskId: id, archived }: import("devcroft/native").TaskArchiveInput) => {
        detail(id).summary.archivedAtMs = archived ? Date.now() : 0;
        return clone(detail(id));
      },
    } },
  });

  await app.press("label:Workspace Tasks");
  await app.waitFor("label:Edit task title");
  const heading = app.layout("label:Edit task title")!;
  expect(heading.width).toBeLessThanOrEqual(668);
  expect(heading.height).toBeGreaterThan(32);
  const workspacePicker = app.layout("label:Workspace")!;
  const workspaceSections = app.layout("label:Workspace sections")!;
  expect(workspacePicker.x + workspacePicker.width).toBeLessThanOrEqual(workspaceSections.x + workspaceSections.width);
  expect(Math.abs(workspacePicker.y - workspaceSections.y)).toBeLessThan(6);
  await app.press("label:Toggle In Progress tasks");
  expect(app.shows(`label:Open task #7 ${parent.title}`)).toBe(false);
  await app.press("label:Toggle In Progress tasks");
  await app.type("label:Task comment", "Ready for feedback");
  await app.keyboard.press("mod+enter");
  await app.waitUntil(() => comments.length === 1);
  expect(comments[0].body).toBe("Ready for feedback");
  await app.press("label:Search tasks and filters");
  await app.press("label:Filter task status");
  await app.press("Done");
  await app.waitFor("No matching tasks.");
  await app.press("label:Filter task status");
  await app.press("All");

  await app.press("label:Edit description");
  await app.type("label:Task description", "Wait for the rollout.");
  state.workspaces[0].summary.repoCount = 3;
  await app.host.send("devcroft:event", {
    seq: 1, scope: "workspace:ws-1", kind: "task_updated", payloadJson: "{}", resnapshotRequired: false,
  });
  await app.press("label:Workspace");
  await app.waitFor("3 repos");
  await app.keyboard.press("escape");
  expect(app.value("label:Task description")).toBe("Wait for the rollout.");
  await app.press("Save description");
  await app.waitFor("Wait for the rollout.");

  await app.press("label:New Task");
  await app.type("label:New task title", "Document rollout");
  await app.type("label:New task description", "Write docs");
  await app.press("label:Create task");
  await app.waitFor("label:Open task #8 Document rollout");
  await app.press(`label:Open task #7 ${parent.title}`);
  await app.press("label:Add subtask");
  await app.type("label:Subtask title", "Cancel this subtask");
  await app.keyboard.press("escape");
  expect(app.shows("label:Subtask title")).toBe(false);
  await app.press("label:Add subtask");
  await app.type("label:Subtask title", "Cover account limits");
  await app.type("label:New task description", "Add tests");
  await app.press("label:Create subtask");
  await app.waitFor("label:Toggle subtask #9 Cover account limits");
  expect(app.shows("label:Open task #9 Cover account limits")).toBe(false);
  await app.waitFor("Collapse all");
  await app.waitFor("Wait for the rollout.");
  await app.press("label:Edit subtask #9 Cover account limits");
  await app.type("label:Subtask description", "Check per-account quo");
  for (const key of ["t", "a", "s", "."]) await app.keyboard.press(key);
  await app.press("Save subtask");
  await app.waitFor("Check per-account quotas.");
  await app.press("Collapse all");
  await app.waitUntil(() => !app.shows("Check per-account quotas."));
  await app.press("label:Toggle subtask #9 Cover account limits");
  await app.waitFor("Check per-account quotas.");
  await app.waitFor("Wait for the rollout.");
  await app.press("label:Open subtask #9 Cover account limits");
  await app.press("label:Task actions");
  await app.chooseMenuItem("Archive task");
  await app.waitUntil(() => !app.shows("label:Edit description"));
  await app.press("label:Back to parent task");
  await app.press("label:View archived subtask #9 Cover account limits");
  await app.press("label:Task actions");
  await app.chooseMenuItem("Restore task");
  await app.waitFor("label:Edit description");
  await app.press("label:Back to parent task");
  await app.press("label:Mark #9 Cover account limits done");
  await app.waitFor("label:Progress 1/1");
  expect(state.tickets.find(({ taskId }) => taskId === "ticket-9")?.parentTaskId).toBe("ticket-7");

  await app.press("label:Task actions");
  await app.chooseMenuItem("Archive task");
  await app.waitUntil(() => parent.archivedAtMs > 0 && !app.shows("label:Edit description"));
  await app.press("label:Task actions");
  await app.chooseMenuItem("Restore task");
  await app.waitFor("label:Edit description");
  for (const section of ["Sessions", "Pull Requests", "Artifacts", "Subtasks"]) {
    expect(app.shows(`label:Task inspector ${section}`)).toBe(false);
  }
  await app.press("label:Task actions");
  await app.chooseMenuItem("New session");
  await app.waitFor("label:Message");
  expect(state.calls.filter(({ name }) => name === "WorkspaceHost.createSession")).toEqual([]);
  await app.type("label:Message", "Review the account limits");
  await app.press("label:Send message");
  const created = state.calls.find(({ name }) => name === "WorkspaceHost.createSession")!;
  expect(created.args[2]).toEqual(["ticket-7"]);
  expect(JSON.parse(created.args[7] as string).approval_policy).toBe("never");
});

test("drafts implementation sessions from task and subtask headings before sending", async () => {
  const state = createFixtureState();
  const parent: TaskSummaryDto = {
    ...state.tickets[0], taskId: "ticket-7", taskNumber: 7, title: "Add rate limiting",
    status: "todo", parentTaskId: "", progress: { ...state.tickets[0].progress, subtaskDone: 1, subtaskTotal: 2, checklistDone: 0, checklistTotal: 0 },
  };
  const openSubtask: TaskSummaryDto = {
    ...parent, taskId: "ticket-8", taskNumber: 8, title: "Add token bucket middleware",
    status: "todo", parentTaskId: "ticket-7", progress: { ...state.tickets[0].progress, subtaskDone: 0, subtaskTotal: 0, checklistDone: 0, checklistTotal: 0 },
  };
  const doneSubtask: TaskSummaryDto = {
    ...parent, taskId: "ticket-9", taskNumber: 9, title: "Document limits",
    status: "done", parentTaskId: "ticket-7", progress: { ...state.tickets[0].progress, subtaskDone: 0, subtaskTotal: 0, checklistDone: 0, checklistTotal: 0 },
  };
  const doneTask: TaskSummaryDto = {
    ...parent, taskId: "ticket-10", taskNumber: 10, title: "Shipped task",
    status: "done", parentTaskId: "", progress: { ...state.tickets[0].progress, subtaskDone: 0, subtaskTotal: 0, checklistDone: 0, checklistTotal: 0 },
  };
  const linkedInProgressTask: TaskSummaryDto = {
    ...parent, taskId: "ticket-11", taskNumber: 11, title: "Active session task",
    status: "in_progress", parentTaskId: "", progress: { ...state.tickets[0].progress, subtaskDone: 0, subtaskTotal: 0, checklistDone: 0, checklistTotal: 0 },
  };
  state.tickets = [parent, openSubtask, doneSubtask, doneTask, linkedInProgressTask];
  const source = state.workspaces[0].sessions[0];
  source.linkedTasks = [parent, openSubtask].map((task) => ({ ...task, implementation: false }));
  const updatedStatuses: Array<{ taskId: string; status?: string | null }> = [];
  const detail = (id: string) => {
    const summary = state.tickets.find((t) => t.taskId === id)!;
    return {
      summary,
      description: "Implement per-account limits.",
      subtasks: state.tickets.filter((t) => t.parentTaskId === id).map((sub) => ({
        taskId: sub.taskId, taskNumber: sub.taskNumber, title: sub.title, status: sub.status, description: "",
      })),
      comments: [],
      sessions: id === "ticket-11" || id === "ticket-7" ? [{
        implementation: id === "ticket-11",
        sessionId: state.workspaces[0].sessions[0].sessionId,
        title: state.workspaces[0].sessions[0].title,
        runningThreadCount: 1,
        pendingApprovalCount: 0,
        blockerCount: 0,
        cleanupPhase: "active",
      }] : [],
      artifacts: [],
      pullRequests: [],
    };
  };

  const mocks = buildNativeMocks(state);
  let rejectCreation = false;
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": {
      ...mocks,
      "WorkspaceHost.createSession": async (request: import("devcroft/native").WorkspaceCreateSessionInput) => {
        if (rejectCreation) throw new Error("Creation failed");
        return mocks["WorkspaceHost.createSession"](request);
      },
      "TaskHost.get": async ({ taskId }: import("devcroft/native").TaskGetInput) => clone(detail(taskId)),
      "TaskHost.update": async ({ taskId, changes }: import("devcroft/native").TaskUpdateInput) => {
        updatedStatuses.push({ taskId, status: changes.status });
        const summary = state.tickets.find((t) => t.taskId === taskId)!;
        if (changes.status) summary.status = changes.status;
        return clone(detail(taskId));
      },
    } },
  });

  await app.keyboard.press("mod+2");
  await app.waitFor("label:Start task #7");
  await app.waitFor("label:Start subtask #8");
  expect(app.shows("label:Start subtask #9")).toBe(false);

  // The running session that created these tasks should not replace Start.
  expect(app.shows("label:Open session for task #7")).toBe(false);
  expect(app.shows("label:Open session for subtask #8")).toBe(false);

  // Start opens a prefilled draft without creating a session or changing status.
  await app.press("label:Start subtask #8");
  await app.waitFor("label:Remove task #8");
  await app.waitFor("label:Message");
  const subtaskPrompt = "Implement subtask #8 of task #7. Verify the changes. Create a PR once finished.";
  expect(app.value("label:Message")).toBe(subtaskPrompt);
  expect(state.calls.filter(({ name }) => name === "WorkspaceHost.createSession")).toEqual([]);
  expect(updatedStatuses).toEqual([]);

  // Leaving the draft without sending is not a task start.
  await app.keyboard.press("mod+2");
  await app.waitFor("label:Start subtask #8");
  expect(openSubtask.status).toBe("todo");
  expect(updatedStatuses).toEqual([]);
  await app.press("label:Start subtask #8");
  await app.waitFor("label:Message");
  await app.press("label:Model");
  await app.waitFor("label:GPT-6.2-Astra");
  await app.press("label:GPT-6.2-Astra · Codex Work · Ultra");
  await app.waitUntil(() => !app.shows("label:Search models"));
  await app.type("label:Message", " Add regression tests.");
  rejectCreation = true;
  await app.press("label:Send message");
  await app.waitFor("Error: Creation failed");
  expect(app.value("label:Message")).toBe(subtaskPrompt + " Add regression tests.");
  expect(updatedStatuses).toEqual([]);
  rejectCreation = false;
  await app.press("label:Send message");
  await app.waitUntil(() => updatedStatuses.length === 1);
  const subtaskCall = state.calls.find(({ name }) => name === "WorkspaceHost.createSession")!;
  expect(subtaskCall.args[2]).toEqual(["ticket-8"]);
  expect(subtaskCall.args[4]).toBe(subtaskPrompt + " Add regression tests.");
  expect(subtaskCall.args.slice(5, 7)).toEqual(["gpt-6.2-astra", "ultra"]);
  expect(updatedStatuses).toEqual([{ taskId: "ticket-8", status: "in_progress" }]);

  // The parent task follows the same draft path.
  await app.keyboard.press("mod+2");
  await app.waitFor("label:Start task #7");
  await app.waitFor("label:Open session for subtask #8");
  await app.press("label:Start task #7");
  await app.waitFor("label:Remove task #7");
  await app.waitFor("label:Message");
  expect(app.value("label:Message")).toBe("Implement task #7. Verify the changes. Create a PR once finished.");
  expect(state.calls.filter(({ name }) => name === "WorkspaceHost.createSession").length).toBe(1);
  expect(updatedStatuses.length).toBe(1);
  await app.press("label:Send message");
  await app.waitUntil(() => updatedStatuses.length === 2);
  const taskCall = state.calls.filter(({ name }) => name === "WorkspaceHost.createSession")[1];
  expect(taskCall.args[2]).toEqual(["ticket-7"]);
  expect(taskCall.args[4]).toBe("Implement task #7. Verify the changes. Create a PR once finished.");
  expect(updatedStatuses).toEqual([
    { taskId: "ticket-8", status: "in_progress" },
    { taskId: "ticket-7", status: "in_progress" },
  ]);

  // Done tasks hide the Start button.
  await app.keyboard.press("mod+2");
  await app.waitFor("label:Open task #10 Shipped task");
  await app.press("label:Open task #10 Shipped task");
  await app.waitFor("Shipped task");
  expect(app.shows("label:Start task #10")).toBe(false);
  expect(app.shows("label:Open session for task #10")).toBe(false);

  // Tasks with an active implementation session show Open session instead of Start.
  await app.press("label:Open task #11 Active session task");
  await app.waitFor("label:Open session for task #11");
  expect(app.shows("label:Start task #11")).toBe(false);
  await app.press("label:Open session for task #11");
  await app.waitFor("label:Message");
  expect(state.calls.filter(({ name }) => name === "WorkspaceHost.createSession").length).toBe(2);
});

test("creates a linked task with a description from the session inspector", async () => {
  const state = createFixtureState();
  const app = await open("./App.tsx", {
    width: 1600, height: 900, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": {
      ...buildNativeMocks(state),
      "TaskHost.create": async (request: import("devcroft/native").TaskCreateInput) => {
      const args: unknown[] = [undefined, request.workspaceId, request.title, request.description, request.sessionIds, request.parentTaskId];
        state.calls.push({ name: "TaskHost.create", args });
        return state.tickets[0];
      },
    } },
  });

  await app.waitFor("Add rate limiting");
  await app.waitFor("label:Inspector actions");
  expect(app.shows("label:Repositories")).toBe(true);
  expect(app.shows("label:Session pull requests")).toBe(false);
  expect(app.shows("label:Artifacts")).toBe(false);
  expect(app.shows("label:Tasks")).toBe(false);
  await app.press("label:Inspector actions");
  await app.chooseMenuItem("Create linked task");
  await app.type("label:New task title", "Check limits");
  await app.type("label:New task description", "Verify account limits");
  await app.keyboard.press("mod+enter");
  await app.waitUntil(() => !app.shows("label:Create task form"));
  expect(state.calls.find((call) => call.name === "TaskHost.create")?.args.slice(1, 5))
    .toEqual(["ws-1", "Check limits", "Verify account limits", ["session-1"]]);
});

test("shows only top-level linked tasks in the session inspector and passes PR task links", async () => {
  const state = createFixtureState();
  const first = state.tickets[0];
  const second = { ...first, taskId: "ticket-8", taskNumber: 8, title: "Document rollout" };
  const child = { ...first, taskId: "ticket-9", taskNumber: 9, parentTaskId: first.taskId, title: "Check limits" };
  state.tickets.push(second, child);
  const links = [first, child].map((task) => ({ ...task, implementation: false }));
  state.sessions["session-1"].linkedTasks = links;
  state.sessions["session-1"].summary.linkedTasks = links;
  const app = await open("./App.tsx", {
    width: 1600, height: 900, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": {
      ...buildNativeMocks(state),
      "ContentHost.syncPullRequests": async (request: import("devcroft/native").ContentSyncPullRequestsInput) => {
      const args: unknown[] = [undefined, request.workspaceId, request.sessionId];
        state.calls.push({ name: "ContentHost.syncPullRequests", args });
        return [];
      },
      "ContentHost.createPullRequest": async (request: import("devcroft/native").ContentCreatePullRequestInput) => {
      const args: unknown[] = [request.workspaceId, request.sessionId, request.workspaceRepoId, request.title, request.body, request.baseRef, request.draft, request.taskIds];
        state.calls.push({ name: "ContentHost.createPullRequest", args });
      },
    } },
  });

  await app.waitFor("Add rate limiting");
  await app.waitFor("label:Open linked task #7");
  await app.waitFor(`#7 ${first.title}`);
  expect(app.shows("label:Open linked task #9")).toBe(false);
  await app.waitUntil(() => state.calls.some(({ name, args }) =>
    name === "ContentHost.syncPullRequests" && args[2] === "session-1"));
  expect(app.shows("label:Tasks")).toBe(true);
  await app.press("label:Inspector actions");
  await app.chooseMenuItem("Create PR");
  await app.waitFor("label:Remove PR task #7");
  await app.press("label:Link task on PR creation");
  await app.chooseMenuItem("#8 Document rollout");
  await app.press("label:Create pull request");
  expect(state.calls.find(({ name }) => name === "ContentHost.createPullRequest")?.args[7]).toEqual(["ticket-7", "ticket-9", "ticket-8"]);
});

test("supports exploratory sessions before and after their first checkout", async () => {
  const state = createFixtureState();
  const app = await open("./App.tsx", {
    width: 1600,
    height: 900,
    platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });

  await app.press("Architecture exploration");
  await app.waitFor("label:Threads & Reviews");
  await app.waitUntil(() => !app.shows("label:Repositories"));
  await app.waitFor("label:Inspector actions");
  await app.keyboard.press("mod+shift+d");
  await app.waitFor("No repositories checked out.");
  await app.press("label:Close session tools");
  await app.keyboard.press("mod+/");
  await app.waitFor("/tmp/ws/repos/api");
  expect(state.terminals[0].cwd).toBe("/tmp/ws/repos/api");
  await app.keyboard.press("mod+/");
  await app.keyboard.press("mod+shift+e");
  await app.press("label:Check out to edit");
  await app.chooseMenuItem("web");
  await app.waitFor("label:Editor checkout");
  const checkout = state.calls.find(({ name }) => name === "WorkspaceHost.checkoutSessionRepos");
  expect(checkout?.args.slice(1, 3)).toEqual(["ws-1", "session-explore"]);
  await app.keyboard.press("mod+/");
  await app.waitFor("label:Workspace terminal tab web-1");
  expect(state.terminals[1].cwd).toBe("/tmp/ws/repos/web");
});

test("toggles the session terminal, remembers selected repository default branch, and switches checkout shells", async () => {
  const state = createFixtureState();
  state.workspaces[0].repos[1].defaultBranch = "stable";
  state.sessions["session-1"].repos.reverse();
  const app = await open("./App.tsx", {
    width: 1600,
    height: 900,
    platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });

  await app.waitFor("Add rate limiting");
  await app.keyboard.press("mod+/");
  await app.waitFor("/tmp/ws/repos/api");
  await app.keyboard.press("mod+/");
  await app.waitUntil(() => !app.shows("label:Workspace Terminal"));
  await app.hover("label:Repository card: api");
  await app.press("label:Terminal: api");
  await app.waitFor("/tmp/ws/sessions/session-1/repos/api");
  await app.press("label:Hide terminal");
  await app.hover("label:Repository card: web");
  await app.press("label:Terminal: web");
  await app.waitFor("/tmp/ws/sessions/session-1/repos/web");
  expect(state.terminals.length).toBe(3);
  await app.press("label:Hide terminal");
  await app.keyboard.press("mod+/");
  await app.waitFor("/tmp/ws/repos/web");
  await app.waitFor("label:Workspace terminal checkout >> text:stable");
  await app.press("label:Hide terminal");
  await app.hover("label:Repository card: api");
  await app.press("label:Terminal: api");
  await app.waitFor("/tmp/ws/sessions/session-1/repos/api");
  await app.press("label:Workspace terminal checkout");
  await app.press("default");
  await app.waitFor("label:Workspace terminal tab api-1");
  await app.press("label:Hide terminal");

  await app.keyboard.press("mod+/");
  await app.waitFor("label:Workspace Terminal");
  expect(state.calls.some((c) => c.name === "TerminalHost.open" && c.args[0] === "workspace_root")).toBe(true);
  await app.waitFor("label:Workspace terminal tab api-1");
  await app.press("label:Workspace terminal checkout");
  await app.waitFor("CANONICAL");
  await app.waitFor("SESSION CHECKOUTS");
  await app.press("label:Terminal checkout: Add rate limiting");
  await app.waitFor("label:Workspace terminal tab api-1");
  await app.waitFor("/tmp/ws/sessions/session-1/repos/api");
  await app.press("label:Workspace terminal checkout");
  await app.press("default");
  await app.waitFor("label:Workspace terminal tab api-1");
  await app.press("label:Workspace terminal repository");
  await app.waitFor("REPOSITORIES");
  await app.waitFor("SCOPES");
  await app.waitFor("label:Terminal repository: web >> text:+1");
  await app.press("label:Terminal repository: web");
  await app.waitFor("label:Workspace terminal tab web-1");
  await app.waitFor("label:Workspace terminal checkout >> text:stable");
  await app.press("label:Workspace terminal checkout");
  await app.press("label:Terminal checkout: Add rate limiting");
  await app.waitFor("/tmp/ws/sessions/session-1/repos/web");
  expect(state.calls.some((call) => call.name === "TerminalHost.open"
    && call.args[0] === "session_scoped" && call.args[1] === "ws-1"
    && call.args[2] === "session-1" && call.args[3] === "web")).toBe(true);
  await app.press("label:Workspace terminal repository");
  await app.press("label:Terminal repository: api");
  await app.waitFor("label:Workspace terminal tab api-1");
  expect(state.terminals.length).toBe(4);
  await app.press("label:Workspace terminal repository");
  await app.press("Workspace Root");
  await app.waitFor("label:Workspace terminal tab ws-1");
  expect(app.shows("label:Workspace terminal checkout")).toBe(false);
  await app.press("label:Workspace terminal repository");
  await app.press("Global Shell");
  await app.waitFor("label:Workspace terminal tab global-1");
  await app.waitFor("label:Workspace terminal tab global-1 >> text:~");
  expect(state.terminals[5].workspaceId).toBe("");
  await app.press("label:Hide terminal");
  await app.press("label:Open terminal");
  await app.waitFor("/tmp/ws/repos/api");
  expect(state.terminals.length).toBe(6);
});

test("Large Markdown user prompt with wide table does not overlap reply, short prompts stay compact, and progress updates toggle", async () => {
  const state = createFixtureState();
  const conv = state.conversations["conv-session-1"];
  const userMessage = conv.items[0];
  const assistantMessage = conv.items[1];
  userMessage.content = [
    "### 2. P2 — Repository terminal Hide shortcut targets the wrong terminal",
    "The repository terminal displays `⌘/` Hide, but that chord dispatches `session.terminal`.",
    "**Recommendation:** Route the shortcut to the active terminal panel or bind it locally to the repository terminal's `onClose`.",
    "",
    "```ts",
    "export function canRunGlobalShortcut(actionId: string): boolean { return Boolean(actionId); }",
    "```",
    "",
    "### Verification",
    [
      "| Check | Result |",
      "| --- | --- |",
      `| app.ts | ${"Check the stored branch before pushing. ".repeat(9)} |`,
      "| `mise exec -- nsh check App.tsx` | Passed |",
    ].join("\n"),
  ].join("\n\n");
  assistantMessage.metadataJson = JSON.stringify({ progress: "Checking the code.\n\nRunning the tests." });
  assistantMessage.content = [
    "Addressed all findings from the expert review and verified with typechecking and the full desktop test suite.",
    "### Summary of Fixes",
    "1. **P1 — Centralized global shortcut eligibility & blocking dialog isolation**",
  ].join("\n\n");
  conv.items.push({
    itemId: "item-3",
    conversationId: "conv-session-1",
    itemSeq: 3,
    role: "user",
    kind: "message",
    content: "Looks good!",
    anchorsJson: "[]",
    attemptId: "att-1",
    metadataJson: "{}",
    createdAtMs: userMessage.createdAtMs + 8000,
  });
  conv.attempts[0].status = "completed";
  conv.workRequests[0].status = "completed";
  conv.pendingRequests = [];

  const app = await open("./App.tsx", {
    width: 1700, height: 1000, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });
  const bubbleSelector = `id:user-bubble-${userMessage.itemId}`;
  const shortBubbleSelector = "id:user-bubble-item-3";
  await app.waitFor(bubbleSelector);
  await app.waitFor(shortBubbleSelector);
  await app.waitFor("Summary of Fixes");

  const composer = app.layout("id:conversation-composer")!;
  const bubble = app.layout(bubbleSelector)!;
  const shortBubble = app.layout(shortBubbleSelector)!;
  const reply = app.layout("label:Show progress updates")!;

  expect(bubble.width).toBeGreaterThan(Math.floor(composer.width * 0.80));
  expect(bubble.width).toBeLessThanOrEqual(Math.ceil(composer.width * 0.85));
  expect(bubble.height).toBeGreaterThan(130);
  expect(bubble.y + bubble.height).toBeLessThanOrEqual(reply.y);
  expect(shortBubble.width).toBeLessThan(Math.floor(composer.width * 0.35));

  // Completed replies keep progress updates collapsed until opened.
  expect(app.shows("Checking the code.")).toBe(false);
  expect(app.spanStyle("Progress updates").fontWeight).toBe(400);
  await app.press("label:Show progress updates");
  await app.waitFor("Checking the code.");
  await app.waitFor("Running the tests.");
  expect(app.spanStyle("Progress updates").fontWeight).toBe(500);
  await app.press("label:Hide progress updates");
  expect(app.shows("Running the tests.")).toBe(false);
  expect(app.shows("Summary of Fixes")).toBe(true);
});

test("Message composer grows with wrapped text and newlines and shrinks when cleared", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 820,
    platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(createFixtureState()) },
  });
  const message = "label:Message";
  await app.waitFor(message);
  // A rich editor exposes its caret as the accessible input. Measure its enclosing composer.
  const height = () => app.layout("id:conversation-composer")!.height;
  const initial = height();
  await app.type(message, "A longer message that wraps naturally. ".repeat(6));
  expect(height()).toBeGreaterThan(initial);
  await app.clear(message);
  expect(height()).toBe(initial);
  await app.type(message, "First line");
  await app.keyboard.press("shift+enter");
  await app.type(message, "Second line");
  await app.keyboard.press("shift+enter");
  await app.type(message, "Third line");
  expect(height()).toBeGreaterThan(initial);
  await app.paste(message, { text: "\nAnother line".repeat(20) });
  expect(height()).toBe(initial - 32 + 200);
  await app.clear(message);
  expect(height()).toBe(initial);
});

test("Backspace edits the composer and palette while using Neovim navigation", async () => {
  const state = createFixtureState();
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos",
    modules: {
      "nsh": { "Storage.getItem": async (key: string) => key === "devcroft.nav.preset" ? "neovim" : null },
      "devcroft/native": buildNativeMocks(state),
    },
  });

  await app.waitFor("label:Message");
  await app.waitFor("label:Navigation mode: NORMAL");
  await app.type("label:Message", "Draftx");
  await app.waitFor("label:Navigation mode: INSERT");
  await app.keyboard.press("backspace");
  expect(app.value("label:Message")).toBe("Draft");
  await app.keyboard.press("mod+/");
  await app.waitFor("label:Workspace Terminal");
  await app.keyboard.press("mod+/");
  await app.waitUntil(() => !app.shows("label:Workspace Terminal"));
  await app.keyboard.press("mod+k");
  await app.type("label:Search Command Palette", "Terminalx");
  await app.keyboard.press("backspace");
  expect(app.value("label:Search Command Palette")).toBe("Terminal");
});

test("repository search and new session drafting use the selected file without sending a message", async () => {
  const state = createFixtureState();
  state.files["workspace_root::repo-api:README.md"] = { content: "# API", sha: "sha-readme" };
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });
  await app.waitFor("Add rate limiting");
  await app.press("label:Editor");
  await app.waitFor("label:Repo folder src");
  await app.waitFor("label:Filter files");
  await app.type("label:Filter files", "missing-file");
  expect(app.shows("label:Repo folder src")).toBe(false);
  await app.press("label:Clear search");
  await app.press("label:Repo folder src");
  await app.press("label:Open repo file limiter.rs");
  await app.waitFor("label:Repository code editor: limiter.rs");
  await app.press("label:Open repo file README.md");
  await app.waitFor("label:Repo tab README.md");
  await app.press("label:Repo tab limiter.rs");
  expect(app.accessibility("label:Repo tab limiter.rs")?.selected).toBe(true);
  await app.press("label:Close repo tab README.md");
  expect(app.shows("label:Repo tab README.md")).toBe(false);
  await app.waitFor("Read-only mirror");
  await app.press("label:Open repository in external editor");
  expect(state.calls.find(({ name }) => name === "HostBridge.openExternalEditor")?.args).toEqual(["VS Code", "ws-1", "repos/api"]);
  await app.press("label:Ask about file");
  await app.waitFor("label:Message");
  expect(app.value("label:Message")).toBe("Repository: api\nFile: src/limiter.rs\n\n");
  expect(state.calls.filter(({ name }) => name === "WorkspaceHost.createSession")).toEqual([]);
});

test("opens the terminal as a dialog like diff view from the repository editor and reuses its shell", async () => {
  const state = createFixtureState();
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });

  await app.waitFor("Add rate limiting");
  await app.press("label:Editor");
  await app.waitFor("label:Repository editor");
  await app.waitFor("label:Repo folder src");
  await app.press("label:Repo folder src");
  await app.press("label:Open repo file limiter.rs");
  const editor = "label:Repository code editor: limiter.rs";
  const toggle = "label:Open repository terminal";
  const panel = "label:Workspace Terminal";
  const apiPath = String.raw`${panel} >> text:/repos\/api$/`;
  const webPath = String.raw`${panel} >> text:/repos\/web$/`;
  await app.waitFor(editor);
  await app.press(toggle);
  await app.waitFor(apiPath);
  const dialogLayout = app.layout(panel)!;
  expect(dialogLayout.y).toBe(44);
  expect(dialogLayout.width).toBe(1440 - 2 * 24);
  expect(dialogLayout.y + dialogLayout.height).toBe(app.layout("id:navigation-status-bar")!.y);
  expect(app.shows("label:Workspace Terminal")).toBe(true);
  expect(app.shows("label:Resize terminal")).toBe(false);

  await app.press("label:Hide terminal");
  await app.waitUntil(() => !app.shows(panel));
  await app.press(toggle);
  await app.waitFor(apiPath);
  await app.press("label:Hide terminal");
  await app.waitUntil(() => !app.shows(panel));

  await app.press("label:Select repository");
  await app.press("label:web");
  await app.press(toggle);
  await app.waitFor(webPath);
  expect(app.shows(apiPath)).toBe(false);
  await app.press("label:Hide terminal");
  await app.waitUntil(() => !app.shows(panel));

  await app.press("label:Select repository");
  await app.press("label:api");
  await app.press(toggle);
  await app.waitFor(apiPath);
  await app.press("label:Hide terminal");
  await app.waitUntil(() => !app.shows(panel));

  await app.press("label:Open terminal");
  await app.waitFor("label:Workspace terminal tab api-1");
  await app.waitFor("label:Clear terminal screen");
  expect(app.shows("ls -1")).toBe(false);
  expect(app.shows("Session persists when hidden")).toBe(false);
  expect(state.calls.filter((call) => call.name === "TerminalHost.open").map(({ args }) => args.slice(0, 4))).toEqual([
    ["workspace_root", "ws-1", "", "api"],
    ["workspace_root", "ws-1", "", "web"],
  ]);
});

test("walks a new user through 2-step onboarding: storage + profile/providers -> 1-repo workspace", async () => {
  const state = createFixtureState();
  state.profiles = [];
  state.workspaces = [];

  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos", clock: { time: Date.now() },
    modules: {
      "nsh/desktop": buildDesktopMocks(state),
      "devcroft/native": buildNativeMocks(state),
    },
  });

  await app.waitFor("Welcome to Devcroft");
  await app.waitFor("label:Onboarding storage folder");
  // Empty workspace sidebar stays tucked away during onboarding.
  expect(app.shows("label:New conversation")).toBe(false);

  // Pick a custom storage folder inline during profile setup.
  await app.press("label:Browse onboarding storage folder");
  await app.waitFor("label:Restart for new storage folder");
  expect(
    state.calls.some((c) => c.name === "HostBridge.setDataDirectory" && c.args[0] === "/Users/dev/CustomDevcroft"),
  ).toBe(true);

  // Save profile with detected providers and advance to Step 2.
  await app.press("label:Save profile and continue");
  await app.waitFor("label:Onboarding workspace name");
  expect(state.calls.some((c) => c.name === "HostBridge.upsertProfile" && c.args[2] === "Personal")).toBe(true);

  // Browse a single local repository and create the first workspace.
  await app.press("label:Browse local repository");
  await app.waitFor("solo-app");
  await app.press("label:Create first workspace");
  await app.waitFor("No sessions yet.");
  expect(
    state.calls.some(
      (c) =>
        c.name === "WorkspaceHost.create" &&
        c.args[2] === "solo-app" &&
        Array.isArray(c.args[3]) &&
        c.args[3].length === 1 &&
        c.args[3][0] === "/Users/dev/repos/solo-app",
    ),
  ).toBe(true);
});

test("shows per-repository clone progress (Cloned, Failed) in the repository list", async () => {
  const state = createFixtureState();
  state.workspaces = [];

  const mocks = buildNativeMocks(state);
  mocks["WorkspaceHost.create"] = async () => {
    throw new Error("clone failed for repo-two");
  };

  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos",
    clock: {},
    host: {},
    modules: { "devcroft/native": mocks },
  });

  await app.waitFor("label:Onboarding workspace name");
  await app.type("label:Onboarding repository URL", "git@github.com:org/repo-one.git");
  await app.press("label:Add onboarding repository");
  await app.type("label:Onboarding repository URL", "git@github.com:org/repo-two.git");
  await app.press("label:Add onboarding repository");

  await app.press("label:Create first workspace");
  await app.waitFor("label:Cloning: repo-one");
  await app.waitFor("label:Queued: repo-two");
  await app.waitFor("clone failed for repo-two");

  // Deliver live per-repo progress events and verify each repository row updates its icon.
  await app.host.send("devcroft:event", {
    seq: 0,
    scope: "host:workspace_clone",
    kind: "workspace_repo_clone_progress",
    payloadJson: JSON.stringify({
      clone_url: "git@github.com:org/repo-one.git",
      repo_name: "repo-one",
      index: 0,
      total: 2,
      phase: "completed",
    }),
    resnapshotRequired: false,
  });
  await app.host.send("devcroft:event", {
    seq: 0,
    scope: "host:workspace_clone",
    kind: "workspace_repo_clone_progress",
    payloadJson: JSON.stringify({
      clone_url: "git@github.com:org/repo-two.git",
      repo_name: "repo-two",
      index: 1,
      total: 2,
      phase: "cloning",
    }),
    resnapshotRequired: false,
  });

  await app.waitFor("label:Cloned: repo-one");
  await app.waitFor("label:Cloning: repo-two");
});

test("resubscribes workspace event stream after resnapshotRequired and stream error", async () => {
  const state = createFixtureState();
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos",
    clock: {},
    host: {},
    modules: { "devcroft/native": buildNativeMocks(state) },
  });

  await app.waitFor("Add rate limiting");
  const initialSubs = state.calls.filter((c) => c.name === "ThreadHost.subscribeEvents").length;
  expect(initialSubs).toBeGreaterThanOrEqual(1);

  // Track seq cursor then trigger resnapshotRequired -> must resubscribe from seq 0.
  await app.host.send("devcroft:event", {
    seq: 42,
    scope: "workspace:ws-1",
    kind: "task_updated",
    payloadJson: "{}",
    resnapshotRequired: false,
  });
  await app.host.send("devcroft:event", {
    seq: 0,
    scope: "workspace:ws-1",
    kind: "resnapshot",
    payloadJson: JSON.stringify({ reason: "lagged" }),
    resnapshotRequired: true,
  });
  await app.waitUntil(
    () => state.calls.filter((c) => c.name === "ThreadHost.subscribeEvents").length > initialSubs,
  );
  const afterResnap = state.calls.filter((c) => c.name === "ThreadHost.subscribeEvents");
  expect(afterResnap[afterResnap.length - 1].args[2]).toBe(0);

  // Track seq 55 then simulate stream error / EOF -> reconnects with afterSeq 55.
  await app.host.send("devcroft:event", {
    seq: 55,
    scope: "workspace:ws-1",
    kind: "task_updated",
    payloadJson: "{}",
    resnapshotRequired: false,
  });
  await app.host.send("devcroft:stream_error", { message: "stream_closed" });
  await app.clock!.fastForward(600);
  await app.waitUntil(
    () => state.calls.filter((c) => c.name === "ThreadHost.subscribeEvents").length > afterResnap.length,
    { timeout: 2500 },
  );
  const afterReconnect = state.calls.filter((c) => c.name === "ThreadHost.subscribeEvents");
  expect(afterReconnect[afterReconnect.length - 1].args[2]).toBe(55);
});

test("archive and delete session dialogs preview warnings, honor cancel, and confirm archive or opt-in artifact delete", async () => {
  const state = createFixtureState();
  const mocks = buildNativeMocks(state);
  const inspect = mocks["WorkspaceHost.inspectSessionCleanup"];
  mocks["WorkspaceHost.inspectSessionCleanup"] = async (...args: Parameters<typeof inspect>) => {
    const result = await inspect(...args);
    return {
      ...result,
      warnings: [{
        repoName: "api", workspaceRepoId: "repo-api",
        uncommittedFileCount: 1, localOnlyCommitCount: 2,
      }],
      artifacts: [{ artifactId: "art-notes", title: "Generated design notes" }],
    };
  };
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": mocks },
  });

  await app.waitFor("Add rate limiting");
  // Inspect archive & cancel leaves session active.
  await app.hover("label:Add rate limiting");
  await app.press("label:Archive Add rate limiting");
  await app.waitFor("Local work will be discarded:");
  await app.press("label:Cancel cleanup");
  await app.waitFor("label:Add rate limiting");
  expect(state.calls.filter((c) => c.name === "WorkspaceHost.inspectSessionCleanup").length).toBe(1);

  // Inspect delete & cancel leaves session active.
  await app.hover("label:Add rate limiting");
  await app.press("label:Delete Add rate limiting");
  await app.waitFor("Unpushed work detected in session checkouts");
  await app.waitFor("1 uncommitted file · 2 local commits");
  await app.waitFor("Generated design notes");
  await app.press("label:Cancel cleanup");
  expect(state.calls.filter((c) => c.name === "WorkspaceHost.inspectSessionCleanup").length).toBe(2);
  expect(state.calls.filter((c) => c.name === "WorkspaceHost.deleteSession")).toEqual([]);

  // Delete session-1 with opt-in artifact cleanup.
  await app.hover("label:Add rate limiting");
  await app.press("label:Delete Add rate limiting");
  await app.waitFor("Generated design notes");
  await app.press("label:Delete generated artifacts");
  await app.press("label:Delete Permanently");
  await app.waitFor("Where should rate limiting live?");
  expect(state.calls.filter((c) => c.name === "WorkspaceHost.deleteSession").at(-1)?.args).toEqual(["session-1", true]);
  expect(app.shows("label:Add rate limiting")).toBe(false);

  // Confirm archiving remaining session previews warnings and calls archiveSession.
  await app.hover("label:Architecture exploration");
  await app.press("label:Archive Architecture exploration");
  await app.waitFor("Local work will be discarded:");
  await app.press("label:Confirm Archive Session");
  expect(state.calls.some((c) => c.name === "WorkspaceHost.archiveSession" && c.args[0] === "session-explore")).toBe(true);
});

test("keepDraft rebases session drafts and mirrors stay read-only", async () => {
  const state = createFixtureState();
  state.sessions["session-1"].repos[0].writeLockAttemptId = "";
  state.files["session_repo:session-1:repo-api:src/limiter.rs"] = {
    content: "A",
    sha: "sha-A",
    readOnly: false,
    lockedByAttemptId: "",
  };
  state.files["workspace_root::repo-api:README.md"] = {
    content: "A",
    sha: "sha-ws-A",
  };

  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos",
    clock: {},
    host: {},
    modules: { "devcroft/native": buildNativeMocks(state) },
  });

  // 1. Session checkout: saved "A" -> type "C" ("CA") -> disk becomes "CA" (sha-CA) -> Keep draft rebases savedContent to "CA" -> no longer Modified!
  await app.waitFor("Add rate limiting");
  await app.keyboard.press("mod+shift+e");
  await app.waitFor("label:Folder src");
  await app.press("label:Folder src");
  await app.waitFor("label:Open file limiter.rs");
  await app.press("label:Open file limiter.rs");
  await app.waitFor("Writable");

  await app.type("label:Repository code editor: limiter.rs", "C");
  await app.waitFor("Modified");

  state.files["session_repo:session-1:repo-api:src/limiter.rs"] = {
    content: "CA",
    sha: "sha-CA",
    readOnly: false,
    lockedByAttemptId: "",
  };
  await app.host.send("devcroft:event", {
    seq: 20,
    scope: "workspace:ws-1",
    kind: "file_saved",
    payloadJson: "{}",
    resnapshotRequired: false,
  });
  await app.waitFor("label:Repository dirty draft conflict banner");
  await app.press("label:Keep repository draft");
  // Because savedContent was rebased onto diskContent ("CA"), matching draft clears Modified state.
  await app.waitFor("Writable");
  expect(app.shows("Modified")).toBe(false);

  // Also verify saving a kept draft when disk diverges ("B") uses the rebased disk SHA ("sha-B").
  await app.type("label:Repository code editor: limiter.rs", "X");
  await app.waitFor("Modified");
  state.files["session_repo:session-1:repo-api:src/limiter.rs"] = {
    content: "B",
    sha: "sha-B",
    readOnly: false,
    lockedByAttemptId: "",
  };
  await app.host.send("devcroft:event", {
    seq: 21,
    scope: "workspace:ws-1",
    kind: "file_saved",
    payloadJson: "{}",
    resnapshotRequired: false,
  });
  await app.waitFor("label:Repository dirty draft conflict banner");
  await app.press("label:Keep repository draft");
  await app.waitFor("Modified");
  await app.press("label:Save repository file");
  await app.waitFor("Writable");
  expect(
    state.calls.some((c) => c.name === "ContentHost.saveFile" && c.args[0] === "session_repo" && c.args[4] === "sha-B"),
  ).toBe(true);

  // Switch the same repository to its canonical checkout.
  await app.press("label:Editor checkout");
  await app.press("label:Editor canonical checkout");
  await app.waitFor("label:Open repo file README.md");
  expect(app.shows("label:Open repo file limiter.rs")).toBe(false);
  await app.press("label:Repo folder src");
  await app.waitFor("label:Open repo file limiter.rs");
  await app.press("label:Repo folder src");
  await app.waitUntil(() => !app.shows("label:Open repo file limiter.rs"));
  await app.press("label:Open repo file README.md");
  await app.waitFor("Read-only mirror");
  const mirror = "label:Repository code editor: README.md";
  const before = app.value(mirror);
  let rejected = false;
  try { await app.type(mirror, "C"); } catch (err) { rejected = String(err).includes("not editable"); }
  expect(rejected).toBe(true);
  await app.keyboard.press("mod+s");
  expect(app.value(mirror)).toBe(before);
  expect(state.calls.some((c) => c.name === "ContentHost.saveFile" && c.args[0] === "workspace_root")).toBe(false);
});

test("ignores stale WorkspaceHost.get and ThreadHost.getConversation responses after switching", async () => {
  const state = createFixtureState();
  const ws2: WorkspaceDto = {
    summary: {
      idleCompaction: false, warmCompactionTokens: 80_000,
      workspaceId: "ws-2",
      profileId: "prof-1",
      name: "payments-platform",
      repoCount: 0,
      activeSessionCount: 0,
      openTaskCount: 1,
      attentionCount: 0,
      runningThreadCount: 0,
      createdAtMs: Date.now(),
      updatedAtMs: Date.now(),
      accentColor: "",
    },
    repoIndexMd: "",
    repoIndexUpdatedAtMs: 0,
    repos: [],
    sessions: [],

  };
  state.workspaces.push(ws2);

  let releaseStaleWs1: (() => void) | undefined;
  let ws1Calls = 0;
  const mocks = buildNativeMocks(state);
  const origWsGet = mocks["WorkspaceHost.get"];
  mocks["WorkspaceHost.get"] = async (wsId: string) => {
    if (wsId === "ws-1") {
      ws1Calls += 1;
      if (ws1Calls === 2) {
        await new Promise<void>((resolve) => { releaseStaleWs1 = resolve; });
      }
    }
    return origWsGet(wsId);
  };

  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos",
    clock: {},
    host: {},
    modules: { "devcroft/native": mocks },
  });

  await app.waitFor("Add rate limiting");
  app.clock!.pause();
  // Trigger a refresh of ws-1 (which will stall on releaseStaleWs1).
  void app.host.send("devcroft:event", {
    seq: 30,
    scope: "workspace:ws-1",
    kind: "task_updated",
    payloadJson: "{}",
    resnapshotRequired: false,
  });
  await app.clock!.fastForward(100);
  await app.waitUntil(() => !!releaseStaleWs1);

  // Switch to ws-2 while ws-1 refresh is still in flight.
  await app.press("label:Workspace");
  await app.press("label:payments-platform");
  await app.waitFor("No sessions yet.");

  // Now complete the stale ws-1 response -> active workspace must stay payments-platform!
  releaseStaleWs1?.();
  app.clock!.resume();
  await app.wait(30);
  expect(app.shows("No sessions yet.")).toBe(true);
});

test("encodes question answers as JSON strings matching Codex adapter expectations", async () => {
  const state = createFixtureState();
  state.conversations["conv-session-1"].pendingRequests = [
    {
      runtimeRequestId: "rr-q1",
      attemptId: "att-1",
      conversationId: "conv-session-1",
      nativeRequestId: "native-q1",
      kind: "question",
      title: "Which database should we target?",
      detail: "Pick one option or type a custom engine.",
      options: ["Postgres", "SQLite"],
      status: "pending",
      decision: "",
      answerJson: "",
      createdAtMs: Date.now(),
      resolvedAtMs: 0,
    },
  ];

  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });

  await app.waitFor("Which database should we target?");
  await app.press("label:Answer: Postgres");
  const ansCall = state.calls.find((c) => c.name === "ThreadHost.answerRequest");
  expect(ansCall).toBeDefined();
  expect(ansCall?.args[5]).toBe(JSON.stringify("Postgres"));
});

test("discards stale SessionDiff responses when switching diff modes out of order", async () => {
  const state = createFixtureState();
  let stallNextAgainstBase = false;
  const releaseAgainstBase: Array<() => void> = [];
  const mocks = buildNativeMocks(state);
  const origDiff = mocks["WorkspaceHost.getSessionDiff"];
  mocks["WorkspaceHost.getSessionDiff"] = async (request) => {
    if (request.mode === "against_base" && stallNextAgainstBase) {
      stallNextAgainstBase = false;
      await new Promise<void>((resolve) => { releaseAgainstBase.push(resolve); });
    }
    return origDiff(request);
  };

  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos",
    clock: {},
    host: {},
    modules: { "devcroft/native": mocks },
  });

  await app.waitFor("Add rate limiting");
  await app.keyboard.press("mod+shift+d");
  await app.waitFor("label:Diff file limiter.rs");

  // Trigger a slow Against base refresh via file_saved, then switch to Uncommitted before it resolves.
  app.clock!.pause();
  stallNextAgainstBase = true;
  const evDone = app.host.send("devcroft:event", {
    seq: 40,
    scope: "workspace:ws-1",
    kind: "file_saved",
    payloadJson: "{}",
    resnapshotRequired: false,
  });
  await app.waitUntil(() => releaseAgainstBase.length > 0);

  await app.press("label:Uncommitted");
  await app.waitFor("No uncommitted changes in this session.");

  // Now resolve the earlier slow Against base response -> Uncommitted view must NOT be overwritten!
  for (const release of releaseAgainstBase) release();
  app.clock!.resume();
  await evDone;
  await app.wait(30);
  expect(app.shows("No uncommitted changes in this session.")).toBe(true);
  expect(app.shows("label:Diff file limiter.rs")).toBe(false);
});

test("parses Git unified diffs with mnemonic prefixes and quoted non-ASCII filenames", () => {
  const mnemonicAndUtf8 = [
    "diff --git c/src/notes.txt i/src/notes.txt",
    "index 1111111..2222222 100644",
    "--- c/src/notes.txt",
    "+++ i/src/notes.txt",
    "@@ -1 +1 @@",
    "-old",
    "+new",
    'diff --git "a/docs/caf\\303\\251.txt" "b/docs/caf\\303\\251.txt"',
    "new file mode 100644",
    "--- /dev/null",
    '+++ "b/docs/caf\\303\\251.txt"',
    "@@ -0,0 +1 @@",
    "+bonjour",
  ].join("\n");

  const files = parseUnifiedPatch({
    workspaceRepoId: "repo-1",
    repoName: "api",
    baseOid: "aaa",
    headOid: "bbb",
    unifiedPatch: mnemonicAndUtf8,
    linesAdded: 2,
    linesDeleted: 1,
    dirty: true,
    baseRef: "main",
    branchName: "devcroft/session-1",
  });

  expect(files.map((f) => f.path)).toEqual(["src/notes.txt", "docs/café.txt"]);
  expect(files.map((f) => f.name)).toEqual(["notes.txt", "café.txt"]);
});

test("exposes Workspace Root editor (AGENTS.md) even in a workspace with zero repositories", async () => {
  const state = createFixtureState();
  state.workspaces[0].repos = [];
  state.workspaces[0].summary.repoCount = 0;
  state.files["workspace_root:::AGENTS.md"] = {
    content: "# Workspace rules\n",
    sha: "sha-agents-1",
  };

  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });

  await app.waitFor("Add rate limiting");
  await app.press("label:Editor");
  await app.waitFor("label:Select repository >> text:Workspace Root");
  await app.waitFor("label:Open repo file AGENTS.md");
  await app.press("label:Open repo file AGENTS.md");
  await app.waitFor("# Workspace rules");

  const editor = "label:Repository code editor: AGENTS.md";
  await app.type(editor, "## Keep it simple\n\n");
  await app.waitFor("label:Save repository file");
  expect(app.value(editor)).toBe("## Keep it simple\n\n# Workspace rules\n");
  await app.press("label:Show Markdown preview");
  await app.waitFor("label:Markdown preview");
  await app.waitFor("Keep it simple");
  expect(app.shows(editor)).toBe(false);
  await app.press("label:Show raw Markdown");
  await app.waitFor(editor);
  expect(app.shows("label:Markdown preview")).toBe(false);
  const draft = app.value(editor);
  // Focus the editor without adding an edit to its undo history.
  await app.type(editor, "");
  await app.keyboard.press("mod+z");
  expect(app.value(editor)).not.toBe(draft);
  await app.keyboard.press("mod+shift+z");
  expect(app.value(editor)).toBe(draft);
  await app.press("label:Save repository file");
  expect(
    state.calls.some(
      (c) =>
        c.name === "ContentHost.saveFile"
        && c.args[0] === "workspace_root"
        && c.args[2] === ""
        && c.args[3] === "AGENTS.md",
    ),
  ).toBe(true);
  expect(state.files["workspace_root:::AGENTS.md"].content).toBe("## Keep it simple\n\n# Workspace rules\n");
});

test("keeps Markdown preview scoped to the active task editor tab", async () => {
  const state = createFixtureState();
  state.sessions["session-1"].repos[0].writeLockAttemptId = "";
  const body = Array.from({ length: 24 }, (_, index) => `Paragraph ${index + 1} of the guide.`).join("\n\n");
  state.files["session_repo:session-1:repo-api:GUIDE.MD"] = {
    content: `# Getting started\n\n${body}\n\n\`\`\`md\n# Example only\n\`\`\`\n\nSettings\n--------\n\n### Advanced *setup*\n\n${body}`,
    sha: "sha-guide",
  };
  state.files["session_repo:session-1:repo-api:NOTES.markdown"] = { content: "Project notes without headings.\n", sha: "sha-notes" };
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos",
    clock: {},
    modules: { "devcroft/native": buildNativeMocks(state) },
  });

  await app.waitFor("Add rate limiting");
  await app.keyboard.press("mod+shift+e");
  await app.waitFor("label:Open file GUIDE.MD");
  expect(app.shows("label:Show Markdown preview")).toBe(false);
  await app.press("label:Open file GUIDE.MD");
  await app.waitFor("label:Repository code editor: GUIDE.MD");
  expect(app.layout("text:Writable")!.x).toBeLessThan(app.layout("label:Show Markdown preview")!.x);
  await app.press("label:Show Markdown preview");
  await app.waitFor("label:Markdown preview");
  await app.waitFor("Getting started");
  await app.waitFor("label:Jump to Settings");
  const advanced = "label:Jump to Advanced setup";
  await app.waitFor(advanced);
  expect(app.shows("label:Jump to Example only")).toBe(false);
  const preview = "label:Markdown preview";
  const section = `${preview} >> text:Advanced setup`;
  expect(app.layout("label:Markdown outline")!.x).toBeGreaterThan(app.layout(preview)!.x);
  expect(app.layout(section)!.clipped).toBe(true);
  await app.press(advanced);
  await app.waitUntil(() => app.layout(section)?.clipped === false);
  expect(app.accessibility(advanced)?.selected).toBe(true);
  await app.scroll(preview, -2000);
  await app.waitUntil(() => app.accessibility("label:Jump to Getting started")?.selected === true);

  await app.press("label:Open file NOTES.markdown");
  await app.waitFor("label:Repository code editor: NOTES.markdown");
  await app.press("label:Show Markdown preview");
  await app.waitFor("Project notes without headings.");
  expect(app.shows("label:Markdown outline")).toBe(false);
  await app.press("label:Folder src");
  await app.waitFor("label:Open file limiter.rs");
  await app.press("label:Open file limiter.rs");
  await app.waitFor("label:Repository code editor: limiter.rs");
  expect(app.shows("label:Show Markdown preview")).toBe(false);
  expect(app.shows("label:Show raw Markdown")).toBe(false);

  await app.press("label:Tab GUIDE.MD");
  await app.waitFor("label:Markdown preview");
  await app.waitFor("Getting started");
  await app.press(advanced);
  state.files["session_repo:session-1:repo-api:GUIDE.MD"] = {
    content: `# Updated guide\n\n${body}`,
    sha: "sha-updated-guide",
  };
  await app.press("label:Refresh repository files");
  await app.waitFor("label:Jump to Updated guide");
  expect(app.shows(advanced)).toBe(false);
  expect(app.accessibility("label:Jump to Updated guide")?.selected).toBe(true);
});

test("pins repeated Markdown selections by UTF-8 source range and refuses stale quotes", () => {
  const source = "# 🧪 Canary\n\nCafé **first** and Café **second**.";
  const view = "🧪 Canary\nCafé first and Café second.";
  const diagram = "Before\n```mermaid\nflowchart LR\n A --> B\n```\nAfter";
  expect(markdownPreviewRange(diagram, "Before\nAfter", "Before\nAfter", 0)).toBe(null);
  expect(markdownPreviewRange(diagram, "Before\nAfter", "After", 7)?.quote).toBe("After");
  const start = view.lastIndexOf("Café");
  const selection = markdownPreviewRange(source, view, "Café", start);
  expect(selection).toEqual({ kind: "markdown", start: 35, end: 40, quote: "Café" });
  expect(revealMarkdownRange(source, selection!)).toEqual({
    anchor: { line: 2, column: 19 }, head: { line: 2, column: 23 },
  });
  expect(revealMarkdownRange(source.replace("Café **second**", "Other **second**"), selection!)).toBe(null);
  expect(markdownEditorRange(source, {
    anchor: { line: 2, column: 23 }, head: { line: 2, column: 19 },
  })).toEqual(selection);
  const anchor = { kind: "artifact", artifact_id: `art-${"a".repeat(32)}`, rev: 1, selection };
  expect(parseArtifactAnchors(JSON.stringify([anchor]))).toEqual([anchor]);
  expect(parseArtifactAnchors(JSON.stringify([{ ...anchor, rev: 0 }]))).toEqual([]);
});

test("session inspector keeps artifact icons, titles and revisions on one line", async () => {
  const formats = [
    { mimeType: "text/markdown", kind: "markdown", detail: "Markdown", title: "Unified context handoff for rollover and provider switching" },
    { mimeType: "text/html", kind: "html", detail: "Interactive HTML", title: "Prototype" },
    { mimeType: "image/svg+xml", kind: "image", detail: "Image", title: "Flow diagram" },
  ];
  const artifacts: ArtifactSummaryDto[] = formats.map(({ mimeType, kind, title }) => ({
    artifactId: `art-${kind}`, title, mimeType, latestRev: 12, updatedAtMs: Date.now(),
    archived: false, createdByConversationId: "conv-session-1",
  }));
  for (const scale of ["default", "xlarge"]) {
    const state = createFixtureState();
    state.sessions["session-1"].repos = [];
    const settings = new Map([["devcroft.ui.fontScale", scale], ["devcroft.ui.sessionInspectorWidth", "255"]]);
    const app = await open("./App.tsx", {
      width: 1600, height: 900, platform: "macos", clock: { time: Date.now() },
      modules: {
        "nsh": { "Storage.getItem": async (key: string) => settings.get(key) ?? null },
        "devcroft/native": { ...buildNativeMocks(state), "ContentHost.listArtifacts": async () => artifacts },
      },
    });
    await app.waitFor("label:Flow diagram");
    const thread = app.layout("label:Inspector thread: Main Thread")!;
    for (const { title, kind, detail } of formats) {
      const row = `label:${title}`;
      expect(app.shows(`${row} >> id:file-icon-${kind}`)).toBe(true);
      expect(app.shows(`${row} >> text:${detail}`)).toBe(false);
      expect(app.layout(row)!.height).toBeLessThanOrEqual(thread.height + 1);
      expect(app.layout(`${row} >> text:v12`)!.clipped).toBe(false);
    }
  }
});

test("opens exact artifact revisions from the Inspector, gallery, and Quick Switcher", async () => {
  const state = createFixtureState();
  const artifact: ArtifactSummaryDto = {
    artifactId: "art-rollout",
    title: "Rollout notes",
    mimeType: "text/markdown",
    latestRev: 1,
    updatedAtMs: Date.now(),
    archived: false,
    createdByConversationId: "conv-session-1",
  };
  const summary = "Initial plan with rollout milestones and verification steps. ".repeat(4).trim();
  const revisions: ArtifactRevisionDto[] = [
    { rev: 1, summary, createdAtMs: Date.now(), authorKind: "user" },
  ];
  const mocks = {
    ...buildNativeMocks(state),
    "ContentHost.listArtifacts": async ({ workspaceId }: import("devcroft/native").ContentListArtifactsInput) =>
      workspaceId === "ws-1" ? [{ ...artifact }] : [],
    "ContentHost.listArtifactRevisions": async () => [...revisions],
    "ContentHost.getArtifact": async ({ workspaceId, artifactId, rev }: import("devcroft/native").ContentGetArtifactInput): Promise<ArtifactBodyDto> => {
      state.calls.push({ name: "ContentHost.getArtifact", args: [workspaceId, artifactId, rev] });
      return { artifact: { ...artifact }, rev, assets: [], title: "", sizeBytes: 0, content: rev === 1 ? "# Original rollout\n\n## Goals\n\n### Milestones\n\n## Release\n\n### Checklist" : "# Revised rollout" };
    },
  };
  const app = await open("./App.tsx", {
    width: 1600,
    height: 900,
    platform: "macos", clock: { time: Date.now() + 2000 },
    host: {},
    modules: { "devcroft/native": mocks },
  });

  await app.waitFor("Waiting for your approval or answer…");
  await app.press("label:Rollout notes");
  await app.waitFor("Original rollout");
  await app.waitFor("label:Jump to Goals");
  expect(app.shows("label:Jump to Original rollout")).toBe(false);
  const history = app.layout("label:Revision history")!;
  expect(app.shows("label:Back to session")).toBe(false);
  expect(app.shows(summary)).toBe(false);
  expect(app.shows("v1")).toBe(false);
  const mode = app.layout("label:Artifact display mode")!;
  expect(history.x + history.width).toBeLessThanOrEqual(mode.x);
  expect(app.shows("label:Jump to Checklist")).toBe(false);
  await app.press("label:Jump to Release");
  await app.waitFor("label:Jump to Checklist");
  expect(app.shows("label:Jump to Milestones")).toBe(false);
  await app.press("label:Hide outline");
  expect(app.shows("label:Markdown outline")).toBe(false);
  await app.press("label:Show outline");
  await app.press("label:Jump to Goals");
  await app.press("label:Jump to Milestones");
  await app.press("label:Artifact actions");
  await app.waitFor("Reference in chat");
  await app.waitFor("label:Back to session");
  await app.press("Artifact details");
  await app.waitFor(summary);
  await app.waitFor("label:Link artifact to task");
  await app.keyboard.press("escape");
  await app.press("Source");
  await app.waitFor("label:Artifact source");
  await app.press("Preview");
  await app.waitFor("Original rollout");

  artifact.latestRev = 2;
  artifact.updatedAtMs = Date.now() - 35 * 60_000;
  revisions.unshift({ rev: 2, summary: "Revise rollout", createdAtMs: Date.now(), authorKind: "agent" });
  await app.host.send("devcroft:event", { seq: 10, scope: "workspace:ws-1", kind: "artifact_published", payloadJson: "{}", resnapshotRequired: false });
  await app.waitFor("35m");
  expect(app.shows("Original rollout")).toBe(true);

  await app.keyboard.press("mod+k");
  await app.type("label:Search Command Palette", "Rollout notes");
  await app.keyboard.press("enter");
  await app.waitFor("Revised rollout");

  artifact.archived = true;
  await app.host.send("devcroft:event", { seq: 11, scope: "workspace:ws-1", kind: "artifact_archived", payloadJson: "{}", resnapshotRequired: false });
  await app.waitFor("No artifacts in this workspace");
  await app.waitFor("Archived");
  expect(app.shows("Revise rollout")).toBe(false);
  await app.press("label:Revision history");
  const previous = app.menu()?.find((item) => item.label.startsWith("Revision 1"));
  expect(!!previous).toBe(true);
  await app.chooseMenuItem(previous!.label);
  await app.waitFor("Original rollout");
  await app.waitFor("Archived");
  await app.press("label:Artifact actions");
  await app.press("Artifact details");
  await app.waitFor(summary);
  expect(state.calls.filter((call) => call.name === "ContentHost.getArtifact").map((call) => call.args))
    .toEqual([["ws-1", "art-rollout", 1], ["ws-1", "art-rollout", 2], ["ws-1", "art-rollout", 1]]);
});

test("keeps an artifact selection scoped to its revision and retries the first chat prompt", async () => {
  const state = createFixtureState();
  const first: ArtifactSummaryDto = {
    artifactId: `art-${"a".repeat(32)}`, title: "First artifact", mimeType: "text/markdown", latestRev: 1, updatedAtMs: Date.now(), archived: false, createdByConversationId: "",
  };
  const second: ArtifactSummaryDto = {
    ...first, artifactId: `art-${"b".repeat(32)}`, title: "Second artifact",
  };
  const firstBody = "First passage about release timing";
  const secondBody = "Second passage about canary results";
  const mocks = {
    ...buildNativeMocks(state),
    "ContentHost.listArtifacts": async () => [first, second],
    "ContentHost.listArtifactRevisions": async () => [{ rev: 1, summary: "", createdAtMs: 1, authorKind: "user" }],
    "ContentHost.getArtifact": async ({ workspaceId: _ws, artifactId: id, rev }: import("devcroft/native").ContentGetArtifactInput): Promise<ArtifactBodyDto> =>
      id === first.artifactId
        ? { artifact: first, rev, content: firstBody, assets: [], title: "", sizeBytes: 0 }
        : { artifact: second, rev, content: secondBody, assets: [], title: "", sizeBytes: 0 },
  };

  const createSession = mocks["WorkspaceHost.createSession"];
  let fail = true;
  mocks["WorkspaceHost.createSession"] = async (request) => {
    if (fail) {
      fail = false;
      state.calls.push({ name: "WorkspaceHost.createSession", args: [request.commandId, request.workspaceId, request.taskIds, request.providerInstanceId, request.initialPrompt, request.model, request.effort, request.optionsJson, request.anchorsJson, request.continuation] });
      throw new Error("Retry this artifact prompt");
    }
    return createSession(request);
  };
  const app = await open("./App.tsx", {
    width: 1600, height: 900, platform: "macos", clock: { time: Date.now() }, modules: { "devcroft/native": mocks },
  });
  const selectSource = async (text: string) => {
    await app.press("Source");
    await app.drag(text, { x: 10 });
    await app.keyboard.press("mod+a");
  };

  await app.waitFor("Waiting for your approval or answer…");
  await app.press("label:First artifact");
  await app.waitFor(firstBody);
  await app.waitFor("label:Artifact session thread");
  await selectSource(firstBody);
  await app.waitFor("Attach selection");
  await app.press("label:Second artifact");
  await app.waitFor(secondBody);
  expect(app.shows("Attach selection")).toBe(false);

  await app.press("label:Sessions");
  await app.press("label:Architecture exploration");
  await app.press("label:Workspace Artifacts");
  await app.press("label:Second artifact");
  await app.waitFor(secondBody);
  expect(app.shows("label:Artifact session thread")).toBe(false);
  expect(app.shows("label:Back to session")).toBe(false);
  await selectSource(secondBody);
  await app.waitFor("Attach selection");
  await app.press("Attach selection");
  expect(app.shows("label:Show original conversation")).toBe(false);
  await app.press("label:Discuss in new session");
  await app.type("label:Artifact question", "Explain the results");
  await app.press("label:Send artifact question");

  await app.waitFor("Error: Retry this artifact prompt");
  expect(app.value("label:Artifact question")).toBe("Explain the results");
  await app.press("label:Send artifact question");
  await app.waitFor("label:Open artifact selection, revision 1");
  expect(app.shows("label:Remove artifact selection")).toBe(false);

  const attempts = state.calls.filter((call) => call.name === "WorkspaceHost.createSession");
  expect(attempts.length).toBe(2);
  expect(attempts[1].args).toEqual(attempts[0].args);
  expect(parseArtifactAnchors(String(attempts[1].args[8]))).toEqual([{
    kind: "artifact", artifact_id: second.artifactId, rev: 1,
    selection: { kind: "markdown", start: 0, end: secondBody.length, quote: secondBody },
  }]);
  await app.press("label:Open artifact selection, revision 1");
  await app.waitFor("label:Artifact source");
  expect(app.shows(secondBody)).toBe(true);
});

test("keeps the selected task thread and its draft beside an artifact", async () => {
  const state = createFixtureState();
  const main = state.conversations["conv-session-1"];
  const child: ConversationSnapshotDto = {
    ...main,
    summary: {
      ...main.summary,
      conversationId: "conv-artifact-child",
      parentConversationId: main.summary.conversationId,
      kind: "session_child",
      title: "Canary follow-up",
      activeBackgroundTaskCount: 0,
      activeAttemptStatus: "completed",
      pendingRequestCount: 0,
      blocked: false,
    },
    items: [{ ...main.items[0], conversationId: "conv-artifact-child", content: "Inspect the canary logs." }],
    workRequests: [],
    attempts: [],
    pendingChildRequestIds: [],
    pendingRequests: [],
    backgroundTasks: [],
    artifactPublications: [],
    liveTraceJson: "",
    delegations: [],
  };
  state.sessions["session-1"].childConversations = [child.summary];
  state.conversations[child.summary.conversationId] = child;
  const artifact: ArtifactSummaryDto = {
    artifactId: `art-${"a".repeat(32)}`, title: "Canary notes", mimeType: "text/markdown", latestRev: 1, updatedAtMs: Date.now(), archived: false,
    createdByConversationId: child.summary.conversationId,
  };
  const content = "Canary passed in both regions.";
  const app = await open("./App.tsx", {
    width: 1600, height: 900, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": {
      ...buildNativeMocks(state),
      "ContentHost.listArtifacts": async () => [artifact],
      "ContentHost.listArtifactRevisions": async () => [{ rev: 1, summary: "", createdAtMs: 1, authorKind: "user" }],
      "ContentHost.getArtifact": async (): Promise<ArtifactBodyDto> => ({ artifact, rev: 1, content, assets: [], title: "", sizeBytes: 0 }),
    } },
  });

  await app.waitFor("Implement per-account rate limiting in api.");
  await app.press("label:Inspector thread: Canary follow-up");
  await app.waitFor("Inspect the canary logs.");
  await app.type("label:Message", "Compare both regions");
  await app.press("label:Canary notes");
  await app.waitFor(content);
  await app.waitFor("label:Artifact session thread");
  const preview = app.layout("label:Artifact viewer")!;
  const thread = app.layout("label:Artifact session thread")!;
  expect(thread.x >= preview.x + preview.width - 1).toBe(true);
  expect(thread.y).toBe(0);
  expect(preview.y).toBeGreaterThanOrEqual(app.layout("label:Revision history")!.y + app.layout("label:Revision history")!.height);
  expect(app.shows("Inspect the canary logs.")).toBe(true);
  expect(app.value("label:Message")).toBe("Compare both regions");
  await app.type("label:Message", " before release");

  await app.press("label:Choose session thread");
  await app.press("Main");
  await app.waitFor("Implement per-account rate limiting in api.");
  expect(app.value("label:Message")).toBe("");
  await app.press("label:Choose session thread");
  await app.press("Canary follow-up");
  await app.waitFor("Inspect the canary logs.");
  expect(app.value("label:Message")).toBe("Compare both regions before release");

  await app.press("Source");
  await app.drag(content, { x: 10 });
  await app.keyboard.press("mod+a");
  await app.press("Attach selection");
  await app.waitFor("label:Remove artifact selection");
  expect(app.shows("label:Artifact source")).toBe(true);

  await app.press("label:Artifact actions");
  await app.press("label:Back to session");
  await app.waitFor("label:Pinned child thread header");
  expect(app.shows("Inspect the canary logs.")).toBe(true);
  expect(app.shows("label:Artifact session thread")).toBe(false);
  expect(app.shows("label:Remove artifact selection")).toBe(true);
  expect(app.value("label:Message")).toBe("Compare both regions before release");
});

test("topic groups reveal filtered results and move selected artifacts without changing the viewer", async () => {
  const state = createFixtureState();
  const shared = { mimeType: "text/markdown", latestRev: 1, updatedAtMs: Date.now(), archived: false, createdByConversationId: "" };
  const entries: ArtifactSummaryDto[] = [
    { ...shared, artifactId: "art-a", title: "Picker", topic: "Toolbar" },
    { ...shared, artifactId: "art-b", title: "Dropdown", topic: "Toolbar" },
    { ...shared, artifactId: "art-c", title: "Hero", topic: "Website" },
    { ...shared, artifactId: "art-d", title: "Old report" },
  ];
  const changes: import("devcroft/native").ContentChangeArtifactTopicInput[] = [];
  const app = await open("./App.tsx", {
    width: 1600, height: 900, platform: "macos", host: {},
    modules: { "devcroft/native": {
      ...buildNativeMocks(state),
      "ContentHost.listArtifacts": async () => entries.map(a => ({ ...a })),
      "ContentHost.listArtifactRevisions": async () => [],
      "ContentHost.getArtifact": async () => ({ artifact: entries[0], rev: 1, content: "Selected preview", title: "", assets: [], sizeBytes: 0 }),
      "ContentHost.changeArtifactTopic": async (input: import("devcroft/native").ContentChangeArtifactTopicInput) => {
        changes.push(input);
        for (const a of entries) if (input.artifactIds.includes(a.artifactId)) a.topic = input.topic;
        return input.topic;
      },
    } },
  });
  await app.waitFor("Implement per-account rate limiting in api.");
  await app.press("label:Workspace Artifacts");
  await app.waitFor("Selected preview");
  await app.press("label:Collapse topic Toolbar");
  expect(app.shows("label:Dropdown")).toBe(false);
  await app.press("label:Expand topic Toolbar");
  await app.press("label:Move Picker to topic");
  await app.press("label:Select Dropdown");
  await app.type("label:Topic name", "Controls");
  await app.press("label:Confirm move topic");
  await app.waitFor("label:Collapse topic Controls");
  expect(changes).toEqual([{ workspaceId: "ws-1", sourceTopic: "", artifactIds: ["art-a", "art-b"], topic: "Controls", merge: false }]);
  expect(app.shows("Selected preview")).toBe(true);
  expect(app.shows("label:Hero")).toBe(false);
  await app.press("label:Expand topic Website");
  await app.press("label:Collapse topic Website");
  await app.type("label:Search artifacts", "website");
  await app.waitFor("label:Hero");
  expect(app.shows("label:Dropdown")).toBe(false);
  await app.press("label:Actions for Website");
  await app.chooseMenuItem("Move artifacts…");
  await app.waitFor("label:Select Hero");
  await app.press("Cancel");
  await app.clear("label:Search artifacts");
  await app.waitFor("label:Expand topic Website");
  expect(app.shows("label:Hero")).toBe(false);
  expect(changes.length).toBe(1);
});

test("keyboard collapse reveals the topic heading after navigating a long group", async () => {
  const state = createFixtureState();
  const entries = Array.from({ length: 72 }, (_, i) => ({
    artifactId: `art-${i}`, title: `Design ${i}`, mimeType: "text/markdown", latestRev: 1,
    updatedAtMs: Date.now() - i, archived: false, createdByConversationId: "", topic: i < 36 ? "Design" : `Topic ${i}`,
  }));
  const app = await open("./App.tsx", {
    width: 1440, height: 700, platform: "macos", host: {},
    modules: {
      "nsh": { "Storage.getItem": async (key: string) => key === "devcroft.nav.preset" ? "neovim" : null },
      "devcroft/native": {
        ...buildNativeMocks(state),
        "ContentHost.listArtifacts": async () => entries,
        "ContentHost.listArtifactRevisions": async () => [],
        "ContentHost.getArtifact": async () => ({ artifact: entries[0], rev: 1, content: "Design preview", title: "", assets: [], sizeBytes: 0 }),
      },
    },
  });
  await app.waitFor("Implement per-account rate limiting in api.");
  await app.press("label:Workspace Artifacts");
  await app.waitFor("Design preview");
  await app.keyboard.press("ctrl+h");
  for (const key of ["g", "g", "3", "0", "j"]) await app.keyboard.press(key);
  await app.waitUntil(() => app.layout("label:Design 29")?.clipped === false);
  expect(app.layout("label:Collapse topic Design")?.clipped).toBe(true);
  await app.keyboard.press("h");
  await app.waitUntil(() => app.layout("label:Expand topic Design")?.clipped === false);
  await app.keyboard.press("l");
  await app.waitFor("label:Collapse topic Design");
});

test("follows each artifact's producing chat or task thread across viewer switches", async () => {
  const state = createFixtureState();
  const task = state.sessions["session-1"];
  const main = state.conversations[task.mainConversationId];
  const chat = state.conversations["conv-chat-1"];
  const otherTask = { ...task.summary, sessionId: "session-2", title: "Prepare canary rollout" };
  const otherMain = { ...main.summary, sessionId: otherTask.sessionId, conversationId: "conv-session-2" };
  const child = {
    ...main.summary, sessionId: otherTask.sessionId, conversationId: "conv-canary",
    parentConversationId: otherMain.conversationId, kind: "session_child", title: "Canary checks",
  };
  state.workspaces[0].sessions.push(otherTask);
  state.sessions[otherTask.sessionId] = {
    ...task, summary: otherTask, mainConversationId: otherMain.conversationId, childConversations: [child],
  };
  state.conversations[otherMain.conversationId] = { ...main, summary: otherMain };
  state.conversations[child.conversationId] = {
    ...chat, summary: child,
    items: [{ ...chat.items[0], conversationId: child.conversationId, content: "Check the canary across regions." }],
  };

  const shared = { mimeType: "text/markdown", latestRev: 1, updatedAtMs: Date.now(), archived: false };
  const artifacts: ArtifactSummaryDto[] = [
    { ...shared, artifactId: "art-main", title: "Implementation notes", createdByConversationId: main.summary.conversationId },
    { ...shared, artifactId: "art-child", title: "Canary report", createdByConversationId: child.conversationId },
    { ...shared, artifactId: "art-chat", title: "Exploration notes", createdByConversationId: chat.summary.conversationId },
    ...[1, 2, 3, 4, 10].map(days => ({
      ...shared, artifactId: `art-${days}`, title: `Project · Report ${days}`,
      updatedAtMs: Date.now() - days * 86400000, createdByConversationId: "",
    })),
  ];
  const app = await open("./App.tsx", {
    width: 1600, height: 900, platform: "macos", clock: { time: Date.now() }, host: {},
    modules: { "devcroft/native": {
      ...buildNativeMocks(state),
      "ContentHost.listArtifacts": async () => artifacts,
      "ContentHost.listArtifactRevisions": async () => [],
      "ContentHost.getArtifact": async ({ workspaceId: _ws, artifactId: id, rev }: import("devcroft/native").ContentGetArtifactInput): Promise<ArtifactBodyDto> => {
        const artifact = artifacts.find((item) => item.artifactId === id)!;
        return { artifact, rev, content: `Preview of ${artifact.title}`, assets: [], title: "", sizeBytes: 0 };
      },
    } },
  });
  await app.waitFor("Implement per-account rate limiting in api.");
  await app.press("label:Workspace Artifacts");
  await app.waitFor("Preview of Implementation notes");
  await app.waitFor("label:Collapse topic Uncategorized");
  expect(app.shows("label:Project · Report 10")).toBe(true);
  await app.waitFor("Discussion");
  const chatPanel = app.layout("label:Artifact chat")!;
  const question = app.layout("label:Artifact question")!;
  expect(question.y).toBeGreaterThan(chatPanel.y + chatPanel.height - 160);
  await app.press("label:Toggle artifact inspector");
  expect(app.shows("label:Artifact chat")).toBe(false);
  await app.press("label:Toggle artifact inspector");
  await app.waitFor("label:Artifact chat");
  await app.waitFor("Summarize");
  await app.press("Summarize");
  expect(app.value("label:Artifact question")).toBe("Summarize this artifact.");
  await app.waitFor("label:Show original conversation");
  await app.press("label:Show original conversation");
  await app.waitFor("Implement per-account rate limiting in api.");
  await app.press("label:Discuss in new session");
  expect(app.value("label:Artifact question")).toBe("Summarize this artifact.");
  await app.press("label:Show original conversation");
  await app.type("label:Message", "Main draft");

  await app.press("label:Canary report");
  await app.waitFor("label:Show original conversation");
  await app.press("label:Show original conversation");
  await app.waitFor("Check the canary across regions.");
  expect(app.shows("Prepare canary rollout")).toBe(true);
  await app.press("label:Exploration notes");
  await app.waitFor("label:Show original conversation");
  await app.press("label:Show original conversation");
  await app.waitFor("Where should rate limiting live?");
  await app.type("label:Message", "Chat draft");
  await app.host.send("devcroft:event", { seq: 21, scope: "workspace:ws-1", kind: "artifact_published", payloadJson: "{}", resnapshotRequired: false });
  expect(app.shows("label:Artifact session thread")).toBe(true);
  expect(app.value("label:Message")).toBe("Chat draft");

  await app.press("label:Canary report");
  await app.waitFor("label:Show original conversation");
  await app.press("label:Show original conversation");
  await app.waitFor("Check the canary across regions.");
  await app.press("label:Artifact actions");
  await app.press("label:Back to session");
  await app.waitFor("label:Pinned child thread header");
  expect(app.shows("Check the canary across regions.")).toBe(true);
  expect(app.shows("label:Artifact viewer")).toBe(false);

  await app.press("label:Workspace Artifacts");
  await app.press("label:Implementation notes");
  await app.waitFor("label:Show original conversation");
  await app.press("label:Show original conversation");
  await app.waitFor("Implement per-account rate limiting in api.");
  expect(app.value("label:Message")).toBe("Main draft");
  await app.press("label:Exploration notes");
  await app.waitFor("label:Show original conversation");
  await app.press("label:Show original conversation");
  await app.waitFor("Where should rate limiting live?");
  await app.press("label:Artifact actions");
  await app.press("label:Back to session");
  expect(app.value("label:Message")).toBe("Chat draft");
});

test("provider tabs fit labels, compact icons and reserve overflow slots for the filter and active provider", () => {
  const ids = ["a", "b", "c", "d", "e", "f"];
  const layout = (width: number, labels: number) => providerTabLayout(ids, width, labels, ["c", "missing"], "f", "e");
  expect(layout(300, 300).compact).toBe(false);
  expect(layout(300, 301).compact).toBe(true);
  expect(layout(178, 301).hidden).toEqual([]);
  expect(layout(134, 301).visible).toEqual(["c", "e", "f"]);
  expect(layout(134, 301).hidden).toEqual(["a", "b", "d"]);
  expect(layout(104, 301).visible).toEqual(["e", "f"]);
  expect(layout(74, 301).visible).toEqual(["f"]);
  expect(providerTabLayout(ids, 104, 301, ["c"], "", "f").visible).toEqual(["c", "f"]);
});

test("model picker keeps all seven effort labels inside their buttons across font sizes", async () => {
  for (const scale of ["small", "default", "xlarge"]) {
    const app = await open("./App.tsx", {
      width: 1440, height: 900, platform: "macos", clock: { time: Date.now() }, host: {},
      modules: {
        "devcroft/native": buildNativeMocks(createFixtureState()),
        "nsh": { "Storage.getItem": async (key: string) => key === "devcroft.ui.fontScale" ? scale : null },
      },
    });
    await app.waitFor("Add rate limiting");
    await app.press("label:Model");
    await app.waitFor("label:GPT-6.2-Sol");
    await app.waitFor("label:GPT-6.2-Sol · Codex Work · Persistent");
    const group = app.layout("id:effort-options-pi-codex-1-gpt-6.2-sol")!;
    const first = app.layout("label:GPT-6.2-Sol · Codex Work · Low")!;
    const last = app.layout("label:GPT-6.2-Sol · Codex Work · Persistent")!;
    const label = app.layout("Persistent")!;
    expect(last.x + last.width).toBeLessThanOrEqual(group.x + group.width);
    expect(last.y + last.height).toBeLessThanOrEqual(group.y + group.height);
    expect(label.x - last.x).toBeGreaterThanOrEqual(4);
    expect(last.x + last.width - label.x - label.width).toBeGreaterThanOrEqual(4);
    expect(last.y).toBe(first.y);
  }
});

test("model picker restores five recent models across accounts and moves reused models to the top", async () => {
  const state = createFixtureState();
  const instances = state.profiles[0].providerInstances;
  instances.push({ ...instances[0], providerInstanceId: "pi-alt", displayName: "Codex Personal" });
  instances.push({ ...instances[0], providerInstanceId: "pi-old", displayName: "Codex Other" });
  const key = "devcroft.modelPicker.recentByProfile";
  const sol = { providerInstanceId: "pi-codex-1", model: "gpt-6.2-sol", effort: "High" };
  const personal = { ...sol, providerInstanceId: "pi-alt", effort: "Persistent" };
  const scripted = { providerInstanceId: "pi-scripted-1", model: "scripted-v1", effort: "Fixed" };
  const astra = { ...sol, model: "gpt-6.2-astra" };
  const altAstra = { ...astra, providerInstanceId: "pi-alt" };
  const retired = { ...sol, model: "retired" };
  const older = { ...sol, providerInstanceId: "pi-old", effort: "Low" };
  const storage = new Map([[key, JSON.stringify({
    "prof-work": [retired, scripted, sol, personal, astra, altAstra, older],
  })]]);
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos", clock: { time: Date.now() }, host: {},
    modules: {
      "devcroft/native": buildNativeMocks(state),
      "nsh": {
        "Storage.getItem": async (key: string) => storage.get(key) ?? null,
        "Storage.setItem": async (key: string, value: string) => { storage.set(key, value); },
      },
    },
  });
  await app.waitFor("Add rate limiting");
  await app.press("label:New Session");
  await app.press("label:Model");
  const first = "label:Recent: Scripted v1 · Scripted Local";
  const work = "label:Recent: GPT-6.2-Sol · Codex Work";
  const alternate = "label:Recent: GPT-6.2-Sol · Codex Personal";
  await app.waitFor(first);
  expect(app.layout(first)!.y).toBeLessThan(app.layout(work)!.y);
  expect(app.layout("label:Recent: GPT-6.2-Astra · Codex Personal")!.y)
    .toBeGreaterThan(app.layout(alternate)!.y);
  expect(app.shows("label:Recent: GPT-6.2-Sol · Codex Other")).toBe(false);
  expect(app.accessibility("label:GPT-6.2-Sol · Codex Other · Low")?.selected).toBe(true);
  expect(app.accessibility(work)?.selected).toBe(true);
  await app.keyboard.press("down");
  expect(app.accessibility(alternate)?.selected).toBe(true);
  await app.keyboard.press("enter");
  await app.type("label:Message", "Use the personal account");
  await app.press("label:Send message");
  await app.waitFor("Use the personal account");
  const created = state.calls.find((call) => call.name === "WorkspaceHost.createSession");
  expect(created?.args[3]).toBe("pi-alt");
  expect(created?.args[6]).toBe("persistent");
  expect(JSON.parse(storage.get(key)!)["prof-work"]).toEqual([personal, retired, scripted, sol, astra, altAstra, older]);
  await app.press("label:Model");
  await app.waitFor(alternate);
  expect(app.layout(alternate)!.y).toBeLessThan(app.layout(first)!.y);
  await app.press("label:Filter models: Codex");
  expect(app.shows(alternate)).toBe(false);
  await app.press("label:Filter models: All");
  await app.type("label:Search models", "Sol");
  expect(app.shows(alternate)).toBe(false);
  await app.waitFor("label:GPT-6.2-Sol");
});

test("model picker previews efforts, cancels, applies once, and swaps exact combinations", async () => {
  const state = createFixtureState();
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos", clock: { time: Date.now() }, host: {},
    modules: { "devcroft/native": buildNativeMocks(state) },
  });
  await app.waitFor("Add rate limiting");
  await app.press("label:New Session");
  const sol = "label:Model >> text:GPT-6.2-Sol";
  const ultra = "label:GPT-6.2-Astra · Codex Work · Ultra";
  await app.press("label:Model");
  await app.waitFor(ultra);
  await app.keyboard.press("down");
  await app.keyboard.press("right");
  expect(app.accessibility(ultra)?.selected).toBe(true);
  await app.keyboard.press("escape");
  await app.waitFor(sol);
  await app.waitFor("label:Model >> text:High");
  await app.press("label:Model");
  expect(app.accessibility(ultra)?.selected).toBe(false);
  await app.type("label:Search models", "astra");
  await app.keyboard.press("right");
  await app.keyboard.press("enter");
  await app.waitUntil(() => !app.shows("label:Search models"));
  await app.waitFor("label:Model >> text:Ultra");
  await app.press("label:Switch to GPT-6.2-Sol · High (Codex Work)");
  await app.waitFor(sol);
  await app.press("label:Switch to GPT-6.2-Astra · Ultra (Codex Work)");
  await app.waitFor("label:Model >> text:Ultra");
  await app.press("label:Model");
  await app.press("label:GPT-6.2-Astra · Codex Work · Low");
  await app.waitFor("label:Model >> text:Low");
  await app.press("label:Switch to GPT-6.2-Astra · Ultra (Codex Work)");
  await app.press("label:Model");
  await app.press("label:Scripted v1");
  await app.waitFor("label:Model >> text:Fixed");
  await app.press("label:Model");
  await app.press("label:GPT-6.2-Astra");
  await app.waitFor("label:Model >> text:Ultra");
  expect(state.calls.some(c => c.name === "WorkspaceHost.createSession")).toBe(false);
});

test("provider tabs keep one-click filters on a single row at both label densities", async () => {
  for (const compact of [false, true]) {
    const state = createFixtureState();
    const instances = state.profiles[0].providerInstances;
    if (compact) {
      for (const provider of ["antigravity", "claude", "opencode"]) {
        instances.push({ ...instances[0], provider, providerInstanceId: "pi-" + provider, displayName: provider });
      }
    }
    const app = await open("./App.tsx", {
      width: compact ? 390 : 1440, height: 900, platform: "macos", clock: { time: Date.now() }, host: {},
      modules: { "devcroft/native": buildNativeMocks(state) },
    });
    await app.waitFor("Add rate limiting");
    await app.press("label:New Session");
    await app.waitFor("label:Message");
    await app.press("label:Model");
    const codex = "label:Filter models: Codex";
    const last = compact ? "label:Filter models: OpenCode" : "label:Filter models: Scripted";
    await app.waitFor(last);
    expect(app.layout(codex)!.width === 28).toBe(compact);
    const model = app.layout("label:GPT-6.2-Sol")!;
    const effort = app.layout("label:GPT-6.2-Sol · Codex Work · Low")!;
    expect(effort.y >= model.y + model.height).toBe(compact);
    expect(app.layout(last)!.y).toBe(app.layout("label:Filter models: All")!.y);
    await app.press(last);
    expect(app.accessibility(last)?.selected).toBe(true);
  }
});

test("prefetches live provider models, reloads on targeted update, and sends chosen Codex/Antigravity/Claude models", async () => {
  const state = createFixtureState();
  state.profiles[0].providerInstances.push(
    {
      ...state.profiles[0].providerInstances[0],
      providerInstanceId: "pi-antigravity-1",
      provider: "antigravity",
      displayName: "Antigravity Personal",
      defaultModel: "",
      defaultEffort: "",
    },
    {
      ...state.profiles[0].providerInstances[0],
      providerInstanceId: "pi-claude-1",
      provider: "claude",
      displayName: "Claude Personal",
      defaultModel: "",
      defaultEffort: "",
    },
  );
  const instances = state.profiles[0].providerInstances;
  const mocks = buildNativeMocks(state);
  const getUsageSummary = async ({ providerInstanceId }: import("devcroft/native").AppGetUsageSummaryInput) => {
    if (providerInstanceId && providerInstanceId !== "pi-antigravity-1") return [];
    return [{
      providerInstanceId: "pi-antigravity-1", status: "observed", updatedAtMs: Date.now(),
      summaryJson: JSON.stringify({ windows: [
        { group: "Claude and GPT models", durationMinutes: 300, usedPercent: 81 },
        { group: "Gemini Models", durationMinutes: 10080, usedPercent: 95 },
        { group: "Gemini Models", durationMinutes: 300, usedPercent: 8 },
      ] }),
    }];
  };
  const listModels = mocks["HostBridge.listProviderModels"];
  mocks["HostBridge.listProviderModels"] = async (request) => {
    if (request.provider === "antigravity") {
      state.calls.push({ name: "HostBridge.listProviderModels", args: [request.providerInstanceId, request.provider, request.forceRefresh] });
      expect(request.providerInstanceId).toBe("pi-antigravity-1");
      return {
        provider: "antigravity",
        live: true,
        note: "",
        models: [
          { slug: "gemini-4-neon", displayName: "Gemini 4 Neon", isDefault: true, efforts: ["low", "xhigh"] },
          { slug: "gemini-4-carbon", displayName: "Gemini 4 Carbon", isDefault: false, efforts: ["low"] },
          { slug: "claude-opus", displayName: "Claude Opus", isDefault: false, efforts: ["low"] },
          { slug: "gemini-pro-orchestrator-neon", displayName: "Orchestrator (Neon)", isDefault: false, efforts: [] },
        ].map(({ efforts, ...model }) => ({
          ...model,
          description: "",
          defaultEffort: efforts[0] ?? "",
          supportedEfforts: efforts.map((value) => ({ value, description: "" })),
        })),
      };
    }
    if (request.provider === "claude") {
      state.calls.push({ name: "HostBridge.listProviderModels", args: [request.providerInstanceId, request.provider, request.forceRefresh] });
      expect(request.providerInstanceId).toBe("pi-claude-1");
      return {
        provider: "claude",
        live: true,
        note: "",
        models: [
          { slug: "default", displayName: "Default (recommended)", isDefault: true, efforts: ["low", "medium", "high"] },
          { slug: "sonnet", displayName: "Sonnet 5.5", isDefault: false, efforts: ["low", "high"] },
        ].map(({ efforts, ...model }) => ({
          ...model,
          description: "",
          defaultEffort: efforts[0] ?? "",
          supportedEfforts: efforts.map((value) => ({ value, description: "" })),
        })),
      };
    }
    return listModels(request);
  };
  const app = await open("./App.tsx", {
    width: 1600,
    height: 900,
    platform: "macos", clock: { time: Date.now() },
    host: {},
    modules: { "devcroft/native": { ...mocks, "HostBridge.getUsageSummary": getUsageSummary } },
  });

  await app.waitFor("Add rate limiting");
  // Prefetches every provider once and reloads only the catalog named by a host update.
  const reads = () => state.calls.filter((c) => c.name === "HostBridge.listProviderModels");
  expect(reads().map((c) => c.args[0])).toEqual(instances.map((inst) => inst.providerInstanceId));
  expect(state.calls.some((c) => c.name === "ThreadHost.subscribeEvents" && c.args[1] === "host:profiles")).toBe(true);
  await app.host.send("devcroft:event", {
    scope: "host:profiles", kind: "profile_models_updated", seq: 0,
    payloadJson: JSON.stringify({ provider_instance_id: "pi-claude-1" }), resnapshotRequired: false,
  });
  await app.waitUntil(() => reads().length === instances.length + 1);
  expect(reads()[instances.length].args).toEqual(["pi-claude-1", "claude", false]);

  // Active session: choose live Codex model + Ultra effort.
  await app.press("label:Model");
  await app.waitFor("label:GPT-6.2-Astra");
  await app.press("label:GPT-6.2-Astra · Codex Work · Ultra");
  await app.waitUntil(() => !app.shows("label:Search models"));
  await app.type("label:Message", "Run with Astra ultra");
  await app.press("label:Send message");
  const codexEnqueue = state.calls.find((c) => c.name === "ThreadHost.enqueueWork");
  expect(codexEnqueue?.args[5]).toBe("gpt-6.2-astra");
  expect(codexEnqueue?.args[6]).toBe("ultra");

  // New session: search, filter, quota readout, Antigravity model, and Orchestrator fixed effort.
  await app.press("label:New Session");
  await app.waitFor("label:Message");
  expect(state.calls.some((call) => call.name === "WorkspaceHost.createSession")).toBe(false);

  await app.press("label:Model");
  await app.waitFor("label:Gemini 4 Neon");
  await app.waitFor("label:GPT-6.2-Sol");
  expect(app.accessibility("label:Filter models: All")?.selected).toBe(true);
  await app.type("label:Search models", "GOOGLE carbon");
  await app.waitFor("label:Gemini 4 Carbon");
  expect(app.shows("label:Gemini 4 Neon")).toBe(false);
  await app.press("label:Filter models: Codex");
  await app.waitFor("No matching models");
  await app.press("label:Filter models: All");
  await app.waitFor("label:Gemini 4 Carbon");
  await app.clear("label:Search models");
  await app.press("label:Filter models: Antigravity");
  expect(app.shows("label:GPT-6.2-Sol")).toBe(false);
  await app.waitFor("label:Gemini 4 Neon");
  await app.waitFor("label:Gemini 4 Carbon");
  await app.waitFor("label:Refresh Antigravity Personal models");
  await app.press("label:Claude Opus");
  await app.waitUntil(() => !app.shows("label:Search models"));
  await app.waitFor("label:Usage & Limits >> text:19%");
  await app.press("label:Model");
  await app.press("label:Gemini 4 Carbon");
  await app.waitUntil(() => !app.shows("label:Search models"));
  await app.waitFor("label:Usage & Limits >> text:92%");
  await app.type("label:Message", "Explore the workspace");
  await app.press("label:Send message");
  const agySession = state.calls.find((call) => call.name === "WorkspaceHost.createSession");
  expect(agySession?.args[3]).toBe("pi-antigravity-1");
  expect(agySession?.args[5]).toBe("gemini-4-carbon");
  expect(agySession?.args[6]).toBe("low");
  await app.hover("label:Inspector thread: Main Thread");
  await app.waitFor("Antigravity Personal · Idle");
  await app.press("label:Model");
  await app.press("label:Orchestrator (Neon)");
  await app.waitFor("label:Model >> text:Fixed");
  await app.type("label:Message", "Continue using Orchestrator");
  await app.press("label:Send message");
  const switched = state.calls.filter((call) => call.name === "ThreadHost.enqueueWork").at(-1);
  expect(switched?.args[4]).toBe("pi-antigravity-1");
  expect(switched?.args[5]).toBe("gemini-pro-orchestrator-neon");
  expect(switched?.args[6]).toBe("");

  // New session: Claude live model selection & persistence across subsequent New Session.
  await app.press("label:New Session");
  await app.press("label:Model");
  const orchestrator = "label:Recent: Orchestrator (Neon) · Antigravity Personal";
  const carbon = "label:Recent: Gemini 4 Carbon · Antigravity Personal";
  const codex = "label:Recent: GPT-6.2-Astra · Codex Work";
  await app.waitFor(orchestrator);
  expect(app.layout(orchestrator)!.y).toBeLessThan(app.layout(carbon)!.y);
  expect(app.layout(carbon)!.y).toBeLessThan(app.layout(codex)!.y);
  expect(app.shows("label:Recent: Claude Opus · Antigravity Personal")).toBe(false);
  await app.press("label:Filter models: Claude");
  await app.waitFor("label:Sonnet 5.5");
  await app.waitFor("label:Refresh Claude Personal models");
  await app.press("label:Sonnet 5.5 · Claude Personal · High");
  await app.waitUntil(() => !app.shows("label:Search models"));
  await app.type("label:Message", "Explore with Claude");
  await app.press("label:Send message");
  const claudeFirst = state.calls.filter((call) => call.name === "WorkspaceHost.createSession")[1];
  expect(claudeFirst?.args[3]).toBe("pi-claude-1");
  expect(claudeFirst?.args[5]).toBe("sonnet");
  expect(claudeFirst?.args[6]).toBe("high");
  await app.waitFor("Explore with Claude");
  await app.press("label:New Session");
  await app.type("label:Message", "Reuse my selection");
  await app.press("label:Send message");
  const claudeNext = state.calls.filter((call) => call.name === "WorkspaceHost.createSession")[2];
  expect(claudeNext.args.slice(5, 7)).toEqual(["sonnet", "high"]);
  expect(claudeNext.args[3]).toBe("pi-claude-1");
});

test("Inbox takes Normal mode focus and moves between messages without opening them", async () => {
  const items: InboxItemDto[] = [3, 2, 1].map(id => ({
    inboxItemId: String(id), workspaceId: "ws-other", sessionId: "", conversationId: "",
    sourceKind: "pull_request_check", sourceId: String(id), severity: "info",
    title: `Update ${id}`, body: "", readAtMs: 0, resolvedAtMs: 0, createdAtMs: id, updatedAtMs: id,
  }));
  const opened: string[] = [];
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos",
    modules: {
      "nsh": { "Storage.getItem": async (key: string) => key === "devcroft.nav.preset" ? "neovim" : null },
      "devcroft/native": {
        ...buildNativeMocks(createFixtureState()),
        "InboxHost.list": async ({ globalNotifications: global }: import("devcroft/native").InboxListInput) => ({
          items: global ? items : [], unreadCount: global ? items.length : 0, highWaterSeq: 1,
        }),
        "InboxHost.markRead": async ({ inboxItemId: id }: import("devcroft/native").InboxMarkReadInput) => {
          opened.push(id);
          return { ...items.find(item => item.inboxItemId === id)!, readAtMs: 10 };
        },
      },
    },
  });
  await app.waitFor("label:Shortcut i: Insert");
  await app.keyboard.press("ctrl+h");
  await app.keyboard.press("m");
  await app.waitFor("label:Update 3");
  await app.keyboard.press("enter");
  await app.waitUntil(() => opened.length === 1);
  expect(opened).toEqual(["3"]);
  // Read rows move to the bottom. Focus the first unread row, then insert a newer one above it.
  await app.keyboard.press("k");
  await app.keyboard.press("k");
  await app.host.send("devcroft:inbox_event", {
    seq: 2, scope: "global-inbox", kind: "inbox_item_upserted", resnapshotRequired: false,
    payloadJson: inboxEventJson({ unreadCount: 3, item: {
      ...items[0], inboxItemId: "4", sourceId: "4", title: "Update 4", createdAtMs: 4,
    } }),
  });
  await app.waitFor("label:Update 4");
  expect(opened.length).toBe(1);
  await app.keyboard.press("enter");
  await app.waitUntil(() => opened.length === 2);
  expect(opened).toEqual(["3", "2"]);
  await app.keyboard.press("escape");
  await app.waitFor("label:Shortcut t: Tasks");
});

test("workspace shortcuts open inbox, usage and switcher without single-key hijacks in Default preset", async () => {
  const state = createFixtureState();
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos", clock: { time: Date.now() },
    modules: {
      "nsh": { "Storage.getItem": async (key: string) => key === "devcroft.ui.fontScale" ? "xlarge" : null },
      "devcroft/native": buildNativeMocks(state),
    },
  });
  await app.waitFor("Add rate limiting");
  // Bare single letters must not hijack in Default (non-modal) preset.
  await app.keyboard.press("m");
  expect(app.shows("label:Inbox notifications")).toBe(false);
  await app.keyboard.press("u");
  expect(app.shows("id:usage-limits-popover")).toBe(false);
  await app.keyboard.press("w");
  expect(app.shows("WORKSPACES")).toBe(false);

  // Modified chords open Inbox, Usage, and Workspace Switcher in Default preset.
  await app.keyboard.press("mod+shift+i");
  await app.waitFor("label:Inbox notifications");
  const inbox = app.layout("id:inbox-popover")!;
  expect(inbox.height).toBeLessThan(400);
  await app.keyboard.press("escape");
  await app.keyboard.press("mod+shift+u");
  await app.waitFor("id:usage-limits-popover");
  const usage = app.layout("id:usage-limits-popover")!;
  expect(inbox.width).toBe(408); // 420pt popover with 6pt insets.
  const footer = app.layout("id:navigation-status-bar")!;
  expect(usage.y + usage.height).toBeLessThanOrEqual(footer.y);
  expect(usage.x + usage.width).toBeGreaterThan(footer.x + footer.width - 32);
  expect(footer.y).toBeGreaterThan(inbox.y + inbox.height);
  await app.keyboard.press("escape");
  await app.keyboard.press("mod+shift+o");
  await app.waitFor("WORKSPACES");
  expect(app.shows("label:Search Command Palette")).toBe(false);
  await app.keyboard.press("escape");
  await app.keyboard.press("mod+k");
  await app.waitFor("label:Search Command Palette");
});

test("Profiles & Providers settings: /login, provider sign-in, default effort, Antigravity UI, and separate GitHub sign-in", async () => {
  const state = createFixtureState();
  const profile = state.profiles[0];
  profile.ghConfigDir = "";
  profile.providerInstances.push({
    ...profile.providerInstances[0],
    provider: "antigravity",
    providerInstanceId: "pi-antigravity-managed",
    displayName: "Antigravity Personal",
  });
  const codex = profile.providerInstances[0];
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });

  await app.waitFor("Add rate limiting");
  await app.type("label:Message", "/login");
  await app.press("label:Send message");
  await app.waitFor("label:Close provider sign-in");
  expect(state.calls.filter((call) => call.name === "ThreadHost.enqueueWork")).toEqual([]);
  await app.press("label:Close provider sign-in");
  expect(app.value("label:Message")).toBe("");
  expect(state.calls.some((call) => call.name === "HostBridge.listProviderModels"
    && call.args[0] === codex.providerInstanceId && call.args[2] === true)).toBe(true);

  await app.press("label:Settings");
  await app.waitFor("Profiles & Providers");
  await app.press("Profiles & Providers");
  await app.waitFor("Signed in as current-user");
  expect(app.shows("label:GitHub Config Dir")).toBe(false);
  expect(app.shows("label:Git Author Name")).toBe(false);
  await app.waitFor("label:Sign in to Antigravity Personal");
  expect(app.shows("Antigravity permissions")).toBe(false);
  expect(app.shows("label:Apply permissions")).toBe(false);

  await app.press(`label:Sign in to ${codex.displayName}`);
  await app.waitFor("label:Close provider sign-in");
  expect(state.calls.filter((call) => call.name === "TerminalHost.openProviderLogin").map((call) => call.args)).toEqual([
    [profile.profileId, codex.providerInstanceId],
    [profile.profileId, codex.providerInstanceId],
  ]);
  await app.press("label:Close provider sign-in");

  await app.waitFor("label:Provider default effort 1");
  await app.press("label:Provider default effort 1");
  await app.waitFor("Ultra");
  await app.press("Ultra");

  await app.press("label:Advanced Git settings");
  await app.waitFor("label:Git Author Name");
  await app.press("label:GitHub sign-in mode");
  await app.press("Use a separate sign-in");
  expect(app.shows("label:Sign in to GitHub")).toBe(false);
  await app.press("label:Save Profile");

  const upsertCall = state.calls.find((c) => c.name === "HostBridge.upsertProfile");
  expect(upsertCall).toBeDefined();
  const savedInstances = upsertCall?.args[9] as Array<{ defaultEffort: string }>;
  expect(savedInstances[0].defaultEffort).toBe("ultra");

  await app.waitFor("label:Sign in to GitHub");
  expect(state.profiles[0].ghConfigDir).toBe("");
  expect(state.profiles[0].useManagedGithubConfig).toBe(true);
  await app.press("label:Sign in to GitHub");
  await app.waitFor("Sign in to GitHub");
  expect(state.calls.filter((call) => call.name === "TerminalHost.openGitHubLogin").map((call) => call.args)).toEqual([
    [profile.profileId],
  ]);
  await app.press("label:Close provider sign-in");
});

test("failed discovery stays cached until a targeted refresh", async () => {
  resetModelCatalogCache();
  const claude = { provider: "claude" as const, providerInstanceId: "a" };
  const agy = { provider: "antigravity" as const, providerInstanceId: "b" };
  let calls = 0;
  const fail = async () => { calls++; throw new Error("timeout"); };
  await ensureModelsLoadedForConfig(claude, false, fail);
  await ensureModelsLoadedForConfig(agy, false, fail);
  await ensureModelsLoadedForConfig(claude, false, fail);
  expect(calls).toBe(2);
  await ensureModelsLoadedForConfig(claude, true, fail);
  await ensureModelsLoadedForConfig(agy, false, fail);
  expect(calls).toBe(3);
});

test("ignores stale out-of-order model discovery response after forced refresh", async () => {
  resetModelCatalogCache();
  const resolvers: Array<(value: ProviderModelsResultDto) => void> = [];
  const deferredFetcher = async () =>
    new Promise<ProviderModelsResultDto>((resolve) => {
      resolvers.push(resolve);
    });

  const cfg = { provider: "codex" as const, providerInstanceId: "pi-ordering-test" };
  const initialPromise = ensureModelsLoadedForConfig(cfg, false, deferredFetcher);
  const refreshPromise = ensureModelsLoadedForConfig(cfg, true, deferredFetcher);

  expect(resolvers.length).toBe(2);
  const [initialResolve, refreshResolve] = resolvers;

  // Resolve the newer forced refresh FIRST, then the older initial request SECOND.
  refreshResolve({
    provider: "codex",
    live: true,
    note: "",
    availability: "authenticated",
    availabilityDetail: "",
    models: [
      {
        slug: "new-model",
        displayName: "New Model",
        description: "Fresh",
        isDefault: true,
        defaultEffort: "high",
        supportedEfforts: [{ value: "high", description: "High" }],
      },
    ],
  });
  await refreshPromise;

  initialResolve({
    provider: "codex",
    live: true,
    note: "",
    availability: "signed_out",
    availabilityDetail: "Signed out",
    models: [
      {
        slug: "old-model",
        displayName: "Old Model",
        description: "Stale",
        isDefault: true,
        defaultEffort: "low",
        supportedEfforts: [{ value: "low", description: "Low" }],
      },
    ],
  });
  await initialPromise;

  const cached = getCachedModelsForConfig(cfg);
  expect(cached?.status).toBe("ready");
  expect(cached?.availability).toBe("authenticated");
  expect(cached?.models.map((m) => m.slug)).toEqual(["new-model"]);
});

test("session sidebar pins below Active, filters pins and restores unpinned sessions", async () => {
  const state = createFixtureState();
  const session = state.workspaces[0].sessions[1];
  session.updatedAtMs = Date.now() - 10 * 86_400_000;
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos",
    modules: { "devcroft/native": buildNativeMocks(state) },
  });
  await app.waitFor("ACTIVE");
  await app.hover(`label:${session.title}`);
  await app.press(`label:Pin ${session.title}`);
  await app.waitFor("PINNED");
  expect(app.layout("PINNED")!.y).toBeGreaterThan(app.layout("ACTIVE")!.y);
  await app.press("label:Collapse Pinned sessions");
  expect(app.shows(`label:${session.title}`)).toBe(false);
  await app.type("label:Filter sessions", session.title);
  await app.waitFor(`label:${session.title}`);
  await app.hover(`label:${session.title}`);
  await app.press(`label:Unpin ${session.title}`);
  await app.waitFor("OLDER");
  expect(app.shows("PINNED")).toBe(false);
  expect(app.shows(`label:${session.title}`)).toBe(true);
});

test("session sidebar groups quiet sessions by local calendar day", async () => {
  const state = createFixtureState();
  const workspace = state.workspaces[0];
  const today = new Date();
  for (const days of [0, 1, 7, 8]) {
    workspace.sessions.push({
      ...workspace.sessions[1], sessionId: `quiet-${days}`, title: `Quiet session ${days}`,
      openPrStatus: days === 0 ? "open" : days === 1 ? "draft" : days === 7 ? "changes_requested" : "",
      updatedAtMs: new Date(today.getFullYear(), today.getMonth(), today.getDate() - days).getTime(),
    });
  }
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });
  await app.waitFor("OLDER");
  expect(app.shows("text:00:00")).toBe(true);
  const rows = ["ACTIVE", "TODAY", "Quiet session 0", "YESTERDAY", "Quiet session 1",
    "PREVIOUS 7 DAYS", "Quiet session 7", "OLDER", "Quiet session 8"];
  for (let i = 1; i < rows.length; i++) {
    expect(app.layout(rows[i])!.y).toBeGreaterThan(app.layout(rows[i - 1])!.y);
  }
  expect(app.layout("text:Quiet session 0")!.x).toBe(app.layout("TODAY")!.x);
  await app.press("label:Collapse Today sessions");
  expect(app.shows("Quiet session 0")).toBe(false);
  expect(app.shows("Quiet session 1")).toBe(true);
  await app.type("label:Filter sessions", "Quiet session 0");
  await app.waitFor("Quiet session 0");
  await app.press("label:Clear search");
  expect(app.shows("Quiet session 0")).toBe(false);
  await app.press("label:Expand Today sessions");
  await app.waitFor("Quiet session 0");
});

test("session sidebar keeps viewed results Active until uncommitted changes clear", async () => {
  const state = createFixtureState();
  const workspace = state.workspaces[0];
  const original = workspace.sessions[0];
  const title = "Latency trend summary";
  const sessionId = "sidebar-unread";
  const conversationId = "conv-sidebar-unread";
  const summary = {
    ...original,
    sessionId,
    title,
    latestAttemptStatus: "completed",
    linkedTasks: [],
    runningThreadCount: 0,
    pendingApprovalCount: 0,
    updatedAtMs: original.updatedAtMs - 1,
  };
  workspace.sessions = [{ ...original, runningThreadCount: 0, pendingApprovalCount: 0 }, summary];
  state.sessions[sessionId] = { ...state.sessions[original.sessionId], summary, mainConversationId: conversationId };
  const originalThread = state.conversations[state.sessions[original.sessionId].mainConversationId];
  state.conversations[conversationId] = {
    ...originalThread,
    summary: { ...originalThread.summary, conversationId, sessionId, title },
    items: [{ ...originalThread.items[1], conversationId, attemptId: "sidebar-attempt" }],
    pendingRequests: [],
  };
  let result: InboxItemDto = {
    inboxItemId: "sidebar-completion", workspaceId: workspace.summary.workspaceId, sessionId, conversationId,
    sourceKind: "attempt_completion", sourceId: "sidebar-attempt", severity: "info",
    title: "Turn completed", body: "Latency held steady.", readAtMs: 0, resolvedAtMs: 0,
    createdAtMs: Date.now(), updatedAtMs: Date.now(),
  };
  let dirtySessionIds = [sessionId];
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos", host: {}, clock: {},
    modules: {
      "devcroft/native": {
        ...buildNativeMocks(state),
        "WorkspaceHost.listDirtySessions": async () => dirtySessionIds,
        "InboxHost.list": async ({ globalNotifications: global }: import("devcroft/native").InboxListInput) => ({
          items: [], latestCompletions: global ? [] : [result], unreadCount: !global && !result.readAtMs ? 1 : 0, highWaterSeq: 1,
        }),
        "InboxHost.markRead": async ({ inboxItemId: id, read }: import("devcroft/native").InboxMarkReadInput) => {
          expect(id).toBe(result.inboxItemId);
          result = { ...result, readAtMs: read ? Date.now() : 0, updatedAtMs: Date.now() };
          return result;
        },
      },
    },
  });
  await app.waitFor("ACTIVE");
  await app.waitFor("TODAY");
  await app.waitFor("uncommitted changes");
  // This result is only in latestCompletions, outside the loaded inbox page.
  await app.press("label:Inbox");
  await app.waitFor(`label:Jump to thread: ${title}`);
  await app.setLifecycle("inactive");
  await app.press(`label:Jump to thread: ${title}`);
  await app.clock!.runFor(500);
  expect(result.readAtMs).toBe(0);
  expect(app.shows("ACTIVE")).toBe(true);
  await app.setLifecycle("active");
  await app.waitUntil(() => result.readAtMs > 0);
  await app.press("label:Inbox");
  await app.waitFor("label:Collapse Today");
  await app.waitFor(`label:Mark ${title} as unread`);
  expect(app.shows("id:inbox-unread-dot")).toBe(false);
  await app.keyboard.press("escape");
  expect(app.shows("ACTIVE")).toBe(true);
  dirtySessionIds = [];
  await app.host.send("devcroft:event", {
    seq: 10,
    scope: `workspace:${workspace.summary.workspaceId}`,
    kind: "file_saved",
    payloadJson: JSON.stringify({ session_id: sessionId }),
    resnapshotRequired: false,
  });
  await app.waitUntil(() => !app.shows("uncommitted changes"), { timeout: 5000 });
  await app.waitUntil(() => result.readAtMs > 0 && !app.shows("ACTIVE"));
  expect(app.shows("TODAY")).toBe(true);
  await app.hover(`label:${title}`);
  await app.press("label:Mark as unread");
  await app.waitFor("ACTIVE");
  await app.clock!.runFor(500);
  expect(result.readAtMs).toBe(0);
  await app.press(`label:${original.title}`);
  await app.waitFor("Add rate limiting");
  expect(result.readAtMs).toBe(0);
  await app.press(`label:${title}`);
  await app.waitUntil(() => result.readAtMs > 0 && !app.shows("ACTIVE"));
  // Completion can arrive before the transcript snapshot with the final response.
  result = { ...result, inboxItemId: "next-result", sourceId: "next-attempt", readAtMs: 0,
    createdAtMs: Date.now() + 1, updatedAtMs: Date.now() + 1 };
  await app.host.send("devcroft:inbox_event", {
    seq: 2, scope: "inbox", kind: "inbox_item_upserted", resnapshotRequired: false,
    payloadJson: inboxEventJson({ unreadCount: 1, item: result }),
  });
  await app.waitFor("ACTIVE");
  await app.clock!.runFor(500);
  expect(result.readAtMs).toBe(0);
  await app.hover(`label:${title}`);
  await app.press("label:Mark as read");
  await app.waitUntil(() => result.readAtMs > 0 && !app.shows("ACTIVE"));
});

test("the inspector lists children and reviews in creation order under Main and collapses them together", async () => {
  for (const scale of ["default", "xlarge"]) {
    const state = createFixtureState();
    const session = state.sessions["session-1"];
    const instances = state.profiles[0].providerInstances;
    instances.push({ ...instances[0], providerInstanceId: "pi-agy", provider: "antigravity", displayName: "Personal Gemini" });
    const conversation = state.conversations[session.mainConversationId];
    conversation.pendingRequests = [];
    conversation.summary.pendingRequestCount = 0;
    conversation.summary.activeAttemptStatus = conversation.attempts[0].status = "running";
    const child = {
      ...conversation.summary,
      parentConversationId: session.mainConversationId, conversationId: "child", kind: "session_child",
      providerInstanceId: "pi-agy",
      title: "Investigate and fix inconsistent per-account rate limits across regions",
    };
    const start = child.createdAtMs;
    session.childConversations = [
      { ...child, updatedAtMs: start + 3 },
      { ...child, conversationId: "fix", title: "Fix findings", blocked: true, createdAtMs: start + 2, updatedAtMs: start + 2 },
    ];
    session.reviewConversations = [{
      ...child, conversationId: "review", title: "Audit", kind: "session_review", providerInstanceId: "pi-codex-1",
      createdAtMs: start + 1, updatedAtMs: start + 1,
    }];
    const settings = new Map([
      ["devcroft.nav.preset", "neovim"], ["devcroft.ui.fontScale", scale], ["devcroft.ui.sessionInspectorWidth", "255"],
    ]);
    const app = await open("./App.tsx", {
      width: 1600, height: 900, platform: "macos", clock: { time: Date.now() },
      modules: {
        "nsh": { "Storage.getItem": async (key: string) => settings.get(key) ?? null },
        "devcroft/native": buildNativeMocks(state),
      },
    });
    const main = "label:Inspector thread: Main Thread";
    const row = `label:Inspector thread: ${child.title}`;
    const review = "label:Inspector review: Audit";
    const fix = "label:Inspector thread: Fix findings";
    await app.waitFor(row);
    expect(app.layout(main)!.y).toBeLessThan(app.layout(row)!.y);
    expect(app.layout(row)!.y).toBeLessThan(app.layout(review)!.y);
    expect(app.layout(review)!.y).toBeLessThan(app.layout(fix)!.y);
    const section = "label:Threads & Reviews";
    expect(app.accessibility(section)?.expanded).toBe(true);
    expect(app.shows("label:Collapse Main threads")).toBe(false);
    expect(app.shows("label:Expand Main threads")).toBe(false);
    expect(app.layout(row)!.x).toBeGreaterThan(app.layout(main)!.x);
    expect(app.layout(review)!.x).toBe(app.layout(row)!.x);
    expect(Math.abs(app.layout(row)!.height - app.layout(review)!.height)).toBeLessThanOrEqual(1);
    expect(app.layout(row)!.clipped).toBe(false);
    expect(app.shows(`${row} >> text:Personal Gemini`)).toBe(false);
    expect(app.shows(`${review} >> text:Codex Work`)).toBe(false);
    expect(app.shows(`${fix} >> text:Blocked`)).toBe(true);
    expect(app.layout(`${review} >> text:Audit`)!.width).toBe(app.layout(`${row} >> text:${child.title}`)!.width);
    const iconOpacity = (thread: string) => Math.round(app.viewStyle(`${thread} >> id:thread-provider-icon`)!.effectiveOpacity * 100);
    expect(iconOpacity(main)).toBe(100);
    expect(iconOpacity(row)).toBe(45);
    await app.hover(row);
    await app.waitFor("Personal Gemini · Running");
    expect(iconOpacity(row)).toBe(100);
    expect(iconOpacity(main)).toBe(100);
    expect(iconOpacity(review)).toBe(45);
    await app.hover(section);
    expect(iconOpacity(row)).toBe(45);
    await app.press(section);
    await app.waitUntil(() => !app.shows(main));
    expect(app.accessibility(section)?.expanded).toBe(false);
    expect(app.shows(row)).toBe(false);
    expect(app.shows(review)).toBe(false);
    expect(app.shows("label:Diff: api")).toBe(true);

    await app.keyboard.press("j");
    await app.keyboard.press("h");
    await app.waitUntil(() => !app.shows("label:Diff: api"));
    await app.keyboard.press("k");
    await app.keyboard.press("l");
    await app.waitFor(review);
    expect(app.shows(row)).toBe(true);
    expect(app.shows(main)).toBe(true);
    await app.keyboard.press("j");
    await app.keyboard.press("h");
    expect(app.shows(row)).toBe(true);
    expect(app.shows(review)).toBe(true);
    expect(app.shows("label:Diff: api")).toBe(false);
  }
});

test("Slice 2: flat sidebar badge priority, adaptive Thread Strip, coordination cards, pinned headers, and Right Inspector", async () => {
  const state = createFixtureState();
  const now = Date.now();

  // Add a second task to verify flat sidebar badge priority (blocker > approval > running, never nested child rows).
  state.workspaces[0].sessions[0].blockerCount = 1;
  state.workspaces[0].sessions[0].pendingApprovalCount = 1;
  state.workspaces[0].sessions[0].runningThreadCount = 2;

  const childApiSummary = {
    conversationId: "conv-child-api",
    workspaceId: "ws-1",
    profileId: "",
    sessionId: "session-1",
    parentConversationId: "conv-session-1",
    pullRequestId: "",
    kind: "session_child",
    title: "api limiter",
    providerInstanceId: "pi-codex-1",
    pinnedRefsJson: "{}",
    activeBackgroundTaskCount: 0,
    activeAttemptStatus: "running",
    queuedCount: 1,
    pendingRequestCount: 0,
    blocked: false,
    revision: 2,
    createdAtMs: now - 4000,
    updatedAtMs: now - 1000,
  };
  const reviewSummary = {
    conversationId: "conv-review-1",
    workspaceId: "ws-1",
    profileId: "",
    sessionId: "session-1",
    parentConversationId: "conv-session-1",
    pullRequestId: "",
    kind: "session_review",
    title: "Security Review",
    providerInstanceId: "pi-scripted-1",
    // Pinned to a1b2c3d while canonical api repo has advanced to cccc3333 -> must show Reviewed @ ... · Latest @ ...
    pinnedRefsJson: JSON.stringify({
      "repo-api": {
        repo_name: "api",
        canonical_rel_path: "sessions/session-1/repos/api",
        base_oid: "aaaa1111",
        pinned_oid: "a1b2c3d4e5f6",
        modified: true,
        targeted: true,
        dirty: false,
        locked_at_pin: false,
        pin_source: "checkpoint",
      },
    }),
    activeBackgroundTaskCount: 0,
    activeAttemptStatus: "completed",
    queuedCount: 0,
    pendingRequestCount: 0,
    blocked: false,
    revision: 2,
    createdAtMs: now - 3000,
    updatedAtMs: now - 500,
  };

  state.sessions["session-1"].childConversations = [childApiSummary];
  state.sessions["session-1"].reviewConversations = [reviewSummary];

  // Add inline coordination cards on session_main
  state.conversations["conv-session-1"].items.push(
    {
      itemId: "item-card-delegated",
      conversationId: "conv-session-1",
      itemSeq: 3,
      role: "system",
      kind: "delegation_created",
      content: "Delegated token bucket implementation to api child thread.",
      anchorsJson: "[]",
      attemptId: "att-1",
      metadataJson: JSON.stringify({
        delegation_id: "del-1",
        child_conversation_id: "conv-child-api",
        title: "api limiter",
        target_repos: ["api"],
        provider_instance_id: "pi-codex-1",
        model: "gpt-6.2-sol",
        effort: "high",
        wake_parent: true,
      }),
      createdAtMs: now - 3800,
    },
    {
      itemId: "item-card-blocker",
      conversationId: "conv-session-1",
      itemSeq: 4,
      role: "system",
      kind: "child_blocker",
      content: "Child thread 'api limiter' reported a blocker: Need Redis key TTL policy.",
      anchorsJson: "[]",
      attemptId: "",
      metadataJson: JSON.stringify({
        delegation_id: "del-1",
        child_conversation_id: "conv-child-api",
        child_title: "api limiter",
        reason: "Need Redis key TTL policy.",
        suggested_options: ["60s sliding window", "300s fixed window"],
      }),
      createdAtMs: now - 3200,
    },
    {
      itemId: "item-card-completed",
      conversationId: "conv-session-1",
      itemSeq: 5,
      role: "system",
      kind: "child_completed",
      content: "Child thread 'api limiter' completed.",
      anchorsJson: "[]",
      attemptId: "",
      metadataJson: JSON.stringify({
        delegation_id: "del-1",
        child_conversation_id: "conv-child-api",
        child_attempt_id: "att-child-1",
        child_title: "api limiter",
        summary: "Added token bucket middleware and unit tests.",
        checkpoints: [{ repo_name: "api" }],
        total_lines_added: 142,
        total_lines_deleted: 18,
      }),
      createdAtMs: now - 2500,
    },
    {
      itemId: "item-card-review",
      conversationId: "conv-session-1",
      itemSeq: 6,
      role: "system",
      kind: "review_completed",
      content: "Review completed with 1 medium finding.",
      anchorsJson: "[]",
      attemptId: "",
      metadataJson: JSON.stringify({
        review_conversation_id: "conv-review-1",
        title: "Security Review",
        summary: "Handle burst overflow when clock skew occurs.",
        pinned_refs: JSON.parse(reviewSummary.pinnedRefsJson),
      }),
      createdAtMs: now - 1500,
    },
  );

  // Add checkpoint diff for child attempt
  state.diffs["attempt_checkpoint:att-child-1"] = state.diffs["attempt_checkpoint:att-1"];

  state.conversations["conv-child-api"] = {
    warmCompactionMilestone: "",
    summary: childApiSummary,
    highWaterSeq: 2,
    items: [
      {
        itemId: "child-item-1",
        conversationId: "conv-child-api",
        itemSeq: 1,
        role: "assistant",
        kind: "message",
        content: "Implementing limiter middleware in api.",
        anchorsJson: "[]",
        attemptId: "att-child-1",
        metadataJson: "{}",
        createdAtMs: now - 2000,
      },
    ],
    workRequests: [
      {
        requestId: "req-child-1",
        commandId: "cmd-child-1",
        conversationId: "conv-child-api",
        ownerAttemptId: "",
        sourceKind: "parent_delegation",
        providerInstanceId: "pi-codex-1",
        model: "gpt-6.2-sol",
        effort: "high",
        optionsJson: "{}",
        targetRepos: ["api"],
        anchorsJson: "[]",
        prompt: "Implement token bucket in api.",
        wakeDepth: 0,
        status: "running",
        createdAtMs: now - 3500,
        updatedAtMs: now - 1000,
        cancelledWhileQueued: false,
        retryable: false,
      },
      {
        requestId: "req-child-2",
        commandId: "cmd-child-2",
        conversationId: "conv-child-api",
        ownerAttemptId: "",
        sourceKind: "user",
        providerInstanceId: "pi-codex-1",
        model: "gpt-6.2-sol",
        effort: "high",
        optionsJson: "{}",
        targetRepos: ["web"],
        anchorsJson: "[]",
        prompt: "Update web client error handling.",
        wakeDepth: 0,
        status: "queued",
        createdAtMs: now - 800,
        updatedAtMs: now - 800,
        cancelledWhileQueued: false,
        retryable: false,
      },
    ],
    attempts: [
      {
        attemptId: "att-child-1",
        requestId: "req-child-1",
        attemptNo: 1,
        status: "running",
        cwd: "/tmp/ws/sessions/session-1/repos/api",
        lockedRepos: ["api"],
        processPid: 2345,
        processStartMs: now - 3000,
        nativeConversationId: "nat-child-1",
        nativeTurnId: "turn-child-1",
        summary: "",
        errorMessage: "",
        createdAtMs: now - 3000,
        acknowledgedAtMs: now - 2900,
        completedAtMs: 0,
      },
    ],
    pendingChildRequestIds: [],
    pendingRequests: [],
    backgroundTasks: [],
    artifactPublications: [],
    liveTraceJson: "",
    delegations: [],
  };

  state.conversations["conv-review-1"] = {
    warmCompactionMilestone: "",
    summary: reviewSummary,
    highWaterSeq: 2,
    items: [
      {
        itemId: "rev-item-1",
        conversationId: "conv-review-1",
        itemSeq: 1,
        role: "assistant",
        kind: "message",
        content: "Finding 1: Handle burst overflow when clock skew occurs.",
        anchorsJson: "[]",
        attemptId: "att-rev-1",
        metadataJson: "{}",
        createdAtMs: now - 1600,
      },
    ],
    workRequests: [],
    attempts: [
      {
        attemptId: "att-rev-1",
        requestId: "req-rev-1",
        attemptNo: 1,
        status: "completed",
        cwd: "/tmp/ws/sessions/session-1/reviews/conv-review-1/repos",
        lockedRepos: [],
        processPid: 0,
        processStartMs: 0,
        nativeConversationId: "nat-rev-1",
        nativeTurnId: "turn-rev-1",
        summary: "Handle burst overflow when clock skew occurs.",
        errorMessage: "",
        createdAtMs: now - 2000,
        acknowledgedAtMs: now - 1900,
        completedAtMs: now - 1500,
      },
    ],
    pendingChildRequestIds: [],
    pendingRequests: [],
    backgroundTasks: [],
    artifactPublications: [],
    liveTraceJson: "",
    delegations: [],
  };

  const app = await open("./App.tsx", {
    width: 1600,
    height: 900,
    platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });

  // 1. Flat sidebar shows highest-priority amber badge ("1 blocker") and never nests child rows.
  await app.waitFor("Add rate limiting");
  await app.waitFor("1 blocker");

  // 2. Right Inspector shows Main, Child (with queued badge), and Review threads.
  await app.waitFor("label:Threads & Reviews");
  expect(app.shows("label:Review session")).toBe(false);
  expect(app.shows("label:Session inspector >> label:New Child Thread")).toBe(false);
  expect(app.shows("label:Inspector actions")).toBe(true);
  expect(app.shows("label:Inspector thread: Main Thread")).toBe(true);
  expect(app.shows("label:Inspector thread: api limiter")).toBe(true);
  expect(app.shows("label:Inspector review: Security Review")).toBe(true);
  expect(app.shows("1 queued")).toBe(true);

  // 3. Inline coordination cards render in session_main with expected actions.
  expect(app.shows("label:Delegated child card: api limiter")).toBe(true);
  expect(app.shows("label:Child blocker card: api limiter")).toBe(true);
  expect(app.shows("label:Child completion card: api limiter")).toBe(true);
  expect(app.shows("label:Review card: Security Review")).toBe(true);
  expect(app.shows("+142")).toBe(true);
  expect(app.shows("-18")).toBe(true);

  // 4. Right Inspector shows Repositories (checkout trees with inline actions) and Threads & Reviews.
  expect(app.shows("label:Repositories")).toBe(true);
  expect(app.shows("label:Threads & Reviews")).toBe(true);
  expect(app.shows("label:Repository card: api")).toBe(true);
  expect(app.shows("label:Repository card: web")).toBe(true);
  expect(app.shows("label:Review: api")).toBe(false);
  expect(app.shows("label:Diff: web")).toBe(true);
  expect(app.shows("label:Editor: web")).toBe(true);
  expect(app.shows("label:Terminal: web")).toBe(true);
  expect(app.shows("label:Review: web")).toBe(false);
  expect(app.shows("label:Open in external IDE: api")).toBe(false);
  expect(app.shows("label:Inspector thread: api limiter")).toBe(true);
  expect(app.shows("label:Inspector review: Security Review")).toBe(true);

  // 5. Clicking Jump to child thread opens pinned session_child header with Write lock + Queued pills.
  await app.press("label:Jump to child thread: api limiter");
  await app.waitFor("label:Pinned child thread header");
  await app.waitFor("label:Inspector thread: api limiter");
  expect(app.accessibility("label:Inspector thread: api limiter")?.selected).toBe(true);
  expect(app.shows("Write lock: api")).toBe(true);
  expect(app.shows("Queued for web")).toBe(true);

  // Live workspace event must keep us on the selected child thread instead of bouncing back to Main.
  state.eventHandler?.({
    seq: 42,
    scope: "workspace:ws-1",
    kind: "session_repo_locks_changed",
    payloadJson: JSON.stringify({ session_id: "session-1" }),
    resnapshotRequired: false,
  });
  await app.waitFor("label:Pinned child thread header");

  // 6. Clicking Review in Inspector opens pinned session_review header showing Reviewed @ ... · Latest @ ...
  await app.press("label:Inspector review: Security Review");
  await app.waitFor("label:Pinned review thread header");
  await app.waitFor("Independent Review (no impl history)");
  await app.waitFor("api · Reviewed @ a1b2c3d · Latest @ cccc333");

  // 7. Clicking "Address findings in Main" switches back to session_main and prefills composer draft.
  await app.press("label:Address findings in Main");
  await app.waitFor("label:Child completion card: api limiter");
  await app.press("label:Send message");
  expect(
    state.calls.some(
      (c) =>
        c.name === "ThreadHost.enqueueWork"
        && c.args[3] === "conv-session-1"
        && typeof c.args[8] === "string"
        && (c.args[8] as string).includes("Security Review")
        && (c.args[8] as string).includes("api @ a1b2c3d"),
    ),
  ).toBe(true);

  // 8. Clicking child checkpoint diff (+142 -18) jumps directly to SessionDiff in checkpoint mode.
  await app.press("label:View checkpoint diff: api limiter");
  await app.waitFor("label:Session diff");
  expect(
    state.calls.some(
      (c) => c.name === "WorkspaceHost.getSessionDiff" && c.args[0] === "attempt_checkpoint" && c.args[1] === "att-child-1",
    ),
  ).toBe(true);
});

test("main thread removes a granted child approval while keeping other pending requests", async () => {
  const state = createFixtureState();
  const main = state.conversations["conv-session-1"];
  const approvals = [
    { id: "rr-child-tests", detail: "Run the API test suite" },
    { id: "rr-child-build", detail: "Run the API build" },
  ];
  main.pendingChildRequestIds = approvals.map(({ id }) => id);
  for (const [index, { id, detail }] of approvals.entries()) {
    main.items.push({
      itemId: `item-${id}`,
      conversationId: main.summary.conversationId,
      itemSeq: main.items.at(-1)!.itemSeq + 1,
      role: "system",
      kind: "child_approval_needed",
      content: detail,
      anchorsJson: "[]",
      attemptId: "",
      metadataJson: JSON.stringify({
        child_conversation_id: "conv-child-api",
        child_title: "API child",
        runtime_request_id: id,
      }),
      createdAtMs: Date.now() + index,
    });
  }

  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos",
    clock: {},
    host: {},
    modules: { "devcroft/native": buildNativeMocks(state) },
  });
  await app.waitFor("Pending approval — Run the API test suite");
  await app.waitFor("Pending approval — Run the API build");

  main.pendingChildRequestIds = ["rr-child-build"];
  await app.host.send("devcroft:event", {
    seq: 42,
    scope: "conversation:conv-child-api",
    kind: "runtime_request_answered",
    payloadJson: JSON.stringify({ conversation_id: "conv-child-api", runtime_request_id: "rr-child-tests", decision: "allow" }),
    resnapshotRequired: false,
  });

  await app.waitFor("Pending approval — Run the API test suite", { state: "gone" });
  expect(app.shows("Pending approval — Run the API build")).toBe(true);
});

async function openChildThreadDialog(app: Awaited<ReturnType<typeof open>>) {
  await app.keyboard.press("mod+k");
  await app.waitFor("label:Search Command Palette");
  await app.type("label:Search Command Palette", "New Child Thread");
  await app.keyboard.press("enter");
  await app.waitFor("label:New Child Thread >> label:Child thread title");
}

test("Slice 2: launches new cross-provider child thread and independent review via StartReviewDialog", async () => {
  const state = createFixtureState();
  const app = await open("./App.tsx", {
    width: 1600,
    height: 900,
    platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });

  await app.waitFor("Add rate limiting");

  // Launch a new child thread targeting 'web' from the command palette.
  await openChildThreadDialog(app);
  await app.press("label:Choose parent context");
  await app.waitFor("label:Share i-1");
  await app.press("label:Share i-1");
  await app.press("label:Remove i-1");
  await app.press("label:Share i-1");
  await app.press("label:Choose parent context");
  await app.type("label:Child thread title", "web retry banner");
  await app.type("label:Child thread prompt", "Display retry-after countdown in web.");
  await app.press("label:Target repo: web");
  await app.press("label:Create Child Thread");

  await app.waitFor("label:Pinned child thread header");
  await app.waitFor("label:Inspector thread: web retry banner");
  expect(
    state.calls.some(
      (c) =>
        c.name === "ThreadHost.delegateChild"
        && c.args[1] === "ws-1"
        && c.args[2] === "session-1"
        && JSON.stringify(c.args[10]) === '["i-1"]'
        && c.args[3] === "web retry banner"
        && c.args[4] === "Display retry-after countdown in web."
        && Array.isArray(c.args[9])
        && (c.args[9] as string[]).includes("web"),
    ),
  ).toBe(true);
  expect(state.calls.some((c) => c.name === "ThreadHost.createConversation")).toBe(false);

  // Launch an independent review via StartReviewDialog (pre-scoped from the child header's Review button).
  await app.press("label:Start review from child");
  await app.waitFor("label:Start Independent Review");
  await app.press("label:Start Independent Review >> label:Start Review");

  await app.waitFor("label:Pinned review thread header");
  expect(
    state.calls.some(
      (c) => c.name === "ThreadHost.startReview" && c.args[1] === "ws-1" && c.args[2] === "session-1",
    ),
  ).toBe(true);
});

test("Slice 2: preserves per-task Editor state isolation across task switches", async () => {
  const state = createFixtureState();
  const now = Date.now();
  // Unlock repo-api on session-1 and add a second task (session-2) with its own independent files.
  state.sessions["session-1"].repos[0].writeLockAttemptId = "";
  state.files["session_repo:session-1:repo-api:src/limiter.rs"].readOnly = false;
  state.files["session_repo:session-1:repo-api:src/limiter.rs"].lockedByAttemptId = "";

  const task2Summary = {
    ...state.workspaces[0].sessions[0],
    sessionId: "session-2",
    title: "Refactor auth middleware",
    runningThreadCount: 0,
    pendingApprovalCount: 0,
    updatedAtMs: now - 5000,
  };
  state.workspaces[0].sessions.push(task2Summary);
  state.sessions["session-2"] = {
    summary: task2Summary,
    linkedTasks: [],
    sessionRelPath: "sessions/session-2",
    mainConversationId: "conv-session-2",
    childConversations: [],
    reviewConversations: [],
    repos: state.sessions["session-1"].repos.map((r) => ({
      ...r,
      canonicalRelPath: r.canonicalRelPath.replace("session-1", "session-2"),
      branchName: "devcroft/session-2",
      writeLockAttemptId: "",
      modified: false,
      linesAdded: 0,
      linesDeleted: 0,
    })),
    pullRequests: [],
  };
  state.conversations["conv-session-2"] = {
    warmCompactionMilestone: "",
    summary: {
      ...state.conversations["conv-session-1"].summary,
      conversationId: "conv-session-2",
      sessionId: "session-2",
      title: "Refactor auth middleware",
      activeBackgroundTaskCount: 0,
      activeAttemptStatus: "completed",
      pendingRequestCount: 0,
    },
    highWaterSeq: 1,
    items: [],
    workRequests: [],
    attempts: [],
    pendingChildRequestIds: [],
    pendingRequests: [],
    backgroundTasks: [],
    artifactPublications: [],
    liveTraceJson: "",
    delegations: [],
  };
  state.files["session_repo:session-2:repo-api:src/auth.rs"] = {
    content: "pub fn verify_token() -> bool { true }\n",
    sha: "sha-task2-auth-v1",
    readOnly: false,
    lockedByAttemptId: "",
  };

  const app = await open("./App.tsx", {
    width: 1600,
    height: 900,
    platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });

  // Open limiter.rs in Task 1's editor.
  await app.waitFor("Add rate limiting");
  await app.keyboard.press("mod+shift+e");
  await app.waitFor("label:Repository editor");
  await app.waitFor("label:Folder src");
  await app.press("label:Folder src");
  await app.waitFor("label:Open file limiter.rs");
  await app.press("label:Open file limiter.rs");
  await app.waitFor("label:Tab limiter.rs");

  // Switch to Task 2 and open auth.rs — Task 1's tab must not bleed into Task 2.
  await app.press("label:Back to session");
  await app.waitFor("label:Refactor auth middleware");
  await app.press("label:Refactor auth middleware");
  await app.waitFor("Refactor auth middleware");
  await app.keyboard.press("mod+shift+e");
  await app.waitFor("label:Folder src");
  await app.press("label:Folder src");
  await app.waitFor("label:Open file auth.rs");
  expect(app.shows("label:Tab limiter.rs")).toBe(false);
  await app.press("label:Open file auth.rs");
  await app.waitFor("label:Tab auth.rs");

  // Switch back to Task 1 and reopen Editor — Task 1's limiter.rs tab is preserved instantaneously.
  await app.press("label:Back to session");
  await app.press("label:Add rate limiting");
  await app.keyboard.press("mod+shift+e");
  await app.waitFor("label:Tab limiter.rs");
  await app.waitFor("label:Open file limiter.rs");
  expect(app.shows("label:Tab auth.rs")).toBe(false);

  await app.press("label:Editor checkout");
  await app.press("label:Editor checkout: Refactor auth middleware");
  await app.waitFor("label:Tab auth.rs");
  expect(app.shows("label:Tab limiter.rs")).toBe(false);
  await app.press("label:Open terminal");
  await app.waitFor("/tmp/ws/repos/api");
  await app.press("label:Hide terminal");
  await app.press("label:Back to session");
  await app.waitFor("label:Editor: api");
  await app.keyboard.press("mod+shift+e");
  await app.waitFor("label:Tab auth.rs");

  // Middle-click (onAuxClick) closes the editor tab.
  await app.press("label:Tab auth.rs", { button: "middle" });
  await app.waitUntil(() => !app.shows("label:Tab auth.rs"));
});

test("Slice 2 review fixes: delayed enqueue in Main never reopens Main after switching to a child thread", async () => {
  const state = createFixtureState();
  const now = Date.now();
  const childSummary = {
    conversationId: "conv-child-stay",
    workspaceId: "ws-1",
    profileId: "",
    sessionId: "session-1",
    parentConversationId: "conv-session-1",
    pullRequestId: "",
    kind: "session_child",
    title: "stay on child",
    providerInstanceId: "pi-codex-1",
    pinnedRefsJson: "{}",
    activeBackgroundTaskCount: 0,
    activeAttemptStatus: "completed",
    queuedCount: 0,
    pendingRequestCount: 0,
    blocked: false,
    revision: 1,
    createdAtMs: now - 2000,
    updatedAtMs: now - 1000,
  };
  state.sessions["session-1"].childConversations = [childSummary];
  state.conversations["conv-child-stay"] = {
    warmCompactionMilestone: "",
    summary: childSummary,
    highWaterSeq: 1,
    items: [
      {
        itemId: "child-stay-1",
        conversationId: "conv-child-stay",
        itemSeq: 1,
        role: "assistant",
        kind: "message",
        content: "Child ready for follow-up.",
        anchorsJson: "[]",
        attemptId: "",
        metadataJson: "{}",
        createdAtMs: now - 1000,
      },
    ],
    workRequests: [],
    attempts: [],
    pendingChildRequestIds: [],
    pendingRequests: [],
    backgroundTasks: [],
    artifactPublications: [],
    liveTraceJson: "",
    delegations: [],
  };

  const mocks = buildNativeMocks(state);
  const baseEnqueue = mocks["ThreadHost.enqueueWork"];
  let resolveDelayedEnqueue: (() => void) | undefined;
  let delayedFirst = true;
  mocks["ThreadHost.enqueueWork"] = async (request) => {
    if (delayedFirst) {
      delayedFirst = false;
      await new Promise<void>((resolve) => {
        resolveDelayedEnqueue = resolve;
      });
    }
    return baseEnqueue(request);
  };

  const app = await open("./App.tsx", {
    width: 1600,
    height: 900,
    platform: "macos",
    clock: {},
    modules: { "devcroft/native": mocks },
  });

  await app.waitFor("label:Inspector thread: stay on child");
  await app.type("label:Message", "Slow prompt in Main");
  app.clock!.pause();
  const sendPress = app.press("label:Send message");
  await app.waitUntil(() => !!resolveDelayedEnqueue);

  // While Main's enqueueWork is still pending, switch to the child thread via the Inspector.
  await app.press("label:Inspector thread: stay on child");
  await app.waitFor("label:Pinned child thread header");
  await app.waitFor("Child ready for follow-up.");

  // Now let Main's enqueueWork resolve — the center pane MUST stay on the child thread!
  resolveDelayedEnqueue?.();
  app.clock!.resume();
  await sendPress;
  await app.wait(30);

  expect(app.shows("label:Pinned child thread header")).toBe(true);
  expect(app.shows("Child ready for follow-up.")).toBe(true);

  // Sending a follow-up message now must target `conv-child-stay`, NOT `conv-session-1`.
  await app.type("label:Message", "Follow up on child only");
  await app.press("label:Send message");
  expect(
    state.calls.some(
      (c) =>
        c.name === "ThreadHost.enqueueWork"
        && c.args[3] === "conv-child-stay"
        && c.args[8] === "Follow up on child only",
    ),
  ).toBe(true);
});

function completedReviewFixture() {
  const state = createFixtureState();
  const now = Date.now();
  const longFindingOne = `Finding 1: ${"Detailed explanation of token bucket burst handling. ".repeat(14)}`;
  const longFindingTwo = "Finding 2 (post-600): Reject negative refill intervals in shared/config.rs.";
  const fullReviewText = `${longFindingOne}\n\n${longFindingTwo}`;
  expect(fullReviewText.length).toBeGreaterThan(750);

  const reviewSummary = {
    conversationId: "conv-review-full",
    workspaceId: "ws-1",
    profileId: "",
    sessionId: "session-1",
    parentConversationId: "conv-session-1",
    pullRequestId: "",
    kind: "session_review",
    title: "Deep Audit",
    providerInstanceId: "pi-scripted-1",
    pinnedRefsJson: JSON.stringify({
      "repo-api": {
        repo_name: "api",
        canonical_rel_path: "sessions/session-1/repos/api",
        base_oid: "aaaa1111",
        pinned_oid: "cccc3333",
        baseline_checkpoint_oid: "cccc3333",
        modified: true,
        targeted: true,
        dirty: false,
        locked_at_pin: false,
        pin_source: "checkpoint",
      },
    }),
    activeBackgroundTaskCount: 0,
    activeAttemptStatus: "completed",
    queuedCount: 0,
    pendingRequestCount: 0,
    blocked: false,
    revision: 2,
    createdAtMs: now - 2000,
    updatedAtMs: now - 1000,
  };
  state.sessions["session-1"].reviewConversations = [reviewSummary];
  state.conversations["conv-review-full"] = {
    warmCompactionMilestone: "",
    summary: reviewSummary,
    highWaterSeq: 2,
    items: [
      {
        itemId: "rev-full-1",
        conversationId: "conv-review-full",
        itemSeq: 1,
        role: "assistant",
        kind: "message",
        content: fullReviewText,
        anchorsJson: "[]",
        attemptId: "att-rev-full-1",
        metadataJson: "{}",
        createdAtMs: now - 1200,
      },
    ],
    workRequests: [],
    attempts: [
      {
        attemptId: "att-rev-full-1",
        requestId: "req-rev-full-1",
        attemptNo: 1,
        status: "completed",
        cwd: "/tmp/ws/sessions/session-1/reviews/conv-review-full/repos",
        lockedRepos: [],
        processPid: 0,
        processStartMs: 0,
        nativeConversationId: "nat-rev-full",
        nativeTurnId: "turn-rev-full",
        summary: fullReviewText.slice(0, 240),
        errorMessage: "",
        createdAtMs: now - 1500,
        acknowledgedAtMs: now - 1400,
        completedAtMs: now - 1000,
      },
    ],
    pendingChildRequestIds: [],
    pendingRequests: [],
    backgroundTasks: [],
    artifactPublications: [],
    liveTraceJson: "",
    delegations: [],
  };
  state.conversations["conv-session-1"].items.push({
    itemId: "item-rev-card-truncated",
    conversationId: "conv-session-1",
    itemSeq: 10,
    role: "system",
    kind: "review_completed",
    content: "Deep Audit completed.",
    anchorsJson: "[]",
    attemptId: "",
    metadataJson: JSON.stringify({
      review_conversation_id: "conv-review-full",
      review_attempt_id: "att-rev-full-1",
      title: "Deep Audit",
      summary: fullReviewText.slice(0, 240),
      pinned_refs: JSON.parse(reviewSummary.pinnedRefsJson),
    }),
    createdAtMs: now - 900,
  });

  return { state, fullReviewText, longFindingTwo };
}

test("review card actions stay aligned and use matching sizes across font scales", async () => {
  for (const scale of ["small", "default", "xlarge"]) {
    const { state } = completedReviewFixture();
    const app = await open("./App.tsx", {
      width: 1600, height: 900, platform: "macos",
      modules: {
        "devcroft/native": buildNativeMocks(state),
        "nsh": { "Storage.getItem": async (key: string) => key === "devcroft.ui.fontScale" ? scale : null },
      },
    });
    await app.waitFor("label:Review card: Deep Audit");
    const sizes = [
      ["Address findings in Main", "Address in Main"],
      ["Address findings in Child", "Address in Child"],
      ["Open review", "Open thread"],
    ].map(([action, text]) => {
      const button = app.layout(`label:${action}: Deep Audit`)!;
      const label = app.layout(`label:Review card: Deep Audit >> text:${text}`)!;
      return [button.y, button.height, label.height, button.width - label.width];
    });
    expect(sizes[0]).toEqual(sizes[1]);
    expect(sizes[0]).toEqual(sizes[2]);
  }
});

test("Address in Child opens editable review feedback and delegates only after model and effort selection", async () => {
  const { state, fullReviewText } = completedReviewFixture();
  const app = await open("./App.tsx", {
    width: 1600, height: 900, platform: "macos",
    modules: { "devcroft/native": buildNativeMocks(state) },
  });
  const prompt = `Address the findings from "Deep Audit" (api @ cccc333):\n\n${fullReviewText.trim()}`;
  await app.waitFor("label:Review card: Deep Audit");
  await app.type("label:Message", "Keep this Main draft");
  await app.press("label:Address findings in Child: Deep Audit");
  await app.waitFor("label:New child thread draft");
  expect(app.value("label:Child thread title")).toBe("Address Deep Audit");
  expect(app.value("label:Message")).toBe(prompt);
  expect(app.shows("label:Child thread prompt")).toBe(false);
  expect(app.shows("label:Attach Task")).toBe(false);
  await app.press("label:Cancel child draft");
  await app.waitFor("label:Review card: Deep Audit");
  expect(app.value("label:Message")).toBe("Keep this Main draft");

  await app.press("label:Inspector review: Deep Audit");
  await app.waitFor("label:Address findings in Child");
  await app.press("label:Address findings in Child");
  await app.waitFor("label:New child thread draft");
  expect(app.value("label:Message")).toBe(prompt);
  await app.press("label:Choose parent context");
  await app.waitFor("label:Share i-1");
  await app.press("label:Share i-1");
  await app.waitFor("label:Remove i-1");
  await app.press("label:Child write locks");
  await app.chooseMenuItem("api");
  await app.press("label:Model");
  await app.waitFor("label:GPT-6.2-Astra · Codex Work · Ultra");
  await app.press("label:GPT-6.2-Astra · Codex Work · Ultra");
  await app.waitUntil(() => !app.shows("label:Search models"));
  await app.type("label:Message", " Verify the fixes.");
  expect(state.calls.some((c) => ["ThreadHost.delegateChild", "ThreadHost.enqueueWork", "WorkspaceHost.createSession"].includes(c.name))).toBe(false);
  await app.press("label:Send message");
  await app.waitFor("label:Pinned child thread header");
  const calls = state.calls.filter((c) => c.name === "ThreadHost.delegateChild");
  expect(calls.length).toBe(1);
  expect(calls[0].args.slice(1, 8)).toEqual([
    "ws-1", "session-1", "Address Deep Audit", prompt + " Verify the fixes.", "pi-codex-1", "gpt-6.2-astra", "ultra",
  ]);
  expect(calls[0].args[9]).toEqual(["api"]);
  expect(calls[0].args[10]).toEqual(["i-1"]);
  await app.press("label:Back to Main");
  await app.waitFor("label:Review card: Deep Audit");
  expect(app.value("label:Message")).toBe("Keep this Main draft");
});

test("Address in Child preserves edits and retries the same delegation after a failed send", async () => {
  const { state } = completedReviewFixture();
  const mocks = buildNativeMocks(state);
  const ids: string[] = [];
  const app = await open("./App.tsx", {
    width: 1600, height: 900, platform: "macos",
    modules: { "devcroft/native": {
      ...mocks,
      "ThreadHost.delegateChild": async (request: import("devcroft/native").ThreadDelegateChildInput) => {
        ids.push(request.commandId);
        if (ids.length === 1) throw new Error("Delegation failed");
        return mocks["ThreadHost.delegateChild"](request);
      },
    } },
  });
  await app.waitFor("label:Address findings in Child: Deep Audit");
  await app.press("label:Address findings in Child: Deep Audit");
  await app.waitFor("label:New child thread draft");
  await app.type("label:Child thread title", " follow-up");
  await app.type("label:Message", " Start with tests.");
  const edited = app.value("label:Message");
  await app.press("label:Send message");
  await app.waitFor("Error: Delegation failed");
  expect(app.value("label:Message")).toBe(edited);
  await app.press("label:Send message");
  await app.waitFor("label:Pinned child thread header");
  expect(ids).toEqual([ids[0], ids[0]]);
  const call = state.calls.find((c) => c.name === "ThreadHost.delegateChild")!;
  expect(call.args.slice(3, 5)).toEqual(["Address Deep Audit follow-up", edited]);
  expect(call.args[9]).toEqual([]);
});

test("Address in Child uses the card summary when only a different review attempt is available", async () => {
  const { state, fullReviewText } = completedReviewFixture();
  const review = state.conversations["conv-review-full"];
  review.items[0].attemptId = "later-attempt";
  review.items[0].content = "Unrelated follow-up";
  review.attempts = [];
  const app = await open("./App.tsx", {
    width: 1280, height: 900, platform: "macos",
    modules: {
      "devcroft/native": buildNativeMocks(state),
      "nsh": { "Storage.getItem": async (key: string) => key === "devcroft.ui.fontScale" ? "xlarge" : null },
    },
  });
  await app.waitFor("label:Address findings in Child: Deep Audit");
  await app.press("label:Address findings in Child: Deep Audit");
  await app.waitFor("label:New child thread draft");
  expect(app.value("label:Message")).toBe(
    `Address the findings from "Deep Audit" (api @ cccc333):\n\n${fullReviewText.slice(0, 240).trim()}`,
  );
});

test("Slice 2 review fixes: Address findings preserves unsent Main draft and passes complete findings beyond 240 and 600 chars", async () => {
  const { state, longFindingTwo } = completedReviewFixture();
  const app = await open("./App.tsx", {
    width: 1600,
    height: 900,
    platform: "macos",
    modules: { "devcroft/native": buildNativeMocks(state) },
  });

  // 1. Seed an unsent draft in Main, open the review thread, and click Header "Address findings in Main".
  await app.waitFor("label:Inspector review: Deep Audit");
  await app.type("label:Message", "Keep my existing Main note:");
  await app.press("label:Inspector review: Deep Audit");
  await app.waitFor("label:Pinned review thread header");
  await app.press("label:Address findings in Main");
  await app.waitFor("label:Review card: Deep Audit");
  await app.press("label:Send message");

  const headerEnqueue = state.calls.find(
    (c) => c.name === "ThreadHost.enqueueWork" && c.args[3] === "conv-session-1",
  );
  expect(headerEnqueue).toBeDefined();
  const headerSentText = String(headerEnqueue?.args[8] ?? "");
  expect(headerSentText.includes("Keep my existing Main note:")).toBe(true);
  expect(headerSentText.includes(longFindingTwo)).toBe(true);

  // 2. Seed another unsent draft in Main, and click "Address findings in Main" on the review_completed card
  //    (whose card.summary is truncated at 240 chars) -> must fetch full attempt findings and preserve draft!
  await app.type("label:Message", "Preserve card draft:");
  await app.press("label:Address findings in Main: Deep Audit");
  await new Promise((r) => setTimeout(r, 30));
  await app.press("label:Send message");

  const enqueueCalls = state.calls.filter(
    (c) => c.name === "ThreadHost.enqueueWork" && c.args[3] === "conv-session-1",
  );
  expect(enqueueCalls.length).toBe(2);
  const cardSentText = String(enqueueCalls[1].args[8] ?? "");
  expect(cardSentText.includes("Preserve card draft:")).toBe(true);
  expect(cardSentText.includes(longFindingTwo)).toBe(true);
});

test("Slice 2 review fixes: manual dirty and clean review pins stay fresh until a subsequent canonical checkpoint", async () => {
  const state = createFixtureState();
  const now = Date.now();
  // Both repos already have canonical checkpoints prior to manual edits.
  state.sessions["session-1"].repos[0].latestCheckpointOid = "cccc3333";
  state.sessions["session-1"].repos[1].latestCheckpointOid = "bbbb2222";
  state.sessions["session-1"].repos[1].modified = true;

  const reviewSummary = {
    conversationId: "conv-review-manual-pins",
    workspaceId: "ws-1",
    profileId: "",
    sessionId: "session-1",
    parentConversationId: "conv-session-1",
    pullRequestId: "",
    kind: "session_review",
    title: "Manual Pin Review",
    providerInstanceId: "pi-scripted-1",
    // api: dirty synthetic commit dddd1111 after baseline checkpoint cccc3333
    // web: clean manual commit eeee2222 after baseline checkpoint bbbb2222
    pinnedRefsJson: JSON.stringify({
      "repo-api": {
        repo_name: "api",
        canonical_rel_path: "sessions/session-1/repos/api",
        base_oid: "aaaa1111",
        pinned_oid: "dddd1111",
        baseline_checkpoint_oid: "cccc3333",
        modified: true,
        targeted: true,
        dirty: true,
        locked_at_pin: false,
        pin_source: "dirty_tree",
      },
      "repo-web": {
        repo_name: "web",
        canonical_rel_path: "sessions/session-1/repos/web",
        base_oid: "bbbb0000",
        pinned_oid: "eeee2222",
        baseline_checkpoint_oid: "bbbb2222",
        modified: true,
        targeted: true,
        dirty: false,
        locked_at_pin: false,
        pin_source: "head",
      },
    }),
    activeBackgroundTaskCount: 0,
    activeAttemptStatus: "completed",
    queuedCount: 0,
    pendingRequestCount: 0,
    blocked: false,
    revision: 1,
    createdAtMs: now - 1000,
    updatedAtMs: now - 500,
  };
  state.sessions["session-1"].reviewConversations = [reviewSummary];
  state.conversations["conv-review-manual-pins"] = {
    warmCompactionMilestone: "",
    summary: reviewSummary,
    highWaterSeq: 1,
    items: [],
    workRequests: [],
    attempts: [],
    pendingChildRequestIds: [],
    pendingRequests: [],
    backgroundTasks: [],
    artifactPublications: [],
    liveTraceJson: "",
    delegations: [],
  };

  const app = await open("./App.tsx", {
    width: 1600,
    height: 900,
    platform: "macos", clock: { time: Date.now() },
    host: {},
    modules: { "devcroft/native": buildNativeMocks(state) },
  });

  await app.waitFor("label:Inspector review: Manual Pin Review");
  await app.press("label:Inspector review: Manual Pin Review");
  await app.waitFor("label:Pinned review thread header");

  // Neither dirty synthetic pin nor clean manual commit should be falsely flagged stale!
  await app.waitFor("api @ dddd111 (dirty)");
  await app.waitFor("web @ eeee222");
  expect(app.shows("api · Reviewed @ dddd111 (dirty) · Latest @ cccc333")).toBe(false);
  expect(app.shows("web · Reviewed @ eeee222 · Latest @ bbbb222")).toBe(false);

  // Now simulate a subsequent canonical agent checkpoint on `api` (`ffff9999`) -> `api` becomes stale!
  state.sessions["session-1"].repos[0].latestCheckpointOid = "ffff9999";
  await app.host.send("devcroft:event", {
    seq: 99,
    scope: "workspace:ws-1",
    kind: "attempt_settled",
    payloadJson: JSON.stringify({ session_id: "session-1" }),
    resnapshotRequired: false,
  });

  await app.waitFor("api · Reviewed @ dddd111 (dirty) · Latest @ ffff999");
  expect(app.shows("web @ eeee222")).toBe(true);
});

test("delivers non-sensitive OS notifications, suppresses replay duplicates, and reopens closed macOS window on press", async () => {
  const state = createFixtureState();
  const first = state.workspaces[0];
  const task = state.sessions["session-1"];
  const taskSnapshot = state.conversations["conv-session-1"];
  const request = taskSnapshot.pendingRequests[0];
  const second = {
    ...first,
    summary: { ...first.summary, workspaceId: "ws-inbox", name: "Inbox destination" },
    sessions: [{ ...task.summary, workspaceId: "ws-inbox" }],

  };
  first.sessions = first.sessions.filter((entry) => entry.sessionId !== task.summary.sessionId);
  state.workspaces.push(second);
  task.summary = second.sessions[0];
  taskSnapshot.summary.workspaceId = "ws-inbox";

  const historical: InboxItemDto = {
    inboxItemId: "inb-old", workspaceId: "ws-inbox", sessionId: "session-1", conversationId: "conv-session-1",
    sourceKind: "attempt_completion", sourceId: "att-old", severity: "info",
    title: "Turn completed", body: "Historical completion", readAtMs: 0, resolvedAtMs: 0,
    createdAtMs: 10, updatedAtMs: 10,
  };
  const liveApproval: InboxItemDto = {
    inboxItemId: "inb-live-approval", workspaceId: "ws-inbox", sessionId: "session-1", conversationId: "conv-session-1",
    sourceKind: "runtime_request", sourceId: request.runtimeRequestId, severity: "attention",
    title: "Approve shell command", body: "SECRET_TOKEN_12345 must never appear in OS banner",
    readAtMs: 0, resolvedAtMs: 0, createdAtMs: 25, updatedAtMs: 25,
  };

  let agentItems: InboxItemDto[] = [historical];
  let agentSeq = 5;
  let agentSubscribes = 0;
  const shown: { id: string; title: string; body?: string | null }[] = [];
  const closedIds: string[] = [];
  const storageMap = new Map<string, string>();
  const markedRead: string[] = [];

  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos",
    clock: {},
    host: {},
    modules: {
      "nsh": {
        "Notifications.permission": async () => "granted",
        "Notifications.requestPermission": async () => "granted",
        "Notifications.show": async (opts: { id: string; title: string; body?: string | null }) => {
          shown.push(opts);
          return true;
        },
        "Notifications.close": async (id: string) => {
          closedIds.push(id);
        },
        "Storage.getItem": async (key: string) => storageMap.get(key) ?? null,
        "Storage.setItem": async (key: string, value: string) => { storageMap.set(key, value); },
      },
      "devcroft/native": {
        ...buildNativeMocks(state),
        "InboxHost.list": async ({ globalNotifications: global }: import("devcroft/native").InboxListInput) => global
          ? { items: [], unreadCount: 0, highWaterSeq: 5 }
          : { items: agentItems, unreadCount: agentItems.filter((i) => !i.readAtMs).length, highWaterSeq: agentSeq },
        "InboxHost.listAgentSessions": async () => ({
          sessions: [],
          attention: agentItems.filter((i) => i.sourceKind === "runtime_request" && !i.resolvedAtMs),
        }),
        "InboxHost.subscribe": async ({ globalNotifications: global }: import("devcroft/native").InboxSubscribeInput) => {
          if (!global) agentSubscribes++;
          return { close: () => {} };
        },
        "InboxHost.markRead": async ({ inboxItemId: id, read }: import("devcroft/native").InboxMarkReadInput) => {
          if (read) markedRead.push(id);
          agentItems = agentItems.map((i) => i.inboxItemId === id ? { ...i, readAtMs: read ? 50 : 0 } : i);
          return agentItems.find((i) => i.inboxItemId === id) ?? liveApproval;
        },
        "ContentHost.listArtifacts": async () => [],
    "ContentHost.listPullRequests": async () => [],
    "ContentHost.getPullRequest": async () => { throw new Error("PR not found"); },
    "ContentHost.syncPullRequests": async () => [],
    "ContentHost.setPullRequestWatched": async () => { throw new Error("PR not found"); },
    "ContentHost.addPullRequest": async () => { throw new Error("Not mocked"); },
    "ContentHost.discoverOpenPullRequests": async () => ({ pullRequests: [], viewerLogin: "" }),
    "ContentHost.listPrWatchRules": async () => [],
    "ContentHost.upsertPrWatchRule": async () => { throw new Error("Not mocked"); },
    "ContentHost.deletePrWatchRule": async () => false,
    "ContentHost.syncPrWatchRules": async () => ({ pullRequests: [], addedCount: 0, watchedCount: 0 }),
    "ContentHost.getPullRequestDiff": async () => ({ pullRequestId: "", baseOid: "", headOid: "", diffText: "", files: [] }),
    "ContentHost.listPullRequestComments": async () => [],
    "ContentHost.listPrDraftComments": async () => [],
    "ContentHost.upsertPrDraftComment": async () => { throw new Error("Not mocked"); },
    "ContentHost.discardPrDraftComment": async () => { throw new Error("Not mocked"); },
    "ContentHost.submitPrReview": async () => ({ drafts: [], githubReviewId: "", deduplicated: false }),
    "ContentHost.materializePrCheckout": async () => ({ checkoutPath: "", headOid: "", alreadyMaterialized: false }),
      },
    },
  });

  await app.waitFor("Architecture exploration");
  await app.waitUntil(() => agentSubscribes >= 1);
  // Historical snapshot rows must never trigger OS notifications.
  expect(shown).toHaveLength(0);

  // Closing the main window on macOS keeps the app alive in platform quit mode.
  expect(app.windowIds()).toEqual(["main"]);
  await app.window("main").pressClose();
  await app.waitUntil(() => app.windowIds().length === 0);
  expect(app.quit()).toBe(false);

  // Deliver a live actionable item while the window is closed.
  agentItems = [liveApproval, historical];
  agentSeq = 6;
  const liveEnvelope: EventEnvelopeDto = {
    seq: 6,
    scope: "inbox",
    kind: "inbox_item_upserted",
    payloadJson: inboxEventJson({ item: liveApproval, unreadCount: 2 }),
    resnapshotRequired: false,
  };
  await app.host.send("devcroft:inbox_event", liveEnvelope);
  await app.waitUntil(() => shown.length === 1);
  expect(shown[0].id).toBe("devcroft:inbox:inb-live-approval");
  expect(shown[0].title).toBe("Approval required");
  expect(shown[0].body).toContain("Inbox destination");
  expect(shown[0].body).not.toContain("SECRET_TOKEN_12345");

  // Replaying the same event or reconnecting after a host drop must not re-alert.
  await app.host.send("devcroft:inbox_event", liveEnvelope);
  await app.host.send("devcroft:inbox_error", { scope: "inbox", message: "Host temporarily unavailable" });
  await app.clock!.fastForward(1100);
  await app.waitUntil(() => agentSubscribes >= 2, { timeout: 3000 });
  expect(shown).toHaveLength(1);

  // Pressing the OS notification reopens the window, switches workspace, focuses the target, and marks it read.
  await app.host.send("devcroft:notification_press", { id: "devcroft:inbox:inb-live-approval" });
  await app.waitUntil(() => app.windowIds().includes("main"));
  await app.waitFor("id:inbox-conversation-target >> text:Run cargo test in api");
  expect(markedRead).toContain("inb-live-approval");
  expect(closedIds).toContain("devcroft:inbox:inb-live-approval");
});

test("keeps Agents and Global Inbox usable when OS notifications are denied", async () => {
  const state = createFixtureState();
  const prNotice: InboxItemDto = {
    inboxItemId: "inb-pr-denied", workspaceId: "ws-other", sessionId: "session-1", conversationId: "",
    sourceKind: "pull_request_check", sourceId: "pr-42", severity: "info",
    title: "PR checks updated", body: "Checks passed on main", readAtMs: 0, resolvedAtMs: 0,
    createdAtMs: 30, updatedAtMs: 30,
  };
  let globalItems: InboxItemDto[] = [];
  let globalSubscribes = 0;
  let showCalls = 0;

  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos",
    clock: {},
    host: {},
    modules: {
      "nsh": {
        "Notifications.permission": async () => "denied",
        "Notifications.requestPermission": async () => "denied",
        "Notifications.show": async () => { showCalls++; return false; },
        "Notifications.close": async () => {},
      },
      "devcroft/native": {
        ...buildNativeMocks(state),
        "InboxHost.list": async ({ globalNotifications: global }: import("devcroft/native").InboxListInput) => global
          ? { items: globalItems, unreadCount: globalItems.filter((i) => !i.readAtMs).length, highWaterSeq: 2 }
          : { items: [], unreadCount: 0, highWaterSeq: 2 },
        "InboxHost.listAgentSessions": async () => ({ sessions: [], attention: [] }),
        "InboxHost.subscribe": async ({ globalNotifications: global }: import("devcroft/native").InboxSubscribeInput) => {
          if (global) globalSubscribes++;
          return { close: () => {} };
        },
        "InboxHost.markRead": async ({ inboxItemId: id, read }: import("devcroft/native").InboxMarkReadInput) => {
          globalItems = globalItems.map((i) => i.inboxItemId === id ? { ...i, readAtMs: read ? 60 : 0 } : i);
          return globalItems[0] ?? prNotice;
        },
        "ContentHost.listArtifacts": async () => [],
    "ContentHost.listPullRequests": async () => [],
    "ContentHost.getPullRequest": async () => { throw new Error("PR not found"); },
    "ContentHost.syncPullRequests": async () => [],
    "ContentHost.setPullRequestWatched": async () => { throw new Error("PR not found"); },
    "ContentHost.addPullRequest": async () => { throw new Error("Not mocked"); },
    "ContentHost.discoverOpenPullRequests": async () => ({ pullRequests: [], viewerLogin: "" }),
    "ContentHost.listPrWatchRules": async () => [],
    "ContentHost.upsertPrWatchRule": async () => { throw new Error("Not mocked"); },
    "ContentHost.deletePrWatchRule": async () => false,
    "ContentHost.syncPrWatchRules": async () => ({ pullRequests: [], addedCount: 0, watchedCount: 0 }),
    "ContentHost.getPullRequestDiff": async () => ({ pullRequestId: "", baseOid: "", headOid: "", diffText: "", files: [] }),
    "ContentHost.listPullRequestComments": async () => [],
    "ContentHost.listPrDraftComments": async () => [],
    "ContentHost.upsertPrDraftComment": async () => { throw new Error("Not mocked"); },
    "ContentHost.discardPrDraftComment": async () => { throw new Error("Not mocked"); },
    "ContentHost.submitPrReview": async () => ({ drafts: [], githubReviewId: "", deduplicated: false }),
    "ContentHost.materializePrCheckout": async () => ({ checkoutPath: "", headOid: "", alreadyMaterialized: false }),
      },
    },
  });

  await app.waitFor("label:Inbox");
  await app.waitUntil(() => globalSubscribes >= 1);
  globalItems = [prNotice];
  await app.host.send("devcroft:inbox_event", {
    seq: 3,
    scope: "global-inbox",
    kind: "inbox_item_upserted",
    payloadJson: inboxEventJson({ item: prNotice, unreadCount: 1 }),
    resnapshotRequired: false,
  });

  await app.press("label:Inbox");
  await app.waitFor("PR checks updated");
  await app.waitFor("Desktop alerts are off in System Settings. In-app feeds stay active.");
  expect(showCalls).toBe(0);
});

test("usage refresh shows a spinner until the request succeeds or fails", async () => {
  let pending: Promise<void> | undefined;
  const app = await open("./App.tsx", {
    width: 1100, height: 760, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": {
      ...buildNativeMocks(createFixtureState()),
      "HostBridge.getUsageSummary": async () => {
        await pending;
        return [];
      },
    } },
  });

  await app.waitFor("Add rate limiting");
  await app.press("label:Usage & Limits");
  await app.waitFor("Updated just now");
  const spinner = "label:Refresh usage and limits >> label:Refreshing usage and limits";
  expect(app.shows(spinner)).toBe(false);
  for (const fail of [false, true]) {
    let finish!: () => void;
    pending = new Promise<void>((resolve, reject) => {
      finish = fail ? () => reject(new Error("offline")) : resolve;
    });
    await app.press("label:Refresh usage and limits");
    await app.waitFor(spinner);
    finish();
    await app.waitUntil(() => !app.shows(spinner));
    await app.waitFor(fail ? "Could not load usage: Error: offline" : "Updated just now");
  }
});

test("Codex Pro usage badge and details use only the weekly allowance", async () => {
  const now = Date.now();
  let plan = "prolite";
  let weeklyUsed = 3;
  const app = await open("./App.tsx", {
    width: 1100, height: 760, platform: "macos", clock: { time: now },
    modules: { "devcroft/native": {
      ...buildNativeMocks(createFixtureState()),
      "HostBridge.getUsageSummary": async () => [{
        providerInstanceId: "pi-codex-1", status: "observed", updatedAtMs: Date.now(),
        summaryJson: JSON.stringify({ plan, windows: [
          { durationMinutes: 300, usedPercent: 0, resetsAtMs: now + 3600_000 },
          { durationMinutes: 10080, usedPercent: weeklyUsed, resetsAtMs: now + 210_000 },
        ] }),
      }],
    } },
  });

  await app.waitFor("label:Usage & Limits >> text:97%");
  await app.setLifecycle("inactive");
  weeklyUsed = 4;
  await app.wait(60_000);
  expect(app.shows("label:Usage & Limits >> text:97%")).toBe(true);
  await app.setLifecycle("active");
  await app.waitFor("label:Usage & Limits >> text:96%");
  weeklyUsed = 3;
  await app.press("label:Usage & Limits");
  await app.waitFor("id:usage-limits-popover >> text:Weekly");
  await app.waitFor("id:usage-limits-popover >> text:97%");
  expect(app.shows("id:usage-limits-popover >> text:5 hours")).toBe(false);
  await app.keyboard.press("escape");
  await app.press("label:Settings");
  await app.press("label:Select profile Work");
  await app.press("label:Profile Usage");
  await app.waitFor("7-day limit");
  await app.waitFor("3% used");
  expect(app.shows("5-hour limit")).toBe(false);

  // The Usage tab keeps the store live even when its popover is closed.
  plan = "pro";
  weeklyUsed = 100;
  await app.wait(60_000);
  await app.waitFor("label:Usage & Limits >> text:0%");
  plan = "promax";
  weeklyUsed = 85;
  await app.wait(60_000);
  await app.waitFor("label:Usage & Limits >> text:15%");
  await app.press("label:Profile MCP");
  await app.waitUntil(() => !app.shows("7-day limit"));
  // The cached badge expires locally after leaving the Usage tab. Never fall back to the placeholder.
  await app.wait(60_000);
  expect(app.shows("label:Usage & Limits >> text:15%")).toBe(false);
  expect(app.shows("label:Usage & Limits >> text:100%")).toBe(false);
});

test("usage stays at the right of the dock when the sidebar collapses and refreshes automatically", async () => {
  const state = createFixtureState();
  const instances = state.profiles[0].providerInstances;
  instances[1] = { ...instances[0], providerInstanceId: "pi-claude", provider: "claude", displayName: "Claude" };
  instances.push({ ...instances[0], providerInstanceId: "pi-agy", provider: "antigravity", displayName: "Antigravity" });
  const badges = instances.map(instance => `id:usage-badge-${instance.providerInstanceId}`);
  let used = [0, 0, 0];
  const now = Date.now();
  const app = await open("./App.tsx", {
    width: 1440, height: 800, platform: "macos", clock: { time: now },
    modules: { "devcroft/native": {
      ...buildNativeMocks(state),
      "HostBridge.getUsageSummary": async () => instances.map(({ providerInstanceId }, index) => ({
        providerInstanceId, status: "observed", updatedAtMs: now,
        summaryJson: JSON.stringify({ windows: [{ durationMinutes: 300, usedPercent: used[index] }] }),
      })),
    } },
  });
  for (const selector of badges) await app.waitFor(`${selector} >> text:100%`);
  const dock = app.layout("id:navigation-status-bar")!;
  expect(dock.x).toBeGreaterThan(0);
  expect([dock.y, dock.x + dock.width, dock.height]).toEqual([768, 1440, 32]);
  expect(app.viewStyle("id:navigation-status-bar")?.borderWidths?.[0]).toBe(1);
  expect(app.shows("label:Refresh workspace usage")).toBe(false);
  const usage = app.layout("label:Usage & Limits")!;
  expect(usage.x + usage.width).toBe(dock.x + dock.width - 8);
  const remaining = app.spanStyle("label:Usage & Limits >> text:Remaining");
  for (const selector of badges) {
    const badge = app.layout(selector)!;
    expect(app.spanStyle(`${selector} >> text:100%`)).toEqual(remaining);
    expect(badge.height).toBeGreaterThanOrEqual(24);
    expect(badge.x + badge.width).toBeLessThanOrEqual(usage.x + usage.width);
    expect(Math.abs(badge.y + badge.height / 2 - dock.y - dock.height / 2)).toBeLessThanOrEqual(1);
  }
  await app.press("label:Hide sidebar");
  await app.waitFor("label:Show sidebar");
  const expanded = app.layout("id:navigation-status-bar")!;
  expect([expanded.x, expanded.width]).toEqual([0, 1440]);
  expect(app.layout("label:Usage & Limits")).toEqual(usage);
  await app.press("label:Open Command Palette");
  await app.waitFor("label:Search Command Palette");
  await app.keyboard.press("escape");
  used = [0, 80, 90];
  await app.wait(60_000);
  await app.waitFor("id:usage-badge-pi-claude >> text:20%");
  await app.waitFor("id:usage-badge-pi-agy >> text:10%");
  for (const selector of badges) expect(app.viewStyle(selector)?.backgroundColor).toBe(undefined);
  const colors = () => badges.map((selector, i) => app.spanStyle(`${selector} >> text:${100 - used[i]}%`).color);
  expect(colors()).toEqual(["#596170ff", "#995900ff", "#b42336ff"]);
  await app.setColorScheme("dark");
  expect(colors()).toEqual(["#ffffffad", "#eab854ff", "#f28b92ff"]);
  await app.press("id:usage-badge-pi-claude");
  await app.waitFor("id:usage-limits-popover");
});

test("the bottom dock follows both pane dividers and adapts to the center width", async () => {
  const app = await open("./App.tsx", {
    width: 1600, height: 900, platform: "macos", clock: {},
    modules: {
      "nsh": { "Storage.getItem": async (key: string) => key === "devcroft.nav.preset" ? "neovim" : null },
      "devcroft/native": buildNativeMocks(createFixtureState()),
    },
  });
  await app.waitFor("label:Session inspector");
  await app.waitFor("label:Open keyboard shortcuts");
  const shortcut = app.spanStyle("label:Open keyboard shortcuts >> text:Help");
  expect(app.spanStyle("label:Usage & Limits >> text:Remaining")).toEqual(shortcut);
  expect(app.spanStyle("id:usage-badge-pi-codex-1 >> text:—")).toEqual(shortcut);
  const checkDock = () => {
    const left = app.layout("id:workspace-sidebar")!;
    const right = app.layout("label:Session inspector")!;
    const dock = app.layout("id:navigation-status-bar")!;
    expect(Math.abs(dock.x - left.width)).toBeLessThanOrEqual(1);
    expect(Math.abs(dock.x + dock.width - right.x)).toBeLessThanOrEqual(1);
    expect(dock.y + dock.height).toBe(900);
    return dock.width;
  };
  const initial = checkDock();
  await app.drag("label:Resize sidebar", { x: 100, y: 0 });
  expect(checkDock()).toBeLessThan(initial);
  await app.drag("label:Resize session inspector", { x: -250, y: 0 });
  expect(checkDock()).toBeLessThan(720);
  expect(app.shows("label:Open keyboard shortcuts")).toBe(false);
  await app.setViewport(1300, 900);
  await app.press("label:Toggle session inspector");
  await app.waitFor("label:Session inspector");
  expect(checkDock()).toBeLessThan(456);
  await app.waitFor("label:Usage & Limits >> text:+1");
  await app.setViewport(1160, 900);
  expect(checkDock()).toBeLessThan(200);
  const mode = app.layout("label:Navigation mode: NORMAL")!;
  const usage = app.layout("label:Usage & Limits")!;
  expect(mode.x + mode.width).toBeLessThanOrEqual(usage.x);
  expect(app.shows("id:usage-badge-pi-codex-1")).toBe(true);
  await app.setViewport(1300, 900);
  await app.press("label:Toggle session inspector");
  await app.waitUntil(() => !app.shows("label:Session inspector"));
  const expanded = app.layout("id:navigation-status-bar")!;
  expect(expanded.x + expanded.width).toBe(1300);
  expect(app.shows("label:Usage & Limits >> text:+1")).toBe(false);
  expect(app.shows("label:Open keyboard shortcuts")).toBe(true);
});

test("usage dock caps accounts at three, keeps the active provider visible and clears old profiles", async () => {
  const state = createFixtureState();
  const work = state.profiles[0];
  const [codex, scripted] = work.providerInstances;
  work.providerInstances = [
    { ...codex, providerInstanceId: "pi-claude", provider: "claude", displayName: "Claude Work" },
    { ...codex, providerInstanceId: "pi-agy", provider: "antigravity", displayName: "Gemini Work", defaultModel: "gemini-4-neon" },
    scripted, codex,
  ];
  const personal = { ...work, profileId: "personal", name: "Personal",
    providerInstances: [{ ...codex, profileId: "personal", providerInstanceId: "pi-personal", displayName: "Codex Personal" }] };
  state.profiles.push(personal);
  const ws = state.workspaces[0];
  state.workspaces.push({ ...ws, summary: { ...ws.summary, workspaceId: "ws-2", profileId: personal.profileId,
    name: "Billing", activeSessionCount: 0 }, sessions: [] });

  const now = Date.now();
  const requests: string[] = [];
  let used = 41;
  const reading = (providerInstanceId: string, usedPercent: number, resetsAtMs = now + 90000, group?: string) => ({
    providerInstanceId, status: "observed", updatedAtMs: now,
    summaryJson: JSON.stringify({ windows: [{ group, durationMinutes: 300, usedPercent, resetsAtMs }] }),
  });
  const app = await open("./App.tsx", {
    width: 1440, height: 800, platform: "macos", clock: { time: now },
    modules: {
      "nsh": { "Storage.getItem": async (key: string) => key === "devcroft.ui.fontScale" ? "xlarge" : null },
      "devcroft/native": {
        ...buildNativeMocks(state),
        "HostBridge.getUsageSummary": async ({ profileId, providerInstanceId }: import("devcroft/native").AppGetUsageSummaryInput) => {
          requests.push(`${profileId}/${providerInstanceId}`);
          if (profileId === "personal") return [reading("pi-personal", 9)];
          return [reading("pi-claude", used, now + 5000), reading("pi-agy", 76, now + 10000, "Gemini Models"),
            reading("pi-codex-1", 37)];
        },
      },
    },
  });
  await app.waitFor("id:usage-badge-pi-claude >> text:59%");
  await app.waitFor("id:usage-badge-pi-codex-1 >> text:63%");
  await app.waitFor("id:usage-badge-pi-agy >> text:24%");
  await app.waitFor("label:Usage & Limits >> text:Remaining");
  await app.waitFor("label:Usage & Limits >> text:+1");
  expect(app.shows("id:usage-badge-pi-scripted-1")).toBe(false);
  expect(app.shows("id:usage-badge-pi-personal")).toBe(false);
  const footer = app.layout("id:navigation-status-bar")!;
  for (const id of ["pi-claude", "pi-agy", "pi-codex-1"]) {
    const badge = app.layout(`id:usage-badge-${id}`)!;
    expect(badge.width).toBeGreaterThan(14);
    expect(badge.x + badge.width).toBeLessThanOrEqual(footer.x + footer.width);
    expect(badge.y + badge.height).toBeLessThanOrEqual(footer.y + footer.height);
  }
  await app.setViewport(390, 800);
  await app.waitFor("label:Usage & Limits >> text:+3");
  expect(app.shows("id:usage-badge-pi-codex-1 >> text:63%")).toBe(true);
  const usage = app.layout("label:Usage & Limits")!;
  const palette = app.layout("label:Open Command Palette")!;
  expect(palette.x + palette.width).toBeLessThanOrEqual(usage.x);
  expect(usage.x + usage.width).toBe(382);
  requests.length = 0;
  used = 50;
  await app.press("label:Usage & Limits");
  await app.waitFor("id:usage-limits-popover >> text:50%");
  await app.waitFor("id:usage-limits-popover >> text:Scripted Local");
  expect(requests.sort()).toEqual(["personal/", "prof-work/"]);
  await app.keyboard.press("escape");
  await app.setViewport(1440, 800);
  await app.waitFor("id:usage-badge-pi-claude >> text:50%");
  await app.wait(5100);
  await app.waitFor("id:usage-badge-pi-claude >> text:—");
  expect(app.shows("id:usage-badge-pi-agy >> text:24%")).toBe(true);
  await app.wait(5100);
  await app.waitFor("id:usage-badge-pi-agy >> text:—");
  await app.press("label:Workspace");
  await app.press("label:Billing");
  await app.waitFor("id:usage-badge-pi-personal >> text:91%");
  expect(app.shows("id:usage-badge-pi-codex-1")).toBe(false);
  expect(app.shows("id:usage-badge-pi-claude")).toBe(false);
});

test("usage polls all providers in the workspace profile and expands to all profiles while open", async () => {
  const state = createFixtureState();
  state.profiles.push({ ...state.profiles[0], profileId: "prof-other", name: "Personal", providerInstances: [] });
  const now = Date.now();
  let fiveHourUsedPercent = 42;
  let observedUsed = 42;
  const requests: string[] = [];
  const app = await open("./App.tsx", {
    width: 1100, height: 760, platform: "macos",
    clock: { time: now },
    modules: { "devcroft/native": {
      ...buildNativeMocks(state),
      "HostBridge.getUsageSummary": async ({ profileId, providerInstanceId, refreshCodex }: import("devcroft/native").AppGetUsageSummaryInput) => {
        requests.push(`${profileId}/${providerInstanceId}`);
        if (profileId === "prof-other") return [];
        expect(profileId).toBe("prof-work");
        if (refreshCodex) observedUsed = fiveHourUsedPercent;
        return [
          {
            providerInstanceId: "pi-codex-1", status: "observed", updatedAtMs: Date.now(),
            summaryJson: JSON.stringify({ plan: "Codex Team", bankedResets: {
              availableCount: 4, expirationsMs: [now - 1000, now + 95_000, null],
            }, windows: [
              { group: "Gemini Models", durationMinutes: 300, usedPercent: 27, resetsAtMs: now + 150_000 },
              { group: "Claude and GPT models", durationMinutes: 300, usedPercent: 81, resetsAtMs: now + 150_000 },
              { durationMinutes: 300, usedPercent: observedUsed, resetsAtMs: now + 95_000 },
              { durationMinutes: 10080, usedPercent: 30, resetsAtMs: now + 150_000 },
            ] }),
          },
          {
            providerInstanceId: "pi-scripted-1", status: "observed", updatedAtMs: Date.now(),
            summaryJson: JSON.stringify({ windows: [
              { durationMinutes: 300, usedPercent: null, resetsAtMs: now + 150_000 },
              { durationMinutes: 10080, usedPercent: 100, resetsAtMs: now - 60_000 },
            ] }),
          },
        ];
      },
    } },
  });

  await app.waitFor("Add rate limiting");
  await app.waitFor("label:Usage & Limits >> text:58%");
  requests.length = 0;
  fiveHourUsedPercent = 35;
  await app.wait(60_000);
  await app.waitFor("label:Usage & Limits >> text:65%");
  expect(requests).toEqual(["prof-work/"]);
  requests.length = 0;
  await app.press("label:Usage & Limits");
  await app.waitFor("Updated just now");
  expect(requests.sort()).toEqual(["prof-other/", "prof-work/"]);
  await app.waitFor("id:usage-limits-popover");
  await app.waitFor("Codex Team");
  await app.waitFor("id:usage-limits-popover >> text:Remaining");
  await app.waitFor("id:usage-limits-popover >> text:Current");
  await app.waitFor("id:usage-limits-popover >> text:Active");
  await app.waitFor("3 banked resets");
  await app.waitFor("No expiration");
  await app.waitFor("Expiration unavailable");
  const expiry = new Date(now + 95_000);
  const date = expiry.toLocaleDateString("en-US", { month: "short", day: "numeric", year: "numeric" });
  const clock = [expiry.getHours(), expiry.getMinutes()].map((part) => String(part).padStart(2, "0")).join(":");
  await app.waitFor(`Expires ${date} · ${clock}`);
  await app.waitFor("Gemini Models");
  await app.waitFor("id:usage-limits-popover >> text:73%");
  await app.waitFor("Claude and GPT models");
  await app.waitFor("id:usage-limits-popover >> text:19%");
  await app.waitFor("id:usage-limits-popover >> text:65%");
  await app.waitFor("id:usage-limits-popover >> text:70%");
  await app.waitFor("No usage yet");

  // Inactive profile starts collapsed and supports keyboard (j/l/h) + click disclosure.
  await app.waitFor("label:Toggle Personal profile usage");
  expect(app.shows("No provider instances configured.")).toBe(false);
  await app.keyboard.press("j");
  await app.keyboard.press("l");
  await app.waitFor("No provider instances configured.");
  await app.keyboard.press("h");
  await app.waitUntil(() => !app.shows("No provider instances configured."));
  await app.press("label:Toggle Personal profile usage");
  await app.waitFor("No provider instances configured.");

  fiveHourUsedPercent = 100;
  await app.press("label:Refresh usage and limits");
  await app.waitFor("id:usage-limits-popover >> text:0%");
  await app.waitFor("label:Usage & Limits >> text:0%");
  await app.wait(60_000);
  await app.waitUntil(() => !app.shows("id:usage-limits-popover >> text:0%"));
  await app.waitFor("2 banked resets");
  expect(app.shows("label:Usage & Limits >> text:0%")).toBe(false);
  expect(app.shows("label:Usage & Limits >> text:70%")).toBe(false);
  expect(app.shows("id:usage-limits-popover >> text:70%")).toBe(true);
  await app.setLifecycle("inactive");
  fiveHourUsedPercent = 5;
  await app.wait(60_000);
  expect(observedUsed).toBe(100);
  await app.setLifecycle("active");
  await app.waitUntil(() => observedUsed === 5);
  await app.waitFor("Updated just now");

  requests.length = 0;
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("id:usage-limits-popover"));
  expect(requests).toEqual([]);
  await app.wait(60_000);
  expect(requests).toEqual(["prof-work/"]);
});

test("provider cache lifetime saves custom minutes and Off independently, and Auto removes the override", async () => {
  const { app, state } = await openColdSession();
  await app.waitFor("id:cold-wake");
  await app.press("label:Settings");
  await app.press("label:Profiles & Providers");
  await app.waitFor("label:Provider cache lifetime 1");
  await app.press("label:Provider cache lifetime 1");
  await app.press("Off");
  await app.press("label:Provider cache lifetime 2");
  await app.press("Custom minutes");
  await app.press("label:Save Profile");
  await app.waitFor("Enter a cache lifetime between 1 and 35791 whole minutes.");
  expect(state.calls.some((call) => call.name === "HostBridge.upsertProfile")).toBe(false);
  await app.type("label:Provider cache minutes 2", "45");
  // Simulate the host returning no estimate after disabling the active provider.
  delete state.conversations["conv-session-1"].coldWake;
  await app.press("label:Save Profile");
  const config = (index: number) => JSON.parse(state.profiles[0].providerInstances[index].configJson);
  await app.waitUntil(() => config(0).cache_ttl_minutes === 0);
  expect(config(1).cache_ttl_minutes).toBe(45);
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("id:cold-wake"));
  await app.press("label:Settings");
  await app.press("label:Profiles & Providers");
  await app.waitFor("label:Provider cache minutes 2");
  expect(app.value("label:Provider cache minutes 2")).toBe("45");
  await app.press("label:Provider cache lifetime 1");
  await app.press("1 hour");
  await app.press("label:Provider cache lifetime 2");
  await app.press("Auto");
  await app.press("label:Save Profile");
  await app.waitUntil(() => config(0).cache_ttl_minutes === 60);
  expect(config(1).cache_ttl_minutes).toBe(undefined);
});

test("provider cache lifetime preserves other settings at large font size", async () => {
  const state = createFixtureState();
  state.profiles[0].providerInstances[0].configJson = JSON.stringify({
    cache_ttl_minutes: 90, approval_policy: "never", network_access: true, extra: { enabled: true },
  });
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos",
    modules: {
      "devcroft/native": buildNativeMocks(state),
      "nsh": { "Storage.getItem": async (key: string) => key === "devcroft.ui.fontScale" ? "xlarge" : null },
    },
  });
  await app.waitFor("Add rate limiting");
  await app.press("label:Settings");
  await app.press("label:Profiles & Providers");
  await app.waitFor("label:Provider cache minutes 1");
  expect(app.value("label:Provider cache minutes 1")).toBe("90");
  await app.press("label:Provider cache lifetime 1");
  await app.press("5 minutes");
  expect(app.shows("label:Provider cache minutes 1")).toBe(false);
  await app.press("label:Save Profile");
  await app.waitUntil(() => state.calls.some((call) => call.name === "HostBridge.upsertProfile"));
  expect(JSON.parse(state.profiles[0].providerInstances[0].configJson)).toEqual({
    cache_ttl_minutes: 5, approval_policy: "never", network_access: true, extra: { enabled: true },
  });
});

test("cold wake requires a large context and strictly exceeds the provider idle estimate", () => {
  const wake = {
    lastActivityAtMs: 1000, lastContextUsedTokens: 50_000, lastContextCapacityTokens: 200_000,
    cacheTtlMs: 300_000, cacheLikelyExpired: false,
  };
  expect(isColdWake(wake, 301_000)).toBe(false);
  expect(isColdWake(wake, 301_001)).toBe(true);
  expect(isColdWake({ ...wake, cacheTtlMs: 3_600_000 }, 301_001)).toBe(false);
  expect(isColdWake({ ...wake, cacheTtlMs: 7_200_000 }, 3_601_001)).toBe(false);
  expect(isColdWake({ ...wake, lastContextUsedTokens: 49_999, cacheLikelyExpired: true }, 301_001)).toBe(false);
});

async function openColdSession(idle = 7_200_000, fail = false, milestone = "", cacheTtlMs = 3_600_000) {
  const state = createFixtureState();
  const conversation = state.conversations["conv-session-1"];
  const now = Date.now();
  conversation.warmCompactionMilestone = milestone;
  conversation.coldWake = {
    lastActivityAtMs: now - idle, lastContextUsedTokens: 142_000, lastContextCapacityTokens: 200_000,
    cacheTtlMs, cacheLikelyExpired: idle > cacheTtlMs,
  };
  conversation.summary.activeAttemptStatus = conversation.attempts[0].status = "completed";
  conversation.workRequests[0].status = "completed";
  conversation.pendingRequests = [];
  conversation.summary.pendingRequestCount = 0;
  const app = await open("./App.tsx", {
    width: 1100, height: 760, platform: "macos", clock: { time: now }, host: {},
    modules: { "devcroft/native": {
      ...buildNativeMocks(state),
      "ThreadHost.rolloverConversationContext": async ({ conversationId }: import("devcroft/native").ThreadRolloverInput) => {
        expect(conversationId).toBe("conv-session-1");
        state.calls.push({ name: "rollover", args: [conversationId] });
        if (fail) throw new Error("Handoff unavailable");
        delete conversation.coldWake;
      },
    } },
  });
  await app.waitFor("label:Message");
  const actions = () => state.calls.filter((c) => ["rollover", "ThreadHost.enqueueWork"].includes(c.name)).map((c) => c.name);
  return { app, actions, state };
}

test("a warm milestone compacts in one click without sending the draft", async () => {
  const { app, state } = await openColdSession(1000, false, "Task #12 completed");
  await app.waitFor("Task #12 completed · ~142k tokens in context");
  await app.type("label:Message", "Keep this draft");
  await app.press("label:Compact while cache is warm");
  const request = () => state.calls.find((c) => c.name === "ThreadHost.enqueueWork");
  await app.waitUntil(() => !!request());
  expect(request()!.args[8]).toBe("/compact");
  expect(app.value("label:Message")).toBe("Keep this draft");
});

test("a child batch suggestion disappears at cache expiry", async () => {
  const { app } = await openColdSession(3_595_000, false, "Child batch settled");
  await app.waitFor("label:Compact while cache is warm");
  await app.clock!.fastForward(6000);
  await app.waitFor("id:cold-wake");
  expect(app.shows("label:Compact while cache is warm")).toBe(false);
});

test("cold wake appears as an open session expires and Resume Full Context keeps the draft", async () => {
  const { app, actions } = await openColdSession(3_595_000);
  expect(app.shows("id:cold-wake")).toBe(false);
  await app.clock!.fastForward(6000);
  await app.waitFor("id:cold-wake");
  await app.type("label:Message", "fix the typo");
  await app.press("label:Resume Full Context");
  expect(app.shows("id:cold-wake")).toBe(false);
  expect(app.value("label:Message")).toBe("fix the typo");
  expect(actions()).toEqual([]);
  await app.press("label:Send message");
  await app.waitUntil(() => actions().length > 0);
  expect(actions()).toEqual(["ThreadHost.enqueueWork"]);
});

test("cold wake handoff rolls over without sending the draft", async () => {
  const { app, actions } = await openColdSession();
  await app.waitFor("label:Continue Fresh with Handoff");
  await app.type("label:Message", "fix the typo");
  await app.press("label:Continue Fresh with Handoff");
  await app.waitUntil(() => actions().length > 0 && !app.shows("id:cold-wake"));
  expect(app.value("label:Message")).toBe("fix the typo");
  expect(actions()).toEqual(["rollover"]);
});

test("cold wake automatic rollover waits for both expiry and an hour idle", async () => {
  const { app } = await openColdSession(600_000, false, "", 300_000);
  await app.press("label:Settings");
  await app.press("label:Settings for cluster-platform");
  await app.waitFor("label:Automatic context rollover");
  await app.press("label:Automatic context rollover");
  await app.keyboard.press("escape");
  await app.waitFor("Cache likely expired · ~142k tokens in context. Resuming may re-bill the full context.");
  await app.clock!.fastForward(3_000_001);
  await app.waitFor("Cache likely expired · ~142k tokens in context. Sending will start fresh with a handoff.");
});

test("cold wake Resume Full Context overrides workspace automation for the current wake", async () => {
  const { app, actions } = await openColdSession();
  await app.press("label:Settings");
  await app.press("label:Settings for cluster-platform");
  await app.waitFor("label:Automatic context rollover");
  await app.press("label:Automatic context rollover");
  await app.keyboard.press("escape");
  await app.press("label:Resume Full Context");
  await app.type("label:Message", "keep this context");
  await app.press("label:Send message");
  await app.waitUntil(() => actions().length > 0);
  expect(actions()).toEqual(["ThreadHost.enqueueWork"]);
});

for (const fail of [false, true]) {
  test(`cold wake workspace opt-in ${fail ? "keeps the draft on failure" : "rolls over before sending"}`, async () => {
    const { app, actions } = await openColdSession(7_200_000, fail);
    await app.press("label:Settings");
    await app.press("label:Settings for cluster-platform");
    await app.waitFor("label:Automatic context rollover");
    await app.press("label:Automatic context rollover");
    await app.keyboard.press("escape");
    await app.type("label:Message", "fix the typo");
    await app.press("label:Send message");
    if (fail) {
      await app.waitUntil(() => actions().length > 0 && app.shows("id:cold-wake"));
      expect(app.value("label:Message")).toBe("fix the typo");
      expect(actions()).toEqual(["rollover"]);
    } else {
      await app.waitUntil(() => actions().length === 2);
      expect(actions()).toEqual(["rollover", "ThreadHost.enqueueWork"]);
    }
  });
}

test("rollover keeps earlier messages and exposes the handoff before submitting a prompt", async () => {
  const handoff = "## Goal\n\nPreserve **local changes**. 🌱";
  const state = createFixtureState();
  const conversation = state.conversations["conv-session-1"];
  conversation.attempts[0].usageJson = JSON.stringify({ context: { usedTokens: 32_000, capacityTokens: 100_000 } });
  conversation.summary.activeAttemptStatus = conversation.attempts[0].status = "completed";
  conversation.workRequests[0].status = "completed";
  conversation.pendingRequests = [];
  conversation.summary.pendingRequestCount = 0;
  const app = await open("./App.tsx", {
    width: 1100, height: 760, platform: "macos", clock: { time: Date.now() }, host: {},
    modules: { "devcroft/native": {
      ...buildNativeMocks(state),
      "ThreadHost.rolloverConversationContext": async ({ conversationId }: import("devcroft/native").ThreadRolloverInput) => {
        expect(conversationId).toBe("conv-session-1");
        conversation.items.push({
          ...conversation.items[0], itemId: "checkpoint", itemSeq: 3, role: "system",
          kind: "context_checkpoint", attemptId: "", createdAtMs: Date.now(), content: "Context rolled over into fresh handoff",
          metadataJson: JSON.stringify({ handoff, source: "deterministic", chars: Array.from(handoff).length }),
        });
        conversation.summary.revision++;
      },
    } },
  });
  await app.waitFor("label:Message");
  await app.waitFor("id:composer-context-trigger");
  await app.type("label:Message", "/rollover");
  await app.press("label:Send message");
  await app.waitFor("id:context-checkpoint");
  expect(app.shows("id:composer-context-trigger")).toBe(false);
  const title = "Context rolled over into fresh handoff";
  await app.waitFor(`${title} · ${Array.from(handoff).length} chars`);
  expect(app.shows("Preserve local changes. 🌱")).toBe(false);
  expect(app.shows("label:Copy handoff")).toBe(false);
  await app.press(`label:Show handoff: ${title}`);
  await app.waitFor("Deterministic summary");
  await app.waitFor("Preserve local changes. 🌱");
  await app.press("label:Copy handoff");
  await app.waitUntil(() => app.clipboard() === handoff);
  await app.press(`label:Hide handoff: ${title}`);
  expect(app.shows("Preserve local changes. 🌱")).toBe(false);
  expect(app.shows("id:user-bubble-item-1")).toBe(true);
  expect(state.calls.some(({ name }) => name === "ThreadHost.enqueueWork")).toBe(false);
  expect(app.value("label:Message")).toBe("");
});

test("provider switch handoff expands independently and copies the exact checkpoint and delta", async () => {
  for (const scale of ["small", "xlarge"]) {
    const state = createFixtureState();
    const conversation = state.conversations["conv-session-1"];
    const summary = "## Checkpoint goal\n\nPreserve work";
    const handoff = `${summary}\n\nSince checkpoint:\n[user]: **Keep the branch**\n\n${"More context. ".repeat(130)}`;
    conversation.items.push({
      ...conversation.items[0], itemId: "older", itemSeq: 3, role: "system", kind: "context_checkpoint",
      attemptId: "", content: "Earlier checkpoint", metadataJson: JSON.stringify({ handoff: summary, source: "deterministic",
        requested_model: "", fallback_reason: "Local summary timed out" }),
    }, {
      ...conversation.items[0], itemId: "delivery", itemSeq: 4, role: "system", kind: "context_handoff",
      attemptId: "att-1", content: "Handed off to Codex",
      metadataJson: JSON.stringify({ handoff, reason: "provider_switch", chars: handoff.length }),
    });
    const app = await open("./App.tsx", {
      width: 1280, height: 900, platform: "macos",
      modules: {
        "devcroft/native": buildNativeMocks(state),
        "nsh": { "Storage.getItem": async (key: string) => key === "devcroft.ui.fontScale" ? scale : null },
      },
    });
    await app.waitFor("Handed off to Codex · ~1.9k chars");
    expect(app.shows("Checkpoint goal")).toBe(false);
    await app.press("label:Show handoff: Handed off to Codex");
    await app.waitFor("Provider changed");
    await app.waitFor("Checkpoint goal");
    await app.waitFor("Since checkpoint: [user]: Keep the branch");
    await app.press("label:Copy handoff");
    await app.waitUntil(() => app.clipboard() === handoff);
    await app.press("label:Hide handoff: Handed off to Codex");
    expect(app.shows("Since checkpoint: [user]: Keep the branch")).toBe(false);
    await app.press("label:Show handoff: Earlier checkpoint");
    await app.waitFor("Deterministic · Local Ollama · Local summary timed out");
    await app.waitFor("Checkpoint goal");
    expect(app.shows("Since checkpoint: [user]: Keep the branch")).toBe(false);
    await app.press("label:Copy handoff");
    await app.waitUntil(() => app.clipboard() === summary);
  }
});

test("assistant response metadata shows compact token counts, context popover, and /compact preserves drafts", async () => {
  const state = createFixtureState();
  const conversation = state.conversations["conv-session-1"];
  const attempt = conversation.attempts[0];
  const turn = { inputTokens: 16_200, outputTokens: 5_000, cachedReadTokens: 15_000, cachedWriteTokens: 0, thinkingTokens: 800 };
  attempt.usageJson = JSON.stringify({
    context: { usedTokens: 32_000, capacityTokens: 100_000, estimated: true },
    turn,
  });
  const app = await open("./App.tsx", {
    width: 1100, height: 760, platform: "macos", clock: { time: Date.now() }, host: {},
    modules: { "devcroft/native": {
      ...buildNativeMocks(state),
      "HostBridge.getUsageSummary": async () => [{
        providerInstanceId: conversation.summary.providerInstanceId,
        status: "observed",
        updatedAtMs: Date.now(),
        summaryJson: JSON.stringify({ windows: [
          { durationMinutes: 300, usedPercent: 30, resetsAtMs: null },
          { durationMinutes: 10080, usedPercent: 12, resetsAtMs: null },
        ] }),
      }],
    } },
  });

  await app.waitFor("gpt-6.2-sol · High");
  await app.waitFor("label:Turn token usage");
  await app.waitFor("31.2k in");
  await app.waitFor("5k out");
  await app.waitFor("48% cached");
  expect(app.shows("Turn Usage")).toBe(false);
  await app.press("label:Turn token usage");
  for (const label of ["Turn Usage", "Input (uncached)", "16,200", "Cache read", "15,000", "Output", "5,000", "Reasoning", "800", "Total tokens", "37,000"]) {
    await app.waitFor(label);
  }
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("Turn Usage"));

  const composer = app.layout("id:conversation-composer")!;
  await app.waitFor("id:composer-context-trigger");
  await app.waitFor("32%");
  const ctxTrigger = app.layout("id:composer-context-trigger")!;
  expect(ctxTrigger.y).toBeGreaterThanOrEqual(composer.y);
  expect(ctxTrigger.y + ctxTrigger.height).toBeLessThanOrEqual(composer.y + composer.height);
  await app.press("id:composer-context-trigger");
  await app.waitFor("Context Window");
  await app.waitFor("≈32k / 100k (32%)");
  await app.waitFor("Remaining headroom");
  await app.waitFor("68k");
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("Context Window"));

  // Compact via /compact and via Context popover preserves unrelated draft text.
  const requests = () => state.calls.filter(({ name }) => name === "ThreadHost.enqueueWork");
  await app.type("label:Message", "/compact");
  await app.press("label:Send message");
  await app.waitUntil(() => requests().length === 1);
  expect(app.value("label:Message")).toBe("");
  await app.type("label:Message", "Keep this draft");
  await app.press("id:composer-context-trigger");
  await app.press("label:Compact session context");
  await app.waitUntil(() => requests().length === 2);
  expect(app.value("label:Message")).toBe("Keep this draft");
  for (const { args } of requests()) {
    expect(args[3]).toBe("conv-session-1");
    expect(args[8]).toBe("/compact");
    expect(args[10]).toBe("[]");
  }

  const context = { usedTokens: 40_000, capacityTokens: 100_000, estimated: true };
  attempt.usageJson = JSON.stringify({ context, turn });
  await app.host.send("devcroft:event", {
    seq: 0,
    scope: "conversation:conv-session-1",
    kind: "attempt_context_updated",
    payloadJson: JSON.stringify({
      conversation_id: "conv-session-1",
      attempt_id: attempt.attemptId,
      context,
    }),
    resnapshotRequired: false,
  });
  await app.waitFor("40%");

  conversation.workRequests.push({
    ...conversation.workRequests[0],
    requestId: "req-without-usage",
    effort: "low",
  });
  conversation.attempts.push({
    ...attempt,
    requestId: "req-without-usage",
    attemptId: "att-without-usage",
    nativeTurnId: "turn-without-usage",
    status: "completed",
    completedAtMs: Date.now(),
    usageJson: null,
  });
  conversation.items.push({
    ...conversation.items[1],
    itemId: "item-without-usage",
    attemptId: "att-without-usage",
    itemSeq: 3,
    content: "A follow-up without usage data.",
  });
  await app.host.send("devcroft:event", {
    seq: 11,
    scope: "conversation:conv-session-1",
    kind: "attempt_settled",
    payloadJson: JSON.stringify({ conversation_id: "conv-session-1", session_id: "session-1", status: "completed" }),
    resnapshotRequired: false,
  });
  await app.waitFor("A follow-up without usage data.");
  await app.waitFor("gpt-6.2-sol · Low");
  expect(app.shows("gpt-6.2-sol · High")).toBe(true);
  await app.waitFor("40%");
  expect(app.shows("31.2k in")).toBe(true);

  await app.press("label:Architecture exploration");
  await app.waitFor("Where should rate limiting live?");
  expect(app.shows("id:composer-context-trigger")).toBe(false);
  expect(app.shows("label:Turn token usage")).toBe(false);

  // Compact conversation appearance toggle does not send extra compact requests.
  await app.press("label:Settings");
  await app.press("label:Appearance");
  const toggle = "label:Compact conversation view";
  await app.waitFor(toggle);
  await app.press(toggle);
  expect(app.accessibility(toggle)?.checked).toBe("true");
  await app.press(toggle);
  expect(app.accessibility(toggle)?.checked).toBe("false");
  expect(requests().length).toBe(2);
});

test("Milestone 4.1 Settings shows account usage and unavailable readings", async () => {
  const state = createFixtureState();
  const profile = state.profiles[0];
  profile.providerInstances.push({
    ...profile.providerInstances[0], provider: "antigravity",
    providerInstanceId: "pi-agy", displayName: "Antigravity Work",
  });
  let usedPercent = 42;
  const app = await open("./App.tsx", {
    width: 1100, height: 760, platform: "macos", clock: { time: Date.now() }, host: {},
    modules: { "devcroft/native": {
      ...buildNativeMocks(state),
      "HostBridge.getUsageSummary": async ({ profileId }: import("devcroft/native").AppGetUsageSummaryInput) => {
        expect(profileId).toBe("prof-work");
        return [
          {
            providerInstanceId: "pi-codex-1", status: "observed", updatedAtMs: Date.now(),
            summaryJson: JSON.stringify({
              plan: "plus",
              windows: [{ durationMinutes: 300, usedPercent, resetsAtMs: Date.now() + 3600_000 }],
              turn: { inputTokens: 20, outputTokens: 5, totalTokens: 25, costUsd: null },
            }),
          },
          {
            providerInstanceId: "pi-agy", status: "observed", updatedAtMs: Date.now(),
            summaryJson: JSON.stringify({
              plan: "Google AI Pro", context: { usedTokens: 120, capacityTokens: 200 },
            }),
          },
          { providerInstanceId: "pi-scripted-1", status: "unavailable", updatedAtMs: 0, summaryJson: "" },
        ];
      },
    } },
  });
  await app.waitFor("label:Workspace");
  await app.press("label:Settings");
  await app.press("label:Select profile Work");
  await app.waitFor("label:Profile Name");
  expect(app.shows("label:Provider Usage")).toBe(false);
  await app.press("label:Profile Usage");
  await app.waitFor("42% used");
  await app.waitFor("25 total tokens");
  await app.waitFor("Subscription quota unavailable.");
  await app.waitFor("Context · 120 / 200 tokens");
  await app.waitFor("Usage reporting unavailable.");
  usedPercent = 43;
  await app.press("label:Refresh provider usage");
  await app.waitFor("43% used");
  await app.keyboard.press("escape");
  await app.waitFor("label:Usage & Limits >> text:57%");
});

test("Wiki opens full-text matches, retains raw source, and resolves stale saves against the disk hash", async () => {
  const state = createFixtureState();
  const summary: WikiSummaryDto = { slug: "guide/install", title: "Install", tags: ["setup"] };
  const original = "---\ntitle: Install\ntags: [setup]\ncustom: keep\n---\nUse the quartz connector.\n";
  const disk = { summary, source: original.replace("quartz", "opal"), markdown: "Use the opal connector.\n", contentSha256: "disk-hash", backlinks: [] };
  let page: WikiEntryDto = { summary, source: original, markdown: "Use the quartz connector.\n", contentSha256: "loaded-hash", backlinks: [] };
  const app = await open("./App.tsx", {
    width: 1100, height: 760, platform: "macos", clock: { time: Date.now() }, host: {},
    modules: { "devcroft/native": {
      ...buildNativeMocks(state),
      "WikiHost.list": async () => [summary],
      "WikiHost.search": async (query: string) => query.startsWith("quar") ? [summary] : [],
      "WikiHost.get": async (slug: string) => slug === summary.slug ? page : null,
      "WikiHost.inspect": async (_slug: string, source: string, draft: { markdown: string } | null) => ({
        ...page,
        source: draft ? source.slice(0, source.lastIndexOf("---") + 4) + draft.markdown : source,
      }),
      "WikiHost.save": async (commandId: string, slug: string, source: string, expected: string) => {
        state.calls.push({ name: "WikiHost.save", args: [commandId, slug, source, expected] });
        if (expected !== "disk-hash") return { commitOid: "", conflict: true, entry: disk };
        page = { ...page, source, contentSha256: "saved-hash" };
        return { commitOid: "saved", conflict: false, entry: page };
      },
      "WikiHost.history": async () => [{
        commitOid: "aabbccddeeff", committedAtMs: 1, change: "edited", authorKind: "agent",
        provider: "codex", workspaceId: "ws-1", sessionId: "", conversationId: "wiki-thread", attemptId: "wiki-attempt", revertsOid: "",
      }],
      "WikiHost.diff": async () => ({ oldSource: original, newSource: page.source }),
    } },
  });

  await app.keyboard.press("mod+k");
  await app.type("label:Search Command Palette", "quartz");
  await app.waitFor("WIKI PAGES");
  await app.press("label:Install");
  await app.waitFor("label:Wiki rich editor");
  const row = app.layout("label:Install")!;
  const title = app.layout("id:wiki-label-entry:guide/install")!;
  expect(Math.abs(title.y + title.height / 2 - (row.y + row.height / 2))).toBeLessThan(1);
  await app.press("Raw Markdown");
  const raw = "label:Wiki raw Markdown";
  await app.waitFor(raw);
  expect(app.value(raw)).toBe(original);
  await app.type(raw, "Changed");
  expect(String(app.value(raw)).includes("Changed")).toBe(true);
  await app.wait(1000);
  await app.waitFor("Wiki entry changed on disk");
  await app.press("Compare");
  await app.press("Force Save");
  await app.waitFor("Saved");
  const saves = state.calls.filter((call) => call.name === "WikiHost.save");
  expect(saves.map((call) => call.args[3])).toEqual(["loaded-hash", "disk-hash"]);
  expect(String(saves[1].args[2]).includes("custom: keep")).toBe(true);
  expect(String(saves[1].args[2]).includes("Changed")).toBe(true);

  await app.press("History");
  await app.waitFor("edited · aabbccdd");
  await app.press("edited · aabbccdd");
  await app.waitFor("Restore Version");
  await app.waitFor("Undo Change");
});

test("Wiki link conversion preserves literal code and rejects unsafe slugs", () => {
  const input = [
    "[[guides/setup]] and [notes](devcroft:wiki/notes)",
    "`[[literal]]` and \\[[escaped]] and [[../unsafe]]",
    "```md", "[[fenced]]", "```",
  ].join("\n");
  expect(renderWikiLinks(input)).toBe(input.replace("[[guides/setup]]", "[guides/setup](devcroft:wiki/guides/setup)"));
  expect(wikiLinkTarget("devcroft:wiki/guides/setup")).toBe("guides/setup");
  expect(wikiLinkTarget("devcroft:wiki/../secret")).toBe(undefined);
});

test("General Chat isolates unsent drafts by profile and keeps the workspace out of the composer", async () => {
  const state = createFixtureState();
  state.profiles.push({ ...state.profiles[0], profileId: "prof-personal", name: "Personal" });
  const app = await open("./App.tsx", {
    width: 1280, height: 800, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });
  await app.waitFor("Add rate limiting");
  await app.press("label:Workspace");
  await app.press("label:General");
  await app.press("label:New General Chat");
  await app.type("label:Message", "Work draft");
  await app.press("label:Chat profile");
  await app.press("Personal");
  await app.press("label:New General Chat");
  expect(app.value("label:Message")).toBe("");
  await app.type("label:Message", "Personal draft");
  await app.press("label:Chat profile");
  await app.press("Work");
  await app.press("label:New General Chat");
  expect(app.value("label:Message")).toBe("Work draft");
  expect(state.calls.some((call) => call.name === "ThreadHost.createConversation")).toBe(false);
});

test("General owns the switcher, global terminal and last section independently of the loaded workspace", async () => {
  const state = createFixtureState();
  const app = await open("./App.tsx", {
    width: 1600, height: 900, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": { ...buildNativeMocks(state), "WikiHost.list": async () => [] } },
  });
  await app.waitFor("Add rate limiting");
  await app.waitFor("devcroft/session-1");
  await app.press("label:Workspace Tasks");
  await app.waitFor("label:Search tasks");
  await app.press("label:Workspace");
  await app.press("label:General");
  await app.waitFor("label:Chat profile");
  expect(app.shows("devcroft/session-1")).toBe(false);
  await app.waitUntil(() => !app.shows("cluster-platform"));
  await app.press("label:Knowledge Wiki");
  await app.waitFor("label:Search Wiki");
  expect(app.shows("label:Chat profile")).toBe(false);
  await app.press("label:Open terminal");
  await app.waitFor("label:Workspace terminal tab global-1");
  expect(state.terminals[0].workspaceId).toBe("");
  await app.press("label:Hide terminal");
  await app.press("label:New Wiki Entry");
  await app.waitFor("label:Wiki inspector");
  await app.type("label:Wiki title", "Draft page");
  await app.press("label:Workspace");
  expect(app.accessibility("label:General")?.checked).toBe("true");
  expect(app.accessibility("label:cluster-platform")?.checked).toBe("false");
  await app.press("label:cluster-platform");
  await app.waitFor("label:Search tasks");
  await app.press("label:Workspace");
  await app.press("label:General");
  await app.waitFor("label:Wiki title");
  expect(app.value("label:Wiki title")).toBe("Draft page");
  await app.press("label:Settings");
  await app.waitFor("App Settings");
});

test("Milestone 4.3 General Chats creates, runs, and deletes unsandboxed chats", async () => {
  const state = createFixtureState();
  const mocks = buildNativeMocks(state);
  const enqueueWork = mocks["ThreadHost.enqueueWork"];
  mocks["ThreadHost.enqueueWork"] = async (request) => {
    const result = await enqueueWork(request);
    const chat = state.conversations[String(request.conversationId)];
    const completedAtMs = Date.now();
    const attempt: AttemptDto = {
      ...state.conversations["conv-session-1"].attempts[0],
      attemptId: "att-general-completed",
      requestId: chat.workRequests[0].requestId,
      status: "completed",
      completedAtMs,
      usageJson: JSON.stringify({ turn: { inputTokens: 400 } }),
    };
    chat.attempts.push(attempt);
    chat.items.push({
      ...chat.items[0],
      itemId: "item-general-response",
      itemSeq: 2,
      role: "assistant",
      kind: "assistant_message",
      content: "The hosts file contains local hostname mappings.",
      attemptId: attempt.attemptId,
      createdAtMs: completedAtMs,
    });
    return result;
  };
  const app = await open("./App.tsx", {
    width: 1100, height: 760, platform: "macos", clock: { time: Date.now() }, host: {},
    modules: { "devcroft/native": mocks },
  });

  await app.waitFor("Add rate limiting");
  await app.press("label:Workspace");
  await app.press("label:General");
  await app.waitFor("Host access (unsandboxed)");
  await app.waitFor("No general chats in this profile yet.");

  await app.press("label:New General Chat");
  await app.waitFor("Start a general chat with full host access (no workspace repository context; actions require approval).");
  expect(state.calls.some((call) => call.name === "ThreadHost.createConversation")).toBe(false);
  await app.type("label:Message", "Inspect /etc/hosts");
  await app.press("label:Knowledge Wiki");
  await app.press("label:General Chat");
  expect(app.value("label:Message")).toBe("Inspect /etc/hosts");
  await app.press("label:Send message");
  await app.waitFor("Inspect /etc/hosts");
  const createCall = state.calls.find((c) => c.name === "ThreadHost.createConversation");
  expect(createCall?.args[1]).toBe("");
  expect(createCall?.args[2]).toBe("prof-work");
  expect(createCall?.args[6]).toBe("general");

  const enqueueCall = state.calls.find((c) => c.name === "ThreadHost.enqueueWork");
  expect(enqueueCall?.args[1]).toBe("");
  expect(enqueueCall?.args[2]).toBe("prof-work");

  await app.waitFor("The hosts file contains local hostname mappings.");
  await app.waitFor("400 in");

  await app.press("label:Chat actions for New general chat");
  await app.press("label:Rename chat");
  await app.type("label:Rename general chat", " — Diagnostics");
  await app.press("label:Save chat name");
  await app.waitFor("New general chat — Diagnostics");
  expect(state.calls.some((c) => c.name === "ThreadHost.renameConversation")).toBe(true);

  await app.press("label:Chat actions for New general chat — Diagnostics");
  app.onDialog(dialog => {
    expect(dialog.buttons).toEqual(["Cancel", "Delete permanently"]);
    return "Cancel";
  });
  await app.press("label:Delete New general chat — Diagnostics");
  expect(state.calls.some((c) => c.name === "ThreadHost.deleteGeneralChat")).toBe(false);
  app.onDialog(() => "Delete permanently");
  await app.press("label:Chat actions for New general chat — Diagnostics");
  await app.press("label:Delete New general chat — Diagnostics");
  await app.waitFor("No general chats in this profile yet.");
  expect(state.calls.some((c) => c.name === "ThreadHost.deleteGeneralChat")).toBe(true);
});

test("Milestone 4.5 GitHub PR Review lists, filters, reviews, drafts, and submits PRs", async () => {
  const state = createFixtureState();
  const prRecord: PullRequestDto = {
    taskIds: [state.tickets[0].taskId],
    pullRequestId: "pr-42",
    workspaceId: "ws-1",
    workspaceRepoId: "repo-1",
    prNumber: 42,
    title: "Enforce token bucket burst limit",
    author: "alice",
    state: "open",
    baseRef: "main",
    headRef: "feat/burst-limit",
    baseOid: "aaaa1111bbbb2222",
    headOid: "cccc3333dddd4444",
    watched: false,
    sessionId: "session-1",
    checksJson: JSON.stringify([
      { name: "ci/build", status: "passed", durationSeconds: 11 },
      { name: "ci/test", status: "pending" },
    ]),
    syncedAtMs: Date.now(),
    url: "https://github.com/acme/api/pull/42",
    refreshError: "",
    body: "Adds burst limit handling.",
    isDraft: false,
    reviewDecision: "REVIEW_REQUIRED",
    participating: true,
    authoredByMe: false,
    reviewRequested: true,
    labels: ["limiter"],
    additions: 8,
    deletions: 2,
    unresolvedThreads: 2,
    repoName: "api-server",
    updatedAtMs: Date.now(),
  };
  const prDiff: PullRequestDiffDto = {
    pullRequestId: "pr-42",
    baseOid: prRecord.baseOid,
    headOid: prRecord.headOid,
    diffText: "",
    files: [
      {
        path: "src/limiter.rs",
        oldPath: "",
        status: "modified",
        additions: 8,
        deletions: 2,
        patch: [
          "diff --git a/src/limiter.rs b/src/limiter.rs",
          "--- a/src/limiter.rs",
          "+++ b/src/limiter.rs",
          "@@ -1,3 +1,6 @@",
          " pub fn check_limit(tokens: u32) -> bool {",
          "-    tokens > 0",
          "+    if tokens == 0 {",
          "+        return false;",
          "+    }",
          "+    true",
          " }",
          "@@ -630,5 +734,8 @@ fn refill() {",
          "     let reuse = false;",
          "-    let reuse_key = legacy_reuse_key();",
          "+    let tokens = existing_tokens();",
          "+    let reuse_key = reuse_key(tokens);",
          "+    let old_limit = read_limit();",
          "+    check_limit(tokens);",
          "     let setup = setup_refill();",
          "     store(setup);",
          " }",
        ].join("\n"),
      },
      {
        path: "src/tests/limiter_test.rs",
        oldPath: "",
        status: "added",
        additions: 4,
        deletions: 0,
        patch: [
          "diff --git a/src/tests/limiter_test.rs b/src/tests/limiter_test.rs",
          "new file mode 100644",
          "--- /dev/null",
          "+++ b/src/tests/limiter_test.rs",
          "@@ -0,0 +1,4 @@",
          "+#[test]",
          "+fn rejects_empty_bucket() {",
          "+    assert!(!check_limit(0));",
          "+}",
        ].join("\n"),
      },
    ],
  };
  const ghComments: PrGitHubCommentDto[] = [
    {
      commentId: "gh-1",
      reviewId: "rev-1",
      threadId: "th-1",
      author: "bob",
      kind: "review_comment",
      state: "",
      filePath: "src/limiter.rs",
      line: 736,
      side: "RIGHT",
      body: "Should zero tokens emit a metric?",
      createdAtMs: Date.now(),
      url: "",
      outdated: false,
      resolved: false,
    },
    {
      commentId: "gh-2",
      reviewId: "rev-1",
      threadId: "th-2",
      author: "sam",
      kind: "review_comment",
      state: "",
      filePath: "src/tests/limiter_test.rs",
      line: 3,
      side: "RIGHT",
      body: "Should the test check the boundary above zero?",
      createdAtMs: Date.now(),
      url: "",
      outdated: false,
      resolved: true,
    },
  ];
  let drafts: PrDraftCommentDto[] = [
    {
      draftId: "draft-agent-1",
      pullRequestId: "pr-42",
      authorKind: "agent",
      headOid: "cccc3333dddd4444",
      filePath: "src/limiter.rs",
      lineStart: 4,
      lineEnd: 4,
      side: "RIGHT",
      body: "Consider checking burst cap before decrementing.",
      status: "draft",
      createdAtMs: Date.now(),
      submitCommandId: "",
      githubCommentId: "",
      githubReviewId: "",
      submitError: "",
      updatedAtMs: Date.now(),
    },
    {
      draftId: "draft-stale-2",
      pullRequestId: "pr-42",
      authorKind: "user",
      headOid: "old0000000000000",
      filePath: "src/limiter.rs",
      lineStart: 2,
      lineEnd: 2,
      side: "RIGHT",
      body: "Stale draft from previous commit.",
      status: "draft",
      createdAtMs: Date.now(),
      submitCommandId: "",
      githubCommentId: "",
      githubReviewId: "",
      submitError: "",
      updatedAtMs: Date.now(),
    },
  ];
  const prCalls: { name: string; args: unknown[] }[] = [];
  const draftPr: PullRequestDto = {
    ...prRecord,
    taskIds: [],
    sessionId: "",
    pullRequestId: "pr-43",
    prNumber: 43,
    title: "Measure rejected requests",
    additions: 40,
    authoredByMe: true,
    reviewRequested: false,
    unresolvedThreads: 0,
    isDraft: true,
    headRef: "feat/rejection-metrics",
  };

  const mocks = {
    ...buildNativeMocks(state),
    "ContentHost.listPullRequests": async (request: import("devcroft/native").ContentListPullRequestsInput) => {
      const args: unknown[] = [request.workspaceId, request.state, request.watchedOnly, request.sessionId, request.author, request.participatingOnly, request.workspaceRepoId];
      prCalls.push({ name: "listPullRequests", args });
      return [{ ...prRecord }, { ...draftPr }];
    },
    "ContentHost.syncPullRequests": async (request: import("devcroft/native").ContentSyncPullRequestsInput) => {
      const args: unknown[] = [undefined, request.workspaceId, request.sessionId];
      prCalls.push({ name: "syncPullRequests", args });
      return [{ ...prRecord }, { ...draftPr }];
    },
    "ContentHost.getPullRequest": async ({ workspaceId: _workspaceId, pullRequestId: prId }: import("devcroft/native").ContentGetPullRequestInput) => ({ ...(prId === draftPr.pullRequestId ? draftPr : prRecord) }),
    "ContentHost.setPullRequestWatched": async ({ workspaceId: _ws, pullRequestId: _prId, watched }: import("devcroft/native").ContentSetPullRequestWatchedInput) => {
      prCalls.push({ name: "setPullRequestWatched", args: [watched] });
      prRecord.watched = watched;
      return { ...prRecord };
    },
    "ContentHost.getPullRequestDiff": async ({ workspaceId: _workspaceId, pullRequestId: prId }: import("devcroft/native").ContentGetPullRequestDiffInput) => {
      if (prId === draftPr.pullRequestId) return { ...prDiff, pullRequestId: prId, files: [prDiff.files[1]] };
      return { ...prDiff, headOid: prRecord.headOid };
    },
    "ContentHost.listPullRequestComments": async ({ workspaceId: _workspaceId, pullRequestId: prId }: import("devcroft/native").ContentListPullRequestCommentsInput) => prId === prRecord.pullRequestId ? [...ghComments] : [],
    "ContentHost.listPrDraftComments": async ({ workspaceId: _workspaceId, pullRequestId: prId }: import("devcroft/native").ContentListPrDraftCommentsInput) => prId === prRecord.pullRequestId ? [...drafts] : [],
    "ContentHost.upsertPrDraftComment": async ({ workspaceId: _ws, pullRequestId: prId, draftId, authorKind, headOid, filePath, lineStart, lineEnd, side, body }: import("devcroft/native").ContentUpsertPrDraftCommentInput
    ) => {
      const saved = {
        draftId: draftId || "draft-user-3",
        pullRequestId: prId,
        authorKind,
        headOid,
        filePath,
        lineStart,
        lineEnd,
        side,
        body,
        status: "draft",
        createdAtMs: Date.now(),
        updatedAtMs: Date.now(),
        submitCommandId: "",
        githubCommentId: "",
        githubReviewId: "",
        submitError: "",
      };
      drafts = [...drafts.filter((draft) => draft.draftId !== saved.draftId), saved];
      return saved;
    },
    "ContentHost.discardPrDraftComment": async ({ workspaceId: _ws, pullRequestId: _prId, draftId }: import("devcroft/native").ContentDiscardPrDraftCommentInput) => {
      prCalls.push({ name: "discardPrDraftComment", args: [draftId] });
      drafts = drafts.map((d) => d.draftId === draftId ? { ...d, status: "discarded" } : d);
      return drafts.find((d) => d.draftId === draftId)!;
    },
    "ContentHost.submitPrReview": async (request: import("devcroft/native").ContentSubmitPrReviewInput) => {
      const args: unknown[] = [request.commandId, request.workspaceId, request.pullRequestId, request.draftIds, request.event, request.body, request.mode];
      prCalls.push({ name: "submitPrReview", args });
      const submittedIds = args[3] as string[];
      drafts = drafts.map((d) => submittedIds.includes(d.draftId) ? { ...d, status: "submitted" } : d);
      prRecord.reviewDecision = "APPROVED";
      return { drafts: [...drafts], githubReviewId: "rev-99", deduplicated: false };
    },
    "ContentHost.materializePrCheckout": async () => {
      prCalls.push({ name: "materializePrCheckout", args: [] });
      return { checkoutPath: "/tmp/ws/pr-checkouts/api-server/42", headOid: prRecord.headOid, alreadyMaterialized: false };
    },
  };

  const app = await open("./App.tsx", {
    width: 1600, height: 820, platform: "macos", clock: { time: Date.now() }, host: {},
    modules: { "devcroft/native": mocks },
  });

  await app.waitFor("Add rate limiting");
  await app.press("label:Pull Requests >> nth=0");
  await app.waitFor("Enforce token bucket burst limit");
  await app.waitFor("limiter");
  await app.waitFor("2 unresolved");
  await app.press("label:Filter PRs: unresolved");
  await app.waitUntil(() => !app.texts().includes("Measure rejected requests"));
  await app.press("label:Filter PRs: authored");
  await app.waitFor("Measure rejected requests");
  await app.waitUntil(() => !app.texts().includes("Enforce token bucket burst limit"));
  await app.press("label:Filter PRs: all");
  await app.waitFor("Enforce token bucket burst limit");

  const listTop = app.layout("label:Pull request list")!.y;
  await app.press("label:Filter pull requests");
  await app.waitFor("label:Filter PR status: draft");
  expect(app.layout("label:Pull request list")!.y).toBe(listTop);
  await app.press("label:Filter PR status: draft");
  await app.waitUntil(() => !app.texts().includes("Enforce token bucket burst limit"));
  await app.press("label:Filter PR status: all");
  expect(app.shows("label:Filter PR status: closed")).toBe(false);
  expect(app.shows("label:Filter PR checks: failed")).toBe(false);
  const statusCell = (name: string) => app.layout(`label:Filter PR status: ${name}`)!;
  expect(statusCell("open").y).toBe(statusCell("all").y);
  expect(statusCell("draft").y).toBeGreaterThan(statusCell("all").y);
  expect(statusCell("merged").x).toBe(statusCell("open").x);
  await app.press("label:Filter PR checks: passed");
  await app.waitUntil(() => !app.texts().includes("Measure rejected requests"));
  await app.press("label:Filter PR checks: all");
  await app.press("label:Filter PR author: alice");
  await app.press("label:Filter PR author: all");
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("label:Filter PR status: draft"));
  await app.press("label:View pull requests");
  await app.press("label:Group PRs: No grouping");
  await app.press("label:Order PRs: Most unresolved");
  const firstPrAboveDraft = () => app.layout("label:Open PR #42 Enforce token bucket burst limit")!.y
    < app.layout("label:Open PR #43 Measure rejected requests")!.y;
  await app.waitUntil(firstPrAboveDraft);
  await app.press("label:Order PRs: Largest diff");
  await app.waitUntil(() => !firstPrAboveDraft());
  await app.press("label:Order PRs: Recently updated");
  await app.press("label:Group PRs: Repository");
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("label:Group PRs: Repository"));

  // Sync and watch toggle
  await app.press("label:Pull request actions");
  await app.chooseMenuItem("Sync pull requests");
  expect(prCalls.some((c) => c.name === "syncPullRequests")).toBe(true);
  await app.press("label:Watch PR #42");
  await app.waitFor("label:Unwatch PR #42");
  expect(prCalls.some((c) => c.name === "setPullRequestWatched" && c.args[0] === true)).toBe(true);

  // Selection previews the PR in place. Opening review switches to changed files.
  await app.press("label:Open PR #42 Enforce token bucket burst limit");
  await app.waitFor("label:Pull request inspector");
  for (const section of ["Checks", "Open Threads", "Changed Files", "Linked Work"]) {
    await app.waitFor(`label:PR inspector ${section}`);
  }
  const linkedTask = `label:Open linked task #${state.tickets[0].taskNumber} ${state.tickets[0].title}`;
  await app.waitFor(linkedTask);
  await app.waitFor("label:Open linked session Add rate limiting");
  await app.waitFor("limiter.rs:736");
  expect(app.shows("limiter_test.rs:3")).toBe(false);
  expect(app.shows("label:Pull request list")).toBe(true);
  await app.press("label:Open Review");
  await app.waitFor("label:Back to pull requests");
  await app.press("label:Sessions");
  await app.press("label:Pull Requests");
  await app.waitFor("label:Back to pull requests");
  await app.waitFor("CI Running · 2 checks");
  expect(app.layout("label:Toggle PR CI checks")!.y).toBeLessThan(app.layout("label:Open submit review bar")!.y);
  await app.press("label:Toggle PR CI checks");
  await app.waitFor("CCCC333");
  await app.waitFor("ci/build");
  await app.waitFor("11s");
  await app.waitFor("running");
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("ci/build"));
  await app.waitFor("src/limiter.rs");
  await app.waitFor("label:File diff src/tests/limiter_test.rs");
  await app.waitFor("Agent draft");
  await app.waitFor("Outdated");
  await app.press("label:PR folder src/tests");
  await app.waitUntil(() => !app.shows("label:View diff file src/tests/limiter_test.rs"));
  expect(app.shows("label:View diff file src/limiter.rs")).toBe(true);
  await app.press("label:PR folder src");
  await app.waitUntil(() => !app.shows("label:PR folder src/tests"));
  await app.press("label:PR folder src");
  expect(app.shows("label:View diff file src/tests/limiter_test.rs")).toBe(false);
  await app.press("label:PR folder src/tests");
  await app.press("label:View diff file src/tests/limiter_test.rs");
  await app.press("label:Mark src/tests/limiter_test.rs as viewed");
  await app.waitFor("1/2 viewed");
  await app.waitFor("label:Expand diff src/tests/limiter_test.rs");
  await app.press("label:Mark src/tests/limiter_test.rs as unviewed");
  await app.waitFor("0/2 viewed");
  await app.waitFor("label:Collapse diff src/tests/limiter_test.rs");
  await app.press("label:Show resolved comments in src/tests/limiter_test.rs");
  await app.waitFor("Should the test check the boundary above zero?");
  await app.press("label:Mark src/tests/limiter_test.rs as viewed");
  await app.waitFor("1/2 viewed");
  await app.press("label:Unresolved threads");
  await app.press("label:Open thread by bob in src/limiter.rs");
  await app.waitFor("label:Add draft comment on selected diff lines");
  const selectedLines = "label:Selected diff lines";
  const diffHeader = app.layout("label:Collapse diff src/limiter.rs")!;
  expect(app.layout(selectedLines)!.y).toBeGreaterThan(diffHeader.y + diffHeader.height + 3 * 21);
  await app.press("label:Clear selected diff lines");
  await app.press("id:diff-line:old:631");
  await app.waitFor("Selected old L631");
  expect(app.shows("label:Inline review comment composer")).toBe(false);
  await app.press("label:Clear selected diff lines");
  await app.press("id:diff-line:new:736");
  await app.waitFor("Selected L736");
  expect(app.shows("label:Inline review comment composer")).toBe(false);
  await app.press("label:Reference selected diff lines in chat");
  await app.waitFor("label:Open PR diff selection src/limiter.rs L736");
  expect(state.calls.some((call) => call.name === "ThreadHost.enqueueWork")).toBe(false);

  await app.press("label:Clear selected diff lines");
  await app.waitUntil(() => !app.shows(selectedLines));
  await app.press("label:Open PR diff selection src/limiter.rs L736");
  await app.press("label:Add draft comment on selected diff lines");
  await app.waitFor("label:Inline review comment composer");
  expect(app.shows(selectedLines)).toBe(false);
  await app.press("label:Cancel new draft comment");
  await app.press("label:Add draft comment on selected diff lines");
  await app.type("label:Draft comment body", "Could we explain this threshold?");
  await app.press("label:Save draft comment");
  await app.waitFor("label:Draft comment draft-user-3");
  await app.waitFor("Could we explain this threshold?");
  await app.waitFor("3 comments queued for GitHub review");
  expect(drafts.find((draft) => draft.draftId === "draft-user-3")).toMatchObject({
    headOid: prDiff.headOid,
    filePath: "src/limiter.rs",
    lineStart: 736,
    lineEnd: 736,
    side: "RIGHT",
    status: "draft",
  });
  expect(app.shows("label:Inline review comment composer")).toBe(false);
  expect(prCalls.some((call) => call.name === "submitPrReview")).toBe(false);

  // Background workspace snapshots must leave the current review and draft in place.
  await app.type("label:Message", "Question about the limiter");
  state.workspaces[0].summary.name = "Updated workspace";
  await app.host.send("devcroft:event", {
    seq: 1,
    scope: "workspace:ws-1",
    kind: "task_updated",
    payloadJson: "{}",
    resnapshotRequired: false,
  });
  await app.waitFor("Updated workspace");
  expect(app.shows("PR #42 Review")).toBe(true);
  expect(app.shows("1/2 viewed")).toBe(true);
  expect(app.shows("label:Open PR diff selection src/limiter.rs L736")).toBe(true);
  expect(app.value("label:Message")).toBe("Question about the limiter");
  await app.clear("label:Message");

  // Verify pr_review conversation was created with pullRequestId
  const prConvCreate = state.calls.find((c) => c.name === "ThreadHost.createConversation" && c.args[6] === "pr_review");
  expect(prConvCreate?.args[5]).toBe("pr-42");
  await app.press("label:Summarize PR");
  expect(state.calls.some((call) => call.name === "ThreadHost.enqueueWork" && String(call.args[8]).startsWith("Summarize this pull request"))).toBe(true);
  await app.waitFor("label:Open PR diff selection src/limiter.rs L736");

  // Materialize checkout
  await app.press("label:PR review actions");
  await app.press("label:Materialize read-only PR checkout");
  await app.waitFor("Checkout ready");
  expect(prCalls.some((c) => c.name === "materializePrCheckout")).toBe(true);

  // Discard the stale draft, then submit the agent and user drafts together.
  await app.press("label:Discard draft draft-stale-2");
  expect(prCalls.some((c) => c.name === "discardPrDraftComment" && c.args[0] === "draft-stale-2")).toBe(true);

  await app.press("label:Open submit review bar");
  await app.type("label:PR review summary", "Looks solid after burst check.");
  await app.press("label:Submit approve review");
  await app.waitFor("Approved pull request with 2 comments.");
  const submitCall = prCalls.find((c) => c.name === "submitPrReview");
  expect(submitCall?.args[3]).toEqual(["draft-agent-1", "draft-user-3"]);
  expect(submitCall?.args[4]).toBe("APPROVE");
  expect(submitCall?.args[6]).toBe("pending_review");

  await app.press("label:Back to pull requests");
  await app.waitFor("label:Open PR #43 Measure rejected requests");
  await app.press("label:Open PR #43 Measure rejected requests");
  await app.waitUntil(() => !app.shows("label:PR inspector Linked Work"));
  expect(app.shows("label:PR inspector Open Threads")).toBe(false);
  await app.press("label:Open Review");
  await app.waitFor("PR #43 Review");
  await app.waitFor("0/1 viewed");
  await app.waitUntil(() => !app.texts().includes("Checkout ready"));
  await app.press("label:Back to pull requests");
  await app.waitFor("label:Open PR #42 Enforce token bucket burst limit");
  await app.press("label:Open PR #42 Enforce token bucket burst limit");
  await app.press("label:Open Review");
  await app.waitFor("1/2 viewed");

  // The list can learn about a push before the open diff has been refreshed.
  prRecord.headOid = "dddd4444eeee5555";
  await app.press("label:Reference comment by bob");
  await app.waitFor("label:Open PR diff selection src/limiter.rs L736");
  await app.type("label:Message", "Explain this line");
  await app.keyboard.press("enter");
  const lineRequest = state.calls.find((call) => call.name === "ThreadHost.enqueueWork" && call.args[8] === "Explain this line");
  expect(JSON.parse(String(lineRequest?.args[10]))).toMatchObject([{
    kind: "pr_diff",
    head_oid: prDiff.headOid,
    line_start: 736,
    line_end: 736,
    quote: "let reuse_key = reuse_key(tokens);",
  }]);
  await app.press("label:PR review actions");
  await app.press("label:Sync pull requests");
  await app.waitFor("0/2 viewed");

  // Verify pr_diff anchor parsing and pull_request_update notification copy
  const parsedAnchors = parseMessageAnchors(JSON.stringify([{
    kind: "pr_diff",
    pull_request_id: "pr-42",
    head_oid: prRecord.headOid,
    file_path: "src/limiter.rs",
    side: "RIGHT",
    line_start: 3,
    line_end: 5,
    quote: "if tokens == 0",
  }]));
  expect(parsedAnchors.length).toBe(1);
  expect(parsedAnchors[0].kind).toBe("pr_diff");
  const notif = buildSafeNotificationContent({
    inboxItemId: "inbox-pr-1",
    workspaceId: "ws-1",
    sessionId: "",
    conversationId: "",
    sourceKind: "pull_request_update",
    sourceId: "pr-42:abcdef",
    severity: "info",
    title: "PR #42 updated",
    body: "New push",
    createdAtMs: 1,
    updatedAtMs: 1,
    readAtMs: 0,
    resolvedAtMs: 0,
  }, "Backend");
  expect(notif.title).toBe("Pull request updated");
  const approvedNotif = buildSafeNotificationContent({
    inboxItemId: "inbox-pr-2",
    workspaceId: "ws-1",
    sessionId: "",
    conversationId: "",
    sourceKind: "pull_request_update",
    sourceId: "pr-42:approved:abcdef1",
    severity: "info",
    title: "PR #42 approved",
    body: "api#42 (Add rate limiting): approved",
    createdAtMs: 2,
    updatedAtMs: 2,
    readAtMs: 0,
    resolvedAtMs: 0,
  }, "Backend");
  expect(approvedNotif.title).toBe("Pull request approved");
  const mergedNotif = buildSafeNotificationContent({
    inboxItemId: "inbox-pr-3",
    workspaceId: "ws-1",
    sessionId: "",
    conversationId: "",
    sourceKind: "pull_request_update",
    sourceId: "pr-42:merged:abcdef1",
    severity: "info",
    title: "PR #42 merged",
    body: "api#42 (Add rate limiting): merged",
    createdAtMs: 3,
    updatedAtMs: 3,
    readAtMs: 0,
    resolvedAtMs: 0,
  }, "Backend");
  expect(mergedNotif.title).toBe("Pull request merged");

  await app.press("label:Back to pull requests");
  await app.press(linkedTask);
  await app.waitFor("label:Task list");
  await app.press("label:Pull Requests");
  await app.press("label:Open linked session Add rate limiting");
  await app.waitFor("label:Conversation messages");
});

test("Add PR modal from New menu and PR Watch Rules workspace settings", async () => {
  const state = createFixtureState();
  const prCalls: Array<{ name: string; args: unknown[] }> = [];
  const trackedPrs: Array<Record<string, unknown>> = [];
  let rules: Array<{
    ruleId: string;
    workspaceId: string;
    ruleKind: string;
    workspaceRepoId: string;
    matchValue: string;
    autoWatch: boolean;
    includeDrafts: boolean;
    enabled: boolean;
    createdAtMs: number;
    updatedAtMs: number;
  }> = [];

  const discoveredPrs = [
    {
      workspaceRepoId: "repo-1",
      repoName: "api-server",
      prNumber: 82,
      title: "Add Prometheus histograms for dashboard tokens",
      author: "emruz",
      url: "https://github.com/acme/api-server/pull/82",
      isDraft: false,
      reviewRequested: false,
      labels: ["observability"],
      alreadyTracked: false,
      alreadyWatched: false,
      pullRequestId: "",
    },
    {
      workspaceRepoId: "repo-1",
      repoName: "api-server",
      prNumber: 41,
      title: "Define KeyVersion metadata on token response",
      author: "sarah-m",
      url: "https://github.com/acme/api-server/pull/41",
      isDraft: false,
      reviewRequested: true,
      labels: ["proto"],
      alreadyTracked: false,
      alreadyWatched: false,
      pullRequestId: "",
    },
  ];

  const makeTrackedPr = (num: number, title: string, author: string, watched: boolean) => ({
    pullRequestId: `pr-${num}`,
    workspaceId: "ws-1",
    workspaceRepoId: "repo-1",
    prNumber: num,
    title,
    author,
    state: "open",
    baseRef: "main",
    headRef: `feat/${num}`,
    baseOid: "aaa1111",
    headOid: "bbb2222",
    watched,
    sessionId: "",
    taskIds: [],
    checksJson: "[]",
    syncedAtMs: Date.now(),
    url: `https://github.com/acme/api-server/pull/${num}`,
    refreshError: "",
    body: "PR body",
    isDraft: false,
    reviewDecision: "REVIEW_REQUIRED",
    participating: true,
    authoredByMe: false,
    reviewRequested: false,
    labels: [],
    additions: 0,
    deletions: 0,
    unresolvedThreads: 0,
    repoName: "api-server",
    updatedAtMs: Date.now(),
  });

  const mocks = {
    ...buildNativeMocks(state),
    "ContentHost.listPullRequests": async () => [...trackedPrs],
    "ContentHost.getPullRequest": async ({ workspaceId: _ws, pullRequestId: prId }: import("devcroft/native").ContentGetPullRequestInput) =>
      trackedPrs.find((p) => p.pullRequestId === prId) ?? makeTrackedPr(82, "Add Prometheus histograms", "emruz", true),
    "ContentHost.discoverOpenPullRequests": async () => {
      prCalls.push({ name: "discover", args: [] });
      return ({
      pullRequests: discoveredPrs.map((p) => {
        const found = trackedPrs.find((t) => t.prNumber === p.prNumber);
        return {
          ...p,
          alreadyTracked: !!found,
          alreadyWatched: !!found?.watched,
          pullRequestId: found ? String(found.pullRequestId) : "",
        };
      }),
      viewerLogin: "emruz",
    }); },
    "ContentHost.addPullRequest": async ({ workspaceId: _ws, workspaceRepoId: repoId, pullRequest, watched }: import("devcroft/native").ContentAddPullRequestInput) => {
      prCalls.push({ name: "addPullRequest", args: [repoId, pullRequest, watched] });
      const num = Number(pullRequest.replace(/\D+/g, "")) || 82;
      const found = discoveredPrs.find((d) => d.prNumber === num);
      const created = makeTrackedPr(num, found?.title ?? `PR #${num}`, found?.author ?? "emruz", watched);
      trackedPrs.push(created);
      return created;
    },
    "ContentHost.listPrWatchRules": async () => [...rules],
    "ContentHost.upsertPrWatchRule": async ({ workspaceId, ruleId, ruleKind, workspaceRepoId, matchValue, autoWatch, includeDrafts, enabled }: import("devcroft/native").ContentUpsertPrWatchRuleInput
    ) => {
      prCalls.push({ name: "upsertPrWatchRule", args: [ruleId, ruleKind, workspaceRepoId, matchValue, autoWatch, includeDrafts, enabled] });
      const saved = {
        ruleId: ruleId || `rule-${rules.length + 1}`,
        workspaceId,
        ruleKind,
        workspaceRepoId,
        matchValue,
        autoWatch,
        includeDrafts,
        enabled,
        createdAtMs: Date.now(),
        updatedAtMs: Date.now(),
      };
      rules = [...rules.filter((r) => r.ruleId !== saved.ruleId), saved];
      return saved;
    },
    "ContentHost.deletePrWatchRule": async ({ workspaceId: _ws, ruleId }: import("devcroft/native").ContentDeletePrWatchRuleInput) => {
      prCalls.push({ name: "deletePrWatchRule", args: [ruleId] });
      rules = rules.filter((r) => r.ruleId !== ruleId);
      return true;
    },
    "ContentHost.syncPrWatchRules": async () => {
      prCalls.push({ name: "syncPrWatchRules", args: [] });
      const created = makeTrackedPr(41, "Define KeyVersion metadata on token response", "sarah-m", true);
      trackedPrs.push(created);
      return { pullRequests: [...trackedPrs], addedCount: 1, watchedCount: 1 };
    },
  };

  const app = await open("./App.tsx", {
    width: 1280, height: 820, platform: "macos", clock: { time: Date.now() }, host: {},
    modules: { "devcroft/native": mocks },
  });

  await app.waitFor("Add rate limiting");

  // 1. Navigate to Pull Requests tab and click "+ Add PR" in header
  await app.press("label:Pull Requests >> nth=0");
  await app.waitFor("label:Add PR");
  await app.press("label:Add PR");
  await app.waitFor("Add Pull Request");
  await app.waitFor("Add Prometheus histograms for dashboard tokens");

  // 2. Click "+ Watch" on discovered PR #82
  await app.press("label:Watch PR #82 in api-server");
  await app.waitFor("Add Prometheus histograms for dashboard tokens");
  expect(prCalls.some((c) => c.name === "addPullRequest" && c.args[1] === "82" && c.args[2] === true)).toBe(true);

  // 3. Return to PR dashboard, open Add PR again, and click "Configure automatic watch rules"
  await app.press("label:Back to pull requests");
  await app.waitFor("label:Add PR");
  await app.press("label:Add PR");
  await app.waitFor("label:Configure automatic watch rules");
  const beforeRules = prCalls.filter((call) => call.name === "discover").length;
  await app.press("label:Configure automatic watch rules");

  // 4. Verify PR Watch Rules settings page, apply preset, and sync rules
  await app.waitFor("PR Watch Rules");
  await app.waitFor("label:Discover open pull requests");
  expect(prCalls.filter((call) => call.name === "discover").length).toBe(beforeRules);
  await app.press("label:Discover open pull requests");
  await app.waitFor("GitHub identity · @emruz");
  expect(prCalls.filter((call) => call.name === "discover").length).toBe(beforeRules + 1);
  await app.press("label:Preset: Review requested from me");
  await app.waitFor("PRs requesting my review");
  expect(prCalls.some((c) => c.name === "upsertPrWatchRule" && c.args[1] === "review_requested")).toBe(true);

  await app.waitFor("Sync rules (1 new)");
  await app.press("label:Sync PR watch rules");
  await app.waitFor("Added 1 matching PR (1 watched).");
  expect(prCalls.some((c) => c.name === "syncPrWatchRules")).toBe(true);
});

test("Phase 2: execution controls, custom MCP servers, composer autocomplete, and attachments", async () => {
  const state = createFixtureState();
  const app = await open("./App.tsx", {
    width: 1280,
    height: 820,
    platform: "macos", clock: { time: Date.now() },
    host: {},
    modules: {
      "nsh/desktop": buildDesktopMocks(state),
      "devcroft/native": buildNativeMocks(state),
    },
  });

  // 1. In workspace thread, test @ file autocomplete (verifying supported bridge scope),
  //    $ artifact autocomplete (attaching exact artifact_id + rev), / slash menu (/network),
  //    and file + clipboard image attachments.
  await app.waitFor("label:Message");
  await app.type("label:Message", "/net");
  await app.waitFor("label:Autocomplete /network");
  await app.keyboard.press("escape");
  expect(app.shows("label:Autocomplete /network")).toBe(false);
  expect(app.value("label:Message")).toBe("/net");
  await app.type("label:Message", "w");
  await app.waitFor("label:Autocomplete /network");
  await app.keyboard.press("tab");
  await app.waitUntil(() => app.value("label:Message") === "");

  await app.type("label:Message", "/paste");
  await app.waitFor("label:Autocomplete /paste");
  await app.press("label:Autocomplete /paste");
  await app.waitFor("label:Attached image clipboard-pasted.png");

  await app.type("label:Message", "@api/src/limiter");
  await app.waitFor("label:Autocomplete @api/src/limiter.rs");
  await app.keyboard.press("down");
  await app.keyboard.press("up");
  await app.keyboard.press("enter");
  await app.waitFor("label:Open file api/src/limiter.rs");
  expect(app.value("label:Message")).toBe("[@limiter.rs](api/src/limiter.rs) ");

  await app.press("label:Add context or attachment");
  await app.waitFor("label:Upload files or images");
  await app.press("label:Upload files or images");
  await app.waitFor("label:Attached image mock-screenshot.png");

  await app.paste("label:Message", { files: ["fixtures/paste.png"] });
  await app.waitFor("label:Attached image direct-paste.png");
  await app.press("label:Attached image mock-screenshot.png");
  await app.waitFor("label:Image preview mock-screenshot.png");
  await app.press("label:Close image preview");
  await app.press("label:Attached image direct-paste.png");
  await app.waitFor("label:Image preview direct-paste.png");
  await app.press("label:Close image preview");
  const pasted = state.calls.find(c => c.name === "HostBridge.savePastedImage")!;
  expect(pasted.args[0]).toBe("image/png");
  expect((pasted.args[1] as Uint8Array)[0]).toBe(137);
  expect(state.calls.filter(c => c.name === "HostBridge.draftOriginal").length).toBe(2);
  await app.press("label:Add context or attachment");
  await app.press("label:Capture screenshot");
  await app.waitFor("label:Attached image captured.png");
  await app.press("label:Remove attachment captured.png");
  await app.paste("label:Message", { text: "Check these screenshots" });
  await app.press("label:Send message");
  await app.waitUntil(() => state.calls.some((c) => c.name === "ThreadHost.enqueueWork"));
  const enqueueCall = state.calls.find((c) => c.name === "ThreadHost.enqueueWork")!;
  const optionsObj = JSON.parse(enqueueCall.args[7] as string);
  expect(optionsObj).toMatchObject({
    approval_policy: "on-request",
    network_access: true,
  });
  expect(String(enqueueCall.args[8]).includes("Check these screenshots")).toBe(true);
  const anchorsArr = JSON.parse(enqueueCall.args[10] as string) as Array<{ kind: string; name: string }>;
  expect(String(enqueueCall.args[10]).includes("base64")).toBe(false);
  expect(anchorsArr.map((a) => `${a.kind}:${a.name}`)).toEqual([
    "file_attachment:clipboard-pasted.png",
    "file_attachment:mock-screenshot.png",
    "file_attachment:direct-paste.png",
  ]);

  // 2. Open Settings -> Profiles & Providers, toggle Codex network access on, add custom MCP server
  //    with quoted arguments containing spaces, and save.
  await app.press("label:Settings");
  await app.waitFor("label:Profiles & Providers");
  await app.press("label:Profiles & Providers");
  await app.waitFor("label:Provider network access 1");

  await app.press("label:Provider network access 1");
  await app.press("label:Profile MCP");
  await app.press("label:Add MCP server");
  await app.type("label:MCP server name 1", "docs-mcp");
  await app.type("label:MCP server command 1", "npx");
  await app.type("label:MCP server args 1", '-y "/Users/dev/My Projects"');
  await app.press("label:Save Profile");
  await app.waitUntil(() => state.calls.some((c) => c.name === "HostBridge.upsertProfile"));
  const upsertCall = state.calls.find((c) => c.name === "HostBridge.upsertProfile")!;
  const savedInstances = upsertCall.args[9] as Array<{ configJson: string }>;
  expect(JSON.parse(savedInstances[0].configJson)).toMatchObject({
    approval_policy: "on-request",
    network_access: true,
  });
  const savedMcp = JSON.parse(upsertCall.args[14] as string) as Array<{ name: string; command: string; args: string[] }>;
  expect(savedMcp[0]).toMatchObject({
    name: "docs-mcp",
    command: "npx",
    args: ["-y", "/Users/dev/My Projects"],
  });
});

test("Phase 3: quick open, code search, editor file tree mutations, external IDE preference, and workspace editing", async () => {
  const state = createFixtureState();
  // Unlock the task repo so file tree mutations are enabled for the checkout.
  for (const repo of state.sessions["session-1"].repos) {
    repo.writeLockAttemptId = "";
  }
  for (const file of Object.values(state.files)) {
    file.readOnly = false;
    file.lockedByAttemptId = "";
  }
  const app = await open("./App.tsx", {
    width: 1180,
    height: 780,
    platform: "macos", clock: { time: Date.now() },
    host: {},
    modules: { "devcroft/native": buildNativeMocks(state) },
  });

  await app.waitFor("Add rate limiting");

  // 1. Set preferred external editor to Cursor in Appearance settings.
  await app.press("label:Settings");
  await app.waitFor("label:Appearance");
  await app.press("label:Appearance");
  await app.waitFor("label:External editor preset: Cursor");
  await app.press("label:External editor preset: Cursor");

  // 2. Edit workspace name in Workspace Settings.
  await app.keyboard.press("escape");
  await app.press("label:Settings");
  await app.press("label:Settings for cluster-platform");
  await app.waitFor("label:Workspace name");
  await app.clear("label:Workspace name");
  await app.type("label:Workspace name", "Renamed Core Workspace");
  await app.press("label:Compact idle sessions automatically");
  await app.clear("label:Warm compaction token threshold");
  await app.type("label:Warm compaction token threshold", "90000");
  await app.press("label:Save workspace settings");
  await app.waitUntil(() => state.calls.some((c) => c.name === "WorkspaceHost.update"));
  const updateCall = state.calls.find((c) => c.name === "WorkspaceHost.update")!;
  expect(updateCall.args[2]).toBe("Renamed Core Workspace");
  expect(state.workspaces[0].summary.idleCompaction).toBe(true);
  expect(state.workspaces[0].summary.warmCompactionTokens).toBe(90_000);

  // Wait for the async save and Settings dismissal before sending a main-window shortcut.
  await app.waitFor("Workspace settings saved.");
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("label:Settings window") && !app.shows("label:Settings dialog"));
  await app.waitFor("Add rate limiting");
  await app.keyboard.press("mod+p");
  await app.waitFor("label:Quick open file query");
  await app.type("label:Quick open file query", "limiter");
  await app.waitFor("label:Open api/src/limiter.rs");
  await app.press("label:Open api/src/limiter.rs");

  // The global editor opens with Cursor as the preferred external editor.
  await app.waitFor("label:Open repository in external editor >> text:Cursor");

  // 4. Create a new file in the Editor file tree.
  await app.press("label:Explorer actions");
  await app.press("label:New file");
  await app.waitFor("label:File tree mutation path");
  await app.clear("label:File tree mutation path");
  await app.type("label:File tree mutation path", "src/new_helper.rs");
  await app.press("label:Confirm file tree action");
  await app.waitUntil(() => state.calls.some((c) => c.name === "ContentHost.createEntry"));

  // 5. Use Cmd+Shift+F Search in Files to find a text match.
  await app.keyboard.press("mod+shift+f");
  await app.waitFor("label:Search in files query");
  await app.type("label:Search in files query", "check_rate_limit");
  await app.waitUntil(() => state.calls.some((c) => c.name === "ContentHost.searchFiles"));
});

test("Phase 4: parseUnifiedPatch handles pure renames and extractHunkPatch strips rename headers", () => {
  const pureRename = parseUnifiedPatch({
    workspaceRepoId: "r-1",
    repoName: "api",
    baseOid: "abc",
    headOid: "def",
    linesAdded: 0,
    linesDeleted: 0,
    dirty: true,
    baseRef: "main",
    branchName: "devcroft/session-1",
    unifiedPatch: [
      "diff --git a/old.txt b/new.txt",
      "similarity index 100%",
      "rename from old.txt",
      "rename to new.txt",
    ].join("\n"),
  });
  expect(pureRename.length).toBe(1);
  expect(pureRename[0].path).toBe("new.txt");
  expect(pureRename[0].oldPath).toBe("old.txt");

  const editedRenamePatch = [
    "diff --git a/old.txt b/new.txt",
    "similarity index 80%",
    "rename from old.txt",
    "rename to new.txt",
    "--- a/old.txt",
    "+++ b/new.txt",
    "@@ -1,3 +1,3 @@",
    "-a",
    "+a2",
    " b",
    " c",
  ].join("\n");
  const hunk = extractHunkPatch(editedRenamePatch, 0, 1, 1)!;
  expect(hunk.includes("rename from")).toBe(false);
  expect(hunk.includes("rename to")).toBe(false);
  expect(hunk.includes("--- a/new.txt")).toBe(true);
  expect(hunk.includes("+++ b/new.txt")).toBe(true);

  // Trailing/leading spaces in unquoted Git diff headers and renames must be preserved verbatim.
  const spacedFiles = parseUnifiedPatch({
    workspaceRepoId: "r-1",
    repoName: "api",
    baseOid: "abc",
    headOid: "def",
    linesAdded: 1,
    linesDeleted: 0,
    dirty: true,
    baseRef: "main",
    branchName: "devcroft/session-1",
    unifiedPatch: [
      "diff --git a/notes.txt  b/notes.txt ",
      "--- a/notes.txt \t",
      "+++ b/notes.txt \t",
      "@@ -1 +1,2 @@",
      " hi",
      "+there",
      "diff --git a/ old.txt b/new.txt ",
      "similarity index 100%",
      "rename from  old.txt",
      "rename to new.txt ",
    ].join("\n"),
  });
  expect(spacedFiles.length).toBe(2);
  expect(spacedFiles[0].path).toBe("notes.txt ");
  expect(spacedFiles[1].oldPath).toBe(" old.txt");
  expect(spacedFiles[1].path).toBe("new.txt ");
});

test("Navigation Phase 1: dual presets, Keybindings settings, Neovim status bar, CommandPalette filters, and Global Jumplist", async () => {
  const state = createFixtureState();
  const storageMap = new Map<string, string>();
  let prQueries = 0;
  const samplePr = {
    pullRequestId: "pr-42",
    workspaceId: "ws-1",
    workspaceRepoId: "r-1",
    prNumber: 42,
    title: "Add adaptive token bucket",
    author: "emruz",
    state: "open",
    baseRef: "main",
    headRef: "feat/token-bucket",
    baseOid: "1111111",
    headOid: "2222222",
    watched: true,
    sessionId: "",
    checksJson: "[]",
    syncedAtMs: Date.now(),
    url: "https://github.com/acme/api/pull/42",
    refreshError: "",
    body: "Implements token bucket",
    isDraft: false,
    reviewDecision: "",
    taskIds: [],
    headBehindBase: 0,
    mergeable: "MERGEABLE",
    updatedAtMs: Date.now(),
    createdAtMs: Date.now(),
  };

  const app = await open("./App.tsx", {
    width: 1280,
    height: 820,
    platform: "macos",
    host: {},
    modules: {
      "nsh": {
        "Storage.getItem": async (key: string) => storageMap.get(key) ?? null,
        "Storage.setItem": async (key: string, value: string) => { storageMap.set(key, value); },
      },
      "devcroft/native": {
        ...buildNativeMocks(state),
        "ContentHost.listPullRequests": async () => { prQueries++; return [samplePr]; },
        "ContentHost.getPullRequest": async () => samplePr,
        "ContentHost.getPullRequestDiff": async () => ({ files: [], truncated: false }),
        "WikiHost.list": async () => [
          { slug: "architecture/nav", title: "Navigation Architecture", tags: ["keyboard"], updatedAtMs: Date.now() },
        ],
        "WikiHost.search": async () => [
          { slug: "architecture/nav", title: "Navigation Architecture", tags: ["keyboard"], updatedAtMs: Date.now() },
        ],
      },
    },
  });

  await app.waitFor("Add rate limiting");

  // 1. Default preset: zero modal chrome, Cmd+F sidebar search, Space / ':' do not intercept.
  expect(app.shows("label:Navigation mode: NORMAL")).toBe(false);
  expect(app.shows("id:navigation-status-bar >> label:Usage & Limits")).toBe(true);
  expect(app.shows("label:Command Palette")).toBe(false);
  await app.keyboard.press("mod+f");
  await app.type("label:Filter sessions", "rate");
  await app.press("label:Clear search");
  await app.keyboard.press("escape");
  await app.keyboard.press("space");
  expect(app.shows("label:Which-key shortcuts")).toBe(false);
  await app.keyboard.press("shift+;");
  expect(app.shows("label:Search Command Palette")).toBe(false);

  // 2. Unified Command Palette prefix filters (@, #, /, >) via Cmd+K.
  await app.keyboard.press("mod+k");
  await app.waitFor("label:Search Command Palette");

  expect(prQueries).toBe(0);
  await app.type("label:Search Command Palette", "# tok");
  await app.waitFor("Add adaptive token bucket");
  await app.type("label:Search Command Palette", "en");
  await app.waitFor("Add adaptive token bucket");
  expect(prQueries).toBe(1);

  await app.clear("label:Search Command Palette");
  await app.type("label:Search Command Palette", "@ Add rate");
  await app.waitFor("Add rate limiting");

  await app.clear("label:Search Command Palette");
  await app.type("label:Search Command Palette", "/ Navigation");
  await app.waitFor("Navigation Architecture");

  await app.clear("label:Search Command Palette");
  await app.type("label:Search Command Palette", "> Keybindings");
  await app.waitFor("Open Keybindings Settings");
  await app.keyboard.press("enter");
  await app.waitFor("Navigation Preset");

  // 3. Settings -> Keybindings: switch to Neovim, customize terminal escape, validate reserved chords.
  await app.press("label:Keybinding preset: Neovim");
  await app.waitFor("label:Navigation mode: NORMAL");
  const statusBar = app.layout("id:navigation-status-bar")!;
  expect(statusBar.x).toBeGreaterThan(0);
  expect([statusBar.x + statusBar.width, statusBar.height]).toEqual([1280, 32]);
  expect(app.shows("id:navigation-status-bar >> label:Usage & Limits")).toBe(true);
  expect(app.shows("label:Open Command Palette")).toBe(false);
  expect(statusBar.y + statusBar.height).toBe(820);
  expect(app.layout("label:Navigation mode: NORMAL")!.y).toBeGreaterThan(statusBar.y);
  expect(storageMap.get("devcroft.nav.preset")).toBe("neovim");

  await app.press("label:Terminal escape preset: ctrl+escape");
  expect(storageMap.get("devcroft.nav.terminalEscape")).toBe("ctrl+escape");

  await app.clear("label:Custom terminal escape shortcut");
  await app.waitFor("label:Navigation mode: INSERT");
  await app.type("label:Custom terminal escape shortcut", "mod+q");
  await app.press("label:Save custom terminal escape shortcut");
  await app.waitFor("This shortcut is reserved by the operating system.");
  expect(storageMap.get("devcroft.nav.terminalEscape")).toBe("ctrl+escape");

  // Re-focus the input (INSERT mode): first Esc blurs to NORMAL without closing Settings.
  await app.type("label:Custom terminal escape shortcut", "!");
  await app.waitFor("label:Navigation mode: INSERT");
  await app.keyboard.press("escape");
  await app.waitFor("label:Navigation mode: NORMAL");
  await app.waitFor("label:Shortcut esc: Close");
  await app.keyboard.press("mod+shift+e");
  await app.keyboard.press("space");
  expect(app.shows("label:Settings window")).toBe(true);
  expect(app.shows("label:Repository editor")).toBe(false);
  // Second Esc in NORMAL mode closes Settings cleanly.
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("label:Settings window"));

  // 4. Space and f do not enter LEADER/FLASH or show a which-key popup; bottom bar handles discovery.
  await app.keyboard.press("space");
  expect(app.shows("label:Navigation mode: NORMAL")).toBe(true);
  expect(app.shows("label:Which-key shortcuts")).toBe(false);
  await app.keyboard.press("f");
  expect(app.shows("label:Navigation mode: NORMAL")).toBe(true);

  // Navigate to Wiki via Workspace Switcher ('w').
  await app.keyboard.press("w");
  await app.waitFor("label:Shortcut esc: Close");
  await app.press("label:General");
  await app.press("label:Knowledge Wiki");
  await app.waitFor("Choose an entry or create a new one.");

  // 5. Cmd+K opens the palette and ':' opens the status bar command line.
  await app.keyboard.press("mod+k");
  await app.waitFor("label:Search Command Palette");
  await app.waitFor("label:Shortcut esc: Close");
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("label:Search Command Palette"));

  await app.keyboard.press("shift+;");
  await app.waitFor("label:Vim workspace command");
  await app.type("label:Vim workspace command", "ta");
  await app.keyboard.press("tab");
  expect(app.value("label:Vim workspace command")).toBe("tasks");
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("label:Vim workspace command"));
  await app.keyboard.press("mod+shift+p");
  await app.waitFor("label:Search Command Palette");
  expect(String(app.value("label:Search Command Palette"))).toBe("> ");
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("label:Search Command Palette"));

  // 6. Jump between Wiki and Settings, including when Settings obscures the active page.
  await app.keyboard.press("mod+,");
  await app.waitFor("Navigation Preset");
  await app.keyboard.press("ctrl+o");
  await app.waitUntil(() => !app.shows("label:Settings window"));
  await app.waitFor("Choose an entry or create a new one.");

  await app.keyboard.press("ctrl+i");
  await app.waitFor("Navigation Preset");

  await app.keyboard.press("ctrl+6");
  await app.waitUntil(() => !app.shows("label:Settings window"));
  await app.waitFor("Choose an entry or create a new one.");

  // Default macOS Cmd+[ / Cmd+] also drive the same jumplist.
  await app.keyboard.press("mod+]");
  await app.waitFor("Navigation Preset");
  await app.keyboard.press("mod+[");
  await app.waitUntil(() => !app.shows("label:Settings window"));
});

test("Navigation Phase 1 review regressions: empty restore, stale wiki query, terminal escape validation, async jump ordering, and checkpoint diff history", async () => {
  const state = createFixtureState();
  const storageMap = new Map<string, string>();

  // Add second workspace for async cross-workspace jump race test.
  const firstWs = state.workspaces[0];
  state.workspaces.push({
    ...firstWs,
    summary: { ...firstWs.summary, workspaceId: "ws-2", name: "Billing", activeSessionCount: 0 },
    sessions: [],

  });

  // Add a child completion card to session-1 so we can open a checkpoint diff.
  state.conversations["conv-session-1"].items.push({
    itemId: "item-child-done",
    conversationId: "conv-session-1",
    itemSeq: 99,
    role: "system",
    kind: "child_completed",
    content: "Child thread 'api limiter' completed.",
    anchorsJson: "[]",
    attemptId: "",
    metadataJson: JSON.stringify({
      delegation_id: "del-1",
      child_conversation_id: "conv-child-1",
      child_attempt_id: "att-1",
      child_title: "api limiter",
      summary: "Done.",
      checkpoints: [{ repo_name: "api" }],
      total_lines_added: 12,
      total_lines_deleted: 2,
    }),
    createdAtMs: Date.now(),
  });

  // Artifact fixture for empty gallery -> selected artifact -> Back restore.
  const artSummary: ArtifactSummaryDto = {
    artifactId: "art-empty-test",
    title: "Rollout Plan",
    mimeType: "text/markdown",
    latestRev: 1,
    updatedAtMs: Date.now(),
    archived: false,
    createdByConversationId: "",
  };

  // Controlled Wiki search & async workspace fetch tracking for regression tests.
  const wikiGetCalls: string[] = [];
  let wikiSearchCalls = 0;
  let holdWs1Get = false;
  let ws1GetResolved = false;

  const baseMocks = buildNativeMocks(state);
  const app = await open("./App.tsx", {
    width: 1280,
    height: 820,
    platform: "macos",
    host: {},
    modules: {
      "nsh": {
        "Storage.getItem": async (key: string) => storageMap.get(key) ?? null,
        "Storage.setItem": async (key: string, value: string) => { storageMap.set(key, value); },
      },
      "devcroft/native": {
        ...baseMocks,
        "ContentHost.listArtifacts": async ({ workspaceId: wsId }: import("devcroft/native").ContentListArtifactsInput) => (wsId === "ws-1" ? [{ ...artSummary }] : []),
        "ContentHost.listArtifactRevisions": async () => [
          { rev: 1, summary: "Initial", createdAtMs: Date.now(), authorKind: "agent" },
        ],
        "ContentHost.getArtifact": async () => ({
          artifact: { ...artSummary },
          rev: 1,
          assets: [], title: "", sizeBytes: 0,
          content: "# Unique artifact body marker",
        }),
        "WikiHost.list": async () => [
          { slug: "sidebar-page", title: "Sidebar Wiki Page", tags: [], updatedAtMs: Date.now() },
        ],
        "WikiHost.search": async (term: string) => {
          wikiSearchCalls += 1;
          if (term === "old") {
            return [{ slug: "old-page", title: "Stale Wiki Match", tags: [], updatedAtMs: Date.now() }];
          }
          throw new Error("search failed");
        },
        "WikiHost.get": async (slug: string) => {
          wikiGetCalls.push(slug);
          return {
            summary: { slug, title: slug === "sidebar-page" ? "Sidebar Wiki Page" : "Stale Wiki Match", tags: [], updatedAtMs: Date.now() },
            source: "# Wiki Page\n\nBody text",
            markdown: "# Wiki Page\n\nBody text",
            contentSha256: "sha-old",
            backlinks: [],
          };
        },
        "WorkspaceHost.get": async (wsId: string) => {
          if (holdWs1Get && wsId === "ws-1") {
            await new Promise<void>((resolve) => setTimeout(resolve, 120));
            ws1GetResolved = true;
          }
          return await baseMocks["WorkspaceHost.get"](wsId);
        },
      },
    },
  });

  await app.waitFor("Add rate limiting");

  // Finding 5: Preserve checkpoint mode & attempt in diff history entries across sidebar switch + Back.
  await app.press("label:View checkpoint diff: api limiter");
  await app.waitFor("label:Session diff");
  const checkpointCallsBefore = state.calls.filter(
    (c) => c.name === "WorkspaceHost.getSessionDiff" && c.args[0] === "attempt_checkpoint" && c.args[1] === "att-1",
  ).length;
  expect(checkpointCallsBefore).toBeGreaterThan(0);

  await app.keyboard.press("mod+k");
  await app.waitFor("label:Search Command Palette");
  await app.type("label:Search Command Palette", "@ Architecture exploration");
  await app.keyboard.press("enter");
  await app.waitUntil(() => !app.shows("label:Session diff"));

  await app.keyboard.press("mod+[");
  await app.waitFor("label:Session diff");
  await app.waitFor("Attempt att-1");
  const checkpointCallsAfter = state.calls.filter(
    (c) => c.name === "WorkspaceHost.getSessionDiff" && c.args[0] === "attempt_checkpoint" && c.args[1] === "att-1",
  ).length;
  expect(checkpointCallsAfter).toBeGreaterThan(checkpointCallsBefore);

  // Finding 1: Navigating to Artifacts opens the first artifact and Back restores the prior page.
  await app.press("label:Close session tools");
  await app.press("label:Workspace Artifacts");
  await app.waitFor("label:Rollout Plan");
  await app.waitFor("Unique artifact body marker");
  await app.keyboard.press("mod+[");
  await app.waitUntil(() => !app.shows("Unique artifact body marker"));

  // Finding 1 (Wiki): Restore empty Wiki destination by clearing selection on Back.
  await app.press("label:Workspace");
  await app.press("label:General");
  await app.press("label:Knowledge Wiki");
  await app.waitFor("Choose an entry or create a new one.");
  await app.press("Sidebar Wiki Page");
  await app.waitFor("label:Wiki rich editor");
  await app.keyboard.press("mod+[");
  await app.waitFor("Choose an entry or create a new one.");

  // Finding 3: Clear stale Wiki results immediately when Command Palette query changes (and on failed search).
  wikiGetCalls.length = 0;
  wikiSearchCalls = 0;
  await app.keyboard.press("mod+k");
  await app.waitFor("label:Search Command Palette");
  await app.type("label:Search Command Palette", "/ old");
  await app.waitFor("Stale Wiki Match");
  await app.clear("label:Search Command Palette");
  await app.type("label:Search Command Palette", "/ oldx");
  expect(app.shows("Stale Wiki Match")).toBe(false);
  await app.keyboard.press("enter");
  expect(wikiGetCalls).toEqual([]);
  await app.waitUntil(() => wikiSearchCalls >= 2);
  expect(app.shows("Stale Wiki Match")).toBe(false);
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("label:Search Command Palette"));

  // Switch to Neovim preset and verify Esc returns from INSERT to NORMAL cleanly inside Settings.
  await app.press("label:Settings");
  await app.waitFor("label:Keybindings");
  await app.press("label:Keybindings");
  await app.press("label:Keybinding preset: Neovim");
  await app.waitFor("label:Navigation mode: NORMAL");
  await app.keyboard.press("escape");

  // Finding 2: Prevent an older async cross-workspace jump from overwriting a newer jump.
  await app.keyboard.press("mod+k");
  await app.waitFor("label:Search Command Palette");
  await app.type("label:Search Command Palette", "Billing");
  await app.keyboard.press("enter");
  await app.waitFor("No sessions yet.");

  // Jump Back toward ws-1 while ws-1's fetch is delayed, then immediately Jump Forward back to Billing (ws-2).
  holdWs1Get = true;
  ws1GetResolved = false;
  await app.keyboard.press("mod+[");
  await app.keyboard.press("mod+]");
  await app.waitUntil(() => ws1GetResolved);
  holdWs1Get = false;
  // Let microtasks flush and verify Billing (ws-2) was NOT overwritten by the stale ws-1 jump.
  await new Promise((resolve) => setTimeout(resolve, 40));
  expect(app.shows("No sessions yet.")).toBe(true);
});

test("Normal mode shows and dispatches shortcuts for the focused pane", async () => {
  const state = createFixtureState();
  state.conversations["conv-session-1"].pendingRequests = [];
  state.conversations["conv-session-1"].summary.pendingRequestCount = 0;
  const app = await open("./App.tsx", {
    width: 1600, height: 900, platform: "macos", host: {},
    modules: {
      "nsh": { "Storage.getItem": async (key: string) => key === "devcroft.nav.preset" ? "neovim" : null },
      "devcroft/native": {
        ...buildNativeMocks(state),
        "TaskHost.get": async () => ({
          summary: state.tickets[0], description: "", subtasks: [], comments: [], sessions: [], artifacts: [], pullRequests: [],
        }),
      },
    },
  });
  await app.waitFor("Add rate limiting");
  await app.waitFor("label:Shortcut n: New session");
  expect(app.shows("label:Shortcut i: Insert")).toBe(true);
  expect(app.shows("label:Shortcut d: Diff")).toBe(true);
  expect(app.shows("label:Shortcut e: Editor")).toBe(true);
  expect(app.shows("label:Shortcut t: Terminal")).toBe(true);
  await app.keyboard.press("mod+\\");
  await app.waitUntil(() => !app.shows("label:Session inspector"));
  expect(app.shows("id:navigation-status-bar >> text:devcroft/session-1")).toBe(false);
  await app.keyboard.press("mod+\\");
  await app.waitFor("label:Session inspector");
  await app.keyboard.press("mod+b");
  await app.keyboard.press("w");
  await app.waitFor("WORKSPACES");
  await app.keyboard.press("escape");
  await app.keyboard.press("mod+b");
  expect(app.shows("label:Shortcut w: Workspace")).toBe(false);
  await app.waitFor("label:Open keyboard shortcuts");
  expect(app.shows("label:Shortcut :: Commands")).toBe(false);
  await app.keyboard.press("m");
  await app.waitFor("label:Inbox notifications");
  await app.keyboard.press("escape");
  await app.keyboard.press("u");
  await app.waitFor("id:usage-limits-popover");
  await app.keyboard.press("escape");
  await app.waitFor("label:Shortcut i: Insert");
  await app.keyboard.press("shift+m");
  await app.waitFor("label:Search models");
  await app.keyboard.press("escape");
  await app.keyboard.press("ctrl+l");
  await app.waitFor("label:Shortcut p: PRs");
  await app.keyboard.press("p");
  await app.waitFor("label:Shortcut c: Threads");
  await app.keyboard.press("a");
  await app.waitFor("label:Shortcut p: PRs");
  await app.keyboard.press("c");
  await app.keyboard.press("ctrl+h");
  await app.waitFor("label:Shortcut i: Insert");
  await app.keyboard.press("d");
  await app.waitFor("label:Session diff");
  await app.waitFor("label:Shortcut c: Chat");
  await app.keyboard.press("c");
  await app.waitUntil(() => !app.shows("label:Session diff"));
  await app.keyboard.press("ctrl+h");
  await app.waitFor("label:Shortcut t: Tasks");
  expect(app.shows("label:Shortcut t: Terminal")).toBe(false);
  expect(app.shows("label:Shortcut n: New session")).toBe(true);
  await app.keyboard.press("r");
  await app.waitFor("label:Shortcut c: Sessions");
  expect(app.shows("label:Shortcut n: New session")).toBe(false);
  await app.keyboard.press("a");
  await app.waitFor("label:Shortcut c: Sessions");
  await app.keyboard.press("p");
  await app.waitFor("label:Shortcut t: Tasks");
  await app.waitFor("label:Shortcut n: Add PR");
  await app.keyboard.press("n");
  await app.waitFor("label:Add Pull Request");
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("label:Add Pull Request"));
  await app.keyboard.press("t");
  await app.waitFor("label:Tasks view");
  await app.waitFor("label:Shortcut n: New task");
  await app.keyboard.press("ctrl+l");
  await app.waitFor("label:Shortcut s: New subtask");
  await app.waitFor("label:Task inspector");
  await app.keyboard.press("mod+\\");
  await app.waitUntil(() => !app.shows("label:Task inspector"));
  await app.keyboard.press("mod+\\");
  await app.waitFor("label:Task inspector");
  await app.keyboard.press("s");
  await app.waitFor("label:Subtask title");
  await app.press("label:Cancel subtask");
  await app.waitFor("label:Shortcut n: New task");
  await app.keyboard.press("n");
  await app.waitFor("label:New task title");
  expect(app.shows("label:Shortcut n: New task")).toBe(false);
  await app.press("label:Cancel new task");
  await app.keyboard.press("ctrl+h");
  await app.waitFor("label:Shortcut s: Search");
  await app.keyboard.press("s");
  await app.waitFor("label:Search tasks");
  await app.keyboard.press("escape");
  await app.keyboard.press("c");
  await app.waitFor("label:Shortcut t: Tasks");
  await app.keyboard.press("ctrl+l");
  await app.waitFor("label:Shortcut i: Insert");
  await app.keyboard.press("n");
  await app.waitFor("label:Attach Task");
  await app.keyboard.press("escape");
  await app.waitFor("label:Navigation mode: NORMAL");
  expect(app.shows("label:Shortcut n: New session")).toBe(false);
});

test("Normal mode keeps New visible on narrow layouts and follows the active General tab", async () => {
  const state = createFixtureState();
  const settings = new Map([["devcroft.nav.preset", "neovim"], ["devcroft.ui.fontScale", "xlarge"]]);
  const app = await open("./App.tsx", {
    width: 720, height: 800, platform: "macos",
    modules: {
      "nsh": { "Storage.getItem": async (key: string) => settings.get(key) ?? null },
      "devcroft/native": { ...buildNativeMocks(state), "WikiHost.list": async () => [] },
    },
  });
  await app.waitFor("label:Shortcut n: New session");
  expect(app.layout("label:Shortcut n: New session")!.clipped).toBe(false);
  await app.keyboard.press("w");
  await app.press("label:General");
  await app.waitFor("label:Navigation mode: INSERT");
  expect(app.shows("label:Shortcut n: New chat")).toBe(false);
  await app.keyboard.press("escape");
  await app.waitFor("label:Shortcut n: New chat");
  await app.keyboard.press("n");
  await app.waitFor("label:Navigation mode: INSERT");
  await app.keyboard.press("escape");
  await app.keyboard.press("mod+2");
  await app.waitFor("label:Shortcut n: New page");
  expect(app.shows("label:Shortcut n: New chat")).toBe(false);
  await app.keyboard.press("n");
  await app.waitFor("label:Wiki title");
});

test("Navigation Phase 2: spatial panes, sidebar/inspector motions, attention jump + inline approval, and TERMINAL mode escape", async () => {
  const state = createFixtureState();
  const storageMap = new Map<string, string>([["devcroft.nav.preset", "neovim"]]);
  const baseMocks = buildNativeMocks(state);

  const approvalItem: InboxItemDto = {
    inboxItemId: "inb-att-1",
    workspaceId: "ws-1",
    sessionId: "session-1",
    conversationId: "conv-session-1",
    sourceKind: "runtime_request",
    sourceId: "rr-perm-1",
    title: "Approve cargo test",
    body: "Allow running cargo test in api",
    severity: "attention",
    createdAtMs: Date.now(),
    updatedAtMs: Date.now(),
    readAtMs: 0,
    resolvedAtMs: 0,
  };

  const app = await open("./App.tsx", {
    width: 1600,
    height: 900,
    platform: "macos",
    host: {},
    modules: {
      "nsh": {
        "Storage.getItem": async (key: string) => storageMap.get(key) ?? null,
        "Storage.setItem": async (key: string, value: string) => { storageMap.set(key, value); },
      },
      "devcroft/native": {
        ...baseMocks,
        "InboxHost.listAgentSessions": async () => ({
          sessions: [],
          attention: [approvalItem],
        }),
      },
    },
  });

  await app.waitFor("Add rate limiting");
  await app.waitFor("label:Navigation mode: NORMAL");

  // 1. Spatial pane traversal: center -> Ctrl-h -> sidebar -> Shift+r opens Rename Session dialog; d opens Task Diff.
  await app.keyboard.press("ctrl+h");
  await app.waitFor("label:Shortcut s: Search");
  const statusBar = app.layout("id:navigation-status-bar")!;
  const help = app.layout("label:Open keyboard shortcuts")!;
  expect(app.shows("label:Shortcut :: Cmd")).toBe(true);
  expect(app.shows("label:Shortcut ?: Help")).toBe(true);
  const dockUsage = app.layout("id:navigation-status-bar >> label:Usage & Limits")!;
  const sidebar = app.layout("id:workspace-sidebar")!;
  const inspector = app.layout("label:Session inspector")!;
  expect(Math.abs(statusBar.x - sidebar.width)).toBeLessThanOrEqual(1);
  expect(Math.abs(statusBar.x + statusBar.width - inspector.x)).toBeLessThanOrEqual(1);
  expect([sidebar.height, inspector.height]).toEqual([900, 900]);
  expect(help.x + help.width).toBeLessThanOrEqual(dockUsage.x);
  expect(dockUsage.x + dockUsage.width).toBe(statusBar.x + statusBar.width - 8);
  expect(app.layout("label:Shortcut s: Search")!.x).toBeLessThan(help.x);
  expect(app.shows("label:Shortcut i: Insert")).toBe(false);
  await app.keyboard.press("shift+r");
  await app.waitFor("label:Edit session title");
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("label:Edit session title"));

  await app.keyboard.press("d");
  await app.waitFor("label:Session diff");
  await app.keyboard.press("ctrl+o");
  await app.waitUntil(() => !app.shows("label:Session diff"));

  // Ctrl-l moves to the inspector. Move down past the thread list to the repositories heading.
  await app.keyboard.press("ctrl+l");
  await app.keyboard.press("j");
  await app.keyboard.press("j");
  await app.keyboard.press("h");
  await app.waitUntil(() => !app.shows("label:Diff: api"));
  await app.keyboard.press("l");
  await app.waitFor("label:Diff: api");

  // 4. Center conversation: Ctrl-h -> center -> i focuses composer (INSERT) -> Esc returns to NORMAL.
  await app.keyboard.press("ctrl+h");
  await app.waitFor("label:Shortcut i: Insert");
  expect(app.layout("label:Open keyboard shortcuts")!.x).toBe(help.x);
  expect(app.shows("label:Shortcut s: Search")).toBe(false);
  await app.keyboard.press("i");
  await app.waitFor("label:Navigation mode: INSERT");
  expect(app.shows("label:Shortcut i: Insert")).toBe(false);
  expect(app.shows("label:Shortcut ?: Help")).toBe(false);
  await app.keyboard.press("escape");
  await app.waitFor("label:Navigation mode: NORMAL");

  // 5. Jump from an exploratory session to pending approval and approve with 'y'.
  await app.press("Architecture exploration");
  await app.waitFor("Where should rate limiting live?");
  await app.keyboard.press("]");
  await app.keyboard.press("a");
  await app.waitFor("label:Allow request");
  await app.waitFor("label:Shortcut y: Allow once");

  await app.keyboard.press("y");
  await app.waitUntil(() =>
    state.calls.some((c) => c.name === "ThreadHost.answerRequest" && c.args[4] === "allow"),
  );

  // Both shortcuts toggle the same drawer.
  await app.waitFor("label:Shortcut t: Terminal");
  await app.keyboard.press("t");
  await app.waitFor("label:Workspace Terminal");
  await app.keyboard.press("mod+/");
  await app.waitUntil(() => !app.shows("label:Workspace Terminal"));
  await app.keyboard.press("mod+/");
  await app.waitFor("label:Workspace Terminal");
  await app.waitFor("label:Navigation mode: TERMINAL");

  // Verify zero modal collision in TERMINAL mode (space / ':' do not trigger leader or palette).
  await app.keyboard.press("space");
  expect(app.shows("label:Navigation mode: TERMINAL")).toBe(true);
  expect(app.shows("label:Which-key shortcuts")).toBe(false);
  await app.keyboard.press("shift+;");
  expect(app.shows("label:Search Command Palette")).toBe(false);

  // Ctrl+\ followed by non-n ('x') stays in TERMINAL mode (forwards \x1cx).
  await app.keyboard.press("ctrl+\\");
  await app.keyboard.press("x");
  expect(app.shows("label:Navigation mode: TERMINAL")).toBe(true);

  // Ctrl+\ followed by Ctrl+n exits TERMINAL mode back to NORMAL.
  await app.keyboard.press("ctrl+\\");
  await app.keyboard.press("ctrl+n");
  await app.waitFor("label:Navigation mode: NORMAL");
  await app.keyboard.press("mod+/");
  // Reopen the scoped shell and escape via the customizable fast chord.
  await app.keyboard.press("mod+/");
  await app.waitFor("label:Navigation mode: TERMINAL");
  await app.keyboard.press("mod+escape");
  await app.waitFor("label:Navigation mode: NORMAL");
});

test("Navigation Phase 2 review regressions: focused approval targeting, multi-item attention, terminal escape encoding, drawer terminal escape, native focus transfer, and PR cursor/inspector entries", async () => {
  // --- Part A: Neovim preset regressions (Findings 1, 2, 3, 4, 6) ---
  const state = createFixtureState();
  const storageMap = new Map<string, string>([["devcroft.nav.preset", "neovim"]]);
  const baseMocks = buildNativeMocks(state);

  // Two pending approvals in the SAME conversation: rr-unrelated first, rr-perm-1 second.
  const existingReq = state.conversations["conv-session-1"].pendingRequests[0];
  state.conversations["conv-session-1"].pendingRequests = [
    {
      ...existingReq,
      runtimeRequestId: "rr-unrelated",
      title: "Unrelated approval",
      detail: "Should NOT be answered when rr-perm-1 is focused",
    },
    existingReq,
  ];

  const inboxItem1: InboxItemDto = {
    inboxItemId: "inb-req-unrelated",
    workspaceId: "ws-1",
    sessionId: "session-1",
    conversationId: "conv-session-1",
    sourceKind: "runtime_request",
    sourceId: "rr-unrelated",
    title: "Unrelated approval",
    body: "First approval",
    severity: "attention",
    createdAtMs: Date.now() - 2000,
    updatedAtMs: Date.now() - 2000,
    readAtMs: 0,
    resolvedAtMs: 0,
  };
  const inboxItem2: InboxItemDto = {
    inboxItemId: "inb-req-perm-1",
    workspaceId: "ws-1",
    sessionId: "session-1",
    conversationId: "conv-session-1",
    sourceKind: "runtime_request",
    sourceId: existingReq.runtimeRequestId,
    title: "Run cargo test in api",
    body: "Second approval in same conversation",
    severity: "attention",
    createdAtMs: Date.now() - 1000,
    updatedAtMs: Date.now() - 1000,
    readAtMs: 0,
    resolvedAtMs: 0,
  };

  // Linked PR in session-1 + two PRs in PR dashboard for Finding 6.
  const pr99: PullRequestDto = {
    taskIds: [],
    pullRequestId: "pr-99",
    workspaceId: "ws-1",
    workspaceRepoId: "repo-api",
    repoName: "api",
    prNumber: 99,
    title: "Rate limiter PR",
    author: "emruz",
    state: "open",
    baseRef: "main",
    headRef: "feat/limiter",
    baseOid: "aaaa1111",
    headOid: "cccc3333",
    watched: true,
    sessionId: "session-1",
    checksJson: "[]",
    syncedAtMs: Date.now(),
    url: "https://github.com/acme/api/pull/99",
    refreshError: "",
    body: "Limiter changes",
    isDraft: false,
    reviewDecision: "",
    participating: true,
    authoredByMe: false,
    reviewRequested: false,
    labels: [],
    additions: 0,
    deletions: 0,
    unresolvedThreads: 0,
    updatedAtMs: Date.now(),
  };
  const pr100: PullRequestDto = {
    ...pr99,
    pullRequestId: "pr-100",
    prNumber: 100,
    title: "Second dashboard PR",
    sessionId: "",
    updatedAtMs: pr99.updatedAtMs - 5000,
  };
  state.sessions["session-1"].pullRequests = [pr99];

  const app = await open("./App.tsx", {
    width: 1600,
    height: 900,
    platform: "macos",
    host: {},
    modules: {
      "nsh": {
        "Storage.getItem": async (key: string) => storageMap.get(key) ?? null,
        "Storage.setItem": async (key: string, value: string) => { storageMap.set(key, value); },
      },
      "devcroft/native": {
        ...baseMocks,
        "InboxHost.listAgentSessions": async () => ({
          sessions: [],
          attention: [inboxItem1, inboxItem2],
        }),
        "ContentHost.listPullRequests": async () => [pr99, pr100],
        "ContentHost.getPullRequest": async ({ workspaceId: _ws, pullRequestId: prId }: import("devcroft/native").ContentGetPullRequestInput) => (prId === "pr-100" ? pr100 : pr99),
        "ContentHost.getPullRequestDiff": async ({ workspaceId: _ws, pullRequestId: prId }: import("devcroft/native").ContentGetPullRequestDiffInput) => ({
          pullRequestId: prId,
          baseOid: "aaaa1111",
          headOid: "cccc3333",
          diffText: "",
          files: [],
        }),
      },
    },
  });

  await app.waitFor("Add rate limiting");
  await app.waitFor("label:Navigation mode: NORMAL");

  // Finding 1: From sidebar pane, 'yy' must NOT answer any approval in center conversation.
  await app.keyboard.press("ctrl+h");
  await app.keyboard.press("y");
  await app.keyboard.press("y");
  expect(state.calls.some((c) => c.name === "ThreadHost.answerRequest")).toBe(false);

  // Finding 1 & 2: Repeated ]a visits BOTH approvals in the same conversation, and 'y' answers the focused one (rr-perm-1).
  await app.keyboard.press("]");
  await app.keyboard.press("a");
  await app.keyboard.press("]");
  await app.keyboard.press("a");
  await app.keyboard.press("y");
  await app.waitUntil(() => state.calls.some((c) => c.name === "ThreadHost.answerRequest"));
  const answeredCall = state.calls.find((c) => c.name === "ThreadHost.answerRequest")!;
  expect(answeredCall.args[3]).toBe(existingReq.runtimeRequestId);

  // Finding 3: In TERMINAL mode, Ctrl+\ followed by Left arrow cancels pending prefix so subsequent 'n' stays in TERMINAL.
  await app.keyboard.press("mod+/");
  await app.waitFor("label:Workspace Terminal");
  await app.waitFor("label:Navigation mode: TERMINAL");
  await app.keyboard.press("ctrl+\\");
  await app.keyboard.press("left");
  await app.keyboard.press("n");
  expect(app.shows("label:Navigation mode: TERMINAL")).toBe(true);
  await app.keyboard.press("mod+escape");
  await app.waitFor("label:Navigation mode: NORMAL");
  await app.keyboard.press("mod+/");
  await app.waitUntil(() => !app.shows("label:Workspace Terminal"));

  // Leaving terminal mode restores navigation while keeping the drawer open.
  await app.keyboard.press("mod+/");
  await app.waitFor("label:Workspace Terminal");
  await app.waitFor("label:Navigation mode: TERMINAL");
  await app.keyboard.press("mod+escape");
  await app.waitFor("label:Navigation mode: NORMAL");
  await app.keyboard.press("mod+/");
  await app.waitUntil(() => !app.shows("label:Workspace Terminal"));
  // Verify NORMAL bindings immediately work without needing an extra Escape.
  await app.keyboard.press("w");
  await app.press("label:General");
  await app.press("label:New General Chat");
  await app.waitFor("label:Message");
  await app.press("label:Knowledge Wiki");
  await app.waitFor("Choose an entry or create a new one.");
  await app.keyboard.press("ctrl+o");
  await app.waitFor("label:Filter general chats");
  await app.keyboard.press("ctrl+o");
  await app.waitFor("Add rate limiting");

  // Jump to the pull request section and open its first row.
  await app.press("label:Threads & Reviews");
  await app.keyboard.press("ctrl+h");
  await app.keyboard.press("ctrl+l");
  await app.keyboard.press("p");
  await app.keyboard.press("j");
  await app.keyboard.press("enter");
  await app.waitFor("Rate limiter PR");
  // Return to PR dashboard (empty PR selection) and verify visible PR list cursor navigation.
  await app.press("label:Back to pull requests");
  await app.waitFor("label:Open PR #100 Second dashboard PR");
  await app.keyboard.press("j");
  await app.keyboard.press("enter");
  await app.waitFor("Second dashboard PR");

  // --- Part B: Finding 5 (Default preset native focus transfer out of focused input) ---
  const state2 = createFixtureState();
  const appDefault = await open("./App.tsx", {
    width: 1280,
    height: 820,
    platform: "macos",
    host: {},
    modules: {
      "nsh": {
        "Storage.getItem": async () => null,
        "Storage.setItem": async () => {},
      },
      "devcroft/native": buildNativeMocks(state2),
    },
  });
  await appDefault.waitFor("Add rate limiting");
  await appDefault.keyboard.press("mod+f");
  await appDefault.type("label:Filter sessions", "abc");
  expect(appDefault.value("label:Filter sessions")).toBe("abc");
  // Move spatial pane right via Cmd+Option+Right -> must move native focus out of the sidebar search input.
  await appDefault.keyboard.press("mod+alt+right");
  await appDefault.keyboard.press("z");
  expect(appDefault.value("label:Filter sessions")).toBe("abc");
});

test("Navigation Phase 2 follow-up regressions: blocker approval guard, Alt/modified terminal fallback, PR review sidebar isolation, Return on focused controls, and narrow-window sidebar", async () => {
  // --- Part A: Blocker attention target + Alt/modified terminal fallback + PR review sidebar isolation ---
  const state = createFixtureState();
  const storageMap = new Map<string, string>([["devcroft.nav.preset", "neovim"]]);
  const baseMocks = buildNativeMocks(state);

  const blockerItem: InboxItemDto = {
    inboxItemId: "inb-blocker-1",
    workspaceId: "ws-1",
    sessionId: "session-1",
    conversationId: "conv-session-1",
    sourceKind: "child_blocker",
    sourceId: "del-blocker-1",
    title: "Child thread blocked on schema decision",
    body: "Need confirmation on schema migration",
    severity: "attention",
    createdAtMs: Date.now(),
    updatedAtMs: Date.now(),
    readAtMs: 0,
    resolvedAtMs: 0,
  };

  const pr99: PullRequestDto = {
    taskIds: [],
    pullRequestId: "pr-99",
    workspaceId: "ws-1",
    workspaceRepoId: "repo-api",
    repoName: "api",
    prNumber: 99,
    title: "Rate limiter PR",
    author: "emruz",
    state: "open",
    baseRef: "main",
    headRef: "feat/limiter",
    baseOid: "aaaa1111",
    headOid: "cccc3333",
    watched: true,
    sessionId: "session-1",
    checksJson: "[]",
    syncedAtMs: Date.now(),
    url: "https://github.com/acme/api/pull/99",
    refreshError: "",
    body: "Limiter changes",
    isDraft: false,
    reviewDecision: "",
    participating: true,
    authoredByMe: false,
    reviewRequested: false,
    labels: [],
    additions: 0,
    deletions: 0,
    unresolvedThreads: 0,
    updatedAtMs: Date.now(),
  };
  const pr100: PullRequestDto = {
    ...pr99,
    pullRequestId: "pr-100",
    prNumber: 100,
    title: "Other PR should not open from review sidebar",
    sessionId: "",
    updatedAtMs: pr99.updatedAtMs - 5000,
  };

  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos",
    host: {},
    modules: {
      "nsh": {
        "Storage.getItem": async (key: string) => storageMap.get(key) ?? null,
        "Storage.setItem": async (key: string, value: string) => { storageMap.set(key, value); },
      },
      "devcroft/native": {
        ...baseMocks,
        "InboxHost.listAgentSessions": async () => ({
          sessions: [],
          attention: [blockerItem],
        }),
        "ContentHost.listPullRequests": async () => [pr99, pr100],
        "ContentHost.getPullRequest": async ({ workspaceId: _ws, pullRequestId: prId }: import("devcroft/native").ContentGetPullRequestInput) => (prId === "pr-100" ? pr100 : pr99),
        "ContentHost.getPullRequestDiff": async ({ workspaceId: _ws, pullRequestId: prId }: import("devcroft/native").ContentGetPullRequestDiffInput) => ({
          pullRequestId: prId,
          baseOid: "aaaa1111",
          headOid: "cccc3333",
          diffText: "",
          files: [
            { path: "src/a.rs", oldPath: "src/a.rs", status: "modified", additions: 3, deletions: 1, patch: "@@ -1,1 +1,2 @@\n-old\n+new\n" },
            { path: "src/b.rs", oldPath: "src/b.rs", status: "modified", additions: 2, deletions: 0, patch: "@@ -1,1 +1,2 @@\n+line\n" },
          ],
        }),
      },
    },
  });

  await app.waitFor("Add rate limiting");
  await app.waitFor("label:Navigation mode: NORMAL");

  // Finding 1 (P1): ]a selects child_blocker -> 'y' must NOT approve the conversation's sole unrelated pending approval.
  await app.keyboard.press("]");
  await app.keyboard.press("a");
  await app.waitFor("Child thread blocked on schema decision");
  await app.keyboard.press("y");
  expect(state.calls.some((c) => c.name === "ThreadHost.answerRequest")).toBe(false);

  // Finding 2 (P2): Ctrl+\ followed by Alt+x, Shift+Left, or Shift+; resolves pending prefix so later 'n' stays in TERMINAL.
  await app.keyboard.press("mod+/");
  await app.waitFor("label:Workspace Terminal");
  await app.waitFor("label:Navigation mode: TERMINAL");

  await app.keyboard.press("ctrl+\\");
  await app.keyboard.press("alt+x");
  await app.keyboard.press("n");
  expect(app.shows("label:Navigation mode: TERMINAL")).toBe(true);

  await app.keyboard.press("ctrl+\\");
  await app.keyboard.press("shift+left");
  await app.keyboard.press("n");
  expect(app.shows("label:Navigation mode: TERMINAL")).toBe(true);

  await app.keyboard.press("ctrl+\\");
  await app.keyboard.press("shift+;");
  await app.keyboard.press("n");
  expect(app.shows("label:Navigation mode: TERMINAL")).toBe(true);

  await app.keyboard.press("mod+escape");
  await app.waitFor("label:Navigation mode: NORMAL");
  await app.keyboard.press("mod+/");
  await app.waitUntil(() => !app.shows("label:Workspace Terminal"));

  // Finding 3 (P2): Inside PR #99 review with Changed files sidebar open, Ctrl-h -> j -> Enter stays on PR #99 (does NOT invoke hidden dashboard pr-list).
  await app.keyboard.press("ctrl+h");
  await app.keyboard.press("p");
  await app.waitFor("label:Open PR #99 Rate limiter PR");
  await app.press("label:Open PR #99 Rate limiter PR");
  await app.press("label:Open Review");
  await app.waitFor("Rate limiter PR");
  await app.waitFor("label:View diff file src/a.rs");

  await app.keyboard.press("ctrl+h");
  await app.keyboard.press("j");
  await app.keyboard.press("enter");
  expect(app.shows("Rate limiter PR")).toBe(true);
  expect(app.shows("Other PR should not open from review sidebar")).toBe(false);

  await app.keyboard.press("ctrl+h");
  await app.keyboard.press("/");
  await app.waitFor("label:Filter changed files");
  await app.waitFor("label:Navigation mode: INSERT");

  // --- Part B: Finding 5 (P2) — Narrow-window (720px) overlay sidebar supports Ctrl-h and '/' filtering ---
  const narrowState = createFixtureState();
  const narrowApp = await open("./App.tsx", {
    width: 720,
    height: 800,
    platform: "macos",
    host: {},
    modules: {
      "nsh": {
        "Storage.getItem": async (key: string) => storageMap.get(key) ?? null,
        "Storage.setItem": async (key: string, value: string) => { storageMap.set(key, value); },
      },
      "devcroft/native": buildNativeMocks(narrowState),
    },
  });

  await narrowApp.waitFor("Add rate limiting");
  await narrowApp.waitFor("label:Show sidebar");
  expect(narrowApp.shows("label:Workspace utilities")).toBe(true);
  await narrowApp.waitFor("label:Navigation mode: NORMAL");
  const narrowStatusBar = narrowApp.layout("id:navigation-status-bar")!;
  expect(narrowStatusBar.width).toBe(720);
  expect(narrowStatusBar.y + narrowStatusBar.height).toBe(800);
  await narrowApp.setViewport(390, 800);
  const compactUsage = narrowApp.layout("id:navigation-status-bar >> label:Usage & Limits")!;
  const mode = narrowApp.layout("label:Navigation mode: NORMAL")!;
  expect(mode.x + mode.width).toBeLessThan(compactUsage.x);
  expect(compactUsage.x + compactUsage.width).toBe(382);
  await narrowApp.setViewport(720, 800);
  await narrowApp.keyboard.press("m");
  await narrowApp.waitFor("label:Inbox notifications");
  await narrowApp.keyboard.press("escape");
  await narrowApp.waitUntil(() => !narrowApp.shows("label:Inbox notifications"));
  await narrowApp.waitFor("label:Show sidebar");
  await narrowApp.keyboard.press("mod+b");
  await narrowApp.waitFor("label:Filter sessions");
  await narrowApp.keyboard.press("ctrl+h");
  await narrowApp.keyboard.press("/");
  await narrowApp.waitFor("label:Navigation mode: INSERT");

  // --- Part C: Finding 4 (P2) — NORMAL Return does NOT override a focused Button's native activation ---
  const btnState = createFixtureState();
  const btnApp = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos",
    host: {},
    modules: {
      "nsh": {
        "Storage.getItem": async (key: string) => storageMap.get(key) ?? null,
        "Storage.setItem": async (key: string, value: string) => { storageMap.set(key, value); },
      },
      "devcroft/native": buildNativeMocks(btnState),
    },
  });
  await btnApp.waitFor("Add rate limiting");
  await btnApp.waitFor("label:Workspace");
  // Tab through the root and sidebar focus targets to the workspace selector.
  await btnApp.keyboard.press("tab");
  await btnApp.keyboard.press("tab");
  await btnApp.keyboard.press("tab");
  await btnApp.keyboard.press("enter");
  await btnApp.waitFor("label:New Workspace");
  await btnApp.keyboard.press("escape");
  await btnApp.press("label:Hide sidebar");
  await btnApp.waitFor("label:Show sidebar");
  expect(btnApp.shows("label:Workspace utilities")).toBe(true);
  expect(btnApp.shows("label:Workspace sections")).toBe(true);
  await btnApp.press("label:Workspace");
  await btnApp.waitFor("label:New Workspace");
  await btnApp.keyboard.press("escape");
  await btnApp.press("label:Show sidebar");
  await btnApp.waitFor("label:Workspace utilities");
});

test("Navigation Phase 2 second follow-up regressions: native terminal arrows/Ctrl+Q/Cmd+Left after Ctrl+\\, artifact format filter parity, and offscreen sidebar/inspector reveal", async () => {
  const state = createFixtureState();
  const storageMap = new Map<string, string>([["devcroft.nav.preset", "neovim"]]);

  // Seed 35 overflow workspace chats so the bottom row starts well below a 700px viewport.
  const baseChat = state.conversations["conv-chat-1"].summary;
  const baseChatSnap = state.conversations[baseChat.conversationId];
  for (let i = 1; i <= 35; i++) {
    const id = `chat-overflow-${i}`;
    const summary = {
      ...baseChat,
      conversationId: id,
      title: `Overflow chat ${i}`,
      updatedAtMs: baseChat.updatedAtMs - i * 1000,
    };
    const baseSession = state.sessions["session-explore"];
    const sessionId = `session-${id}`;
    summary.sessionId = sessionId;
    const session = {
      ...baseSession, mainConversationId: id,
      summary: { ...baseSession.summary, sessionId: sessionId, title: summary.title, updatedAtMs: summary.updatedAtMs },
    };
    state.sessions[sessionId] = session;
    state.workspaces[0].sessions.push(session.summary);
    state.conversations[id] = {
      ...baseChatSnap,
      summary,
      items: [{
        ...baseChatSnap.items[0],
        itemId: `item-${id}`,
        conversationId: id,
        content: `Body for overflow chat ${i}`,
        createdAtMs: summary.updatedAtMs,
      }],
      workRequests: [],
      attempts: [],
      pendingRequests: [],
    };
  }

  // Seed 30 overflow child threads in session-1 so bottom Inspector items start offscreen.
  const mainConv = state.conversations["conv-session-1"];
  for (let i = 1; i <= 30; i++) {
    const cid = `conv-child-overflow-${i}`;
    const childSummary = {
      ...mainConv.summary,
      conversationId: cid,
      kind: "session_child",
      title: `Inspector overflow thread ${i}`,
      pendingRequestCount: 0,
      updatedAtMs: mainConv.summary.updatedAtMs - i * 1000,
    };
    state.sessions["session-1"].childConversations.push(childSummary);
    state.conversations[cid] = {
      ...mainConv,
      summary: childSummary,
      items: [{
        ...mainConv.items[0],
        itemId: `item-${cid}`,
        conversationId: cid,
        content: `Child body ${i}`,
        createdAtMs: childSummary.updatedAtMs,
      }],
      workRequests: [],
      attempts: [],
      pendingRequests: [],
    };
  }

  const artifacts: ArtifactSummaryDto[] = [
    {
      artifactId: "art-html",
      title: "Architecture diagram",
      mimeType: "text/html",
      latestRev: 1,
      updatedAtMs: Date.now(),
      archived: false,
      createdByConversationId: "conv-session-1",
    },
    {
      artifactId: "art-md",
      title: "Rollout notes",
      mimeType: "text/markdown",
      latestRev: 2,
      updatedAtMs: Date.now(),
      archived: false,
      createdByConversationId: "conv-session-1",
    },
  ];
  const requestedArtifacts: string[] = [];

  const app = await open("./App.tsx", {
    width: 1600,
    height: 700,
    platform: "macos",
    host: {},
    modules: {
      "nsh": {
        "Storage.getItem": async (key: string) => storageMap.get(key) ?? null,
        "Storage.setItem": async (key: string, value: string) => { storageMap.set(key, value); },
      },
      "devcroft/native": {
        ...buildNativeMocks(state),
        "ContentHost.listArtifacts": async () => artifacts,
        "ContentHost.listArtifactRevisions": async () => [],
        "ContentHost.getArtifact": async ({ workspaceId: _ws, artifactId: id, rev }: import("devcroft/native").ContentGetArtifactInput): Promise<ArtifactBodyDto> => {
          requestedArtifacts.push(id);
          const artifact = artifacts.find((item) => item.artifactId === id)!;
          return { artifact, rev, content: `Preview of ${artifact.title}`, assets: [], title: "", sizeBytes: 0 };
        },
      },
    },
  });

  await app.waitFor("Add rate limiting");
  await app.waitFor("label:Navigation mode: NORMAL");

  // --- Finding 1 (P2): Native terminal Left / Ctrl+Q / Mod+Left resolve Ctrl+\ via base_terminal().on_data ---
  await app.keyboard.press("mod+/");
  await app.waitFor("label:Workspace Terminal");
  await app.waitFor("label:Navigation mode: TERMINAL");

  for (const secondKey of ["left", "ctrl+q", "mod+left"]) {
    await app.keyboard.press("ctrl+\\");
    await app.waitFor("⌃\\");
    await app.keyboard.press(secondKey);
    await app.waitUntil(() => !app.shows("⌃\\"));
    await app.keyboard.press("n");
    expect(app.shows("label:Navigation mode: TERMINAL")).toBe(true);
  }

  // Authentic Ctrl+\ Ctrl+n still exits TERMINAL cleanly.
  await app.keyboard.press("ctrl+\\");
  await app.waitFor("⌃\\");
  await app.keyboard.press("ctrl+n");
  await app.waitFor("label:Navigation mode: NORMAL");
  await app.keyboard.press("mod+/");
  await app.waitUntil(() => !app.shows("label:Workspace Terminal"));

  // --- Finding 3 (P2): Offscreen Inspector rows scroll into view on G/k, render cursor highlight, and activate ---
  const inspectorRect = app.layout("label:Session inspector");
  const beforeThreadRect = app.layout("label:Inspector thread: Inspector overflow thread 30");
  expect(inspectorRect).toBeDefined();
  expect(beforeThreadRect?.clipped).toBe(true);

  await app.keyboard.press("ctrl+l");
  await app.keyboard.press("shift+g");
  await app.keyboard.press("a"); // Artifacts header
  await app.keyboard.press("p"); // Empty Pull Requests must not move the cursor.
  await app.keyboard.press("k"); // web checkout
  await app.keyboard.press("k"); // web group
  await app.keyboard.press("k"); // api checkout
  await app.keyboard.press("k"); // api group
  await app.keyboard.press("k"); // Repositories header
  await app.keyboard.press("k"); // Last child thread
  const lastThreadRect = app.layout("label:Inspector thread: Inspector overflow thread 30");
  expect(lastThreadRect).toBeDefined();
  expect(lastThreadRect!.clipped).toBe(false);
  expect(lastThreadRect!.y).toBeGreaterThanOrEqual(inspectorRect!.y);
  expect(lastThreadRect!.y + lastThreadRect!.height).toBeLessThanOrEqual(inspectorRect!.y + inspectorRect!.height);
  expect(app.viewStyle("label:Inspector thread: Inspector overflow thread 30")?.backgroundColor).toBe("#e6efffff");
  await app.keyboard.press("enter");
  await app.waitFor("Child body 30");

  // --- Finding 3 (P2): Offscreen Sidebar rows scroll into view on G and activate ---
  const beforeChatRect = app.layout("label:Overflow chat 35");
  expect(beforeChatRect?.clipped).toBe(true);
  // Move from Inspector -> Center -> Sidebar
  await app.keyboard.press("ctrl+h");
  await app.keyboard.press("ctrl+h");
  await app.keyboard.press("shift+g");
  const lastChatRect = app.layout("label:Overflow chat 35");
  expect(lastChatRect).toBeDefined();
  expect(lastChatRect!.clipped).toBe(false);
  expect(lastChatRect!.y).toBeLessThan(beforeChatRect!.y);
  await app.keyboard.press("enter");
  await app.waitFor("Body for overflow chat 35");

  // --- Finding 2 (P2): Artifacts sidebar format filter ("Markdown") matches rendered list, shows cursor, & opens on Enter ---
  await app.keyboard.press("ctrl+h");
  await app.keyboard.press("a");
  await app.waitFor("Rollout notes");
  await app.keyboard.press("ctrl+h");
  await app.keyboard.press("/");
  await app.waitFor("label:Navigation mode: INSERT");
  await app.type("label:Search artifacts", "Markdown");
  await app.keyboard.press("escape");
  await app.waitFor("label:Navigation mode: NORMAL");
  expect(app.shows("Rollout notes")).toBe(true);
  expect(app.shows("label:Architecture diagram")).toBe(false);
  expect(app.viewStyle("label:Rollout notes")?.backgroundColor).toBe("#e6efffff");
  await app.keyboard.press("enter");
  await app.waitUntil(() => requestedArtifacts.includes("art-md"));
  await app.waitFor("Preview of Rollout notes");
});

test("Simplified Neovim bottom bar shows contextual shortcuts across INSERT, TERMINAL, Inbox, Usage, Model Picker, and prefixes", async () => {
  const state = createFixtureState();
  const storageMap = new Map<string, string>([["devcroft.nav.preset", "neovim"]]);
  const baseMocks = buildNativeMocks(state);

  const unreadOne: InboxItemDto = {
    inboxItemId: "inbox-u-1",
    workspaceId: "ws-other",
    sessionId: "",
    conversationId: "",
    sourceKind: "pull_request_check",
    sourceId: "src-1",
    severity: "info",
    title: "CI checks green on api",
    body: "All checks passed",
    createdAtMs: Date.now() - 10_000,
    updatedAtMs: Date.now() - 10_000,
    readAtMs: 0,
    resolvedAtMs: 0,
  };
  const unreadTwo: InboxItemDto = {
    inboxItemId: "inbox-u-2",
    workspaceId: "ws-other",
    sessionId: "",
    conversationId: "",
    sourceKind: "pull_request_check",
    sourceId: "src-2",
    severity: "info",
    title: "Review requested on web",
    body: "Please review PR #42",
    createdAtMs: Date.now() - 20_000,
    updatedAtMs: Date.now() - 20_000,
    readAtMs: 0,
    resolvedAtMs: 0,
  };
  const inboxItems: InboxItemDto[] = [unreadOne, unreadTwo];
  const runningAgent = {
    attemptId: "att-run-1",
    workspaceId: "ws-1",
    sessionId: "session-1",
    conversationId: "conv-session-1",
    title: "Run cargo test",
    status: "running",
    providerInstanceId: "codex",
    model: "gpt-5.4",
    lockedRepos: ["api"],
    createdAtMs: Date.now() - 5_000,
  };
  let usageFetches = 0;

  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos",
    clock: {},
    host: {},
    modules: {
      "nsh": {
        "Storage.getItem": async (key: string) => storageMap.get(key) ?? null,
        "Storage.setItem": async (key: string, value: string) => { storageMap.set(key, value); },
      },
      "devcroft/native": {
        ...baseMocks,
        "HostBridge.getUsageSummary": async ({ profileId: _profileId, refreshCodex }: import("devcroft/native").AppGetUsageSummaryInput) => {
          if (refreshCodex) usageFetches += 1;
          return [];
        },
        "InboxHost.list": async ({ globalNotifications: global }: import("devcroft/native").InboxListInput) => global
          ? {
              items: inboxItems.map((i) => ({ ...i })),
              unreadCount: inboxItems.filter((i) => !i.readAtMs).length,
              highWaterSeq: 5,
            }
          : { items: [], unreadCount: 0, highWaterSeq: 5 },
        "InboxHost.listAgentSessions": async () => ({
          sessions: [runningAgent],
          attention: [],
        }),
        "InboxHost.markRead": async ({ inboxItemId: id, read }: import("devcroft/native").InboxMarkReadInput) => {
          const found = inboxItems.find((i) => i.inboxItemId === id);
          if (found) {
            found.readAtMs = read ? Date.now() : 0;
            found.updatedAtMs = Date.now();
          }
          return found ? { ...found } : unreadOne;
        },
      },
    },
  });

  await app.waitFor("Add rate limiting");
  await app.waitFor("label:Navigation mode: NORMAL");

  // 1. No Flash ('f') and no Leader ('space') / Which-Key popup.
  await app.keyboard.press("f");
  expect(app.shows("label:Navigation mode: NORMAL")).toBe(true);
  await app.keyboard.press("space");
  expect(app.shows("label:Navigation mode: NORMAL")).toBe(true);
  expect(app.shows("label:Which-key shortcuts")).toBe(false);

  // 2. Non-leader prefix (']') shows continuations right in the bottom bar and cancels on Esc.
  await app.keyboard.press("]");
  await app.waitFor("label:Shortcut m: Next turn");
  await app.waitFor("label:Shortcut esc: Cancel");
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("label:Shortcut m: Next turn"));

  // 3. INSERT mode shows composer shortcuts and 'esc: Normal'.
  await app.keyboard.press("i");
  await app.waitFor("label:Navigation mode: INSERT");
  await app.waitFor("label:Shortcut ↵: Send");
  await app.waitFor("label:Shortcut esc: Normal");
  await app.keyboard.press("escape");
  await app.waitFor("label:Navigation mode: NORMAL");

  // 4. TERMINAL mode shows repo switch + tab + escape shortcuts, and switches repo via mod+shift+].
  await app.keyboard.press("mod+/");
  await app.waitFor("label:Workspace Terminal");
  await app.waitFor("label:Navigation mode: TERMINAL");
  await app.waitFor("label:Shortcut ⇧⌘[/]: Repo");
  await app.waitFor("label:Shortcut ⌘T: New tab");
  await app.waitFor("label:Shortcut ⌘⎋: Exit");
  const openTermCallsBefore = state.calls.filter((c) => c.name === "TerminalHost.open").length;
  await app.keyboard.press("mod+shift+]");
  await app.waitUntil(() =>
    state.calls.filter((c) => c.name === "TerminalHost.open").length > openTermCallsBefore,
  );
  await app.keyboard.press("mod+escape");
  await app.waitFor("label:Navigation mode: NORMAL");
  await app.keyboard.press("mod+/");
  await app.waitUntil(() => !app.shows("label:Workspace Terminal"));

  // 5. Inbox dialog ('m'): navigates running agents and updates in priority order.
  await app.keyboard.press("m");
  await app.waitFor("label:Inbox notifications");
  await app.waitFor("CI checks green on api");
  await app.waitFor("label:Shortcut x: Stop");
  await app.keyboard.press("j");
  await app.waitFor("label:Shortcut j/k: Move");
  await app.waitFor("label:Shortcut r: Mark read");
  await app.waitFor("label:Shortcut R: Mark all read");
  await app.waitFor("label:Shortcut esc: Close");

  // Press 'r' to mark the currently focused unread message as read.
  await app.keyboard.press("r");
  await app.waitUntil(() => unreadOne.readAtMs > 0);
  expect(unreadTwo.readAtMs).toBe(0);
  await app.host.send("devcroft:inbox_event", {
    seq: 6,
    scope: "global-inbox",
    kind: "inbox_item_updated",
    payloadJson: inboxEventJson({ item: { ...unreadOne }, unreadCount: 1 }),
    resnapshotRequired: false,
  });
  await app.waitFor("label:Mark CI checks green on api as unread");

  // Press 'R' (Shift+r) to mark all remaining unread messages as read.
  await app.keyboard.press("shift+r");
  await app.waitUntil(() => unreadTwo.readAtMs > 0);
  await app.host.send("devcroft:inbox_event", {
    seq: 7,
    scope: "global-inbox",
    kind: "inbox_item_updated",
    payloadJson: inboxEventJson({ item: { ...unreadTwo }, unreadCount: 0 }),
    resnapshotRequired: false,
  });
  await app.waitUntil(() => !app.shows("label:Shortcut R: Mark all read"));

  // Move up from updates to the running agent.
  await app.keyboard.press("k");
  await app.keyboard.press("k");
  await app.waitFor("Run cargo test");
  await app.waitFor("label:Shortcut x: Stop");
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("label:Inbox notifications"));

  // 6. Usage dialog ('u'): shows refresh, fold, profiles, close; pressing 'r' refreshes usage.
  await app.keyboard.press("u");
  await app.waitFor("id:usage-limits-popover");
  await app.waitFor("label:Shortcut r: Refresh");
  await app.waitFor("label:Shortcut p: Profiles");
  await app.waitFor("label:Shortcut esc: Close");
  await app.waitUntil(() => usageFetches > 0);
  const fetchesBefore = usageFetches;
  await app.keyboard.press("r");
  await app.waitUntil(() => usageFetches > fetchesBefore);
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("id:usage-limits-popover"));

  // 7. Model picker ('M'): shows model/effort/close shortcuts on the bottom bar.
  await app.keyboard.press("shift+m");
  await app.waitFor("label:Search models");
  await app.waitFor("label:Shortcut esc: Close");
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("label:Search models"));
});

test("Navigation Phase 4: pure Vim motion/text-object/diff/rich helpers and live <Editor> Vim engine", async () => {
  // 1. Pure unit checks for Vim motions, brackets, char-find, text objects, diff lines, and rich textblocks.
  const lines = splitLines([
    "fn check(val: &str) {",
    "    let msg = \"hello world\";",
    "    let arr = [1, 2, 3];",
    "}",
    "",
    "fn next_block() {}",
  ].join("\n"));

  expect(moveWordForward(lines, { line: 0, column: 0 }, 1)).toEqual({ line: 0, column: 3 });
  expect(moveWordBackward(lines, { line: 0, column: 9 }, 1)).toEqual({ line: 0, column: 8 });
  expect(moveWordEnd(lines, { line: 0, column: 3 }, 1)).toEqual({ line: 0, column: 7 });
  expect(findMatchingBracket(lines, { line: 0, column: 8 })).toEqual({ line: 0, column: 18 });
  expect(findMatchingBracket(lines, { line: 0, column: 20 })).toEqual({ line: 3, column: 0 });
  expect(findCharOnLine(lines, { line: 1, column: 4 }, "f", "\"")).toEqual({ line: 1, column: 14 });
  expect(findCharOnLine(lines, { line: 1, column: 4 }, "t", "\"")).toEqual({ line: 1, column: 13 });
  expect(moveParagraph(lines, { line: 0, column: 0 }, 1)).toEqual({ line: 4, column: 0 });
  expect(wordAtPosition(lines, { line: 0, column: 4 })).toBe("check");

  expect(findTextObjectRange(lines, { line: 1, column: 16 }, "i", "\"")).toEqual({
    start: { line: 1, column: 15 },
    end: { line: 1, column: 26 },
  });
  expect(findTextObjectRange(lines, { line: 0, column: 10 }, "i", "(")).toEqual({
    start: { line: 0, column: 9 },
    end: { line: 0, column: 18 },
  });
  expect(findTextObjectRange(lines, { line: 2, column: 16 }, "i", "[")).toEqual({
    start: { line: 2, column: 15 },
    end: { line: 2, column: 22 },
  });
  expect(findTextObjectRange(lines, { line: 1, column: 9 }, "i", "w")).toEqual({
    start: { line: 1, column: 8 },
    end: { line: 1, column: 11 },
  });

  const samplePatch = [
    "diff --git a/a.rs b/a.rs",
    "--- a/a.rs",
    "+++ b/a.rs",
    "@@ -1,2 +1,3 @@",
    " line1",
    "-old2",
    "+new2",
    "+new3",
  ].join("\n");
  expect(extractDiffSideLines(samplePatch, "new")).toEqual(["line1", "new2", "new3"]);
  expect(extractDiffSideLines(samplePatch, "old")).toEqual(["line1", "old2"]);

  const blocks = collectRichTextblocks({
    type: "doc",
    content: [
      { type: "heading", attrs: { level: 1 }, content: [{ type: "text", text: "Title" }] },
      { type: "paragraph", content: [{ type: "text", text: "Second line" }] },
    ],
  });
  expect(blocks).toEqual([
    { nodeStart: 0, nodeEnd: 7, start: 1, end: 6, text: "Title" },
    { nodeStart: 7, nodeEnd: 20, start: 8, end: 19, text: "Second line" },
  ]);

  // 2. Live <Editor> Vim integration in Neovim preset (Repository editor: unlocked writable buffer)
  const state = createFixtureState();
  state.files["session_repo:session-1:repo-api:src/limiter.rs"] = {
    content: [
      "const first = \"alpha\";",
      "const second = \"beta\";",
      "const third = \"gamma\";",
    ].join("\n"),
    sha: "sha-api-unlocked",
    readOnly: false,
    lockedByAttemptId: "",
  };
  state.sessions["session-1"].repos[0].writeLockAttemptId = "";
  const storageMap = new Map<string, string>([["devcroft.nav.preset", "neovim"]]);

  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos",
    clock: {},
    host: {},
    modules: {
      "nsh": {
        "Storage.getItem": async (key: string) => storageMap.get(key) ?? null,
        "Storage.setItem": async (key: string, value: string) => { storageMap.set(key, value); },
      },
      "devcroft/native": buildNativeMocks(state),
    },
  });

  await app.waitFor("Add rate limiting");
  await app.waitFor("label:Navigation mode: NORMAL");

  // Open the global editor via 'e', open src/limiter.rs, and focus the editor pane via Ctrl-l.
  await app.keyboard.press("e");
  await app.waitFor("label:Editor checkout");
  await app.press("label:Folder src");
  await app.waitFor("label:Open file limiter.rs");
  await app.press("label:Open file limiter.rs");
  const editorSel = "label:Repository code editor: limiter.rs";
  await app.waitFor(editorSel);
  // Move from sidebar into editor-code via Ctrl-l -> focuses <Editor> in E-NORMAL.
  await app.keyboard.press("ctrl+l");
  await app.waitFor("label:Navigation mode: E-NORMAL");

  // Move down to line 2 (j) and delete line (dd), then undo (u) and redo (Ctrl-r) and undo (u).
  await app.keyboard.press("j");
  await app.keyboard.press("d");
  await app.keyboard.press("d");
  await app.waitUntil(() => !String(app.value(editorSel)).includes("const second"));

  await app.keyboard.press("u");
  await app.waitUntil(() => String(app.value(editorSel)).includes("const second"));

  await app.keyboard.press("ctrl+r");
  await app.waitUntil(() => !String(app.value(editorSel)).includes("const second"));

  await app.keyboard.press("u");
  await app.waitUntil(() => String(app.value(editorSel)).includes("const second"));

  // Yank line (yy) and put below (p), verifying clipboard + duplicate line.
  await app.keyboard.press("y");
  await app.keyboard.press("y");
  await app.keyboard.press("p");
  await app.waitUntil(() => String(app.value(editorSel)).split("const second").length === 3);
  expect((app.clipboard() ?? "").includes("const second")).toBe(true);

  // Undo duplicate, enter VISUAL mode (v), return to E-NORMAL with Esc, then enter INSERT (i), type, Esc -> E-NORMAL.
  await app.keyboard.press("u");
  await app.keyboard.press("v");
  await app.waitFor("label:Navigation mode: VISUAL");
  await app.keyboard.press("escape");
  await app.waitFor("label:Navigation mode: E-NORMAL");

  await app.keyboard.press("shift+v");
  await app.waitFor("label:Navigation mode: V-LINE");
  await app.keyboard.press("escape");
  await app.waitFor("label:Navigation mode: E-NORMAL");

  await app.keyboard.press("shift+a");
  await app.waitFor("label:Navigation mode: INSERT");
  for (const k of ["space", "/", "/", "space", "o", "k"]) {
    await app.keyboard.press(k);
  }
  await app.keyboard.press("escape");
  await app.waitFor("label:Navigation mode: E-NORMAL");
  expect(String(app.value(editorSel)).includes("// ok")).toBe(true);

  // Ex command ':w' saves the buffer via ContentHost.saveFile.
  await app.keyboard.press("shift+;");
  await app.waitFor("label:Vim ex command");
  await app.type("label:Vim ex command", "w");
  await app.keyboard.press("enter");
  await app.waitUntil(() => state.calls.some((c) => c.name === "ContentHost.saveFile"));
  await app.waitFor("label:Navigation mode: E-NORMAL");

  // Seamless handoff back to app panes via Ctrl-h -> NORMAL on sidebar.
  await app.keyboard.press("ctrl+h");
  await app.waitFor("label:Navigation mode: NORMAL");

  // Re-focus editor via Ctrl-l -> E-NORMAL, and verify E-NORMAL shows editor shortcuts on the bottom bar.
  await app.keyboard.press("ctrl+l");
  await app.waitFor("label:Navigation mode: E-NORMAL");
  await app.waitFor("label:Shortcut i/a/o: Insert");
  await app.keyboard.press("space");
  expect(app.shows("label:Navigation mode: E-NORMAL")).toBe(true);
});

test("Navigation Phase 4: <DiffView> Vim navigation (hunks, files, fold, V-LINE yank/attach) and <RichEditor> Wiki Vim layer", async () => {
  const state = createFixtureState();
  const storageMap = new Map<string, string>([["devcroft.nav.preset", "neovim"]]);

  // Seed a 2-file task diff so ]f / [f, ]c / [c, za, and v -> y / c all exercise real diff data.
  state.diffs["against_base:"] = {
    ...state.diffs["against_base:"],
    repos: [
      {
        ...state.diffs["against_base:"].repos[0],
        unifiedPatch: [
          "diff --git a/src/limiter.rs b/src/limiter.rs",
          "--- a/src/limiter.rs",
          "+++ b/src/limiter.rs",
          "@@ -1,2 +1,4 @@",
          " pub fn check_limit() -> bool {",
          "+    let budget = 10;",
          "+    budget > 0",
          " }",
          "diff --git a/src/metrics.rs b/src/metrics.rs",
          "--- a/src/metrics.rs",
          "+++ b/src/metrics.rs",
          "@@ -1,1 +1,2 @@",
          " pub fn emit() {}",
          "+pub fn count() {}",
        ].join("\n"),
      },
    ],
  };

  const wikiInstall: WikiSummaryDto = { slug: "guides/install", title: "Install Guide", tags: ["setup"] };
  const wikiAuth: WikiSummaryDto = { slug: "guides/auth", title: "Auth Guide", tags: ["security"] };
  const wikiPage: WikiEntryDto = {
    summary: wikiInstall,
    source: "---\ntitle: Install Guide\ntags: [setup]\n---\nFirst paragraph\n\nSecond paragraph\n",
    markdown: "First paragraph\n\nSecond paragraph\n",
    contentSha256: "wiki-p4-sha",
    backlinks: [],
  };

  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos",
    clock: {},
    host: {},
    modules: {
      "nsh": {
        "Storage.getItem": async (key: string) => storageMap.get(key) ?? null,
        "Storage.setItem": async (key: string, value: string) => { storageMap.set(key, value); },
      },
      "devcroft/native": {
        ...buildNativeMocks(state),
        "WikiHost.list": async () => [wikiInstall, wikiAuth],
        "WikiHost.get": async () => wikiPage,
        "WikiHost.search": async () => [wikiInstall, wikiAuth],
      },
    },
  });

  await app.waitFor("Add rate limiting");
  await app.waitFor("label:Navigation mode: NORMAL");

  // --- Part 1: SessionDiff <DiffView> Vim navigation ---
  await app.keyboard.press("d");
  await app.waitFor("label:Diff viewer: limiter.rs");

  await app.waitFor("label:Diff viewer: metrics.rs");
  expect(app.layout("label:Diff viewer: metrics.rs")!.y).toBeGreaterThan(app.layout("label:Diff viewer: limiter.rs")!.y);
  await app.press("Collapse all");
  await app.waitFor("label:Expand diff src/metrics.rs");
  expect(app.shows("label:Diff viewer: limiter.rs")).toBe(false);
  await app.press("Expand all");
  await app.waitFor("label:Diff viewer: limiter.rs");

  // Focus diff-body via Ctrl-l (from diff-files -> diff-body) and navigate files with ]f / [f.
  await app.keyboard.press("ctrl+h");
  await app.keyboard.press("ctrl+l");
  await app.keyboard.press("]");
  await app.keyboard.press("f");
  await app.waitFor("label:Diff viewer: metrics.rs");
  await app.keyboard.press("[");
  await app.keyboard.press("f");
  await app.waitFor("label:Diff viewer: limiter.rs");

  // Hunk jump (]c / [c) and fold toggle (za) execute cleanly without error.
  await app.keyboard.press("]");
  await app.keyboard.press("c");
  await app.keyboard.press("[");
  await app.keyboard.press("c");
  await app.keyboard.press("z");
  await app.keyboard.press("a");
  await app.keyboard.press("z");
  await app.keyboard.press("a");

  // Visual line selection (v -> j -> y yanks selected diff lines to clipboard & returns to NORMAL).
  await app.keyboard.press("v");
  await app.waitFor("label:Navigation mode: V-LINE");
  await app.keyboard.press("j");
  await app.waitFor("Lines 2–3 selected");
  await app.keyboard.press("y");
  await app.waitFor("label:Navigation mode: NORMAL");
  await app.waitFor("label:Status feedback toast");
  expect((app.clipboard() ?? "").length).toBeGreaterThan(0);

  // Visual line selection (v -> c) attaches selected diff lines to chat composer.
  await app.keyboard.press("v");
  await app.waitFor("label:Navigation mode: V-LINE");
  await app.waitFor("label:Shortcut c: Attach");
  await app.waitFor("label:Shortcut esc: Normal");
  await app.keyboard.press("c");
  await app.waitFor("label:Navigation mode: NORMAL");
  await app.waitUntil(() => String(app.value("label:Message")).includes("@api/src/limiter.rs:L"));

  // --- Part 2: Wiki <RichEditor> Vim layer + [[wiki-link]] suggestion coexistence ---
  await app.keyboard.press("w");
  await app.press("label:General");
  await app.press("label:Knowledge Wiki");
  await app.waitFor("guides");
  await app.press("guides");
  await app.waitFor("Install Guide");
  await app.press("Install Guide");
  await app.waitFor("label:Wiki rich editor");

  // Focus RichEditor via Ctrl-h (wiki-tree) -> Ctrl-l (wiki-body) -> enters E-NORMAL via RichEditorPlugin.
  await app.keyboard.press("ctrl+h");
  await app.keyboard.press("ctrl+l");
  await app.waitFor("label:Navigation mode: E-NORMAL");

  // Press 'dd' in E-NORMAL -> deletes first paragraph and copies it to clipboard; 'u' restores it.
  await app.keyboard.press("d");
  await app.keyboard.press("d");
  await app.waitUntil(() => app.clipboard() === "First paragraph");
  await app.keyboard.press("u");

  // Press 'i' -> enters INSERT -> typing '[[' opens wiki-link suggestion popup cleanly!
  await app.keyboard.press("i");
  await app.waitFor("label:Navigation mode: INSERT");
  for (const k of ["[", "[", "shift+a", "u", "t", "h"]) {
    await app.keyboard.press(k);
  }
  await app.waitFor("guides/auth");

  // First Escape dismisses the [[wiki-link]] popup while staying in INSERT; second Escape returns to E-NORMAL.
  await app.keyboard.press("escape");
  await app.waitFor("label:Navigation mode: INSERT");
  await app.keyboard.press("escape");
  await app.waitFor("label:Navigation mode: E-NORMAL");

  // Ctrl-h seamlessly hands off from Wiki RichEditor back to wiki-tree (NORMAL).
  await app.keyboard.press("ctrl+h");
  await app.waitFor("label:Navigation mode: NORMAL");
});

test("Navigation Phase 4 review regressions: EOF cc, charwise visual, 2d3w, counted G, async :w/:wq, diff line numbers, V-LINE ownership/gg/init-race, and PR hunk outer scroll", async () => {
  // --- Follow-up Findings 1 & 2 (P2): Serialized later-hunk visual init + async yank session isolation ---
  let resolveHunks!: (value: Array<{ index: number; oldStart: number; oldLines: number; newStart: number; newLines: number; file: number }>) => void;
  let resolveCurrentHunk!: (value: number | null) => void;
  let resolveSelectedText!: (value: string) => void;
  const publishedRanges: Array<DiffLineRange | null> = [];
  const mockDiffRef = {
    hunks: () => new Promise((r) => { resolveHunks = r; }),
    currentHunk: () => new Promise((r) => { resolveCurrentHunk = r; }),
    setSelectedLines: (r?: DiffLineRange | null) => { publishedRanges.push(r ?? null); },
    selectedText: () => new Promise<string>((r) => { resolveSelectedText = r; }),
  } as unknown as DiffViewRef;

  const prevPreset = "default" as const;
  setNavigationPreset("neovim");
  const delayedPatch = [
    "diff --git a/a.rs b/a.rs",
    "--- a/a.rs",
    "+++ b/a.rs",
    "@@ -1,2 +1,3 @@",
    " one",
    "+two",
    "+three",
    "@@ -20,2 +21,3 @@",
    " four",
    "+five",
    "+six",
  ].join("\n");
  const diffCtrl = createDiffVisualController({
    paneId: "diff-body",
    getDiffRef: () => mockDiffRef,
    getPatch: () => delayedPatch,
    onSelectionChange: () => {},
  });
  // 1a. Fast visual movement from a LATER hunk (newStart = 3) before hunks()/currentHunk() resolve
  //     must anchor on the later hunk (3..4), NOT provisional first-hunk offset (0..1).
  diffCtrl.start();
  diffCtrl.move(1);
  resolveHunks([
    { index: 0, oldStart: 0, oldLines: 2, newStart: 0, newLines: 3, file: 0 },
    { index: 1, oldStart: 2, oldLines: 2, newStart: 3, newLines: 3, file: 0 },
  ]);
  resolveCurrentHunk(1);
  await new Promise((r) => setTimeout(r, 0));
  expect(publishedRanges[publishedRanges.length - 1]).toEqual({ side: "new", start: 3, end: 4 });

  // 1b. Fast commit ('c') before async init resolves must attach the later hunk's range (3..3).
  diffCtrl.clear();
  const committed: DiffLineRange[] = [];
  diffCtrl.start();
  diffCtrl.commit((range) => committed.push(range));
  resolveHunks([
    { index: 0, oldStart: 0, oldLines: 2, newStart: 0, newLines: 3, file: 0 },
    { index: 1, oldStart: 2, oldLines: 2, newStart: 3, newLines: 3, file: 0 },
  ]);
  resolveCurrentHunk(1);
  await new Promise((r) => setTimeout(r, 0));
  expect(committed).toEqual([{ side: "new", start: 3, end: 3 }]);

  // 2. An earlier async selectedText() yank resolving after a NEW visual session started must NOT clear the new session.
  diffCtrl.start();
  resolveHunks([
    { index: 0, oldStart: 0, oldLines: 2, newStart: 0, newLines: 3, file: 0 },
    { index: 1, oldStart: 2, oldLines: 2, newStart: 3, newLines: 3, file: 0 },
  ]);
  resolveCurrentHunk(1);
  await new Promise((r) => setTimeout(r, 0));
  diffCtrl.yank();
  const staleYankResolve = resolveSelectedText;
  expect(diffCtrl.isActive()).toBe(false);
  diffCtrl.start();
  resolveHunks([
    { index: 0, oldStart: 0, oldLines: 2, newStart: 0, newLines: 3, file: 0 },
    { index: 1, oldStart: 2, oldLines: 2, newStart: 3, newLines: 3, file: 0 },
  ]);
  resolveCurrentHunk(0);
  await new Promise((r) => setTimeout(r, 0));
  expect(diffCtrl.isActive()).toBe(true);
  expect(navigationMode()).toBe("editor_visual_line");
  const rangeBeforeStaleYank = publishedRanges[publishedRanges.length - 1];
  staleYankResolve("five");
  await new Promise((r) => setTimeout(r, 0));
  expect(diffCtrl.isActive()).toBe(true);
  expect(navigationMode()).toBe("editor_visual_line");
  expect(publishedRanges[publishedRanges.length - 1]).toEqual(rangeBeforeStaleYank);
  diffCtrl.dispose();
  setNavigationPreset(prevPreset);

  // --- Findings 1, 2, 3, 4, 10: Live <Editor> Vim regressions ---
  const state = createFixtureState();
  const words30 = Array.from({ length: 30 }, (_, i) => `word${i + 1}`).join(" ");
  state.files["session_repo:session-1:repo-api:src/limiter.rs"] = {
    content: [
      "one",
      "two",
      "three",
      "four",
    ].join("\n"),
    sha: "sha-lines-4",
    readOnly: false,
    lockedByAttemptId: "",
  };
  state.files["session_repo:session-1:repo-api:src/words.txt"] = {
    content: `${words30}\nabcdef`,
    sha: "sha-words",
    readOnly: false,
    lockedByAttemptId: "",
  };
  state.files["session_repo:session-1:repo-api:src/blank.txt"] = {
    content: "\nalpha",
    sha: "sha-blank",
    readOnly: false,
    lockedByAttemptId: "",
  };
  state.sessions["session-1"].repos[0].writeLockAttemptId = "";

  // Seed a SessionDiff whose hunk starts at file line 100 (for Finding 5) and has multiple lines (for Finding 9).
  state.diffs["against_base:"] = {
    ...state.diffs["against_base:"],
    repos: [
      {
        ...state.diffs["against_base:"].repos[0],
        unifiedPatch: [
          "diff --git a/src/limiter.rs b/src/limiter.rs",
          "--- a/src/limiter.rs",
          "+++ b/src/limiter.rs",
          "@@ -100,2 +100,4 @@",
          " fn context_100() {}",
          "+let added_101 = 1;",
          "+let added_102 = 2;",
          " fn context_103() {}",
        ].join("\n"),
      },
    ],
  };

  const prMultiHunk: PullRequestDto = {
    taskIds: [],
    pullRequestId: "pr-hunk-1",
    workspaceId: "ws-1",
    workspaceRepoId: "repo-api",
    prNumber: 77,
    title: "Multi-hunk PR scroll check",
    author: "alice",
    state: "open",
    baseRef: "main",
    headRef: "feat/hunks",
    baseOid: "aaaa1111",
    headOid: "bbbb2222",
    watched: false,
    sessionId: "session-1",
    checksJson: "[]",
    syncedAtMs: Date.now(),
    url: "https://github.com/acme/api/pull/77",
    refreshError: "",
    body: "",
    isDraft: false,
    reviewDecision: "",
    participating: true,
    authoredByMe: false,
    reviewRequested: false,
    labels: [],
    additions: 0,
    deletions: 0,
    unresolvedThreads: 0,
    repoName: "api",
    updatedAtMs: Date.now(),
  };
  const prMultiHunkPatch = [
    "diff --git a/src/hunks.rs b/src/hunks.rs",
    "--- a/src/hunks.rs",
    "+++ b/src/hunks.rs",
    "@@ -1,2 +1,20 @@",
    " fn top_hunk() {",
    ...Array.from({ length: 18 }, (_, i) => `+    let pad_${i} = ${i};`),
    " }",
    "@@ -100,2 +118,20 @@",
    " fn middle_hunk() {",
    ...Array.from({ length: 18 }, (_, i) => `+    let mid_${i} = ${i};`),
    " }",
    "@@ -200,2 +236,4 @@",
    " fn bottom_hunk() {",
    "+    let sentinel_bottom_hunk = 999;",
    "+    sentinel_bottom_hunk",
    " }",
  ].join("\n");

  let failSave = true;
  const baseMocks = buildNativeMocks(state);
  const origSaveFile = baseMocks["ContentHost.saveFile"];
  const storageMap = new Map<string, string>([["devcroft.nav.preset", "neovim"]]);

  const app = await open("./App.tsx", {
    width: 1440,
    height: 760,
    platform: "macos",
    host: {},
    modules: {
      "nsh": {
        "Storage.getItem": async (key: string) => storageMap.get(key) ?? null,
        "Storage.setItem": async (key: string, value: string) => { storageMap.set(key, value); },
      },
      "devcroft/native": {
        ...baseMocks,
        "ContentHost.saveFile": async (...args: unknown[]) => {
          if (failSave) throw new Error("disk full");
          return (origSaveFile as (...a: unknown[]) => Promise<unknown>)(...args);
        },
        "ContentHost.listPullRequests": async () => [prMultiHunk],
        "ContentHost.getPullRequest": async () => prMultiHunk,
        "ContentHost.getPullRequestDiff": async () => ({
          pullRequestId: prMultiHunk.pullRequestId,
          baseOid: prMultiHunk.baseOid,
          headOid: prMultiHunk.headOid,
          diffText: "",
          files: [{
            path: "src/hunks.rs",
            oldPath: "",
            status: "modified",
            additions: 38,
            deletions: 0,
            patch: prMultiHunkPatch,
          }],
        }),
      },
    },
  });

  await app.waitFor("Add rate limiting");
  await app.waitFor("label:Navigation mode: NORMAL");

  // Open the global editor -> src/limiter.rs ("one\ntwo\nthree\nfour")
  await app.keyboard.press("e");
  await app.waitFor("label:Editor checkout");
  await app.press("label:Folder src");
  await app.waitFor("label:Open file limiter.rs");
  await app.press("label:Open file limiter.rs");
  const limiterSel = "label:Repository code editor: limiter.rs";
  await app.waitFor(limiterSel);
  await app.keyboard.press("ctrl+l");
  await app.waitFor("label:Navigation mode: E-NORMAL");

  // Finding 4 (P2): Counted '2G' jumps to line 2 ("two"), NOT EOF ("four") -> 'x' deletes 't' from "two"!
  await app.keyboard.press("2");
  await app.keyboard.press("shift+g");
  await app.keyboard.press("x");
  await app.waitUntil(() => String(app.value(limiterSel)) === "one\nwo\nthree\nfour");
  await app.keyboard.press("u");
  await app.waitUntil(() => String(app.value(limiterSel)) === "one\ntwo\nthree\nfour");

  // Finding 1 (P1): Changing final line ('G' -> 'cc') preserves preceding line ("three") and enters INSERT!
  await app.keyboard.press("shift+g");
  await app.keyboard.press("c");
  await app.keyboard.press("c");
  await app.waitFor("label:Navigation mode: INSERT");
  await app.waitUntil(() => String(app.value(limiterSel)) === "one\ntwo\nthree\n");
  await app.keyboard.press("escape");
  await app.waitFor("label:Navigation mode: E-NORMAL");

  // Finding 10 (P2): ':w' and ':wq' do NOT report success or close tab when saveFile fails!
  await app.keyboard.press("shift+;");
  await app.waitFor("label:Vim ex command");
  await app.type("label:Vim ex command", "w");
  await app.keyboard.press("enter");
  await app.waitFor("Save failed");
  expect(app.shows("Saved buffer")).toBe(false);

  await app.keyboard.press("shift+;");
  await app.waitFor("label:Vim ex command");
  await app.type("label:Vim ex command", "wq");
  await app.keyboard.press("enter");
  await app.waitFor("Save failed");
  // Tab must stay open on save failure.
  expect(app.shows(limiterSel)).toBe(true);

  // When save succeeds, ':w' reports "Saved buffer".
  failSave = false;
  await app.keyboard.press("shift+;");
  await app.waitFor("label:Vim ex command");
  await app.type("label:Vim ex command", "w");
  await app.keyboard.press("enter");
  await app.waitFor("Saved buffer");

  // Switch to src/words.txt for Findings 2 & 3.
  await app.press("label:Open file words.txt");
  const wordsSel = "label:Repository code editor: words.txt";
  await app.waitFor(wordsSel);
  await app.keyboard.press("ctrl+l");
  await app.waitFor("label:Navigation mode: E-NORMAL");

  // Finding 3 (P1): '2d3w' multiplies counts (2 * 3 = 6 words), leaving 'word7' (NOT 'word24')!
  await app.keyboard.press("2");
  await app.keyboard.press("d");
  await app.keyboard.press("3");
  await app.keyboard.press("w");
  await app.waitUntil(() => String(app.value(wordsSel)).startsWith("word7 "));

  // Finding 2 (P1): Characterwise visual 'v' -> 'l' -> 'd' on "abcdef" deletes "ab", leaving "cdef" (NOT "def")!
  await app.keyboard.press("j");
  await app.keyboard.press("0");
  await app.keyboard.press("v");
  await app.waitFor("label:Navigation mode: VISUAL");
  await app.keyboard.press("l");
  await app.keyboard.press("d");
  await app.waitFor("label:Navigation mode: E-NORMAL");
  await app.waitUntil(() => String(app.value(wordsSel)).endsWith("\ncdef"));

  // Follow-up Finding 3 (P2): Linewise '2yy' -> 'G' -> 'p' preserves selected leading blank line!
  await app.press("label:Open file blank.txt");
  const blankSel = "label:Repository code editor: blank.txt";
  await app.waitFor(blankSel);
  await app.keyboard.press("ctrl+l");
  await app.waitFor("label:Navigation mode: E-NORMAL");
  await app.keyboard.press("2");
  await app.keyboard.press("y");
  await app.keyboard.press("y");
  await app.keyboard.press("shift+g");
  await app.keyboard.press("p");
  await app.waitUntil(() => String(app.value(blankSel)) === "\nalpha\n\nalpha");

  // Leave editor cleanly via Ctrl-h before testing SessionDiff findings.
  await app.keyboard.press("ctrl+h");
  await app.waitFor("label:Navigation mode: NORMAL");

  await app.press("label:Back to session");

  // --- Findings 5, 7, 9: SessionDiff file line mapping, gg in diff visual, and V-LINE pane ownership ---
  await app.keyboard.press("mod+shift+d");
  await app.waitFor("label:Diff viewer: limiter.rs");
  await app.keyboard.press("ctrl+h");
  await app.keyboard.press("ctrl+l");

  // Finding 9 (P2): 'v' -> 'j' -> 'gg' extends selection up to top line (L100–L101)!
  await app.keyboard.press("v");
  await app.waitFor("label:Navigation mode: V-LINE");
  await app.keyboard.press("j");
  await app.waitFor("Lines 101–102 selected");
  await app.keyboard.press("g");
  await app.keyboard.press("g");
  await app.waitFor("Lines 100–101 selected");

  // Finding 5 (P2): 'c' attaches actual file line numbers (L100-L101), NOT excerpt offsets (L1-L2)!
  await app.keyboard.press("c");
  await app.waitFor("label:Navigation mode: NORMAL");
  await app.waitUntil(() => String(app.value("label:Message")).includes("@api/src/limiter.rs:L100-L101"));

  // Finding 7 (P2): Navigating away from SessionDiff via pointer click while V-LINE is active clears V-LINE back to NORMAL!
  await app.waitFor("label:Diff viewer: limiter.rs");
  await app.keyboard.press("ctrl+h");
  await app.keyboard.press("ctrl+l");
  await app.keyboard.press("v");
  await app.waitFor("label:Navigation mode: V-LINE");
  await app.press("label:Close session tools");
  await app.waitFor("label:Navigation mode: NORMAL");
  expect(navigationMode()).toBe("normal");

  // Finding 6 (P2): PR hunk jump (]c) reveals offscreen later hunks inside the outer PR diff Scroll!
  await app.keyboard.press("ctrl+h");
  await app.keyboard.press("p");
  await app.waitFor("label:Open PR #77 Multi-hunk PR scroll check");
  await app.press("label:Open PR #77 Multi-hunk PR scroll check");
  await app.press("label:Open Review");
  await app.waitFor("label:File diff src/hunks.rs");
  await app.waitFor("fn top_hunk() {");
  const outerBefore = app.layout("label:File diff src/hunks.rs");
  expect(outerBefore).toBeDefined();
  await app.keyboard.press("]");
  await app.keyboard.press("c");
  await app.keyboard.press("]");
  await app.keyboard.press("c");
  await app.waitUntil(() => {
    const after = app.layout("label:File diff src/hunks.rs");
    return Boolean(after && outerBefore && after.y < outerBefore.y);
  });
});

test("Navigation Phase 5: KeybindingsHelpModal (? / mod+shift+/), dynamic preset rendering, and Settings shortcut recorder rejecting OS-reserved chords", async () => {
  // 1. Unit checks: keyEventToKeystroke & shortcut validators (OS-reserved + modifier checks).
  const noMods = { control: false, alt: false, shift: false, platform: false, altGraph: false };
  expect(keyEventToKeystroke({ key: "Shift", modifiers: { ...noMods, shift: true } })).toBeNull();
  expect(keyEventToKeystroke({ key: "Meta", modifiers: { ...noMods, platform: true } })).toBeNull();
  expect(keyEventToKeystroke({ key: "Escape", modifiers: { ...noMods, platform: true } })).toBe("mod+escape");
  expect(keyEventToKeystroke({ key: " ", modifiers: { ...noMods, control: true } })).toBe("ctrl+space");
  expect(keyEventToKeystroke({ key: ",", modifiers: noMods })).toBe(",");
  expect(keyEventToKeystroke({ key: "?", modifiers: { ...noMods, shift: true } })).toBe("shift+/");
  expect(keyEventToKeystroke({ key: "F11", modifiers: noMods })).toBe("f11");

  for (const reserved of ["mod+q", "mod+h", "mod+m", "ctrl+mod+f", "ctrl+q", "alt+f4", "f11"]) {
    expect(validateTerminalEscapeKey(reserved).valid).toBe(false);
  }
  expect(validateTerminalEscapeKey("escape").valid).toBe(false);
  expect(validateTerminalEscapeKey("a").valid).toBe(false);
  expect(validateTerminalEscapeKey("ctrl+escape").valid).toBe(true);
  expect(validateTerminalEscapeKey("mod+/").valid).toBe(false);
  expect(validateTerminalEscapeKey("alt+escape").valid).toBe(true);

  // 2. Live integration test starting in Default preset.
  const state = createFixtureState();
  const storageMap = new Map<string, string>([["devcroft.nav.preset", "default"]]);

  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos",
    clock: {},
    host: {},
    modules: {
      "nsh": {
        "Storage.getItem": async (key: string) => storageMap.get(key) ?? null,
        "Storage.setItem": async (key: string, value: string) => { storageMap.set(key, value); },
      },
      "devcroft/native": buildNativeMocks(state),
    },
  });

  await app.waitFor("Add rate limiting");

  // In the Default preset, use the modified help chord so plain '?' stays available for typing.
  await app.keyboard.press("shift+/");
  expect(app.shows("label:Keyboard Shortcuts Help")).toBe(false);

  await app.keyboard.press("mod+shift+/");
  await app.waitFor("label:Keyboard Shortcuts Help");
  await app.waitFor("Default Preset");
  expect(app.shows("NEOVIM PANE & LIST MOTIONS")).toBe(false);

  // Filter shortcuts inside the cheat sheet modal.
  await app.type("label:Filter keyboard shortcuts", "Workspace Terminal");
  await app.waitFor("Toggle Workspace Terminal");
  expect(app.shows("Jump Back")).toBe(false);
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("label:Keyboard Shortcuts Help"));

  // Open Settings -> Keybindings from the help dialog.
  await app.keyboard.press("mod+shift+/");
  await app.waitFor("label:Open Keybindings Settings");
  await app.press("label:Open Keybindings Settings");
  await app.waitFor("label:Keybinding preset: Neovim");
  await app.press("label:Keybinding preset: Neovim");
  await app.waitFor("label:Navigation mode: NORMAL");
  expect(app.shows("label:Record leader key")).toBe(false);

  // Select custom Terminal Escape shortcut ('ctrl+escape') and verify macOS cheat sheet rendering.
  await app.press("label:Terminal escape preset: ctrl+escape");
  await app.waitUntil(() => storageMap.get("devcroft.nav.terminalEscape") === "ctrl+escape");

  await app.keyboard.press("escape");
  await app.waitFor("Add rate limiting");

  // Open cheat sheet via '?' and verify bottom bar shortcuts + dynamic terminal escape '⌃⎋' (no Flash section).
  await app.keyboard.press("shift+/");
  await app.waitFor("label:Keyboard Shortcuts Help");
  await app.waitFor("label:Shortcut /: Filter");
  await app.waitFor("label:Shortcut esc: Close");
  await app.waitFor("Neovim Preset");
  await app.waitFor("NEOVIM PANE & LIST MOTIONS");
  await app.waitFor("DIALOGS & POPOVERS");
  expect(app.shows("FLASH SPATIAL HINTS")).toBe(false);
  await app.waitFor("EDITOR, DIFF & WIKI VIM");
  await app.waitFor("⌃⎋");
  await app.waitFor("Word & line motions (<Editor>)");

  // 3. Live NSH ShortcutInput recording checks.
  const recStorage = new Map<string, string>([["devcroft.nav.preset", "neovim"]]);
  const recApp = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "linux",
    host: {},
    modules: {
      "nsh": {
        "Storage.getItem": async (key: string) => recStorage.get(key) ?? null,
        "Storage.setItem": async (key: string, value: string) => { recStorage.set(key, value); },
      },
      "devcroft/native": buildNativeMocks(createFixtureState()),
    },
  });
  await recApp.waitFor("Add rate limiting");
  await recApp.press("label:Settings");
  await recApp.waitFor("Keybindings");
  await recApp.press("Keybindings");
  await recApp.waitFor("label:Record terminal escape shortcut");

  await recApp.press("label:Record terminal escape shortcut");
  await recApp.waitFor("label:Shortcut esc: Cancel");
  await recApp.keyboard.press("ctrl+escape");
  await recApp.waitUntil(() => recStorage.get("devcroft.nav.terminalEscape") === "ctrl+escape");

  // Recording an OS-reserved chord ('f11') must be rejected and preserve 'ctrl+escape'.
  await recApp.keyboard.press("f11");
  await recApp.waitFor("This shortcut is reserved by the operating system.");
  expect(recStorage.get("devcroft.nav.terminalEscape")).toBe("ctrl+escape");

  // Recording a bare unmodified key ('a') for Terminal Escape must be rejected and preserve 'ctrl+escape'.
  await recApp.keyboard.press("a");
  await recApp.waitFor(
    'Terminal escape "a" must include a modifier (e.g. "mod+escape", "ctrl+escape", "alt+escape") or a function key so typing and bare Esc still reach the terminal.',
  );
  expect(recStorage.get("devcroft.nav.terminalEscape")).toBe("ctrl+escape");

  // Recording cancelled with Escape blurs ShortcutInput cleanly.
  await recApp.keyboard.press("escape");
  await recApp.waitUntil(() => !recApp.shows("label:Shortcut esc: Cancel"));
  await app.waitFor("Wiki <RichEditor> Vim");
  await app.waitFor("h / j / k / l · w / b · 0 / ^ / $ · gg / G · ⌃D / ⌃U");
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("label:Keyboard Shortcuts Help"));
  await app.waitFor("label:Navigation mode: NORMAL");
});

test("startup recovers from a timeout without waiting for profile events", async () => {
  const state = createFixtureState();
  const mocks = buildNativeMocks(state);
  let attempts = 0;
  let subscribing = false;
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos", clock: {},
    modules: { "devcroft/native": {
      ...mocks,
      "HostBridge.connect": async () => {
        if (++attempts === 1) throw new Error("Timeout expired");
        return mocks["HostBridge.connect"]();
      },
      "ThreadHost.subscribeEvents": async (...args: Parameters<typeof mocks["ThreadHost.subscribeEvents"]>) => {
        if (args[0].scope === "host:profiles") {
          subscribing = true;
          return new Promise(() => {});
        }
        return mocks["ThreadHost.subscribeEvents"](...args);
      },
    } },
  });
  await app.waitFor("Add rate limiting");
  expect(app.shows("Retry Connection")).toBe(false);
  expect(attempts).toBe(2);
  expect(subscribing).toBe(true);
});

test("startup keeps recovery controls available after repeated timeouts", async () => {
  let attempts = 0;
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos", clock: {},
    modules: { "devcroft/native": {
      ...buildNativeMocks(createFixtureState()),
      "HostBridge.connect": async () => {
        attempts++;
        throw new Error("Host request timed out");
      },
    } },
  });
  await app.waitFor("label:Retry host connection");
  expect(attempts).toBe(2);
});

test("shows DEV badge, stale host update banner, and one-click host restart recovery", async () => {
  const state = createFixtureState();
  let hostUpdateAvailable = true;
  let failOnce = true;
  let stopCount = 0;
  const mocks = {
    ...buildNativeMocks(state),
    "HostBridge.connect": async () => {
      state.calls.push({ name: "HostBridge.connect", args: [] });
      if (failOnce) {
        failOnce = false;
        throw new Error("incompatible host; stop it before opening this build");
      }
      return {
        hostId: "host-test-1",
        channel: "stable",
        protocolMajor: 6,
        checkoutStrategy: "cow_clone",
        dataDir: state.dataDir.activeDir,
        dataDirOverriddenByEnv: true,
        hostUpdateAvailable,
        devMode: true,
        hostLogPath: `${state.dataDir.activeDir}/logs/host.log`,
      };
    },
    "HostBridge.stopHost": async () => {
      state.calls.push({ name: "HostBridge.stopHost", args: [] });
      stopCount += 1;
      if (stopCount >= 2) {
        hostUpdateAvailable = false;
      }
      return true;
    },
  };

  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": mocks },
  });

  // First connect fails with protocol mismatch -> Restart Host & Retry recovers cleanly.
  await app.waitFor("Unable to connect to Devcroft Host");
  await app.waitFor("label:Restart host and retry connection");
  await app.press("label:Restart host and retry connection");
  await app.waitFor("Add rate limiting");
  expect(stopCount).toBe(1);

  // DEV badge and stale-host update banner are shown when signaled by the host.
  await app.waitFor("DEV");
  await app.waitFor("label:Restart Devcroft host");
  const message = app.layout("id:host-update-message")!;
  const warning = app.layout("id:host-update-text")!;
  expect(message.x).toBeGreaterThanOrEqual(84);
  // The alert icon and gap sit just left of the centered text.
  const offset = warning.x + warning.width / 2 - (message.x + message.width / 2);
  expect(Math.abs(offset)).toBeLessThan(16);
  await app.press("label:Restart Devcroft host");
  await app.waitUntil(() => !app.shows("label:Restart Devcroft host"));
  expect(stopCount).toBe(2);
});

test("Global UI font size uses crisp integer presets and updates settings readout", async () => {
  const {
    FONT_SCALE_PRESETS,
    resetAppFontScale,
    scaleFont,
    scaleLineHeight,
    setAppFontPreset,
  } = await import("./screens/fontScale");

  for (const preset of FONT_SCALE_PRESETS) {
    setAppFontPreset(preset.id);
    for (const base of [10, 11, 11.5, 12, 12.5, 13, 13.5, 14, 15, 16, 20, 24]) {
      const scaled = scaleFont(base);
      expect(Number.isInteger(scaled)).toBe(true);
      expect(scaled).toBeGreaterThanOrEqual(8);
    }
    expect(scaleLineHeight(25, 12)).toBe(Math.round(25 * preset.factor));
    const line = scaleLineHeight(22, 14);
    expect(Number.isInteger(line)).toBe(true);
    expect(line).toBeGreaterThanOrEqual(scaleFont(14) + 2);
  }
  resetAppFontScale();

  const state = createFixtureState();
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });

  await app.waitFor("Add rate limiting");
  await app.press("label:Settings");
  await app.waitFor("Appearance");
  await app.press("Appearance");
  await app.waitFor("App Font Size");
  expect(app.shows("14px")).toBe(true);

  await app.press("label:Font size preset: Large");
  await app.waitUntil(() => app.shows("16px"));

  await app.press("label:Increase font size");
  await app.waitUntil(() => app.shows("18px"));

  await app.press("label:Reset font size");
  await app.waitUntil(() => app.shows("14px"));
});

test("Antigravity composer and settings expose Auto-approve instead of Auto-deny", async () => {
  const { approvalPolicyOptionsForProvider } = await import("./screens/workspaceModels");
  const agyOptions = approvalPolicyOptionsForProvider("antigravity");
  expect(agyOptions.find((o) => o.value === "never")).toEqual({
    value: "never",
    title: "Never (auto-approve)",
    shortLabel: "Auto",
  });

  const state = createFixtureState();
  state.profiles[0].providerInstances[0] = {
    ...state.profiles[0].providerInstances[0],
    providerInstanceId: "pi-antigravity-1",
    provider: "antigravity",
    displayName: "Antigravity Personal",
    defaultModel: "gemini-4-neon",
    defaultEffort: "medium",
    configJson: JSON.stringify({ approval_policy: "on-request", network_access: true }),
  };
  const mocks = buildNativeMocks(state);
  const app = await open("./App.tsx", {
    width: 1180,
    height: 780,
    platform: "macos", clock: { time: Date.now() },
    colorScheme: "light",
    host: {},
    modules: { "devcroft/native": mocks },
  });

  await app.waitFor("Add rate limiting");
  await app.waitFor("label:Turn approval policy");
  expect(app.spanStyle("text:Ask").color).toBe("#14161aff");
  const approvalBackground = () => app.viewStyle("label:Turn approval policy")?.backgroundColor ?? null;
  expect(approvalBackground()).toBe(null);
  await app.press("label:Turn approval policy");
  await app.waitFor("label:Auto-approve");
  expect(approvalBackground()).toBe("#285cae21");
  expect(app.shows("Auto-deny")).toBe(false);
  await app.press("label:Auto-approve");
  await app.clock!.runFor(500);
  expect(approvalBackground()).toBe(null);
  expect(app.spanStyle("text:Auto-approve").color).toBe("#14161aff");
  await app.setColorScheme("dark");
  expect(app.spanStyle("text:Auto-approve").color).toBe("#f4f5f8ff");

  await app.type("label:Message", "Run checks without prompting");
  await app.press("label:Send message");
  await app.waitUntil(() => state.calls.some((c) => c.name === "ThreadHost.enqueueWork"));
  const enqueueCall = state.calls.find((c) => c.name === "ThreadHost.enqueueWork")!;
  const optionsObj = JSON.parse(enqueueCall.args[7] as string);
  expect(optionsObj).toMatchObject({
    approval_policy: "never",
    network_access: true,
  });
});

test("event coalescing: ignores ephemeral command_completed, refreshes sidebar on background settle, and coalesces active lifecycle bursts", async () => {
  const state = createFixtureState();
  const baseMocks = buildNativeMocks(state);
  let wsGetCount = 0;
  let getSessionCount = 0;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos",
    clock: {},
    host: {},
    modules: {
      "devcroft/native": {
        ...baseMocks,
        "WorkspaceHost.get": async (wsId: string) => {
          wsGetCount += 1;
          return baseMocks["WorkspaceHost.get"](wsId);
        },
        "WorkspaceHost.getSession": async ({ workspaceId: wsId, sessionId }: import("devcroft/native").WorkspaceGetSessionInput) => {
          getSessionCount += 1;
          return baseMocks["WorkspaceHost.getSession"]({workspaceId:wsId, sessionId});
        },
      },
    },
  });

  await app.waitFor("Add rate limiting");
  await app.waitFor("Adding token bucket limiter in src/limiter.rs.");
  await app.waitFor("TODAY");
  await app.waitFor("Architecture exploration");
  await app.waitUntil(() => state.calls.some((c) => c.name === "ThreadHost.subscribeEvents"));

  // Phase 1: burst of ephemeral command_completed events triggers zero refreshes.
  wsGetCount = 0;
  getSessionCount = 0;
  app.clock!.pause();
  for (let i = 0; i < 5; i += 1) {
    await app.host.send("devcroft:event", {
      seq: 10 + i,
      scope: "conversation:conv-session-1",
      kind: "command_completed",
      payloadJson: JSON.stringify({
        session_id: "session-1",
        conversation_id: "conv-session-1",
        command: `cargo test --part ${i}`,
        exit_code: 0,
      }),
      resnapshotRequired: false,
    });
  }
  await app.clock!.runFor(200);
  expect(wsGetCount).toBe(0);
  expect(getSessionCount).toBe(0);

  // Phase 2: background session attempt_settled refreshes workspace sidebar without reloading active session.
  state.workspaces[0].sessions[1].title = "Architecture exploration (ready)";
  await app.host.send("devcroft:event", {
    seq: 20,
    scope: "conversation:conv-chat-1",
    kind: "attempt_settled",
    payloadJson: JSON.stringify({ session_id: "session-explore", conversation_id: "conv-chat-1", status: "completed" }),
    resnapshotRequired: false,
  });
  await app.clock!.runFor(120);
  app.clock!.resume();

  await app.host.send("devcroft:inbox_event", {
    seq: 21, scope: "inbox", kind: "inbox_item_upserted", resnapshotRequired: false,
    payloadJson: inboxEventJson({ unreadCount: 1, item: {
      inboxItemId: "background-result", workspaceId: state.workspaces[0].summary.workspaceId,
      sessionId: "session-explore", conversationId: "conv-chat-1", sourceKind: "attempt_completion",
      sourceId: "background-attempt", createdAtMs: Date.now(), readAtMs: 0,
    } }),
  });
  await app.waitFor("Architecture exploration (ready)");
  await app.waitUntil(() => !app.shows("TODAY"));
  await app.clock!.runFor(120);
  expect(wsGetCount).toBe(1);
  expect(getSessionCount).toBe(0);

  // Phase 3: rapid lifecycle event burst on active session coalesces into 1 workspace + 1 session refresh.
  wsGetCount = 0;
  getSessionCount = 0;
  const conv = state.conversations["conv-session-1"];
  conv.summary.activeAttemptStatus = "completed";
  conv.items.push({
    ...conv.items[1],
    itemId: "item-coalesced-settled",
    itemSeq: conv.items.at(-1)!.itemSeq + 1,
    content: "Coalesced burst final settled output.",
  });
  state.workspaces[0].sessions[0].runningThreadCount = 0;
  state.workspaces[0].sessions[0].pendingApprovalCount = 0;

  const burst: EventEnvelopeDto[] = [
    {
      seq: 30,
      scope: "conversation:conv-session-1",
      kind: "attempt_started",
      payloadJson: JSON.stringify({ session_id: "session-1", conversation_id: "conv-session-1" }),
      resnapshotRequired: false,
    },
    {
      seq: 31,
      scope: "conversation:conv-session-1",
      kind: "timeline_item_added",
      payloadJson: JSON.stringify({ conversation_id: "conv-session-1" }),
      resnapshotRequired: false,
    },
    {
      seq: 32,
      scope: "conversation:conv-session-1",
      kind: "timeline_item_added",
      payloadJson: JSON.stringify({ conversation_id: "conv-session-1" }),
      resnapshotRequired: false,
    },
    {
      seq: 33,
      scope: "conversation:conv-session-1",
      kind: "timeline_item_added",
      payloadJson: JSON.stringify({ conversation_id: "conv-session-1" }),
      resnapshotRequired: false,
    },
    {
      seq: 34,
      scope: "conversation:conv-session-1",
      kind: "attempt_settled",
      payloadJson: JSON.stringify({ session_id: "session-1", conversation_id: "conv-session-1", status: "completed" }),
      resnapshotRequired: false,
    },
  ];
  app.clock!.pause();
  for (const env of burst) {
    await app.host.send("devcroft:event", env);
  }
  await app.clock!.runFor(120);
  app.clock!.resume();

  await app.waitFor("Coalesced burst final settled output.");
  await app.clock!.runFor(120);
  expect(wsGetCount).toBe(1);
  expect(getSessionCount).toBe(1);
});

test("dual delivery deduplicates replayed events and preserves repeated live tokens", () => {
  for (const first of ["subscription", "host"] as const) {
    const second = first === "host" ? "subscription" : "host";
    const accept = createEventCursor(10);
    expect(accept(10, first)).toBe(false);
    expect(accept(11, first)).toBe(true);
    expect(accept(11, second)).toBe(false);
    expect(accept(0, first)).toBe(true);
    expect(accept(0, second)).toBe(false);
    expect(accept(0, first)).toBe(true);
    expect(accept(12, second)).toBe(true);
  }
});

test("PR review conversation streams canonical text_delta, tool_activity, and clears on attempt_settled while refreshing snapshot and drafts", async () => {
  const state = createFixtureState();
  const prRecord: PullRequestDto = {
    taskIds: [],
    pullRequestId: "pr-live-77",
    workspaceId: "ws-1",
    workspaceRepoId: "repo-1",
    prNumber: 77,
    title: "Stream PR review events live",
    author: "alice",
    state: "open",
    baseRef: "main",
    headRef: "feat/live-pr-stream",
    baseOid: "aaaa1111bbbb2222",
    headOid: "cccc3333dddd4444",
    watched: false,
    sessionId: "",
    checksJson: "[]",
    syncedAtMs: Date.now(),
    url: "https://github.com/acme/api/pull/77",
    refreshError: "",
    body: "Verifies live streaming in PR review chats.",
    isDraft: false,
    reviewDecision: "REVIEW_REQUIRED",
    participating: true,
    authoredByMe: false,
    reviewRequested: true,
    labels: ["review"],
    additions: 4,
    deletions: 1,
    unresolvedThreads: 0,
    repoName: "api-server",
    updatedAtMs: Date.now(),
  };
  const prDiff: PullRequestDiffDto = {
    pullRequestId: "pr-live-77",
    baseOid: prRecord.baseOid,
    headOid: prRecord.headOid,
    diffText: "",
    files: [
      {
        path: "src/limiter.rs",
        oldPath: "",
        status: "modified",
        additions: 4,
        deletions: 1,
        patch: [
          "diff --git a/src/limiter.rs b/src/limiter.rs",
          "--- a/src/limiter.rs",
          "+++ b/src/limiter.rs",
          "@@ -1,3 +1,6 @@",
          " pub fn check_limit(tokens: u32) -> bool {",
          "-    tokens > 0",
          "+    if tokens == 0 {",
          "+        return false;",
          "+    }",
          "+    true",
          " }",
        ].join("\n"),
      },
    ],
  };

  const prConvId = "conv-pr-77";
  const baseConv = state.conversations["conv-session-1"];
  state.conversations[prConvId] = {
    ...baseConv,
    summary: {
      ...baseConv.summary,
      conversationId: prConvId,
      workspaceId: "ws-1",
      sessionId: "",
      pullRequestId: prRecord.pullRequestId,
      kind: "pr_review",
      title: "PR #77 Review",
      activeBackgroundTaskCount: 0,
      activeAttemptStatus: "running",
      pendingRequestCount: 0,
      blocked: false,
    },
    items: [
      {
        ...baseConv.items[0],
        itemId: "item-pr-user-1",
        conversationId: prConvId,
        itemSeq: 1,
        role: "user",
        kind: "user_message",
        content: "Review this pull request for edge cases.",
      },
    ],
    workRequests: [
      {
        ...baseConv.workRequests[0],
        requestId: "req-pr-77",
        conversationId: prConvId,
        status: "running",
      },
    ],
    attempts: [
      {
        ...baseConv.attempts[0],
        attemptId: "att-pr-77",
        requestId: "req-pr-77",
        status: "running",
      },
    ],
    pendingRequests: [],
    pendingChildRequestIds: [],
  };

  let drafts: PrDraftCommentDto[] = [];
  let prConvGetCount = 0;
  let draftListCount = 0;

  const notice: InboxItemDto = {
    inboxItemId: "inbox-review", workspaceId: "ws-1", sessionId: "", conversationId: "",
    sourceKind: "pull_request_update", sourceId: "pr-live-77:review_requested:123",
    title: "Review requested on PR 77", body: "", severity: "attention", createdAtMs: 123,
    updatedAtMs: 123, readAtMs: 0, resolvedAtMs: 0,
  };
  const baseMocks = buildNativeMocks(state);
  const mocks = {
    ...baseMocks,
    "InboxHost.list": async ({ globalNotifications: global }: import("devcroft/native").InboxListInput) => ({ items: global ? [notice] : [], unreadCount: 1, highWaterSeq: 0 }),
    "InboxHost.markRead": async ({ inboxItemId: id }: import("devcroft/native").InboxMarkReadInput) => {
      expect(id).toBe(notice.inboxItemId);
      notice.readAtMs = Date.now();
      return { ...notice };
    },
    "ContentHost.listPullRequests": async () => [{ ...prRecord }],
    "ContentHost.getPullRequest": async () => ({ ...prRecord }),
    "ContentHost.getPullRequestDiff": async () => ({ ...prDiff }),
    "ContentHost.listPullRequestComments": async () => [],
    "ContentHost.listPrDraftComments": async () => {
      draftListCount += 1;
      return drafts.map((d) => ({ ...d }));
    },
    "ThreadHost.getConversation": async ({ workspaceId: wsId, profileId: profId, conversationId: convId, limit, beforeItemSeq: before }: import("devcroft/native").ThreadGetConversationInput) => {
      if (convId === prConvId) prConvGetCount += 1;
      return baseMocks["ThreadHost.getConversation"]({workspaceId:wsId, profileId:profId, conversationId:convId, limit, beforeItemSeq:before});
    },
  };

  const app = await open("./App.tsx", {
    width: 1600,
    height: 820,
    platform: "macos",
    clock: {},
    host: {},
    modules: { "devcroft/native": mocks },
  });

  await app.waitFor("Add rate limiting");
  await app.press("label:Inbox");
  await app.waitFor("label:Review: Review requested on PR 77");
  expect(notice.readAtMs).toBe(0);
  await app.press("label:Review: Review requested on PR 77");
  await app.waitUntil(() => notice.readAtMs > 0);
  await app.waitFor("PR #77 Review");
  await app.waitFor("Review this pull request for edge cases.");
  await app.waitUntil(() =>
    state.calls.some((c) => c.name === "ThreadHost.subscribeEvents" && c.args[1] === prConvId),
  );

  // Emit canonical host text_delta chunks and tool_activity events.
  // A sequenced chunk can arrive on both the subscription and the host channel.
  const chunk = {
    seq: state.conversations[prConvId].highWaterSeq + 1,
    scope: `conversation:${prConvId}`,
    kind: "text_delta",
    payloadJson: JSON.stringify({ conversation_id: prConvId, text: "Reviewing burst " }),
    resnapshotRequired: false,
  };
  await app.host.send("devcroft:event", chunk);
  await app.host.send("devcroft:event", chunk);
  const live = { ...chunk, seq: 0, payloadJson: JSON.stringify({ conversation_id: prConvId, text: "very " }) };
  for (let i = 0; i < 2; i++) {
    await app.host.send("devcroft:event", live);
  }
  await app.host.send("devcroft:event", {
    seq: 0,
    scope: `conversation:${prConvId}`,
    kind: "text_delta",
    payloadJson: JSON.stringify({ conversation_id: prConvId, text: "limit check." }),
    resnapshotRequired: false,
  });
  await app.waitFor("Reviewing burst very very limit check.");
  expect(app.shows("Reviewing burst Reviewing burst")).toBe(false);

  await app.host.send("devcroft:event", {
    seq: 0,
    scope: `conversation:${prConvId}`,
    kind: "tool_call",
    payloadJson: JSON.stringify({
      conversation_id: prConvId,
      phase: "started",
      tool_call_id: "tc-pr-draft",
      kind: "mcp",
      title: "Drafting PR comment on src/limiter.rs",
      target: "draft_pr_comment",
      timestamp_ms: Date.now(),
    }),
    resnapshotRequired: false,
  });
  const activityLabel = "Drafting PR comment on src/limiter.rs · draft_pr_comment";
  await app.waitFor(activityLabel);

  // Settle attempt with a new agent draft comment and final assistant message.
  state.conversations[prConvId].summary.activeAttemptStatus = "completed";
  state.conversations[prConvId].workRequests[0].status = "completed";
  state.conversations[prConvId].attempts[0].status = "completed";
  state.conversations[prConvId].items.push({
    ...baseConv.items[1],
    itemId: "item-pr-assistant-2",
    conversationId: prConvId,
    itemSeq: 2,
    role: "assistant",
    kind: "assistant_message",
    content: "PR #77 final review summary.",
    attemptId: "att-pr-77",
  });
  drafts = [
    {
      draftId: "draft-agent-live-1",
      pullRequestId: prRecord.pullRequestId,
      authorKind: "agent",
      headOid: prRecord.headOid,
      filePath: "src/limiter.rs",
      lineStart: 4,
      lineEnd: 4,
      side: "RIGHT",
      body: "Check edge case when tokens == 0.",
      status: "draft",
      createdAtMs: Date.now(),
      updatedAtMs: Date.now(),
      submitCommandId: "",
      githubCommentId: "",
      githubReviewId: "",
      submitError: "",
    },
  ];

  prConvGetCount = 0;
  draftListCount = 0;

  app.clock!.pause();
  await app.host.send("devcroft:event", {
    seq: 11,
    scope: `conversation:${prConvId}`,
    kind: "timeline_item_added",
    payloadJson: JSON.stringify({ conversation_id: prConvId }),
    resnapshotRequired: false,
  });
  await app.host.send("devcroft:event", {
    seq: 12,
    scope: `conversation:${prConvId}`,
    kind: "attempt_settled",
    payloadJson: JSON.stringify({ conversation_id: prConvId, status: "completed" }),
    resnapshotRequired: false,
  });
  await app.clock!.runFor(120);
  app.clock!.resume();

  await app.waitFor("PR #77 final review summary.");
  await app.waitFor("Check edge case when tokens == 0.");
  await app.waitUntil(() => !app.shows("Reviewing burst very very limit check."));
  await app.waitUntil(() => !app.shows(activityLabel));
  expect(prConvGetCount).toBe(1);
  expect(draftListCount).toBe(1);
  await app.dropFiles("id:conversation-composer", ["file:///tmp/pr%20review.png"]);
  await app.waitFor("label:Attached image pr review.png");
  await app.press("label:Send message");
  await app.waitUntil(() => state.calls.some(c => c.name === "ThreadHost.enqueueWork" && c.args[3] === prConvId && c.args[8] === ""));
});

test("General Chats batches rapid text_delta chunks and clears live buffers on attempt_settled", async () => {
  const state = createFixtureState();
  const reads: string[] = [];
  let completion: InboxItemDto;
  const mocks = {
    ...buildNativeMocks(state),
    "InboxHost.markRead": async ({ inboxItemId: id }: import("devcroft/native").InboxMarkReadInput) => {
      reads.push(id);
      return { ...completion, readAtMs: Date.now() };
    },
  };

  const app = await open("./App.tsx", {
    width: 1100,
    height: 760,
    platform: "macos", clock: { time: Date.now() },
    host: {},
    modules: { "devcroft/native": mocks },
  });

  await app.waitFor("Add rate limiting");
  await app.press("label:Workspace");
  await app.press("label:General");
  await app.waitFor("Host access (unsandboxed)");

  await app.press("label:New General Chat");
  await app.waitFor("Start a general chat with full host access (no workspace repository context; actions require approval).");

  await app.type("label:Message", "Test streaming");
  await app.keyboard.press("enter");
  await app.waitFor("Test streaming");
  const generalConv = Object.values(state.conversations).find((c) => c.summary.kind === "general");
  expect(generalConv).toBeDefined();
  const convId = generalConv!.summary.conversationId;

  generalConv!.summary.activeAttemptStatus = "running";
  generalConv!.attempts = [
    {
      ...state.conversations["conv-session-1"].attempts[0],
      attemptId: "att-general-live",
      requestId: "req-general-live",
      status: "running",
    },
  ];
  await app.host.send("devcroft:event", {
    seq: 1,
    scope: "profile:prof-work",
    kind: "attempt_started",
    payloadJson: JSON.stringify({ conversation_id: convId }),
    resnapshotRequired: false,
  });
  await app.waitFor("Working…");

  // The host stream delivers deltas in order. Dispatch them without any render waits.
  for (const text of ["First chunk, ", "second chunk, ", "third chunk."]) {
    await app.host.send("devcroft:event", {
      seq: 0,
      scope: `conversation:${convId}`,
      kind: "text_delta",
      payloadJson: JSON.stringify({ conversation_id: convId, text }),
      resnapshotRequired: false,
    });
  }
  await app.host.send("devcroft:event", {
    seq: 0,
    scope: `conversation:${convId}`,
    kind: "tool_call",
    payloadJson: JSON.stringify({
      conversation_id: convId,
      phase: "started",
      tool_call_id: "tc-hosts",
      kind: "read",
      title: "Checking /etc/hosts",
      target: "/etc/hosts",
      timestamp_ms: Date.now(),
    }),
    resnapshotRequired: false,
  });

  await app.waitFor("First chunk, second chunk, third chunk.");
  await app.waitFor("Checking /etc/hosts");

  generalConv!.summary.activeAttemptStatus = "completed";
  generalConv!.attempts[0].status = "completed";
  generalConv!.items.push({
    ...state.conversations["conv-session-1"].items[1],
    itemId: "item-general-settled",
    conversationId: convId,
    itemSeq: 1,
    role: "assistant",
    kind: "assistant_message",
    content: "Final general chat reply.",
    attemptId: "att-general-live",
  });
  await app.host.send("devcroft:event", {
    seq: 2,
    scope: `conversation:${convId}`,
    kind: "attempt_settled",
    payloadJson: JSON.stringify({ conversation_id: convId, status: "completed" }),
    resnapshotRequired: false,
  });

  await app.waitFor("Final general chat reply.");
  completion = {
    inboxItemId: "general-completion", workspaceId: "", sessionId: "", conversationId: convId,
    sourceKind: "attempt_completion", sourceId: "att-general-live", severity: "info",
    title: "General result", body: "", createdAtMs: 1, updatedAtMs: 1, readAtMs: 0, resolvedAtMs: 0,
  };
  await app.host.send("devcroft:inbox_event", {
    seq: 3, scope: "inbox", kind: "inbox_item_upserted", resnapshotRequired: false,
    payloadJson: inboxEventJson({ item: completion, unreadCount: 1 }),
  });
  await app.waitUntil(() => reads.includes("general-completion"));
  await app.waitUntil(() => !app.shows("First chunk, second chunk, third chunk."));
  await app.waitUntil(() => !app.shows("Checking /etc/hosts"));
});

test("dirty session indicator refreshes on workspace events and focus without 2.5s idle polling", async () => {
  const state = createFixtureState();
  const baseMocks = buildNativeMocks(state);
  let dirtySessionIds: string[] = [];
  let dirtyCalls = 0;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos",
    clock: {},
    host: {},
    modules: {
      "devcroft/native": {
        ...baseMocks,
        "WorkspaceHost.listDirtySessions": async () => {
          dirtyCalls += 1;
          return dirtySessionIds;
        },
      },
    },
  });

  await app.waitFor("Add rate limiting");
  await app.waitUntil(() => dirtyCalls >= 1);
  const afterInit = dirtyCalls;

  // Idle for 5000ms must trigger 0 extra polls (no 2.5s polling loop).
  app.clock!.pause();
  await app.clock!.runFor(5000);
  expect(dirtyCalls).toBe(afterInit);

  // Rapid event burst (file_saved + attempt_settled) coalesces into a single debounced refresh.
  dirtySessionIds = ["session-1"];
  await app.host.send("devcroft:event", {
    seq: 50,
    scope: "workspace:ws-1",
    kind: "file_saved",
    payloadJson: JSON.stringify({ session_id: "session-1" }),
    resnapshotRequired: false,
  });
  await app.host.send("devcroft:event", {
    seq: 51,
    scope: "conversation:conv-session-1",
    kind: "attempt_settled",
    payloadJson: JSON.stringify({ session_id: "session-1", conversation_id: "conv-session-1", status: "completed" }),
    resnapshotRequired: false,
  });
  await app.clock!.runFor(300);
  expect(dirtyCalls).toBe(afterInit + 1);
  app.clock!.resume();
  await app.waitFor("uncommitted changes");

  // Pausing lifecycle stops fallback polling even past 20s.
  app.clock!.pause();
  await app.setLifecycle("inactive");
  await app.clock!.runFor(25_000);
  expect(dirtyCalls).toBe(afterInit + 1);

  // Returning to active refreshes immediately and clears the indicator.
  dirtySessionIds = [];
  await app.setLifecycle("active");
  app.clock!.resume();
  await app.waitUntil(() => dirtyCalls === afterInit + 2 && !app.shows("uncommitted changes"));
});

test("TitleBar headers keep sidebar toggle and header controls interactive across Sessions, Tasks, Pull Requests, and Artifacts", async () => {
  const state = createFixtureState();
  const baseMocks = buildNativeMocks(state);
  const taskSummary = state.tickets[0];
  const artifactSummary: ArtifactSummaryDto = {
    artifactId: "art-titlebar-1",
    title: "TitleBar Verification Notes",
    mimeType: "text/markdown",
    latestRev: 1,
    updatedAtMs: Date.now(),
    archived: false,
    createdByConversationId: "",
  };
  let delayRefresh = false;
  let resumeRefresh: (() => void) | undefined;
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos",
    clock: {},
    host: {},
    modules: {
      "devcroft/native": {
        ...baseMocks,
        "TaskHost.get": async () => {
          if (delayRefresh) await new Promise<void>((resolve) => { resumeRefresh = resolve; });
          return {
            summary: { ...taskSummary },
            description: "Verify TitleBar header controls.",
            subtasks: [],
            comments: [],
            sessions: [],
            artifacts: [],
            pullRequests: [],
          };
        },
        "ContentHost.listArtifacts": async () => [{ ...artifactSummary }],
        "ContentHost.listArtifactRevisions": async () => [
          {
            rev: 1,
            summary: "Initial revision",
            authorKind: "user",
            createdAtMs: Date.now(),
          },
        ],
        "ContentHost.getArtifact": async (): Promise<ArtifactBodyDto> => ({
          artifact: { ...artifactSummary },
          rev: 1,
          content: "# TitleBar Verification\n\nHeader controls stay accessible.",
          assets: [], title: "", sizeBytes: 0,
        }),
      },
    },
  });

  // Sessions: toggle sidebar closed and open via TitleBar control
  await app.waitFor("Add rate limiting");
  const pickerX = app.layout("label:Workspace")!.x;
  expect(pickerX).toBeGreaterThanOrEqual(76);
  expect(pickerX).toBeLessThan(110);
  await app.waitFor("label:Hide sidebar");
  await app.press("label:Hide sidebar");
  await app.waitFor("label:Show sidebar");
  await app.waitFor("label:Workspace");
  await app.press("label:Show sidebar");
  await app.waitFor("label:Hide sidebar");

  const tabBounds = app.layout("label:Workspace sections")!;
  const sidebarToggleBounds = app.layout("label:Hide sidebar")!;
  const checkTabBounds = (toggleLabel = "label:Hide sidebar") => {
    const bounds = app.layout("label:Workspace sections")!;
    expect(bounds.y).toBe(tabBounds.y);
    expect(bounds.x).toBeGreaterThan(sidebarToggleBounds.x + sidebarToggleBounds.width);
    expect(bounds.width).toBeGreaterThan(140);
    const toggle = app.layout(toggleLabel)!;
    expect(toggle.x).toBe(sidebarToggleBounds.x);
    expect(toggle.y).toBe(sidebarToggleBounds.y);
    expect(toggle.width).toBe(sidebarToggleBounds.width);
    expect(toggle.height).toBe(sidebarToggleBounds.height);
  };

  // Tasks: toggle task list sidebar closed and open via TitleBar control
  await app.press("label:Workspace Tasks");
  await app.waitFor("label:Hide task list");
  checkTabBounds("label:Hide task list");
  await app.press("label:Hide task list");
  await app.waitFor("label:Show task list");
  await app.press("label:New Task");
  await app.waitFor("label:New task title");
  await app.press("label:Cancel new task");
  await app.waitFor("label:Hide task list");

  await app.type("label:Task comment", "Draft before switching");
  delayRefresh = true;
  await app.press("label:Sessions");
  app.clock!.pause();
  const returning = app.press("label:Workspace Tasks");
  await app.waitUntil(() => !!resumeRefresh);
  const retainedComment = app.value("label:Task comment");
  resumeRefresh!();
  app.clock!.resume();
  await returning;
  expect(retainedComment).toBe("Draft before switching");

  // Pull Requests: toggle PR views sidebar closed and open via TitleBar control
  await app.press("label:Pull Requests");
  await app.waitFor("label:Hide pull request views");
  await app.waitFor("All Pull Requests");
  checkTabBounds("label:Hide pull request views");
  await app.keyboard.press("mod+f");
  await app.keyboard.press("z");
  expect(app.value("label:Search pull requests")).toBe("z");
  await app.press("label:Sessions");
  await app.press("label:Pull Requests");
  expect(app.value("label:Search pull requests")).toBe("z");
  await app.press("label:Clear PR search");
  await app.press("label:Hide pull request views");
  await app.waitFor("label:Show pull request views");
  await app.waitFor("label:Pull request actions");
  await app.press("label:Show pull request views");
  await app.waitFor("label:Hide pull request views");

  // Artifacts: toggle artifacts sidebar closed and open via TitleBar control
  await app.press("label:Workspace Artifacts");
  checkTabBounds();
  await app.waitFor("label:Revision history");
  checkTabBounds();
  await app.waitFor("label:Hide sidebar");
  await app.press("label:Hide sidebar");
  await app.waitFor("label:Show sidebar");
  await app.waitFor("label:Revision history");
  await app.press("label:Show sidebar");
  await app.waitFor("label:Hide sidebar");

  await app.press("label:Editor");
  checkTabBounds();
  await app.press("label:Sessions");
  checkTabBounds();
});

test("workspace tabs accept consecutive presses without rebuilding the full sidebar and transcript", async () => {
  const state = createFixtureState();
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos", clock: { time: Date.now() }, host: {},
    modules: { "devcroft/native": {
      ...buildNativeMocks(state),
      "TaskHost.get": async () => ({
        summary: state.tickets[0], description: "Task details", subtasks: [],
        comments: [], sessions: [], artifacts: [], pullRequests: [],
      }),
    } },
  });
  await app.waitFor("Add rate limiting");
  for (const label of ["Workspace Tasks", "Pull Requests", "Workspace Artifacts", "Editor"]) {
    await app.press(`label:${label}`);
    expect(app.accessibility(`label:${label}`)?.selected).toBe(true);
  }

  // Rebuilding the entire session sent 1197 native mount items on this fixture.
  const before = app.workCounts().mountItems;
  await app.press("label:Sessions");
  expect(app.accessibility("label:Sessions")?.selected).toBe(true);
  expect(app.workCounts().mountItems - before).toBeLessThan(950);

  await Promise.all([
    app.press("label:Workspace Tasks"),
    app.press("label:Pull Requests"),
  ]);
  // Concurrent presses have no ordering guarantee. Issue the final selection last.
  await app.press("label:Editor");
  await app.waitFor("Read-only mirror");
  expect(app.accessibility("label:Editor")?.selected).toBe(true);
});

test("inspector defaults open at 1600 pt, respects manual resizes, reading column, focus mode, and page shortcuts", async () => {
  const app = await open("./App.tsx", {
    width: 1599, height: 900, platform: "macos", clock: {},
    modules: { "devcroft/native": buildNativeMocks(createFixtureState()) },
  });
  const toggle = "label:Toggle session inspector";
  const handle = "label:Resize session inspector";
  await app.waitFor(toggle);
  expect(app.shows("label:Resize sidebar")).toBe(true);
  expect(app.shows(handle)).toBe(false);

  // Composer uses 740px reading column at 1500px and 1920px.
  await app.setViewport(1500, 900);
  await app.waitFor("id:conversation-composer");
  expect(app.layout("id:conversation-composer")!.width).toBe(740);
  await app.setViewport(1920, 900);
  expect(app.layout("id:conversation-composer")!.width).toBe(740);

  await app.setViewport(1600, 900);
  await app.waitFor(handle);
  await app.setViewport(1440, 900);
  await app.waitUntil(() => !app.shows(handle));

  await app.press(toggle);
  await app.waitFor(handle);
  await app.setViewport(1700, 900);
  await app.setViewport(1440, 900);
  expect(app.shows(handle)).toBe(true);
  await app.press(toggle);
  await app.setViewport(1600, 900);
  expect(app.shows(handle)).toBe(false);

  // Reopen inspector at 1600, verify centered tabs, focus mode (mod+.), and mod+1..5 page shortcuts.
  await app.press(toggle);
  await app.waitFor("label:Threads & Reviews");
  const tabs = app.layout("label:Workspace sections")!;
  const first = app.layout("label:Hide sidebar")!;
  const last = app.layout(toggle)!;
  expect(Math.abs(tabs.x + tabs.width / 2 - (first.x + last.x + last.width) / 2)).toBeLessThan(3);
  await app.keyboard.press("mod+.");
  await app.waitUntil(() => !app.shows("label:Threads & Reviews"));
  expect(app.shows("label:Filter sessions")).toBe(false);
  await app.keyboard.press("mod+.");
  await app.waitFor("label:Filter sessions");
  await app.waitFor("label:Threads & Reviews");
  for (const [key, label] of [["2", "Workspace Tasks"], ["3", "Pull Requests"], ["4", "Workspace Artifacts"],
    ["5", "Editor"], ["1", "Sessions"]]) {
    await app.keyboard.press("mod+" + key);
    await app.waitUntil(() => app.accessibility("label:" + label)?.selected === true);
  }
});

test("workspace tabs share inspector width and visibility independently of the sidebar", async () => {
  const state = createFixtureState();
  const widths = new Map([["devcroft.ui.sessionInspectorWidth", "360"]]);
  const app = await open("./App.tsx", {
    width: 1600, height: 900, platform: "macos", clock: { time: Date.now() },
    modules: {
      "nsh": {
        "Storage.getItem": async (key: string) => widths.get(key) ?? null,
        "Storage.setItem": async (key: string, value: string) => { widths.set(key, value); },
      },
      "devcroft/native": {
        ...buildNativeMocks(state),
        "TaskHost.get": async () => ({
          summary: state.tickets[0], description: "", subtasks: [], comments: [],
          sessions: [], artifacts: [], pullRequests: [],
        }),
      },
    },
  });
  const inspector = "label:Session inspector";
  const handle = "label:Resize session inspector";
  const toggle = "label:Toggle session inspector";
  await app.waitUntil(() => app.layout(inspector)?.width === 360);
  const sidebar = app.layout("label:Resize sidebar")!.x;
  await app.drag(handle, { x: -80, y: 0 });
  const width = app.layout(inspector)!.width;
  expect(width).toBeGreaterThan(360);
  expect(app.layout("label:Resize sidebar")!.x).toBe(sidebar);
  await app.waitUntil(() => widths.get("devcroft.ui.sessionInspectorWidth") === String(width));
  await app.press("label:Pull Requests");
  await app.waitUntil(() => app.layout("label:Pull request inspector")?.width === width);
  await app.drag("label:Resize PR review chat", { x: 45, y: 0 });
  const resized = app.layout("label:Pull request inspector")!.width;
  expect(resized).toBeLessThan(width);
  await app.press("label:Workspace Tasks");
  await app.waitUntil(() => app.layout("label:Task inspector")?.width === resized);
  await app.press("label:Toggle task inspector");
  await app.press("label:Sessions");
  await app.waitFor(toggle);
  expect(app.shows(handle)).toBe(false);
  await app.press(toggle);
  await app.waitUntil(() => app.layout(inspector)?.width === resized);
  expect(app.layout("label:Resize sidebar")!.x).toBe(sidebar);
  await app.press("label:Hide sidebar");
  await app.press("label:Pull Requests");
  await app.waitFor("label:Show pull request views");
  await app.press("label:Show pull request views");
  await app.waitUntil(() => app.layout("label:Resize sidebar")?.x === sidebar);
});

test("sidebar settings stays aligned with search across workspace title lengths", async () => {
  for (const scale of ["default", "xlarge"]) {
    const state = createFixtureState();
    state.workspaces[0].summary.name = "UI";
    const app = await open("./App.tsx", {
      width: 1440, height: 900, platform: "macos", clock: { time: Date.now() }, host: {},
      modules: {
        "devcroft/native": buildNativeMocks(state),
        "nsh": { "Storage.getItem": async (key: string) => key === "devcroft.ui.fontScale" ? scale : null },
      },
    });
    await app.waitFor("Add rate limiting");
    const settings = app.layout("label:Settings")!;
    const shortcut = app.layout("⌘F")!;
    expect(Math.abs(settings.x + settings.width / 2 - shortcut.x - shortcut.width / 2)).toBeLessThanOrEqual(3);

    const longName = "Workspace with a title much wider than the sidebar";
    state.workspaces[0].summary.name = longName;
    await app.host.send("devcroft:event", {
      seq: 1, scope: "workspace:ws-1", kind: "task_updated", payloadJson: "{}", resnapshotRequired: false,
    });
    await app.waitFor(longName);
    const picker = app.layout("label:Workspace")!;
    expect(app.layout("label:Settings")!.x).toBe(settings.x);
    expect(picker.x + picker.width).toBeLessThanOrEqual(settings.x);

    await app.press("label:Hide sidebar");
    await app.waitFor("label:Show sidebar");
    await app.waitFor("label:Workspace >> text:Work");
    const dropdown = app.layout("label:Workspace")!;
    const toggle = app.layout("label:Show sidebar")!;
    const add = app.layout("label:New Session")!;
    const tabs = app.layout("label:Workspace sections")!;
    expect(dropdown.x).toBeGreaterThanOrEqual(76);
    expect(toggle.x - dropdown.x - dropdown.width).toBeGreaterThanOrEqual(12);
    expect(add.x + add.width).toBeLessThan(tabs.x);
    await app.press("label:Workspace");
    await app.waitFor("label:New Workspace");
    await app.keyboard.press("escape");
    await app.press("label:Show sidebar");
    await app.waitFor("label:Hide sidebar");
  }
});

test("workspace and session tools preserve the shared sidebar width across header changes", async () => {
  const state = createFixtureState();
  const baseMocks = buildNativeMocks(state);
  const taskSummary = state.tickets[0];
  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos", clock: { time: Date.now() },
    host: {},
    modules: {
      "nsh": {
        "Storage.getItem": async (key: string) => (key === "devcroft.ui.sidebarWidth" ? "312" : null),
        "Storage.setItem": async () => {},
      },
      "devcroft/native": {
        ...baseMocks,
        "TaskHost.get": async () => ({
          summary: { ...taskSummary },
          description: "Shared sidebar geometry check.",
          subtasks: [],
          comments: [],
          sessions: [],
          artifacts: [],
          pullRequests: [],
        }),
      },
    },
  });

  await app.waitFor("Add rate limiting");
  await app.waitUntil(() => Math.round(app.layout("label:Resize sidebar")?.x ?? 0) >= 300);

  for (const width of [1440, 1100]) {
    if (width !== 1440) await app.setViewport(width, 900);

    const expectedHandle = app.layout("label:Resize sidebar")!;
    const expectedPicker = app.layout("label:Workspace")!;
    const expectedFooter = app.layout("label:Workspace utilities")!;

    const expectSharedSidebar = () => {
      const inset = app.shows("label:Close session tools") ? 13 : 0;
      const handle = app.layout("label:Resize sidebar")!;
      const picker = app.layout("label:Workspace")!;
      expect(handle.x).toBe(expectedHandle.x + inset);
      expect(picker.x).toBe(expectedPicker.x + inset);
      expect(picker.y).toBe(expectedPicker.y + inset);
      expect(picker.width).toBe(expectedPicker.width);
      expect(picker.height).toBe(expectedPicker.height);
      const tabs = app.layout("label:Workspace sections")!;
      const footer = app.layout("label:Workspace utilities")!;
      expect(tabs.x).toBeGreaterThan(handle.x);
      // With both panes docked the compact header moves the tabs to a second row.
      expect(tabs.y).toBe(width === 1100 && tabs.y > footer.y ? 52 + inset : footer.y);
      expect(tabs.width).toBeGreaterThan(140);
      if (tabs.y === footer.y) expect(footer.x).toBeGreaterThan(tabs.x + tabs.width);
      expect(footer.y).toBe(expectedFooter.y + inset);
      // The group includes page-specific actions and the inspector toggle.
      expect(footer.x + footer.width).toBeLessThanOrEqual(width);
      expect(footer.width).toBeGreaterThanOrEqual(app.layout("label:Inbox")!.width);
    };

    // Switch across all 5 workspace tabs
    await app.press("label:Workspace Tasks");
    await app.waitFor("label:Task list");
    expectSharedSidebar();

    await app.press("label:Pull Requests");
    await app.waitFor("label:Hide pull request views");
    expectSharedSidebar();

    await app.press("label:Workspace Artifacts");
    await app.waitFor("label:Hide sidebar");
    expectSharedSidebar();

    await app.press("label:Editor");
    await app.waitFor(width === 1440 ? "Read-only mirror" : "label:Repository editor");
    expectSharedSidebar();

    await app.press("label:Sessions");
    await app.waitFor("label:Conversation messages");
    expectSharedSidebar();

    // Switch across Session sub-tabs (Diff, Editor, Chat)
    await app.keyboard.press("mod+shift+d");
    await app.waitFor("label:Diff changed files");
    expect(app.layout("label:Resize sidebar")!.x).toBe(expectedHandle.x);
    expect(app.layout("label:Filter changed files")!.y).toBeGreaterThan(app.layout("label:Session diff toolbar")!.y);
    await app.waitFor("label:Search in Files");

    await app.press("label:Editor");
    await app.waitFor("label:Editor checkout");
    expectSharedSidebar();
    await app.keyboard.press("mod+shift+f");
    await app.waitFor("label:Search in files query");
    await app.keyboard.press("escape");
    if (app.shows("label:Search in files query")) await app.keyboard.press("escape");
    await app.waitUntil(() => !app.shows("label:Search in files query"));
    await app.waitFor("label:Editor checkout");
    expectSharedSidebar();

    await app.press("label:Back to session");
    await app.waitFor("label:Conversation messages");
    expectSharedSidebar();
  }
});

test("checkout trees group by source and keep ambiguous, detached and circular checkouts reachable", () => {
  const [api, web] = createFixtureState().sessions["session-1"].repos;
  const checkout = (id: string, branchName: string, baseRef: string) =>
    ({ ...api, workspaceRepoId: id, branchName, baseRef, localBranches: [] });
  const groups = checkoutGroups([
    checkout("child", "icons", "refs/remotes/origin/inspector"),
    web,
    checkout("parent", "inspector", "origin/main"),
    checkout("sibling", "keys", "refs/heads/main"),
    checkout("detached", "", "release"),
  ], []);
  expect(groups.map((group) => group.count)).toEqual([3, 1]);
  expect(groups[0].rows.map((row) => [row.label, row.guides])).toEqual([
    ["main", []], ["inspector", [true]], ["icons", [true]], ["keys", [false]],
    ["release", []], ["detached", [false]],
  ]);
  expect(groups[1].rows.map((row) => row.label)).toEqual(["main", web.branchName]);

  const edgeCases = checkoutGroups([
    checkout("a", "a", "b"), checkout("b", "b", "a"), checkout("same", "main", "origin/main"),
    checkout("dup1", "dup", "main"), checkout("dup2", "dup", "main"), checkout("other", "child", "dup"),
  ], [])[0].rows;
  expect(edgeCases.filter((row) => row.repo).map((row) => row.repo!.workspaceRepoId).sort())
    .toEqual(["a", "b", "dup1", "dup2", "other", "same"]);
  expect(edgeCases.find((row) => row.label === "child")?.guides).toEqual([false]);
});

function stackPr(prNumber: number, headRef: string, baseRef: string): PullRequestDto {
  return {
    pullRequestId: `pr-${prNumber}`, workspaceId: "ws-1", sessionId: "session-1",
    workspaceRepoId: "repo-api", repoName: "api", headRef, baseRef, prNumber,
    title: `Review ${headRef}`, author: "emruz", state: "open", watched: false,
    baseOid: "aaaa1111", headOid: "cccc3333", syncedAtMs: 1000, updatedAtMs: 1000,
    isDraft: false, checksJson: "[]", url: "", refreshError: "", body: "", reviewDecision: "",
    participating: false, authoredByMe: true, reviewRequested: false, taskIds: [], labels: [],
    additions: 0, deletions: 0, unresolvedThreads: 0,
  };
}

test("checkout trees carry the main guide past single descendants to the next sibling", () => {
  const [api] = createFixtureState().sessions["session-1"].repos;
  const [tree] = checkoutGroups([
    { ...api, branchName: "nested-1", baseRef: "child-1", localBranches: [] },
  ], [], [
    stackPr(1, "child-1", "main"),
    stackPr(2, "nested-1", "child-1"),
    stackPr(3, "nested-2", "nested-1"),
    stackPr(4, "child-2", "main"),
  ]);
  expect(tree.rows.map((row) => [row.label, row.guides, row.straight])).toEqual([
    ["main", [], false],
    ["child-1", [true], false],
    ["nested-1", [true], true],
    ["nested-2", [true], true],
    ["child-2", [false], false],
  ]);
});

test("checkout trees share PR ancestors, reuse real checkouts and isolate sources", () => {
  const [api, web] = createFixtureState().sessions["session-1"].repos;
  api.localBranches = [];
  web.localBranches = [];
  const prs = [
    stackPr(4, "right", "shared"), stackPr(2, "shared", "first"), stackPr(1, "first", "main"),
    stackPr(3, "left", "shared"), stackPr(5, "unrelated", "main"),
    { ...stackPr(6, "left", "stale"), state: "merged" },
    { ...stackPr(7, "left", "other"), workspaceRepoId: "repo-web" },
  ];
  const groups = checkoutGroups([
    { ...api, diffBaseRef: "shared", branchName: "left" },
    { ...api, diffBaseRef: "shared", branchName: "right", workspaceRepoId: "second" },
    { ...api, branchName: "first", workspaceRepoId: "third" },
    { ...web, branchName: "left" },
  ], [], prs);
  expect(groups[0].count).toBe(5);
  expect(groups[0].rows.map((row) => [row.label, row.pr?.prNumber ?? 0, row.guides])).toEqual([
    ["main", 0, []], ["unrelated", 5, [true]], ["first", 1, [false]], ["shared", 2, [false]],
    ["left", 3, [false, true]], ["right", 4, [false, false]],
  ]);
  expect(groups[0].rows[2].repo?.workspaceRepoId).toBe("third");
  expect(groups[1].rows.map((row) => row.label)).toEqual(["main", "left"]);
});

test("checkout trees preserve the configured base for incomplete, ambiguous or circular PR stacks", () => {
  const repo = { ...createFixtureState().sessions["session-1"].repos[0], branchName: "tip", localBranches: [] };
  const tip = stackPr(2, "tip", "first");
  const first = stackPr(1, "first", "main");
  const labels = (prs: PullRequestDto[], baseRef = "origin/main") =>
    checkoutGroups([{ ...repo, baseRef }], [], prs)[0].rows.map((row) => row.label);
  expect(labels([tip])).toEqual(["main", "tip"]);
  expect(labels([tip, { ...first, state: "closed" }])).toEqual(["main", "tip"]);
  expect(labels([tip, first, stackPr(3, "tip", "other")])).toEqual(["main", "first", "tip"]);
  expect(labels([tip, stackPr(3, "first", "tip")])).toEqual(["main", "tip", "first"]);
  expect(labels([tip, first], "release")).toEqual(["main", "first", "release", "tip"]);
});

test("session branches include local work, count repeated names once and retain PR-only history", () => {
  const state = createFixtureState();
  const api = state.sessions["session-1"].repos[0];
  const source = { ...state.workspaces[0].repos[0], defaultBranch: "trunk" };
  const repo = { ...api, branchName: "tip", baseRef: "origin/trunk", localBranches: ["trunk", "tip", "scratch"] };
  const prs = [
    { ...stackPr(12, "old", "trunk"), state: "merged" },
    { ...stackPr(9, "old", "obsolete"), state: "merged" },
    { ...stackPr(8, "closed", "trunk"), state: "closed" },
  ];
  const [group] = checkoutGroups([repo, { ...repo, workspaceRepoId: "copy" }], [source], prs);
  expect(group.count).toBe(3);
  expect(group.rows.map((row) => row.label)).toEqual(["trunk", "old", "tip", "tip", "scratch"]);
  expect(group.rows[1].pr?.prNumber).toBe(12);
  expect(group.rows[4].local).toBe(true);
  const [history] = checkoutGroups([], [source], prs);
  expect(history.count).toBe(1);
  expect(history.rows.map((row) => row.label)).toEqual(["trunk", "old"]);
});

test("inspector shows two merged sibling branches and identifies the checkout", async () => {
  const state = createFixtureState();
  const session = state.sessions["session-1"];
  session.repos = [{ ...session.repos[0], branchName: "second", localBranches: ["main", "first", "second"], writeLockAttemptId: "" }];
  session.pullRequests = [
    { ...stackPr(133, "second", "main"), state: "merged" },
    { ...stackPr(132, "first", "main"), state: "merged" },
  ];
  const app = await open("./App.tsx", {
    width: 1600, height: 900, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });
  const tree = "label:Repository: api >> ";
  await app.waitFor(tree + "text:2 branches");
  expect(app.shows(tree + "label:Review PR #132 for first >> text:#132")).toBe(true);
  expect(app.shows(tree + "label:Checked out · #133 merged · second")).toBe(true);
  expect(app.layout(tree + "text:first")!.x).toBe(app.layout(tree + "text:second")!.x);
  expect(app.count(tree + "text:second")).toBe(1);
  expect(app.count(tree + "label:Diff: api")).toBe(0);
  expect(app.shows(tree + "label:Repository card: api >> text:#133")).toBe(true);
  expect(app.shows(tree + "text:+12")).toBe(false);
  expect(app.shows(tree + "text:-2")).toBe(false);
  await app.hover(tree + "label:Repository card: api");
  for (const action of ["Review", "Terminal", "Editor"]) {
    expect(app.viewStyle(tree + `label:${action}: PR #133`)!.effectiveOpacity).toBe(1);
  }
  await app.press(tree + "label:Terminal: PR #133");
  await app.waitFor("label:Workspace terminal tab api-1");
  expect(state.terminals[0].cwd).toBe("/tmp/ws/sessions/session-1/repos/api");
});

test("PR branch tools switch in place before opening the editor or terminal", async () => {
  const state = createFixtureState();
  const session = state.sessions["session-1"];
  session.repos = [{ ...session.repos[0], branchName: "second", localBranches: ["main", "first", "second"], writeLockAttemptId: "" }];
  session.pullRequests = [stackPr(132, "first", "main"), stackPr(133, "second", "main")];
  const switches: string[] = [];
  const app = await open("./App.tsx", {
    width: 1600, height: 900, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": {
      ...buildNativeMocks(state),
      "WorkspaceHost.switchSessionPrBranch": async (request: import("devcroft/native").WorkspaceSwitchSessionPrBranchInput) => {
        switches.push([request.workspaceId, request.sessionId, request.workspaceRepoId, request.expectedBranch, request.pullRequestId].join("/"));
        if (switches.length === 1) throw new Error("Commit or stash changes before switching branches.");
        session.repos[0].branchName = session.pullRequests.find((pr) => pr.pullRequestId === request.pullRequestId)!.headRef;
        return clone(session);
      },
    } },
  });
  const tree = "label:Repository: api >> ";
  await app.waitFor(tree + "text:first");
  await app.hover(tree + "text:first");
  expect(switches.length).toBe(0);
  await app.press(tree + "label:Terminal: PR #132");
  await app.waitFor("Commit or stash changes before switching branches.");
  expect(state.terminals.length).toBe(0);
  await app.press(tree + "label:Terminal: PR #132");
  await app.waitFor("label:Workspace terminal tab api-1");
  expect(state.terminals[0].cwd).toBe("/tmp/ws/sessions/session-1/repos/api");
  await app.waitFor("label:Workspace terminal checkout >> text:first");
  await app.press("label:Hide terminal");
  await app.hover(tree + "text:second");
  await app.press(tree + "label:Editor: PR #133");
  await app.waitFor("label:Repository editor");
  await app.waitFor("label:Select repository >> text:api");
  expect(switches).toEqual(["ws-1/session-1/repo-api/second/pr-132", "ws-1/session-1/repo-api/second/pr-132", "ws-1/session-1/repo-api/first/pr-133"]);
  expect(state.calls.some(({name}) => name === "WorkspaceHost.checkoutSessionRepos")).toBe(false);
});

test("PR branch tools preserve unsaved editor drafts", async () => {
  const state = createFixtureState();
  const session = state.sessions["session-1"];
  session.repos[0].writeLockAttemptId = "";
  session.pullRequests = [stackPr(132, "first", "main")];
  const file = state.files["session_repo:session-1:repo-api:src/limiter.rs"];
  file.readOnly = false;
  file.lockedByAttemptId = "";
  const app = await open("./App.tsx", {
    width: 1600, height: 900, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });
  await app.waitFor("label:Repository card: api");
  await app.keyboard.press("mod+shift+e");
  await app.waitFor("label:Folder src");
  await app.press("label:Folder src");
  await app.press("label:Open file limiter.rs");
  await app.waitFor("Writable");
  await app.type("label:Repository code editor: limiter.rs", "// local draft\n");
  await app.waitFor("Modified");
  await app.press("label:Back to session");
  await app.waitFor("label:Review PR #132 for first");
  await app.hover("label:Review PR #132 for first");
  await app.press("label:Terminal: PR #132");
  await app.waitFor("Save or discard your editor drafts before switching branches.");
  expect(state.terminals.length).toBe(0);
});

test("branch hover checks out the selected local branch separately", async () => {
  const state = createFixtureState();
  const session = state.sessions["session-1"];
  session.repos = [{ ...session.repos[0], branchName: "second", localBranches: ["main", "local-work", "second"] }];
  session.pullRequests = [{ ...stackPr(132, "first", "main"), state: "merged" }];
  const app = await open("./App.tsx", {
    width: 1600, height: 900, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });
  const tree = "label:Repository: api >> ";
  await app.waitFor(tree + "text:local-work");
  const calls = () => state.calls.filter(({ name }) => name === "WorkspaceHost.checkoutSessionRepos");
  await app.hover(tree + "text:local-work");
  await app.press(tree + "label:Check out branch local-work");
  await app.waitUntil(() => calls().length === 1);
  expect(calls()[0].args[3]).toEqual([{
    workspaceRepoId: "repo-api", branchName: "local-work", baseRef: "", continueBranch: true, sourceSessionId: "session-1",
  }]);
});

test("inspector shows five merged stacked PRs for one checkout and opens an ancestor review", async () => {
  const state = createFixtureState();
  const session = state.sessions["session-1"];
  session.repos = [{ ...session.repos[0], branchName: "part-5", diffBaseRef: "part-4", baseRef: "origin/main", localBranches: ["main", "part-5"] }];
  const prs = [5, 3, 2, 4, 1].map((n) => ({
    ...stackPr(n, `part-${n}`, n === 1 ? "main" : `part-${n - 1}`), state: "merged", additions: n * 10, deletions: n,
  }));
  session.pullRequests = prs;
  let opened = "";
  const app = await open("./App.tsx", {
    width: 1600, height: 900, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": {
      ...buildNativeMocks(state),
      "ContentHost.listPullRequests": async () => prs,
      "ContentHost.getPullRequest": async ({ pullRequestId }: import("devcroft/native").ContentGetPullRequestInput) => {
        opened = pullRequestId;
        return prs.find((pr) => pr.pullRequestId === pullRequestId)!;
      },
    } },
  });
  const tree = "label:Repository: api >> ";
  await app.waitFor(tree + "label:Repository card: api");
  expect(app.shows(tree + "text:5 branches")).toBe(true);
  let previous = app.layout(tree + "text:main")!;
  for (let n = 1; n <= 5; n++) {
    const branch = app.layout(tree + `text:part-${n}`)!;
    if (n === 1) expect(branch.x).toBeGreaterThan(previous.x);
    else expect(branch.x).toBe(previous.x);
    if (n < 5) expect(branch.y - previous.y).toBe(24);
    expect(branch.y).toBeGreaterThan(previous.y);
    expect(branch.clipped).toBe(false);
    previous = branch;
  }
  expect(app.shows(tree + "label:Repository card: api >> text:part-5")).toBe(true);
  expect(app.shows(tree + "label:Review PR #3 for part-3 >> text:#3")).toBe(true);
  expect(app.shows(tree + "label:Review PR #3 for part-3 >> text:+30")).toBe(false);
  expect(app.shows(tree + "label:Review PR #3 for part-3 >> text:-3")).toBe(false);
  await app.hover(tree + "label:Review PR #3 for part-3");
  expect(app.viewStyle(tree + "label:Review: PR #3")!.effectiveOpacity).toBe(1);
  expect(app.viewStyle(tree + "label:Terminal: PR #3")!.effectiveOpacity).toBe(1);
  expect(app.viewStyle(tree + "label:Review: PR #2")!.effectiveOpacity).toBe(0);
  await app.press(tree + "label:Review: PR #3");
  await app.waitUntil(() => opened === "pr-3");
  await app.waitFor("PR #3 Review");
});

test("folding a stack preserves the fork and both checkout branches", () => {
  const [repo] = createFixtureState().sessions["session-1"].repos;
  repo.localBranches = [];
  const prs = Array.from({ length: 5 }, (_, i) => stackPr(i + 1, `step-${i + 1}`, i ? `step-${i}` : "main"));
  const [tree] = checkoutGroups([
    { ...repo, diffBaseRef: "step-5", branchName: "left" },
    { ...repo, diffBaseRef: "step-5", branchName: "right", workspaceRepoId: "other" },
  ], [], [...prs, stackPr(6, "left", "step-5"), stackPr(7, "right", "step-5")]);
  const rows = visibleCheckoutRows(tree.rows, new Set());
  expect(rows.map((row) => [row.label, row.guides])).toEqual([
    ["main", []], ["step-1", [false]], ["3 more PRs", [false]], ["step-5", [false]],
    ["left", [false, true]], ["right", [false, false]],
  ]);
});

test("long PR stacks keep both ends and the checkout visible and expand in place", async () => {
  const state = createFixtureState();
  const session = state.sessions["session-1"];
  session.repos = [{ ...session.repos[0], branchName: "part-20", diffBaseRef: "part-19", localBranches: ["main", "part-20"] }];
  session.pullRequests = Array.from({ length: 20 }, (_, i) =>
    stackPr(i + 1, `part-${i + 1}`, i ? `part-${i}` : "main"));
  const settings = new Map([
    ["devcroft.nav.preset", "neovim"], ["devcroft.ui.fontScale", "xlarge"], ["devcroft.ui.sessionInspectorWidth", "255"],
  ]);
  const app = await open("./App.tsx", {
    width: 1600, height: 1000, platform: "macos", clock: { time: Date.now() },
    modules: {
      "nsh": { "Storage.getItem": async (key: string) => settings.get(key) ?? null },
      "devcroft/native": buildNativeMocks(state),
    },
  });
  const tree = "label:Repository: api >> ";
  const disclosure = tree + "label:Stacked PRs: 17 more PRs";
  const middle = tree + "label:Review PR #10 for part-10";
  const checkout = tree + "text:part-20";
  await app.waitFor(disclosure);
  expect(app.shows(tree + "text:20 branches")).toBe(true);
  expect(app.shows(tree + "text:part-1")).toBe(true);
  expect(app.shows(tree + "text:part-19")).toBe(true);
  expect(app.shows(middle)).toBe(false);
  const base = app.layout(tree + "text:main")!;
  const tip = app.layout(checkout)!;
  expect(tip.x).toBeGreaterThan(base.x);
  expect(tip.x).toBe(app.layout(tree + "text:part-1")!.x);
  expect(tip.y - base.y).toBeLessThan(110);
  await app.press(disclosure);
  await app.waitFor(middle);
  expect(app.accessibility(disclosure)?.expanded).toBe(true);
  expect(app.layout(tree + "text:part-10")!.x).toBe(tip.x);
  expect(app.layout(checkout)!.x).toBe(tip.x);
  await app.keyboard.press("h");
  await app.waitUntil(() => !app.shows(middle));
  expect(app.layout(checkout)!.y).toBe(tip.y);
  await app.keyboard.press("l");
  await app.waitFor(middle);
});

test("inspector nests checkouts by base, moves them after edits and folds each repository independently", async () => {
  for (const scale of ["default", "xlarge"]) {
    const state = createFixtureState();
    const session = state.sessions["session-1"];
    const [api, web] = session.repos;
    api.localBranches = ["main"];
    session.repos = [
      { ...api, workspaceRepoId: "child", repoName: "api-child", branchName: "icons", baseRef: "origin/inspector" },
      { ...api, branchName: "inspector" },
      { ...api, workspaceRepoId: "sibling", repoName: "api-sibling", branchName: "keys" },
      web,
    ];
    const settings = new Map([
      ["devcroft.nav.preset", "neovim"], ["devcroft.ui.fontScale", scale], ["devcroft.ui.sessionInspectorWidth", "255"],
    ]);
    const app = await open("./App.tsx", {
      width: 1600, height: 900, platform: "macos", clock: { time: Date.now() },
      modules: {
        "nsh": { "Storage.getItem": async (key: string) => settings.get(key) ?? null },
        "devcroft/native": buildNativeMocks(state),
      },
    });
    const header = "label:Branches: api";
    const parent = "label:Repository card: api >> text:inspector";
    const child = "label:Repository card: api-child >> text:icons";
    const sibling = "label:Repository card: api-sibling >> text:keys";
    await app.waitFor(child);
    expect(app.shows(header + " >> text:3 branches")).toBe(true);
    const folder = app.layout(header + " >> id:repository-folder")!;
    const guide = app.layout("label:Repository: api >> id:checkout-root-guide")!;
    expect(guide.x).toBe(folder.x + folder.width / 2);
    expect(app.layout(child)!.x).toBe(app.layout(parent)!.x);
    expect(app.layout(sibling)!.x).toBe(app.layout(parent)!.x);
    expect(app.layout(child)!.y).toBeGreaterThan(app.layout(parent)!.y);
    expect(app.layout(child)!.y).toBeLessThan(app.layout(sibling)!.y);
    expect(app.layout(child)!.clipped).toBe(false);
    await app.hover("label:Repository card: api-child");
    await app.press("label:Base branch: api-child");
    await app.press("label:Use base branch main for api-child");
    await app.waitUntil(() => app.layout(child)!.y < app.layout(parent)!.y);
    expect(app.layout(child)!.x).toBe(app.layout(parent)!.x);
    await app.press(header);
    expect(app.accessibility(header)?.expanded).toBe(false);
    expect(app.shows(child)).toBe(false);
    expect(app.shows("label:Repository card: web")).toBe(true);
    await app.keyboard.press("l");
    await app.waitFor(child);
    await app.keyboard.press("h");
    await app.waitUntil(() => !app.shows(child));
  }
});

test("inspector keeps both checkouts of one repository and edits the selected base", async () => {
  const state = createFixtureState();
  const session = state.sessions["session-1"];
  session.repos = [session.repos[0], {
    ...session.repos[0], workspaceRepoId: "checkout-second", repoName: "api-second",
    branchName: "feature/second", baseRef: "devcroft/session-1", canonicalRelPath: "sessions/session-1/repos/api-second",
    writeLockAttemptId: "",
  }];
  session.pullRequests = [
    stackPr(23, "devcroft/session-1", "main"),
  ];
  const app = await open("./App.tsx", {
    width: 1600, height: 900, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });
  await app.waitFor("label:Repository card: api-second");
  expect(app.shows("label:Repository card: api")).toBe(true);
  expect(app.layout("label:Repository card: api-second >> text:feature/second")!.x)
    .toBe(app.layout("label:Repository card: api >> text:devcroft/session-1")!.x);
  expect(app.shows("label:Review PR #23 for devcroft/session-1")).toBe(false);
  expect(app.shows("label:Open Review for PR #23")).toBe(true);
  await app.press("label:Base branch: api-second");
  await app.press("label:Use base branch main for api-second");
  await app.waitUntil(() => state.calls.some((c) => c.name === "WorkspaceHost.updateSessionRepoBase"));
  expect(state.calls.find((c) => c.name === "WorkspaceHost.updateSessionRepoBase")?.args)
    .toEqual(["ws-1", "session-1", "checkout-second", "main"]);
});

test("stacked PR checkout trees show base and current branch, allow updating base branch, and omit IDE action", async () => {
  const state = createFixtureState();
  state.sessions["session-1"].repos[0].baseRef = "origin/main";
  state.sessions["session-1"].repos[0].branchName = "feat/part-2";
  state.sessions["session-1"].repos[0].upstream = "origin/feat/part-2";
  state.sessions["session-1"].repos[0].localBranches = [
    "main",
    "feat/part-1",
    "feat/part-2",
    "feat/branch-03",
    "feat/branch-04",
    "feat/branch-05",
    "feat/branch-06",
    "feat/branch-07",
    "feat/branch-08",
    "feat/branch-09",
    "feat/branch-10",
  ];
  state.diffs["against_base:"].repos[0].baseRef = "origin/main";
  state.diffs["against_base:"].repos[0].branchName = "feat/part-2";

  const app = await open("./App.tsx", {
    width: 1600,
    height: 900,
    platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });

  await app.waitFor("Add rate limiting");
  await app.waitFor("label:Repository card: api");
  expect(app.shows("label:Repository card: web")).toBe(true);
  expect(app.shows("label:Open in external IDE: api")).toBe(false);
  expect(app.shows("label:Repository: api >> text:main")).toBe(true);
  expect(app.shows("label:Repository card: api >> text:feat/part-2")).toBe(true);
  expect(app.shows("Upstream · origin/feat/part-2")).toBe(false);
  expect(app.shows("No upstream")).toBe(false);

  // Opening base editor on remote ref `origin/main` preserves `origin/main` (shortened only for display)
  // and bounds branch suggestions.
  await app.press("label:Base branch: api");
  await app.waitFor("label:Base branch input: api");
  expect(app.shows("+3 more — type to filter")).toBe(true);
  await app.press("label:Save base branch: api");
  await app.waitUntil(() =>
    state.calls.some((call) => call.name === "WorkspaceHost.updateSessionRepoBase"),
  );
  expect(
    state.calls.filter((call) => call.name === "WorkspaceHost.updateSessionRepoBase")[0]?.args,
  ).toEqual(["ws-1", "session-1", "repo-api", "origin/main"]);

  // Escape cancels inline editing.
  await app.press("label:Base branch: api");
  await app.waitFor("label:Base branch input: api");
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("label:Base branch input: api"));

  // Reject selecting the current branch as its own base via manual input.
  await app.press("label:Base branch: api");
  await app.waitFor("label:Base branch input: api");
  await app.clear("label:Base branch input: api");
  await app.type("label:Base branch input: api", "feat/part-2");
  await app.keyboard.press("enter");
  await app.waitFor("Cannot use current branch 'feat/part-2' as its own base.");
  expect(
    state.calls.filter((call) => call.name === "WorkspaceHost.updateSessionRepoBase").length,
  ).toBe(1);

  // Typing filters suggestions, and pressing Enter submits the edited base branch.
  await app.clear("label:Base branch input: api");
  await app.type("label:Base branch input: api", "feat/branch-10");
  await app.waitFor("label:Use base branch feat/branch-10 for api");
  await app.clear("label:Base branch input: api");
  await app.type("label:Base branch input: api", "feat/part-1");
  await app.keyboard.press("enter");
  await app.waitUntil(
    () =>
      state.calls.filter((call) => call.name === "WorkspaceHost.updateSessionRepoBase").length === 2,
  );
  expect(
    state.calls.filter((call) => call.name === "WorkspaceHost.updateSessionRepoBase")[1]?.args,
  ).toEqual(["ws-1", "session-1", "repo-api", "feat/part-1"]);

  // Switch to `main` via quick chip and verify diff displays the updated `main → feat/part-2` context.
  await app.press("label:Base branch: api");
  await app.waitFor("label:Use base branch main for api");
  await app.press("label:Use base branch main for api");
  await app.waitUntil(
    () =>
      state.calls.filter((call) => call.name === "WorkspaceHost.updateSessionRepoBase").length === 3,
  );
  expect(
    state.calls.filter((call) => call.name === "WorkspaceHost.updateSessionRepoBase")[2]?.args,
  ).toEqual(["ws-1", "session-1", "repo-api", "main"]);

  await app.hover("label:Repository card: api");
  await app.press("label:Diff: api");
  await app.waitFor("label:Session diff");
  expect(app.shows("main → feat/part-2")).toBe(true);
});

test("Expert review regressions: blocking dialog shortcut isolation, nested scope restoration, repository terminal hide, and full model picker keyboard navigation", async () => {
  const state = createFixtureState();
  const storageMap = new Map<string, string>([["devcroft.nav.preset", "neovim"]]);
  const app = await open("./App.tsx", {
    width: 1600,
    height: 900,
    platform: "macos",
    modules: {
      "nsh": {
        "Storage.getItem": async (key: string) => storageMap.get(key) ?? null,
        "Storage.setItem": async (key: string, value: string) => { storageMap.set(key, value); },
      },
      "devcroft/native": buildNativeMocks(state),
    },
  });

  await app.waitFor("Add rate limiting");
  await app.waitFor("label:Navigation mode: NORMAL");

  // 1. P1: Task dialog must block global chords (Cmd+K, Cmd+Shift+P, Cmd+Shift+/, Cmd+/, Cmd+[/], Cmd+Alt+Left/Right).
  await app.press("label:Workspace Tasks");
  await app.waitFor("label:Shortcut n: New task");
  await app.keyboard.press("n");
  await app.waitFor("label:Create task form");
  await app.waitFor("label:Shortcut ⌘↩: Create task");
  await app.waitFor("label:Shortcut esc: Cancel");

  await app.keyboard.press("mod+k");
  expect(app.shows("label:Search Command Palette")).toBe(false);
  await app.keyboard.press("mod+shift+p");
  expect(app.shows("label:Search Command Palette")).toBe(false);
  await app.keyboard.press("mod+shift+/");
  expect(app.shows("label:Keyboard shortcuts")).toBe(false);
  await app.keyboard.press("mod+/");
  expect(app.shows("label:Workspace Terminal")).toBe(false);
  await app.keyboard.press("mod+[");
  expect(app.shows("label:Create task form")).toBe(true);
  await app.keyboard.press("mod+]");
  expect(app.shows("label:Create task form")).toBe(true);
  await app.keyboard.press("mod+alt+left");
  expect(app.shows("label:Create task form")).toBe(true);

  // Closing Create Task restores normal Tasks shortcuts.
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("label:Create task form"));
  await app.waitFor("label:Navigation mode: NORMAL");

  // Explicit self-toggle exceptions still work for Command Palette, Keybindings Help, and Workspace Terminal.
  await app.keyboard.press("mod+k");
  await app.waitFor("label:Search Command Palette");
  await app.keyboard.press("mod+k");
  await app.waitUntil(() => !app.shows("label:Search Command Palette"));

  await app.keyboard.press("mod+shift+/");
  await app.waitFor("label:Filter keyboard shortcuts");
  await app.keyboard.press("mod+shift+/");
  await app.waitUntil(() => !app.shows("label:Filter keyboard shortcuts"));

  await app.keyboard.press("mod+/");
  await app.waitFor("label:Workspace Terminal");
  await app.keyboard.press("mod+/");
  await app.waitUntil(() => !app.shows("label:Workspace Terminal"));

  // 2. P2 + Nested scope restoration: Full WorkspaceModelPicker inside New Child Thread supports search + Up/Down + Enter and restores parent dialog scope.
  await app.press("label:Sessions");
  await app.waitFor("label:Threads & Reviews");
  await openChildThreadDialog(app);
  await app.waitFor("label:Shortcut ⌘↩: Create thread");
  await app.waitFor("label:Shortcut esc: Cancel");

  // Open full model picker inside child thread dialog; verify nested scope replaces status bar and blocks Cmd+K.
  await app.press("label:New Child Thread >> label:Model");
  await app.waitFor("label:Search models");
  await app.waitFor("label:Shortcut ↑/↓: Move");
  await app.waitFor("label:Shortcut ↵: Select");
  await app.waitFor("label:Shortcut esc: Close");
  await app.keyboard.press("mod+k");
  expect(app.shows("label:Search Command Palette")).toBe(false);

  // Esc closes only the model picker popover and restores the parent dialog's shortcut scope.
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("label:Search models"));
  expect(app.shows("label:New Child Thread >> label:Child thread title")).toBe(true);
  await app.waitFor("label:Shortcut ⌘↩: Create thread");

  // Re-open full model picker, search, move with ArrowDown, select with Enter, and verify the chosen model updates.
  await app.press("label:New Child Thread >> label:Model");
  await app.waitFor("label:Search models");
  await app.type("label:Search models", "gpt-6.2");
  await app.waitFor("label:GPT-6.2-Sol");
  await app.waitFor("label:GPT-6.2-Astra");
  expect(app.accessibility("label:GPT-6.2-Sol")?.selected).toBe(true);
  await app.keyboard.press("down");
  expect(app.accessibility("label:GPT-6.2-Astra")?.selected).toBe(true);
  await app.keyboard.press("up");
  expect(app.accessibility("label:GPT-6.2-Sol")?.selected).toBe(true);
  await app.keyboard.press("down");
  expect(app.accessibility("label:GPT-6.2-Astra")?.selected).toBe(true);
  await app.keyboard.press("enter");
  await app.waitUntil(() => !app.shows("label:Search models"));
  expect(app.shows("label:New Child Thread >> label:Child thread title")).toBe(true);
  expect(app.shows("label:New Child Thread >> GPT-6.2-Astra")).toBe(true);
  await app.waitFor("label:Shortcut ⌘↩: Create thread");

  // Close New Child Thread dialog with Escape.
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("label:New Child Thread >> label:Child thread title"));

  // 3. P2: Repository terminal advertised Cmd+/ Hide shortcut actually opens and hides the repository terminal,
  //    and switching panes updates available shortcuts (sidebar 't' -> Tasks vs editor-code 't' -> Terminal).
  await app.press("label:Editor");
  await app.waitFor("label:Repository editor");
  const repoPanel = "label:Workspace Terminal";

  // In repositories sidebar, 't' switches to Tasks; moving right to editor-code switches 't' to Terminal.
  await app.waitFor("label:Shortcut t: Tasks");
  await app.keyboard.press("ctrl+l");
  await app.waitFor("label:Shortcut t: Terminal");

  // Toggle open via Cmd+/, focus terminal with Ctrl+J, and verify TERMINAL mode + Hide hint.
  await app.keyboard.press("mod+/");
  await app.waitFor(repoPanel);
  await app.keyboard.press("ctrl+j");
  await app.waitFor("label:Navigation mode: TERMINAL");
  await app.waitFor("label:Shortcut ⌘/: Hide");

  // Pressing Cmd+/ while focused inside the drawer hides it and restores NORMAL mode.
  await app.keyboard.press("mod+/");
  await app.waitUntil(() => !app.shows(repoPanel));
  await app.waitFor("label:Navigation mode: NORMAL");

  // Re-open via Cmd+/ from editor-code, focus terminal, escape to NORMAL via Cmd+Esc, then hide via Cmd+/ from NORMAL mode as well.
  await app.keyboard.press("mod+/");
  await app.waitFor(repoPanel);
  await app.keyboard.press("ctrl+j");
  await app.waitFor("label:Navigation mode: TERMINAL");
  await app.keyboard.press("mod+escape");
  await app.waitFor("label:Navigation mode: NORMAL");
  await app.keyboard.press("mod+/");
  await app.waitUntil(() => !app.shows(repoPanel));

  // 4. P3: Keybindings settings subtitle no longer references legacy leader keys.
  await app.keyboard.press("mod+,");
  await app.press("Keybindings");
  await app.waitFor("Default & Neovim presets, terminal escape & shortcuts");
  expect(app.shows("Default & Neovim presets, leader & escape keys")).toBe(false);
});

test("session canvas renames inline with Escape to cancel and Enter to save", async () => {
  const state = createFixtureState();
  const app = await open("./App.tsx", {
    width: 1506, height: 860, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });
  const title = "label:Rename session Add rate limiting";
  await app.waitFor(title);
  await app.press(title);
  await app.type("label:Edit session title", "!");
  await app.keyboard.press("escape");
  await app.waitFor(title);
  expect(state.calls.some(({ name }) => name === "WorkspaceHost.renameSession")).toBe(false);
  await app.press(title);
  await app.keyboard.press("mod+a");
  await app.type("label:Edit session title", "Revised title");
  await app.keyboard.press("enter");
  await app.waitFor("label:Rename session Revised title");
  expect(state.calls.filter(({ name }) => name === "WorkspaceHost.renameSession").length).toBe(1);
});


test("narrow PR headers separate navigation from the action buttons", async () => {
  const app = await open("./App.tsx", {
    width: 540, height: 860, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(createFixtureState()) },
  });
  await app.waitFor("label:Pull Requests");
  await app.press("label:Pull Requests");
  await app.waitFor("label:Pull request actions");
  for (const width of [540, 720, 1024, 1280, 1506]) {
    if (width !== 540) await app.setViewport(width, 860);
    const tabs = app.layout("label:Workspace sections")!;
    const add = app.layout("label:Add PR")!;
    const more = app.layout("label:Pull request actions")!;
    const inbox = app.layout("label:Inbox")!;
    expect(inbox.x + inbox.width).toBeLessThanOrEqual(more.x);
    if (tabs.y < more.y + more.height) {
      expect(tabs.x).toBeGreaterThanOrEqual(add.x + add.width);
      expect(inbox.x).toBeGreaterThanOrEqual(tabs.x + tabs.width);
    } else {
      expect(tabs.y).toBeGreaterThanOrEqual(more.y + more.height);
    }
    const inspector = app.layout("label:Toggle PR inspector")!;
    expect(inspector.x + inspector.width).toBeLessThanOrEqual(width);
  }
});

test("repository write lock and action tooltips appear on hover and open the requested checkout", async () => {
  const state = createFixtureState();
  const app = await open("./App.tsx", {
    width: 1600, height: 860, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });
  await app.waitFor("label:Write lock: api");
  expect(app.shows("label:Write lock: web")).toBe(false);
  expect(app.shows("text:Write lock · att-1")).toBe(false);
  const titles = app.count("text:Add rate limiting");
  await app.hover("label:Write lock: api");
  await app.waitFor("text:Codex Work · Waiting for approval");
  expect(app.count("text:Add rate limiting")).toBe(titles + 1);
  await app.hover("label:Repository card: web");
  await app.waitUntil(() => !app.shows("text:Codex Work · Waiting for approval"));

  expect(app.viewStyle("label:Diff: api")!.effectiveOpacity).toBe(0);
  for (const action of ["Diff", "Editor", "Terminal"]) {
    expect(app.viewStyle(`label:${action}: web`)!.effectiveOpacity).toBe(1);
    const before = app.count(`text:${action}`);
    await app.hover(`label:${action}: web`);
    await app.waitUntil(() => app.count(`text:${action}`) === before + 1);
    await app.hover("label:Repository card: web");
    await app.waitUntil(() => app.count(`text:${action}`) === before);
  }
  await app.hover("label:Repository card: web");
  await app.press("label:Terminal: web");
  await app.waitFor("label:Workspace terminal tab web-1");
  expect(state.terminals[0].cwd).toBe("/tmp/ws/sessions/session-1/repos/web");
  await app.waitFor("label:Workspace terminal checkout");
  await app.press("label:Hide terminal");
  await app.hover("label:Repository card: web");
  await app.press("label:Editor: web");
  await app.waitFor("label:Repository editor");
  await app.waitFor("label:Select repository >> text:web");
  await app.press("label:Open repository terminal");
  await app.waitFor("/tmp/ws/repos/web");
  expect(state.terminals.length).toBe(2);
  await app.press("label:Hide terminal");
  await app.press("label:Back to session");
  await app.waitFor("label:Conversation messages");
  expect(app.shows("label:Workspace Terminal")).toBe(false);
});

test("redesigned UI keyboard navigation: Global Cmd+1..2, Editor file tree, Tasks & PR Home 3-pane, Diff filter, Terminal menu & checkout cycling, Command Palette tasks, and :ws", async () => {
  const state = createFixtureState();
  state.tickets = [
    {
      ...state.tickets[0],
      taskId: "task-1",
      taskNumber: 1,
      title: "Harden rate limiter",
      status: "in_progress",
    },
    {
      ...state.tickets[0],
      taskId: "task-2",
      taskNumber: 2,
      title: "Document quota headers",
      status: "todo",
    },
  ];
  const pullRequests: PullRequestDto[] = [
    {
      taskIds: ["task-1"],
      pullRequestId: "pr-1",
      workspaceId: "ws-1",
      workspaceRepoId: "repo-api",
      repoName: "api",
      prNumber: 42,
      title: "Enforce per-tenant rate limits",
      author: "emruz",
      state: "open",
      baseRef: "main",
      headRef: "feat/rate-limits",
      baseOid: "111122223333",
      headOid: "abcdef123456",
      watched: true,
      sessionId: "session-1",
      checksJson: "[]",
      syncedAtMs: Date.now(),
      url: "https://github.com/org/api/pull/42",
      refreshError: "",
      body: "Adds token bucket limiting.",
      isDraft: false,
      reviewDecision: "",
      participating: true,
      authoredByMe: true,
      reviewRequested: false,
      labels: ["security"],
      additions: 120,
      deletions: 14,
      unresolvedThreads: 1,
      updatedAtMs: Date.now(),
    },
  ];
  const storageMap = new Map<string, string>([["devcroft.nav.preset", "neovim"]]);
  const app = await open("./App.tsx", {
    width: 1600,
    height: 900,
    platform: "macos",
    host: {},
    modules: {
      nsh: {
        "Storage.getItem": async (key: string) => storageMap.get(key) ?? null,
        "Storage.setItem": async (key: string, value: string) => { storageMap.set(key, value); },
      },
      "devcroft/native": {
        ...buildNativeMocks(state),
        "TaskHost.list": async () => state.tickets,
        "TaskHost.get": async ({ workspaceId: _ws, taskId }: import("devcroft/native").TaskGetInput) => {
          const summary = state.tickets.find((t) => t.taskId === taskId) ?? state.tickets[0];
          return {
            summary,
            description: "Task details body",
            subtasks: [],
            comments: [],
            sessions: [],
            artifacts: [],
            pullRequests: [],
          };
        },
        "ContentHost.listPullRequests": async () => pullRequests,
      },
    },
  });

  await app.waitFor("Add rate limiting");
  await app.waitFor("label:Navigation mode: NORMAL");

  // 1. Command Palette indexes Tasks and jumps directly to a task.
  await app.keyboard.press("mod+k");
  await app.waitFor("label:Search Command Palette");
  await app.type("label:Search Command Palette", "Document quota");
  await app.waitFor("#2 Document quota headers");
  await app.keyboard.press("enter");
  await app.waitFor("label:Tasks view");
  await app.waitFor("Document quota headers");

  // 2. Tasks 3-pane navigation: sidebar -> j/k/Enter selects task -> center -> i focuses comment -> Ctrl-l reaches Task inspector.
  await app.keyboard.press("ctrl+h");
  await app.keyboard.press("k");
  await app.keyboard.press("k");
  await app.keyboard.press("enter");
  await app.waitFor("Harden rate limiter");
  await app.keyboard.press("i");
  await app.waitFor("label:Navigation mode: INSERT");
  await app.keyboard.press("escape");
  await app.waitFor("label:Navigation mode: NORMAL");
  await app.keyboard.press("ctrl+l");
  await app.waitFor("Right · Tasks");

  // 3. PR Home 3-pane navigation: distinct sidebar vs center pr-list vs right inspector.
  await app.keyboard.press("mod+3");
  await app.waitFor("Enforce per-tenant rate limits");
  await app.keyboard.press("ctrl+h");
  await app.waitFor("Sidebar · PRs");
  await app.keyboard.press("ctrl+l");
  await app.waitFor("Main · PRs");
  await app.keyboard.press("ctrl+l");
  await app.waitFor("Right · PRs");

  // 4. Editor sidebar navigates files instead of Sessions, expands folders with 'l', and opens files into editor-code.
  await app.keyboard.press("mod+5");
  await app.waitFor("Read-only mirror");
  await app.waitFor("label:Repository editor");
  await app.waitFor("src");
  await app.keyboard.press("ctrl+h");
  await app.waitFor("Sidebar · Editor");
  await app.keyboard.press("l");
  await app.waitFor("limiter.rs");
  await app.keyboard.press("j");
  await app.keyboard.press("enter");
  await app.waitFor("label:Repository code editor: limiter.rs");
  await app.waitFor("Main · Editor");
  expect(app.shows("label:Repository assistant")).toBe(false);

  // 5. Session Diff '/' focuses the changed-files filter instead of closing Diff.
  await app.keyboard.press("mod+1");
  await app.waitFor("Add rate limiting");
  await app.keyboard.press("mod+shift+d");
  await app.waitFor("label:Session diff");
  await app.keyboard.press("ctrl+h");
  await app.keyboard.press("/");
  await app.waitFor("label:Navigation mode: INSERT");
  expect(app.shows("label:Session diff")).toBe(true);
  await app.keyboard.press("escape");
  await app.waitFor("label:Navigation mode: NORMAL");
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("label:Session diff"));

  // 6. Workspace Terminal: Cmd+Shift+B cycles session checkouts, and Esc on dropdown menu does not close the dialog.
  await app.keyboard.press("mod+/");
  await app.waitFor("label:Workspace Terminal");
  await app.waitFor("label:Workspace terminal checkout");
  const terminalLayout = app.layout("label:Workspace Terminal")!;
  expect(terminalLayout.y + terminalLayout.height).toBe(app.layout("id:navigation-status-bar")!.y);
  await app.keyboard.press("mod+shift+b");
  await app.waitFor("devcroft/session-1");
  await app.press("label:Workspace terminal repository");
  await app.waitFor("SCOPES");
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("SCOPES"));
  expect(app.shows("label:Workspace Terminal")).toBe(true);
  await app.keyboard.press("mod+/");
  await app.waitUntil(() => !app.shows("label:Workspace Terminal"));

  // 7. Command line ':ws' opens Workspace Settings, and Global spaces use Cmd+1..2 across Chat and Wiki.
  await app.keyboard.press("shift+;");
  await app.type("label:Vim workspace command", "ws");
  await app.keyboard.press("enter");
  await app.waitFor("label:Settings window");
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("label:Settings window"));

  await app.keyboard.press("shift+;");
  await app.type("label:Vim workspace command", "wiki");
  await app.keyboard.press("enter");
  await app.waitUntil(() => app.accessibility("label:Knowledge Wiki")?.selected === true);
  await app.keyboard.press("mod+3");
  expect(app.shows("label:Tools")).toBe(false);
  await app.keyboard.press("mod+1");
  await app.waitUntil(() => app.accessibility("label:General Chat")?.selected === true);
});

test("session chat renders queued tray with cancel/edit, live interleaved turn activity rail, and persisted steps + checkpoint diff pill", async () => {
  const state = createFixtureState();
  const conv = state.conversations["conv-session-1"];
  const now = Date.now();

  // Add a queued work request + its pending user item (should be hidden from transcript and shown in Queued tray).
  conv.summary.queuedCount = 1;
  conv.workRequests.push({
    requestId: "req-queued-1",
    commandId: "cmd-queued-1",
    conversationId: "conv-session-1",
    ownerAttemptId: "",
    sourceKind: "user",
    providerInstanceId: "pi-codex",
    model: "gpt-6.2-sol",
    effort: "high",
    optionsJson: "{}",
    targetRepos: ["api"],
    anchorsJson: "[]",
    prompt: "Create a PR once done.",
    wakeDepth: 0,
    status: "queued",
    createdAtMs: now - 2000,
    updatedAtMs: now - 2000,
    cancelledWhileQueued: false,
    retryable: false,
  });
  conv.items.push({
    itemId: "item-queued-user",
    conversationId: "conv-session-1",
    itemSeq: 3,
    role: "user",
    kind: "message",
    content: "Create a PR once done.",
    anchorsJson: "[]",
    attemptId: "",
    metadataJson: JSON.stringify({ request_id: "req-queued-1" }),
    createdAtMs: now - 2000,
  });

  // Attach persisted steps and checkpoint diff stats to the completed assistant reply.
  conv.items[1].metadataJson = JSON.stringify({
    request_id: "req-1",
    status: "completed",
    steps: [
      {
        type: "tool_call",
        tool_call_id: "tc-past-1",
        kind: "shell",
        title: "Run cargo test",
        target: "cargo test -p api",
        status: "completed",
        started_at_ms: now - 15000,
        completed_at_ms: now - 12000,
        exit_code: 0,
        output: "test result: ok. 12 passed",
      },
      {
        type: "commentary",
        id: "c-past-1",
        text: "All API unit tests passed.",
        started_at_ms: now - 11000,
        completed_at_ms: now - 10000,
      },
    ],
    checkpoints: {
      total_added: 42,
      total_deleted: 7,
      repos: ["api"],
    },
  });

  // Provide live hydrated trace on the running attempt.
  conv.attempts[0].status = "running";
  conv.pendingRequests = [];
  conv.summary.pendingRequestCount = 0;
  conv.summary.activeAttemptStatus = "running";
  conv.liveTraceJson = JSON.stringify([
    {
      type: "thought",
      id: "th-1",
      text: "Checking rate limiter edge cases before running tests.",
      started_at_ms: now - 8000,
      completed_at_ms: now - 6000,
    },
    {
      type: "tool_call",
      tool_call_id: "tc-r1",
      kind: "read",
      title: "Read limiter.rs",
      target: "src/limiter.rs",
      status: "completed",
      started_at_ms: now - 5500,
      completed_at_ms: now - 5000,
    },
    {
      type: "tool_call",
      tool_call_id: "tc-r2",
      kind: "search",
      title: "Search tests",
      target: "check_limit",
      status: "completed",
      started_at_ms: now - 4900,
      completed_at_ms: now - 4500,
    },
    {
      type: "tool_call",
      tool_call_id: "tc-live-cmd",
      kind: "shell",
      title: "cargo test --workspace",
      target: "/bin/zsh -lc 'cd devcroft && cargo test --workspace'",
      status: "running",
      started_at_ms: now - 4000,
    },
  ]);

  const app = await open("./App.tsx", {
    width: 1440,
    height: 900,
    platform: "macos",
    clock: {},
    host: {},
    modules: {
      "devcroft/native": buildNativeMocks(state),
    },
  });
  await app.waitFor("Add rate limiting");

  // 1. Queued tray displays queued message; user bubble is NOT in committed transcript.
  await app.waitFor("Queued (1)");
  await app.waitFor("Create a PR once done.");
  expect(app.shows("testID:user-bubble-item-queued-user")).toBe(false);

  // 2. Live trace hydrated: grouped read/search exploration + running command.
  await app.waitFor("Explored 1 file, 1 search");
  await app.waitFor("text:cargo test --workspace");
  expect(app.count("text:cargo test --workspace")).toBe(1);
  const invocation = "/bin/zsh -lc 'cd devcroft && cargo test --workspace'";
  expect(app.shows(`text:$ ${invocation}`)).toBe(false);
  await app.press(`label:cargo test --workspace: ${invocation}`);
  await app.waitFor(`text:$ ${invocation}`);
  await app.press(`label:cargo test --workspace: ${invocation}`);

  // 3. Persisted turn summary + checkpoint diff pill on completed assistant message.
  await app.waitFor("1 command · 1 update");
  await app.waitFor("+42");
  await app.waitFor("-7");

  // 4. Removing queued item invokes ThreadHost.cancelQueuedWork and clears tray.
  await app.press("label:Remove queued message");
  await app.waitUntil(() =>
    state.calls.some((c) => c.name === "ThreadHost.cancelQueuedWork" && c.args[3] === "req-queued-1"),
  );
  await app.waitUntil(() => !app.shows("Queued (1)"));
});


test("Wiki title and optional folder produce valid slugs", () => {
  expect(suggestWikiSlug(" API: First steps! ", "Team docs / Setup")).toBe("team-docs/setup/api-first-steps");
  expect(suggestWikiSlug("!!!", "Setup")).toBe("");
});

test("Wiki retains pending edits and manual slugs across navigation before autosave", async () => {
  const state = createFixtureState();
  const app = await open("./App.tsx", {
    width: 1200, height: 800, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": {
      ...buildNativeMocks(state),
      "WikiHost.list": async () => [],
      "WikiHost.save": async () => { throw new Error("unexpected early save"); },
    } },
  });
  await app.waitFor("Add rate limiting");
  await app.press("label:Workspace");
  await app.press("label:General");
  await app.press("label:Knowledge Wiki");
  await app.press("label:New Wiki Entry");
  await app.type("label:Wiki folder", "Team Notes");
  await app.type("label:Wiki title", "First draft");
  expect(app.value("label:Wiki slug")).toBe("team-notes/first-draft");
  await app.clear("label:Wiki slug");
  await app.type("label:Wiki slug", "team-notes/first-draft-custom");
  await app.type("label:Wiki title", " updated");
  await app.keyboard.press("mod+1");
  await app.waitFor("label:General Chat");
  await app.keyboard.press("mod+2");
  await app.waitFor("label:Wiki title");
  expect(app.value("label:Wiki title")).toBe("First draft updated");
  expect(app.value("label:Wiki slug")).toBe("team-notes/first-draft-custom");
});

test("terminal dialog restores tabs across full-row session navigation and dialog toggles", async () => {
  const state = createFixtureState();
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos", clock: { time: Date.now() },
    modules: { "devcroft/native": buildNativeMocks(state) },
  });
  await app.waitFor("Implement per-account rate limiting in api.");
  const rowLayout = app.layout("label:Architecture exploration")!;
  expect(rowLayout.width).toBeGreaterThan(200);
  expect(rowLayout.height).toBeGreaterThanOrEqual(30);

  await app.keyboard.press("mod+/");
  await app.waitFor("label:Workspace terminal tab api-1");
  const popup = app.layout("label:Workspace Terminal")!;
  expect([popup.x, popup.y, 1440 - popup.x - popup.width]).toEqual([24, 44, 24]);
  expect(popup.y + popup.height).toBe(app.layout("id:navigation-status-bar")!.y);
  expect(app.shows("label:Maximize terminal")).toBe(false);
  expect(app.shows("label:Restore terminal")).toBe(false);
  const hide = app.layout("label:Hide terminal")!;
  const repository = app.layout("label:Workspace terminal repository")!;
  const tab = app.layout("label:Workspace terminal tab api-1")!;
  const clear = app.layout("label:Clear terminal screen")!;
  expect(hide.x + hide.width).toBeLessThanOrEqual(repository.x);
  expect(tab.x + tab.width).toBeLessThanOrEqual(clear.x);
  expect(clear.x + clear.width).toBeLessThanOrEqual(popup.x + popup.width);
  await app.press("label:Clear terminal screen");
  await app.waitFor("label:Workspace terminal tab api-1");
  expect(state.terminals.length).toBe(1);
  await app.keyboard.press("mod+t");
  await app.waitFor("label:Workspace terminal tab api-2");
  await app.press("label:Hide terminal");
  expect(state.calls.some((call) => call.name === "TerminalHost.close")).toBe(false);
  await app.waitUntil(() => !app.shows("label:Workspace Terminal"));
  await app.press("label:Architecture exploration");
  await app.waitFor("Where should rate limiting live?");
  expect(app.accessibility("label:Architecture exploration")?.selected).toBe(true);
  await app.keyboard.press("mod+/");
  await app.waitFor("label:Workspace terminal tab api-2");
  await app.keyboard.press("mod+/");
  await app.waitUntil(() => !app.shows("label:Workspace Terminal"));
  await app.press("label:Add rate limiting");
  await app.keyboard.press("mod+/");
  await app.waitFor("label:Workspace terminal tab api-2");
  await app.keyboard.press("mod+/");
  await app.waitUntil(() => !app.shows("label:Workspace Terminal"));
  await app.keyboard.press("mod+/");
  await app.waitFor("label:Workspace terminal tab api-2");
  expect(state.terminals.length).toBe(2);
});

function inboxEventJson(payload: { item: object; unreadCount: number }) {
  const item = Object.fromEntries(Object.entries(payload.item).map(([key, value]) => [
    key.replace(/[A-Z]/g, (letter) => "_" + letter.toLowerCase()), value,
  ]));
  return JSON.stringify({ item, unread_count: payload.unreadCount });
}

const artifactPixel = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aG1sAAAAASUVORK5CYII=";

test("artifact previews: HTML review mode, Markdown images/Mermaid, image reference attachment, and revision diff/restore", async () => {
  const state = createFixtureState();
  const artifacts = [
    {
      artifactId: `art-${"a".repeat(32)}`, title: "HTML Prototype", mimeType: "text/html", latestRev: 1,
      updatedAtMs: Date.now(), archived: false, createdByConversationId: "",
      content: "<button>Run</button>",
    },
    {
      artifactId: `art-${"b".repeat(32)}`, title: "Markdown Notes", mimeType: "text/markdown", latestRev: 1,
      updatedAtMs: Date.now() - 10, archived: false, createdByConversationId: "",
      content: "![Chart](chart.png)\n\n![Remote](https://example.org/chart.png)\n\n```mermaid\nflowchart LR\n A --> B\n```",
    },
    {
      artifactId: `art-${"d".repeat(32)}`, title: "Revisioned Spec", mimeType: "text/markdown", latestRev: 2,
      updatedAtMs: Date.now() - 20, archived: false, createdByConversationId: "",
      content: "First body",
    },
    {
      artifactId: `art-${"c".repeat(32)}`, title: "Design review", mimeType: "image/png", latestRev: 1,
      updatedAtMs: Date.now() - 30, archived: false, createdByConversationId: "",
      content: `data:image/png;base64,${artifactPixel}`,
    },
  ];
  const requests: string[] = [];
  const app = await open("./App.tsx", {
    width: 1440, height: 900, platform: "macos",
    modules: {
      "nsh": { "Storage.getItem": async (key: string) => key === "devcroft.nav.preset" ? "neovim" : null },
      "devcroft/native": {
        ...buildNativeMocks(state),
        "ContentHost.listArtifacts": async () => artifacts.map(({ content: _c, ...meta }) => ({ ...meta })),
        "ContentHost.listArtifactRevisions": async ({ artifactId }: import("devcroft/native").ContentListArtifactRevisionsInput) => {
          const item = artifacts.find((a) => a.artifactId === artifactId)!;
          return Array.from({ length: item.latestRev }, (_, i) => ({
            rev: item.latestRev - i, summary: "", authorKind: "user", createdAtMs: Date.now(),
          }));
        },
        "ContentHost.getArtifact": async ({ artifactId, rev }: import("devcroft/native").ContentGetArtifactInput): Promise<ArtifactBodyDto> => {
          const { content, ...meta } = artifacts.find((a) => a.artifactId === artifactId)!;
          return {
            artifact: { ...meta }, rev, title: meta.title, content: rev === 2 ? "Changed body" : content, sizeBytes: 68,
            assets: [
              { path: "chart.png", mimeType: "image/png", sizeBytes: 68, sha256: String(rev) },
              ...(meta.latestRev > 1 ? [{ path: `v${rev}.css`, mimeType: "text/css", sizeBytes: 12, sha256: "css" }] : []),
            ],
          };
        },
        "ContentHost.restoreArtifactRevision": async (input: import("devcroft/native").ContentRestoreArtifactInput) => {
          requests.push(`restore ${input.rev} at ${input.expectedRev}`);
          const item = artifacts.find((a) => a.artifactId === input.artifactId)!;
          item.latestRev++;
          const { content: _c, ...meta } = item;
          return { ...meta };
        },
        "ContentHost.getArtifactAssets": async ({ artifactId, paths, rev }: import("devcroft/native").ContentGetArtifactAssetsInput) => {
          const tag = artifacts.find((a) => a.artifactId === artifactId)!.title;
          requests.push(`${tag}:v${rev}/${paths.join(",")}`);
          return [{ path: "chart.png", mimeType: "image/png", contentBase64: artifactPixel }];
        },
        "DiagramRenderer.renderMermaid": async () => `data:image/png;base64,${artifactPixel}`,
      },
    },
  });

  await app.waitFor("Add rate limiting");
  await app.press("label:Workspace Artifacts");
  await app.waitFor("label:Artifact viewer");

  expect(app.shows("label:HTML Prototype >> id:file-icon-html")).toBe(true);
  expect(app.shows("label:Markdown Notes >> id:file-icon-markdown")).toBe(true);
  expect(app.shows("label:Design review >> id:file-icon-image")).toBe(true);

  // 1. HTML opens in Interact and switches modes without reloading the document.
  await app.waitFor("Use the prototype");
  await app.press("Annotate");
  await app.waitFor("Select content to attach to chat");
  await app.press("Interact");
  await app.waitFor("Use the prototype");
  await app.keyboard.press("mod+alt+a");
  await app.waitFor("Select content to attach to chat");
  expect(requests).toEqual(["HTML Prototype:v1/chart.png"]);

  // 2. Markdown artifact renders local images and Mermaid, blocks external images.
  await app.press("Markdown Notes");
  await app.waitFor("label:Mermaid diagram");
  await app.waitFor("label:Chart");
  await app.waitFor("Remote");
  expect(requests).toEqual(["HTML Prototype:v1/chart.png", "Markdown Notes:v1/chart.png"]);

  // Reopening the prototype requires a new opt-in to annotation.
  await app.press("HTML Prototype");
  await app.waitFor("Use the prototype");

  // 3. Revisioned artifact compares manifests in Diff and restores an older revision after confirmation.
  requests.length = 0;
  await app.press("Revisioned Spec");
  await app.waitFor("Changed body");
  await app.press("Diff");
  await app.waitFor("label:Artifact body diff");
  await app.waitFor("Modified chart.png · image/png · 68 B → image/png · 68 B");
  await app.waitFor("Added v2.css · text/css · 12 B");
  await app.waitFor("Removed v1.css · text/css · 12 B");
  await app.press("label:Revision history");
  await app.chooseMenuItem("Revision 1 · User · just now");
  await app.waitFor("First body");
  await app.press("label:Artifact actions");
  await app.press("Restore this revision");
  await app.waitFor("label:Confirm artifact restore");
  await app.waitUntil(() => !app.shows("label:Artifact details"));
  expect(requests.length).toBe(0);
  await app.press("Restore");
  await app.waitFor("v3");
  expect(requests).toEqual(["restore 1 at 2"]);

  // 4. Image preview attaches a document without source mode.
  await app.press("Design review");
  await app.waitFor("label:Artifact image");
  expect(app.shows("Source")).toBe(false);
  await app.press("Reference in chat");
  await app.press("label:Discuss in new session");
  await app.type("label:Artifact question", "Review the chart");
  await app.press("label:Send artifact question");
  await app.waitFor("label:Open artifact selection, revision 1");
  const request = state.calls.find(call => call.name === "WorkspaceHost.createSession")!;
  expect(parseArtifactAnchors(String(request.args[8]))).toEqual([{
    kind: "artifact", artifact_id: `art-${"c".repeat(32)}`, rev: 1,
    selection: { kind: "document", quote: "Design review" },
  }]);
});

test("Storage & Cleanup settings displays disk usage, runs bulk cleanup safely, and saves retention policy", async () => {
  const state = createFixtureState();
  const now = Date.now();
  let storageReport: import("devcroft/native").WorkspaceStorageReportDto = {
    workspaceId: "ws-payments",
    totalSessionBytes: 3 * 1024 * 1024 * 1024,
    totalBuildArtifactBytes: 2 * 1024 * 1024 * 1024,
    prCheckoutsBytes: 256 * 1024 * 1024,
    discoveryReposBytes: 512 * 1024 * 1024,
    prCheckoutCount: 2,
    orphanedSessionDirCount: 0,
    sessions: [
      {
        sessionId: "task-1",
        title: "Merged clean session",
        cleanupPhase: "active",
        checkoutBytes: 2 * 1024 * 1024 * 1024,
        buildArtifactBytes: 1536 * 1024 * 1024,
        checkoutRepoCount: 2,
        uncommittedFileCount: 0,
        localOnlyCommitCount: 0,
        hasActiveAttempts: false,
        hasOpenTerminals: false,
        prStatus: "merged",
        lastActivityMs: now - 5 * 86_400_000,
        safeToArchive: true,
        buildArtifactDirs: ["api/target"],
      },
      {
        sessionId: "task-dirty",
        title: "Dirty local edits",
        cleanupPhase: "active",
        checkoutBytes: 1024 * 1024 * 1024,
        buildArtifactBytes: 512 * 1024 * 1024,
        checkoutRepoCount: 1,
        uncommittedFileCount: 2,
        localOnlyCommitCount: 1,
        hasActiveAttempts: false,
        hasOpenTerminals: false,
        prStatus: "open",
        lastActivityMs: now - 2 * 86_400_000,
        safeToArchive: false,
        buildArtifactDirs: ["web/node_modules"],
      },
    ],
    policy: {
      autoArchiveMergedPrs: false,
      mergedPrGraceHours: 24,
      autoArchiveIdleEnabled: false,
      idleDays: 14,
      pruneStalePrCheckoutsEnabled: true,
      prCheckoutIdleDays: 14,
      updatedAtMs: 0,
    },
  };

  const app = await open("./App.tsx", {
    width: 1280,
    height: 820,
    platform: "macos",
    modules: {
      "devcroft/native": {
        ...buildNativeMocks(state),
        "WorkspaceHost.inspectWorkspaceStorage": async (workspaceId: string) => {
          state.calls.push({ name: "WorkspaceHost.inspectWorkspaceStorage", args: [workspaceId] });
          return clone(storageReport);
        },
        "WorkspaceHost.updateWorkspaceCleanupPolicy": async (input: import("devcroft/native").WorkspaceUpdateCleanupPolicyInput) => {
          state.calls.push({ name: "WorkspaceHost.updateWorkspaceCleanupPolicy", args: [input] });
          storageReport = {
            ...storageReport,
            policy: {
              autoArchiveMergedPrs: input.autoArchiveMergedPrs,
              mergedPrGraceHours: input.mergedPrGraceHours,
              autoArchiveIdleEnabled: input.autoArchiveIdleEnabled,
              idleDays: input.idleDays,
              pruneStalePrCheckoutsEnabled: input.pruneStalePrCheckoutsEnabled,
              prCheckoutIdleDays: input.prCheckoutIdleDays,
              updatedAtMs: now,
            },
          };
          return clone(storageReport.policy);
        },
        "WorkspaceHost.bulkCleanupWorkspace": async (input: import("devcroft/native").WorkspaceBulkCleanupInput) => {
          state.calls.push({ name: "WorkspaceHost.bulkCleanupWorkspace", args: [input] });
          if (input.action === "archive_merged_pr_sessions") {
            storageReport = {
              ...storageReport,
              totalSessionBytes: 1024 * 1024 * 1024,
              totalBuildArtifactBytes: 512 * 1024 * 1024,
              sessions: storageReport.sessions.filter((s) => s.sessionId !== "task-1"),
            };
            return {
              archivedSessionCount: 1,
              cleanedBuildDirCount: 0,
              prunedPrCheckoutCount: 0,
              skippedSessionCount: 0,
              reclaimedBytes: 2 * 1024 * 1024 * 1024,
              archivedSessionIds: ["task-1"],
              skippedReasons: [],
            };
          }
          if (input.action === "clean_build_artifacts") {
            storageReport = {
              ...storageReport,
              totalBuildArtifactBytes: 0,
              sessions: storageReport.sessions.map((s) => ({
                ...s,
                buildArtifactBytes: 0,
                buildArtifactDirs: [],
              })),
            };
            return {
              archivedSessionCount: 0,
              cleanedBuildDirCount: 1,
              prunedPrCheckoutCount: 0,
              skippedSessionCount: 0,
              reclaimedBytes: 512 * 1024 * 1024,
              archivedSessionIds: [],
              skippedReasons: [],
            };
          }
          return {
            archivedSessionCount: 0,
            cleanedBuildDirCount: 0,
            prunedPrCheckoutCount: 0,
            skippedSessionCount: 0,
            reclaimedBytes: 0,
            archivedSessionIds: [],
            skippedReasons: [],
          };
        },
      },
    },
  });

  await app.waitFor("Add rate limiting");
  await app.press("label:Settings");
  await app.press("label:Settings for cluster-platform");
  await app.waitFor("label:Storage & Cleanup");
  await app.press("label:Storage & Cleanup");

  // Verify summary cards, session badges, and safety (no Archive button on dirty session).
  await app.waitFor("Merged clean session");
  await app.waitFor("Dirty local edits");
  expect(app.shows("3.00 GB")).toBe(true);
  expect(app.shows("PR merged")).toBe(true);
  expect(app.shows("2 uncommitted · 1 local commit")).toBe(true);
  expect(app.shows("label:Archive clean session Merged clean session")).toBe(true);
  expect(app.shows("label:Archive clean session Dirty local edits")).toBe(false);

  // Archive clean merged sessions in bulk.
  await app.press("label:Archive clean merged sessions");
  await app.waitFor("Archived 1 session · reclaimed 2.00 GB.");
  expect(
    state.calls.some(
      (c) =>
        c.name === "WorkspaceHost.bulkCleanupWorkspace" &&
        (c.args[0] as { action: string }).action === "archive_merged_pr_sessions",
    ),
  ).toBe(true);

  // Clean build caches on remaining dirty session without archiving it.
  await app.press("label:Clean build caches across idle sessions");
  await app.waitFor("Cleaned 1 build cache · reclaimed 512.0 MB.");
  expect(app.shows("Dirty local edits")).toBe(true);

  // Toggle retention policy switches and save.
  await app.press("label:Auto-archive clean sessions after PR merges or closes");
  await app.press("label:Auto-archive clean idle sessions");
  await app.press("label:General");
  await app.press("label:Storage & Cleanup");
  await app.waitFor("label:Discard cleanup policy");
  await app.press("label:Save cleanup policy");
  await app.waitFor("Retention policy saved.");

  const policySave = state.calls.find((c) => c.name === "WorkspaceHost.updateWorkspaceCleanupPolicy");
  expect(policySave).toBeDefined();
  const savedInput = policySave!.args[0] as import("devcroft/native").WorkspaceUpdateCleanupPolicyInput;
  expect(savedInput.autoArchiveMergedPrs).toBe(true);
  expect(savedInput.autoArchiveIdleEnabled).toBe(true);
  expect(savedInput.idleDays).toBe(14);
});

test("Cmd+K command bar navigates workspaces, tabs, general chats, wiki, and tools; Cmd+F focuses sidebar search", async () => {
  const state = createFixtureState();
  state.conversations["conv-gen-cmdbar"] = {
    warmCompactionMilestone: "",
    backgroundTasks: [],
    summary: {
      conversationId: "conv-gen-cmdbar",
      workspaceId: "",
      profileId: "prof-work",
      sessionId: "",
      parentConversationId: "",
      pullRequestId: "",
      kind: "general",
      title: "Architecture Q&A",
      providerInstanceId: "pi-codex",
      pinnedRefsJson: "",
      activeBackgroundTaskCount: 0,
      activeAttemptStatus: "idle",
      queuedCount: 0,
      pendingRequestCount: 0,
      blocked: false,
      revision: 1,
      createdAtMs: 1710000000000,
      updatedAtMs: 1710000009000,
    },
    highWaterSeq: 0,
    items: [],
    workRequests: [],
    attempts: [],
    pendingRequests: [],
    pendingChildRequestIds: [],
    delegations: [],
    artifactPublications: [],
    liveTraceJson: "",
  };

  const baseMocks = buildNativeMocks(state);
  const app = await open("./App.tsx", {
    width: 1280,
    height: 820,
    platform: "macos",
    host: {},
    modules: {
      nsh: {
        "Storage.getItem": async () => null,
        "Storage.setItem": async () => {},
      },
      "devcroft/native": {
        ...baseMocks,
        "WikiHost.search": async () => [
          { slug: "guides/command-bar", title: "Command Bar Guide", tags: ["keyboard"], updatedAtMs: Date.now() },
        ],
        "WikiHost.get": async (slug: string) => ({
          summary: { slug, title: "Command Bar Guide", tags: ["keyboard"], updatedAtMs: Date.now() },
          source: "# Command Bar Guide\n\nPress Cmd+K to jump anywhere.",
          markdown: "# Command Bar Guide\n\nPress Cmd+K to jump anywhere.",
          frontmatterYaml: "",
          contentSha256: "sha-cmdbar",
          backlinks: [],
          outlinks: [],
        }),
      },
    },
  });

  await app.waitFor("Add rate limiting");

  // 1. Sidebar search shows ⌘F and Cmd+F focuses it.
  expect(app.shows("⌘F")).toBe(true);
  await app.keyboard.press("mod+f");
  await app.keyboard.press("r");
  expect(app.value("label:Filter sessions")).toBe("r");
  await app.press("label:Clear search");

  // 2. Cmd+K opens Command Bar and toggles it closed.
  await app.keyboard.press("mod+k");
  await app.waitFor("label:Search Command Palette");
  await app.waitFor("TABS & VIEWS");
  await app.waitFor("WORKSPACES");
  await app.waitFor("TOOLS");
  await app.keyboard.press("mod+k");
  await app.waitUntil(() => !app.shows("label:Search Command Palette"));

  // 3. Navigate to a workspace tab (Tasks) via Cmd+K.
  await app.keyboard.press("mod+k");
  await app.waitFor("label:Search Command Palette");
  await app.type("label:Search Command Palette", "Tasks");
  await app.keyboard.press("enter");
  await app.waitFor("label:Search tasks");
  expect(app.shows("⌘F")).toBe(true);

  // 4. Navigate directly to a General Chat via Cmd+K (@ filter).
  await app.keyboard.press("mod+k");
  await app.waitFor("label:Search Command Palette");
  await app.type("label:Search Command Palette", "@ Architecture Q&A");
  await app.waitFor("Architecture Q&A");
  await app.keyboard.press("enter");
  await app.waitFor("label:Filter general chats");

  // 5. Navigate to a Wiki page via Cmd+K (/ filter).
  await app.keyboard.press("mod+k");
  await app.waitFor("label:Search Command Palette");
  await app.type("label:Search Command Palette", "/ Command Bar");
  await app.waitFor("Command Bar Guide");
  await app.keyboard.press("enter");
  await app.waitFor("label:Wiki rich editor");

  // 6. Invoke a tool (Toggle Terminal) via Cmd+K.
  await app.keyboard.press("mod+k");
  await app.waitFor("label:Search Command Palette");
  await app.type("label:Search Command Palette", "Toggle Terminal");
  await app.keyboard.press("enter");
  await app.waitFor("label:Workspace Terminal");
});

function subtaskLaunchFixture() {
  const state = createFixtureState();
  const parent = state.tickets[0];
  const session = state.sessions["session-1"];
  session.linkedTasks = session.summary.linkedTasks = [{ ...parent, implementation: true }];
  const detail: TaskDetailDto = {
    summary: parent, description: "Enforce account quotas.", comments: [], artifacts: [],
    sessions: [{ ...session.summary, implementation: true }],
    subtasks: [{ taskId: "ticket-8", taskNumber: 8, title: "Add retry banner", status: "todo", description: "Show the retry interval." }],
    pullRequests: [{ pullRequestId: "pr-74", workspaceRepoId: "repo-api", repoName: "api", prNumber: 74,
      title: "Limits", state: "open", isDraft: false, author: "", baseRef: "main", headRef: "feat/limits",
      watched: false, checksJson: "[]", syncedAtMs: 0, url: "" }],
  };
  const modules = { "devcroft/native": { ...buildNativeMocks(state), "TaskHost.get": async () => clone(detail) } };
  return { state, modules };
}

test("Run in Child scopes delegation to the subtask from Tasks and the session inspector", async () => {
  const { state, modules } = subtaskLaunchFixture();
  const app = await open("./App.tsx", { width: 1600, height: 900, platform: "macos", clock: { time: Date.now() }, modules });
  await app.waitFor("label:Run subtask #8 in Child");
  await app.press("label:Run subtask #8 in Child");
  await app.waitFor("label:Child thread title");
  expect(app.value("label:Child thread title")).toBe("#8 Add retry banner");
  await app.press("label:Choose parent context");
  await app.waitFor("label:Share i-1");
  await app.press("label:Share i-1");
  await app.waitFor("label:Remove i-1");
  await app.keyboard.press("Escape");
  await app.press("label:Workspace Tasks");
  await app.waitFor("label:Start subtask #8");
  await app.press("label:Run subtask #8 in Child");
  await app.waitFor("label:Child thread prompt");
  await app.press("label:Target repo: web");
  await app.press("label:Create Child Thread");
  await app.waitFor("label:Pinned child thread header");
  const call = state.calls.find((c) => c.name === "ThreadHost.delegateChild")!;
  expect(call.args.slice(1, 4)).toEqual(["ws-1", "session-1", "#8 Add retry banner"]);
  expect(call.args[10]).toEqual([]);
  for (const text of ["ticket-8", "Show the retry interval.", "Enforce account quotas.", "update_task", "add_task_comment"]) {
    expect(String(call.args[4]).includes(text)).toBe(true);
  }
  expect(call.args[9]).toEqual(["web"]);
});

test("New linked session selects a committed session branch or a linked PR before the first turn", async () => {
  const { state, modules } = subtaskLaunchFixture();
  const app = await open("./App.tsx", { width: 1600, height: 900, platform: "macos", clock: { time: Date.now() }, modules });
  await app.press("label:Workspace Tasks");
  await app.waitFor("label:New linked session");
  await app.press("label:New linked session");
  await app.waitFor("label:Continue existing branch");
  await app.press("label:Continue existing branch");
  await app.press("api · devcroft/session-1 (Add rate limiting, committed changes only)");
  await app.press("label:Continue existing branch");
  await app.press("api · feat/limits (PR #74)");
  await app.type("label:Message", "Finish limits");
  await app.press("label:Send message");
  await app.waitUntil(() => state.calls.some((c) => c.name === "WorkspaceHost.createSession"));
  const call = state.calls.find((c) => c.name === "WorkspaceHost.createSession")!;
  expect(call.args[2]).toEqual(["ticket-7"]);
  expect(call.args[9]).toEqual({ prNumber: 74, workspaceRepoId: "repo-api", branchName: "feat/limits", baseRef: "origin/main", continueBranch: true });
});

test("Task branch continuation pins the active source session and clears it when the task is removed", async () => {
  const { state, modules } = subtaskLaunchFixture();
  const app = await open("./App.tsx", { width: 1600, height: 900, platform: "macos", clock: { time: Date.now() }, modules });
  await app.press("label:Workspace Tasks");
  await app.waitFor("label:New linked session");
  await app.press("label:New linked session");
  await app.waitFor("label:Continue existing branch");
  await app.press("label:Continue existing branch");
  await app.press("api · devcroft/session-1 (Add rate limiting, committed changes only)");
  await app.press("label:Remove task #7");
  expect(app.shows("label:Continue existing branch")).toBe(false);
  await app.type("label:Message", "Unrelated work");
  await app.press("label:Send message");
  await app.waitUntil(() => state.calls.some((c) => c.name === "WorkspaceHost.createSession"));
  const call = state.calls.find((c) => c.name === "WorkspaceHost.createSession")!;
  expect(call.args[2]).toEqual([]);
  expect(call.args[9]).toBe(undefined);
});

test("Run in Child resolves the parent when only a subtask is linked", async () => {
  const { state, modules } = subtaskLaunchFixture();
  const session = state.sessions["session-1"];
  session.linkedTasks = session.summary.linkedTasks = [{
    taskId: "ticket-8", taskNumber: 8, title: "Add retry banner", parentTaskId: "ticket-7", status: "todo", implementation: true,
  }];
  const app = await open("./App.tsx", { width: 1600, height: 900, platform: "macos", clock: { time: Date.now() }, modules });
  await app.waitFor("label:Run subtask #8 in Child");
  await app.press("label:Run subtask #8 in Child");
  await app.waitFor("label:Child thread prompt");
  expect(app.value("label:Child thread prompt")?.includes("Enforce account quotas.")).toBe(true);
});

function draftImage(path: string) {
  return { path, name: path.split("/").pop()!, mimeType: "image/png", width: 1200, height: 600,
    thumbnailDataUrl: `data:image/png;base64,${artifactPixel}` };
}

const mediaFixture = {
  kind: "media", media_id: "med-0123456789abcdef0123456789abcdef",
  width: 1200, height: 600, name: "screenshot.png", mime_type: "image/png", size_bytes: 1024,
};

test("Image preview fits the original, zooms and pans within the window", async () => {
  const state = createFixtureState();
  const item = state.conversations["conv-session-1"].items[0];
  item.anchorsJson = JSON.stringify([{ ...mediaFixture, width: 348, height: 604 }]);
  const app = await open("./App.tsx", {
    width: 1280, height: 900, platform: "macos", clock: {}, host: {},
    modules: { "devcroft/native": {
      ...buildNativeMocks(state),
      "ContentHost.getConversationMedia": async () => ({
        src: `data:image/png;base64,${artifactPixel}`, filename: "screenshot.png", width: 348, height: 604,
      }),
    } },
  });
  await app.waitFor("label:Attached image screenshot.png");
  await app.press("label:Attached image screenshot.png");
  await app.waitFor("348×604");
  const frame = () => app.layout("id:image-preview-frame")!;
  const image = () => app.layout("id:image-preview-content")!;
  expect(frame().width).toBe(348);
  expect(frame().height).toBe(604);
  expect(frame().x).toBe(466);
  await app.press("label:Zoom in");
  expect(frame().width).toBe(435);
  await app.press("label:Zoom out");
  expect(frame().width).toBe(348);
  await app.wheel("id:image-preview-frame", { y: -200 });
  expect(image().height).toBeGreaterThan(900);
  expect(frame().height).toBeLessThan(900);
  const beforeDrag = image().y;
  await app.drag("id:image-preview-frame", { y: 40 });
  expect(image().y).toBeGreaterThan(beforeDrag);
  await app.press("label:Reset zoom");
  expect(frame().height).toBe(604);
  await app.setViewport(960, 540);
  expect(frame().height).toBeLessThan(540);
  expect(Math.abs(frame().width / frame().height - 348 / 604)).toBeLessThan(0.01);
  expect(image().height).toBe(frame().height);
  await app.wheel("id:image-preview-frame", { y: 5000 });
  expect(Math.round(image().height)).toBe(60);
  await app.wheel("id:image-preview-frame", { y: -5000 });
  expect(image().height).toBe(604 * 8);
  await app.press("label:Close image preview");
  await app.waitUntil(() => !app.shows("id:image-preview-frame"));
});

test("Conversation images use scoped thumbnails, legacy locators and on-demand originals", async () => {
  const state = createFixtureState();
  const conv = state.conversations["conv-session-1"];
  const requests: import("devcroft/native").ConversationMediaInput[] = [];
  const legacy: import("devcroft/native").LegacyImageInput[] = [];
  const image = { src: `data:image/png;base64,${artifactPixel}`, filename: "screenshot.png", width: 1200, height: 600 };
  const user = conv.items[0];
  user.content = "";
  user.anchorsJson = JSON.stringify([mediaFixture, { kind: "file_attachment", path: "/not-readable/old.png", name: "old.png", mime_type: "image/png" }]);
  conv.items[1].content = `![Agent capture](devcroft:media/${mediaFixture.media_id})\n\n![Image body](devcroft:artifact/art-image/2)`;
  const app = await open("./App.tsx", {
    width: 1440, height: 1400, platform: "macos", clock: {}, host: {},
    modules: { "devcroft/native": {
      ...buildNativeMocks(state),
      "ContentHost.getConversationMedia": async (req: import("devcroft/native").ConversationMediaInput) => {
        requests.push(req);
        return image;
      },
      "ContentHost.getLegacyAttachmentImage": async (req: import("devcroft/native").LegacyImageInput) => {
        legacy.push(req);
        return image;
      },
      "ContentHost.getArtifact": async () => ({ artifact: { mimeType: "image/png" }, content: image.src }),
    } },
  });
  await app.waitFor("label:Enlarge Agent capture");
  await app.waitFor("label:Enlarge Image body");
  await app.waitFor("label:Attached image screenshot.png");
  expect(app.shows(`id:user-bubble-${user.itemId}`)).toBe(false);
  expect(requests.every(r => r.requestingConversationId === conv.summary.conversationId && r.maxEdgePx > 0)).toBe(true);
  expect(legacy[0].timelineItemSeq).toBe(user.itemSeq);
  expect(legacy[0].anchorIndex).toBe(1);
  await app.press("label:Enlarge Agent capture");
  await app.waitFor("label:Copy Image");
  await app.waitFor("1200×600");
  expect(app.layout("id:image-preview-frame")!.width).toBe(1200);
  expect(requests.filter(r => !r.maxEdgePx).length).toBe(1);
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("label:Close image preview"));
  await app.press("label:Attached image old.png");
  await app.waitUntil(() => legacy.some(r => !r.maxEdgePx));
});

test("Queued screenshot editing requires a confirmed cancellation and keeps mixed anchor order", async () => {
  const state = createFixtureState();
  const conv = state.conversations["conv-session-1"];
  const anchors = [mediaFixture, { kind: "artifact", artifact_id: "art-" + "b".repeat(32), rev: 2,
    selection: { kind: "document", quote: "Spec" } }];
  conv.summary.queuedCount = 1;
  conv.workRequests.push({ ...conv.workRequests[0], requestId: "edit", commandId: "previous", prompt: "",
    status: "queued", anchorsJson: JSON.stringify(anchors), ownerAttemptId: "" });
  const mocks = buildNativeMocks(state);
  const cancel = mocks["ThreadHost.cancelQueuedWork"];
  let admitted = true;
  mocks["ThreadHost.cancelQueuedWork"] = async req => admitted ? { workRequest: null, deduplicated: false } : cancel(req);
  const app = await open("./App.tsx", {
    width: 1440, height: 1050, platform: "macos", clock: {}, host: {},
    modules: { "devcroft/native": { ...mocks,
      "ContentHost.getConversationMedia": async () => ({ src: draftImage("x").thumbnailDataUrl, width: 1200, height: 600, filename: "screenshot.png" }),
    } },
  });
  await app.waitFor("label:Edit queued message");
  await app.press("label:Edit queued message");
  await app.waitFor("The queued message could not be cancelled. Your draft is unchanged.");
  expect(app.shows("label:Attached image screenshot.png")).toBe(false);
  admitted = false;
  await app.press("label:Edit queued message");
  await app.waitFor("label:Attached image screenshot.png");
  expect(app.value("label:Message")).toBe("");
  await app.press("label:Send message");
  await app.waitUntil(() => state.calls.some(c => c.name === "ThreadHost.enqueueWork"));
  const sent = state.calls.find(c => c.name === "ThreadHost.enqueueWork")!;
  expect(sent.args[0] === "previous").toBe(false);
  expect(sent.args[8]).toBe("");
  expect(JSON.parse(String(sent.args[10]))).toEqual(anchors);
});

function mockCancelledReplay(state: MockState, mocks: ReturnType<typeof buildNativeMocks>) {
  const enqueue = mocks["ThreadHost.enqueueWork"];
  const attempts: import("devcroft/native").ThreadEnqueueWorkInput[] = [];
  mocks["ThreadHost.enqueueWork"] = async request => {
    attempts.push(request);
    if (attempts.length === 1) throw new Error("Enqueue interrupted");
    if (request.commandId !== attempts[0].commandId) return enqueue(request);
    const conv = state.conversations[request.conversationId];
    const workRequest = {
      ...state.conversations["conv-session-1"].workRequests[0],
      conversationId: request.conversationId, commandId: request.commandId,
      prompt: request.prompt, anchorsJson: request.anchorsJson,
      status: "cancelled", cancelledWhileQueued: true,
    };
    conv.summary.revision = 42;
    return { workRequest, attempt: null, userItem: null, conversationRevision: 42, deduplicated: true };
  };
  return attempts;
}

test("General screenshot retries reuse the command until cancellation and refresh the revision before resending", async () => {
  const state = createFixtureState();
  const mocks = buildNativeMocks(state);
  const attempts = mockCancelledReplay(state, mocks);
  const app = await open("./App.tsx", { width: 1200, height: 880, platform: "macos", clock: {}, host: {}, modules: { "devcroft/native": mocks } });
  await app.waitFor("Add rate limiting");
  await app.press("label:Workspace");
  await app.press("label:General");
  await app.waitFor("label:New General Chat");
  await app.press("label:New General Chat");
  await app.dropFiles("id:conversation-composer", ["file:///tmp/only.png"]);
  await app.waitFor("label:Attached image only.png");
  await app.press("label:Send message");
  await app.waitUntil(() => attempts.length === 1);
  await app.waitFor("label:Attached image only.png");
  await app.press("label:Send message");
  await app.waitUntil(() => attempts.length === 2);
  expect(attempts[0].prompt).toBe("");
  expect(attempts[1]).toEqual(attempts[0]);
  await app.waitUntil(() => app.texts().some(t => t.includes("Send again to submit your draft")));
  expect(app.shows("label:Attached image only.png")).toBe(true);
  await app.press("label:Send message");
  await app.waitUntil(() => attempts.length === 3);
  expect(attempts[2].commandId).not.toBe(attempts[0].commandId);
  expect(attempts[2].anchorsJson).toBe(attempts[0].anchorsJson);
  expect(attempts[2].expectedRevision).toBe(42);
  expect(state.calls.filter(c => c.name === "ThreadHost.createConversation").length).toBe(1);
});

async function pendingEditFixture(mode: "navigate" | "type" | "lost" | "admit" | "offline") {
  const state = createFixtureState();
  const conv = state.conversations["conv-session-1"];
  const anchors = [{ kind: "file_attachment", path: "/host/attachments/private.png", name: "legacy.png", mime_type: "image/png" }, mediaFixture];
  conv.summary.queuedCount = 1;
  const queued = { ...conv.workRequests[0], requestId: "queued-edit", prompt: "Saved text", status: "queued",
    anchorsJson: JSON.stringify(anchors), ownerAttemptId: "" };
  conv.workRequests.push(queued);
  let release!: () => void;
  const gate = new Promise<void>(resolve => { release = resolve; });
  const mocks = buildNativeMocks(state);
  const cancel = mocks["ThreadHost.cancelQueuedWork"];
  let started = false;
  let offline = false;
  const snapshot = mocks["ThreadHost.getConversation"];
  mocks["ThreadHost.getConversation"] = async req => {
    if (offline) throw new Error("Connection closed");
    return snapshot(req);
  };
  mocks["ThreadHost.cancelQueuedWork"] = async req => {
    started = true;
    await gate;
    if (mode === "admit") {
      queued.status = "running";
      throw new Error("already admitted");
    }
    const result = await cancel(req);
    offline = mode === "offline";
    if (offline || mode === "lost") throw new Error("response lost");
    return result;
  };
  const image = async () => ({ src: draftImage("x").thumbnailDataUrl, width: 1200, height: 600, filename: "legacy.png" });
  const app = await open("./App.tsx", { width: 1440, height: 1050, platform: "macos", clock: {}, host: {},
    modules: { "devcroft/native": { ...mocks, "ContentHost.getLegacyAttachmentImage": image, "ContentHost.getConversationMedia": image } } });
  await app.waitFor("label:Edit queued message");
  await app.press("label:Edit queued message");
  await app.waitUntil(() => started);
  return { app, state, release, queued, reconnect: () => { offline = false; } };
}

test("Queued edit returns to the originating session after navigation and reuses a typed legacy locator", async () => {
  const { app, state, release, queued } = await pendingEditFixture("navigate");
  await app.press("label:Workspace Tasks");
  await app.waitUntil(() => !app.shows("label:Message"));
  release();
  await app.waitUntil(() => queued.status === "cancelled");
  await app.press("label:Sessions");
  await app.waitFor("label:Message");
  await app.waitUntil(() => app.value("label:Message") === "Saved text");
  expect(app.shows("label:Retry last request")).toBe(false);
  await app.press("label:Send message");
  await app.waitUntil(() => state.calls.some(c => c.name === "ThreadHost.enqueueWork"));
  const sent = state.calls.find(c => c.name === "ThreadHost.enqueueWork")!;
  expect(JSON.parse(String(sent.args[10]))).toEqual([{ kind: "legacy_attachment", request_id: queued.requestId, anchor_index: 0 }, mediaFixture]);
});

test("Queued edit preserves concurrent typing and offers separate recovery", async () => {
  const { app, release } = await pendingEditFixture("type");
  await app.type("label:Message", "New text");
  release();
  await app.waitFor("label:Restore queued message");
  expect(app.value("label:Message")).toBe("New text");
  await app.keyboard.press("mod+a");
  await app.keyboard.press("backspace");
  await app.press("label:Restore queued message");
  await app.waitUntil(() => app.value("label:Message") === "Saved text");
  await app.waitFor("label:Attached image legacy.png");
});

test("Queued edit reconciles a lost cancellation response against the host", async () => {
  const { app, release } = await pendingEditFixture("lost");
  release();
  await app.waitUntil(() => app.value("label:Message") === "Saved text");
  await app.waitFor("label:Attached image legacy.png");
  expect(app.shows("label:Retry last request")).toBe(false);
});

test("Queued edit never restores an admitted request", async () => {
  const { app, release } = await pendingEditFixture("admit");
  release();
  await app.waitFor("The queued message could not be cancelled. Your draft is unchanged.");
  expect(app.value("label:Message")).toBe("");
  expect(app.shows("label:Restore queued message")).toBe(false);
});

test("General screenshot draft retries revision conflict with fresh receipt", async () => {
  const state = createFixtureState();
  const mocks = buildNativeMocks(state);
  const enqueue = mocks["ThreadHost.enqueueWork"];
  const calls: import("devcroft/native").ThreadEnqueueWorkInput[] = [];
  mocks["ThreadHost.enqueueWork"] = async req => {
    calls.push(req);
    if (calls.length === 1) {
      state.conversations[req.conversationId].summary.revision = 43;
      throw new Error("conversation revision mismatch: expected 1, actual 43");
    }
    return enqueue(req);
  };
  const app = await open("./App.tsx", { width: 1200, height: 880, platform: "macos", clock: {}, host: {}, modules: { "devcroft/native": mocks } });
  await app.waitFor("Add rate limiting");
  await app.press("label:Workspace");
  await app.press("label:General");
  await app.waitFor("label:New General Chat");
  await app.press("label:New General Chat");
  await app.dropFiles("id:conversation-composer", ["file:///tmp/only.png"]);
  await app.waitFor("label:Attached image only.png");
  await app.press("label:Send message");
  await app.waitUntil(() => calls.length === 1);
  await app.waitFor("label:Attached image only.png");
  await app.press("label:Send message");
  await app.waitUntil(() => calls.length === 2);
  expect(calls[1].commandId === calls[0].commandId).toBe(false);
  expect(calls[1].expectedRevision).toBe(43);
  expect(calls[1].anchorsJson).toBe(calls[0].anchorsJson);
  expect(calls[1].prompt).toBe("");
  await app.waitUntil(() => !app.shows("label:Remove attachment only.png"));
});

test("Queued edit stays recoverable when both cancellation and snapshot responses are lost", async () => {
  const { app, release, reconnect } = await pendingEditFixture("offline");
  release();
  await app.waitFor("label:Check queued message");
  expect(app.value("label:Message")).toBe("");
  reconnect();
  await app.press("label:Check queued message");
  await app.waitUntil(() => app.value("label:Message") === "Saved text");
  await app.waitFor("label:Remove attachment legacy.png");
});

test("Queued edit survives a stale queued snapshot after lost cancellation and restores on late commit", async () => {
  const state = createFixtureState();
  const conv = state.conversations["conv-session-1"];
  conv.summary.queuedCount = 1;
  const queued = {
    ...conv.workRequests[0],
    requestId: "queued-stale-race",
    commandId: "cmd-stale-race",
    prompt: "Stale race draft",
    status: "queued",
    anchorsJson: JSON.stringify([mediaFixture]),
    ownerAttemptId: "",
  };
  conv.workRequests.push(queued);
  const mocks = buildNativeMocks(state);
  let cancelCalls = 0;
  mocks["ThreadHost.cancelQueuedWork"] = async () => {
    cancelCalls += 1;
    // First call times out BEFORE the host commits cancellation, so the immediate
    // recovery snapshot still sees status === "queued".
    if (cancelCalls === 1) throw new Error("RPC timed out");
    queued.status = "cancelled";
    queued.cancelledWhileQueued = true;
    conv.summary.queuedCount = 0;
    return { workRequest: queued, deduplicated: true };
  };
  const image = async () => ({ src: draftImage("x").thumbnailDataUrl, width: 1200, height: 600, filename: "shot.png" });
  const app = await open("./App.tsx", {
    width: 1440,
    height: 1050,
    platform: "macos",
    clock: {},
    host: {},
    modules: { "devcroft/native": { ...mocks, "ContentHost.getConversationMedia": image } },
  });
  await app.waitFor("label:Edit queued message");
  await app.press("label:Edit queued message");
  // Stale "queued" snapshot must keep the edit uncertain/recoverable, NOT discard it.
  await app.waitFor("label:Check queued message");
  expect(app.value("label:Message")).toBe("");
  // Host now commits cancellation late (or retries idempotently on check).
  queued.status = "cancelled";
  queued.cancelledWhileQueued = true;
  conv.summary.queuedCount = 0;
  await app.press("label:Check queued message");
  await app.waitUntil(() => app.value("label:Message") === "Stale race draft");
  await app.waitFor("label:Remove attachment screenshot.png");
});

test("Cancelling an unrelated queued message preserves another submission's idempotency receipt", async () => {
  const state = createFixtureState();
  const mocks = buildNativeMocks(state);
  const enqueue = mocks["ThreadHost.enqueueWork"];
  const calls: import("devcroft/native").ThreadEnqueueWorkInput[] = [];
  let failOnce = true;
  mocks["ThreadHost.enqueueWork"] = async (req) => {
    calls.push(req);
    if (req.prompt === "Queued A") {
      const res = await enqueue(req);
      const conv = state.conversations[req.conversationId];
      const item = conv.workRequests.find((w) => w.prompt === "Queued A");
      if (item) {
        item.commandId = req.commandId;
        item.status = "queued";
      }
      conv.summary.queuedCount = 1;
      return res;
    }
    if (req.prompt === "Submission B" && failOnce) {
      failOnce = false;
      // Simulate host committing B, then transport failing before client receives response.
      await enqueue(req);
      throw new Error("Transport closed after commit");
    }
    return enqueue(req);
  };
  const app = await open("./App.tsx", {
    width: 1200,
    height: 880,
    platform: "macos",
    clock: {},
    host: {},
    modules: { "devcroft/native": mocks },
  });
  await app.waitFor("Add rate limiting");
  await app.press("label:Workspace");
  await app.press("label:General");
  await app.waitFor("label:New General Chat");
  await app.press("label:New General Chat");

  // Seed an already-queued message A in the new general chat.
  await app.type("label:Message", "Queued A");
  await app.press("label:Send message");
  await app.waitUntil(() => calls.length === 1);
  await app.waitFor("label:Remove queued message");
  const genConv = state.conversations[calls[0].conversationId];

  // Submit B with an image: host commits B, response is lost -> receipt for B retained.
  await app.dropFiles("id:conversation-composer", ["file:///tmp/b.png"]);
  await app.waitFor("label:Attached image b.png");
  await app.type("label:Message", "Submission B");
  await app.press("label:Send message");
  await app.waitUntil(() => calls.length === 2);
  const cmdB1 = calls[1].commandId;

  // Cancel unrelated queued message A (different commandId).
  await app.press("label:Remove queued message");
  await app.waitUntil(() => genConv.workRequests[0].status === "cancelled");

  // Retry unchanged B -> must reuse B's original commandId so host deduplicates instead of duplicating!
  await app.press("label:Send message");
  await app.waitUntil(() => calls.length === 3);
  expect(calls[2].commandId).toBe(cmdB1);
  expect(calls[2].prompt).toBe("Submission B");
});

test("PR navigation and cancelled replays preserve a recovered screenshot draft", async () => {
  const state = createFixtureState();
  const basePr: PullRequestDto = {
    taskIds: [],
    pullRequestId: "pr-101",
    workspaceId: "ws-1",
    workspaceRepoId: "repo-1",
    repoName: "api-server",
    prNumber: 101,
    title: "First PR with screenshot draft",
    body: "Body 1",
    author: "emruz",
    state: "open",
    isDraft: false,
    baseRef: "main",
    headRef: "feat/one",
    baseOid: "aaaa1111",
    headOid: "bbbb2222",
    reviewDecision: "REVIEW_REQUIRED",
    url: "https://github.com/example/api/pull/101",
    refreshError: "",
    labels: [],
    checksJson: "[]",
    unresolvedThreads: 0,
    additions: 10,
    deletions: 2,
    watched: true,
    participating: true,
    authoredByMe: true,
    reviewRequested: false,
    sessionId: "",
    updatedAtMs: Date.now() - 10_000,
    syncedAtMs: Date.now(),
  };
  const secondPr: PullRequestDto = {
    ...basePr,
    pullRequestId: "pr-102",
    prNumber: 102,
    title: "Second PR for navigation",
    headRef: "feat/two",
  };
  const prConv1 = {
    ...clone(state.conversations["conv-session-1"]),
    summary: {
      ...clone(state.conversations["conv-session-1"].summary),
      conversationId: "conv-pr-101",
      kind: "pr_review",
      sessionId: "",
      pullRequestId: basePr.pullRequestId,
      title: "PR #101 review",
      queuedCount: 1,
    },
    items: [],
    attempts: [],
    workRequests: [{
      ...clone(state.conversations["conv-session-1"].workRequests[0]),
      requestId: "pr-queued-101",
      commandId: "cmd-pr-queued-101",
      conversationId: "conv-pr-101",
      prompt: "Recovered PR screenshot note",
      status: "queued",
      anchorsJson: JSON.stringify([mediaFixture]),
      ownerAttemptId: "",
    }],
  };
  const prConv2 = {
    ...clone(prConv1),
    summary: {
      ...clone(prConv1.summary),
      conversationId: "conv-pr-102",
      pullRequestId: secondPr.pullRequestId,
      title: "PR #102 review",
      queuedCount: 0,
    },
    workRequests: [],
  };
  state.conversations["conv-pr-101"] = prConv1;
  state.conversations["conv-pr-102"] = prConv2;

  const baseMocks = buildNativeMocks(state);
  const attempts = mockCancelledReplay(state, baseMocks);
  const image = async () => ({ src: draftImage("x").thumbnailDataUrl, width: 1200, height: 600, filename: "shot.png" });
  const mocks = {
    ...baseMocks,
    "ContentHost.listPullRequests": async () => [{ ...basePr }, { ...secondPr }],
    "ContentHost.syncPullRequests": async () => [{ ...basePr }, { ...secondPr }],
    "ContentHost.getPullRequest": async ({ pullRequestId }: import("devcroft/native").ContentGetPullRequestInput) =>
      pullRequestId === secondPr.pullRequestId ? { ...secondPr } : { ...basePr },
    "ContentHost.getPullRequestDiff": async ({ pullRequestId }: import("devcroft/native").ContentGetPullRequestDiffInput) => ({
      pullRequestId,
      baseOid: basePr.baseOid,
      headOid: basePr.headOid,
      diffText: "",
      files: [],
    }),
    "ContentHost.listPullRequestComments": async () => [],
    "ContentHost.listPrDraftComments": async () => [],
    "ContentHost.getConversationMedia": image,
  };
  const app = await open("./App.tsx", {
    width: 1440,
    height: 1050,
    platform: "macos",
    clock: {},
    host: {},
    modules: { "devcroft/native": mocks },
  });
  await app.waitFor("label:Pull Requests");
  await app.press("label:Pull Requests");
  await app.waitFor("First PR with screenshot draft");
  await app.press("First PR with screenshot draft");
  await app.press("First PR with screenshot draft");
  await app.waitFor("label:Edit queued message");
  await app.press("label:Edit queued message");
  await app.waitUntil(() => app.value("label:Message") === "Recovered PR screenshot note");
  await app.waitFor("label:Remove attachment screenshot.png");

  // Navigate to PR #102, then back to PR #101 -> recovered draft & screenshot must persist!
  await app.press("label:Back to pull requests");
  await app.waitFor("Second PR for navigation");
  await app.press("Second PR for navigation");
  await app.press("Second PR for navigation");
  await app.waitFor("label:Message");
  expect(app.value("label:Message")).toBe("");
  await app.press("label:Back to pull requests");
  await app.waitFor("First PR with screenshot draft");
  await app.press("First PR with screenshot draft");
  await app.press("First PR with screenshot draft");
  await app.waitUntil(() => app.value("label:Message") === "Recovered PR screenshot note");
  await app.waitFor("label:Remove attachment screenshot.png");
  await app.press("label:Send message");
  await app.waitUntil(() => attempts.length === 1);
  await app.press("label:Send message");
  await app.waitUntil(() => app.texts().some(t => t.includes("Send again to submit your draft")));
  expect(attempts[1]).toEqual(attempts[0]);
  expect(app.value("label:Message")).toBe("Recovered PR screenshot note");
  expect(app.shows("label:Remove attachment screenshot.png")).toBe(true);
  await app.press("label:Send message");
  await app.waitUntil(() => attempts.length === 3);
  expect(attempts[2].commandId).not.toBe(attempts[0].commandId);
  expect(attempts[2].anchorsJson).toBe(attempts[0].anchorsJson);
});

test("Queued edit of previously admitted retry recovers when cancellation response is lost", async () => {
  const state = createFixtureState();
  const conv = state.conversations["conv-session-1"];
  const retryReqId = "queued-retry-with-attempt";
  conv.summary.queuedCount = 1;
  const queuedRetry = {
    ...conv.workRequests[0],
    requestId: retryReqId,
    commandId: "cmd-queued-retry",
    prompt: "Retry screenshot prompt",
    status: "queued",
    anchorsJson: JSON.stringify([mediaFixture]),
    ownerAttemptId: "",
    cancelledWhileQueued: false,
    retryable: false,
  };
  conv.workRequests.push(queuedRetry);
  conv.attempts.push({
    ...conv.attempts[0],
    attemptId: "att-prior-failed",
    requestId: retryReqId,
    attemptNo: 1,
    status: "failed",
  });
  const mocks = buildNativeMocks(state);
  mocks["ThreadHost.cancelQueuedWork"] = async () => {
    // Host commits cancellation with authoritative cancelledWhileQueued=true,
    // then the RPC response is lost on the wire.
    queuedRetry.status = "cancelled";
    queuedRetry.cancelledWhileQueued = true;
    queuedRetry.retryable = true;
    conv.summary.queuedCount = 0;
    throw new Error("Transport dropped after commit");
  };
  const image = async () => ({ src: draftImage("x").thumbnailDataUrl, width: 1200, height: 600, filename: "shot.png" });
  const app = await open("./App.tsx", {
    width: 1440,
    height: 1050,
    platform: "macos",
    clock: {},
    host: {},
    modules: { "devcroft/native": { ...mocks, "ContentHost.getConversationMedia": image } },
  });
  await app.waitFor("label:Edit queued message");
  await app.press("label:Edit queued message");
  await app.waitUntil(() => app.value("label:Message") === "Retry screenshot prompt");
  await app.waitFor("label:Remove attachment screenshot.png");
  expect(app.shows("The queued message could not be cancelled. Your draft is unchanged.")).toBe(false);
});

test("Late cancellation via Check queued message invalidates the cancelled workspace receipt", async () => {
  const state = createFixtureState();
  const conv = state.conversations["conv-session-1"];
  const seedQueued = {
    ...conv.workRequests[0],
    requestId: "seed-media-queued",
    commandId: "cmd-seed-media",
    prompt: "Late cancel receipt check",
    status: "queued",
    anchorsJson: JSON.stringify([mediaFixture]),
    ownerAttemptId: "",
    cancelledWhileQueued: false,
    retryable: false,
  };
  conv.workRequests.push(seedQueued);
  conv.summary.queuedCount = 1;

  const mocks = buildNativeMocks(state);
  const baseEnqueue = mocks["ThreadHost.enqueueWork"];
  const baseCancel = mocks["ThreadHost.cancelQueuedWork"];
  const calls: import("devcroft/native").ThreadEnqueueWorkInput[] = [];
  let dropFirstEnqueue = true;
  let queuedWork: import("devcroft/native").WorkRequestDto | undefined;
  mocks["ThreadHost.enqueueWork"] = async (req) => {
    calls.push(req);
    if (dropFirstEnqueue) {
      dropFirstEnqueue = false;
      await baseEnqueue(req);
      queuedWork = conv.workRequests[conv.workRequests.length - 1];
      if (queuedWork) {
        queuedWork.commandId = req.commandId;
        queuedWork.status = "queued";
        queuedWork.cancelledWhileQueued = false;
        queuedWork.retryable = false;
      }
      conv.summary.queuedCount = 1;
      throw new Error("Enqueue response lost after commit");
    }
    return baseEnqueue(req);
  };
  let lateCancelPhase = false;
  mocks["ThreadHost.cancelQueuedWork"] = async (req) => {
    if (!lateCancelPhase) {
      return baseCancel(req);
    }
    // Lose the cancellation response while leaving snapshot stale ("queued").
    throw new Error("Cancel response lost before snapshot refresh");
  };
  const image = async () => ({ src: draftImage("x").thumbnailDataUrl, width: 1200, height: 600, filename: "shot.png" });
  const app = await open("./App.tsx", {
    width: 1440,
    height: 1050,
    platform: "macos",
    clock: {},
    host: {},
    modules: { "devcroft/native": { ...mocks, "ContentHost.getConversationMedia": image } },
  });

  // 1. Pull an existing MediaAnchor + prompt into the composer so both submissions share
  //    the exact same (scope, payload) receipt key.
  await app.waitFor("label:Edit queued message");
  await app.press("label:Edit queued message");
  await app.waitUntil(() => app.value("label:Message") === "Late cancel receipt check");
  await app.waitFor("label:Remove attachment screenshot.png");

  // 2. Submit with lost enqueue response -> host commits queued work, desktop retains receipt.
  await app.press("label:Send message");
  await app.waitUntil(() => calls.length === 1);
  const firstCommandId = calls[0].commandId;
  const firstAnchorsJson = calls[0].anchorsJson;

  // Clear local draft and refresh view so the committed queued message renders in the tray.
  await app.type("label:Message", "");
  await app.keyboard.press("mod+a");
  await app.keyboard.press("backspace");
  await app.waitUntil(() => app.value("label:Message") === "");
  await app.press("label:Remove attachment screenshot.png");
  await app.host.send("devcroft:event", {
    seq: 0,
    scope: "conversation:conv-session-1",
    kind: "work_request_queued",
    payloadJson: JSON.stringify({ conversation_id: "conv-session-1" }),
    resnapshotRequired: false,
  });
  await app.waitFor("label:Edit queued message");

  // 3. Edit the queued message: cancel RPC throws while snapshot still reports "queued".
  lateCancelPhase = true;
  await app.press("label:Edit queued message");
  await app.waitFor("label:Check queued message");

  // 4. Host commits cancellation late; user confirms via "Check queued message".
  if (queuedWork) {
    queuedWork.status = "cancelled";
    queuedWork.cancelledWhileQueued = true;
    conv.summary.queuedCount = 0;
  }
  await app.press("label:Check queued message");
  await app.waitUntil(() => app.value("label:Message") === "Late cancel receipt check");
  await app.waitFor("label:Remove attachment screenshot.png");

  // 5. Resubmit identical (MediaAnchor + prompt) -> MUST use a fresh commandId!
  await app.press("label:Send message");
  await app.waitUntil(() => calls.length === 2);
  expect(calls[1].anchorsJson).toBe(firstAnchorsJson);
  expect(calls[1].prompt).toBe("Late cancel receipt check");
  expect(calls[1].commandId).not.toBe(firstCommandId);
});

test("Retry affordance follows authoritative host retryable provenance", async () => {
  const state = createFixtureState();
  const conv = state.conversations["conv-session-1"];
  conv.items = [];
  conv.attempts = [{
    ...conv.attempts[0],
    attemptId: "att-legacy-cancelled",
    requestId: "req-legacy-cancelled",
    status: "cancelled",
  }];
  conv.workRequests = [{
    ...conv.workRequests[0],
    requestId: "req-legacy-cancelled",
    sourceKind: "user",
    status: "cancelled",
    ownerAttemptId: "att-legacy-cancelled",
    cancelledWhileQueued: false,
    retryable: false,
  }];
  const mocks = buildNativeMocks(state);
  const app = await open("./App.tsx", {
    width: 1440,
    height: 1050,
    platform: "macos",
    clock: {},
    host: {},
    modules: { "devcroft/native": mocks },
  });
  await app.waitFor("label:Message");
  expect(app.shows("label:Retry last request")).toBe(false);

  // When host marks retryable=true (even when user timeline item is paginated off-screen),
  // desktop must offer Retry.
  conv.workRequests[0].retryable = true;
  await app.host.send("devcroft:event", {
    seq: 0,
    scope: "conversation:conv-session-1",
    kind: "attempt_settled",
    payloadJson: JSON.stringify({ conversation_id: "conv-session-1", attempt_id: "att-legacy-cancelled" }),
    resnapshotRequired: false,
  });
  await app.waitFor("label:Retry last request");
});

async function resendAfterLostRemoval(beforeSnapshot: boolean) {
  const state = createFixtureState();
  const conv = state.conversations["conv-session-1"];
  const mocks = buildNativeMocks(state);
  const enqueue = mocks["ThreadHost.enqueueWork"];
  const read = mocks["ThreadHost.getConversation"];
  const calls: import("devcroft/native").ThreadEnqueueWorkInput[] = [];
  const queued = { ...conv.workRequests[0], requestId: "lost-remove", status: "queued" };
  mocks["ThreadHost.enqueueWork"] = async req => {
    calls.push(req);
    if (calls.length > 1) {
      if (req.commandId !== queued.commandId) return enqueue(req);
      return { workRequest: { ...queued }, attempt: null, userItem: null, conversationRevision: 2, deduplicated: true };
    }
    queued.commandId = req.commandId;
    queued.prompt = req.prompt;
    queued.anchorsJson = req.anchorsJson;
    conv.workRequests.push(queued);
    conv.summary.queuedCount = 1;
    throw new Error("Lost enqueue response");
  };
  let removing = false;
  let sawStale = false;
  mocks["ThreadHost.cancelQueuedWork"] = async () => {
    removing = true;
    throw new Error("Lost removal response");
  };
  mocks["ThreadHost.getConversation"] = async req => {
    const snapshot = await read(req);
    if (removing && snapshot.workRequests.some(r => r.requestId === queued.requestId && r.status === "queued")) {
      sawStale = true;
    }
    return snapshot;
  };
  const app = await open("./App.tsx", {
    width: 1440, height: 1050, platform: "macos", clock: {}, host: {},
    modules: { "devcroft/native": mocks },
  });
  const refresh = (kind: string) => app.host.send("devcroft:event", {
    seq: 0, scope: "conversation:conv-session-1", kind,
    payloadJson: JSON.stringify({ conversation_id: "conv-session-1" }),
    resnapshotRequired: false,
  });
  await app.waitFor("label:Message");
  await app.dropFiles("id:conversation-composer", ["file:///tmp/remove.png"]);
  await app.waitFor("label:Attached image remove.png");
  await app.type("label:Message", "Remove and resend");
  await app.press("label:Send message");
  await app.waitUntil(() => calls.length === 1);
  await refresh("work_request_enqueued");
  await app.waitFor("label:Remove queued message");
  await app.press("label:Remove queued message");
  await app.waitUntil(() => sawStale);
  queued.status = "cancelled";
  queued.cancelledWhileQueued = true;
  conv.summary.queuedCount = 0;
  if (beforeSnapshot) {
    await app.press("label:Send message");
    await app.waitUntil(() => calls.length === 2);
    expect(calls[1].commandId).toBe(calls[0].commandId);
    await app.waitUntil(() => app.texts().some(t => t.includes("Send again to submit your draft")));
    expect(app.shows("label:Attached image remove.png")).toBe(true);
  } else {
    await refresh("work_request_cancelled");
    await app.waitUntil(() => !app.shows("label:Remove queued message"));
  }
  await app.press("label:Send message");
  await app.waitUntil(() => calls.length === (beforeSnapshot ? 3 : 2));
  const fresh = calls.at(-1)!;
  expect(fresh.prompt).toBe(calls[0].prompt);
  expect(fresh.anchorsJson).toBe(calls[0].anchorsJson);
  expect(fresh.commandId).not.toBe(calls[0].commandId);
}

test("Remove queued message reconciles a late cancellation after both responses are lost", async () => {
  await resendAfterLostRemoval(false);
});

test("Replaying a cancelled enqueue before the snapshot preserves the screenshot draft for a fresh send", async () => {
  await resendAfterLostRemoval(true);
});

test("Completed work with a blocked delegation follows host retry eligibility", async () => {
  const state = createFixtureState();
  const conv = state.conversations["conv-session-1"];
  conv.summary.activeAttemptStatus = "unspecified";
  conv.attempts[0].status = "completed";
  conv.workRequests[0].status = "completed";
  conv.workRequests[0].retryable = false;
  conv.delegations.push({
    delegationId: "del-blocked", sessionId: conv.summary.sessionId,
    parentConversationId: "parent", parentAttemptId: "parent-attempt",
    childConversationId: conv.summary.conversationId, childRequestId: conv.workRequests[0].requestId,
    batchId: "batch", wakeParent: false, status: "blocked", resultSummary: "",
    createdAtMs: 1, settledAtMs: 2,
  });
  const app = await open("./App.tsx", {
    width: 1440, height: 1050, platform: "macos", clock: {}, host: {},
    modules: { "devcroft/native": buildNativeMocks(state) },
  });
  await app.waitFor("label:Message");
  expect(app.shows("label:Retry last request")).toBe(false);
  expect(app.shows("label:Retry request")).toBe(false);
  conv.workRequests[0].retryable = true;
  await app.host.send("devcroft:event", {
    seq: 0, scope: "conversation:conv-session-1", kind: "attempt_settled",
    payloadJson: JSON.stringify({ conversation_id: "conv-session-1", attempt_id: "att-1" }),
    resnapshotRequired: false,
  });
  await app.waitFor("label:Retry last request");
  await app.waitFor("label:Retry request");
});

test("inline references preserve exact destinations and leave independent selections attached", () => {
  const artifact = { kind: "artifact", id: "art-" + "a".repeat(32), title: "RFC · [v2] *handoff*", rev: 2 } as const;
  const other = { ...artifact, id: "art-" + "b".repeat(32) };
  const file = { kind: "file", title: "entry (1).ts", path: "api/my files/entry (1).ts" } as const;
  const wiki = { kind: "wiki", slug: "guide/install", title: "install" } as const;
  const refs = [artifact, other, file, wiki];
  const text = refs.map(mentionSource).join(", ");
  const parts = mentionParts(text, [], true, true);
  expect(parts.map(p => p.text).join("")).toBe(text);
  expect(parts.flatMap(p => p.mention ? [p.mention] : [])).toEqual(refs);
  const doc = { kind: "artifact", artifact_id: artifact.id, rev: 2, selection: { kind: "document", quote: artifact.title } } as const;
  const selection = { ...doc, selection: { kind: "markdown", quote: "RFC", start: 0, end: 3 } } as const;
  expect(remainingAttachments([doc, selection], parts)).toEqual([selection]);
  const old = "Read $" + artifact.title + ".";
  expect(mentionParts(old, [doc], true, true)[1].mention).toEqual(artifact);
  expect(mentionParts(old, [doc, { ...doc, artifact_id: other.id }], true, true)).toEqual([{ text: old }]);
  const literal = ["`@api/file.ts` and \\[[guide/install]]", "~~~", text, "~~~", "@user and $HOME"].join("\n");
  expect(mentionParts(literal, [doc], true, true)).toEqual([{ text: literal }]);
});

test("composer inserts, removes and sends inline mentions with the chosen artifact revision", async () => {
  const state = createFixtureState();
  const artifact: ArtifactSummaryDto = {
    artifactId: "art-" + "a".repeat(32), title: "RFC · Unified context handoff", mimeType: "text/markdown",
    latestRev: 3, updatedAtMs: Date.now(), archived: false, createdByConversationId: "conv-session-1",
  };
  const app = await open("./App.tsx", {
    width: 1400, height: 880, platform: "macos",
    modules: { "devcroft/native": {
      ...buildNativeMocks(state),
      "ContentHost.listArtifacts": async () => [artifact],
      "WikiHost.search": async () => [{ slug: "guide/install", title: "Install", tags: [] }],
    } },
  });
  await app.waitFor("label:Message");
  const reference = "label:Open artifact " + artifact.title + " · r3";
  await app.type("label:Message", "Review $RFC");
  await app.waitFor("label:Autocomplete $" + artifact.title);
  await app.keyboard.press("enter");
  await app.waitFor(reference);
  expect(app.shows("label:Remove artifact selection")).toBe(false);
  await app.keyboard.press("backspace");
  await app.keyboard.press("backspace");
  expect(app.value("label:Message")).toBe("Review ");
  expect(app.shows(reference)).toBe(false);
  expect(app.shows("label:Remove artifact selection")).toBe(false);
  await app.type("label:Message", "$RFC");
  await app.press("label:Autocomplete $" + artifact.title);
  await app.type("label:Message", "and [[inst");
  await app.waitFor("label:Autocomplete [[guide/install]]");
  await app.keyboard.press("tab");
  await app.waitFor("label:Open wiki guide/install");
  await app.type("label:Message", "please.");
  await app.keyboard.press("enter");
  await app.waitUntil(() => state.calls.some(c => c.name === "ThreadHost.enqueueWork"));
  const call = state.calls.find(c => c.name === "ThreadHost.enqueueWork")!;
  expect(call.args[8]).toBe(`Review [$${artifact.title}](devcroft:artifact/${artifact.artifactId}/3) and [[guide/install]] please.`);
  expect(parseArtifactAnchors(String(call.args[10]))).toEqual([{
    kind: "artifact", artifact_id: artifact.artifactId, rev: 3, selection: { kind: "document", quote: artifact.title },
  }]);
  await app.waitUntil(() => app.value("label:Message") === "");
  await app.waitFor(reference);
  expect(app.shows("label:Open artifact selection, revision 3")).toBe(false);
});

test("legacy user mentions open the original revision and the session file without a second chip", async () => {
  const state = createFixtureState();
  const id = "art-" + "a".repeat(32);
  const artifact: ArtifactSummaryDto = {
    artifactId: id, latestRev: 4, title: "Renamed plan", mimeType: "text/markdown",
    updatedAtMs: Date.now(), archived: false, createdByConversationId: "conv-session-1",
  };
  const snap = state.conversations["conv-session-1"];
  const title = "RFC · Unified context handoff for rollover, provider switching and delegation";
  snap.items[0].content = `Check @api/src/limiter.rs against $${title}.`;
  snap.items[0].anchorsJson = JSON.stringify([{
    kind: "artifact", artifact_id: id, rev: 1, selection: { kind: "document", quote: title },
  }, { kind: "file_attachment", path: "/host/attached.png", name: "attached.png", mime_type: "image/png" }]);
  const legacy: import("devcroft/native").LegacyImageInput[] = [];
  const app = await open("./App.tsx", {
    width: 1280, height: 1200, platform: "macos",
    modules: { "devcroft/native": {
      ...buildNativeMocks(state),
      "ContentHost.getLegacyAttachmentImage": async (request: import("devcroft/native").LegacyImageInput) => {
        legacy.push(request);
        return { src: `data:image/png;base64,${artifactPixel}`, filename: "attached.png", width: 100, height: 60 };
      },
      "ContentHost.listArtifacts": async () => [artifact],
      "ContentHost.listArtifactRevisions": async () => [{ rev: 1, summary: "", createdAtMs: 1, authorKind: "user" }],
      "ContentHost.getArtifact": async ({ artifactId, rev }: import("devcroft/native").ContentGetArtifactInput) => ({
        artifact, rev, assets: [], title: "", sizeBytes: 0, content: `Opened ${artifactId} revision ${rev}`,
      }),
    } },
  });
  const link = "label:Open artifact " + title + " · r1";
  await app.waitFor(link);
  expect(app.shows("label:Open artifact selection, revision 1")).toBe(false);
  expect(legacy[0].anchorIndex).toBe(1);
  expect(app.layout(link)!.width).toBeLessThan(230);
  await app.press("label:Open file api/src/limiter.rs");
  await app.waitFor("label:Tab limiter.rs");
  await app.press("label:Sessions");
  await app.waitFor(link);
  await app.press(link);
  await app.waitFor(`Opened ${id} revision 1`);
});
