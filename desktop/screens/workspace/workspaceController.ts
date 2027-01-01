import { createArtifactTopics } from "./artifactTopics";
import { scaleFont } from "../fontScale";
import { recordModelUse } from "../recentModels";
import { bindWorkspacePanes } from "./workspacePanes";
import { resolveFileLink } from "../fileLinks";
import { activityBuckets, type SidebarEntry, sidebarSessionStatus, hasLiveCheckout } from "../SidebarConversationRow";
import { createWorkspaceNavigation, globalDestinations, type Page } from "../workspaceNavigation";
import { createSessionStore, type ChildDraft, type SessionDraftTask } from "../sessionStore";
import { createUsageStore } from "../usageStore";
import { createWorkspaceStore } from "../workspaceStore";
import {
  token,
  Storage,
  batch,
  cleanup,
  computed,
  effect,
  host,
  keymap,
  lifecycle,
  platform,
  signal,
  untracked,
  windowSize,
  type InputRef,
  type ViewRef,
} from "nsh";
import { animateLayout } from "../../ui/motion";
import { applyContextUpdate } from "../providerUsage";
import {
  TURN_END_EVENTS,
  enqueueWithReceipt,
  createConversationActions,
  enqueueScopeKey,
  getOrCreateEnqueueReceipt,
  parseEventPayload,
  routeStreamEvent,
  payloadString,
  getConversationSnapshot,
} from "../conversationStream";
import { Window as DesktopWindow, isAvailable as desktopAvailable, titleBar, windowState } from "nsh/desktop";
import {
  ContentHost,
  HostBridge,
  InboxHost,
  ThreadHost,
  WorkspaceHost,
  TaskHost,
  type SubtaskDto,
  type TaskDetailDto,
  type TaskPullRequestLinkDto,
  type CheckoutRepoInputDto,
  type AgentSessionDto,
  type ArtifactBodyDto,
  type ArtifactRevisionDto,
  type ArtifactSummaryDto,
  type ConversationSnapshotDto,
  type ConversationSummaryDto,
  type EventEnvelopeDto,
  type EventSubscription,
  type InboxItemDto,
  type SessionDto,
  type SessionSummaryDto,
  type WorkspaceDto,
  type WorkspaceRepoDto,
  type WorkspaceSummaryDto,
} from "devcroft/native";
import { artifactFormat, type ArtifactLocation } from "../ArtifactView";
import { maxArtifactAnchors, serializeAnchors, type ArtifactAnchor, type MessageAnchor } from "../artifactAnchors";
import { createGeneralChatsView } from "../GeneralChatsView";
import { createEditorStore, repoKeyFor } from "../editorStore";
import { buildFileTree, createFolderExpansion, flattenFileTree } from "../FileTree";
import { createInboxStore, type InboxStore } from "../inboxStore";
import type { NotificationCenter } from "../notificationCenter";
import { nextCommandId } from "../hostUtils";
import { globalSettingsSectionMeta, workspaceSettingsSectionMeta, type SettingsSectionId } from "../SettingsView";
import { createPrTabState } from "../PullRequestView";
import type { CleanupTarget } from "../ConversationCleanupDialog";
import type { DiffModeOption } from "../SessionDiff";
import { checkoutOptions } from "../checkoutOptions";
import { buildAddressReviewPrompt, extractFullReviewFindings, primaryReviewShortSha } from "../threadUiHelpers";
import type { AddressReviewRequest } from "../WorkspaceConversation";
import type { SessionTool } from "../SessionInspector";
import {
  defaultSelectionForInstances,
  effortToWire,
  prefetchModelsForProfiles,
  reloadModelCatalog,
  reconcileSelectionForInstances,
  defaultExecutionOptionsForInstance,
  serializeTurnExecutionOptions,
  type ThreadModelSelection,
  type TurnExecutionOptions,
} from "../workspaceModels";
import { type PaletteGroup } from "../navigation/CommandPalette";
import {
  activePane,
  beginJumpRestore,
  isGlobalShortcutBlockedByScope,
  navigationMode,
  pushJumpLocation,
  setActivePane,
  showToast,
  terminalShortcut,
  type JumplistLocation,
  type PaneId,
} from "../navigation/navigationStore";
import { focusPane, getPaneController, getPaneCursor } from "../navigation/paneRegistry";
import { codeSearchShortcut, quickOpenShortcut, type CodeSearchMode } from "../CodeSearchDialog";
import { createTaskTabState } from "../TasksView";
import type { TerminalSelection } from "../TerminalDrawer";
import type { WorkspaceScreen } from "../workspaceUI";

export type HeaderDialog = "switcher" | "inbox" | "usage" | "keybindingsHelp";

const timelinePageSize = 100;

export const draftComposerId = "new-session";

function mergeTimeline(older: ConversationSnapshotDto, newer: ConversationSnapshotDto): ConversationSnapshotDto {
  const items = new Map(older.items.map((item) => [item.itemSeq, item]));
  for (const item of newer.items) items.set(item.itemSeq, item);
  const publications = new Map(older.artifactPublications.map((item) => [`${item.artifactId}/${item.rev}`, item]));
  for (const item of newer.artifactPublications) publications.set(`${item.artifactId}/${item.rev}`, item);
  return {
    ...newer,
    items: [...items.values()].sort((a, b) => a.itemSeq - b.itemSeq),
    artifactPublications: [...publications.values()].sort((a, b) => a.createdAtMs - b.createdAtMs),
  };
}

type ArtifactChatDraft = {
  workspaceId: string;
  profileId: string;
  anchor: ArtifactAnchor;
  selection: ThreadModelSelection;
  prompt: string;
  commandId: string;
};

export interface WorkspaceLayoutProps {
  inbox?: InboxStore;
  agentActivity?: InboxStore;
  notifications?: NotificationCenter;
  pendingNotificationItemId?: () => string | null;
  clearPendingNotificationItemId?: () => void;
  onDevModeChange?: (devMode: boolean) => void;
  onWorkspacesLoaded?: (workspaces: WorkspaceSummaryDto[]) => void;
}

export type WorkspaceController = ReturnType<typeof createWorkspaceController>;

