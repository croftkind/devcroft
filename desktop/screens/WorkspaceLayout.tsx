import { resolveFileLink } from "./fileLinks";
import { SidebarSearch } from "./SidebarSearch";
import { activityBuckets, type SidebarEntry, sidebarSessionStatus, hasLiveCheckout, sidebarRowBase, sidebarRowTone, actionMenuClass, actionMenuItemClass, windowActionButtonClass, conversationTitle, SidebarConversationRow } from "./SidebarConversationRow";
import { createWorkspaceNavigation } from "./workspaceNavigation";
import { createSessionStore, type SessionDraftTask } from "./sessionStore";
import { createWorkspaceStore } from "./workspaceStore";
import { recordModelUse } from "./recentModels";
import { WorkspaceModelPicker } from "./WorkspaceModelPicker";
import { token, Scroll, Storage, View, batch, cleanup, computed, effect, host, keymap, lifecycle, openUrl, platform, signal, untracked, windowSize, type InputRef, type ViewRef } from "nsh";
import { Tooltip } from "../ui/Overlay";
import { animateLayout } from "../ui/motion";
import { PaneErrorBoundary } from "../ui/ErrorBoundary";
import { bindApplicationMenu } from "./workspace/applicationMenu";
import { Text, Input, appFontPreset, canDecreaseFontScale, canIncreaseFontScale, resetAppFontScale, stepAppFontScale } from "./fontScale";
import { applyContextUpdate, formatLocalClock } from "./providerUsage";
import {
  TURN_END_EVENTS,
  createConversationActions,
  createStreamingBuffers,
  parseEventPayload,
  parseTextDelta,
  parseThoughtDelta,
  parseToolCallEvent,
  payloadString,
} from "./conversationStream";
import { Button, Dialog, Menu, MenuButton, MenuItem, ResizablePanel, ResizablePanelGroup, Tab, Tabs, TitleBar } from "nsh/base";
import { Menu as DesktopMenu, Window as DesktopWindow, isAvailable as desktopAvailable, titleBar, windowState } from "nsh/desktop";
import {
  ContentHost,
  HostBridge,
  InboxHost,
  ThreadHost,
  WorkspaceHost,
  TaskHost,
  type SubtaskDto,
  type TaskDetailDto,
  type CheckoutRepoInputDto,
  type AgentSessionDto,
  type ArtifactBodyDto,
  type ArtifactRevisionDto,
  type ArtifactSummaryDto,
  type ConnectionDto,
  type ConversationSnapshotDto,
  type ConversationSummaryDto,
  type DataDirectoryInfoDto,
  type EventEnvelopeDto,
  type EventSubscription,
  type InboxItemDto,
  type ProfileDto,
  type SessionDto,
  type SessionSummaryDto,
  type WorkspaceDto,
  type WorkspaceRepoDto,
  type WorkspaceSummaryDto,
} from "devcroft/native";
import { AddPullRequestDialog } from "./AddPullRequestDialog";
import { createArtifactView, artifactFormat, type ArtifactLocation } from "./ArtifactView";
import { maxArtifactAnchors, type ArtifactAnchor, type MessageAnchor } from "./artifactAnchors";
import { CreateChildThreadDialog } from "./CreateChildThreadDialog";
import { CreateWorkspaceDialog } from "./CreateWorkspaceDialog";
import { createGeneralChatsView, type GeneralChatTarget } from "./GeneralChatsView";
import { OnboardingView } from "./OnboardingView";
import { createEditorStore, bufferKeyFor, repoKeyFor } from "./editorStore";
import { EditorFileList } from "./EditorFileList";
import { buildFileTree, createFolderExpansion, flattenFileTree } from "./FileTree";
import { createInboxStore, type InboxStore } from "./inboxStore";
import type { NotificationCenter } from "./notificationCenter";
import {
  formatRelativeTime,
  nextCommandId,
  shortSha,
  workspaceAccentColor,
  workspaceInitials,
} from "./hostUtils";
import { createWorkspaceSettingsDrafts } from "./workspaceSettingsDrafts";
import { Button as SettingsButton } from "../ui";
import { preferredExternalEditor } from "./editorPreference";
import { createSharedEditor } from "./SharedEditor";
import {
  SettingsView,
  globalSettingsSectionMeta,
  workspaceSettingsSectionMeta,
  type SettingsSectionId,
} from "./SettingsView";
import { StartReviewDialog } from "./StartReviewDialog";
import { createPrTabState, createPullRequestView, type PullRequestTarget } from "./PullRequestView";
import { ConversationCleanupDialog, type CleanupTarget } from "./ConversationCleanupDialog";
import { createSessionDiff, type DiffModeOption } from "./SessionDiff";
import type { FileExcerpt } from "./FileEditor";
import { CheckoutFiles } from "./CheckoutFiles";
import { checkoutOptions } from "./checkoutOptions";
import {
  hasBackgroundWork,
  buildAddressReviewPrompt,
  extractFullReviewFindings,
  primaryReviewShortSha,
} from "./threadUiHelpers";
import { WorkspaceConversation, type AddressReviewRequest } from "./WorkspaceConversation";
import { WorkspaceInbox } from "./WorkspaceInbox";
import { SessionInspector, type SessionTool } from "./SessionInspector";
import {
  defaultSelectionForInstances,
  effortToWire,
  findModelOption,
  modelsForInstance,
  prefetchModelsForProfiles,
  reloadModelCatalog,
  reconcileSelectionForInstances,
  defaultExecutionOptionsForInstance,
  serializeTurnExecutionOptions,
  type ThreadModelSelection,
  type TurnExecutionOptions,
} from "./workspaceModels";
import { createWikiView, type WikiPageDraft, type WikiTarget } from "./WikiView";
import { CommandPalette, commandPaletteShortcut, type PaletteGroup } from "./navigation/CommandPalette";
import { KeybindingsHelpModal } from "./navigation/KeybindingsHelpModal";
import { NavigationStatusBar } from "./navigation/NavigationStatusBar";
import { PaneFocusRing } from "./navigation/PaneFocusRing";
import { createActionRegistry } from "./navigation/actionRegistry";
import { mountKeymapEngine, type PaneShortcut } from "./navigation/keymapEngine";
import {
  activePane,
  beginJumpRestore,
  clearActiveDiffVisual,
  isGlobalShortcutBlockedByScope,
  isRecordingShortcut,
  jumpAlternate,
  jumpBack,
  jumpForward,
  keybindingsHelpShortcut,
  navigationMode,
  navigationPreset,
  pushJumpLocation,
  registerNormalFocusSink,
  registerShortcutScope,
  setActivePane,
  showToast,
  terminalShortcut,
  type JumplistLocation,
  type PaneId,
} from "./navigation/navigationStore";
import {
  focusPane,
  getActivePaneController,
  getPaneController,
  getPaneCursor,
  isPaneFocused,
  registerPane,
  setPaneCursor,
} from "./navigation/paneRegistry";
import {
  CodeSearchDialog,
  codeSearchShortcut,
  quickOpenShortcut,
  type CodeSearchMode,
} from "./CodeSearchDialog";
import { WorkspaceSwitcher } from "./WorkspaceSwitcher";
import { createTaskTabState, createTasksView } from "./TasksView";
import { createUsageStore } from "./usageStore";
import { UsageLimitsPopover } from "./UsageLimitsPopover";
import { ProviderLoginDialog, type ProviderLoginTarget } from "./ProviderLoginDialog";
import { TerminalDrawer, type TerminalSelection } from "./TerminalDrawer";
import {
  Icon,
  IconButton,
  WorkspaceMark,
  INSPECTOR_MIN_WIDTH, INSPECTOR_MAX_WIDTH, appInspectorWidth,
  SIDEBAR_MAX_WIDTH,
  SIDEBAR_MIN_WIDTH,
  Spinner,
  appSidebarWidth,
  centerPaneSurfaceClass,
  floatingWorkspaceMarginClass,
  chromePaneSurfaceClass,
  glassControlClass,
  glassControlStyle,
  glassPillClass,
  glassPopupClass,
  glassStyle,
  headerIconButtonClass,
  headerPillButtonClass,
  isWindowInactive,
  overlayPaneGlassStyle,
  popupMacosProps,
  rightPaneSurfaceClass,
  rootWindowSurfaceClass,
  segmentedToolbarClass,
  setAppSidebarWidth,
  paneGlassStyle, paneMacosProps,
  sidebarResizeHandleClass,

  toolbarButtonClass,
  workspaceSurfaceClass,
  type RightPaneSlot,
  type WorkspaceScreen,
} from "./workspaceUI";

import { globalDestinations, type Page } from "./workspaceNavigation";
type HeaderDialog = "switcher" | "inbox" | "usage" | "keybindingsHelp";
const timelinePageSize = 100;
const draftComposerId = "new-session";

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

export function WorkspaceLayout(props: WorkspaceLayoutProps = {}) {
  const { connection, hostReady, connectionError, connecting, hostUpdateDismissed, hostRestartPending, dataDir, profiles, usage, workspaces, providerLogin, activeWorkspace } = createWorkspaceStore();

  const { page, settingsPage, generalChatTarget, prTarget, activePrId, wikiTarget, activeWikiSlug, chatMounted, wikiMounted, wikiDrafts, settingsSection, selectedEntryId } = createWorkspaceNavigation();
  let generalChatTargetNonce = 0;
  let prTargetNonce = 0;
  const lastWorkspaceStorageKey = "devcroft.ui.lastWorkspaceId";
  const lastRepoStorageKey = "devcroft.ui.lastRepoByWorkspace";
  const lastRepoByWorkspace = signal<Record<string, string>>({});
  const lastRepoLoaded = signal(false);
  let repoRestoredForWs = "";
  const selectedRepoId = signal<string | null>(null);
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
  // The usage and inbox counters can widen as live data arrives. Reserve equal
  // space on either side to keep navigation centered without obscuring actions.
  const utilityWidth = signal(150);
  const windowControlInset = () => Math.max(titleBar().left,
    platform.os === "macos" && windowState()?.mode !== "fullScreen" ? 84 : 0);
  const headerSpace = computed(() => {
    const windowControls = sidebarOpen() && sidebarDocked() ? 0 : windowControlInset();
    return canvasWidth() - windowControls - titleBar().right - 36 - 2 * Math.max(154, utilityWidth());
  });
  const compactHeader = computed(() => headerSpace() < 300);
  const stackedHeader = computed(() => headerSpace() < 156);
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
    page() === "artifacts" || headerDialog() === "switcher",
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
  const showChatTitlePill = computed(() =>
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
      const latest = loaded ?? await ThreadHost.getConversation({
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
    const earlier = await ThreadHost.getConversation({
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
    if (env.seq > lastEventSeq) {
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

    if (env.kind === "thought_delta") {
      const delta = parseThoughtDelta(payload);
      if (delta) {
        stream.pushThoughtDelta(delta.conversationId, delta.text, delta.timestampMs);
      }
      return;
    }

    if (env.kind === "text_delta") {
      const delta = parseTextDelta(payload);
      if (delta) {
        stream.pushTextDelta(delta.conversationId, delta.text, delta.timestampMs);
      }
      return;
    }

    if (env.kind === "tool_call") {
      const toolEvent = parseToolCallEvent(payload);
      if (toolEvent) {
        stream.applyToolCall(toolEvent);
      }
      return;
    }

    if (TURN_END_EVENTS.has(env.kind) && eventConvId) stream.clearConversation(eventConvId);

    if (env.kind.startsWith("task_") || (page() === "tasks" && /^(session_|attempt_|pull_request_|artifact_)/.test(env.kind))) {
      taskRevision.update((version) => version + 1);
    }
    if (env.kind === "artifact_published" || env.kind === "artifact_archived" || env.kind === "session_archived"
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
    stream.dispose();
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
      const snapshot = await ThreadHost.getConversation({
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
      ThreadHost.getConversation({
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

  const addressReviewInMain = async (req: AddressReviewRequest) => {
    const ws = activeWorkspace();
    const t = activeSession();
    if (!ws || !t || !t.mainConversationId) return;
    const wsId = ws.summary.workspaceId;
    const sessionId = t.summary.sessionId;
    const mainId = t.mainConversationId;

    let findings = req.fullFindings;
    if (findings === undefined) {
      if (req.reviewConversationId) {
        try {
          const reviewSnap = await ThreadHost.getConversation({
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
          : ThreadHost.getConversation({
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

  type BranchChoice = { label: string; spec: CheckoutRepoInputDto };
  const branchChoices = signal<BranchChoice[]>([]);
  const continuation = signal<BranchChoice | undefined>(undefined);
  const openSessionDraft = (task?: SessionDraftTask, initialPrompt?: string, detail?: TaskDetailDto, startTaskId?: string) => {
    const workspace = activeWorkspace();
    if (!workspace || actionBusy()) return;
    const workspaceId = workspace.summary.workspaceId;
    const focus = ++draftFocus;
    inboxNavigationGen += 1;
    sessionGen += 1;
    convGen += 1;
    enqueueReceipts.delete(draftComposerId);
    batch(() => {
      sessionDraft.set({ focus, tasks: task ? [task] : [], startTaskId });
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
      modelSelections.update((all) => ({ ...all, [draftComposerId]: defaultSessionSelection(workspace) }));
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
        anchorsJson: JSON.stringify(anchors),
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
      if (stillSelected()) {
        const conversationId = session.mainConversationId;
        workspaceRefreshGen += 1;
        batch(() => {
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
        });
        await loadConversationSnapshot(workspaceId, conversationId);
      } else if (sessionDraft() && enqueueReceipts.get(draftComposerId)?.commandId === commandId) {
        // The user switched tabs while sending. Retire only the submitted draft.
        sessionDraft.set(null);
      }
      void refreshWorkspace(workspaceId);
    } catch (error) {
      const message = String(error);
      if (!disposed && stillSelected()) actionError.set(message);
    } finally {
      if (!disposed) actionBusy.set(false);
    }
  };

  const newSessionOptions = (selection: ThreadModelSelection): TurnExecutionOptions => {
    const instance = activeProfile()?.providerInstances.find((item) => item.providerInstanceId === selection.providerInstanceId);
    return { ...defaultExecutionOptionsForInstance(instance), approvalPolicy: "never" };
  };

  const sendFirstSessionMessage = (text: string) => {
    const draft = sessionDraft();
    const selection = draftModelSelection();
    if (!draft || actionBusy() || !selection.providerInstanceId) return;
    const options = executionOptionsByConv()[draftComposerId] ?? newSessionOptions(selection);
    const optionsJson = serializeTurnExecutionOptions(options);
    const anchors = draftAnchors()[draftComposerId] ?? [];
    const taskIds = draft.tasks.map((task) => task.taskId);
    const key = JSON.stringify([draft.focus, selection, text, taskIds, anchors, optionsJson, continuation()?.spec]);
    let receipt = enqueueReceipts.get(draftComposerId);
    if (receipt?.key !== key) {
      receipt = { key, commandId: nextCommandId("create-session") };
      enqueueReceipts.set(draftComposerId, receipt);
    }
    return createSessionFromPrompt(receipt.commandId, text, selection, taskIds, anchors, options,
      () => sessionDraft()?.focus === draft.focus && page() === "sessions", draft.startTaskId, continuation()?.spec);
  };

  const startTaskSession = (task: SessionDraftTask, prompt: string) => {
    openSessionDraft(task, prompt, undefined, task.taskId);
  };

  const sendArtifactSession = (draft: ArtifactChatDraft) => {
    const workspace = activeWorkspace();
    if (!workspace || actionBusy() || workspace.summary.workspaceId !== draft.workspaceId
      || workspace.summary.profileId !== draft.profileId || !draft.prompt.trim() || !draft.selection.providerInstanceId) return;
    return createSessionFromPrompt(draft.commandId, draft.prompt.trim(), draft.selection, [], [draft.anchor],
      newSessionOptions(draft.selection),
      () => artifactChatDraft()?.commandId === draft.commandId && page() === "artifacts");
  };

  const DraftTaskPicker = () => (
    <View class="flex-row flex-wrap items-center gap-1.5 border-b border-dev-divider px-4 py-2">
      {(sessionDraft()?.tasks ?? []).map((task) => (
        <Button
          accessibilityLabel={`Remove task #${task.taskNumber}`}
          disabled={actionBusy()}
          class={toolbarButtonClass}
          onPress={() => batch(() => {
            if (sessionDraft()?.tasks[0]?.taskId === task.taskId) {
              branchChoices.set([]);
              continuation.set(undefined);
            }
            sessionDraft.update((draft) => draft && ({
              ...draft, tasks: draft.tasks.filter((entry) => entry.taskId !== task.taskId),
              startTaskId: draft.startTaskId === task.taskId ? undefined : draft.startTaskId,
            }));
          })}
        >
          <Text class="text-[11px] text-dev-link">#{task.taskNumber} {task.title}</Text>
          <Icon name="close" size={9} />
        </Button>
      ))}
      <MenuButton
        accessibilityLabel="Attach Task"
        class={toolbarButtonClass}
        disabled={actionBusy() || taskChoices().every((task) => sessionDraft()?.tasks.some((entry) => entry.taskId === task.taskId))}
        items={taskChoices().filter((task) => !sessionDraft()?.tasks.some((entry) => entry.taskId === task.taskId))
          .map((task) => ({ id: task.taskId, label: `#${task.taskNumber} ${task.title}` }))}
        onSelect={({ id }) => {
          const task = taskChoices().find((entry) => entry.taskId === id);
          if (task) sessionDraft.update((draft) => draft && ({ ...draft, tasks: [...draft.tasks, task] }));
        }}
      >
        <Icon name="plus" size={10} />
        <Text class="text-[11px] text-dev-secondary">Attach task</Text>
      </MenuButton>
      {branchChoices().length > 0 && (
        <MenuButton accessibilityLabel="Continue existing branch" class={toolbarButtonClass} disabled={actionBusy()}
          items={[{ id: "fresh", label: "New branch" }, ...branchChoices().map((choice, index) => ({ id: String(index), label: choice.label }))]}
          onSelect={({ id }) => continuation.set(id === "fresh" ? undefined : branchChoices()[Number(id)])}>
          <Icon name="branch" size={10} />
          <Text class="text-[11px] text-dev-secondary">{continuation()?.label ?? "New branch · Continue existing branch…"}</Text>
        </MenuButton>
      )}
      {taskChoiceError() && <Text role="alert" class="text-[11px] text-dev-error">{taskChoiceError()}</Text>}
    </View>
  );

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
    const anchorsJson = JSON.stringify(anchors);
    const initialDraft = drafts()[convId];
    if (automatic) {
      await ThreadHost.rolloverConversationContext({ workspaceId: wsId, conversationId: convId });
      if (!isConversationStillSelected(wsId, convId)) return;
      // Don't repeat a successful handoff if enqueue fails and the user retries.
      await loadConversationSnapshot(wsId, convId);
      if (!isConversationStillSelected(wsId, convId)) return;
    }
    const key = JSON.stringify([wsId, providerId, sel.model, effort, optionsJson, text, anchorsJson]);
    let receipt = enqueueReceipts.get(convId);
    if (receipt?.key !== key) {
      receipt = { key, commandId: nextCommandId("enqueue") };
      enqueueReceipts.set(convId, receipt);
    }
    await ThreadHost.enqueueWork({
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
    }
    );
    recordModelUse(inst, sel);
    rememberModel(wsId, sel);
    enqueueReceipts.delete(convId);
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

  const checkoutSessionRepo = async (repoId: string, session = activeSession(), branchName = "") => {
    if (!session) return;
    const { workspaceId, sessionId } = session.summary;
    const updated = await WorkspaceHost.checkoutSessionRepos({
      workspaceId,
      sessionId,
      repos: [{ workspaceRepoId: repoId, baseRef: "", branchName }],
    }
    );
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
  const filteredSidebarArtifacts = computed(() =>
    activeArtifacts().filter((artifact) =>
      (artifactFilter() === "all" || artifact.mimeType === artifactFilter() || (artifactFilter() === "image" && artifact.mimeType.startsWith("image/"))) && filterText(`${artifact.title} ${artifactFormat(artifact.mimeType)}`),
    ),
  );
  const effectiveArtifactCursorId = computed(() => {
    const list = filteredSidebarArtifacts();
    const cur = artifactCursorId();
    if (cur && list.some((a) => a.artifactId === cur)) return cur;
    const sel = selectedArtifactId();
    if (sel && list.some((a) => a.artifactId === sel)) return sel;
    return list[0]?.artifactId ?? "";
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

  const settingsNavigationRows = () => [
    ...globalSettingsSectionMeta.map(({ id }) => ({ key: id, select: () => chooseSettingsSection(id) })),
    ...workspaces().map(({ workspaceId }) => ({ key: workspaceId, select: () => void selectSettingsWorkspace(workspaceId) })),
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
  const revealSidebarRow = (map: Map<string, ViewRef>, key: string) => {
    map.get(key)?.reveal({ vertical: "nearest", animated: false });
  };

  // Clear any active diff visual-line selection whenever the user navigates (e.g. by pointer click)
  // so stale visual state from a previous session/conversation/surface does not persist.
  let lastNavContextKey = "";
  effect(() => {
    const key = [
      settingsPage() ?? page(),
      activeWorkspace()?.summary.workspaceId ?? "",
      selectedEntry()?.id ?? "",
      selectedTaskId(),
      activeConversationId(),
      tool() ?? "",
      prSurface() ? "1" : "0",
      selectedArtifactId() ?? "",
      settingsSection(),
      sidebarOpen() ? "1" : "0",
      inspectorOpen() ? "1" : "0",
      `${windowSize().width}x${windowSize().height}`,
    ].join("|");
    if (lastNavContextKey && lastNavContextKey !== key) {
      untracked(() => {
        clearActiveDiffVisual();
      });
    }
    lastNavContextKey = key;
  });

  effect(() => {
    if (!settingsPage()) return;
    setActivePane("settings-nav");
    return registerPane({
      id: "settings-nav",
      isVisible: () => !!settingsPage(),
      focusTarget: () => settingsNavigationRef,
      move: (delta) => {
        const rows = settingsNavigationRows();
        const key = settingsPage() === "settings" ? settingsSection() : settingsWorkspace()?.summary.workspaceId;
        const index = rows.findIndex((row) => row.key === key);
        const next = rows[Math.max(0, Math.min(rows.length - 1, index + delta))];
        next.select();
        revealSidebarRow(settingsNavRowRefs, next.key);
      },
      top: () => {
        const first = settingsNavigationRows()[0];
        first.select();
        revealSidebarRow(settingsNavRowRefs, first.key);
      },
      bottom: () => {
        const rows = settingsNavigationRows();
        const last = rows[rows.length - 1];
        last.select();
        revealSidebarRow(settingsNavRowRefs, last.key);
      },
      activate: () => focusPane("settings-body"),
    });
  });

  effect(() => {
    const dest = page();
    if (!sidebarOpen() || settingsPage() || sessionSurfaceOpen()) return;

    if (dest === "sessions" || dest === "artifacts" || dest === "editor") {
      const sessionAtCursor = () => page() === "sessions"
        ? filteredSidebarEntries().find((entry) => entry.id === effectiveSidebarCursorId())
        : undefined;
      const hasSessionAtCursor = () => Boolean(sessionAtCursor());
      return registerPane({
        id: "sidebar",
        isVisible: () => sidebarOpen() && !prSurface() && (page() === "sessions" || page() === "artifacts" || page() === "editor"),
        focusTarget: () => sidebarContainerRef,
        move: (delta) => {
          if (page() === "editor") {
            const nodes = repoTreeNodes();
            if (!nodes.length) return;
            const cur = effectiveRepoFileCursorKey();
            const idx = Math.max(0, nodes.findIndex((node) => node.key === cur));
            const next = nodes[Math.max(0, Math.min(nodes.length - 1, idx + delta))];
            if (next) {
              repoFileCursorKey.set(next.key);
              setPaneCursor("sidebar", next.key);
              revealSidebarRow(repoFileRowRefs, next.key);
            }
            return;
          }
          if (page() === "artifacts") {
            const list = filteredSidebarArtifacts();
            if (!list.length) return;
            const cur = effectiveArtifactCursorId();
            const idx = Math.max(0, list.findIndex((a) => a.artifactId === cur));
            const next = list[Math.max(0, Math.min(list.length - 1, idx + delta))];
            if (next) {
              artifactCursorId.set(next.artifactId);
              setPaneCursor("sidebar", `artifact:${next.artifactId}`);
              revealSidebarRow(artifactRowRefs, next.artifactId);
            }
            return;
          }
          const items = filteredSidebarEntries();
          if (!items.length) return;
          const cur = effectiveSidebarCursorId();
          const idx = Math.max(0, items.findIndex((e) => e.id === cur));
          const next = items[Math.max(0, Math.min(items.length - 1, idx + delta))];
          if (next) {
            sidebarCursorId.set(next.id);
            setPaneCursor("sidebar", next.id);
            revealSidebarRow(sidebarRowRefs, next.id);
          }
        },
        top: () => {
          if (page() === "editor") {
            const first = repoTreeNodes()[0];
            if (first) {
              repoFileCursorKey.set(first.key);
              setPaneCursor("sidebar", first.key);
              revealSidebarRow(repoFileRowRefs, first.key);
            }
            return;
          }
          if (page() === "artifacts") {
            const first = filteredSidebarArtifacts()[0];
            if (first) {
              artifactCursorId.set(first.artifactId);
              setPaneCursor("sidebar", `artifact:${first.artifactId}`);
              revealSidebarRow(artifactRowRefs, first.artifactId);
            }
            return;
          }
          const first = filteredSidebarEntries()[0];
          if (first) {
            sidebarCursorId.set(first.id);
            setPaneCursor("sidebar", first.id);
            revealSidebarRow(sidebarRowRefs, first.id);
          }
        },
        bottom: () => {
          if (page() === "editor") {
            const nodes = repoTreeNodes();
            const last = nodes[nodes.length - 1];
            if (last) {
              repoFileCursorKey.set(last.key);
              setPaneCursor("sidebar", last.key);
              revealSidebarRow(repoFileRowRefs, last.key);
            }
            return;
          }
          if (page() === "artifacts") {
            const list = filteredSidebarArtifacts();
            const last = list[list.length - 1];
            if (last) {
              artifactCursorId.set(last.artifactId);
              setPaneCursor("sidebar", `artifact:${last.artifactId}`);
              revealSidebarRow(artifactRowRefs, last.artifactId);
            }
            return;
          }
          const items = filteredSidebarEntries();
          const last = items[items.length - 1];
          if (last) {
            sidebarCursorId.set(last.id);
            setPaneCursor("sidebar", last.id);
            revealSidebarRow(sidebarRowRefs, last.id);
          }
        },
        collapse: () => {
          if (page() !== "editor") return false;
          const node = repoTreeNodes().find((entry) => entry.key === effectiveRepoFileCursorKey());
          if (node?.kind === "folder" && repoFolderExpansion.isOpen(node.path)) {
            repoFolderExpansion.toggle(node.path);
            return true;
          }
          return false;
        },
        expand: () => {
          if (page() !== "editor") return false;
          const node = repoTreeNodes().find((entry) => entry.key === effectiveRepoFileCursorKey());
          if (node?.kind === "folder" && !repoFolderExpansion.isOpen(node.path)) {
            repoFolderExpansion.toggle(node.path);
            return true;
          }
          return false;
        },
        activate: () => {
          if (page() === "editor") {
            const wsId = activeWorkspace()?.summary.workspaceId;
            const node = repoTreeNodes().find((entry) => entry.key === effectiveRepoFileCursorKey());
            if (!wsId || !node) return;
            if (node.kind === "folder") {
              repoFolderExpansion.toggle(node.path);
              return;
            }
            const targetRepoId = selectedWorkspaceRepo()?.workspaceRepoId ?? "";
            editorStore.openFile(editorScope(), wsId, editorSessionId(), targetRepoId, node.path);
            closeSidebarDrawer();
            focusPane("editor-code");
            return;
          }
          if (page() === "artifacts") {
            const wsId = artifactWorkspaceId();
            const list = filteredSidebarArtifacts();
            const target = list.find((a) => a.artifactId === effectiveArtifactCursorId()) ?? list[0];
            if (wsId && target) {
              openArtifact(wsId, target.artifactId, target.latestRev);
              setActivePane("center");
            }
            return;
          }
          const items = filteredSidebarEntries();
          const target = items.find((e) => e.id === effectiveSidebarCursorId()) ?? items[0];
          if (target) {
            chooseEntry(target);
            setActivePane("center");
          }
        },
        focusFilter: () => {
          focusSearch();
          return true;
        },
        itemShortcutLabels: { d: "Diff", R: "Rename", x: "Archive" },
        canItemAction: { d: hasSessionAtCursor, R: hasSessionAtCursor, x: hasSessionAtCursor },
        itemActions: {
          d: () => {
            const target = sessionAtCursor();
            if (!target) return false;
            if (selectedEntry()?.id !== target.id) {
              chooseEntry(target);
            }
            tool.set("diff");
            setActivePane("center");
            return true;
          },
          R: () => {
            const target = sessionAtCursor();
            if (!target) return false;
            openRenameSession(target.session);
            return true;
          },
          x: () => {
            const target = sessionAtCursor();
            if (!target) return false;
            openSessionCleanup(target.session, "archive");
            return true;
          },
        },
      });
    }
  });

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

  // --- Central Action Registry & Keymap Engine ---
  const actionRegistry = createActionRegistry();
  cleanup(
    actionRegistry.registerMany([
      {
        id: "palette.open",
        title: "Open Command Palette",
        subtitle: "Jump to workspaces, threads, PRs, wiki, or commands",
        category: "Search",
        icon: "command",
        keywords: ["switcher", "finder", "jump"],
        defaultShortcut: commandPaletteShortcut,
        run: () => toggleHeaderDialog("switcher"),
      },
      {
        id: "palette.commands",
        title: "Open Command Mode",
        subtitle: "Run any registered command (>)",
        category: "Search",
        icon: "command",
        keywords: ["commands", "palette", "action"],
        defaultShortcut: "mod+shift+p",
        run: () => openCommandPalette("> "),
      },
      {
        id: "palette.threads",
        title: "Switch Thread or Session",
        subtitle: "Filter sessions and threads (@)",
        category: "Navigation",
        icon: "bubble",
        run: () => openCommandPalette("@ "),
      },
      {
        id: "palette.prs",
        title: "Switch Pull Request",
        subtitle: "Filter workspace pull requests (#)",
        category: "Navigation",
        icon: "branch",
        when: () => Boolean(activeWorkspace()),
        run: () => openCommandPalette("# "),
      },
      {
        id: "palette.wiki",
        title: "Search Wiki Pages",
        subtitle: "Search Wiki FTS5 index (/)",
        category: "Search",
        icon: "book",
        run: () => openCommandPalette("/ "),
      },
      {
        id: "search.quickOpen",
        title: "Quick Open File",
        subtitle: "Jump to a file in the active workspace or session",
        category: "Search",
        icon: "file",
        defaultShortcut: quickOpenShortcut,
        when: () => workspacePage() && Boolean(activeWorkspace()),
        run: () => codeSearchMode.set("quick-open"),
      },
      {
        id: "search.code",
        title: "Search in Files",
        subtitle: "Full-text code search across workspace repos",
        category: "Search",
        icon: "search",
        defaultShortcut: codeSearchShortcut,
        when: () => workspacePage() && Boolean(activeWorkspace()),
        run: () => codeSearchMode.set("search"),
      },
      {
        id: "search.filterPane",
        title: "Filter in Active Pane",
        subtitle: "Focus sidebar search filter",
        category: "Search",
        icon: "search",
        defaultShortcut: "mod+f",
        neovimShortcut: "/",
        when: () => !settingsPage(),
        run: () => focusSearch(),
      },
      {
        id: "nav.back",
        title: "Jump Back",
        subtitle: "Previous location in global jumplist",
        category: "Navigation",
        icon: "arrowLeft",
        defaultShortcut: "mod+[",
        neovimShortcut: "ctrl+o",
        run: () => { void restoreJumpLocation(jumpBack()); },
      },
      {
        id: "nav.forward",
        title: "Jump Forward",
        subtitle: "Next location in global jumplist",
        category: "Navigation",
        icon: "right",
        defaultShortcut: "mod+]",
        neovimShortcut: "ctrl+i",
        run: () => { void restoreJumpLocation(jumpForward()); },
      },
      {
        id: "nav.alternate",
        title: "Jump to Alternate Location",
        subtitle: "Toggle between current and previous location",
        category: "Navigation",
        icon: "refresh",
        neovimShortcut: "ctrl+6",
        run: () => { void restoreJumpLocation(jumpAlternate()); },
      },
      {
        id: "attention.next",
        title: "Next Attention Item",
        subtitle: "Jump to next approval, question, blocker, or uncertain run",
        category: "Navigation",
        icon: "alert",
        keywords: ["approval", "blocker", "uncertain", "attention"],
        defaultShortcut: "mod+shift+a",
        neovimShortcut: "]a",
        when: () => attentionTargets().length > 0,
        run: () => { jumpAttention(1); },
      },
      {
        id: "attention.prev",
        title: "Previous Attention Item",
        subtitle: "Jump to previous approval, question, blocker, or uncertain run",
        category: "Navigation",
        icon: "alert",
        keywords: ["approval", "blocker", "uncertain", "attention"],
        neovimShortcut: "[a",
        when: () => attentionTargets().length > 0,
        run: () => { jumpAttention(-1); },
      },
      {
        id: "composer.focus",
        title: "Focus Composer",
        subtitle: "Enter INSERT mode in the conversation composer",
        category: "Navigation",
        icon: "edit",
        neovimShortcut: "i",
        run: () => {
          const ctrl = getActivePaneController();
          if (ctrl?.primaryInput?.() !== true) {
            getPaneController("center")?.primaryInput?.();
          }
        },
      },
      {
        id: "pane.nextSemantic",
        title: "Next Message Turn",
        category: "Navigation",
        icon: "bubble",
        neovimShortcut: "]m",
        run: () => { getActivePaneController()?.nextSemantic?.(); },
      },
      {
        id: "pane.prevSemantic",
        title: "Previous Message Turn",
        category: "Navigation",
        icon: "bubble",
        neovimShortcut: "[m",
        run: () => { getActivePaneController()?.prevSemantic?.(); },
      },
      {
        id: "pane.top",
        title: "Jump to Top",
        category: "Navigation",
        icon: "chevron",
        neovimShortcut: "gg",
        run: () => { getActivePaneController()?.top?.(); },
      },
      {
        id: "pane.collapse",
        title: "Collapse Section",
        category: "View",
        icon: "chevron",
        neovimShortcut: "zc",
        run: () => { getActivePaneController()?.collapse?.(); },
      },
      {
        id: "pane.expand",
        title: "Expand Section",
        category: "View",
        icon: "right",
        neovimShortcut: "zo",
        run: () => { getActivePaneController()?.expand?.(); },
      },
      {
        id: "pane.toggleFold",
        title: "Toggle Fold / File",
        category: "View",
        icon: "chevron",
        neovimShortcut: "za",
        when: () => Boolean(getActivePaneController()?.toggleFold),
        run: () => { getActivePaneController()?.toggleFold?.(); },
      },
      {
        id: "pane.nextChange",
        title: "Next Hunk / Change",
        category: "Navigation",
        icon: "code",
        neovimShortcut: "]c",
        when: () => Boolean(getActivePaneController()?.nextChange),
        run: () => { getActivePaneController()?.nextChange?.(); },
      },
      {
        id: "pane.prevChange",
        title: "Previous Hunk / Change",
        category: "Navigation",
        icon: "code",
        neovimShortcut: "[c",
        when: () => Boolean(getActivePaneController()?.prevChange),
        run: () => { getActivePaneController()?.prevChange?.(); },
      },
      {
        id: "pane.nextFile",
        title: "Next Changed File",
        category: "Navigation",
        icon: "file",
        neovimShortcut: "]f",
        when: () => Boolean(getActivePaneController()?.nextFile),
        run: () => { getActivePaneController()?.nextFile?.(); },
      },
      {
        id: "pane.prevFile",
        title: "Previous Changed File",
        category: "Navigation",
        icon: "file",
        neovimShortcut: "[f",
        when: () => Boolean(getActivePaneController()?.prevFile),
        run: () => { getActivePaneController()?.prevFile?.(); },
      },
      {
        id: "nav.sessions",
        defaultShortcut: "mod+1",
        title: "Go to Sessions",
        category: "Surface",
        icon: "checkCircle",
        run: () => navigate("sessions"),
      },
      {
        id: "nav.tasks",
        defaultShortcut: "mod+2",
        title: "Go to Tasks",
        category: "Surface",
        icon: "checkCircle",
        when: () => Boolean(activeWorkspace()),
        run: () => navigate("tasks"),
      },
      {
        id: "nav.editor",
        defaultShortcut: "mod+5",
        title: "Go to Editor",
        subtitle: "Workspace repositories & files",
        keywords: ["repositories", "repos", "files", "code", "editor"],
        category: "Surface",
        icon: "folder",
        when: () => Boolean(activeWorkspace()),
        run: () => navigate("editor"),
      },
      {
        id: "nav.artifacts",
        defaultShortcut: "mod+4",
        title: "Go to Workspace Artifacts",
        category: "Surface",
        icon: "layers",
        when: () => Boolean(activeWorkspace()),
        run: () => navigate("artifacts"),
      },
      {
        id: "nav.pullRequests",
        defaultShortcut: "mod+3",
        title: "Go to Pull Requests",
        category: "Surface",
        icon: "branch",
        when: () => Boolean(activeWorkspace()),
        run: () => navigate("pull-requests"),
      },
      {
        id: "nav.wiki",
        title: "Go to Wiki",
        category: "Surface",
        icon: "book",
        run: () => navigate("wiki"),
      },
      {
        id: "nav.generalChats",
        title: "Go to General Chats",
        category: "Surface",
        icon: "chat",
        run: () => navigate("general-chats"),
      },
      {
        id: "nav.settings",
        title: "Open Settings",
        category: "App",
        icon: "settings",
        defaultShortcut: "mod+,",
        run: () => navigate("settings"),
      },
      {
        id: "nav.settings.keybindings",
        title: "Open Keybindings Settings",
        subtitle: "Switch between Default and Neovim presets",
        category: "App",
        icon: "command",
        keywords: ["neovim", "vim", "preset", "shortcuts"],
        run: () => batch(() => {
          settingsSection.set("Keybindings");
          navigate("settings");
        }),
      },
      {
        id: "help.keybindings",
        title: "Keyboard Shortcuts",
        subtitle: "Show cheat sheet for the active keybinding preset",
        category: "App",
        icon: "command",
        keywords: ["help", "shortcuts", "keybindings", "cheat", "vim", "neovim"],
        defaultShortcut: keybindingsHelpShortcut,
        neovimShortcut: "?",
        run: () => toggleHeaderDialog("keybindingsHelp"),
      },
      {
        id: "nav.workspaceSettings",
        title: "Open Workspace Settings",
        category: "Workspace",
        icon: "settings",
        when: () => workspacePage() && Boolean(activeWorkspace()),
        run: () => navigate("workspace-settings"),
      },
      {
        id: "nav.workspaces",
        title: "Open Workspace Switcher",
        category: "Navigation",
        icon: "grid",
        defaultShortcut: "mod+shift+o",
        neovimShortcut: "w",
        when: hasConnection,
        run: () => workspaceMenuOpen.update((open) => !open),
      },
      {
        id: "nav.usage",
        title: "Toggle Usage and Limits",
        category: "Navigation",
        icon: "barChart",
        defaultShortcut: "mod+shift+u",
        neovimShortcut: "u",
        run: () => toggleHeaderDialog("usage"),
      },
      {
        id: "nav.inbox",
        defaultShortcut: "mod+shift+i",
        neovimShortcut: "m",
        title: "Toggle Inbox",
        category: "Navigation",
        icon: "inbox",
        when: () => Boolean(connection()),
        run: () => toggleHeaderDialog("inbox"),
      },
      {
        id: "session.diff",
        title: "Toggle Session Diff View",
        subtitle: "Against base · Uncommitted · Checkpoints",
        category: "Session",
        icon: "code",
        defaultShortcut: "mod+shift+d",
        when: () => isSessionSelected() && Boolean(activeSession()),
        run: () => selectTool("diff"),
      },
      {
        id: "session.editor",
        title: "Open Session Editor",
        subtitle: "Edit session checkout files",
        category: "Session",
        icon: "file",
        defaultShortcut: "mod+shift+e",
        when: () => isSessionSelected() && Boolean(activeSession()),
        run: () => selectTool("editor"),
      },
      {
        id: "workspace.terminal",
        title: "Toggle Workspace Terminal",
        subtitle: "Checkout, workspace or global shell",
        category: "Workspace",
        icon: "terminal",
        defaultShortcut: terminalShortcut,
        neovimShortcut: "t",
        run: () => toggleTerminal(),
      },
      {
        id: "session.thread.next",
        title: "Next Session Thread",
        category: "Thread",
        icon: "bubble",
        neovimShortcut: "]t",
        when: () => orderedSessionThreadIds().length > 1,
        run: () => stepSessionThread(1),
      },
      {
        id: "session.thread.prev",
        title: "Previous Session Thread",
        category: "Thread",
        icon: "bubble",
        neovimShortcut: "[t",
        when: () => orderedSessionThreadIds().length > 1,
        run: () => stepSessionThread(-1),
      },
      ...[1, 2, 3, 4, 5, 6, 7, 8, 9].map((idx) => ({
        id: `session.thread.${idx}`,
        title: idx === 1 ? "Switch to Main Thread (1)" : `Switch to Session Thread ${idx}`,
        category: "Thread" as const,
        icon: "bubble" as const,
        defaultShortcut: `mod+alt+${idx}`,
        when: () => orderedSessionThreadIds().length >= idx,
        run: () => selectSessionThreadByIndex(idx),
      })),
      {
        id: "create.session",
        title: "New Session",
        category: "Create",
        icon: "plus",
        defaultShortcut: "mod+n",
        when: () => Boolean(activeWorkspace()) || !workspacePage(),
        run: () => {
          if (!workspacePage()) sidebarSlot()?.create?.();
          else if (page() === "tasks") centerHeaderSlot()?.create?.();
          else if (page() === "pull-requests") addPrWorkspace.set(activeWorkspace());
          else openSessionDraft();
        },
      },
      {
        id: "create.childThread",
        title: "New Child Thread",
        subtitle: "Spawn interactive scoped child thread",
        category: "Create",
        icon: "chip",
        when: () => isSessionSelected() && Boolean(activeSession()),
        run: () => createChildDialog.set({}),
      },
      {
        id: "create.review",
        title: "Start Independent Review",
        subtitle: "Fresh-context disposable snapshot review",
        category: "Create",
        icon: "shield",
        when: () => isSessionSelected() && Boolean(activeSession()),
        run: () => startReviewDialog.set({}),
      },
      {
        id: "create.pr",
        title: "Add Pull Request",
        category: "Create",
        icon: "branch",
        when: () => Boolean(activeWorkspace()),
        run: () => addPrWorkspace.set(activeWorkspace()),
      },
      {
        id: "create.workspace",
        title: "New Workspace",
        category: "Create",
        icon: "grid",
        run: () => createWorkspaceOpen.set(true),
      },
      {
        id: "view.toggleSidebar",
        title: "Toggle Sidebar",
        category: "View",
        icon: "panelLeft",
        defaultShortcut: "mod+b",
        run: () => toggleSidebar(),
      },
      {
        id: "view.toggleInspector",
        title: "Toggle Inspector",
        category: "View",
        icon: "panelRight",
        defaultShortcut: "mod+\\",
        when: () => !!rightSidebarToggle(),
        run: () => { rightSidebarToggle()?.(); },
      },
      {
        id: "view.toggleZen",
        defaultShortcut: "mod+.",
        title: "Toggle Zen Mode",
        subtitle: "Hide or restore sidebar and inspector",
        category: "View",
        icon: "sliders",
        run: () => toggleZenMode(),
      },
      {
        id: "view.fontZoomIn",
        title: "Increase Font Size",
        category: "View",
        icon: "sliders",
        defaultShortcut: "mod+=",
        run: () => stepAppFontScale(1),
      },
      {
        id: "view.fontZoomOut",
        title: "Decrease Font Size",
        category: "View",
        icon: "sliders",
        defaultShortcut: "mod+-",
        run: () => stepAppFontScale(-1),
      },
      {
        id: "view.fontZoomReset",
        title: "Reset Font Size",
        category: "View",
        icon: "sliders",
        defaultShortcut: "mod+0",
        run: () => resetAppFontScale(),
      },
    ]),
  );

  const paneShortcuts = (): PaneShortcut[] => {
    if (settingsPage()) return [];
    const id = activePane();
    const pane = getPaneController(id);
    const actions: PaneShortcut[] = [];
    if (workspacePage() && sidebarOpen() && id === activeSidebarPane()) {
      const tabs = [
        ["c", "Sessions", "sessions"], ["t", "Tasks", "tasks"], ["p", "PRs", "pull-requests"],
        ["a", "Artifacts", "artifacts"], ["r", "Editor", "editor"],
      ] as const;
      for (const [key, label, destination] of tabs) {
        if (page() === destination && !sessionSurfaceOpen()) continue;
        actions.push({ key, label, run: () => {
          navigate(destination);
          setActivePane(activeSidebarPane() ?? "sidebar");
        } });
      }
      if (pane?.focusFilter) actions.push({ key: "s", label: "Search", run: pane.focusFilter });
      else if (sessionSurfaceOpen()) actions.push({ key: "s", label: "Search", run: () => actionRegistry.run("search.code") });
    } else if (page() === "sessions" && (id === "center" || id === "diff-body" || id === "editor-code")) {
      if (sessionSurfaceOpen()) actions.push({ key: "c", label: "Chat", run: () => {
        returnToSessionChat();
        setActivePane("center");
      } });
      if (!sessionDiffOpen() && actionRegistry.canRun("session.diff"))
        actions.push({ key: "d", label: "Diff", run: () => selectTool("diff") });
      if (actionRegistry.canRun("session.editor"))
        actions.push({ key: "e", label: "Editor", run: () => selectTool("editor") });
      if (pane?.openModelPicker) actions.push({ key: "M", label: "Model", run: pane.openModelPicker });
      if (!sessionDraft() && !actionBusy() && actionRegistry.canRun("create.session"))
        actions.push({ key: "n", label: "New session", run: () => openSessionDraft() });
    }
    return actions;
  };

  cleanup(
    mountKeymapEngine({
      paneShortcuts,
      registry: actionRegistry,
      isModalOpen: modalOpen,
      isSettingsOpen: () => !!settingsPage(),
      onCloseSettings: () => settingsPage.set(undefined),
      isGlobalSpace: () => !workspacePage(),
      activeHeaderDialog: () => headerDialog(),
      onCloseHeaderDialog: (dialog) => closeHeaderDialog(dialog as HeaderDialog),
      onCommandLine: () => workspaceCommandOpen.set(true),
    }),
  );

  effect(() => {
    if (!renameTarget()) return;
    const unbind = keymap.bind("escape", () => { if (!renameBusy()) renameTarget.set(null); }, { when: "always", overFocused: true });
    const unregScope = registerShortcutScope({
      id: "rename-session",
      shortcuts: () => ({
        left: !renameBusy() ? [{ key: "↵", label: "Rename" }] : [],
        right: !renameBusy() ? [{ key: "esc", label: "Cancel" }] : [],
      }),
    });
    return () => {
      unbind();
      unregScope();
    };
  });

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
        detail: `${artifactFormat(artifact.mimeType)} · Revision ${artifact.latestRev}`,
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

  const ConversationSurface = (props: {
    inactive?: boolean;
    workspaceId: string;
    snapshot?: ConversationSnapshotDto;
    session: SessionDto | null;
    sidePane?: boolean;
    inSessionTool?: boolean;
    focusRingInColumn?: boolean;
  }) => {
    const convId = () => props.snapshot?.summary.conversationId ?? draftComposerId;
    const profileInstances = () => activeProfile()?.providerInstances ?? [];
    const showTimelineTitle = () => !!props.session && !!props.snapshot && !props.sidePane;
    return (
      <WorkspaceConversation
        inactive={props.inactive}
        unreadAttemptId={unreadAttempt(convId())}
        onResultSeen={(attemptId) => onResultSeen(convId(), attemptId)}
        snapshot={props.snapshot}
        composerFocusRequest={!props.snapshot ? sessionDraft()?.focus : undefined}
        inboxFocus={inboxFocus()?.item.conversationId === convId() ? inboxFocus() : undefined}
        workspaceId={props.workspaceId}
        onLoadEarlier={() => props.snapshot ? loadEarlierTimeline(props.workspaceId, convId()) : Promise.resolve()}
        onOpenFile={(path) => openChatFile(props.session, path)}
        onOpenWiki={openWikiEntry}
        onOpenArtifactRevision={(id, rev) => openArtifact(props.workspaceId, id, rev, undefined, convId())}
        sidePane={props.sidePane}
        toolPane={props.inSessionTool ? tool() : undefined}
        focusRingInColumn={props.focusRingInColumn}
        startRequested={showTimelineTitle() && chatStartRequest() === convId()}
        onStartHandled={() => chatStartRequest.set(null)}
        timelineHeader={showTimelineTitle()
          ? <SessionTitle session={props.session!} />
          : undefined}
        toolbarInset={showTimelineTitle() && !stackedHeader() ? floatingChatToolbarHeight() : 0}
        onTimelineHeaderHiddenChange={showTimelineTitle()
          ? (hidden) => collapsedChatTitle.set(hidden ? convId() : null)
          : undefined}
        instances={profileInstances()}
        selection={props.snapshot ? currentSelectionForConversation(props.snapshot) : draftModelSelection()}
        executionOptions={executionOptionsByConv()[convId()] ?? (convId() === draftComposerId ? newSessionOptions(draftModelSelection()) : undefined)}
        onExecutionOptionsChange={(next) =>
          executionOptionsByConv.update((current) => ({ ...current, [convId()]: next }))}
        artifacts={workspaceArtifacts()?.entries ?? []}
        onLoadMentionFiles={async (query = "") => {
          const ws = activeWorkspace();
          if (!ws) return { files: [], truncated: false };
          const sessionId = props.snapshot?.summary.sessionId || "";
          const checkedOut = new Set(props.session?.repos.filter((repo) => repo.checkoutPhase === "ready").map((repo) => repo.workspaceRepoId));
          const trimmedQuery = query.trim();
          const activeRepos = ws.repos.filter((r) => !r.removedAtMs);
          const perRepo = await Promise.all(
            activeRepos.map(async (repo) => {
              let repoQuery = trimmedQuery;
              if (trimmedQuery) {
                const repoPrefixHead = `${repo.repoName.toLowerCase()}/`;
                if (trimmedQuery.toLowerCase() === repo.repoName.toLowerCase()) {
                  repoQuery = "";
                } else if (trimmedQuery.toLowerCase().startsWith(repoPrefixHead)) {
                  repoQuery = trimmedQuery.slice(repoPrefixHead.length);
                }
              }
              try {
                const res = await ContentHost.listFiles({
                  workspaceId: ws.summary.workspaceId,
                  scope: checkedOut.has(repo.workspaceRepoId) ? "session_repo" : "workspace_root",
                  sessionId: checkedOut.has(repo.workspaceRepoId) ? sessionId : "",
                  workspaceRepoId: repo.workspaceRepoId,
                  relPrefix: "",
                  maxEntries: 5000,
                  query: repoQuery,
                }
                );
                const files: string[] = [];
                for (const entry of res.entries) {
                  if (!entry.isDir) {
                    files.push(`${repo.repoName}/${entry.relPath}`);
                  }
                }
                return { files, truncated: res.truncated };
              } catch {
                // Ignore repo listing errors during autocomplete.
                return { files: [] as string[], truncated: false };
              }
            }),
          );
          const results: string[] = [];
          let anyTruncated = false;
          for (const part of perRepo) {
            if (part.truncated) anyTruncated = true;
            for (const file of part.files) results.push(file);
          }
          return { files: results, truncated: anyTruncated };
        }}
        onOpenProviderLogin={() => {
          const ws = activeWorkspace();
          const snap = props.snapshot;
          if (!ws) return;
          const sel = snap ? currentSelectionForConversation(snap) : draftModelSelection();
          const profile = profiles().find((item) => item.profileId === ws.summary.profileId);
          const instance = profile?.providerInstances.find((item) => item.providerInstanceId === sel.providerInstanceId);
          if (!profile || !instance || instance.provider === "scripted") {
            actionError.set("Select a provider that supports sign-in on this workspace’s profile.");
            return;
          }
          batch(() => {
            actionError.set("");
            providerLogin.set({ profileId: profile.profileId, instance });
          });
        }}
        onAddDraftAnchor={(anchor) => {
          const cid = convId();
          if (!cid) return;
          draftAnchors.update((prev) => {
            const list = prev[cid] ?? [];
            if (list.length >= maxArtifactAnchors) return prev;
            if (anchor.kind === "file_attachment" && list.some((a) => a.kind === "file_attachment" && a.path === anchor.path)) {
              return prev;
            }
            return { ...prev, [cid]: [...list, anchor] };
          });
        }}
        onClearDraft={() => {
          const cid = convId();
          if (!cid) return;
          draftAnchors.update((prev) => ({ ...prev, [cid]: [] }));
        }}
        draft={drafts()[convId()] ?? ""}
        draftAnchors={draftAnchors()[convId()] ?? []}
        onOpenArtifactAnchor={(anchor) => {
          if (anchor.kind === "artifact") {
            openArtifact(props.workspaceId, anchor.artifact_id, anchor.rev, anchor, convId());
          } else if (anchor.kind === "pr_diff") {
            void openPullRequest(props.workspaceId, anchor.pull_request_id);
          }
        }}
        onOpenArtifact={(artifact) => openArtifact(props.workspaceId, artifact.artifactId, artifact.rev, undefined, convId())}
        onRemoveArtifactAnchor={(anchor) => draftAnchors.update((all) => ({
          ...all,
          [convId()]: (all[convId()] ?? []).filter((item) => item !== anchor),
        }))}
        liveSteps={stream.stepsFor(convId())}
        actionBusy={actionBusy()}
        actionError={actionError()}
        sessionRepos={props.session?.repos}
        childConversations={props.session?.childConversations}
        reviewConversations={props.session?.reviewConversations}
        onDraft={(value) => drafts.update((prev) => ({ ...prev, [convId()]: value }))}
        onSubmit={(text) => props.snapshot ? void sendMessage(text) : void sendFirstSessionMessage(text)}
        warmCompaction={props.snapshot && convId() === activeConversationId() ? warmCompaction() : undefined}
        coldWake={props.snapshot && canRollover() && convId() === activeConversationId()
          ? coldWake(currentSelectionForConversation(props.snapshot).providerInstanceId) : undefined}
        onResumeFullContext={resumeFullContext}
        onRollover={canRollover() ? () => void rolloverContext() : undefined}
        onCompact={() => void sendMessage("/compact")}
        onSelectionChange={(sel) => modelSelections.update((prev) => ({ ...prev, [convId()]: sel }))}
        onStopBackgroundWork={(owner) => void convActions.stopBackgroundWork(owner)}
        onCancelAttempt={(attId) => void convActions.cancelAttempt(attId)}
        onCancelQueuedWork={(reqId) => void convActions.cancelQueuedWork(reqId)}
        onRetryRequest={(reqId) => void convActions.retryRequest(reqId)}
        onResolveUncertain={(attId, res) => void convActions.resolveUncertain(attId, res)}
        onAnswerRequest={(reqId, dec, ans) => void convActions.answerRequest(reqId, dec, ans)}
        onRetryCheckouts={props.session ? () => void retrySessionCheckouts() : undefined}
        onBackToMain={
          props.session && props.snapshot?.summary.kind !== "session_main"
            ? () => selectSessionConversation(props.session!.mainConversationId, props.inSessionTool)
            : undefined
        }
        onOpenThread={props.session ? (targetId) => selectSessionConversation(targetId, props.inSessionTool) : undefined}
        onOpenCheckpointDiff={props.session ? (attemptId, repoName) => {
          if (props.sidePane && !props.inSessionTool) returnToArtifactConversation(true);
          openCheckpointDiff(attemptId, repoName);
        } : undefined}
        onStartReview={
          props.session
            ? (targetRepos) => startReviewDialog.set({ targetRepos })
            : undefined
        }
        onAddressReviewInMain={props.session ? (req) => void addressReviewInMain(req) : undefined}
        onNewChildWithOtherProvider={
          props.session && profileInstances().length > 1
            ? () =>
                createChildDialog.set({
                  preferAlternateProviderId: props.snapshot?.summary.providerInstanceId || undefined,
                })
            : undefined
        }
      />
    );
  };

  const artifactTask = computed(() => {
    const tasks = activeWorkspace()?.sessions.find((session) => session.sessionId === artifactOrigin()?.sessionId)?.linkedTasks;
    return tasks?.length === 1 ? tasks[0] : undefined;
  });

  const ArtifactOriginControls = (close: () => void) => {
    const origin = artifactOrigin();
    if (!origin) return artifactOriginError() ? <Text role="alert">Origin unavailable</Text> : null;
    const task = artifactTask();
    return (
      <>
        {task && <Button accessibilityLabel={`Open task #${task.taskNumber}`} class={toolbarButtonClass} onPress={() => { close(); openTask(task.taskId); }}>
          <Text class="font-mono text-[10.5px] text-dev-caption">Task #{task.taskNumber}</Text>
        </Button>}
        <Button accessibilityLabel={origin.sessionId ? "Back to session" : "Back to chat"}
          class={toolbarButtonClass} onPress={() => { close(); returnToArtifactConversation(); }}>
          <Icon name="arrowLeft" size={12} />
          <Text class="text-xs text-dev-body">Open origin thread</Text>
        </Button>
      </>
    );
  };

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

  const ArtifactWelcome = () => {
    const prompt = () => artifactChatDraft()?.prompt ?? "";
    const selection = () => artifactChatDraft()?.selection ?? defaultSessionSelection(activeWorkspace()!);
    const title = () => selectedArtifactMetadata()?.title || "Artifact";
    const markdown = () => selectedArtifactMetadata()?.mimeType === "text/markdown";
    const suggestions = () => markdown() ? [
      ["Summarize", "Summarize this artifact."],
      ["Explain key decisions", "Summarize the key decisions in this artifact and their rationale."],
      ["Identify risks", "Identify open questions and risks in this artifact."],
    ] : [
      ["Explain artifact", "Explain this artifact."],
      ["Walk through architecture", "Walk me through the architecture in this artifact."],
      ["Spot edge cases", "What edge cases should I consider in this artifact?"],
    ];
    const submit = () => {
      const draft = artifactChatDraft();
      if (draft) void sendArtifactSession(draft);
    };
    let containerRef: ViewRef | undefined;
    let questionInput: InputRef | undefined;
    const questionFocused = signal(false);
    effect(() => registerPane({
      id: "inspector",
      focusTarget: () => containerRef,
      primaryInput: () => {
        if (!questionInput) return false;
        questionInput.focus();
        return true;
      },
    }));
    effect(() => {
      if (!questionFocused()) return;
      const unbind = keymap.bind("mod+enter", submit, { when: "always", overFocused: true });
      const unregScope = registerShortcutScope({
        id: "artifact-question-input",
        blocksGlobal: false,
        shortcuts: () => ({
          left: [{ key: keymap.label("mod+enter"), label: "Send" }],
          right: [{ key: "esc", label: "Normal" }],
        }),
      });
      return () => { unbind(); unregScope(); };
    });
    return (
      <View
        ref={(node) => { containerRef = node; }}
        focusable
        onFocusIn={() => setActivePane("inspector")}
        accessibilityLabel="Artifact chat"
        style={{ ...(!inspectorDocked() && !isWindowInactive() ? overlayPaneGlassStyle() : paneGlassStyle), width: inspectorDocked() ? "100%" : appInspectorWidth.width() }}
        macos={paneMacosProps}
        class={`min-h-0 max-w-full ${rightPaneSurfaceClass()} ${inspectorDocked() ? "relative flex-1" : "absolute bottom-0 right-0 top-0 z-20 shrink-0 shadow-2xl"}`}
      >
        <PaneFocusRing pane="inspector" />
        {inspectorDocked() && columnTitleBar() ? (
          <TitleBar class="h-[52px] shrink-0 items-center gap-2 px-3">
            <Text class="flex-1 text-xs font-semibold text-dev-body">Discussion</Text>
          </TitleBar>
        ) : (
          <View class="h-[52px] shrink-0 flex-row items-center gap-2 border-b border-dev-divider px-2.5">
            <Text class="flex-1 text-xs font-semibold text-dev-body">Discussion</Text>
            {!inspectorDocked() && <IconButton label="Close artifact inspector" icon="close" size={12} onPress={() => setInspectorOpen(false)} />}
          </View>
        )}
        {artifactOrigin() && (
          <Button accessibilityLabel="Show original conversation" class={toolbarButtonClass} onPress={() => {
            const origin = artifactOrigin()!;
            if (activeSessionThreadId() !== origin.conversationId) selectSessionConversation(origin.conversationId);
            useOriginThread.set(true);
          }}>
            <Icon name="bubble" size={12} />
            <Text class="min-w-0 shrink line-clamp-1 text-xs text-dev-body">Origin thread · {conversationTitle(artifactOrigin()!)}</Text>
          </Button>
        )}
        <Scroll class="min-h-0 flex-1" contentClass="gap-1 px-3 pt-4">
          <Button accessibilityLabel="Discuss in new session" class={toolbarButtonClass} onPress={() => questionInput?.focus()}>
            <Text class="text-[13px] font-semibold text-dev-body">Ask about this artifact</Text>
          </Button>
          {suggestions().map(([label, question]) => (
            <Button class={actionMenuItemClass} onPress={() => {
              updateArtifactDraft({ prompt: question });
              questionInput?.focus();
            }}>
              <Icon name="spark" size={11} color={token("dev-violet")} />
              <Text class="text-xs text-dev-secondary">{label}</Text>
            </Button>
          ))}
        </Scroll>
        {!!actionError() && <Text role="alert" class="px-3 text-[11px] text-dev-error">{actionError()}</Text>}
        <View class="m-2.5 shrink-0 rounded-[14px] border border-dev-divider bg-dev-row p-2.5">
          {artifactChatDraft() && artifactChatDraft()!.anchor.selection.kind !== "document" && (
            <View class="mb-1 flex-row items-center gap-1">
              <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] text-dev-link">{artifactChatDraft()!.anchor.selection.quote}</Text>
              <IconButton label="Clear referenced passage" icon="close" size={11} onPress={() => {
                const draft = artifactChatDraft()!;
                updateArtifactDraft({ anchor: { ...draft.anchor, selection: { kind: "document", quote: title() } } });
              }} />
            </View>
          )}
          <Input ref={(node) => { questionInput = node; }} accessibilityLabel="Artifact question" multiline readonly={actionBusy()} value={prompt()} onChange={({ value }) => updateArtifactDraft({ prompt: value })}
            onFocus={() => questionFocused.set(true)} onBlur={() => questionFocused.set(false)}
            placeholder="Ask a question…" class="h-10 text-[12px] text-dev-foreground placeholder:text-dev-placeholder" />
          <View class="flex-row items-center justify-end gap-1">
            <WorkspaceModelPicker compact instances={activeProfile()?.providerInstances ?? []} value={selection()} onChange={(selection) => updateArtifactDraft({ selection })} />
            <Button accessibilityLabel="Send artifact question" disabled={actionBusy() || !prompt().trim() || !selection().providerInstanceId} onPress={submit}
              class="h-6 w-6 items-center justify-center rounded-full bg-dev-selected disabled:opacity-40"><Icon name="send" size={12} /></Button>
          </View>
        </View>
      </View>
    );
  };

  const ArtifactThread = () => {
    const origin = () => artifactOrigin()!;
    const conversationId = () => activeSessionThreadId() || origin().conversationId;
    const threads = computed(() => {
      const session = artifactSession();
      return session ? [
        { id: session.mainConversationId, label: "Main" },
        ...session.childConversations.map((conversation) => ({ id: conversation.conversationId, label: conversationTitle(conversation) })),
        ...session.reviewConversations.map((conversation) => ({ id: conversation.conversationId, label: conversationTitle(conversation) })),
      ] : [];
    });
    const selected = () => threads().find(({ id }) => id === conversationId());
    const ready = () => activeConversationId() === conversationId()
      && activeSnapshot()?.summary.sessionId === artifactSession()?.summary.sessionId;

    const headerContent = () => (
      <>
        <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] text-dev-muted">{artifactSessionTitle()}</Text>
        <MenuButton
          accessibilityLabel="Choose session thread"
          class={`${toolbarButtonClass} min-w-0 flex-1 justify-start`}
          disabled={threads().length < 2}
          items={threads().map((thread) => ({ ...thread, checked: thread.id === conversationId() }))}
          onSelect={({ id }) => selectSessionConversation(id)}
        >
          <Icon name="bubble" size={12} />
          <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] font-semibold text-dev-body">{selected()?.label ?? conversationTitle(origin())}</Text>
          {threads().length > 1 && <Icon name="chevron" size={10} />}
        </MenuButton>
        {!inspectorDocked() && <IconButton label="Close artifact inspector" icon="close" size={12} onPress={() => setInspectorOpen(false)} />}
      </>
    );

    return (
      <View
        accessibilityLabel="Artifact session thread"
        style={{ ...(!inspectorDocked() && !isWindowInactive() ? overlayPaneGlassStyle() : paneGlassStyle), width: inspectorDocked() ? "100%" : appInspectorWidth.width() }}
        macos={paneMacosProps}
        class={`min-h-0 max-w-full shrink-0 ${rightPaneSurfaceClass()} ${inspectorDocked() ? "" : "absolute bottom-0 right-0 top-0 z-20 shadow-2xl"}`}
      >
        {inspectorDocked() && columnTitleBar() ? (
          <TitleBar class="h-[52px] shrink-0 items-center border-b border-dev-divider px-2.5">
            {headerContent()}
          </TitleBar>
        ) : (
          <View class="h-[52px] shrink-0 flex-row items-center border-b border-dev-divider px-2.5">
            {headerContent()}
          </View>
        )}
        <Button accessibilityLabel="Discuss in new session" class={toolbarButtonClass} onPress={() => useOriginThread.set(false)}>
          <Text class="text-xs text-dev-body">Discuss in new session</Text>
        </Button>
        {ready() ? (
          <>
            <ConversationSurface workspaceId={artifactWorkspaceId()} snapshot={activeSnapshot()!} session={artifactSession()} sidePane />
          </>
        ) : (
          <Text class="px-3 py-3 text-[12px] text-dev-muted">
            {actionError() || "Loading conversation…"}
          </Text>
        )}
      </View>
    );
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

  const WorkspacePicker = (picker: { placement?: "toolbar" | "sidebar" }) => (
    <View class={`min-w-0 flex-row items-center gap-1 ${picker.placement === "sidebar" ? "flex-1 justify-between" : "shrink"}`}>
      <WorkspaceSwitcher
        openState={workspaceMenuOpen}
        inToolbar={picker.placement === "toolbar"}
        general={!workspacePage()}
        workspace={workspacePage() ? activeWorkspace()?.summary ?? null : null}
        workspaces={workspaces()}
        profiles={profiles()}
        onSelect={chooseWorkspace}
        onSettings={() => navigate("workspace-settings")}
        onGeneral={() => { if (workspacePage()) navigate(lastGeneral); }}
        onNew={() => createWorkspaceOpen.set(true)}
      />
      {picker.placement === "sidebar" && <DevBadge />}
      <IconButton
        label="Settings"
        icon="settings"
        size={15}
        tooltip={<Tooltip><Text class="text-xs text-foreground">Settings {keymap.label("mod+,")}</Text></Tooltip>}
        onPress={() => navigate("settings")}
      />
    </View>
  );

  const WorkspaceSidebarHeader = () => (
    <TitleBar class="h-[52px] shrink-0 items-center gap-1.5 pr-2" style={{ paddingLeft: Math.max(8, windowControlInset()) }}>
      <WorkspacePicker placement="sidebar" />
    </TitleBar>
  );

  const ThreadsNewButton = (props: { compact?: boolean }) => (
    <Button
      accessibilityLabel="New Session"
      onPress={() => openSessionDraft()}
      class={`${glassControlClass} h-8`}
      style={glassControlStyle}
    >
      <Icon name="plus" size={14} color={token("dev-link")} />
      {!props.compact && windowSize().width >= 900 && <Text class="text-[12px] font-medium text-dev-foreground">New Session</Text>}
    </Button>
  );

  const renderSidebarRow = (entry: SidebarEntry, group: string) => (
    <SidebarConversationRow
      entry={entry}
      timestamp={group === "Yesterday" ? formatLocalClock(entry.updatedAtMs) ?? "" : formatRelativeTime(entry.updatedAtMs)}
      selected={selectedEntry()?.id === entry.id}
      cursor={isPaneFocused("sidebar") && effectiveSidebarCursorId() === entry.id && selectedEntry()?.id !== entry.id}
      status={sidebarStatusById().get(entry.id) ?? "inactive"}
      hasUncommittedChanges={hasUncommittedChanges(entry.session)}
      rowRef={bindMapRef(sidebarRowRefs, entry.id)}
      clipRef={() => sidebarScrollClipRef}
      onPress={() => chooseEntry(entry)}
      onSecondary={() => {
        if (selectedEntry()?.id !== entry.id) chooseEntry(entry);
        tool.set("diff");
        setActivePane("center");
      }}
      unread={unreadReadyEntryIds().has(entry.id)}
      completedAt={Math.max(0, ...(sessionResults().get(entry.id) ?? []).map(item => item.createdAtMs))}
      onToggleRead={sessionResults().has(entry.id) ? () => toggleRead(entry.id) : undefined}
      onTogglePin={() => void toggleSessionPin(entry.session)}
      onRename={() => openRenameSession(entry.session)}
      onArchive={() => openSessionCleanup(entry.session, "archive")}
      onDelete={() => openSessionCleanup(entry.session, "delete")}
    />
  );

  const renderThreadsSidebarList = () => {
    const groups = sidebarGroups();
    return groups.length ? (
      <View class="gap-4">
        {groups.map(({ label, count, items }) => (
          <View class="gap-0.5">
            <Button
              accessibilityLabel={`${items.length ? "Collapse" : "Expand"} ${label} sessions`}
              onPress={() => toggleSessionGroup(label)}
              class="flex-row items-center gap-1.5 rounded-md px-2.5 py-1 hover:bg-dev-row-hover"
            >
              <Text class="text-[10px] font-semibold tracking-[0.8px] text-dev-subtle">{label.toUpperCase()}</Text>
              <Text class="font-mono text-[10px] tabular-nums text-dev-placeholder">{count}</Text>
              <View class="flex-1" />
              <Icon name={items.length ? "chevron" : "chevronRight"} size={12} color={token("dev-muted")} />
            </Button>
            {items.map((entry) => renderSidebarRow(entry, label))}
          </View>
        ))}
      </View>
    ) : (
      <Text class="px-2 py-2 text-xs text-dev-caption">
        {query() ? "No matching sessions." : "No sessions yet."}
      </Text>
    );
  };

  const workspaceSections = [
    { id: "sessions", hint: "sessions", label: "Sessions", icon: "bubble" },
    { id: "tasks", hint: "tasks", label: "Workspace Tasks", icon: "checkCircle" },
    { id: "pull-requests", hint: "prs", label: "Pull Requests", icon: "branch" },
    { id: "artifacts", hint: "artifacts", label: "Workspace Artifacts", icon: "layers" },
    { id: "editor", hint: "repos", label: "Editor", icon: "folder" },
  ] as const;

  const globalSections = [
    { id: "general-chats", label: "General Chat", icon: "chat" },
    { id: "wiki", label: "Knowledge Wiki", icon: "book" },
  ] as const;
  const tabNames = { sessions: "Sessions", tasks: "Tasks", "pull-requests": "PRs", artifacts: "Artifacts",
    editor: "Editor", "general-chats": "Chat", wiki: "Wiki" };
  const titleVisible = computed(() => showChatTitlePill() || !!centerHeaderSlot()?.scrolledTitle?.());
  const scrollToTitle = () => {
    if (showChatTitlePill()) chatStartRequest.set(activeConversationId());
    else centerHeaderSlot()?.scrollToTop?.();
  };
  const SectionButtons = () => {
    const reveal = signal(false);
    let timer: ReturnType<typeof setTimeout> | undefined;
    cleanup(() => clearTimeout(timer));
    return (
      <View class="min-w-0 shrink items-center justify-center"
        onMouseEnter={() => { clearTimeout(timer); if (titleVisible()) reveal.set(true); }}
        onMouseLeave={() => { timer = setTimeout(() => reveal.set(false), 160); }}
        onFocusIn={() => { clearTimeout(timer); if (titleVisible()) reveal.set(true); }}
        onFocusOut={() => { timer = setTimeout(() => reveal.set(false), 160); }}>
        {titleVisible() && !reveal() ? (
          <Button accessibilityLabel={showChatTitlePill() ? "Go to beginning of chat" : "Scroll to top"}
            testID={showChatTitlePill() ? "sticky-chat-title" : "sticky-item-title"}
            class={`${headerPillButtonClass} min-w-0 shrink`} style={{ ...glassControlStyle, maxWidth: Math.min(380, canvasWidth() * 0.42, stackedHeader() ? canvasWidth() : headerSpace()) }}
            onPress={scrollToTitle}>
            <Text class="min-w-0 shrink line-clamp-1 text-[12px] font-medium text-dev-foreground">
              {showChatTitlePill() ? activeSession()?.summary.title : centerHeaderSlot()?.scrolledTitle?.()}
            </Text>
          </Button>
        ) : (
          <Tabs orientation="horizontal" accessibilityLabel={workspacePage() ? "Workspace sections" : "General sections"} class={`${segmentedToolbarClass} h-8 p-[3px] ${platform.os === "macos" ? "" : "shadow-lg"}`} style={glassStyle()}>
            {(workspacePage() ? workspaceSections : globalSections).map(({ id, label, icon }) => (
              <Tab accessibilityLabel={label} selected={page() === id}
                class={`relative h-6 items-center justify-center rounded-full hover:bg-dev-row-hover selected:bg-dev-row-selected ${compactHeader() ? "w-7" : "px-2"}`}
                onPress={() => page() === id && titleVisible() ? scrollToTitle() : navigate(id)}>
                {compactHeader() ? <Icon name={icon} size={13} color={page() === id ? token("dev-foreground") : token("dev-muted")} /> :
                  <Text class={`text-[11.5px] font-medium ${page() === id ? "text-dev-foreground" : "text-dev-muted"}`}>{tabNames[id]}</Text>}
                {id === "sessions" && page() !== id && sessionsHaveAttention() && (
                  <View accessibilityElementsHidden class="absolute right-1 top-1 h-[5px] w-[5px] rounded-full bg-dev-caution" />
                )}
              </Tab>
            ))}
          </Tabs>
        )}
      </View>
    );
  };

  const WorkspaceSidebarControls = () => () => {
    if (sessionSurfaceOpen()) return null;
    if (!hasSidebarFilter()) return sidebarSlot()?.searchAction?.() ?? null;
    const label = page() === "sessions" ? "Filter sessions" : page() === "editor" ? "Filter files" : "Filter artifacts";
    return (
      <View class="shrink-0 flex-row items-center gap-1.5 px-2 pb-2 pt-0.5">
        <SidebarSearch inputRef={(node) => { searchInput = node; }} autoFocus={focusSearchOnMount}
          label={page() === "artifacts" ? "Search artifacts" : label} placeholder={`${label}…`}
          value={query()} onFocus={() => { focusSearchOnMount = false; }}
          onChange={(value) => { collapsedSearchGroups.set([]); query.set(value); }} />
        {page() === "artifacts" && (
          <MenuButton accessibilityLabel="Filter artifact format" class="h-[30px] w-[30px] items-center justify-center rounded-lg border border-dev-divider bg-dev-row"
            items={["all", "text/markdown", "text/html", "image"].map((id) => ({ id, label: id === "all" ? "All formats" : artifactFormat(id), checked: id === artifactFilter() }))}
            onSelect={({ id }) => artifactFilter.set(id)}>
            <Icon name="sliders" size={13} color={artifactFilter() === "all" ? token("dev-caption") : token("dev-link")} />
          </MenuButton>
        )}
      </View>
    );
  };

  const WorkspaceUtilities = () => (
    <View role="toolbar" accessibilityLabel="Workspace utilities" class="shrink-0 flex-row items-center gap-1.5">
      <Button accessibilityLabel="Open terminal" selected={terminalOpen()}
        class={headerIconButtonClass} style={glassControlStyle} onPress={() => toggleTerminal()}>
        <Icon name="terminal" size={14} color={token("dev-muted")} />
      </Button>
      <View class={`h-8 shrink-0 flex-row items-center rounded-full p-0.5 ${platform.os === "macos" ? "" : "border border-dev-toolbar-outline bg-dev-toolbar shadow-lg"}`} style={glassStyle()}>
        <UsageLimitsPopover usage={usage} open={headerDialog() === "usage"}
          onOpenChange={(open) => open ? headerDialog.set("usage") : closeHeaderDialog("usage")}
          profiles={profiles()} activeProfileId={workspacePage() ? activeProfile()?.profileId : page() === "general-chats" ? chatScreen()?.selectedProfileId() : undefined}
          selection={workspacePage() ? (activeSnapshot() ? currentSelectionForConversation(activeSnapshot()!) : draftModelSelection())
            : page() === "general-chats" ? chatScreen()?.selection() : undefined}
          onManageProfiles={() => { settingsSection.set("Profiles & Providers"); navigate("settings"); }} />
        <View class="mx-0.5 h-3 w-px bg-dev-divider" />
        <WorkspaceInbox today={sidebarDay()} store={inbox} agentStore={agentActivity}
          currentWorkspaceId={() => activeWorkspace()?.summary.workspaceId ?? ""}
          currentSessionTitle={id => activeWorkspace()?.sessions.find(session => session.sessionId === id)?.title}
          workspaceName={workspaceName} workspaceColor={id => workspaces().find(ws => ws.workspaceId === id)?.accentColor}
          notifications={props.notifications}
          open={headerDialog() === "inbox"}
          onOpenChange={(open) => open ? headerDialog.set("inbox") : closeHeaderDialog("inbox")}
          onOpenAgent={openAgentConversation}
          onStopAgent={(session) => ThreadHost.cancelAttempt({
            workspaceId: session.workspaceId,
            profileId: "",
            attemptId: session.attemptId,
          })} />
      </View>
    </View>
  );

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

  bindApplicationMenu({
    isRecordingShortcut: () => isRecordingShortcut(),
    hasWorkspace: () => !!activeWorkspace(),
    hasActiveSession: () => workspacePage() && !!activeSession(),
    sidebarShown: () => sidebarOpen(),
    canToggleInspector: () => !!rightSidebarToggle(),
    inspectorShown: () => rightOpen(),
    terminalShown: () => terminalOpen(),
    currentPage: () => page(),
    diffActive: () => sessionDiffOpen(),
    canZoomIn: () => canIncreaseFontScale(),
    canZoomOut: () => canDecreaseFontScale(),
    isDefaultZoom: () => appFontPreset().id === "default",
    shortcuts: {
      quickOpen: quickOpenShortcut,
      codeSearch: codeSearchShortcut,
      terminal: terminalShortcut,
      commandPalette: commandPaletteShortcut,
      keybindingsHelp: keybindingsHelpShortcut,
    },
    onNavigate: (next) => navigate(next),
    onNewSession: () => workspacePage() ? openSessionDraft() : sidebarSlot()?.create?.(),
    onNewWorkspace: () => createWorkspaceOpen.set(true),
    onOpenCodeSearch: (mode) => codeSearchMode.set(mode),
    onToggleSidebar: () => toggleSidebar(),
    onToggleInspector: () => { rightSidebarToggle()?.(); },
    onToggleTerminal: () => toggleTerminal(),
    onToggleDialog: (dialog) => toggleHeaderDialog(dialog),
    onResetZoom: () => resetAppFontScale(),
    onStepZoom: (delta) => stepAppFontScale(delta),
    onToggleSessionDiff: () => { if (activeSession()) tool.set(sessionDiffOpen() ? undefined : "diff"); },
    onStartReview: () => { if (activeSession()) startReviewDialog.set({}); },
    canRollover,
    onRollover: () => void rolloverContext(),
    onNewChildThread: () => { if (activeSession()) createChildDialog.set({}); },
  });

  const SessionActions = () => () => {
    const session = activeSession();
    if (!session) return null;
    return (
      <Menu
        align="end"
        offset={2}
        popupClass={actionMenuClass}
        popupStyle={glassStyle()}
        popupMacos={popupMacosProps}
        trigger={
          <View role="button" accessibilityLabel="Session actions" class={windowActionButtonClass} style={glassControlStyle}>
            <Icon name="more" size={15} />
          </View>
        }
      >
        {session.summary.cleanupPhase === "active" && (
          <MenuItem accessibilityLabel="Archive Session" class={actionMenuItemClass} onSelect={() => openSessionCleanup(session.summary, "archive")}>
            <Icon name="archive" size={13} />
            <Text class="text-[12px] text-dev-body">Archive Session</Text>
          </MenuItem>
        )}
        <MenuItem accessibilityLabel="Delete Session" class={actionMenuItemClass} onSelect={() => openSessionCleanup(session.summary, "delete")}>
          <Icon name="trash" size={13} color={token("dev-negative")} />
          <Text class="text-[12px] text-dev-negative">Delete Session</Text>
        </MenuItem>
      </Menu>
    );
  };

  const SessionTitle = (props: { session: SessionDto }) => (
    <View class="group min-w-0 gap-1.5 pb-2 pt-4">
      {renameTarget()?.sessionId === props.session.summary.sessionId ? (
        <>
          <Input accessibilityLabel="Edit session title" autoFocus readonly={renameBusy()}
            value={renameValue()} onChange={({ value }) => renameValue.set(value)}
            submitBehavior="submit" onSubmit={() => void submitRename()}
            onBlur={() => { if (renameTarget()) void submitRename(); }}
            class="h-9 rounded-md border border-dev-focus bg-dev-field px-1.5 text-[22px] font-semibold text-dev-foreground" />
          {!!renameError() && <Text role="alert" class="text-xs text-dev-error">{renameError()}</Text>}
        </>
      ) : (
        <Button
          accessibilityLabel={`Rename session ${props.session.summary.title}`}
          disabled={props.session.summary.cleanupPhase !== "active"}
          class="flex-row items-center gap-2 self-start rounded-lg focus-visible:bg-dev-row-hover"
          onPress={() => openRenameSession(props.session.summary)}
        >
          <Text class="min-w-0 shrink text-[22px] font-semibold text-dev-foreground">{props.session.summary.title}</Text>
          <View class="shrink-0 opacity-0 group-hover:opacity-100 group-focus-within:opacity-100"><Icon name="edit" size={13} /></View>
        </Button>
      )}
      <View class="flex-row flex-wrap items-center gap-2">
        {props.session.linkedTasks.map((task) => (
          <Button accessibilityLabel={`Open session task #${task.taskNumber}`} class="h-5 justify-center rounded border border-dev-outline bg-dev-panel px-1" onPress={() => openTask(task.taskId)}>
            <Text class="font-mono text-[11px] text-dev-body">#{task.taskNumber}</Text>
          </Button>
        ))}
        {!props.session.repos.length && <Text class="font-mono text-[11px] text-dev-muted">read-only</Text>}
        {!!props.session.repos[0]?.branchName && (
          <View class="min-w-0 shrink flex-row items-center gap-1">
            <Icon name="branch" size={11} /><Text class="line-clamp-1 font-mono text-[11px] text-dev-muted">{props.session.repos[0].branchName}</Text>
          </View>
        )}
      </View>
      {sessionColumns() && !sessionSurfaceOpen() && <View class="mt-1.5 h-px bg-dev-divider" />}
    </View>
  );

  const ToolThreadPicker = () => {
    const modelLabel = () => {
      const snapshot = activeSnapshot();
      if (!snapshot) return "";
      const selection = currentSelectionForConversation(snapshot);
      const instance = activeProfile()?.providerInstances.find((item) => item.providerInstanceId === selection.providerInstanceId);
      return instance ? findModelOption(selection.model, instance.provider, modelsForInstance(instance)).label : selection.model;
    };
    const session = () => activeSession()!;
    const selectedThreadId = () => activeSessionThreadId() || activeConversationId();
    const threads = () => [
      { id: session().mainConversationId, label: "Main" },
      ...[...session().childConversations, ...session().reviewConversations].map((summary) => ({
        id: summary.conversationId,
        label: conversationTitle(summary),
      })),
    ];
    return (
      <View class="min-w-0 flex-1 flex-row items-center gap-1">
        <Menu align="start" offset={4} popupClass={`${glassPopupClass} w-[240px] p-1`} popupStyle={glassStyle()} popupMacos={popupMacosProps}
          trigger={
            <View role="button" accessibilityLabel="Select session thread"
              class="h-[30px] min-w-0 flex-1 flex-row items-center gap-1.5 rounded-lg px-2 hover:bg-dev-hover">
              <View class="h-1.5 w-1.5 rounded-full bg-dev-positive" />
              <Text class="min-w-0 flex-1 line-clamp-1 text-[12px] text-dev-foreground">
                {threads().find(({ id }) => id === selectedThreadId())?.label ?? "Main"}
              </Text>
              <Text class="min-w-0 shrink line-clamp-1 text-[11px] text-dev-muted">{modelLabel()}</Text>
              <Icon name="chevron" size={10} />
            </View>
          }>
          {canRollover() && (
            <MenuItem accessibilityLabel="Roll Over Thread Context" class={actionMenuItemClass} onSelect={() => void rolloverContext()}>
              <Text class="text-[12px] text-dev-body">Roll Over Thread Context</Text>
            </MenuItem>
          )}
          {threads().map(({ id, label }) => (
            <MenuItem accessibilityLabel={label} role="menuitemradio" checked={id === selectedThreadId()}
              class={actionMenuItemClass} onSelect={() => {
                if (id !== selectedThreadId()) selectSessionConversation(id, true);
              }}>
              <Text class="min-w-0 flex-1 line-clamp-1 text-[12px] text-dev-foreground">{label}</Text>
              {id === selectedThreadId() && <Icon name="check" size={12} />}
            </MenuItem>
          ))}
        </Menu>
        <View class="flex-row items-center">
          <IconButton label="Add child thread" icon="bubble" size={13} onPress={() => createChildDialog.set({})} />
          <IconButton label="Open thread in Chat" icon="externalLink" size={13} onPress={returnToSessionChat} />
        </View>
      </View>
    );
  };

  const SessionToolChat = (props: { workspaceId: string }) => {
    const session = () => activeSession()!;
    return (
      <View accessibilityLabel="Session chat pane"
        class={`min-h-0 max-w-full shrink-0 ${rightPaneSurfaceClass()} ${inspectorDocked() ? "" : "absolute bottom-0 right-0 top-0 z-20 shadow-2xl"}`}
        style={{ ...(!inspectorDocked() && !isWindowInactive() ? overlayPaneGlassStyle() : paneGlassStyle), width: inspectorDocked() ? "100%" : appInspectorWidth.width() }}
        macos={paneMacosProps}>
        <View class="h-[42px] shrink-0 flex-row items-center gap-1 border-b border-dev-divider px-2">
          <ToolThreadPicker />
          <IconButton label={"Close diff chat"}
            icon="close" onPress={() => rightSidebarToggle()?.()} />
        </View>
        {() => {
          const snapshot = activeSnapshot();
          return snapshot && (!activeSessionThreadId() || snapshot.summary.conversationId === activeSessionThreadId())
            ? <ConversationSurface workspaceId={props.workspaceId} snapshot={snapshot} session={session()} sidePane inSessionTool />
            : <Text class="p-3 text-[12px] text-dev-muted">{actionError() || "Loading thread…"}</Text>;
        }}
      </View>
    );
  };

  const SettingsPanelContent = (panelProps: { inWindow?: boolean }) => {
    const draftFor = createWorkspaceSettingsDrafts();
    const selectedWorkspace = (id: string) => settingsPage() === "workspace-settings"
      && settingsWorkspace()?.summary.workspaceId === id;
    if (panelProps.inWindow) {
      cleanup(
        keymap.bind(
          {
            escape: () => {
              if (navigationPreset() === "neovim" && navigationMode() === "normal" && !isRecordingShortcut()) {
                settingsPage.set(undefined);
              }
            },
            "ctrl+o": () => {
              if (navigationPreset() === "neovim" && navigationMode() === "normal" && !isRecordingShortcut()) {
                void restoreJumpLocation(jumpBack());
              }
            },
            "ctrl+6": () => {
              if (navigationPreset() === "neovim" && navigationMode() === "normal" && !isRecordingShortcut()) {
                void restoreJumpLocation(jumpAlternate());
              }
            },
            "mod+[": () => {
              if (!isRecordingShortcut()) {
                void restoreJumpLocation(jumpBack());
              }
            },
            "mod+]": () => {
              if (!isRecordingShortcut()) {
                void restoreJumpLocation(jumpForward());
              }
            },
          },
          { when: "notEditing" },
        ),
      );
    }
    return (
    <View class="min-h-0 min-w-0 flex-1 flex-row">
      <View
        ref={(node) => { settingsNavigationRef = node; }}
        focusable
        onFocusIn={() => setActivePane("settings-nav")}
        macos={panelProps.inWindow ? paneMacosProps : undefined}
        style={{ width: panelProps.inWindow ? 214 : windowSize().width >= 900 ? 228 : 172 }}
        class={`relative min-h-0 shrink-0 border-r border-dev-divider ${panelProps.inWindow ? chromePaneSurfaceClass() : "bg-dev-sidebar"}`}
      >
        <PaneFocusRing pane="settings-nav" style={panelProps.inWindow ? undefined : { borderTopLeftRadius: 11, borderBottomLeftRadius: 11 }} />
        {panelProps.inWindow ? (
          <TitleBar class="h-11 shrink-0 items-center justify-between pr-3" style={{ paddingLeft: platform.os === "macos" ? 84 : 12 }}>
            <Text class="text-[13px] font-semibold text-dev-foreground">
              Settings
            </Text>
          </TitleBar>
        ) : (
          <View class="h-11 shrink-0 flex-row items-center justify-between px-3">
            <Text class="text-[13px] font-semibold text-dev-foreground">
              Settings
            </Text>
            {settingsPage() === "settings" && (
              <Text class="rounded border border-dev-outline bg-dev-card px-1 py-0.5 font-mono text-[10px] text-dev-caption">
                {keymap.label("mod+,")}
              </Text>
            )}
          </View>
        )}
        <Scroll class="min-h-0 flex-1" scrollbar={false} contentClass="gap-0.5 px-2 pb-2">
          <Text class="px-2 py-2 text-xs font-semibold text-dev-caption">App Settings</Text>
          {globalSettingsSectionMeta.map(({ id, icon }) => (
            <SettingsButton variant="ghost" ref={bindMapRef(settingsNavRowRefs, id)}
              accessibilityLabel={id} selected={settingsSection() === id}
              class="min-h-9 justify-start gap-2 rounded-lg px-2 selected:bg-dev-cursor-fill"
              onPress={() => chooseSettingsSection(id)}>
              <Icon name={icon} size={14} color={settingsSection() === id ? token("dev-foreground") : token("dev-caption")} />
              <Text class="min-w-0 flex-1 line-clamp-1 text-xs text-foreground">{id}</Text>
            </SettingsButton>
          ))}
          <View class="mt-3 border-t border-dev-divider">
            <Text class="px-2 py-2 text-xs font-semibold text-dev-caption">Workspaces</Text>
          </View>
          {workspaces().map((ws) => (
            <SettingsButton variant="ghost" ref={bindMapRef(settingsNavRowRefs, ws.workspaceId)}
              accessibilityLabel={`Settings for ${ws.name}`} selected={selectedWorkspace(ws.workspaceId)}
              class="min-h-9 justify-start gap-2 rounded-lg px-2 selected:bg-dev-cursor-fill"
              onPress={() => void selectSettingsWorkspace(ws.workspaceId)}>
              <WorkspaceMark initials={workspaceInitials(ws.name)} color={ws.accentColor || workspaceAccentColor(ws.workspaceId)} />
              <Text class={`min-w-0 flex-1 line-clamp-1 text-xs ${selectedWorkspace(ws.workspaceId) ? "font-semibold text-dev-link" : "text-foreground"}`}>{ws.name}</Text>
              {draftFor(ws.workspaceId).dirty() && <View accessibilityLabel="Unsaved changes" class="size-1.5 rounded-full bg-warning" />}
              {activeWorkspace()?.summary.workspaceId === ws.workspaceId && (
                <Text class="shrink-0 text-[11px] font-medium text-success">Active</Text>
              )}
            </SettingsButton>
          ))}
          {!workspaces().length && <Text class="px-2 text-xs text-muted-foreground">No workspaces yet</Text>}
          {!!settingsLoadError() && <Text role="alert" class="px-2 text-xs text-dev-error-label">{settingsLoadError()}</Text>}
        </Scroll>
      </View>
      <SettingsView
        section={settingsSection()}
        draftFor={draftFor}
        activeWorkspace={activeWorkspace()?.summary}
        onSectionChange={chooseSettingsSection}
        usage={usage}
        dataDir={dataDir()}
        profiles={profiles()}
        workspace={settingsWorkspace()}
        onDataDirChanged={(info) => dataDir.set(info)}
        onProfilesChanged={reloadProfilesAndWorkspaces}
        onWorkspaceChanged={(ws) => {
          const id = ws.summary.workspaceId;
          if (id === activeWorkspace()?.summary.workspaceId) activeWorkspace.set(ws);
          if (id === settingsTarget()?.summary.workspaceId) settingsTarget.set(ws);
          workspaces.update((items) => items.map((item) => item.workspaceId === id ? ws.summary : item));
        }}
        onWorkspaceDeleted={async (id) => {
          const wasActive = id === activeWorkspace()?.summary.workspaceId;
          resetSettingsTarget();
          await reloadProfilesAndWorkspaces();
          if (wasActive) navigate("sessions");
        }}
        onAddPullRequest={() => {
          addPrWorkspace.set(settingsWorkspace());
          settingsPage.set(undefined);
        }}
      />
      {!panelProps.inWindow && (
        <View class="absolute right-3 top-3">
          <IconButton label="Close settings" icon="close" size={13} class="h-6 w-6 rounded-full bg-dev-card" onPress={() => settingsPage.set(undefined)} />
        </View>
      )}
    </View>
    );
  };

  if (desktopAvailable) {
    effect(() => {
      const current = settingsPage();
      const closeOnEscape = navigationPreset() !== "neovim";
      const existing = untracked(() => DesktopWindow.get("settings"));
      if (!current) {
        if (existing) {
          existing.close();
          untracked(() => DesktopWindow.get("main"))?.focus();
        }
        return;
      }
      const title = "Settings";
      if (existing) {
        existing.set({ title, closeOnEscape });
        existing.focus();
        return;
      }
      const win = DesktopWindow.open(
        () => (
          <View
            accessibilityLabel="Settings window"
            class={`min-h-0 flex-1 antialiased ${rootWindowSurfaceClass()}`}
          >
            <SettingsPanelContent inWindow />
          </View>
        ),
        {
          id: "settings",
          parent: "main",
          title,
          defaultSize: { width: 1000, height: 680 },
          minSize: { width: 640, height: 480 },
          defaultPosition: "parentCenter",
          backdrop: platform.os === "macos" ? "sidebar" : "none",
          titleBar: {
            style: "hidden",
            height: 44,
            controlsOffset: platform.os === "macos" ? { x: 15, y: 15 } : undefined,
          },
          closeOnEscape,
        },
      );
      win.on("close", () => {
        if (untracked(settingsPage)) settingsPage.set(undefined);
        untracked(() => DesktopWindow.get("main"))?.focus();
      });
    });
    cleanup(() => {
      untracked(() => DesktopWindow.get("settings"))?.close();
    });
  }

  const SettingsDialog = () => (
    <Dialog
      accessibilityLabel="Settings dialog"
      animation="fade"
      backdropClass="bg-[#00000099]"
      class="absolute inset-x-0 top-0 items-center justify-center"
      style={{ bottom: navigationPreset() === "neovim" ? 24 : 0 }}
      closeOnEscape={navigationPreset() !== "neovim"}
      onOpenChange={({ open }) => { if (!open) settingsPage.set(undefined); }}
    >
      <View class="overflow-hidden rounded-xl corner-squircle border border-dev-outline bg-dev-field shadow-2xl"
        style={{ width: Math.min(980, windowSize().width - 32), height: Math.min(680, windowSize().height - 32) }}>
        <SettingsPanelContent />
      </View>
    </Dialog>
  );

  const SidebarToggle = (toggle?: { labels?: { hide: string; show: string } }) => (
    <Button
      accessibilityLabel={sidebarOpen() ? (toggle?.labels?.hide ?? "Hide sidebar") : (toggle?.labels?.show ?? "Show sidebar")}
      selected={sidebarOpen()}
      onPress={() => toggleSidebar()}
      class={windowActionButtonClass}
      style={glassControlStyle}
    >
      <Icon name="panelLeft" size={15} color={sidebarOpen() ? token("dev-body") : undefined} />
    </Button>
  );

  const DevBadge = () => () => connection()?.devMode && windowSize().width >= 800 && (
    <Text class="shrink-0 rounded-full bg-dev-caution/10 px-1.5 py-0.5 text-[9px] font-semibold text-dev-caution">DEV</Text>
  );

  const RightToggle = () => () => {
    const toggle = rightSidebarToggle();
    if (!toggle) return null;
    const label = page() === "wiki" ? "Toggle wiki inspector" : page() === "tasks" ? "Toggle task inspector" : page() === "artifacts" ? "Toggle artifact inspector"
      : page() === "pull-requests"
      ? (activePrId() ? "Toggle PR review chat" : "Toggle PR inspector") : "Toggle session inspector";
    return (
      <Button accessibilityLabel={label} selected={inspectorOpen()} class={headerIconButtonClass}
        style={glassControlStyle} onPress={toggle}>
        <Icon name="panelRight" size={15} color={rightOpen() ? token("dev-body") : undefined} />
      </Button>
    );
  };

  const lockOwner = (attemptId: string, workspaceId: string, sessionId: string) => {
    const snapshot = activeSnapshot();
    const attempt = snapshot?.attempts.find((entry) => entry.attemptId === attemptId);
    if (snapshot && attempt) {
      const summary = snapshot.summary;
      return {
        conversationId: summary.conversationId,
        title: summary.title || conversationTitle(summary),
        providerInstanceId: summary.providerInstanceId,
        status: attempt.status,
      };
    }
    return agentActivity.agents().sessions.find((agent) =>
      agent.workspaceId === workspaceId && agent.sessionId === sessionId &&
      agent.attemptId === attemptId && agent.conversationId,
    );
  };

  const sessionInspectorMainSummary = () => {
    const summary = activeSnapshot()?.summary;
    if (summary?.kind === "session_main") return summary;
    const main = sessionMainSummary();
    return main?.sessionId === activeSession()?.summary.sessionId ? main : null;
  };

  const askAboutFile = (excerpt?: FileExcerpt) => {
    const repo = selectedWorkspaceRepo();
    if (!repo || actionBusy()) return;
    const context = [`Repository: ${repo.repoName}`];
    if (editorCheckout()) context.push(`Checkout: ${editorBranch()} (${editorSession()!.summary.title})`);
    const path = editorStore.activeTabByRepo()[repoExplorerKey()];
    if (excerpt) context.push(`File: ${excerpt.path}:${excerpt.lines}`, excerpt.text);
    else if (path) context.push(`File: ${path}`);
    const prompt = [...context, "", drafts()[draftComposerId] ?? ""].join("\n");
    openSessionDraft();
    drafts.update((all) => ({ ...all, [draftComposerId]: prompt }));
  };
  const launchEditor = async () => {
    const repo = selectedWorkspaceRepo();
    if (!repo) return;
    try {
      await HostBridge.openExternalEditor({
        editor: preferredExternalEditor().target,
        workspaceId: artifactWorkspaceId(),
        relPath: editorCheckout()?.canonicalRelPath ?? repo.discoveryRelPath,
      });
    } catch (error) {
      showToast(String(error), "error");
    }
  };
  const EditorActions = () => (
    <>
      {selectedRepoId() !== null && repoDirty() && (
        <Button accessibilityLabel="Save repository file" onPress={() => saveRepoFile?.()}
          class="h-6 justify-center rounded-md border border-dev-outline bg-dev-card px-2 hover:bg-dev-panel">
          <Text class="text-[11px] font-medium text-dev-positive">Save</Text>
        </Button>
      )}
      {selectedWorkspaceRepo() && (
        <Button accessibilityLabel="Open repository in external editor" onPress={launchEditor}
          class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-dev-outline bg-dev-card px-2 hover:bg-dev-panel">
          <Icon name="externalLink" size={11} color={token("dev-link")} />
          <Text class="max-w-[110px] line-clamp-1 text-[11px] text-dev-secondary">{preferredExternalEditor().label}</Text>
        </Button>
      )}
      <Button accessibilityLabel="Open repository terminal" selected={terminalOpen()}
        class="h-6 w-6 items-center justify-center rounded-md hover:bg-dev-row-hover"
        onPress={toggleTerminal}>
        <Icon name="terminal" size={14} color={terminalOpen() ? token("dev-body") : undefined} />
      </Button>
      <MenuButton accessibilityLabel="Repository actions" class="h-6 w-6 items-center justify-center rounded-md hover:bg-dev-row-hover"
        items={[{ id: "manage", label: "Manage repositories" }, { id: "root", label: "Workspace Root" }]}
        onSelect={({ id }) => {
          if (id === "root") selectWorkspaceRepo("");
          else { settingsSection.set("Repositories"); navigate("workspace-settings"); }
        }}>
        <Icon name="more" size={15} />
      </MenuButton>
    </>
  );

  const showArtifactInspector = computed(() => page() === "artifacts" && rightOpen());
  const InspectorContent = () => (
    <>
      <SessionRightSidebar />
      {() => {
        const slot = rightPaneSlot();
        if (!slot?.available() || !inspectorOpen()) return null;
        const docked = inspectorDocked();
        return (
          <View accessibilityLabel={slot.label()}
            class={docked ? `min-h-0 flex-1 ${chromePaneSurfaceClass()}` : `absolute bottom-0 right-0 top-0 z-20 max-w-full shadow-2xl ${rightPaneSurfaceClass()}`}
            style={{ ...(!docked && !isWindowInactive() ? overlayPaneGlassStyle() : paneGlassStyle), width: docked ? undefined : appInspectorWidth.width() }}
            macos={paneMacosProps}>
            {renderRightPaneSlotContent(slot, docked)}
          </View>
        );
      }}
      <If when={showArtifactInspector() && showingOrigin()}><ArtifactThread /></If>
      <If when={showArtifactInspector() && !showingOrigin()}><ArtifactWelcome /></If>
    </>
  );
  const SessionRightSidebar = () => () => {
    const workspaceId = sessionInspectorWorkspaceId();
    if (!workspaceId || !workspacePage() || !hasSelectedSession() || !inspectorOpen()) return null;
    if (sessionSurfaceOpen()) return <SessionToolChat workspaceId={workspaceId} />;
    return (
      <SessionInspector
        inactive={!isSessionSelected()}
        workspaceId={workspaceId}
        session={activeSession()!}
        activeRepos={activeRepos()}
        onProjectionChanged={(sessionId) => loadSession(workspaceId, sessionId)}
        onCheckoutRepo={async (repoId, branch) => { await checkoutSessionRepo(repoId, activeSession(), branch); }}
        artifactVersion={artifactVersion()}
        mainSummary={sessionInspectorMainSummary()}
        lockOwner={(attemptId) => lockOwner(attemptId, workspaceId, activeSession()!.summary.sessionId)}
        activeConversationId={activeConversationId()}
        instances={activeProfile()?.providerInstances ?? []}
        overlay={!inspectorDocked()}
        onRepoTerminal={(repo) => selectTool("terminal", repo.workspaceRepoId)}
        onSelectConversation={(targetId) => selectSessionConversation(targetId)}
        onOpenTask={openTask}
        taskRevision={taskRevision()}
        onRunSubtask={(parent, subtask) => runSubtask(activeSession()!, parent, subtask)}
        onNewChild={() => createChildDialog.set({})}
        onOpenArtifact={(artifact) => openArtifact(workspaceId, artifact.artifactId, artifact.latestRev, undefined, activeConversationId())}
        onOpenPullRequest={(pullRequestId) => void openPullRequest(workspaceId, pullRequestId)}
        onOpenRepoDiff={(repo) => selectTool("diff", repo.workspaceRepoId)}
        onOpenRepoEditor={(repo) => selectTool("editor", repo.workspaceRepoId)}
        onUpdateRepoBase={(repo, baseRef) => updateSessionRepoBase(repo.workspaceRepoId, baseRef)}
        onClose={() => setInspectorOpen(false)}
      />
    );
  };

  const CenterPaneHeader = () => {
    const slot = centerHeaderSlot;
    const stacked = stackedHeader;
    const floating = () => floatingChatToolbarHeight() > 0 && !stacked();
    return (
      <View class={floating() ? "absolute left-0 right-0 top-0 z-10" : "shrink-0 bg-dev-canvas"}
        onLayout={({ bounds }) => canvasWidth.set(Math.round(bounds.size.width))}>
        <TitleBar class="h-[52px] shrink-0 items-center gap-1.5 pr-3"
          style={{ paddingLeft: sidebarOpen() && sidebarDocked() ? 12 : Math.max(12, windowControlInset()) }}>
          <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
            {!sidebarOpen() && <WorkspacePicker placement="toolbar" />}
            <SidebarToggle labels={slot()?.sidebarToggleLabel?.()} />
            {page() === "sessions" && activeWorkspace() && <ThreadsNewButton compact={compactHeader()} />}
            {!workspacePage() && sidebarSlot()?.create && (
              <Button accessibilityLabel={page() === "wiki" ? "New Wiki Entry" : "New General Chat"}
                class={`${glassControlClass} h-8`} style={glassControlStyle}
                disabled={sidebarSlot()?.createDisabled?.()}
                onPress={() => sidebarSlot()?.create?.()}>
                <Icon name="plus" size={14} color={token("dev-link")} />
                {!compactHeader() && windowSize().width >= 900 && <Text class="text-[12px] font-medium text-dev-foreground">
                  {page() === "wiki" ? "New Entry" : "New Chat"}
                </Text>}
              </Button>
            )}
            {page() === "editor" && editorSession() && (
              <Button accessibilityLabel="Back to session" onPress={() => backToSession()} class={glassPillClass} style={glassStyle()}>
                <Icon name="arrowLeft" size={12} />
                <Text class="text-[11.5px] font-medium text-dev-body">Session</Text>
              </Button>
            )}
            {() => slot()?.primary?.()}
          </View>
          {!stacked() && <SectionButtons />}
          <View class="min-w-0 flex-1 flex-row items-center justify-end">
            <View class="shrink-0 flex-row items-center gap-1.5"
              onLayout={({ bounds }) => utilityWidth.set(Math.ceil(bounds.size.width))}>
              {() => slot()?.utilities?.()}
              <WorkspaceUtilities />
              <RightToggle />
            </View>
          </View>
        </TitleBar>
        {stacked() && <View class="h-9 items-center"><SectionButtons /></View>}
        {() => {
          const header = slot();
          if (!header?.leading && !header?.center && !header?.trailing) return null;
          return (
            <View class="min-h-9 shrink-0 flex-row flex-wrap items-center gap-1.5 border-b border-dev-divider px-3 pb-1.5">
              <View class="min-w-0 flex-1 flex-row items-center gap-1.5">{header.leading?.()}</View>
              {header.center?.()}
              {header.trailing?.()}
            </View>
          );
        }}
      </View>
    );
  };

  const renderRightPaneSlotContent = (slot: RightPaneSlot, docked: boolean) => {
    const headerCls = `h-[52px] shrink-0 items-center gap-1.5 px-2.5 ${slot.headerBorder?.() ? "border-b border-dev-divider" : ""} ${slot.headerClass?.() ?? ""}`;
    return (
      <>
        {slot.header && (docked && columnTitleBar() ? (
          <TitleBar class={headerCls}>
            {slot.header()}
          </TitleBar>
        ) : (
          <View class={`flex-row ${headerCls}`}>
            {slot.header()}
          </View>
        ))}
        {slot.render()}
      </>
    );
  };

  const HostUpdateBanner = () => (
    <>
      {() => hostUpdateVisible() ? (
        <View
          class="shrink-0 flex-row items-center justify-between gap-3 border-b border-dev-caution/35 bg-dev-caution/10 pr-3 py-1.5"
          style={{ paddingLeft: columnTitleBar() ? Math.max(12, windowControlInset()) : 12 }}
        >
          <View testID="host-update-message" class="min-w-0 flex-1 flex-row items-center justify-center gap-2">
            <Icon name="alert" size={13} color={token("dev-caution")} />
            <Text testID="host-update-text" class="truncate text-[11.5px] text-dev-caution">
              A newer Devcroft host is installed. Restart the host to apply backend updates (running agents and terminals will stop).
            </Text>
          </View>
          <View class="shrink-0 flex-row items-center gap-1.5">
            <Button
              accessibilityLabel="Restart Devcroft host"
              disabled={hostRestartPending()}
              onPress={() => void restartHost()}
              class="h-6 items-center justify-center rounded border border-dev-caution/35 bg-dev-caution/10 px-2.5 hover:bg-dev-caution/16"
            >
              <Text class="text-[11px] font-medium text-dev-caution">
                {hostRestartPending() ? "Restarting…" : "Restart Host"}
              </Text>
            </Button>
            <IconButton
              label="Dismiss host update notice"
              icon="close"
              size={11}
              class="h-5 w-5"
              onPress={() => hostUpdateDismissed.set(true)}
            />
          </View>
        </View>
      ) : null}
    </>
  );

  const checkingOut = signal(false);
  const checkoutForEditor = async (repoId: string) => {
    const session = editorSession();
    if (!session || checkingOut()) return;
    checkingOut.set(true);
    try {
      const updated = await checkoutSessionRepo(repoId, session);
      if (!updated || editorSessionId() !== session.summary.sessionId || selectedRepoId() !== null) return;
      if (updated.repos.some((r) => r.workspaceRepoId === repoId && r.checkoutPhase === "ready")) {
        selectWorkspaceRepo(repoId, updated);
      } else showToast("Checkout is not ready.", "error");
    } catch (err) {
      showToast(String(err), "error");
    } finally {
      checkingOut.set(false);
    }
  };

  const renderEditorSidebar = () => {
    const ws = activeWorkspace();
    if (!ws) return null;
    const wsId = ws.summary.workspaceId;
    const currentRepoSelection = selectedRepoId();
    const hasSelection = currentRepoSelection !== null;
    const repo = selectedWorkspaceRepo();
    const chooseRepo = (id: string) => {
      const session = editorSession();
      const ready = session?.repos.some((r) => r.workspaceRepoId === id && r.checkoutPhase === "ready");
      selectWorkspaceRepo(id, ready ? session : undefined);
    };
    const targetRepoId = repo?.workspaceRepoId ?? "";
    const rKey = repoExplorerKey();
    const fileListState = hasSelection ? editorStore.fileListsByRepo()[rKey] : undefined;
    const openTabs = hasSelection ? (editorStore.openTabsByRepo()[rKey] ?? []) : [];
    const savedTab = hasSelection ? editorStore.activeTabByRepo()[rKey] : undefined;
    const activeFilePath = savedTab && openTabs.includes(savedTab) ? savedTab : (openTabs[0] ?? "");
    const fileCount = (fileListState?.entries ?? []).filter((e) => !e.isDir).length;
    const scope = editorScope();
    const sessionId = editorSessionId();
    const refreshCurrentFiles = () => {
      if (hasSelection) void editorStore.loadFiles(scope, wsId, sessionId, targetRepoId);
      if (sessionId) void editorStore.refreshOpenBuffersForSession(wsId, sessionId);
    };
    const syncAllRepos = async () => {
      if (refreshingRepos()) return;
      repoPickerOpen.set(false);
      refreshingRepos.set(true);
      try {
        const updated = await WorkspaceHost.refreshRepoIndex({ workspaceId: wsId });
        activeWorkspace.set(updated);
        refreshCurrentFiles();
      } finally {
        refreshingRepos.set(false);
      }
    };
    return (
      <View class="min-h-0 flex-1">
        <View class="shrink-0 flex-row items-center gap-1.5 px-2 pb-1">
          <View class="min-w-0 flex-1">
            <Menu
              placement="bottom"
              open={repoPickerOpen()}
              onOpenChange={({ open }) => repoPickerOpen.set(open)}
              offset={4}
              popupClass={`${workspaceSurfaceClass} w-[236px] gap-0.5 rounded-xl p-1.5 shadow-2xl`}
              trigger={(
                <View
                  role="button"
                  accessibilityLabel="Select repository"
                  class="h-[30px] flex-row items-center gap-1.5 rounded-[10px] border border-dev-divider bg-dev-row px-2 hover:bg-dev-row-hover"
                >
                  <Icon name={!hasSelection ? "grid" : repo ? "folder" : "layers"} size={12} color={hasSelection ? token("dev-link") : token("dev-caption")} />
                  <Text class={`min-w-0 flex-1 line-clamp-1 font-mono text-[11.5px] font-medium ${hasSelection ? "text-dev-foreground" : "text-dev-muted"}`}>
                    {!hasSelection ? "Select repository…" : repo ? repo.repoName : "Workspace Root"}
                  </Text>
                  <Icon name="chevron" size={10} color={token("dev-caption")} />
                </View>
              )}
            >
              <View class="flex-row items-center justify-between px-2 py-1">
                <Text class="text-[10px] font-semibold uppercase tracking-wide text-dev-subtle">
                  Repositories
                </Text>
                <Text class="font-mono text-[10px] text-dev-placeholder">{activeRepos().length}</Text>
              </View>
              {activeRepos().map((item) => {
                const isSelected = currentRepoSelection === item.workspaceRepoId;
                return (
                  <MenuItem
                    accessibilityLabel={item.repoName}
                    class="flex-row items-center gap-2 rounded-lg px-2 py-1.5 focus:bg-dev-hover hover:bg-dev-hover"
                    onSelect={() => chooseRepo(item.workspaceRepoId)}
                  >
                    <Icon name="folder" size={12} color={isSelected ? token("dev-link") : token("dev-caption")} />
                    <View class="min-w-0 flex-1 gap-0.5">
                      <Text class={`line-clamp-1 font-mono text-[11.5px] ${isSelected ? "font-semibold text-dev-foreground" : "text-dev-body"}`}>
                        {item.repoName}
                      </Text>
                      <View class="flex-row items-center gap-1">
                        <Icon name="branch" size={9} color={token("dev-caption")} />
                        <Text class="font-mono text-[10px] text-dev-caption">
                          {item.defaultBranch || "main"}
                          {item.indexedCommitSha ? ` · ${shortSha(item.indexedCommitSha)}` : ""}
                        </Text>
                      </View>
                    </View>
                    {isSelected && <Icon name="check" size={11} color={token("dev-positive")} />}
                  </MenuItem>
                );
              })}
              <View class="my-1 h-px bg-dev-divider" />
              <MenuItem
                accessibilityLabel="Workspace Root"
                class="flex-row items-center gap-2 rounded-lg px-2 py-1.5 focus:bg-dev-hover hover:bg-dev-hover"
                onSelect={() => selectWorkspaceRepo("")}
              >
                <Icon name="layers" size={12} color={currentRepoSelection === "" ? token("dev-link") : token("dev-caption")} />
                <View class="min-w-0 flex-1 gap-0.5">
                  <Text class={`line-clamp-1 font-mono text-[11.5px] ${currentRepoSelection === "" ? "font-semibold text-dev-foreground" : "text-dev-body"}`}>
                    Workspace Root
                  </Text>
                  <Text class="font-mono text-[10px] text-dev-caption">AGENTS.md · skills/</Text>
                </View>
                {currentRepoSelection === "" && <Icon name="check" size={11} color={token("dev-positive")} />}
              </MenuItem>
              <View class="my-1 h-px bg-dev-divider" />
              <MenuItem
                accessibilityLabel="Sync all repositories"
                class="flex-row items-center gap-2 rounded-lg px-2 py-1.5 focus:bg-dev-hover hover:bg-dev-hover"
                onSelect={() => void syncAllRepos()}
              >
                <Icon name="refresh" size={11} color={token("dev-link")} />
                <Text class="text-[11px] font-medium text-dev-link">
                  {refreshingRepos() ? "Refreshing…" : "Refresh all repositories"}
                </Text>
              </MenuItem>
            </Menu>
          </View>
          {hasSelection && (
            <IconButton
              label="Refresh repository files"
              icon="refresh"
              size={12}
              class="h-[30px] w-[30px] rounded-[10px] border border-dev-divider bg-dev-row"
              color={token("dev-muted")}
              onPress={refreshCurrentFiles}
            />
          )}
        </View>

        {editorSession()?.summary.cleanupPhase === "active" && !hasSelection && (
          <MenuButton accessibilityLabel="Check out to edit" disabled={checkingOut()}
            class="mx-2 h-7 flex-row items-center gap-1 rounded px-1 hover:bg-dev-card"
            items={activeRepos().map((item) => ({ id: item.workspaceRepoId, label: item.repoName }))}
            onSelect={({ id }) => void checkoutForEditor(id)}>
            <Icon name="plus" size={10} />
            <Text class="text-[11px] text-dev-link">{checkingOut() ? "Checking out…" : "Check out to edit"}</Text>
          </MenuButton>
        )}
        {hasSelection ? (
          <>
            <View class="shrink-0 flex-row items-center justify-between px-3 pb-1 pt-2">
              <View class="flex-row items-center gap-1.5">
                <Text class="text-[10px] font-semibold uppercase tracking-[0.6px] text-dev-subtle">Files</Text>
                <Text class="font-mono text-[10px] text-dev-placeholder">
                  {fileListState?.loading ? "…" : fileCount}
                </Text>
              </View>
              {repo && (
                <View class="min-w-0 shrink flex-row items-center gap-1">
                  {editorCheckout() && !editorCheckout()?.writeLockAttemptId && <IconButton label="Explorer actions" icon="more" size={12}
                    onPress={() => explorerActions.update((open) => !open)} />}
                  <Menu align="end" open={checkoutPickerOpen()} onOpenChange={({ open }) => checkoutPickerOpen.set(open)}
                    popupClass={`${workspaceSurfaceClass} w-[260px] gap-1 rounded-xl p-1.5 shadow-2xl`}
                    trigger={<View role="button" accessibilityLabel="Editor checkout" class="h-6 min-w-0 shrink flex-row items-center gap-1 rounded-md px-1 hover:bg-dev-row-hover">
                      <Icon name="branch" size={10} color={token("dev-link")} />
                      <Text class="min-w-0 shrink line-clamp-1 font-mono text-[10px] text-dev-muted">{editorBranch() || "main"}</Text>
                      {editorCheckout()?.writeLockAttemptId && <Icon name="lock" size={10} color={token("dev-caution")} />}
                      <Icon name="chevron" size={10} />
                    </View>}>
                    <MenuItem accessibilityLabel="Editor canonical checkout" onSelect={() => selectWorkspaceRepo(editorSourceId() ?? null)}
                      class="flex-row items-center gap-2 rounded-lg px-2 py-1.5 hover:bg-dev-panel">
                      <Icon name="branch" size={11} color={token("dev-positive")} />
                      <Text class="flex-1 font-mono text-[11px] text-dev-body">{repo.defaultBranch || "main"} · default</Text>
                      {!editorSession() && <Icon name="check" size={11} />}
                    </MenuItem>
                    <Text class="px-2 text-[10px] uppercase text-dev-muted">Session checkouts</Text>
                    {() => editorOptions().map((checkout) => {
                      const { session } = checkout;
                      return <MenuItem accessibilityLabel={`Editor checkout: ${session.summary.title}`}
                        onSelect={() => selectWorkspaceRepo(checkout.workspaceRepoId, session)}
                        class="flex-row items-center gap-2 rounded-lg px-2 py-1.5 hover:bg-dev-panel">
                        <Icon name={checkout.writeLockAttemptId ? "lock" : "branch"} size={11} color={token("dev-link")} />
                        <View class="min-w-0 flex-1">
                          <Text class="line-clamp-1 font-mono text-[11px] text-dev-body">{checkout.branchName || "detached"}</Text>
                          <Text class="line-clamp-1 text-[10px] text-dev-muted">{session.summary.title}</Text>
                        </View>
                        {editorSessionId() === session.summary.sessionId && checkout.workspaceRepoId === targetRepoId && <Icon name="check" size={11} />}
                      </MenuItem>;
                    })}
                    {() => (checkoutList.fetching() || checkoutList.failed() || !editorOptions().length) &&
                      <Text class="px-2 py-1 text-[11px] text-dev-muted">{checkoutList.fetching() ? "Loading checkouts…" : checkoutList.failed() ? "Some checkouts could not be loaded." : "No session checkouts"}</Text>}
                  </Menu>
                </View>
              )}
            </View>

            {editorCheckout() ? <CheckoutFiles workspaceId={wsId} sessionId={editorSessionId()} repo={editorCheckout()!}
              repoKey={rKey} store={editorStore} expansion={repoFolderExpansion} filter={query()}
              refreshToken={diffRefreshToken()} actionsOpen={explorerActions()}
              cursorKey={() => isPaneFocused("sidebar") ? effectiveRepoFileCursorKey() : ""}
              onRowRef={(key, node) => { if (node) repoFileRowRefs.set(key, node); else repoFileRowRefs.delete(key); }}
              onOpen={() => { setActivePane("sidebar"); closeSidebarDrawer(); }}
            /> : <EditorFileList
              state={fileListState}
              expansion={repoFolderExpansion}
              repository
              filter={query()}
              activePath={activeFilePath}
              cursorKey={() => isPaneFocused("sidebar") ? effectiveRepoFileCursorKey() : ""}
              onRowRef={(key, node) => { if (node) repoFileRowRefs.set(key, node); else repoFileRowRefs.delete(key); }}
              isDirty={(path) => {
                const buffer = editorStore.buffers()[bufferKeyFor("workspace_root", wsId, "", targetRepoId, path)];
                return !!buffer && buffer.content !== buffer.savedContent;
              }}
              onOpen={(path) => {
                editorStore.openFile("workspace_root", wsId, "", targetRepoId, path);
                if (!sidebarDocked()) sidebarOverride.set(false);
              }}
            />}
          </>
        ) : (
          <View class="px-3 py-4">
            <Text class="text-[11.5px] leading-[17px] text-dev-caption">
              Select a repository from the list or dropdown above to browse its files.
            </Text>
          </View>
        )}
      </View>
    );
  };

  const renderArtifactsSidebar = (docked: boolean) => (
    <View ref={(node) => { sidebarScrollClipRef = node; }} class="min-h-0 flex-1">
      {artifactFilter() !== "all" && (
        <Button accessibilityLabel="Clear artifact filter" class="mx-2 h-6 flex-row items-center gap-2 rounded-md bg-dev-link/10 px-2"
          onPress={() => artifactFilter.set("all")}>
          <Text class="flex-1 text-[11px] text-dev-link">Filtered · {artifactFormat(artifactFilter())}</Text>
          <Icon name="close" size={10} color={token("dev-link")} />
        </Button>
      )}
      <Scroll class="min-h-0 flex-1" scrollbar={false} contentClass="gap-0.5 px-1 pt-2 pb-14">
        {() => {
          const list = workspaceArtifacts();
          const entries = filteredSidebarArtifacts();
          const today = new Date();
          today.setHours(0, 0, 0, 0);
          const week = new Date(today.getTime());
          week.setDate(week.getDate() - 7);
          const group = (ms: number) => ms >= today.getTime() ? "Today" : ms >= week.getTime() ? "Previous 7 days" : "Older";
          const projectPrefix = (title: string) => title.includes(" · ") ? title.split(" · ", 1)[0] : "";
          const prefixes = new Map<string, number>();
          for (const { title } of entries) {
            const prefix = projectPrefix(title);
            if (prefix) prefixes.set(prefix, (prefixes.get(prefix) ?? 0) + 1);
          }
          const selectArtifact = (artifact: ArtifactSummaryDto) => {
            artifactCursorId.set(artifact.artifactId);
            openArtifact(list!.workspaceId, artifact.artifactId, artifact.latestRev);
            if (!docked) sidebarOverride.set(false);
          };
          return (
            <>
              {!!artifactListError() && (
                <View class="gap-2 p-2.5">
                  <Text role="alert" class="text-[12px] text-dev-error-label">Could not load artifacts. {artifactListError()}</Text>
                  <Button class={toolbarButtonClass} onPress={() => artifactVersion.update((n) => n + 1)}>
                    <Text class="text-[11px] text-dev-body">Retry</Text>
                  </Button>
                </View>
              )}
              {entries.map((artifact, index) => {
                const section = group(artifact.updatedAtMs);
                const showSection = entries.length > 7 && (!index || group(entries[index - 1].updatedAtMs) !== section);
                const prefix = projectPrefix(artifact.title);
                const muted = (prefixes.get(prefix) ?? 0) > 1;
                const selected = () => selectedArtifact()?.artifactId === artifact.artifactId;
                const cursor = () => isPaneFocused("sidebar") && effectiveArtifactCursorId() === artifact.artifactId && !selected();
                return (
                  <>
                    {showSection && <Text class="px-3 pb-1 pt-2 text-[11px] font-semibold text-dev-caption">{section}</Text>}
                    <Button
                      ref={bindMapRef(artifactRowRefs, artifact.artifactId)}
                      accessibilityLabel={artifact.title}
                      class={`${sidebarRowBase} min-h-8 flex-row items-center gap-2 ${sidebarRowTone(selected(), cursor())}`}
                      selected={selected()}
                      onPress={() => selectArtifact(artifact)}
                    >
                      <Icon name={artifact.mimeType === "text/markdown" ? "fileCode" : "code"} size={13}
                        color={artifact.mimeType === "text/markdown" ? token("dev-positive") : token("dev-link")} />
                      <Text class="min-w-0 flex-1 line-clamp-2 text-[12.5px] text-dev-body">
                        {muted && <Text class="text-dev-caption">{prefix} · </Text>}{muted ? artifact.title.slice(prefix.length + 3) : artifact.title}
                      </Text>
                      <Text class="font-mono text-[10.5px] text-dev-caption">{formatRelativeTime(artifact.updatedAtMs)}</Text>
                    </Button>
                  </>
                );
              })}
              {!entries.length && !artifactListError() && (
                <Text class="px-2.5 py-3 text-[12px] text-dev-caption">
                  {!list ? "Loading artifacts…" : activeArtifacts().length ? "No matching artifacts" : "No artifacts in this workspace"}
                </Text>
              )}
            </>
          );
        }}
      </Scroll>
    </View>
  );

  const renderSessionsSidebar = () => (
    <View ref={(node) => { sidebarScrollClipRef = node; }} class="min-h-0 flex-1">
      <Scroll class="min-h-0 flex-1" fadingEdgeLength={{ start: 12, end: 12 }} scrollbar={false} contentClass="gap-1.5 px-2 pt-1.5 pb-[68px]"
        style={{ maskImage: "linear-gradient(to top, transparent 6px, black 42px)" }}>
        {() => renderThreadsSidebarList()}
      </Scroll>
    </View>
  );

  const SidebarContent = (sidebar: { docked: boolean }) => (
    <View class="relative min-h-0 flex-1">
      <WorkspaceSidebarControls />
      <View class="min-h-0 flex-1">
        {() => {
          const slot = sidebarSlot();
          if (slot) return slot.render();
          if (page() === "editor" && activeWorkspace()) return renderEditorSidebar();
          if (page() === "artifacts") return renderArtifactsSidebar(sidebar.docked);
          if (page() === "sessions") return renderSessionsSidebar();
          return null;
        }}
      </View>
    </View>
  );

  // Mount General sections on first use so navigation retains drafts and scroll positions.
  effect(() => {
    if (wikiMounted())
      wikiScreen.set(
        untracked(() =>
          createWikiView({
            onChoose: closeSidebarDrawer,
            get target() {
              return wikiTarget();
            },
            drafts: wikiDrafts,
            get visible() {
              return page() === "wiki";
            },
            onSelectedChange: (slug) => activeWikiSlug.set(slug),
          }),
        ),
      );
  });

  effect(() => {
    if (chatMounted()) {
      chatScreen.set(
        untracked(() =>
          createGeneralChatsView({
            get visible() { return page() === "general-chats"; },
            get today() { return sidebarDay(); },
            onChoose: closeSidebarDrawer,
            get profiles() {
              return profiles();
            },
            get defaultProfileId() {
              return activeProfile()?.profileId ?? "";
            },
            get target() {
              return generalChatTarget();
            },
            onVisibleConversation: (id) => generalConversation.set(id),
            unreadAttempt,
            onResultSeen,
            onOpenWiki: openWikiEntry,
            onOpenProfiles: () =>
              batch(() => {
                settingsSection.set("Profiles & Providers");
                navigate("settings");
              }),
          }),
        ),
      );
    }
  });

  // Only route identity owns the lifetime of a screen. Its props stay reactive
  // when events replace a workspace, session, or conversation snapshot.
  effect(() => {
    const destination = page();
    const tabs = workspaceTabs();
    const workspaceId = tabs.workspaceId;
    if (destination === "tasks" && workspaceId) {
      routedScreen.set(
        untracked(() =>
          createTasksView({
            get tab() {
              return tabs.tasks;
            },
            get workspace() {
              return activeWorkspace()!;
            },
            get taskId() {
              return selectedTaskId();
            },
            get revision() {
              return taskRevision();
            },
            get width() {
              return windowSize().width;
            },
            get sidebarOpen() {
              return sidebarOpen();
            },
            onSidebarOpen: (open) => sidebarOverride.set(open),
            get inspectorOpen() { return inspectorOpen(); },
            onInspectorOpen: setInspectorOpen,
            onSelect: (taskId) => selectedTaskId.set(taskId),
            onNewSession: (task) => openSessionDraft(task.summary, undefined, task),
            onRunSubtask: async (sessionId, parent, subtask) => {
              const session = await WorkspaceHost.getSession({ workspaceId, sessionId });
              if (activeWorkspaceIdRef === workspaceId && page() === "tasks" && selectedTaskId() === parent.summary.taskId) {
                runSubtask(session, parent, subtask);
              }
            },
            onStartTask: startTaskSession,
            onOpenSession: openTaskSession,
            onOpenArtifact: (id, rev) => openArtifact(workspaceId, id, rev),
            onOpenPullRequest: (id) => void openPullRequest(workspaceId, id),
          }),
        ),
      );
    } else if (destination === "pull-requests" && prSurface()) {
      routedScreen.set(
        untracked(() =>
          createPullRequestView({
            get tab() {
              return tabs.prs;
            },
            onOpenTask: openTask,
            onOpenSession: openTaskSession,
            get workspace() {
              return activeWorkspace()!;
            },
            get instances() {
              return activeProfile()?.providerInstances ?? [];
            },
            get target() {
              return prTarget();
            },
            get width() {
              return windowSize().width;
            },
            get sidebarOpen() {
              return sidebarOpen();
            },
            onSidebarOpen: (open) => sidebarOverride.set(open),
            get inspectorOpen() { return inspectorOpen(); },
            onInspectorOpen: setInspectorOpen,
            onOpenWiki: openWikiEntry,
            onOpenArtifactRevision: (id, rev) => {
              const workspaceId = activeWorkspace()?.summary.workspaceId;
              if (workspaceId) openArtifact(workspaceId, id, rev);
            },
            onAddPullRequest: () => addPrWorkspace.set(activeWorkspace()),
            onSelectedChange: (prId) => activePrId.set(prId),
            onVisibleReview: (prId, id) => {
              visiblePr.set(prId);
              reviewConversation.set(id);
            },
            unreadAttempt,
            onResultSeen,
            onOpenWatchRules: () =>
              batch(() => {
                settingsSection.set("PR Watch Rules");
                navigate("workspace-settings");
              }),
          }),
        ),
      );
    } else if (destination === "editor" && workspaceId && selectedRepoId() !== null) {
      routedScreen.set(
        untracked(() =>
          createSharedEditor({
            get workspaceId() {
              return artifactWorkspaceId();
            },
            get repo() {
              return selectedWorkspaceRepo();
            },
            get session() {
              return editorSession();
            },
            onOpenThread: backToSession,
            lockOwner: (attemptId) => lockOwner(attemptId, artifactWorkspaceId(), editorSessionId()),
            actions: EditorActions,
            get onAsk() {
              return selectedWorkspaceRepo() ? askAboutFile : undefined;
            },
            store: editorStore,
            onDirtyChange: (dirty, save) => {
              repoDirty.set(dirty);
              saveRepoFile = save;
            },
          }),
        ),
      );
    } else if (destination === "artifacts" && workspaceId && hasArtifactSelection()) {
      routedScreen.set(
        untracked(() =>
          createArtifactView({
            get tab() {
              return tabs.artifact;
            },
            get workspaceId() {
              return artifactWorkspaceId();
            },
            selection: selectedArtifact,
            metadata: selectedArtifactMetadata,
            historyVersion: artifactVersion,
            originControls: ArtifactOriginControls,
            onMetadataLoaded: (metadata) => loadedArtifactMetadata.set(metadata),
            onAttach: attachArtifactSelection,
            onOpenRevision: openArtifact,
          }),
        ),
      );
    } else if (destination === "sessions" && workspaceId && sessionDiffOpen()) {
      routedScreen.set(
        untracked(() =>
          createSessionDiff({
            onClose: returnToSessionChat,
            onChatStart: () => {
              chatStartRequest.set(activeConversationId());
              returnToSessionChat();
            },
            onEditor: () => selectTool("editor"),
            onToggleChat: () => setInspectorOpen(!inspectorOpen()),
            get chatOpen() {
              return inspectorOpen();
            },
            onToggleSidebar: () => sidebarOverride.set(!sidebarOpen()),
            onSearch: () => actionRegistry.run("search.code"),
            get provisional() {
              return (
                hasBackgroundWork(sessionInspectorMainSummary()) ||
                activeSession()!.childConversations.some(hasBackgroundWork)
              );
            },
            workspaceId,
            get session() {
              return activeSession()!;
            },
            get attempts() {
              return activeSnapshot()?.attempts ?? [];
            },
            get initialRepoId() {
              return toolInitialRepoId();
            },
            get initialMode() {
              return diffInitialMode();
            },
            get initialAttemptId() {
              return diffInitialAttemptId();
            },
            get refreshToken() {
              return diffRefreshToken();
            },
            onReferenceInChat: (token) => {
              const convId = activeConversationId();
              if (convId) {
                drafts.update((prev) => ({ ...prev, [convId]: `${prev[convId] ?? ""}${token}` }));
              }
              setInspectorOpen(true);
            },
            get sidebarOpen() {
              return sidebarOpen();
            },
          }),
        ),
      );
    } else {
      routedScreen.set(null);
    }
  });

  return (
    <View
      ref={(node) => registerNormalFocusSink(node)}
      focusable
      class={`min-h-0 flex-1 antialiased ${rootWindowSurfaceClass()}`}
    >
      {!columnTitleBar() && (
        <TitleBar class="h-[52px] shrink-0 items-center gap-2 px-2">
          {hasConnection() && <WorkspacePicker />}
          <DevBadge />
          <View class="flex-1" />
          {hasConnection() && <WorkspaceUtilities />}
        </TitleBar>
      )}
      <HostUpdateBanner />

      {() => connectionError() ? (
        <View class="min-h-0 flex-1 items-center justify-center p-6">
          <View class="w-full max-w-[460px] gap-3 rounded-2xl corner-squircle border border-dev-negative/35 bg-dev-panel p-5">
            <Text class="text-[15px] font-semibold text-dev-foreground">Unable to connect to Devcroft Host</Text>
            <Text role="alert" class="text-[12px] leading-[18px] text-dev-error">{connectionError()}</Text>
            <View class="flex-row flex-wrap items-center gap-2">
              <Button
                accessibilityLabel="Retry host connection"
                disabled={hostRestartPending()}
                onPress={() => void connectToHost()}
                class="h-8 items-center justify-center self-start rounded-lg bg-dev-foreground px-3.5 hover:bg-dev-action-hover"
              >
                <Text class="text-[12px] font-semibold text-dev-on-primary">Retry Connection</Text>
              </Button>
              <Button
                accessibilityLabel="Restart host and retry connection"
                disabled={hostRestartPending()}
                onPress={() => void restartHost()}
                class="h-8 items-center justify-center self-start rounded-lg border border-dev-outline bg-dev-card px-3.5 hover:bg-dev-hover"
              >
                <Text class="text-[12px] font-medium text-dev-body">
                  {hostRestartPending() ? "Restarting…" : "Restart Host & Retry"}
                </Text>
              </Button>
            </View>
          </View>
        </View>
      ) : connecting() ? (
        <View class="min-h-0 flex-1 items-center justify-center">
          {showStartupStatus() && <Text class="text-xs text-dev-muted">Opening Devcroft…</Text>}
        </View>
      ) : (
        <View testID="workspace-frame"
          class={`relative min-h-0 flex-1 ${sessionSurfaceOpen() ? `${floatingWorkspaceMarginClass} overflow-hidden rounded-[18px] corner-squircle border border-dev-divider bg-dev-canvas shadow-2xl` : ""}`}
          style={{ filter: headerDialogBlur() }}>
          {() => sessionSurfaceOpen() && sidebarSlot()?.surfaceToolbar?.()}
          {sessionSurfaceOpen() && workspaceMenuOpen() && (sidebarDocked() || !sidebarOpen()) && (
            <View class="absolute left-2 top-2 z-30"><WorkspacePicker placement="toolbar" /></View>
          )}
          {sessionSurfaceOpen() && (headerDialog() === "usage" || headerDialog() === "inbox") && (
            <View class="absolute right-2 top-2 z-30"><WorkspaceUtilities /></View>
          )}
          <View class="relative min-h-0 flex-1 flex-row">
          {() => sidebarOpen() && !sidebarDocked() && (
            <View
              ref={(node) => { sidebarContainerRef = node; }}
              focusable
              onFocusIn={() => {
                const pane = activeSidebarPane();
                if (pane) setActivePane(pane);
              }}
              class={`absolute bottom-0 left-0 top-0 z-30 shrink-0 border-r border-dev-divider shadow-2xl ${chromePaneSurfaceClass()}`}
              style={{ ...(isWindowInactive() ? paneGlassStyle : overlayPaneGlassStyle()), width: Math.min(appSidebarWidth(), windowSize().width - 32) }}
              macos={paneMacosProps}
            >
              {() => {
                const pane = activeSidebarPane();
                return pane ? <PaneFocusRing pane={pane} /> : null;
              }}
              <View class="h-[52px] flex-row items-center justify-between pr-2" style={{ paddingLeft: Math.max(12, windowControlInset()) }}>
                <WorkspacePicker placement="sidebar" />
                <IconButton icon="close" label="Close sidebar" onPress={() => { animateLayout("pane"); sidebarOverride.set(false); }} />
              </View>
              <SidebarContent docked={false} />
            </View>
          )}

          <ResizablePanelGroup
            axis="horizontal"
            handleAccessibilityLabel="Resize sidebar"
            handleClass={sidebarResizeHandleClass}
            class="min-h-0 min-w-0 flex-1"
          >
            <ResizablePanel
              fixed
              size={appSidebarWidth()}
              minSize={SIDEBAR_MIN_WIDTH}
              maxSize={SIDEBAR_MAX_WIDTH}
              visible={sidebarOpen() && sidebarDocked()}
              onResize={({ size }) => setAppSidebarWidth(size)}
              class="min-h-0"
            >
              {() => sidebarOpen() && sidebarDocked() && (
                <View
                  ref={(node) => { sidebarContainerRef = node; }}
                  style={paneGlassStyle}
                  macos={paneMacosProps}
                  focusable
                  class={`relative min-h-0 flex-1 ${chromePaneSurfaceClass()}`}
                  onFocusIn={() => {
                    const pane = activeSidebarPane();
                    if (pane) setActivePane(pane);
                  }}
                >
                  {() => {
                    const pane = activeSidebarPane();
                    return pane ? <PaneFocusRing pane={pane} /> : null;
                  }}
                  {!sessionSurfaceOpen() && <WorkspaceSidebarHeader />}
                  <SidebarContent docked />
                </View>
              )}
            </ResizablePanel>

            <ResizablePanel minSize={300} class="min-h-0 min-w-0 flex-1">
              <View class="relative min-h-0 min-w-0 flex-1 flex-row">
                <ResizablePanelGroup
                  axis="horizontal"
                  class="min-h-0 min-w-0 flex-1"
                  handleAccessibilityLabel={page() === "pull-requests" ? "Resize PR review chat"
                    : page() === "tasks" ? "Resize task inspector" : page() === "artifacts" ? "Resize artifact inspector" : page() === "wiki" ? "Resize wiki inspector" : "Resize session inspector"}
                  handleClass={sidebarResizeHandleClass}
                >
                  <ResizablePanel minSize={180} class="min-h-0 min-w-0 flex-1">
                    <View class={`relative min-h-0 min-w-0 flex-1 ${isSessionSelected() && !sessionSurfaceOpen() ? "bg-dev-conversation" : centerPaneSurfaceClass}`}>
                      {focusRingInChatColumn() && <PaneFocusRing pane="center" />}
                      {columnTitleBar() && !sessionSurfaceOpen() && <CenterPaneHeader />}
                      <View class="relative min-h-0 flex-1 flex-row">
                      {keepSessionChat() && (
                        <View class={page() === "sessions" ? "min-h-0 min-w-0 flex-1" : "hidden"}>
                          <PaneErrorBoundary name="Conversation">
                            <ConversationSurface
                              inactive={page() !== "sessions"}
                              workspaceId={artifactWorkspaceId()}
                              snapshot={activeSnapshot()!}
                              session={activeSession()}
                              focusRingInColumn={focusRingInChatColumn()}
                            />
                          </PaneErrorBoundary>
                        </View>
                      )}
                      {wikiMounted() && (
                        <View class={page() === "wiki" ? "min-h-0 min-w-0 flex-1" : "hidden"}>
                          <PaneErrorBoundary name="Wiki">
                            {() => wikiScreen()?.render() ?? null}
                          </PaneErrorBoundary>
                        </View>
                      )}
                      {chatMounted() && (
                        <View class={page() === "general-chats" ? "min-h-0 min-w-0 flex-1" : "hidden"}>
                          <PaneErrorBoundary name="General Chat">{() => chatScreen()?.render() ?? null}</PaneErrorBoundary>
                        </View>
                      )}
                      {() => {
                        if (!workspacePage()) return null;
                        const destination = page();
                        const tabs = workspaceTabs();
                        if (destination === "tasks") {
                          const workspaceId = tabs.workspaceId;
                          if (!workspaceId) return null;
                          return <PaneErrorBoundary name="Tasks">{() => routedScreen()?.render() ?? null}</PaneErrorBoundary>;
                        }
                        if (destination === "pull-requests") {
                          // Keep the review mounted when workspace events replace its snapshot.
                          if (!prSurface()) {
                            return (
                              <View class="flex-1 items-center justify-center p-6">
                                <Text class="text-[13px] text-dev-muted">Select a workspace to review pull requests.</Text>
                              </View>
                            );
                          }
                          return <PaneErrorBoundary name="Pull Requests">{() => routedScreen()?.render() ?? null}</PaneErrorBoundary>;
                        }

                        if (page() === "editor" && artifactWorkspaceId()) {
                          if (selectedRepoId() === null) return (
                            <View class="min-h-0 flex-1 items-center justify-center gap-2">
                              <Text class="text-xs text-dev-caption">Check out a repository to edit it, or browse a read-only mirror.</Text>
                              <Button class={toolbarButtonClass} accessibilityLabel="Browse workspace files"
                                onPress={() => selectWorkspaceRepo(activeRepos()[0]?.workspaceRepoId ?? "")}>
                                <Text class="text-xs text-dev-body">Browse workspace files</Text>
                              </Button>
                            </View>
                          );
                          return <PaneErrorBoundary name="Editor">{() => routedScreen()?.render() ?? null}</PaneErrorBoundary>;
                        }

                        if (page() === "artifacts" && artifactWorkspaceId()) {
                          return hasArtifactSelection() ? (
                            <PaneErrorBoundary name="Artifact">{() => routedScreen()?.render() ?? null}</PaneErrorBoundary>
                          ) : (
                            <View class="flex-1 items-center justify-center p-6">
                              <Text class="text-[13px] text-dev-muted">{artifactListError() ? "Could not load artifacts." : workspaceArtifacts() ? "No artifacts in this workspace" : "Loading artifacts…"}</Text>
                            </View>
                          );
                        }

                        const workspaceId = artifactWorkspaceId();
                        if (!workspaceId) {
                          return (
                            <OnboardingView
                              dataDir={dataDir()}
                              profiles={profiles()}
                              onDataDirChanged={(info) => dataDir.set(info)}
                              onProfileCreated={async () => {
                                await reloadProfilesAndWorkspaces();
                              }}
                              onWorkspaceCreated={(created) => activateWorkspaceState(created)}
                            />
                          );
                        }

                        if (sessionDiffOpen()) {
                          return <PaneErrorBoundary name="Session Diff">{() => routedScreen()?.render() ?? null}</PaneErrorBoundary>;
                        }

                        if (sessionDraft()) {
                          return (
                            <View class="min-h-0 min-w-0 flex-1">
                              <DraftTaskPicker />
                              <ConversationSurface workspaceId={workspaceId} session={null} />
                            </View>
                          );
                        }

                        if (!conversationLoaded()) {
                          return (
                            <View class="min-w-0 flex-1 items-center justify-center gap-3 p-6">
                              {selectedEntry() ? (
                                <Text class="text-sm text-dev-muted">{actionError() || "Loading session…"}</Text>
                              ) : (
                                <Button
                                  accessibilityLabel="Start New Session"
                                  onPress={() => openSessionDraft()}
                                  class="h-8 flex-row items-center gap-1.5 rounded-lg bg-dev-foreground px-3.5 hover:bg-dev-action-hover"
                                >
                                  <Icon name="plus" size={12} color={token("dev-caption")} />
                                  <Text class="text-[12px] font-semibold text-dev-on-primary">New Session</Text>
                                </Button>
                              )}
                            </View>
                          );
                        }

                        return null;
                      }}
                      </View>
                      <NavigationStatusBar
                        paneShortcuts={paneShortcuts}
                        branch={!workspacePage() ? undefined : page() === "editor" ? editorBranch() : activeSession()?.repos[0]?.branchName}
                        viewLabel={workspacePage() ? tabNames[page() as keyof typeof tabNames] : currentGlobalDestination()?.label}
                        onHelp={() => toggleHeaderDialog("keybindingsHelp")}
                        commandOpen={workspaceCommandOpen()}
                        onCommands={() => { if (!modalOpen() && !headerDialog()) workspaceCommandOpen.set(true); }}
                        onCloseCommand={() => workspaceCommandOpen.set(false)}
                        onQuit={() => {
                          if (sessionSurfaceOpen()) returnToSessionChat();
                          else if (terminalOpen()) terminalOpen.set(false);
                          else if (page() === "pull-requests" && activePrId()) prTarget.set({ pullRequestId: "", nonce: ++prTargetNonce });
                          else navigate("sessions");
                        }}
                        registry={actionRegistry}
                        settingsOpen={!!settingsPage()}
                        onPress={() => batch(() => {
                          settingsSection.set("Keybindings");
                          navigate("settings");
                        })}
                      />
                    </View>
                  </ResizablePanel>
                  <ResizablePanel
                    fixed
                    size={appInspectorWidth.width()}
                    minSize={INSPECTOR_MIN_WIDTH}
                    maxSize={INSPECTOR_MAX_WIDTH}
                    visible={inspectorDocked() && rightOpen()}
                    onResize={({ size }) => appInspectorWidth.resize(size)}
                    class="min-h-0"
                  >
                    {inspectorDocked() && <InspectorContent />}
                  </ResizablePanel>
                </ResizablePanelGroup>
                {!inspectorDocked() && <InspectorContent />}
              </View>
            </ResizablePanel>
          </ResizablePanelGroup>
          </View>
        </View>
      )}

      {!desktopAvailable && settingsPage() && <SettingsDialog />}
      <PaneErrorBoundary name="Terminal">
        <TerminalDrawer open={terminalOpen()} selection={terminalSelection()}
          onSelect={selectTerminal} repos={workspacePage() ? activeRepos() : []} workspace={workspacePage() ? activeWorkspace() : null}
          onClose={() => terminalOpen.set(false)} />
      </PaneErrorBoundary>
      <ProviderLoginDialog target={providerLogin()} onClose={() => providerLogin.set(null)} />
      {() => headerDialog() === "switcher" && (
        <CommandPalette
          groups={paletteGroups()}
          registry={actionRegistry}
          preset={navigationPreset()}
          workspaceId={workspacePage() ? activeWorkspace()?.summary.workspaceId : undefined}
          profiles={profiles().map((p) => ({ profileId: p.profileId, name: p.name }))}
          repoNameById={Object.fromEntries((activeWorkspace()?.repos ?? []).map((r) => [r.workspaceRepoId, r.repoName]))}
          initialQuery={paletteInitialQuery()}
          onOpenWiki={openWikiEntry}
          onOpenTask={openTask}
          onOpenGeneralChat={openGeneralChat}
          onOpenPullRequest={(wsId, prId) => { void openPullRequest(wsId, prId); }}
          onClose={() => closeHeaderDialog("switcher")}
        />
      )}
      {() => headerDialog() === "keybindingsHelp" && (
        <KeybindingsHelpModal
          registry={actionRegistry}
          onOpenSettings={() => {
            closeHeaderDialog("keybindingsHelp");
            batch(() => {
              settingsSection.set("Keybindings");
              navigate("settings");
            });
          }}
          onClose={() => closeHeaderDialog("keybindingsHelp")}
        />
      )}

      {() => {
        const mode = codeSearchMode();
        if (!mode) return null;
        return untracked(() => {
          const ws = activeWorkspace();
          if (!ws) return null;
          const session = isSessionSelected() ? activeSession() : page() === "editor" ? editorSession() : null;
          const repos = session
            ? session.repos
                .filter((r) => r.checkoutPhase === "ready")
                .map((r) => ({ workspaceRepoId: r.workspaceRepoId, repoName: r.repoName }))
            : ws.repos
                .filter((r) => !r.removedAtMs)
                .map((r) => ({ workspaceRepoId: r.workspaceRepoId, repoName: r.repoName }));
          return (
            <CodeSearchDialog
              mode={mode}
              workspaceId={ws.summary.workspaceId}
              sessionId={session?.summary.sessionId ?? ""}
              repos={repos}
              onClose={() => codeSearchMode.set(null)}
              onOpenFile={(repoId, relPath) => openEditorFile(session ?? null, repoId, relPath)}
            />
          );
        });
      }}

      {() => createWorkspaceOpen() && (
        <CreateWorkspaceDialog
          profiles={profiles()}
          workspaces={workspaces()}
          dataDir={dataDir()?.activeDir ?? connection()?.dataDir ?? ""}
          onClose={() => createWorkspaceOpen.set(false)}
          onOpenProfiles={() => batch(() => { settingsSection.set("Profiles & Providers"); navigate("settings"); })}
          onCreated={(ws) => {
            createWorkspaceOpen.set(false);
            activateWorkspaceState(ws);
          }}
        />
      )}

      {() => {
        const ws = addPrWorkspace();
        if (!ws) return null;
        return (
          <AddPullRequestDialog
            workspace={ws}
            onClose={() => addPrWorkspace.set(null)}
            onAdded={(pr) => {
              batch(() => {
                addPrWorkspace.set(null);
                if (ws.summary.workspaceId !== activeWorkspace()?.summary.workspaceId) return;
                prTarget.set({ pullRequestId: pr.pullRequestId, nonce: ++prTargetNonce });
                page.set("pull-requests");
              });
            }}
            onConfigureRules={() => {
              batch(() => {
                addPrWorkspace.set(null);
                settingsSection.set("PR Watch Rules");
                navigate("workspace-settings");
                if (ws.summary.workspaceId !== activeWorkspace()?.summary.workspaceId) settingsTarget.set(ws);
              });
            }}
          />
        );
      }}

      {() => {
        const dialog = createChildDialog();
        if (!dialog) return null;
        return untracked(() => {
          const ws = activeWorkspace();
          const session = dialog.session ?? activeSession();
          if (!ws || !session) return null;
          const profile = activeProfile();
          const main = activeSnapshot();
          const initialSelection = main?.summary.conversationId === session.mainConversationId
            ? currentSelectionForConversation(main)
            : modelSelections()[session.mainConversationId] ?? defaultSessionSelection(ws);
          return (
            <CreateChildThreadDialog
              initialTitle={dialog.title}
              initialPrompt={dialog.prompt}
              workspaceRepos={activeRepos()}
              workspaceId={ws.summary.workspaceId}
              session={session}
              profile={profile}
              preferAlternateProviderId={dialog.preferAlternateProviderId}
              initialSelection={initialSelection}
              onClose={() => createChildDialog.set(null)}
              onCreated={(createdSnap) => {
                const wsId = ws.summary.workspaceId;
                const sessionId = session.summary.sessionId;
                batch(() => {
                  createChildDialog.set(null);
                  if (page() === "tasks") openTaskSession(sessionId, createdSnap.summary.conversationId);
                  activeSessionThreadId.set(createdSnap.summary.conversationId);
                  activeSnapshot.set(createdSnap);
                  tool.set(undefined);
                  toolInitialRepoId.set(undefined);
                });
                void loadSession(wsId, sessionId, createdSnap.summary.conversationId);
                void refreshWorkspace(wsId);
              }}
            />
          );
        });
      }}

      {() => {
        const dialog = startReviewDialog();
        if (!dialog) return null;
        return untracked(() => {
          const ws = activeWorkspace();
          const session = activeSession();
          if (!ws || !session) return null;
          const profile = activeProfile();
          const main = activeSnapshot();
          const initialSelection = main?.summary.conversationId === session.mainConversationId
            ? currentSelectionForConversation(main)
            : modelSelections()[session.mainConversationId] ?? defaultSessionSelection(ws);
          return (
            <StartReviewDialog
              workspaceId={ws.summary.workspaceId}
              session={session}
              profile={profile}
              initialTargetRepos={dialog.targetRepos}
              initialSelection={initialSelection}
              onClose={() => startReviewDialog.set(null)}
              onStarted={(result) => {
                const wsId = ws.summary.workspaceId;
                const sessionId = session.summary.sessionId;
                const reviewConv = result.conversation;
                batch(() => {
                  startReviewDialog.set(null);
                  tool.set(undefined);
                  toolInitialRepoId.set(undefined);
                  if (reviewConv) {
                    activeSessionThreadId.set(reviewConv.summary.conversationId);
                    activeSnapshot.set(reviewConv);
                  }
                });
                void loadSession(wsId, sessionId, reviewConv?.summary.conversationId);
                void refreshWorkspace(wsId);
              }}
            />
          );
        });
      }}

      {() => {
        const target = cleanupDialog();
        return target && <ConversationCleanupDialog
          workspaceId={target.workspaceId}
          target={target}
          onClose={() => cleanupDialog.set(null)}
          onCompleted={() => {
            cleanupDialog.set(null);
            if (target.workspaceId !== activeWorkspaceIdRef) return;
            if (target.mode === "archive") {
              void loadSession(target.workspaceId, target.id);
              void refreshWorkspace(target.workspaceId);
            } else {
              removeDeletedEntry(target.workspaceId, target.id);
            }
          }}
        />;
      }}
    </View>
  );
}