export function createWorkspaceController(props: WorkspaceLayoutProps) {
  const { connection, hostReady, connectionError, connecting, hostUpdateDismissed, hostRestartPending, dataDir, profiles, workspaces, providerLogin, activeWorkspace } = createWorkspaceStore();

  const { page, settingsPage, generalChatTarget, prTarget, activePrId, wikiTarget, activeWikiSlug, chatMounted, wikiMounted, wikiDrafts, settingsSection, selectedEntryId } = createWorkspaceNavigation();
  let generalChatTargetNonce = 0;
  let prTargetNonce = 0;
  const lastWorkspaceStorageKey = "devcroft.ui.lastWorkspaceId";
  const lastRepoStorageKey = "devcroft.ui.lastRepoByWorkspace";
  const lastRepoByWorkspace = signal<Record<string, string>>({});
  const lastRepoLoaded = signal(false);
  let repoRestoredForWs = "";
  const selectedRepoId = signal<string | null>(null);
  const hasEditorRepo = computed(() => selectedRepoId() !== null);
  const checkoutPickerOpen = signal(false);
  const explorerActions = signal(false);
  const checkoutList = checkoutOptions(activeWorkspace, checkoutPickerOpen);
  const chosenSession = signal<SessionDto>();
  const editorSession = computed(() => {
    const chosen = chosenSession();
    if (!chosen || chosen.summary.workspaceId !== activeWorkspace()?.summary.workspaceId) return;
    return activeSession()?.summary.sessionId === chosen.summary.sessionId ? activeSession()! : chosen;
  });
  const editorSessionId = () => editorSession()?.summary.sessionId ?? "";
  const editorScope = () => editorSessionId() ? "session_repo" : "workspace_root";
  const editorCheckout = computed(() => editorSession()?.repos.find((r) =>
    r.workspaceRepoId === selectedRepoId() && r.checkoutPhase === "ready"));
  const editorBranch = () => editorCheckout() ? editorCheckout()?.branchName || "detached" : selectedWorkspaceRepo()?.defaultBranch;
  const editorSourceId = () => editorCheckout()?.sourceRepoId || selectedRepoId();
  const editorOptions = computed(() => checkoutList.checkouts().filter((r) => (r.sourceRepoId || r.workspaceRepoId) === editorSourceId()));
  const repoPickerOpen = signal(false);
  const refreshingRepos = signal(false);
  const repoExplorerKey = computed(() =>
    repoKeyFor(editorScope(), activeWorkspace()?.summary.workspaceId ?? "", editorSessionId(), selectedRepoId() ?? ""),
  );
  const repoFolderExpansion = createFolderExpansion(repoExplorerKey, { defaultExpanded: false });

  void Storage.getItem(lastRepoStorageKey)
    .then((raw) => {
      if (raw) {
        const parsed = JSON.parse(raw);
        if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
          lastRepoByWorkspace.set(parsed as Record<string, string>);
        }
      }
    })
    .catch(() => {})
    .finally(() => {
      lastRepoLoaded.set(true);
    });

  const rememberRepo = (workspaceId: string, repoId: string) => {
    lastRepoByWorkspace.update((prev) => {
      if (prev[workspaceId] === repoId) return prev;
      const next = { ...prev, [workspaceId]: repoId };
      void Storage.setItem(lastRepoStorageKey, JSON.stringify(next)).catch(() => {});
      return next;
    });
  };

  const selectWorkspaceRepo = (repoId: string | null, session?: SessionDto) => {
    chosenSession.set(session);
    checkoutPickerOpen.set(false);
    explorerActions.set(false);
    selectedRepoId.set(repoId);
    repoPickerOpen.set(false);
    const wsId = activeWorkspace()?.summary.workspaceId;
    if (wsId) repoRestoredForWs = wsId;
    if (wsId && repoId !== null) rememberRepo(wsId, repoId || "__root__");
  };
  const selectedArtifact = signal<(ArtifactLocation & { openedFromConversationId?: string }) | null>(null);
  const artifactOrigin = signal<ConversationSummaryDto | null>(null);
  const artifactOriginError = signal(false);
  const loadedArtifactMetadata = signal<ArtifactSummaryDto | null>(null);
  const artifactConversationOpen = computed(() => page() === "artifacts" && !!artifactOrigin());
  const artifactChatDraft = signal<ArtifactChatDraft | null>(null);
  const useOriginThread = signal(false);
  const showingOrigin = () => useOriginThread() && artifactConversationOpen();
  const hasArtifactSelection = computed(() => selectedArtifact() !== null);
  const artifactList = signal<{ workspaceId: string; entries: ArtifactSummaryDto[] } | null>(null);
  const artifactListError = signal("");
  const artifactVersion = signal(0);
  const { warmCompaction, coldWake, resumeFullContext, sessionDraft, selectedTaskId, taskRevision, taskChoices, taskChoiceError, activeSession, activeSessionThreadId, sessionMainSummary, activeSnapshot, conversationLoaded, tool, toolInitialRepoId, diffInitialMode, diffInitialAttemptId, diffRefreshToken, drafts, executionOptionsByConv, draftAnchors, enqueueReceipts, modelSelections, stream, actionBusy, actionError } = createSessionStore();
  let draftFocus = 0;
  // --- Shell layout state ---
  const query = signal("");
  const headerDialog = signal<HeaderDialog | undefined>();
  const paletteInitialQuery = signal("");
  const codeSearchMode = signal<CodeSearchMode | null>(null);
  const artifactWorkspaceId = computed(() => activeWorkspace()?.summary.workspaceId ?? "");
  // Keep section data and filters scoped to the active workspace.
  const workspaceTabs = computed(() => ({
    workspaceId: artifactWorkspaceId(),
    tasks: createTaskTabState(),
    prs: createPrTabState(),
    artifact: {
      body: signal<ArtifactBodyDto | null>(null),
      history: signal<ArtifactRevisionDto[]>([]),
      mode: signal<"preview" | "source" | "diff">("preview"),
    },
  }));
  const workspaceArtifacts = computed(() => {
    const list = artifactList();
    return list?.workspaceId === artifactWorkspaceId() ? list : null;
  });
  const activeArtifacts = computed(() => (workspaceArtifacts()?.entries ?? []).filter((artifact) => !artifact.archived));
  const selectedArtifactId = computed(() => selectedArtifact()?.artifactId);
  const selectedArtifactMetadata = computed(() => {
    const id = selectedArtifactId();
    const loaded = loadedArtifactMetadata();
    return workspaceArtifacts()?.entries.find((artifact) => artifact.artifactId === id)
      ?? (loaded && loaded.artifactId === id ? loaded : undefined);
  });
  const artifactProducerId = computed(() => selectedArtifactMetadata()?.createdByConversationId);
  const artifactConversationId = computed(() => {
    const producerId = artifactProducerId();
    return producerId === "" ? selectedArtifact()?.openedFromConversationId : producerId;
  });

  const createWorkspaceOpen = signal(false);
  const addPrWorkspace = signal<WorkspaceDto | null>(null);
  const settingsTarget = signal<WorkspaceDto | null>(null);
  // Pin the workspace on open, while accepting live refreshes for that same workspace.
  const settingsWorkspace = computed(() => {
    const target = settingsTarget();
    const active = activeWorkspace();
    return active?.summary.workspaceId === target?.summary.workspaceId ? active : target;
  });
  const settingsLoadError = signal("");
  let settingsRequest = 0;

  const resetSettingsTarget = () => {
    settingsRequest++;
    settingsTarget.set(activeWorkspace());
    settingsLoadError.set("");
  };
  const createChildDialog = signal<{ preferAlternateProviderId?: string; session?: SessionDto; title?: string; prompt?: string } | null>(null);
  const runSubtask = (session: SessionDto, parent: TaskDetailDto, subtask: SubtaskDto) => {
    const title = `#${subtask.taskNumber} ${subtask.title}`;
    createChildDialog.set({ session, title, prompt: [
      `Work only on subtask ${title} (task ID ${subtask.taskId}).`,
      subtask.description,
      `Parent task #${parent.summary.taskNumber} ${parent.summary.title} (${parent.summary.taskId})`,
      parent.description,
      `Use update_task on ${subtask.taskId} to set in_progress when starting and done after verification. If blocked, report the blocker and leave it open. Post a concise handoff for subtask #${subtask.taskNumber} with add_task_comment on parent task ${parent.summary.taskId} covering changes, verification and remaining work. Return only a short summary without build or exploration logs.`,
    ].filter(Boolean).join("\n\n") });
  };
  const startReviewDialog = signal<{ targetRepos?: string[] } | null>(null);
  const cleanupDialog = signal<(CleanupTarget & { workspaceId: string }) | null>(null);
  const renameTarget = signal<{ workspaceId: string; sessionId: string } | null>(null);
  const renameValue = signal("");
  const renameBusy = signal(false);
  const renameError = signal("");
  const toggleSessionPin = async ({ workspaceId, sessionId, pinned }: SessionSummaryDto) => {
    try {
      await WorkspaceHost.setSessionPinned({ workspaceId, sessionId, pinned: !pinned });
      if (!disposed) void refreshWorkspace(workspaceId);
    } catch (err) {
      if (!disposed && activeWorkspaceIdRef === workspaceId) {
        actionError.set(err instanceof Error ? err.message : String(err));
      }
    }
  };
  const openRenameSession = (session: SessionSummaryDto) => {
    const ws = activeWorkspace();
    if (!ws || session.cleanupPhase !== "active") return;
    renameError.set("");
    renameValue.set(session.title);
    if (!isSessionSelected() || session.sessionId !== activeSession()?.summary.sessionId) openTaskSession(session.sessionId);
    else if (sessionSurfaceOpen()) returnToSessionChat();
    renameTarget.set({
      workspaceId: ws.summary.workspaceId,
      sessionId: session.sessionId,
    });
  };
  const submitRename = async () => {
    const target = renameTarget();
    const nextTitle = renameValue().trim();
    if (!target || renameBusy()) return;
    if (!nextTitle || nextTitle === activeSession()?.summary.title) {
      renameTarget.set(null);
      return;
    }
    renameBusy.set(true);
    renameError.set("");
    try {
      const updated = await WorkspaceHost.renameSession({
        workspaceId: target.workspaceId,
        sessionId: target.sessionId,
        title: nextTitle,
      }
      );
      if (disposed) return;
      renameTarget.set(null);
      if (activeSession()?.summary.sessionId === updated.summary.sessionId) {
        activeSession.set(updated);
      }
      void refreshWorkspace(target.workspaceId);
    } catch (err) {
      if (!disposed) renameError.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (!disposed) renameBusy.set(false);
    }
  };
  const openSessionCleanup = (session: SessionSummaryDto, mode: "archive" | "delete") => {
    const workspaceId = activeWorkspace()?.summary.workspaceId;
    if (workspaceId) cleanupDialog.set({ workspaceId, id: session.sessionId, title: session.title, mode });
  };
  const terminalOpen = signal(false);
  const sidebarDocked = computed(() => windowSize().width >= 1024);
  const inspectorDocked = sidebarDocked;
  const sidebarOverride = signal<boolean | undefined>();
  const dockedInspectorOverride = signal<boolean | undefined>();
  const inspectorDrawerOpen = signal(false);
  const chatScreen = signal<ReturnType<typeof createGeneralChatsView> | null>(null);
  const wikiScreen = signal<WorkspaceScreen | null>(null);
  const routedScreen = signal<WorkspaceScreen | null>(null);
  const currentScreen = computed<WorkspaceScreen | null>(() => page() === "wiki" ? wikiScreen() : page() === "general-chats" ? chatScreen() : routedScreen());
  const sidebarSlot = computed(() => currentScreen()?.sidebar ?? null);
  const centerHeaderSlot = computed(() => currentScreen()?.header ?? null);
  const rightPaneSlot = computed(() => currentScreen()?.inspector ?? null);
  const activeSidebarPane = computed<PaneId | null>(() => {
    const slot = sidebarSlot();
    if (slot) return slot.pane ? slot.pane() : null;
    if (page() === "sessions" || page() === "artifacts" || page() === "editor") return "sidebar";
    return null;
  });
  const repoDirty = signal(false);
  let saveRepoFile: (() => void) | undefined;
  let searchInput: InputRef | undefined;
  let focusSearchOnMount = false;
  let profileSub: EventSubscription | null = null;
  let workspaceSub: EventSubscription | null = null;
  let reconnectTimer: ReturnType<typeof setTimeout> | undefined;
  let reconnectAttempt = 0;
  let lastEventSeq = 0;
  let activeWorkspaceIdRef = "";
  let workspaceGen = 0;
  let workspaceRefreshGen = 0;
  let sessionGen = 0;
  let convGen = 0;
  let subGen = 0;
  let inboxNavigationGen = 0;
  let disposed = false;

  const closeSubscription = (sub: EventSubscription | null) => {
    if (sub && typeof sub.close === "function") {
      sub.close();
    }
  };

  const clearReconnectTimer = () => {
    if (reconnectTimer !== undefined) {
      clearTimeout(reconnectTimer);
      reconnectTimer = undefined;
    }
  };

  const EVENT_REFRESH_COALESCE_MS = 60;
  let pendingEventRefreshTimer: ReturnType<typeof setTimeout> | undefined;
  let pendingEventRefresh: {
    wsId: string;
    workspace: boolean;
    sessionId: string;
    conversationId: string;
  } | null = null;

  const clearPendingEventRefresh = () => {
    if (pendingEventRefreshTimer !== undefined) {
      clearTimeout(pendingEventRefreshTimer);
      pendingEventRefreshTimer = undefined;
    }
    pendingEventRefresh = null;
  };

  const scheduleEventRefresh = (
    wsId: string,
    opts: { workspace?: boolean; sessionId?: string; conversationId?: string },
  ) => {
    if (disposed || activeWorkspaceIdRef !== wsId) return;
    if (!opts.workspace && !opts.sessionId && !opts.conversationId) return;
    if (!pendingEventRefresh || pendingEventRefresh.wsId !== wsId) {
      pendingEventRefresh = { wsId, workspace: false, sessionId: "", conversationId: "" };
    }
    if (opts.workspace) pendingEventRefresh.workspace = true;
    if (opts.sessionId) pendingEventRefresh.sessionId = opts.sessionId;
    if (opts.conversationId) pendingEventRefresh.conversationId = opts.conversationId;
    if (pendingEventRefreshTimer !== undefined) return;
    pendingEventRefreshTimer = setTimeout(() => {
      pendingEventRefreshTimer = undefined;
      const req = pendingEventRefresh;
      pendingEventRefresh = null;
      if (!req || disposed || activeWorkspaceIdRef !== req.wsId) return;
      if (req.workspace) void refreshWorkspace(req.wsId);
      const current = activeSession();
      if (req.sessionId && current?.summary.sessionId === req.sessionId) {
        void loadSession(req.wsId, req.sessionId);
      } else if (req.conversationId && activeConversationId() === req.conversationId) {
        void loadConversationSnapshot(req.wsId, req.conversationId);
      }
    }, EVENT_REFRESH_COALESCE_MS);
  };

  const editorStore = createEditorStore();
  const inbox = props.inbox ?? createInboxStore(true);
  const agentActivity = props.agentActivity ?? createInboxStore(false);
  const workspaceName = (id: string) => workspaces().find((workspace) => workspace.workspaceId === id)?.name ?? "Unavailable workspace";
  const workspaceProfileName = (id: string) => {
    const profileId = workspaces().find((workspace) => workspace.workspaceId === id)?.profileId;
    return profileId ? profiles().find((p) => p.profileId === profileId)?.name ?? "" : "";
  };
  const inboxFocus = signal<{ item: InboxItemDto } | undefined>(undefined);

  // --- Derived state ---
  const activeProfile = computed(() => {
    const ws = activeWorkspace();
    if (!ws) return profiles()[0] ?? null;
    return profiles().find((p) => p.profileId === ws.summary.profileId) ?? profiles()[0] ?? null;
  });

  const activeRepos = computed<WorkspaceRepoDto[]>(() =>
    (activeWorkspace()?.repos ?? []).filter((r) => !r.removedAtMs),
  );

  const sidebarEntries = computed<SidebarEntry[]>(() => {
    const ws = activeWorkspace();
    if (!ws) return [];
    return ws.sessions.map((session) => ({
      id: `session:${session.sessionId}`,
      title: session.title,
      updatedAtMs: session.updatedAtMs || session.createdAtMs,
      session,
    })).sort((a, b) => b.updatedAtMs - a.updatedAtMs);
  });

  const selectedEntry = computed(() => {
    const list = sidebarEntries();
    if (sessionDraft()) return undefined;
    const id = selectedEntryId();
    return id ? list.find((entry) => entry.id === id) : list[0];
  });

  const sessionResults = computed(() => {
    const wsId = activeWorkspace()?.summary.workspaceId;
    const results = new Map<string, InboxItemDto[]>();
    for (const item of agentActivity.completions().values()) {
      if (!item.sessionId || item.workspaceId !== wsId) continue;
      const id = `session:${item.sessionId}`;
      const list = results.get(id) ?? [];
      list.push(item);
      results.set(id, list);
    }
    return results;
  });
  const unreadReadyEntryIds = computed(() => {
    const ready = new Set<string>();
    for (const [id, items] of sessionResults()) {
      if (items.some(item => !item.readAtMs)) ready.add(id);
    }
    return ready;
  });

  const sidebarStatusById = computed(() => {
    const unread = unreadReadyEntryIds();
    return new Map(sidebarEntries().map(({ id, session }) =>
      [id, sidebarSessionStatus(session, unread.has(id))] as const));
  });

  const heldUnread = signal<InboxItemDto | undefined>(undefined);
  effect(() => {
    const id = page() === "sessions" ? selectedEntry()?.id : undefined;
    const held = heldUnread();
    if (held && id !== `session:${held.sessionId}`) heldUnread.set(undefined);
  });
  function toggleRead(id: string) {
    const read = unreadReadyEntryIds().has(id);
    const results = sessionResults().get(id) ?? [];
    const targets = read ? results.filter(item => !item.readAtMs)
      : results.slice().sort((a, b) => b.createdAtMs - a.createdAtMs).slice(0, 1);
    heldUnread.set(!read && selectedEntry()?.id === id ? targets[0] : undefined);
    for (const item of targets) {
      void agentActivity.markRead(item, read).catch(error => {
        heldUnread.set(undefined);
        actionError.set(String(error));
      });
    }
  }

  const hasSelectedSession = computed(() => !!activeSession() && selectedEntry()?.id === `session:${activeSession()?.summary.sessionId}`);
  const isSessionSelected = computed(() => page() === "sessions" && hasSelectedSession());
  const artifactSession = computed(() => {
    const session = activeSession();
    return session && session.summary.sessionId === artifactOrigin()?.sessionId ? session : null;
  });
  const artifactSessionTitle = computed(() => {
    const sessionId = artifactOrigin()?.sessionId;
    return artifactSession()?.summary.title ?? activeWorkspace()?.sessions.find((session) => session.sessionId === sessionId)?.title;
  });
  const sessionDiffOpen = computed(() => isSessionSelected() && tool() === "diff");
  const sessionSurfaceOpen = sessionDiffOpen;
  const sessionInspectorWorkspaceId = computed(() => activeWorkspace()?.summary.workspaceId);
  const onboardingActive = computed(() => !connecting() && !connectionError() && !activeWorkspace() && page() === "sessions");
  const currentGlobalDestination = computed(() => globalDestinations.find(({ id }) => id === page()));
  const workspacePage = computed(() => !currentGlobalDestination() || page() === "sessions");
  // Keep the transcript and scroll position when visiting General or another workspace section.
  const keepSessionChat = computed(() =>
    conversationLoaded() && !sessionDraft() && !sessionSurfaceOpen()
      && !(page() === "artifacts" && showingOrigin()));
  const prSurface = computed(() => page() === "pull-requests" && !!activeWorkspace());
  const sidebarOpen = computed(() => sidebarOverride() ?? (sidebarDocked() && !onboardingActive()));
  const closeSidebarDrawer = () => { if (!sidebarDocked()) sidebarOverride.set(false); };
  const dirtySessions = signal<{ workspaceId: string; ids: ReadonlySet<string> } | null>(null);
  const hasUncommittedChanges = (session: SessionSummaryDto) => hasLiveCheckout(session)
    && dirtySessions()?.workspaceId === session.workspaceId
    && !!dirtySessions()?.ids.has(session.sessionId);
  const dirtyCheckRevision = signal(0);
  const bumpDirtyCheck = () => dirtyCheckRevision.update((n) => n + 1);
  const DIRTY_SESSION_DEBOUNCE_MS = 250;
  const DIRTY_SESSION_FALLBACK_POLL_MS = 20_000;
  const DIRTY_SESSION_EVENT_KINDS = new Set([
    "attempt_settled",
    "attempt_uncertain_resolved",
    "session_checkout_changed",
    "file_saved",
    "session_created",
    "session_archived",
    "session_deleted",
  ]);
  const dirtySessionWorkspace = computed(() => {
    const workspace = activeWorkspace();
    if (page() !== "sessions" || !sidebarOpen() || !workspace?.sessions.some(hasLiveCheckout)) {
      return undefined;
    }
    return workspace.summary.workspaceId;
  });
  let lastDirtyCheckWorkspaceId: string | undefined;
  let lastDirtyCheckLifecycle: string | undefined;
  effect(() => {
    const workspaceId = dirtySessionWorkspace();
    const appState = lifecycle();
    const revision = dirtyCheckRevision();
    const immediate = workspaceId !== lastDirtyCheckWorkspaceId || lastDirtyCheckLifecycle !== "active";
    lastDirtyCheckWorkspaceId = workspaceId;
    lastDirtyCheckLifecycle = appState;
    if (!workspaceId || appState !== "active") return;
    void revision;

    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const refresh = async () => {
      try {
        const ids = new Set(await WorkspaceHost.listDirtySessions(workspaceId));
        if (!cancelled) {
          dirtySessions.update((previous) => previous?.workspaceId === workspaceId
            && previous.ids.size === ids.size && [...ids].every((id) => previous.ids.has(id))
            ? previous : { workspaceId, ids });
        }
      } catch {
        // Keep the last successful status and retry on the next refresh.
      }
      if (!cancelled) timer = setTimeout(refresh, DIRTY_SESSION_FALLBACK_POLL_MS);
    };
    if (immediate) {
      void refresh();
    } else {
      timer = setTimeout(refresh, DIRTY_SESSION_DEBOUNCE_MS);
    }
    return () => {
      cancelled = true;
      if (timer !== undefined) clearTimeout(timer);
    };
  });
  const hasConnection = computed(() => !!connection());
  const discussionOpen = signal<boolean | undefined>();
  const discussionKey = "devcroft.ui.artifactDiscussionOpen";
  void Storage.getItem(discussionKey).then(value => {
    if (discussionOpen() === undefined && (value === "true" || value === "false")) discussionOpen.set(value === "true");
  }).catch(() => {});
  const inspectorOpen = computed(() => inspectorDocked()
    ? ((page() === "artifacts" ? discussionOpen() : dockedInspectorOverride()) ?? windowSize().width >= 1600)
    : inspectorDrawerOpen());
  const setInspectorOpen = (open: boolean) => {
    if (inspectorDocked() && page() === "artifacts") {
      discussionOpen.set(open);
      void Storage.setItem(discussionKey, String(open)).catch(() => {});
    } else if (inspectorDocked()) dockedInspectorOverride.set(open);
    else {
      if (open) closeSidebarDrawer();
      inspectorDrawerOpen.set(open);
    }
  };
  effect(() => {
    if (sidebarDocked() || sidebarOpen()) inspectorDrawerOpen.set(false);
  });
  const canvasWidth = signal(800);
  // Inbox counters can widen as live data arrives. Reserve equal
  // space on either side to keep navigation centered without obscuring actions.
  const utilityWidth = signal(150);
  const windowControlInset = () => Math.max(titleBar().left,
    platform.os === "macos" && windowState()?.mode !== "fullScreen" ? 84 : 0);
  const headerSpace = computed(() => {
    const windowControls = sidebarOpen() && sidebarDocked() ? 0 : windowControlInset();
    return canvasWidth() - windowControls - titleBar().right - 36;
  });
  // Use a stable budget for the full controls so hiding a button can't
  // immediately expand the toolbar again. Compact navigation is 156pt wide.
  const compactHeader = computed(() =>
    headerSpace() < 100 + scaleFont(220) + 2 * (sidebarOpen() ? 148 : 192));
  const stackedHeader = computed(() => compactHeader()
    && headerSpace() < 156 + 2 * Math.max(sidebarOpen() ? 64 : 116, utilityWidth()));
  const hostUpdateVisible = computed(() =>
    !connecting() && !!connection()?.hostUpdateAvailable && !hostUpdateDismissed() && !connectionError(),
  );
  const columnTitleBar = computed(() =>
    !connecting() && !connectionError() && !onboardingActive(),
  );
  const sessionColumns = computed(() => isSessionSelected() && columnTitleBar());
  const floatingChatToolbarHeight = computed(() =>
    sessionColumns() && !sessionSurfaceOpen() && conversationLoaded() && !sessionDraft()
      ? Math.max(52, titleBar().height)
      : 0,
  );
  const artifactIndexVisible = computed(() =>
    sessionColumns() || page() === "artifacts" || headerDialog() === "switcher",
  );

  effect(() => {
    const workspaceId = artifactWorkspaceId();
    if (!workspaceId || !artifactIndexVisible()) return;
    artifactVersion();
    let current = true;
    artifactListError.set("");
    void ContentHost.listArtifacts({ workspaceId }).then(
      (entries) => { if (current) artifactList.set({ workspaceId, entries }); },
      (error) => { if (current) artifactListError.set(String(error)); },
    );
    return () => { current = false; };
  });
  const focusRingInChatColumn = computed(() => sessionColumns() && !sessionSurfaceOpen());
  const selectedWorkspaceRepo = computed(() => {
    const id = selectedRepoId();
    if (!id) return null;
    const source = activeRepos().find((r) => r.workspaceRepoId === editorSourceId());
    const checkout = editorCheckout();
    return source && checkout ? { ...source, workspaceRepoId: id, repoName: checkout.repoName } : source ?? null;
  });

  effect(() => {
    const ws = activeWorkspace();
    if (!ws || !lastRepoLoaded()) return;
    const wsId = ws.summary.workspaceId;
    if (repoRestoredForWs === wsId) {
      const id = selectedRepoId();
      if (id && !selectedWorkspaceRepo()) selectWorkspaceRepo(activeRepos()[0]?.workspaceRepoId ?? "");
      return;
    }
    repoRestoredForWs = wsId;
    const saved = lastRepoByWorkspace()[wsId];
    const repos = ws.repos.filter((r) => !r.removedAtMs);
    selectedRepoId.set(saved === "__root__" ? "" : repos.find((r) => r.workspaceRepoId === saved)?.workspaceRepoId
      ?? repos[0]?.workspaceRepoId ?? "");
  });

  const activeConversationId = computed(() => activeSnapshot()?.summary.conversationId ?? "");
  const chatStartRequest = signal<string | null>(null);
  const collapsedChatTitle = signal<string | null>(null);
  const showChatTitle = computed(() =>
    isSessionSelected() && !sessionSurfaceOpen() && conversationLoaded()
    && collapsedChatTitle() === activeConversationId(),
  );

  const currentSelectionForConversation = (snap: ConversationSnapshotDto): ThreadModelSelection => {
    const convId = snap.summary.conversationId;
    const profileInstances = activeProfile()?.providerInstances ?? [];
    const saved = modelSelections()[convId];
    if (saved) {
      return reconcileSelectionForInstances(profileInstances, saved);
    }
    const lastReq = snap.workRequests[snap.workRequests.length - 1];
    return defaultSelectionForInstances(profileInstances, {
      providerInstanceId: snap.summary.providerInstanceId || lastReq?.providerInstanceId,
      model: lastReq?.model,
      effort: (lastReq?.effort) as ThreadModelSelection["effort"] | undefined,
    });
  };

  // --- Host data loaders ---
  const loadConversationSnapshot = async (wsId: string, conversationId: string, loaded?: ConversationSnapshotDto) => {
    if (!wsId || !conversationId) return;
    const myWsGen = workspaceGen;
    const myConvGen = ++convGen;
    try {
      const latest = loaded ?? await getConversationSnapshot({
        workspaceId: wsId,
        profileId: "",
        conversationId,
        limit: timelinePageSize,
        beforeItemSeq: 0,
      });
      if (disposed || myWsGen !== workspaceGen || activeWorkspaceIdRef !== wsId || myConvGen !== convGen) {
        return;
      }
      const previous = activeSnapshot();
      const firstLatest = latest.items[0]?.itemSeq;
      const firstPrevious = previous?.items[0]?.itemSeq;
      const lastPrevious = previous?.items.at(-1)?.itemSeq;
      const snap = previous?.summary.conversationId === conversationId && firstLatest !== undefined
        && firstPrevious !== undefined && lastPrevious !== undefined
        && firstPrevious < firstLatest && firstLatest <= lastPrevious + 1
        ? mergeTimeline(previous, latest) : latest;
      activeSnapshot.set(snap);
      const hasActive = snap.attempts.some((a) =>
        ["dispatching", "running", "waiting_for_input", "cancelling"].includes(a.status),
      );
      if (!hasActive || stream.stepsFor(snap.summary.conversationId).length === 0) {
        stream.hydrateFromSnapshot(snap.summary.conversationId, snap.liveTraceJson, hasActive);
      }
      if (snap.summary.kind === "session_main") {
        sessionMainSummary.set(snap.summary);
      }
    } catch (err) {
      if (!disposed && myWsGen === workspaceGen && activeWorkspaceIdRef === wsId && myConvGen === convGen) {
        actionError.set(err instanceof Error ? err.message : String(err));
      }
    }
  };

  const loadEarlierTimeline = async (wsId: string, conversationId: string) => {
    const current = activeSnapshot();
    if (activeWorkspaceIdRef !== wsId || current?.summary.conversationId !== conversationId) return;
    const before = current.items[0]?.itemSeq;
    if (!before || before <= 1) return;
    const generation = workspaceGen;
    const earlier = await getConversationSnapshot({
      workspaceId: wsId,
      profileId: "",
      conversationId,
      limit: timelinePageSize,
      beforeItemSeq: before,
    });
    const latest = activeSnapshot();
    if (disposed || generation !== workspaceGen || latest?.summary.conversationId !== conversationId
      || latest.items[0]?.itemSeq !== before) return;
    activeSnapshot.set(mergeTimeline(earlier, latest));
  };

  const sessionContainsConversation = (t: SessionDto, convId: string): boolean => {
    if (!convId) return false;
    return (
      t.mainConversationId === convId
      || t.childConversations.some((c) => c.conversationId === convId)
      || t.reviewConversations.some((r) => r.conversationId === convId)
    );
  };

  const loadSession = async (wsId: string, sessionId: string, preferredThreadId?: string) => {
    if (!wsId || !sessionId) return;
    const isSelectedSession = () => {
      const entry = selectedEntry();
      return entry?.id === `session:${sessionId}`
        || (page() === "artifacts" && artifactOrigin()?.sessionId === sessionId);
    };
    if (!isSelectedSession()) return;
    const myWsGen = workspaceGen;
    const mySessionGen = ++sessionGen;
    try {
      const [t, mainList] = await Promise.all([
        WorkspaceHost.getSession({ workspaceId: wsId, sessionId }),
        ThreadHost.listConversations({
          workspaceId: wsId,
          profileId: "",
          sessionId,
          kind: "session_main",
        }).catch(() => [] as ConversationSummaryDto[]),
      ]);
      if (disposed || myWsGen !== workspaceGen || activeWorkspaceIdRef !== wsId || mySessionGen !== sessionGen) {
        return;
      }
      if (!isSelectedSession()) return;
      const mainFromList = mainList.find((c) => c.conversationId === t.mainConversationId) ?? mainList[0] ?? null;
      const desiredConvId =
        (preferredThreadId && sessionContainsConversation(t, preferredThreadId) && preferredThreadId)
        || (sessionContainsConversation(t, activeSessionThreadId()) && activeSessionThreadId())
        || t.mainConversationId;
      batch(() => {
        activeSession.set(t);
        if (mainFromList) {
          sessionMainSummary.set(mainFromList);
        } else if (sessionMainSummary()?.sessionId !== t.summary.sessionId) {
          sessionMainSummary.set(null);
        }
        activeSessionThreadId.set(desiredConvId);
      });
      if (desiredConvId) {
        await loadConversationSnapshot(wsId, desiredConvId);
      }
    } catch (err) {
      if (!disposed && myWsGen === workspaceGen && activeWorkspaceIdRef === wsId && mySessionGen === sessionGen) {
        actionError.set(err instanceof Error ? err.message : String(err));
      }
    }
  };

  const refreshWorkspace = async (workspaceId: string) => {
    if (!workspaceId || activeWorkspaceIdRef !== workspaceId) return;
    const myWsGen = workspaceGen;
    const myRefreshGen = ++workspaceRefreshGen;
    try {
      const ws = await WorkspaceHost.get(workspaceId);
      if (disposed || myRefreshGen !== workspaceRefreshGen || myWsGen !== workspaceGen || activeWorkspaceIdRef !== workspaceId) {
        return;
      }
      activeWorkspace.set(ws);
      workspaces.update((list) =>
        list.some((item) => item.workspaceId === ws.summary.workspaceId)
          ? list.map((item) => (item.workspaceId === ws.summary.workspaceId ? ws.summary : item))
          : [ws.summary, ...list],
      );
    } catch (err) {
      if (!disposed && myRefreshGen === workspaceRefreshGen && myWsGen === workspaceGen && activeWorkspaceIdRef === workspaceId) {
        actionError.set(err instanceof Error ? err.message : String(err));
      }
    }
  };

  const removeDeletedEntry = (workspaceId: string, id: string) => {
    const ws = activeWorkspace();
    if (!ws || ws.summary.workspaceId !== workspaceId) return;
    if (editorSessionId() === id) selectWorkspaceRepo(selectedRepoId() ?? activeRepos()[0]?.workspaceRepoId ?? "");
    const removedSelection = selectedEntry()?.id === `session:${id}`;
    batch(() => {
      if (removedSelection) {
        sessionGen += 1;
        convGen += 1;
        selectedEntryId.set("");
        activeSession.set(null);
        activeSessionThreadId.set("");
        sessionMainSummary.set(null);
        activeSnapshot.set(null);
        tool.set(undefined);
        toolInitialRepoId.set(undefined);
        diffInitialMode.set(undefined);
        diffInitialAttemptId.set(undefined);
        actionError.set("");
      }
      activeWorkspace.set({ ...ws, sessions: ws.sessions.filter((session) => session.sessionId !== id) });
      artifactVersion.update((n) => n + 1);
    });
    void refreshWorkspace(workspaceId);
  };

  // The checkout picker can target a session other than the one selected in Chat.
  let checkoutRefresh = 0;
  const refreshOtherCheckout = (wsId: string, eventSessionId?: string) => {
    const chosen = chosenSession();
    const id = chosen?.summary.sessionId;
    if (!id || id === activeSession()?.summary.sessionId || (eventSessionId && eventSessionId !== id)) return;
    const revision = ++checkoutRefresh;
    void editorStore.refreshOpenBuffersForSession(wsId, id);
    void WorkspaceHost.getSession({ workspaceId: wsId, sessionId: id }).then((session) => {
      if (disposed || revision !== checkoutRefresh || chosenSession() !== chosen) return;
      chosenSession.set(session);
      diffRefreshToken.update((n) => n + 1);
    }).catch(() => {});
  };

  const resnapshotWorkspace = (wsId: string) => {
    clearPendingEventRefresh();
    refreshOtherCheckout(wsId);
    taskRevision.update((version) => version + 1);
    void refreshWorkspace(wsId);
    artifactVersion.update((n) => n + 1);
    bumpDirtyCheck();
    const t = activeSession();
    if (t) {
      void loadSession(wsId, t.summary.sessionId);
      void editorStore.refreshOpenBuffersForSession(wsId, t.summary.sessionId);
      diffRefreshToken.update((n) => n + 1);
    } else if (activeConversationId()) {
      void loadConversationSnapshot(wsId, activeConversationId());
    }
    void editorStore.refreshOpenBuffersForWorkspace(wsId);
  };

  const scheduleSubscriptionReconnect = (wsId: string, myWsGen: number) => {
    if (disposed || myWsGen !== workspaceGen || activeWorkspaceIdRef !== wsId) return;
    clearReconnectTimer();
    const delayMs = Math.min(4000, 500 * Math.pow(2, Math.min(reconnectAttempt, 3)));
    reconnectAttempt += 1;
    reconnectTimer = setTimeout(() => {
      reconnectTimer = undefined;
      if (disposed || myWsGen !== workspaceGen || activeWorkspaceIdRef !== wsId) return;
      resnapshotWorkspace(wsId);
      void subscribeWorkspaceEvents(wsId, lastEventSeq);
    }, delayMs);
  };

  const TASK_ONLY_EVENT_KINDS = new Set([
    "task_created",
    "task_updated",
    "task_archived",
    "task_deleted",
    "task_comment_added",
    "task_comment_updated",
    "task_comment_deleted",
  ]);

  const handleWorkspaceEvent = (wsId: string, env: EventEnvelopeDto) => {
    if (disposed || activeWorkspaceIdRef !== wsId) return;
    if (env.seq && !env.resnapshotRequired) {
      if (env.seq <= lastEventSeq) return;
      lastEventSeq = env.seq;
    }
    if (env.resnapshotRequired) {
      lastEventSeq = 0;
      reconnectAttempt = 0;
      clearPendingEventRefresh();
      stream.resetAll();
      resnapshotWorkspace(wsId);
      void subscribeWorkspaceEvents(wsId, 0);
      return;
    }

    if (env.kind === "command_completed") {
      return;
    }

    if (env.kind === "attempt_context_updated") {
      activeSnapshot.update((snapshot) => applyContextUpdate(snapshot, env.payloadJson));
      return;
    }

    const payload = parseEventPayload(env.payloadJson);
    const eventSessionId = payloadString(payload, "session_id");
    const eventConvId = payloadString(payload, "conversation_id");

    if (DIRTY_SESSION_EVENT_KINDS.has(env.kind)) {
      bumpDirtyCheck();
    }

    if (env.kind === "session_deleted" && eventSessionId) {
      if (page() === "tasks") taskRevision.update((version) => version + 1);
      removeDeletedEntry(wsId, eventSessionId);
      return;
    }

    if (routeStreamEvent(stream, env.kind, payload)) return;

    if (TURN_END_EVENTS.has(env.kind) && eventConvId) stream.clearConversation(eventConvId);

    if (env.kind.startsWith("task_") || (page() === "tasks" && /^(session_|attempt_|pull_request_|artifact_)/.test(env.kind))) {
      taskRevision.update((version) => version + 1);
    }
    if (env.kind === "artifact_published" || env.kind === "artifact_archived" || env.kind === "artifact_topics_changed" || env.kind === "session_archived"
      || env.kind.startsWith("task_artifact_") || env.kind.startsWith("session_task_")) {
      artifactVersion.update((n) => n + 1);
    }

    // Refresh workspace, active session, active conversation, diffs, and lock-aware editor buffers.
    const needsWorkspaceRefresh = env.kind !== "timeline_item_added";
    const currentSession = activeSession();
    const activeConvId = activeConversationId();
    const eventTaskId = payloadString(payload, "task_id");
    const eventPullRequestId = payloadString(payload, "pull_request_id");
    const eventRuntimeRequestId = payloadString(payload, "runtime_request_id");
    const matchesPendingChildRequest = Boolean(eventRuntimeRequestId)
      && Boolean(activeSnapshot()?.pendingChildRequestIds.includes(eventRuntimeRequestId));

    let affectsActiveSession = Boolean(currentSession)
      && (!eventSessionId || eventSessionId === currentSession!.summary.sessionId)
      && (!eventConvId
        || sessionContainsConversation(currentSession!, eventConvId)
        || matchesPendingChildRequest
        || (env.kind === "conversation_created" && eventSessionId === currentSession!.summary.sessionId));
    if (affectsActiveSession && TASK_ONLY_EVENT_KINDS.has(env.kind) && !eventSessionId) {
      affectsActiveSession = Boolean(eventTaskId)
        && currentSession!.linkedTasks.some((t) => t.taskId === eventTaskId);
    }
    if (affectsActiveSession && env.kind.startsWith("pull_request_")) {
      affectsActiveSession = eventSessionId === currentSession!.summary.sessionId
        || (Boolean(eventPullRequestId)
          && currentSession!.pullRequests.some((pr) => pr.pullRequestId === eventPullRequestId));
    }

    const affectsActiveConversation = !currentSession
      && Boolean(activeConvId)
      && (!eventConvId || eventConvId === activeConvId)
      && !eventSessionId
      && !TASK_ONLY_EVENT_KINDS.has(env.kind)
      && !env.kind.startsWith("pull_request_");

    scheduleEventRefresh(wsId, {
      workspace: needsWorkspaceRefresh,
      sessionId: currentSession && affectsActiveSession ? currentSession.summary.sessionId : "",
      conversationId: affectsActiveConversation ? activeConvId : "",
    });

    if (
      env.kind === "session_repo_locks_changed"
      || env.kind === "session_checkout_changed"
      || env.kind === "attempt_background_running"
      || env.kind === "attempt_settled"
      || env.kind === "attempt_uncertain_resolved"
      || env.kind === "file_saved"
    ) {
      refreshOtherCheckout(wsId, eventSessionId);
      if (currentSession && affectsActiveSession) {
        void editorStore.refreshOpenBuffersForSession(wsId, currentSession.summary.sessionId);
        diffRefreshToken.update((n) => n + 1);
      }
    }

    if (env.kind === "file_saved") {
      void editorStore.refreshOpenBuffersForWorkspace(wsId);
    }
  };

  const subscribeWorkspaceEvents = async (wsId: string, afterSeq = lastEventSeq) => {
    clearReconnectTimer();
    clearPendingEventRefresh();
    closeSubscription(workspaceSub);
    workspaceSub = null;
    const mySubGen = ++subGen;
    const myWsGen = workspaceGen;
    if (!wsId) return;
    try {
      const sub = await ThreadHost.subscribeEvents({
        workspaceId: wsId,
        profileId: "",
        scope: "",
        afterSeq,
      }, (env) => {
          if (disposed || mySubGen !== subGen || myWsGen !== workspaceGen || activeWorkspaceIdRef !== wsId) {
            return;
          }
          handleWorkspaceEvent(wsId, env);
        }, (_err) => {
          if (disposed || mySubGen !== subGen || myWsGen !== workspaceGen || activeWorkspaceIdRef !== wsId) {
            return;
          }
          closeSubscription(workspaceSub);
          workspaceSub = null;
          scheduleSubscriptionReconnect(wsId, myWsGen);
        }
      );
      if (disposed || mySubGen !== subGen || myWsGen !== workspaceGen || activeWorkspaceIdRef !== wsId) {
        closeSubscription(sub);
        return;
      }
      reconnectAttempt = 0;
      workspaceSub = sub;
    } catch {
      if (!disposed && mySubGen === subGen && myWsGen === workspaceGen && activeWorkspaceIdRef === wsId) {
        scheduleSubscriptionReconnect(wsId, myWsGen);
      }
    }
  };

  const activateWorkspaceState = (ws: WorkspaceDto) => {
    clearReconnectTimer();
    clearPendingEventRefresh();
    closeSubscription(workspaceSub);
    workspaceSub = null;
    workspaceGen += 1;
    sessionGen += 1;
    convGen += 1;
    subGen += 1;
    lastEventSeq = 0;
    reconnectAttempt = 0;
    activeWorkspaceIdRef = ws.summary.workspaceId;
    void Storage.setItem(lastWorkspaceStorageKey, ws.summary.workspaceId).catch(() => {});
    batch(() => {
      stream.resetAll();
      workspaces.update((list) => [ws.summary, ...list.filter((w) => w.workspaceId !== ws.summary.workspaceId)]);
      activeWorkspace.set(ws);
      sessionDraft.set(null);
      activeSession.set(null);
      activeSessionThreadId.set("");
      sessionMainSummary.set(null);
      activeSnapshot.set(null);
      selectedEntryId.set("");
      selectedTaskId.set("");
      repoRestoredForWs = "";
      chosenSession.set(undefined);
      selectedRepoId.set(null);
      selectedArtifact.set(null);
      artifactOrigin.set(null);
      artifactOriginError.set(false);
      loadedArtifactMetadata.set(null);
      artifactChatDraft.set(null);
      tool.set(undefined);
      toolInitialRepoId.set(undefined);
      diffInitialMode.set(undefined);
      diffInitialAttemptId.set(undefined);
      actionError.set("");
      page.set("sessions");
    });
    void subscribeWorkspaceEvents(ws.summary.workspaceId, 0);
  };

  let activeJumpOpenWorkspace = false;
  const openWorkspace = async (workspaceId: string, loaded?: WorkspaceDto) => {
    if (!activeJumpOpenWorkspace) jumpRestoreGen += 1;
    clearReconnectTimer();
    clearPendingEventRefresh();
    closeSubscription(workspaceSub);
    workspaceSub = null;
    const myWsGen = ++workspaceGen;
    sessionGen += 1;
    convGen += 1;
    subGen += 1;
    lastEventSeq = 0;
    reconnectAttempt = 0;
    activeWorkspaceIdRef = workspaceId;
    void Storage.setItem(lastWorkspaceStorageKey, workspaceId).catch(() => {});
    batch(() => {
      stream.resetAll();
      sessionDraft.set(null);
      tool.set(undefined);
      toolInitialRepoId.set(undefined);
      diffInitialMode.set(undefined);
      diffInitialAttemptId.set(undefined);
      activeSession.set(null);
      activeSessionThreadId.set("");
      sessionMainSummary.set(null);
      activeSnapshot.set(null);
      selectedEntryId.set("");
      selectedTaskId.set("");
      repoRestoredForWs = "";
      chosenSession.set(undefined);
      selectedRepoId.set(null);
      selectedArtifact.set(null);
      artifactOrigin.set(null);
      artifactOriginError.set(false);
      loadedArtifactMetadata.set(null);
      artifactChatDraft.set(null);
      actionError.set("");
    });
    try {
      const ws = loaded ?? await WorkspaceHost.get(workspaceId);
      if (disposed || myWsGen !== workspaceGen || activeWorkspaceIdRef !== workspaceId) return;
      activeWorkspace.set(ws);
      void subscribeWorkspaceEvents(workspaceId, 0);
    } catch (err) {
      if (!disposed && myWsGen === workspaceGen && activeWorkspaceIdRef === workspaceId) {
        actionError.set(err instanceof Error ? err.message : String(err));
      }
    }
  };

  const reloadProfilesAndWorkspaces = async (reconnect = false) => {
    const [profs, wsList, savedWsId] = await Promise.all([
      HostBridge.listProfiles(),
      WorkspaceHost.list(""),
      Storage.getItem(lastWorkspaceStorageKey).catch(() => null),
    ]);
    if (disposed) return;
    const providerId = activeSnapshot()?.summary.providerInstanceId;
    const activeConfig = () => activeProfile()?.providerInstances.find((inst) => inst.providerInstanceId === providerId)?.configJson;
    const previousConfig = activeConfig();
    batch(() => {
      profiles.set(profs);
      workspaces.set(wsList);
    });
    props.onWorkspacesLoaded?.(wsList);
    prefetchModelsForProfiles(profs, reconnect);
    const currentId = activeWorkspace()?.summary.workspaceId;
    const preferredId = savedWsId && wsList.some((w) => w.workspaceId === savedWsId)
      ? savedWsId
      : wsList[0]?.workspaceId;
    if (currentId && wsList.some((w) => w.workspaceId === currentId)) {
      if (providerId && previousConfig !== activeConfig()) {
        await loadConversationSnapshot(currentId, activeConversationId());
      }
      await refreshWorkspace(currentId);
    } else if (preferredId) {
      await openWorkspace(preferredId);
    } else {
      activeWorkspace.set(null);
      activeSession.set(null);
      activeSnapshot.set(null);
    }
  };

  const handleProfileEvent = (env: EventEnvelopeDto) => {
    if (disposed) return;
    if (env.resnapshotRequired) {
      scheduleProfileReconnect();
      return;
    }
    if (env.kind !== "profile_models_updated") return;
    const id = payloadString(parseEventPayload(env.payloadJson), "provider_instance_id");
    for (const profile of profiles()) {
      const inst = profile.providerInstances.find((candidate) => candidate.providerInstanceId === id);
      if (inst) void reloadModelCatalog(inst);
    }
  };

  let profileRetry: ReturnType<typeof setTimeout> | undefined;
  const scheduleProfileReconnect = () => {
    if (disposed || profileRetry !== undefined) return;
    profileRetry = setTimeout(() => {
      profileRetry = undefined;
      void subscribeProfileEvents().then(() => {
        if (!disposed && profileSub) prefetchModelsForProfiles(profiles(), true);
      });
    }, 2000);
  };
  let profileGeneration = 0;
  const subscribeProfileEvents = async () => {
    const generation = ++profileGeneration;
    clearTimeout(profileRetry);
    profileRetry = undefined;
    closeSubscription(profileSub);
    profileSub = null;
    try {
      const sub = await ThreadHost.subscribeEvents({
        workspaceId: "",
        profileId: "",
        scope: "host:profiles",
        afterSeq: 0,
      }, handleProfileEvent, () => {
        if (generation === profileGeneration) scheduleProfileReconnect();
      });
      if (disposed || generation !== profileGeneration) closeSubscription(sub);
      else profileSub = sub;
    } catch {
      if (generation === profileGeneration) scheduleProfileReconnect();
    }
  };

  const showStartupStatus = signal(false);
  let startupStatusTimer: ReturnType<typeof setTimeout> | undefined;
  const loadHostState = async () => {
    const conn = await HostBridge.connect();
    if (disposed) return;
    connection.set(conn);
    hostUpdateDismissed.set(false);
    props.onDevModeChange?.(Boolean(conn.devMode));
    void inbox.refresh();
    void agentActivity.refresh();
    void HostBridge.getDataDirectory()
      .then((dd) => {
        if (!disposed) dataDir.set(dd);
      })
      .catch(() => {});
    void subscribeProfileEvents();
    await reloadProfilesAndWorkspaces(true);
    if (!disposed) hostReady.set(true);
  };

  const connectToHost = async () => {
    batch(() => {
      connecting.set(true);
      connectionError.set("");
      showStartupStatus.set(false);
    });
    startupStatusTimer = setTimeout(() => showStartupStatus.set(true), 400);
    try {
      for (let attempt = 0; attempt < 2; attempt++) {
        try {
          await loadHostState();
          return;
        } catch (err) {
          if (disposed) return;
          // A live socket can still miss the handshake or initial read deadline.
          if (attempt === 0 && /timed out|timeout|deadline exceeded/i.test(String(err))) continue;
          connectionError.set(String(err));
          return;
        }
      }
    } finally {
      clearTimeout(startupStatusTimer);
      if (!disposed) connecting.set(false);
    }
  };

  const restartHost = async () => {
    if (hostRestartPending()) return;
    hostRestartPending.set(true);
    try {
      await HostBridge.stopHost();
      await connectToHost();
    } catch (err) {
      if (!disposed) connectionError.set(String(err));
    } finally {
      if (!disposed) hostRestartPending.set(false);
    }
  };

  void connectToHost();
  let stopHostEvents: (() => void) | undefined;
  let stopHostStreamError: (() => void) | undefined;
  try {
    stopHostEvents = host.on("devcroft:event", (payload: unknown) => {
      if ((payload as EventEnvelopeDto)?.scope === "host:profiles") {
        handleProfileEvent(payload as EventEnvelopeDto);
        return;
      }
      const wsId = activeWorkspaceIdRef || activeWorkspace()?.summary.workspaceId;
      if (wsId && payload && typeof payload === "object") {
        handleWorkspaceEvent(wsId, payload as EventEnvelopeDto);
      }
    });
    stopHostStreamError = host.on("devcroft:stream_error", () => {
      const wsId = activeWorkspaceIdRef || activeWorkspace()?.summary.workspaceId;
      if (wsId) {
        closeSubscription(workspaceSub);
        workspaceSub = null;
        scheduleSubscriptionReconnect(wsId, workspaceGen);
      }
    });
  } catch {
    // No embedding host channel on this runtime.
  }
  cleanup(() => {
    disposed = true;
    clearTimeout(startupStatusTimer);
    clearReconnectTimer();
    clearPendingEventRefresh();
    stopHostEvents?.();
    stopHostStreamError?.();
    clearTimeout(profileRetry);
    closeSubscription(profileSub);
    closeSubscription(workspaceSub);
  });

  // Load selected entry automatically when selection or workspace changes.
  effect(() => {
    const wsId = activeWorkspace()?.summary.workspaceId;
    const entry = selectedEntry();
    if (!wsId || wsId !== activeWorkspaceIdRef || !entry || page() !== "sessions") return;
    if (activeSession()?.summary.sessionId !== entry.session.sessionId) {
      void loadSession(wsId, entry.session.sessionId);
    }
  });

  // --- User actions ---
  const chooseEntry = (entry: Pick<SidebarEntry, "id">) => {
    inboxNavigationGen += 1;
    sessionGen += 1;
    convGen += 1;
    batch(() => {
      inboxFocus.set(undefined);
      if (sessionDraft()) actionError.set("");
      sessionDraft.set(null);
      selectedEntryId.set(entry.id);
      sidebarCursorId.set(entry.id);
      activeSnapshot.set(null);
      activeSession.set(null);
      activeSessionThreadId.set("");
      sessionMainSummary.set(null);
      tool.set(undefined);
      toolInitialRepoId.set(undefined);
      diffInitialMode.set(undefined);
      diffInitialAttemptId.set(undefined);
      page.set("sessions");
      if (!sidebarDocked()) sidebarOverride.set(undefined);
    });
  };

  const selectSessionConversation = (conversationId: string, keepTool = false) => {
    const ws = activeWorkspace();
    const t = activeSession();
    if (!ws || !t || !conversationId) return;
    inboxNavigationGen += 1;
    batch(() => {
      inboxFocus.set(undefined);
      activeSessionThreadId.set(conversationId);
      if (!keepTool) {
        tool.set(undefined);
        toolInitialRepoId.set(undefined);
        diffInitialMode.set(undefined);
        diffInitialAttemptId.set(undefined);
      }
      actionError.set("");
    });
    void loadConversationSnapshot(ws.summary.workspaceId, conversationId);
  };

  const openPullRequest = async (workspaceId: string, pullRequestId: string) => {
    if (!workspaceId || !pullRequestId) return;
    if (activeWorkspaceIdRef !== workspaceId) {
      const targetWs = await WorkspaceHost.get(workspaceId).catch(() => null);
      if (!targetWs || disposed) return;
      await openWorkspace(workspaceId, targetWs);
    }
    if (disposed) return;
    batch(() => {
      prTarget.set({ pullRequestId, nonce: ++prTargetNonce });
      headerDialog.set(undefined);
      page.set("pull-requests");
      if (!sidebarDocked()) sidebarOverride.set(false);
    });
  };

  const openAgentConversation = async (item: InboxItemDto | AgentSessionDto) => {
    if ("sourceKind" in item && item.sourceKind === "pull_request_update" && item.workspaceId) {
      const pullRequestId = item.sourceId.split(":")[0] ?? "";
      if (pullRequestId) {
        await openPullRequest(item.workspaceId, pullRequestId);
        return;
      }
    }
    const { workspaceId, sessionId, conversationId } = item;
    const startedIn = workspaceGen;
    const navigation = ++inboxNavigationGen;
    const unavailable = "This agent conversation is no longer available.";
    if (!conversationId) throw new Error(unavailable);

    if (!workspaceId) {
      const snapshot = await getConversationSnapshot({
        workspaceId: "",
        profileId: "",
        conversationId,
        limit: timelinePageSize,
        beforeItemSeq: 0,
      })
        .catch(() => { throw new Error(unavailable); });
      if (disposed || inboxNavigationGen !== navigation) return;
      batch(() => {
        generalChatTarget.set({
          profileId: snapshot.summary.profileId,
          conversationId,
          nonce: ++generalChatTargetNonce,
        });
        headerDialog.set(undefined);
        page.set("general-chats");
      });
      return;
    }

    const [workspace, session, snapshot, main] = await Promise.all([
      WorkspaceHost.get(workspaceId),
      sessionId ? WorkspaceHost.getSession({ workspaceId, sessionId }) : Promise.resolve(null),
      getConversationSnapshot({
        workspaceId,
        profileId: "",
        conversationId,
        limit: timelinePageSize,
        beforeItemSeq: 0,
      }),
      sessionId ? ThreadHost.listConversations({
        workspaceId,
        profileId: "",
        sessionId,
        kind: "session_main",
      }).catch(() => []) : Promise.resolve([]),
    ]).catch(() => { throw new Error(unavailable); });
    if (disposed || workspaceGen !== startedIn || inboxNavigationGen !== navigation) return;
    if (snapshot.summary.kind === "pr_review" && snapshot.summary.pullRequestId) {
      await openPullRequest(workspaceId, snapshot.summary.pullRequestId);
      return;
    }
    if (!session || !sessionContainsConversation(session, conversationId)
      || !workspace.sessions.some((entry) => entry.sessionId === sessionId)) {
      throw new Error(unavailable);
    }

    batch(() => {
      if (activeWorkspaceIdRef !== workspaceId) void openWorkspace(workspaceId, workspace);
      else activeWorkspace.set(workspace);
      chooseEntry({ id: `session:${sessionId}` });
      activeSession.set(session);
      if (session) {
        activeSessionThreadId.set(conversationId);
        sessionMainSummary.set(main.find((conversation) => conversation.conversationId === session.mainConversationId) ?? null);
      }
      headerDialog.set(undefined);
      inboxFocus.set("inboxItemId" in item ? { item } : undefined);
      paneBeforeHeaderDialog = "center";
      void loadConversationSnapshot(workspaceId, conversationId, snapshot);
    });
  };

  const openWorkspaceInbox = () => headerDialog.set("inbox");

  const openNotificationTarget = async (inboxItemId: string) => {
    const findCached = (): { item: InboxItemDto; global: boolean } | undefined => {
      const fromAgents = agentActivity.items().find((entry) => entry.inboxItemId === inboxItemId)
        ?? agentActivity.agents().attention.find((entry) => entry.inboxItemId === inboxItemId);
      if (fromAgents) return { item: fromAgents, global: false };
      const fromGlobal = inbox.items().find((entry) => entry.inboxItemId === inboxItemId);
      if (fromGlobal) return { item: fromGlobal, global: true };
      return undefined;
    };

    let matched = findCached();
    if (!matched) {
      const [agentPage, globalPage] = await Promise.all([
        InboxHost.list({ globalNotifications: false }).catch(() => null),
        InboxHost.list({ globalNotifications: true }).catch(() => null),
      ]);
      const fromAgents = agentPage?.items.find((entry) => entry.inboxItemId === inboxItemId);
      const fromGlobal = globalPage?.items.find((entry) => entry.inboxItemId === inboxItemId);
      if (fromAgents) matched = { item: fromAgents, global: false };
      else if (fromGlobal) matched = { item: fromGlobal, global: true };
    }
    if (!matched || disposed) return;

    const { item, global } = matched;
    const store = global ? inbox : agentActivity;
    if (!item.readAtMs && !["attempt_completion", "pull_request_update"].includes(item.sourceKind)) {
      void store.markRead(item, true).catch(() => {});
    }

    if (item.sourceKind === "pull_request_update" && item.workspaceId) {
      const pullRequestId = item.sourceId.split(":")[0] ?? "";
      if (pullRequestId) {
        await openPullRequest(item.workspaceId, pullRequestId);
        return;
      }
    }

    if (item.conversationId) {
      await openAgentConversation(item).catch((err) => {
        if (!disposed) actionError.set(String(err));
      });
      return;
    }

    if (item.workspaceId) {
      const targetWs = await WorkspaceHost.get(item.workspaceId).catch(() => null);
      if (!targetWs || disposed) return;
      if (activeWorkspaceIdRef !== item.workspaceId) {
        await openWorkspace(item.workspaceId, targetWs);
      } else {
        activeWorkspace.set(targetWs);
      }
      if (item.sessionId && targetWs.sessions.some((entry) => entry.sessionId === item.sessionId)) {
        chooseEntry({ id: `session:${item.sessionId}` });
        await loadSession(item.workspaceId, item.sessionId);
      } else {
        openWorkspaceInbox();
      }
    } else {
      openWorkspaceInbox();
    }
  };

  effect(() => {
    const ready = hostReady();
    const itemId = props.pendingNotificationItemId?.();
    if (!ready || !itemId) return;
    untracked(() => {
      props.clearPendingNotificationItemId?.();
      void openNotificationTarget(itemId);
    });
  });

  const openCheckpointDiff = (attemptId: string, repoName?: string) => {
    const t = activeSession();
    const matchedRepo = repoName
      ? t?.repos.find((repo) => repo.repoName === repoName || repo.workspaceRepoId === repoName)
      : undefined;
    batch(() => {
      diffInitialMode.set("attempt_checkpoint");
      diffInitialAttemptId.set(attemptId);
      toolInitialRepoId.set(matchedRepo?.workspaceRepoId);
      tool.set("diff");
      closeSidebarDrawer();
    });
  };

  const isConversationStillSelected = (wsId: string, convId: string): boolean => {
    if (disposed || activeWorkspaceIdRef !== wsId || !convId) return false;
    const t = activeSession();
    if (t) {
      return (activeSessionThreadId() || t.mainConversationId) === convId;
    }
    return false;
  };

  const addressReview = async (req: AddressReviewRequest) => {
    const ws = activeWorkspace();
    const t = activeSession();
    if (!ws || !t || !t.mainConversationId) return;
    const wsId = ws.summary.workspaceId;
    const sessionId = t.summary.sessionId;
    const mainId = t.mainConversationId;
    const sourceId = activeConversationId();

    let findings = req.fullFindings;
    if (findings === undefined) {
      if (req.reviewConversationId) {
        try {
          const reviewSnap = await getConversationSnapshot({
            workspaceId: wsId,
            profileId: "",
            conversationId: req.reviewConversationId,
            limit: 200,
            beforeItemSeq: 0,
          });
          findings = extractFullReviewFindings(reviewSnap, req.reviewAttemptId);
        } catch {
          findings = "";
        }
      }
      if (!findings) {
        findings = req.fallbackSummary ?? "";
      }
    }

    if (disposed || activeWorkspaceIdRef !== wsId || activeSession()?.summary.sessionId !== sessionId) {
      return;
    }

    const promptText = buildAddressReviewPrompt(req.reviewTitle, req.pills, findings);
    if (req.target === "child") {
      if (activeConversationId() !== sourceId) return;
      openSessionDraft({
        initialPrompt: promptText,
        child: {
          session: t, returnConversationId: sourceId,
          title: signal(`Address ${req.reviewTitle}`), targetRepos: signal<string[]>([]), brief: signal<import("devcroft/native").BriefSourceDto[]>([]),
        },
      });
      return;
    }

    const alreadyViewingMain = activeSnapshot()?.summary.conversationId === mainId && !tool();
    batch(() => {
      drafts.update((prev) => {
        const existing = (prev[mainId] ?? "").trimEnd();
        const next = existing ? `${existing}\n\n${promptText}` : promptText;
        return { ...prev, [mainId]: next };
      });
      activeSessionThreadId.set(mainId);
      tool.set(undefined);
      toolInitialRepoId.set(undefined);
      diffInitialMode.set(undefined);
      diffInitialAttemptId.set(undefined);
    });
    if (!alreadyViewingMain) {
      void loadConversationSnapshot(wsId, mainId);
    }
  };

  const navigate = (next: Page) => {
    const preserveSidebar =
      activePane() === "sidebar" &&
      (next === "sessions" || next === "tasks" || next === "pull-requests" || next === "artifacts" || next === "editor");
    batch(() => {
      if (next === "settings" || next === "workspace-settings") {
        if (!settingsPage() || next === "workspace-settings") resetSettingsTarget();
        const isWorkspaceSection = workspaceSettingsSectionMeta.some((item) => item.id === settingsSection());
        if (next === "settings" && isWorkspaceSection) {
          settingsSection.set("Profiles & Providers");
        } else if (next === "workspace-settings" && !isWorkspaceSection) {
          settingsSection.set("General");
        }
        headerDialog.set(undefined);
        settingsPage.set(next);
        if (desktopAvailable) DesktopWindow.get("settings")?.focus();
        return;
      }
      settingsPage.set(undefined);
      inboxNavigationGen += 1;
      inboxFocus.set(undefined);
      if (page() !== "artifacts" && next === "artifacts") {
        artifactOrigin.set(null);
        artifactOriginError.set(false);
      }
      page.set(next);
      tool.set(undefined);
      toolInitialRepoId.set(undefined);
      query.set("");
      artifactFilter.set("all");
      closeSidebarDrawer();
      inspectorDrawerOpen.set(false);
    });
    if (preserveSidebar) {
      queueMicrotask(() => {
        if (page() === next && !settingsPage()) setActivePane("sidebar");
      });
    }
  };

  const openTask = (taskId: string) => batch(() => {
    selectedTaskId.set(taskId);
    navigate("tasks");
    if (!sidebarDocked()) sidebarOverride.set(false);
  });

  const openTaskSession = (sessionId: string, conversationId?: string) => batch(() => {
    chooseEntry({ id: `session:${sessionId}` });
    if (conversationId) activeSessionThreadId.set(conversationId);
  });

  const returnToArtifactConversation = (keepDisplayedThread = false) => batch(() => {
    const origin = artifactOrigin();
    if (page() !== "artifacts" || !origin) return;
    if (origin.sessionId && !keepDisplayedThread && activeSessionThreadId() !== origin.conversationId) {
      selectSessionConversation(origin.conversationId);
    }
    page.set("sessions");
    artifactOrigin.set(null);
    query.set("");
  });

  const openArtifact = (
    workspaceId: string,
    artifactId: string,
    rev: number,
    anchor?: ArtifactAnchor,
    openedFromConversationId?: string,
  ) => batch(() => {
    if (workspaceId !== activeWorkspaceIdRef) return;
    const sameArtifact = artifactId === selectedArtifactId();
    const conversationId = openedFromConversationId
      ?? (sameArtifact && page() === "artifacts" ? selectedArtifact()?.openedFromConversationId : undefined);
    if (!sameArtifact || (artifactProducerId() === "" && conversationId !== artifactConversationId())) {
      artifactOrigin.set(null);
      artifactOriginError.set(false);
    }
    if (!sameArtifact) {
      loadedArtifactMetadata.set(null);
    }
    if (!sameArtifact || selectedArtifact()?.rev !== rev) {
      artifactChatDraft.set(null);
      actionError.set("");
    }
    if (!sameArtifact || page() !== "artifacts" || openedFromConversationId) useOriginThread.set(!!openedFromConversationId);
    selectedArtifact.set({ artifactId, rev, anchor, openedFromConversationId: conversationId });
    if (page() !== "artifacts") navigate("artifacts");
    if (!sidebarDocked()) sidebarOverride.set(false);
  });

  effect(() => {
    if (page() !== "artifacts" || hasArtifactSelection()) return;
    const first = activeArtifacts()[0];
    if (first) untracked(() => openArtifact(artifactWorkspaceId(), first.artifactId, first.latestRev));
  });

  effect(() => {
    const workspaceId = artifactWorkspaceId();
    const artifactId = selectedArtifactId();
    if (page() !== "artifacts" || !workspaceId || !artifactId) return;
    const conversationId = artifactConversationId();
    if (!conversationId) {
      artifactOrigin.set(null);
      artifactOriginError.set(false);
      return;
    }
    let current = true;
    const resolveOrigin = async () => {
      try {
        const existing = untracked(activeSnapshot);
        const snapshot = await (existing?.summary.conversationId === conversationId
          ? existing
          : getConversationSnapshot({
            workspaceId,
            profileId: "",
            conversationId,
            limit: 100,
            beforeItemSeq: 0,
          }));
        if (!current || disposed || page() !== "artifacts" || activeWorkspaceIdRef !== workspaceId || selectedArtifactId() !== artifactId) return;
        const origin = snapshot?.summary;
        if (!origin || origin.conversationId !== conversationId || !origin.sessionId) {
          artifactOriginError.set(true);
          return;
        }
        const session = activeSession();
        const needsSession = !!origin.sessionId && (!session || session.summary.sessionId !== origin.sessionId || !sessionContainsConversation(session, origin.conversationId));
        sessionGen += 1;
        batch(() => {
          artifactOrigin.set(origin);
          selectedEntryId.set(`session:${origin.sessionId}`);
          activeSessionThreadId.set(origin.conversationId);
          if (needsSession) {
            activeSession.set(null);
            sessionMainSummary.set(null);
          }
          actionError.set("");
          void loadConversationSnapshot(workspaceId, origin.conversationId, snapshot);
        });
        if (needsSession) void loadSession(workspaceId, origin.sessionId, origin.conversationId);
      } catch {
        if (current && !disposed && activeWorkspaceIdRef === workspaceId) artifactOriginError.set(true);
      }
    };
    void resolveOrigin();
    return () => { current = false; };
  });

  const lastModelKey = "devcroft.ui.lastModelByWorkspace";
  const lastModels = signal<Record<string, ThreadModelSelection>>({});
  void Storage.getItem(lastModelKey).then((raw) => {
    if (raw && !disposed) lastModels.set({ ...JSON.parse(raw), ...lastModels() });
  }).catch(() => {});
  const rememberModel = (workspaceId: string, selection: ThreadModelSelection) => {
    lastModels.update((all) => ({ ...all, [workspaceId]: selection }));
    void Storage.setItem(lastModelKey, JSON.stringify(lastModels())).catch(() => {});
  };

  const defaultSessionSelection = (ws: WorkspaceDto) => {
    const instances = profiles().find((profile) => profile.profileId === ws.summary.profileId)?.providerInstances ?? [];
    const last = lastModels()[ws.summary.workspaceId];
    return defaultSelectionForInstances(
      instances,
      last && instances.some((instance) => instance.providerInstanceId === last.providerInstanceId) ? last : undefined,
    );
  };

  const draftModelSelection = () => {
    const workspace = activeWorkspace();
    return modelSelections()[draftComposerId]
      ?? (workspace ? defaultSessionSelection(workspace) : defaultSelectionForInstances([]));
  };

  const usage = createUsageStore(
    profiles,
    () => workspacePage() ? activeWorkspace()?.summary.profileId : page() === "general-chats" ? chatScreen()?.selectedProfileId() : undefined,
    () => {
      if (!workspacePage()) return page() === "general-chats" ? chatScreen()?.selection() : undefined;
      const snapshot = activeSnapshot();
      return snapshot ? currentSelectionForConversation(snapshot) : draftModelSelection();
    },
  );

  type BranchChoice = { label: string; spec: CheckoutRepoInputDto };
  const branchChoices = signal<BranchChoice[]>([]);
  const continuation = signal<BranchChoice | undefined>(undefined);
  const openSessionDraft = ({ task, initialPrompt, detail, startTaskId, child }: {
    task?: SessionDraftTask; initialPrompt?: string; detail?: TaskDetailDto; startTaskId?: string; child?: ChildDraft;
  } = {}) => {
    const workspace = activeWorkspace();
    if (!workspace || actionBusy()) return;
    const workspaceId = workspace.summary.workspaceId;
    const mainId = child?.session.mainConversationId;
    const snapshot = activeSnapshot();
    const selection = mainId && snapshot?.summary.conversationId === mainId
      ? currentSelectionForConversation(snapshot)
      : (mainId && modelSelections()[mainId]) || defaultSessionSelection(workspace);
    const focus = ++draftFocus;
    inboxNavigationGen += 1;
    sessionGen += 1;
    convGen += 1;
    enqueueReceipts.delete(draftComposerId);
    batch(() => {
      sessionDraft.set({ focus, tasks: task ? [task] : [], startTaskId, child });
      continuation.set(undefined);
      branchChoices.set((detail?.pullRequests ?? []).filter((pr) => !!pr.headRef).map((pr) => ({
        label: `${pr.repoName} · ${pr.headRef} (PR #${pr.prNumber})`,
        spec: {
          prNumber: pr.prNumber, workspaceRepoId: pr.workspaceRepoId, branchName: pr.headRef,
          baseRef: pr.baseRef ? `origin/${pr.baseRef}` : "", continueBranch: true,
        },
      })));
      activeSession.set(null);
      activeSessionThreadId.set("");
      sessionMainSummary.set(null);
      activeSnapshot.set(null);
      inboxFocus.set(undefined);
      tool.set(undefined);
      toolInitialRepoId.set(undefined);
      drafts.update((all) => ({ ...all, [draftComposerId]: initialPrompt ?? "" }));
      draftAnchors.update((all) => ({ ...all, [draftComposerId]: [] }));
      modelSelections.update((all) => ({ ...all, [draftComposerId]: selection }));
      executionOptionsByConv.update((all) => {
        const next = { ...all };
        delete next[draftComposerId];
        return next;
      });
      taskChoices.set([]);
      taskChoiceError.set("");
      actionError.set("");
      page.set("sessions");
    });
    if (child) return;
    for (const link of detail?.sessions ?? []) {
      void WorkspaceHost.getSession({ workspaceId, sessionId: link.sessionId }).then((session) => {
        if (disposed || sessionDraft()?.focus !== focus || !sessionDraft()?.tasks.some((t) => t.taskId === task?.taskId)) return;
        const active = session.summary.cleanupPhase === "active";
        const choices = session.repos.filter((r) => r.branchName && r.checkoutPhase === "ready").map((r) => ({
          label: `${r.repoName} · ${r.branchName} (${link.title}, ${active ? "committed changes only" : "archived · origin"})`,
          spec: { workspaceRepoId: r.sourceRepoId || r.workspaceRepoId, branchName: r.branchName, baseRef: r.baseRef,
            continueBranch: true, sourceSessionId: active ? link.sessionId : undefined },
        }));
        branchChoices.update((prev) => [...prev, ...choices]);
      }, (error) => {
        if (!disposed && sessionDraft()?.focus === focus) taskChoiceError.set(String(error));
      });
    }
    void TaskHost.list({ workspaceId }).then(
      (tasks) => {
        if (!disposed && sessionDraft()?.focus === focus) taskChoices.set(tasks);
      },
      (error) => {
        if (!disposed && sessionDraft()?.focus === focus) taskChoiceError.set(String(error));
      },
    );
  };

  const createSessionFromPrompt = async (
    commandId: string, text: string, selection: ThreadModelSelection, taskIds: string[],
    anchors: MessageAnchor[], options: TurnExecutionOptions, stillSelected: () => boolean,
    startTaskId?: string,
    branch?: CheckoutRepoInputDto,
  ) => {
    const workspaceId = activeWorkspaceIdRef;
    const initialDraft = drafts()[draftComposerId];
    actionBusy.set(true);
    actionError.set("");
    try {
      const inst = activeProfile()?.providerInstances.find((item) => item.providerInstanceId === selection.providerInstanceId);
      const session = await WorkspaceHost.createSession({
        continuation: branch,
        commandId,
        workspaceId,
        taskIds,
        providerInstanceId: selection.providerInstanceId,
        initialPrompt: text,
        model: selection.model,
        effort: effortToWire(selection.effort),
        optionsJson: serializeTurnExecutionOptions(options),
        anchorsJson: serializeAnchors(anchors),
      }
      );
      recordModelUse(inst, selection);
      // Starting a task draft is not a status change. Only mark the attached
      // implementation target in progress once its session actually exists.
      if (startTaskId && session.linkedTasks.some((task) => task.taskId === startTaskId && task.status === "todo")) {
        await TaskHost.update({ workspaceId, taskId: startTaskId, changes: { status: "in_progress" } }).catch(() => {});
      }
      rememberModel(workspaceId, selection);
      if (disposed || activeWorkspaceIdRef !== workspaceId) return;
      const conversationId = session.mainConversationId;
      const openCreated = stillSelected();
      batch(() => {
        // Move only edits made since submission, even if the user switched tabs.
        if (sessionDraft() && enqueueReceipts.get(draftComposerId)?.commandId === commandId) {
          const current = drafts()[draftComposerId];
          const remaining = (draftAnchors()[draftComposerId] ?? []).filter(anchor => !anchors.includes(anchor));
          drafts.update(all => ({ ...all, [draftComposerId]: "", [conversationId]: current === initialDraft ? "" : current }));
          draftAnchors.update(all => ({ ...all, [draftComposerId]: [], [conversationId]: remaining }));
          enqueueReceipts.delete(draftComposerId);
          sessionDraft.set(null);
        }
        if (openCreated) {
          workspaceRefreshGen += 1;
          activeWorkspace.update((workspace) => workspace && ({
            ...workspace,
            sessions: [session.summary, ...workspace.sessions.filter((entry) =>
              entry.sessionId !== session.summary.sessionId)],
          }));
          selectedEntryId.set(`session:${session.summary.sessionId}`);
          activeSession.set(session);
          activeSessionThreadId.set(conversationId);
          sessionMainSummary.set(null);
          modelSelections.update((all) => ({ ...all, [conversationId]: selection }));
          executionOptionsByConv.update((all) => ({ ...all, [conversationId]: options }));
          sessionDraft.set(null);
          artifactChatDraft.set(null);
          page.set("sessions");
        }
      });
      if (openCreated) await loadConversationSnapshot(workspaceId, conversationId);
      void refreshWorkspace(workspaceId);
    } catch (error) {
      const message = String(error);
      if (!disposed && stillSelected()) actionError.set(message);
    } finally {
      if (!disposed) actionBusy.set(false);
    }
  };

  const newSessionOptions = (selection: ThreadModelSelection, child?: ChildDraft): TurnExecutionOptions => {
    const instance = activeProfile()?.providerInstances.find((item) => item.providerInstanceId === selection.providerInstanceId);
    const defaults = defaultExecutionOptionsForInstance(instance);
    return child ? defaults : { ...defaults, approvalPolicy: "never" };
  };

  const sendFirstChildMessage = async (
    commandId: string, child: ChildDraft, text: string, selection: ThreadModelSelection, optionsJson: string,
  ) => {
    const workspaceId = activeWorkspaceIdRef;
    const sessionId = child.session.summary.sessionId;
    const instance = activeProfile()?.providerInstances.find((inst) => inst.providerInstanceId === selection.providerInstanceId);
    actionBusy.set(true);
    actionError.set("");
    try {
      const { conversation } = await ThreadHost.delegateChild({
        commandId, workspaceId, sessionId, prompt: text,
        title: child.title().trim() || text.slice(0, 48), targetRepos: child.targetRepos(), briefSourceIds: child.brief().map(s => s.sourceId),
        providerInstanceId: selection.providerInstanceId, model: selection.model,
        effort: effortToWire(selection.effort), optionsJson,
      });
      if (!conversation) throw new Error("Host did not return the created child conversation.");
      recordModelUse(instance, selection);
      if (disposed || activeWorkspaceIdRef !== workspaceId) return;
      if (sessionDraft()?.child === child) {
        if (page() === "sessions") openTaskSession(sessionId, conversation.summary.conversationId);
        else sessionDraft.set(null);
      }
      void refreshWorkspace(workspaceId);
    } catch (error) {
      if (!disposed && sessionDraft()?.child === child) actionError.set(String(error));
    } finally {
      if (!disposed) actionBusy.set(false);
    }
  };

  const sendFirstSessionMessage = (text: string) => {
    const draft = sessionDraft();
    const selection = draftModelSelection();
    if (!draft || actionBusy() || !selection.providerInstanceId) return;
    const child = draft.child;
    const options = executionOptionsByConv()[draftComposerId] ?? newSessionOptions(selection, child);
    const optionsJson = serializeTurnExecutionOptions(options);
    const anchors = draftAnchors()[draftComposerId] ?? [];
    const taskIds = draft.tasks.map((task) => task.taskId);
    const key = JSON.stringify([draft.focus, selection, text, taskIds, serializeAnchors(anchors), optionsJson, continuation()?.spec,
      child?.title(), child?.targetRepos(), child?.brief().map(s => s.sourceId)]);
    let receipt = enqueueReceipts.get(draftComposerId);
    if (receipt?.key !== key) {
      receipt = { key, commandId: nextCommandId(child ? "delegate-child" : "create-session") };
      enqueueReceipts.set(draftComposerId, receipt);
    }
    if (child) return sendFirstChildMessage(receipt.commandId, child, text, selection, optionsJson);
    return createSessionFromPrompt(receipt.commandId, text, selection, taskIds, anchors, options,
      () => sessionDraft()?.focus === draft.focus && page() === "sessions", draft.startTaskId, continuation()?.spec);
  };

  const startTaskSession = (task: SessionDraftTask, prompt: string) => {
    openSessionDraft({ task, initialPrompt: prompt, startTaskId: task.taskId });
  };

  const sendArtifactSession = (draft: ArtifactChatDraft) => {
    const workspace = activeWorkspace();
    if (!workspace || actionBusy() || workspace.summary.workspaceId !== draft.workspaceId
      || workspace.summary.profileId !== draft.profileId || !draft.prompt.trim() || !draft.selection.providerInstanceId) return;
    return createSessionFromPrompt(draft.commandId, draft.prompt.trim(), draft.selection, [], [draft.anchor],
      newSessionOptions(draft.selection),
      () => artifactChatDraft()?.commandId === draft.commandId && page() === "artifacts");
  };

  const attachArtifactSelection = (anchor: ArtifactAnchor): string | undefined => {
    const ws = activeWorkspace();
    if (!ws || ws.summary.workspaceId !== activeWorkspaceIdRef) return "The workspace has changed.";
    const origin = artifactOrigin();
    if (!showingOrigin() || !origin) {
      setInspectorOpen(true);
      updateArtifactDraft({ anchor });
      return;
    }

    const session = artifactSession();
    const conversationId = activeSessionThreadId() || session?.mainConversationId;
    if (!conversationId || (origin.sessionId && (!session || !sessionContainsConversation(session, conversationId)))) {
      return "The conversation is unavailable.";
    }
    const previous = draftAnchors()[conversationId] ?? [];
    const duplicate = previous.some((item) => JSON.stringify(item) === JSON.stringify(anchor));
    if (!duplicate && previous.length >= maxArtifactAnchors) {
      return `A message can attach up to ${maxArtifactAnchors} artifact selections.`;
    }
    batch(() => {
      setInspectorOpen(true);
      if (!duplicate) draftAnchors.update((all) => ({ ...all, [conversationId]: [...previous, anchor] }));
      actionError.set("");
    });
  };

  const enqueueMessage = async (
    wsId: string, snap: ConversationSnapshotDto, text: string, sel: ThreadModelSelection, automatic: boolean,
  ) => {
    const convId = snap.summary.conversationId;
    const providerId = sel.providerInstanceId || snap.summary.providerInstanceId;
    const effort = effortToWire(sel.effort);
    const inst = (activeProfile()?.providerInstances ?? []).find((p) => p.providerInstanceId === providerId);
    const execOpts = executionOptionsByConv()[convId] ?? defaultExecutionOptionsForInstance(inst);
    const optionsJson = serializeTurnExecutionOptions(execOpts);
    const anchors = text === "/compact" ? [] : draftAnchors()[convId] ?? [];
    const anchorsJson = serializeAnchors(anchors);
    const initialDraft = drafts()[convId];
    if (automatic) {
      await ThreadHost.rolloverConversationContext({ workspaceId: wsId, conversationId: convId });
      if (!isConversationStillSelected(wsId, convId)) return;
      // Don't repeat a successful handoff if enqueue fails and the user retries.
      await loadConversationSnapshot(wsId, convId);
      if (!isConversationStillSelected(wsId, convId)) return;
    }
    const scopeKey = enqueueScopeKey(wsId, "", convId);
    const payloadKey = JSON.stringify([wsId, providerId, sel.model, effort, optionsJson, text, anchorsJson]);
    const receipt = getOrCreateEnqueueReceipt(scopeKey, payloadKey, () => ({
      commandId: nextCommandId("enqueue"),
    }));
    await enqueueWithReceipt(scopeKey, {
      commandId: receipt.commandId,
      workspaceId: wsId,
      profileId: "",
      conversationId: convId,
      providerInstanceId: providerId,
      model: sel.model,
      effort,
      optionsJson,
      prompt: text,
      targetRepos: [],
      anchorsJson,
      expectedRevision: 0,
    });
    recordModelUse(inst, sel);
    rememberModel(wsId, sel);
    if (disposed) return;
    batch(() => {
      if (text === "/compact") return;
      drafts.update((prev) => prev[convId] === initialDraft ? { ...prev, [convId]: "" } : prev);
      draftAnchors.update((prev) => ({
        ...prev,
        [convId]: (prev[convId] ?? []).filter((anchor) => !anchors.includes(anchor)),
      }));
    });
    if (isConversationStillSelected(wsId, convId)) await loadConversationSnapshot(wsId, convId);
    if (activeWorkspaceIdRef === wsId) void refreshWorkspace(wsId);
  };

  const canRollover = () => {
    const snap = activeSnapshot();
    return !!snap && ["session_main", "session_child"].includes(snap.summary.kind)
      && snap.items.length > 0 && !actionBusy() && !snap.summary.queuedCount
      && !snap.attempts.some((a) => ["dispatching", "running", "background_running", "waiting_for_input", "cancelling", "uncertain"].includes(a.status));
  };

  const rolloverContext = async () => {
    const workspaceId = activeWorkspaceIdRef;
    const conversationId = activeConversationId();
    if (!workspaceId || !conversationId || !canRollover() || !isConversationStillSelected(workspaceId, conversationId)) return;
    actionBusy.set(true);
    actionError.set("");
    try {
      await ThreadHost.rolloverConversationContext({ workspaceId, conversationId });
      if (isConversationStillSelected(workspaceId, conversationId)) await loadConversationSnapshot(workspaceId, conversationId);
    } catch (err) {
      if (isConversationStillSelected(workspaceId, conversationId)) actionError.set(String(err));
    } finally {
      if (!disposed) actionBusy.set(false);
    }
  };

  const sendMessage = async (text: string) => {
    const ws = activeWorkspace();
    const snap = activeSnapshot();
    if (!ws || !snap || actionBusy() || !isConversationStillSelected(ws.summary.workspaceId, snap.summary.conversationId)) return;
    const wsId = ws.summary.workspaceId;
    const sel = currentSelectionForConversation(snap);
    if (!sel.providerInstanceId) {
      actionError.set("Configure a provider instance on this workspace's profile first.");
      return;
    }
    if (text.trim() === "/login") {
      const profile = profiles().find((item) => item.profileId === ws.summary.profileId);
      const instance = profile?.providerInstances.find((item) => item.providerInstanceId === sel.providerInstanceId);
      if (!profile || !instance || instance.provider === "scripted") {
        actionError.set("Select a provider that supports sign-in on this workspace’s profile.");
        return;
      }
      batch(() => {
        actionError.set("");
        drafts.update((current) => ({ ...current, [snap.summary.conversationId]: "" }));
        providerLogin.set({ profileId: profile.profileId, instance });
      });
      return;
    }
    const automatic = canRollover() && coldWake(sel.providerInstanceId)?.automatic;
    actionBusy.set(true);
    actionError.set("");
    try {
      await enqueueMessage(wsId, snap, text, sel, !!automatic);
    } catch (err) {
      if (!disposed && activeWorkspaceIdRef === wsId) actionError.set(String(err));
    } finally {
      if (!disposed) actionBusy.set(false);
    }
  };

  const isSessionOpen = (wsId: string, sessionId: string) =>
    !disposed && activeWorkspaceIdRef === wsId && (page() === "artifacts"
      ? artifactOrigin()?.sessionId === sessionId
      : page() === "sessions" && selectedEntry()?.id === `session:${sessionId}`);

  const convActions = createConversationActions({
    scope: () => ({
      workspaceId: activeWorkspace()?.summary.workspaceId ?? "",
      profileId: "",
      conversationId: activeConversationId(),
      sessionId: activeSession()?.summary.sessionId ?? "",
    }),
    prefix: "workspace",
    resolveNote: "Resolved from desktop UI",
    isBusy: () => actionBusy(),
    setBusy: (busy) => {
      if (!disposed) actionBusy.set(busy);
    },
    onError: (msg, { workspaceId: wsId }) => {
      if (!disposed && activeWorkspaceIdRef === wsId) actionError.set(msg);
    },
    isCurrent: () => !disposed,
    onAfter: async (action, { workspaceId: wsId, conversationId = "", sessionId = "" }) => {
      if (activeWorkspaceIdRef !== wsId) return;
      if (action === "resolve") {
        if (sessionId && activeSession()?.summary.sessionId === sessionId) {
          await loadSession(wsId, sessionId);
          void editorStore.refreshOpenBuffersForSession(wsId, sessionId);
        } else if (isConversationStillSelected(wsId, conversationId)) {
          await loadConversationSnapshot(wsId, conversationId);
        }
        void refreshWorkspace(wsId);
        return;
      }
      if (isConversationStillSelected(wsId, conversationId)) {
        await loadConversationSnapshot(wsId, conversationId);
      }
    },
  });

  const checkoutSessionRepo = async (spec: CheckoutRepoInputDto, session = activeSession()) => {
    if (!session) return;
    const { workspaceId, sessionId } = session.summary;
    const updated = await WorkspaceHost.checkoutSessionRepos({
      workspaceId,
      sessionId,
      repos: [spec],
    });
    if (activeWorkspaceIdRef === workspaceId && activeSession()?.summary.sessionId === sessionId) {
      activeSession.set(updated);
      diffRefreshToken.update((value) => value + 1);
    }
    bumpDirtyCheck();
    void refreshWorkspace(workspaceId);
    return updated;
  };

  const updateSessionRepoBase = async (repoId: string, baseRef: string) => {
    const workspaceId = activeWorkspaceIdRef;
    const sessionId = activeSession()?.summary.sessionId;
    if (!workspaceId || !sessionId) return;
    const updated = await WorkspaceHost.updateSessionRepoBase({
      workspaceId,
      sessionId,
      workspaceRepoId: repoId,
      baseRef,
    }
    );
    if (isSessionOpen(workspaceId, sessionId) && activeSession()?.summary.sessionId === sessionId) {
      activeSession.set(updated);
      diffRefreshToken.update((value) => value + 1);
    }
    bumpDirtyCheck();
  };

  const retrySessionCheckouts = async () => {
    const ws = activeWorkspace();
    const t = activeSession();
    if (!ws || !t) return;
    try {
      const updated = await WorkspaceHost.retrySessionCheckouts({ workspaceId: ws.summary.workspaceId, sessionId: t.summary.sessionId });
      activeSession.set(updated);
      bumpDirtyCheck();
      void refreshWorkspace(ws.summary.workspaceId);
    } catch (err) {
      actionError.set(String(err));
    }
  };

  const openCheckout = (session: SessionDto, repoId: string | null) => batch(() => {
    selectWorkspaceRepo(repoId, session);
    navigate("editor");
    setActivePane("sidebar");
  });

  const openEditorFile = (session: SessionDto | null, repoId: string, relPath: string) => {
    const ws = activeWorkspace();
    if (!ws) return;
    batch(() => {
      if (session) openCheckout(session, repoId);
      else {
        selectWorkspaceRepo(repoId);
        page.set("editor");
      }
      editorStore.openFile(session ? "session_repo" : "workspace_root", ws.summary.workspaceId,
        session?.summary.sessionId ?? "", repoId, relPath);
    });
  };

  const openChatFile = (session: SessionDto | null, path: string) => {
    const ws = activeWorkspace();
    const target = ws && resolveFileLink(path, dataDir()?.activeDir ?? connection()?.dataDir ?? "", ws, session);
    if (!target) {
      showToast("File link must point inside a workspace repository. Include the repository name.", "error");
      return;
    }
    openEditorFile(target.session, target.repoId, target.relPath);
  };

  const backToSession = (conversationId?: string) => batch(() => {
    const id = editorSessionId();
    if (!id) return;
    if (id === activeSession()?.summary.sessionId) {
      navigate("sessions");
      if (conversationId) selectSessionConversation(conversationId);
    } else {
      query.set("");
      openTaskSession(id, conversationId);
    }
    setActivePane("center");
  });

  const terminalSelection = signal<TerminalSelection>();
  const selectTerminal = (target: TerminalSelection) => {
    terminalSelection.set(target);
    const repo = activeRepos().find((r) => r.repoName === target.repo);
    if (repo) rememberRepo(target.workspaceId, repo.workspaceRepoId);
  };
  const toggleSidebar = () => {
    animateLayout("pane");
    sidebarOverride.set(!sidebarOpen());
  };
  const toggleTerminal = () => batch(() => {
    if (modalOpen()) return;
    if (!terminalOpen() && workspacePage()) {
      const workspaceId = activeWorkspace()?.summary.workspaceId ?? "";
      const recent = lastRepoByWorkspace()[workspaceId];
      const repo = activeRepos().find((r) => r.workspaceRepoId === recent) ?? activeRepos()[0];
      terminalSelection.set({ workspaceId, repo: repo?.repoName ?? "", sessionId: "", branch: "" });
    }
    terminalOpen.update((open) => !open);
  });

  const selectTool = (id: SessionTool, repoId?: string) => batch(() => {
    if (id !== "diff") {
      const session = activeSession();
      if (!session) return;
      if (id === "terminal") {
        const checkout = session.repos.find((r) => r.workspaceRepoId === repoId && r.checkoutPhase === "ready");
        if (!checkout) return;
        selectTerminal({ workspaceId: session.summary.workspaceId, repo: checkout.repoName, sourceRepoId: checkout.sourceRepoId,
          sessionId: session.summary.sessionId, branch: checkout.branchName || "detached" });
        terminalOpen.set(true);
        return;
      }
      const repo = session.repos.find((r) => r.checkoutPhase === "ready" && (!repoId || r.workspaceRepoId === repoId));
      openCheckout(session, repo?.workspaceRepoId ?? null);
      return;
    }
    const closingSame = tool() === id && !repoId;
    tool.set(closingSame ? undefined : id);
    toolInitialRepoId.set(closingSame ? undefined : repoId);
    diffInitialMode.set(undefined);
    diffInitialAttemptId.set(undefined);
    if (!closingSame) closeSidebarDrawer();
    setActivePane(closingSame ? "center" : "diff-body");
  });

  const openPrBranchTool = async (pr: TaskPullRequestLinkDto, tool: "terminal" | "editor", checkoutId?: string) => {
    const session = activeSession();
    if (!session) return;
    const { workspaceId, sessionId } = session.summary;
    const source = pr.workspaceRepoId;
    const ready = session.repos.filter((r) =>
      (r.sourceRepoId || r.workspaceRepoId) === source && r.checkoutPhase === "ready");
    const current = ready.find((r) => r.branchName === pr.headRef && (!checkoutId || checkoutId === r.workspaceRepoId));
    if (current) {
      selectTool(tool, current.workspaceRepoId);
      return;
    }

    // Prefer the checkout containing this local branch, then the primary checkout.
    const repo = ready.find((r) => r.localBranches?.includes(pr.headRef))
      ?? ready.find((r) => r.workspaceRepoId === source) ?? ready[0];
    const stillOpen = () => isSessionOpen(workspaceId, sessionId) && activeSession()?.summary.sessionId === sessionId;
    let updated: SessionDto | undefined;
    if (repo) {
      const workspaceRepoId = repo.workspaceRepoId;
      if (Object.values(editorStore.buffers()).some((buf) => buf.scope === "session_repo"
        && buf.workspaceId === workspaceId && buf.sessionId === sessionId && buf.workspaceRepoId === workspaceRepoId
        && (buf.saving || buf.content !== buf.savedContent))) {
        throw new Error("Save or discard your editor drafts before switching branches.");
      }
      updated = await WorkspaceHost.switchSessionPrBranch({
        workspaceId, sessionId, workspaceRepoId, pullRequestId: pr.pullRequestId, expectedBranch: repo.branchName,
      });
      if (!stillOpen()) return;
      activeSession.set(updated);
      diffRefreshToken.update((value) => value + 1);
      bumpDirtyCheck();
      terminalSelection.update((selected) => selected?.workspaceId === workspaceId
        && selected.sessionId === sessionId && selected.repo === repo.repoName
        ? { ...selected, branch: pr.headRef } : selected);
      await Promise.all([
        editorStore.refreshOpenBuffersForSession(workspaceId, sessionId),
        editorStore.loadFiles("session_repo", workspaceId, sessionId, workspaceRepoId),
      ]);
    } else {
      // A session linked only to a PR may have no checkout yet.
      updated = await checkoutSessionRepo({
        workspaceRepoId: source, baseRef: "", branchName: pr.headRef, continueBranch: true, prNumber: pr.prNumber,
      }, session);
    }
    if (!stillOpen()) return;
    const target = updated?.repos.find((r) => (r.sourceRepoId || r.workspaceRepoId) === source
      && r.checkoutPhase === "ready" && r.branchName === pr.headRef);
    if (!target || !activeSession()?.repos.some((r) => r.workspaceRepoId === target.workspaceRepoId && r.branchName === pr.headRef)) {
      throw new Error(`Could not open ${pr.headRef}. Refresh the session and try again.`);
    }
    selectTool(tool, target.workspaceRepoId);
  };

  // --- Shortcuts ---
  const workspaceCommandOpen = signal(false);
  const workspaceMenuOpen = signal(false);
  const modalOpen = () =>
    workspaceMenuOpen()
    || workspaceCommandOpen()
    || createWorkspaceOpen()
    || !!addPrWorkspace()
    || !!createChildDialog()
    || !!startReviewDialog()
    || !!cleanupDialog()
    || !!renameTarget();
  const toggleHeaderDialog = (next: HeaderDialog) => {
    if (!modalOpen()) {
      if (next === "inbox" && headerDialog() !== "inbox") {
        openWorkspaceInbox();
        return;
      }
      if (next === "switcher" && headerDialog() !== "switcher") {
        paletteInitialQuery.set("");
      }
      headerDialog.set(headerDialog() === next ? undefined : next);
    }
  };
  const openCommandPalette = (initial = "") => {
    if (modalOpen()) return;
    paletteInitialQuery.set(initial);
    headerDialog.set("switcher");
  };
  const closeHeaderDialog = (dialog: HeaderDialog) => {
    if (headerDialog() === dialog) headerDialog.set(undefined);
  };
  let paneBeforeHeaderDialog: PaneId | null = null;
  let lastHeaderDialog: HeaderDialog | undefined;
  effect(() => {
    const cur = headerDialog();
    const prev = lastHeaderDialog;
    lastHeaderDialog = cur;
    if (!prev && (cur === "inbox" || cur === "usage")) {
      paneBeforeHeaderDialog = untracked(activePane);
    } else if ((prev === "inbox" || prev === "usage") && !cur && paneBeforeHeaderDialog) {
      const dest = paneBeforeHeaderDialog;
      paneBeforeHeaderDialog = null;
      queueMicrotask(() => {
        if (!headerDialog() && !modalOpen() && !settingsPage() && !isGlobalShortcutBlockedByScope()) {
          focusPane(dest);
        }
      });
    }
  });
  const hasSidebarFilter = computed(() => page() === "sessions" || page() === "artifacts" || page() === "editor");
  const focusSearch = () => {
    if (settingsPage()) return;
    if (!workspacePage() || page() === "tasks" || page() === "pull-requests") {
      sidebarOverride.set(true);
      setTimeout(() => {
        const pane = activeSidebarPane();
        if (pane) getPaneController(pane)?.focusFilter?.();
      }, 0);
      return;
    }
    if (sessionSurfaceOpen()) {
      sidebarOverride.set(true);
      setTimeout(() => {
        getPaneController("diff-files")?.focusFilter?.();
      }, 0);
      return;
    }
    const input = sidebarOpen() ? searchInput : undefined;
    focusSearchOnMount = !input;
    sidebarOverride.set(true);
    input?.focus();
  };

  let zenSavedLayout: { page: Page; sidebar: boolean; right: boolean } | undefined;
  const toggleZenMode = () => {
    animateLayout("pane");
    batch(() => {
      if (zenSavedLayout?.page === page() && !sidebarOpen() && !rightOpen()) {
        sidebarOverride.set(zenSavedLayout.sidebar);
        if (zenSavedLayout.right) rightSidebarToggle()?.();
        zenSavedLayout = undefined;
      } else {
        zenSavedLayout = { page: page(), sidebar: sidebarOpen(), right: rightOpen() };
        sidebarOverride.set(false);
        if (rightOpen()) rightSidebarToggle()?.();
      }
    });
  };

  const orderedSessionThreadIds = (): string[] => {
    const t = activeSession();
    if (!isSessionSelected() || !t) return [];
    return [
      t.mainConversationId,
      ...t.childConversations.map((c) => c.conversationId),
      ...t.reviewConversations.map((r) => r.conversationId),
    ];
  };

  const selectSessionThreadByIndex = (oneBasedIndex: number) => {
    const ids = orderedSessionThreadIds();
    const target = ids[oneBasedIndex - 1];
    if (target) selectSessionConversation(target);
  };

  const stepSessionThread = (delta: number) => {
    const ids = orderedSessionThreadIds();
    if (ids.length < 2) return;
    const currentId = activeSessionThreadId() || ids[0];
    const idx = Math.max(0, ids.indexOf(currentId));
    const next = ids[(idx + delta + ids.length) % ids.length];
    if (next) selectSessionConversation(next);
  };

  // --- Cross-session / cross-workspace attention queue (]a / [a / Cmd+Shift+A) ---
  type AttentionTarget =
    | { key: string; kind: "inbox"; item: InboxItemDto }
    | { key: string; kind: "attempt"; item: AgentSessionDto }
    | { key: string; kind: "session"; workspaceId: string; sessionId: string };

  const activeAttentionKey = signal<string>("");

  const attentionTargets = computed<AttentionTarget[]>(() => {
    const out: AttentionTarget[] = [];
    const seenKeys = new Set<string>();
    const coveredConversations = new Set<string>();
    const coveredSessions = new Set<string>();

    const { attention, sessions } = agentActivity.agents();
    for (const item of attention) {
      if (item.resolvedAtMs) continue;
      const key = item.inboxItemId
        ? `inbox:${item.inboxItemId}`
        : `req:${item.workspaceId}:${item.conversationId}:${item.sourceKind}:${item.sourceId}`;
      if (seenKeys.has(key)) continue;
      seenKeys.add(key);
      out.push({ key, kind: "inbox", item });
      if (item.conversationId) coveredConversations.add(`${item.workspaceId}:${item.conversationId}`);
      if (item.sessionId) coveredSessions.add(`${item.workspaceId}:${item.sessionId}`);
    }

    for (const session of sessions) {
      if (session.status !== "waiting_for_input" && session.status !== "uncertain") continue;
      const convKey = `${session.workspaceId}:${session.conversationId}`;
      if (coveredConversations.has(convKey)) continue;
      const key = `session:${session.workspaceId}:${session.conversationId}:${session.attemptId}`;
      if (seenKeys.has(key)) continue;
      seenKeys.add(key);
      out.push({ key, kind: "attempt", item: session });
      if (session.conversationId) coveredConversations.add(convKey);
      if (session.sessionId) coveredSessions.add(`${session.workspaceId}:${session.sessionId}`);
    }

    const ws = activeWorkspace();
    if (ws) {
      const wsId = ws.summary.workspaceId;
      for (const session of ws.sessions) {
        if (session.cleanupPhase === "archived") continue;
        if (session.pendingApprovalCount > 0 || session.blockerCount > 0 || session.uncertainCount > 0) {
          if (!coveredSessions.has(`${wsId}:${session.sessionId}`)) {
            const key = `session:${wsId}:${session.sessionId}`;
            if (!seenKeys.has(key)) {
              seenKeys.add(key);
              out.push({ key, kind: "session", workspaceId: wsId, sessionId: session.sessionId });
            }
          }
        }
      }
    }
    return out;
  });

  const jumpAttention = (delta: 1 | -1): boolean => {
    const list = attentionTargets();
    if (!list.length) return false;
    const focusedInboxId = inboxFocus()?.item.inboxItemId ?? "";
    const lastKey = activeAttentionKey();
    const currentWsId = activeWorkspaceIdRef || activeWorkspace()?.summary.workspaceId || "";
    const currentConvId = activeConversationId();
    const currentSessionId = activeSession()?.summary.sessionId || "";

    let currentIdx = focusedInboxId
      ? list.findIndex((t) => t.kind === "inbox" && t.item.inboxItemId === focusedInboxId)
      : -1;
    if (currentIdx < 0 && lastKey) {
      currentIdx = list.findIndex((t) => t.key === lastKey);
    }
    if (currentIdx < 0) {
      currentIdx = list.findIndex((target) => {
        if (target.kind === "attempt") {
          return target.item.workspaceId === currentWsId
            && (target.item.conversationId === currentConvId
              || (Boolean(currentSessionId) && target.item.sessionId === currentSessionId && !currentConvId));
        }
        if (target.kind === "session") {
          return target.workspaceId === currentWsId && target.sessionId === currentSessionId;
        }
        return false;
      });
    }

    const nextIdx = currentIdx < 0
      ? (delta > 0 ? 0 : list.length - 1)
      : (currentIdx + delta + list.length) % list.length;
    const target = list[nextIdx];
    if (!target) return false;
    activeAttentionKey.set(target.key);

    if (target.kind === "inbox" || target.kind === "attempt") {
      const sameConv =
        page() === "sessions"
        && !tool()
        && target.item.workspaceId === currentWsId
        && target.item.conversationId === currentConvId;
      if (sameConv && target.kind === "inbox") {
        inboxFocus.set({ item: target.item });
        focusPane("center");
        return true;
      }
      void openAgentConversation(target.item).then(() => {
        focusPane("center");
      }).catch((err) => {
        if (!disposed) actionError.set(String(err));
      });
    } else {
      chooseEntry({ id: `session:${target.sessionId}` });
      focusPane("center");
    }
    return true;
  };

  // --- Sidebar & Settings-Nav PaneControllers ---
  const filterText = (value: string) => value.toLowerCase().includes(query().trim().toLowerCase());

  const sidebarDay = signal(new Date());
  effect(() => {
    const tomorrow = new Date(sidebarDay().getTime());
    tomorrow.setHours(24, 0, 0, 0);
    const timer = setTimeout(() => sidebarDay.set(new Date()), tomorrow.getTime() - Date.now());
    cleanup(() => clearTimeout(timer));
  });
  const collapsedSessionGroups = signal<string[]>([]);
  const collapsedSearchGroups = signal<string[]>([]);
  const collapsedGroups = () => query().trim() ? collapsedSearchGroups : collapsedSessionGroups;
  const toggleSessionGroup = (label: string) => {
    const groups = collapsedGroups();
    groups.set(groups().includes(label) ? groups().filter((name) => name !== label) : [...groups(), label]);
  };
  const sidebarGroups = computed(() => {
    const statuses = sidebarStatusById();
    const pinned: SidebarEntry[] = [];
    const active: SidebarEntry[] = [];
    const today = sidebarDay();
    const buckets = activityBuckets<SidebarEntry>(today);
    for (const entry of sidebarEntries()) {
      if (!filterText(entry.title)
        && !entry.session.linkedTasks.some((task) => filterText(`#${task.taskNumber} ${task.title}`))) continue;
      if (entry.session.pinned) {
        pinned.push(entry);
        continue;
      }
      const status = statuses.get(entry.id);
      const group = status === "running" || status === "approval" || status === "attention" || status === "unread"
        || hasUncommittedChanges(entry.session)
        ? active : buckets.find(({ since }) => entry.updatedAtMs >= since)!.items;
      group.push(entry);
    }
    const collapsed = collapsedGroups()();
    return [{ label: "Active", items: active }, { label: "Pinned", items: pinned }, ...buckets]
      .filter(({ items }) => items.length > 0)
      .map(({ label, items }) => ({ label, count: items.length, items: collapsed.includes(label) ? [] : items }));
  });
  const filteredSidebarEntries = computed(() => sidebarGroups().flatMap(({ items }) => items));

  const sessionsHaveAttention = computed(() => {
    const ready = unreadReadyEntryIds();
    return sidebarEntries().some(({ id, session }) => ready.has(id)
      || !!(session.pendingApprovalCount || session.uncertainCount || session.blockerCount || session.checkoutFailedCount));
  });

  const sidebarCursorId = signal<string>(getPaneCursor<string>("sidebar") ?? "");
  const effectiveSidebarCursorId = computed(() => {
    const items = filteredSidebarEntries();
    const current = sidebarCursorId();
    if (current && items.some((e) => e.id === current)) return current;
    const sel = selectedEntry()?.id;
    if (sel && items.some((e) => e.id === sel)) return sel;
    return items[0]?.id ?? "";
  });

  const artifactCursorId = signal<string>("");
  const artifactFilter = signal("all");
  const artifactTopics = createArtifactTopics(artifactWorkspaceId, activeArtifacts, selectedArtifactId, query, artifactFilter);
  const effectiveArtifactCursorId = computed(() => {
    const rows = artifactTopics.navigable();
    const cur = artifactCursorId();
    if (cur && rows.some(row => row.key === cur)) return cur;
    const sel = selectedArtifactId();
    if (sel && rows.some(row => row.key === sel)) return sel;
    return rows[0]?.key ?? "";
  });

  const repoFileCursorKey = signal<string>("");
  const repoFileRowRefs = new Map<string, ViewRef>();
  const repoTreeNodes = computed(() => {
    if (selectedRepoId() === null) return [];
    const rKey = repoExplorerKey();
    const state = editorStore.fileListsByRepo()[rKey];
    const q = query().trim().toLowerCase();
    const entries = state?.entries ?? [];
    const files = entries.filter(
      (entry) => !entry.isDir && (!q || entry.relPath.toLowerCase().includes(q)),
    );
    const emptyFolders = entries
      .filter((entry) => entry.isDir && (!q || entry.relPath.toLowerCase().includes(q)))
      .map((entry) => entry.relPath);
    const branch = buildFileTree(files, (entry) => entry.relPath, emptyFolders, !!editorCheckout());
    const expansion = {
      isOpen: (path: string) => (q ? true : repoFolderExpansion.isOpen(path)),
      toggle: (path: string) => repoFolderExpansion.toggle(path),
    };
    return flattenFileTree(branch, expansion, (entry) => entry.relPath);
  });
  const effectiveRepoFileCursorKey = computed(() => {
    const nodes = repoTreeNodes();
    if (!nodes.length) return "";
    const cur = repoFileCursorKey();
    if (cur && nodes.some((node) => node.key === cur)) return cur;
    const activePath = editorStore.activeTabByRepo()[repoExplorerKey()];
    if (activePath && nodes.some((node) => node.key === `file:${activePath}`)) return `file:${activePath}`;
    return nodes[0]?.key ?? "";
  });

  const settingsSearch = signal("");
  const matchesSettings = (text: string) => text.toLowerCase().includes(settingsSearch().trim().toLowerCase());
  const settingsCategories = computed(() => globalSettingsSectionMeta.filter(item => matchesSettings(item.id + " " + item.subtitle)));
  const settingsWorkspaces = computed(() => workspaces().filter(ws => matchesSettings(ws.name)));
  const settingsNavigationRows = () => [
    ...settingsCategories().map(({ id }) => ({ key: id, select: () => chooseSettingsSection(id) })),
    ...settingsWorkspaces().map(({ workspaceId }) => ({ key: workspaceId, select: () => void selectSettingsWorkspace(workspaceId) })),
  ];
  const chooseSettingsSection = (id: SettingsSectionId) => batch(() => {
    settingsRequest++;
    settingsLoadError.set("");
    settingsSection.set(id);
    settingsPage.set(workspaceSettingsSectionMeta.some((item) => item.id === id) ? "workspace-settings" : "settings");
  });

  const selectSettingsWorkspace = async (id: string) => {
    const request = ++settingsRequest;
    settingsLoadError.set("");
    try {
      const active = activeWorkspace();
      const target = id === active?.summary.workspaceId ? active : await WorkspaceHost.get(id);
      if (disposed || request !== settingsRequest || !settingsPage()) return;
      batch(() => {
        settingsTarget.set(target);
        if (settingsPage() === "settings") chooseSettingsSection("General");
      });
    } catch (err) {
      if (request === settingsRequest) settingsLoadError.set(err instanceof Error ? err.message : String(err));
    }
  };

  let sidebarContainerRef: ViewRef | undefined;
  let sidebarScrollClipRef: ViewRef | undefined;
  let settingsNavigationRef: ViewRef | undefined;
  const sidebarRowRefs = new Map<string, ViewRef>();
  const artifactRowRefs = new Map<string, ViewRef>();
  const settingsNavRowRefs = new Map<string, ViewRef>();
  const bindMapRef = (map: Map<string, ViewRef>, key: string) => (node: ViewRef | undefined) => {
    if (node) map.set(key, node);
    else map.delete(key);
  };
  // --- Global Jumplist tracking & restoration ---
  const currentJumpLocation = computed<JumplistLocation | null>(() => {
    if (connecting() || !hostReady()) return null;
    const dest = settingsPage() ?? page();
    const ws = activeWorkspace();
    const wsId = ws?.summary.workspaceId ?? "";

    if (dest === "sessions") {
      if (!wsId || sessionDraft()) return null;
      const entryId = selectedEntry()?.id ?? "";
      const currentSession = activeSession();
      const isSession = entryId.startsWith("session:");
      const convId = isSession
        ? (activeSessionThreadId() || (currentSession && `session:${currentSession.summary.sessionId}` === entryId ? currentSession.mainConversationId : ""))
        : "";
      const activeTool = tool();
      const repoId = activeTool ? toolInitialRepoId() : undefined;
      const diffMode = activeTool === "diff" ? diffInitialMode() : undefined;
      const diffAttemptId = activeTool === "diff" ? diffInitialAttemptId() : undefined;
      return {
        key: `sessions:${wsId}:${entryId}:${convId}:${activeTool ?? ""}:${repoId ?? ""}:${diffMode ?? ""}:${diffAttemptId ?? ""}`,
        label: currentSession?.summary.title || ws?.summary.name || "Sessions",
        workspaceId: wsId,
        page: dest,
        entryId,
        conversationId: convId || undefined,
        tool: activeTool,
        toolRepoId: repoId,
        diffMode,
        diffAttemptId,
      };
    }

    if (dest === "tasks") {
      return {
        key: `tasks:${wsId}:${selectedTaskId()}`,
        label: "Tasks",
        workspaceId: wsId || undefined,
        page: dest,
        entryId: selectedTaskId(),
      };
    }

    if (dest === "pull-requests") {
      const prId = activePrId() || prTarget()?.pullRequestId || "";
      return {
        key: `pr:${wsId}:${prId}`,
        label: prId ? `Pull Request ${prId}` : "Pull Requests",
        workspaceId: wsId || undefined,
        page: dest,
        pullRequestId: prId || undefined,
      };
    }

    if (dest === "artifacts") {
      const art = selectedArtifact();
      return {
        key: `artifact:${wsId}:${art?.artifactId ?? ""}:${art?.rev ?? ""}`,
        label: art?.artifactId ? `Artifact ${art.artifactId}` : "Artifacts",
        workspaceId: wsId || undefined,
        page: dest,
        artifactId: art?.artifactId,
        artifactRev: art?.rev,
      };
    }

    if (dest === "general-chats") return { key: dest, label: "General Chat", page: dest };

    if (dest === "wiki") {
      const slug = activeWikiSlug() || wikiTarget()?.slug || "";
      return {
        key: `wiki:${slug}`,
        label: slug ? `Wiki: ${slug}` : "Wiki",
        page: dest,
        wikiSlug: slug || undefined,
      };
    }

    if (dest === "editor") {
      return { key: `editor:${repoExplorerKey()}`, label: selectedWorkspaceRepo()?.repoName ?? "Editor",
        workspaceId: wsId, page: dest, editorRepoId: selectedRepoId(), editorSessionId: editorSessionId() };
    }

    if (dest === "settings" || dest === "workspace-settings") {
      const section = settingsSection();
      const target = dest === "workspace-settings" ? settingsWorkspace()?.summary : undefined;
      return {
        key: `${dest}:${target?.workspaceId ?? ""}:${section}`,
        label: `${target?.name ?? "Settings"} · ${section}`,
        workspaceId: target?.workspaceId,
        page: dest,
        settingsSection: section,
      };
    }

    return {
      key: `${dest}:${wsId}`,
      label: dest,
      workspaceId: wsId || undefined,
      page: dest,
    };
  });

  effect(() => {
    const loc = currentJumpLocation();
    if (!loc) return;
    pushJumpLocation(loc, {
      replaceIfSamePrefix: (current) => (
        current.page === "sessions"
        && loc.page === "sessions"
        && current.workspaceId === loc.workspaceId
        && current.entryId === loc.entryId
        && current.tool === loc.tool
        && current.diffMode === loc.diffMode
        && current.diffAttemptId === loc.diffAttemptId
        && !current.conversationId
        && Boolean(loc.conversationId)
      ),
    });
  });

  let jumpRestoreGen = 0;
  const restoreJumpLocation = async (loc: JumplistLocation | null) => {
    if (!loc) return;
    const myGen = ++jumpRestoreGen;
    const release = beginJumpRestore();
    try {
      let settingsJump: WorkspaceDto | null = null;
      if (loc.workspaceId && loc.workspaceId !== activeWorkspaceIdRef) {
        const targetWs = await WorkspaceHost.get(loc.workspaceId).catch(() => null);
        if (disposed || myGen !== jumpRestoreGen) return;
        if (loc.page === "workspace-settings") {
          if (!targetWs) return;
          settingsJump = targetWs;
        } else if (targetWs) {
          activeJumpOpenWorkspace = true;
          try {
            await openWorkspace(loc.workspaceId, targetWs);
          } finally {
            activeJumpOpenWorkspace = false;
          }
        }
      }
      const checkoutSession = loc.page === "editor" && loc.editorSessionId && loc.workspaceId
        ? await WorkspaceHost.getSession({ workspaceId: loc.workspaceId, sessionId: loc.editorSessionId }).catch(() => undefined) : undefined;
      if (disposed || myGen !== jumpRestoreGen) return;
      batch(() => {
        headerDialog.set(undefined);
        const targetPage = loc.page as Page;
        if (targetPage !== "settings" && targetPage !== "workspace-settings") settingsPage.set(undefined);
        if (targetPage === "sessions") {
          const leavingTool = Boolean(tool());
          if (loc.entryId) {
            sessionDraft.set(null);
            selectedEntryId.set(loc.entryId);
          }
          activeSessionThreadId.set(loc.conversationId ?? "");
          tool.set(loc.tool);
          toolInitialRepoId.set(loc.toolRepoId);
          diffInitialMode.set(loc.diffMode as DiffModeOption["id"] | undefined);
          diffInitialAttemptId.set(loc.diffAttemptId);
          page.set("sessions");
          if (leavingTool && !loc.tool) {
            queueMicrotask(() => {
              if (page() === "sessions" && !tool()) setActivePane("center");
            });
          }
        } else if (targetPage === "tasks") {
          selectedTaskId.set(loc.entryId ?? "");
          navigate("tasks");
        } else if (targetPage === "pull-requests") {
          const prId = loc.pullRequestId ?? "";
          prTarget.set({ pullRequestId: prId, nonce: ++prTargetNonce });
          activePrId.set(prId);
          page.set("pull-requests");
        } else if (targetPage === "artifacts") {
          if (loc.artifactId) {
            openArtifact(loc.workspaceId ?? artifactWorkspaceId(), loc.artifactId, loc.artifactRev ?? 1);
          } else {
            selectedArtifact.set(null);
            artifactChatDraft.set(null);
            artifactOrigin.set(null);
            artifactOriginError.set(false);
            loadedArtifactMetadata.set(null);
          }
          page.set("artifacts");
        } else if (targetPage === "editor") {
          const repoId = loc.editorRepoId ?? null;
          const ready = checkoutSession?.repos.some((repo) => repo.workspaceRepoId === repoId && repo.checkoutPhase === "ready");
          selectWorkspaceRepo(repoId, ready ? checkoutSession : undefined);
          page.set("editor");
        } else if (targetPage === "wiki") {
          const slug = loc.wikiSlug ?? "";
          wikiTarget.set({ slug });
          activeWikiSlug.set(slug);
          page.set("wiki");
        } else if (targetPage === "settings" || targetPage === "workspace-settings") {
          resetSettingsTarget();
          if (settingsJump) settingsTarget.set(settingsJump);
          if (loc.settingsSection) {
            settingsSection.set(loc.settingsSection as SettingsSectionId);
          }
          settingsPage.set(targetPage);
        } else {
          tool.set(undefined);
          toolInitialRepoId.set(undefined);
          diffInitialMode.set(undefined);
          diffInitialAttemptId.set(undefined);
          page.set(targetPage);
        }
      });
      if (myGen === jumpRestoreGen && loc.page === "sessions" && loc.conversationId && activeWorkspaceIdRef) {
        const currentSession = activeSession();
        if (currentSession && `session:${currentSession.summary.sessionId}` === loc.entryId) {
          void loadConversationSnapshot(activeWorkspaceIdRef, loc.conversationId);
        }
      }
    } finally {
      release();
    }
  };

  const inspectorAvailable = computed(() => !!rightPaneSlot()?.available()
    || (page() === "artifacts" && !!artifactWorkspaceId() && hasArtifactSelection())
    || (isSessionSelected() && !!sessionInspectorWorkspaceId()));
  const rightOpen = computed(() => inspectorAvailable() && inspectorOpen());
  const rightSidebarToggle = () => {
    if (inspectorAvailable()) return () => { animateLayout("pane"); setInspectorOpen(!inspectorOpen()); };
  };

  const openWikiEntry = (slug: string) => batch(() => {
    wikiTarget.set({ slug });
    activeWikiSlug.set(slug);
    navigate("wiki");
  });

  const openGeneralChat = (profileId: string, conversationId: string) => batch(() => {
    generalChatTarget.set({
      profileId,
      conversationId,
      nonce: ++generalChatTargetNonce,
    });
    headerDialog.set(undefined);
    page.set("general-chats");
  });

  const paletteProfiles = computed(() => profiles().map(({ profileId, name }) => ({ profileId, name })));
  const paletteRepos = computed(() => Object.fromEntries(
    (activeWorkspace()?.repos ?? []).map((repo) => [repo.workspaceRepoId, repo.repoName]),
  ));
  const paletteGroups = (): PaletteGroup[] => {
    const workspaceId = artifactWorkspaceId();
    const currentSession = activeSession();

    const tabEntries: PaletteGroup["entries"] = [];
    if (workspaceId) {
      tabEntries.push(
        { id: "tab:sessions", title: "Sessions", detail: "Workspace sessions and agent threads", icon: "bubble", shortcut: keymap.label("mod+1"), keywords: ["tab", "chat", "chats", "threads"], open: () => navigate("sessions") },
        { id: "tab:tasks", title: "Tasks", detail: "Workspace tasks and checklists", icon: "checkCircle", shortcut: keymap.label("mod+2"), keywords: ["tab", "todo", "plan"], open: () => navigate("tasks") },
        { id: "tab:pull-requests", title: "Pull Requests", detail: "Workspace pull requests and reviews", icon: "branch", shortcut: keymap.label("mod+3"), keywords: ["tab", "pr", "prs", "review"], open: () => navigate("pull-requests") },
        { id: "tab:artifacts", title: "Artifacts", detail: "Workspace artifacts and previews", icon: "layers", shortcut: keymap.label("mod+4"), keywords: ["tab", "gallery"], open: () => navigate("artifacts") },
        { id: "tab:editor", title: "Editor", detail: "Browse repository mirrors and session checkouts", icon: "folder", shortcut: keymap.label("mod+5"), keywords: ["tab", "repos", "files", "code"], open: () => navigate("editor") },
      );
    }
    for (const dest of globalDestinations) {
      if (dest.id === "sessions" && workspaceId) continue;
      tabEntries.push({
        id: `global:${dest.id}`,
        title: `Open ${dest.label}`,
        detail: "description" in dest ? dest.description : dest.id === "settings" ? "App, provider, and keybinding preferences" : undefined,
        icon: dest.icon,
        shortcut: dest.id === "settings" ? keymap.label("mod+,") : undefined,
        keywords: ["tab", "global", dest.label.toLowerCase()],
        open: () => navigate(dest.id),
      });
    }
    if (workspaceId && workspacePage()) {
      tabEntries.push({
        id: "tab:workspace-settings",
        title: "Workspace Settings",
        detail: "Repositories, storage, and PR watch rules",
        icon: "settings",
        keywords: ["tab", "settings", "workspace"],
        open: () => navigate("workspace-settings"),
      });
    }

    const toolEntries: PaletteGroup["entries"] = [
      { id: "terminal", title: "Toggle Terminal", detail: "Checkout, workspace or global shell", icon: "terminal", shortcut: keymap.label(terminalShortcut), keywords: ["tool", "shell", "pty"], open: toggleTerminal },
      { id: "tool:inbox", title: "Toggle Inbox", detail: "Agent attention items and PR updates", icon: "inbox", shortcut: keymap.label("mod+shift+i"), keywords: ["tool", "notifications"], open: () => toggleHeaderDialog("inbox") },
      { id: "tool:usage", title: "Toggle Usage & Limits", detail: "Provider quotas and rate limits", icon: "barChart", shortcut: keymap.label("mod+shift+u"), keywords: ["tool", "quota"], open: () => toggleHeaderDialog("usage") },
    ];
    if (workspaceId && workspacePage()) {
      toolEntries.push(
        { id: "tool:quick-open", title: "Quick Open File", detail: "Jump to a file in the active workspace or session", icon: "file", shortcut: keymap.label(quickOpenShortcut), keywords: ["tool", "file", "open"], open: () => codeSearchMode.set("quick-open") },
        { id: "tool:code-search", title: "Search in Files", detail: "Full-text code search across workspace repos", icon: "search", shortcut: keymap.label(codeSearchShortcut), keywords: ["tool", "grep", "find"], open: () => codeSearchMode.set("search") },
      );
    }
    if (isSessionSelected() && currentSession) {
      toolEntries.push(
        { id: "diff", title: "Open Session Diff View", detail: "Against base · Uncommitted · Checkpoints", icon: "code", shortcut: keymap.label("mod+shift+d"), keywords: ["tool", "git", "changes"], open: () => selectTool("diff") },
        { id: "editor", title: "Open Session Editor", detail: "Edit session checkout files", icon: "file", shortcut: keymap.label("mod+shift+e"), keywords: ["tool", "code", "files"], open: () => selectTool("editor") },
        { id: "new-child", title: "New Child Thread", detail: "Spawn interactive scoped child thread", icon: "chip", keywords: ["tool", "subagent", "delegate"], open: () => createChildDialog.set({}) },
        { id: "start-review", title: "Start Independent Review", detail: "Fresh-context disposable snapshot review", icon: "shield", keywords: ["tool", "review"], open: () => startReviewDialog.set({}) },
      );
    }

    const groups: PaletteGroup[] = [
      { title: "Tabs & Views", kind: "destination", entries: tabEntries },
      {
        title: "Workspaces",
        kind: "destination",
        entries: workspaces().map((workspace) => ({
          id: `workspace:${workspace.workspaceId}`,
          title: workspace.name,
          detail: workspaceProfileName(workspace.workspaceId),
          icon: "grid",
          status: workspacePage() && workspace.workspaceId === activeWorkspaceIdRef
            ? { label: "Current", color: token("dev-link") }
            : undefined,
          keywords: ["workspace", "switch"],
          open: () => chooseWorkspace(workspace.workspaceId),
        })),
      },
      { title: "Tools", kind: "destination", entries: toolEntries },
    ];
    if (isSessionSelected() && currentSession) {
      const threadEntries: PaletteGroup["entries"] = [
        {
          id: `thread:${currentSession.mainConversationId}`,
          title: "Main Thread",
          detail: currentSession.summary.title,
          icon: "bubble",
          open: () => selectSessionConversation(currentSession.mainConversationId),
        },
        ...currentSession.childConversations.map((child) => ({
          id: `thread:${child.conversationId}`,
          title: `Child: ${child.title || "Untitled"}`,
          detail: child.activeAttemptStatus !== "unspecified" ? child.activeAttemptStatus : "idle",
          icon: "chip" as const,
          open: () => selectSessionConversation(child.conversationId),
        })),
        ...currentSession.reviewConversations.map((review) => {
          const sha = primaryReviewShortSha(review.pinnedRefsJson, currentSession.repos);
          return {
            id: `thread:${review.conversationId}`,
            title: review.title || "Independent Review",
            detail: sha ? `Review · ${sha}` : "Independent Review",
            icon: "shield" as const,
            open: () => selectSessionConversation(review.conversationId),
          };
        }),
      ];
      groups.push({ title: "Session Threads & Reviews", kind: "thread", entries: threadEntries });
    }
    groups.push({
      title: "Workspace Conversations",
      kind: "thread",
      entries: sidebarEntries().map((entry) => ({
        id: entry.id,
        title: entry.title,
        detail: "Session",
        icon: "bubble",
        open: () => chooseEntry(entry),
      })),
    });
    groups.push({
      title: "Workspace Artifacts",
      kind: "destination",
      entries: activeArtifacts().map((artifact) => ({
        id: `artifact:${artifact.artifactId}`,
        title: artifact.title,
        detail: [artifact.topic, artifactFormat(artifact.mimeType), `Revision ${artifact.latestRev}`].filter(Boolean).join(" · "),
        icon: "layers",
        open: () => openArtifact(workspaceId, artifact.artifactId, artifact.latestRev),
      })),
    });
    return groups;
  };

  const headerDialogBlur = () =>
    (!desktopAvailable && settingsPage()) || headerDialog() === "switcher" || headerDialog() === "keybindingsHelp" || terminalOpen()
      ? "blur(3px)"
      : undefined;

  const generalConversation = signal("");
  const reviewConversation = signal("");
  const visiblePr = signal("");
  const canRead = () => {
    if (lifecycle() !== "active" || headerDialog() || modalOpen()) return false;
    const win = windowState();
    return !desktopAvailable || !!(win?.focused && win.visible);
  };
  const focusedConversation = () => {
    if (page() === "general-chats") return generalConversation();
    if (page() === "pull-requests") return reviewConversation();
    return page() === "sessions" ? activeConversationId() : "";
  };
  const viewingPr = (item: InboxItemDto) => page() === "pull-requests" && !!visiblePr()
    && item.workspaceId === activeWorkspace()?.summary.workspaceId
    && item.sourceKind === "pull_request_update" && item.sourceId.split(":")[0] === visiblePr();
  agentActivity.setAlertFilter(item => canRead() && !!item.conversationId && item.conversationId === focusedConversation());
  inbox.setAlertFilter(item => canRead() && viewingPr(item));
  cleanup(() => {
    agentActivity.setAlertFilter(() => false);
    inbox.setAlertFilter(() => false);
  });

  const reading = new Set<string>();
  function markSeen(store: InboxStore, item: InboxItemDto) {
    if (reading.has(item.inboxItemId)) return;
    reading.add(item.inboxItemId);
    void store.markRead(item, true).catch(error => actionError.set(String(error)))
      .finally(() => reading.delete(item.inboxItemId));
  }
  effect(() => {
    if (!canRead() || page() !== "pull-requests") return;
    for (const item of inbox.items()) {
      if (!item.readAtMs && !item.resolvedAtMs && viewingPr(item)) markSeen(inbox, item);
    }
  });
  function unreadAttempt(conversationId: string) {
    const item = agentActivity.completions().get(conversationId);
    if (!item || item.readAtMs || item.resolvedAtMs || !canRead()
      || heldUnread()?.inboxItemId === item.inboxItemId) return;
    if (item.sessionId) {
      if (page() !== "sessions" || item.workspaceId !== activeWorkspace()?.summary.workspaceId ||
        selectedEntry()?.id !== `session:${item.sessionId}`) return;
    } else if (focusedConversation() !== conversationId) return;
    return item.sourceId;
  }
  function onResultSeen(conversationId: string, attemptId: string) {
    const item = agentActivity.completions().get(conversationId);
    if (item && unreadAttempt(conversationId) === attemptId) markSeen(agentActivity, item);
  }

  const updateArtifactDraft = (changes: Partial<Pick<ArtifactChatDraft, "prompt" | "selection" | "anchor">>) => {
    const ws = activeWorkspace();
    const location = selectedArtifact();
    if (!ws || !location || actionBusy()) return;
    actionError.set("");
    artifactChatDraft.update((draft) => ({
      workspaceId: ws.summary.workspaceId,
      profileId: ws.summary.profileId,
      selection: draft?.selection ?? defaultSessionSelection(ws),
      prompt: draft?.prompt ?? "",
      anchor: draft?.anchor ?? {
        kind: "artifact", artifact_id: location.artifactId, rev: location.rev,
        selection: { kind: "document", quote: selectedArtifactMetadata()?.title || location.artifactId },
      },
      ...changes,
      commandId: nextCommandId("artifact-session"),
    }));
  };

  // Keep the last section for each destination independent of the loaded workspace.
  let lastGeneral: "general-chats" | "wiki" = "general-chats";
  const lastSections = new Map<string, { page: Page; query: string }>();
  effect(() => {
    const current = page();
    if (current === "general-chats" || current === "wiki") {
      lastGeneral = current;
      if (current === "wiki") wikiMounted.set(true);
      else chatMounted.set(true);
    } else {
      const id = activeWorkspace()?.summary.workspaceId;
      if (id && id === activeWorkspaceIdRef) lastSections.set(id, { page: current, query: query() });
    }
  });

  const chooseWorkspace = (id: string) => {
    const section = lastSections.get(id);
    batch(() => {
      if (id !== activeWorkspace()?.summary.workspaceId) void openWorkspace(id);
      navigate(section?.page ?? "sessions");
      query.set(section?.query ?? "");
    });
  };

  const returnToSessionChat = () => batch(() => {
    setActivePane("center");
    tool.set(undefined);
    toolInitialRepoId.set(undefined);
    diffInitialMode.set(undefined);
    diffInitialAttemptId.set(undefined);
  });

  effect(() => {
    if (!sessionSurfaceOpen() || headerDialog() || settingsPage() || modalOpen() || isGlobalShortcutBlockedByScope()) return;
    if (navigationMode() !== "normal") return;
    return keymap.bind("escape", returnToSessionChat, { when: "notEditing" });
  });

  const controller = {
    selectedArtifactId, filteredSidebarEntries, repoTreeNodes, repoFileCursorKey, sidebarCursorId,
    sessionDraft, actionBusy, branchChoices, continuation, taskChoices, taskChoiceError, activeProfile,
    unreadAttempt, onResultSeen, inboxFocus, loadEarlierTimeline, openChatFile, openWikiEntry,
    openArtifact, tool, chatStartRequest, stackedHeader, floatingChatToolbarHeight, collapsedChatTitle,
    currentSelectionForConversation, draftModelSelection, executionOptionsByConv, newSessionOptions,
    workspaceArtifacts, activeWorkspace, profiles, actionError, providerLogin, draftAnchors, drafts,
    openPullRequest, stream, sendMessage, sendFirstSessionMessage, activeConversationId, warmCompaction,
    canRollover, coldWake, resumeFullContext, rolloverContext, modelSelections, convActions,
    retrySessionCheckouts, selectSessionConversation, returnToArtifactConversation, openCheckpointDiff,
    startReviewDialog, addressReview, createChildDialog, renameTarget, renameBusy, renameValue,
    submitRename, renameError, openRenameSession, openTask, sessionColumns, sessionSurfaceOpen,
    toggleHeaderDialog, openCommandPalette, workspacePage, codeSearchMode, settingsPage, focusSearch,
    restoreJumpLocation, attentionTargets, jumpAttention, navigate, settingsSection, hasConnection,
    workspaceMenuOpen, connection, isSessionSelected, activeSession, selectTool, toggleTerminal,
    orderedSessionThreadIds, stepSessionThread, selectSessionThreadByIndex, sidebarSlot, page,
    centerHeaderSlot, addPrWorkspace, openSessionDraft, createWorkspaceOpen, toggleSidebar,
    rightSidebarToggle, toggleZenMode, sidebarOpen, activeSidebarPane, returnToSessionChat,
    sessionDiffOpen, modalOpen, headerDialog, closeHeaderDialog, workspaceCommandOpen, artifactOrigin,
    artifactOriginError, artifactChatDraft, defaultSessionSelection, selectedArtifactMetadata,
    sendArtifactSession, inspectorDocked, columnTitleBar, setInspectorOpen, activeSessionThreadId,
    useOriginThread, updateArtifactDraft, artifactSession, activeSnapshot, artifactSessionTitle,
    artifactWorkspaceId, workspaces, chooseWorkspace, windowControlInset, selectedEntry,
    effectiveSidebarCursorId, sidebarStatusById, hasUncommittedChanges, bindMapRef, sidebarRowRefs,
    chooseEntry, unreadReadyEntryIds, sessionResults, toggleRead, toggleSessionPin, openSessionCleanup,
    sidebarGroups, toggleSessionGroup, query, showChatTitle, canvasWidth, compactHeader,
    sessionsHaveAttention, hasSidebarFilter, collapsedSearchGroups, artifactFilter, terminalOpen, usage,
    chatScreen, sidebarDay, inbox, agentActivity, workspaceName, props, openAgentConversation,
    activePrId, inspectorOpen, rightOpen, sessionMainSummary, selectedWorkspaceRepo, editorCheckout,
    editorBranch, editorSession, editorStore, repoExplorerKey, selectedRepoId, repoDirty,
    selectWorkspaceRepo, rightPaneSlot, showingOrigin, sessionInspectorWorkspaceId, hasSelectedSession,
    activeRepos, loadSession, checkoutSessionRepo, artifactVersion, taskRevision, runSubtask,
    updateSessionRepoBase, openPrBranchTool, sidebarDocked, backToSession, utilityWidth, hostUpdateVisible,
    hostRestartPending, restartHost, hostUpdateDismissed, wikiMounted, wikiScreen, closeSidebarDrawer,
    wikiTarget, wikiDrafts, activeWikiSlug, chatMounted, generalChatTarget, generalConversation,
    workspaceTabs, routedScreen, selectedTaskId, sidebarOverride, startTaskSession, openTaskSession,
    prSurface, prTarget, visiblePr, reviewConversation, hasEditorRepo, editorSessionId,
    hasArtifactSelection, selectedArtifact, loadedArtifactMetadata, attachArtifactSelection,
    toolInitialRepoId, diffInitialMode, diffInitialAttemptId, diffRefreshToken, connectionError,
    connectToHost, connecting, showStartupStatus, headerDialogBlur, focusRingInChatColumn,
    keepSessionChat, artifactListError, dataDir, reloadProfilesAndWorkspaces, activateWorkspaceState,
    conversationLoaded, currentGlobalDestination, terminalSelection, selectTerminal,
    settingsSearch, settingsCategories, settingsWorkspaces,
    settingsNavigationRows, settingsWorkspace, selectSettingsWorkspace, settingsLoadError,
    settingsNavRowRefs, chooseSettingsSection, settingsTarget, resetSettingsTarget, editorScope,
    refreshingRepos, repoPickerOpen, explorerActions, checkoutPickerOpen, editorSourceId, editorOptions,
    checkoutList, repoFolderExpansion, effectiveRepoFileCursorKey, repoFileRowRefs,
    artifactTopics, artifactCursorId, effectiveArtifactCursorId, artifactRowRefs,
    activeArtifacts, paletteGroups, paletteProfiles, paletteRepos, paletteInitialQuery, openGeneralChat,
    openEditorFile, refreshWorkspace, cleanupDialog, removeDeletedEntry,
    get lastGeneral() { return lastGeneral; },
    get sidebarScrollClipRef() { return sidebarScrollClipRef; },
    set sidebarScrollClipRef(value: ViewRef | undefined) { sidebarScrollClipRef = value; },
    get searchInput() { return searchInput; },
    set searchInput(value: InputRef | undefined) { searchInput = value; },
    get focusSearchOnMount() { return focusSearchOnMount; },
    set focusSearchOnMount(value: boolean) { focusSearchOnMount = value; },
    get saveRepoFile() { return saveRepoFile; },
    set saveRepoFile(value: (() => void) | undefined) { saveRepoFile = value; },
    get activeWorkspaceIdRef() { return activeWorkspaceIdRef; },
    get sidebarContainerRef() { return sidebarContainerRef; },
    set sidebarContainerRef(value: ViewRef | undefined) { sidebarContainerRef = value; },
    get prTargetNonce() { return prTargetNonce; },
    set prTargetNonce(value: number) { prTargetNonce = value; },
    get settingsNavigationRef() { return settingsNavigationRef; },
    set settingsNavigationRef(value: ViewRef | undefined) { settingsNavigationRef = value; },
  };
  bindWorkspacePanes(controller);
  return controller;
}
