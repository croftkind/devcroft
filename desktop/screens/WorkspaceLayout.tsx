import { WorkspaceModelPicker } from "./WorkspaceModelPicker";
import { Scroll, Storage, View, batch, cleanup, computed, createMotion, effect, host, keymap, lifecycle, platform, signal, untracked, windowSize, type InputRef, type ScrollRef, type ViewRef } from "nsh";
import { Text, Input, resetAppFontScale, stepAppFontScale } from "./fontScale";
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
import { Button, Dialog, Menu, MenuButton, MenuItem, ResizablePanel, ResizablePanelGroup, TitleBar } from "nsh/base";
import { Menu as DesktopMenu, isAvailable as desktopAvailable, titleBar, windowState } from "nsh/desktop";
import {
  ContentHost,
  HostBridge,
  InboxHost,
  ThreadHost,
  WorkspaceHost,
  TaskHost,
  type TaskSummaryDto,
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
} from "devcroft-next/native";
import { AddPullRequestDialog } from "./AddPullRequestDialog";
import { ArtifactView, artifactFormat, type ArtifactLocation } from "./ArtifactView";
import { maxArtifactAnchors, type ArtifactAnchor, type MessageAnchor } from "./artifactAnchors";
import { CreateChildThreadDialog } from "./CreateChildThreadDialog";
import { CreateWorkspaceDialog } from "./CreateWorkspaceDialog";
import { GeneralChatsView, type GeneralChatTarget } from "./GeneralChatsView";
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
} from "./hostUtils";
import { preferredExternalEditor } from "./editorPreference";
import { RepositoriesHome, RepositoryView } from "./RepositoryView";
import {
  SettingsView,
  globalSettingsSectionMeta,
  workspaceSettingsSectionMeta,
  type SettingsSectionId,
} from "./SettingsView";
import { StartReviewDialog } from "./StartReviewDialog";
import { createPrTabState, PullRequestView, type PullRequestTarget } from "./PullRequestView";
import { ConversationCleanupDialog, type CleanupTarget } from "./ConversationCleanupDialog";
import { SessionDiff, type DiffModeOption } from "./SessionDiff";
import type { FileExcerpt } from "./FileEditor";
import { CheckoutFiles } from "./CheckoutFiles";
import { checkoutOptions } from "./checkoutOptions";
import { ToolsView } from "./ToolsView";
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
import { WikiView, type WikiPageDraft, type WikiTarget } from "./WikiView";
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
  sessionTerminalShortcut,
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
import { createTaskTabState, TasksView } from "./TasksView";
import { UsageLimitsPopover } from "./UsageLimitsPopover";
import { ProviderLoginDialog, type ProviderLoginTarget } from "./ProviderLoginDialog";
import { RepositoryTerminal, type TerminalSelection, terminalShortcut, WorkspaceTerminal } from "./WorkspaceTerminal";
import {
  Icon,
  IconButton,
  INSPECTOR_MIN_WIDTH, INSPECTOR_MAX_WIDTH, sessionInspectorWidth,
  SIDEBAR_MAX_WIDTH,
  SIDEBAR_MIN_WIDTH,
  Spinner,
  runningColor,
  appSidebarWidth,
  centerPaneSurfaceClass,
  continuousCornerStyle,
  glassControlClass,
  glassControlStyle,
  glassPillClass,
  glassPopupClass,
  glassStyle,
  headerIconButtonClass,
  headerPillButtonClass,
  popupMacosProps,
  rightPaneSurfaceClass,
  segmentedToolbarClass,
  setAppSidebarWidth,
  sidebarFilterClass, paneSurfaceClass, paneGlassStyle, paneMacosProps,
  sidebarIconColor,
  sidebarResizeHandleClass,

  toolbarButtonClass,
  workspaceSurfaceClass,
  type CenterHeaderSlot,
  type RightPaneSlot,
  type SidebarSlot,
} from "./workspaceUI";

const globalDestinations = [
  { id: "sessions", label: "Workspaces", icon: "grid" },
  { id: "general-chats", label: "General Chats", icon: "chat", menuLabel: "General Chat", description: "Scratch chats across profiles" },
  { id: "wiki", label: "Wiki", icon: "book", menuLabel: "Knowledge Wiki", description: "Local markdown vault" },
  { id: "tools", label: "Tools", icon: "tool", menuLabel: "Tools", description: "JSON · Base64 · JWT" },
  { id: "settings", label: "Settings", icon: "settings" },
] as const;

type Page = (typeof globalDestinations)[number]["id"] | "tasks" | "repositories" | "artifacts" | "pull-requests" | "workspace-settings";

type HeaderDialog = "terminal" | "switcher" | "inbox" | "usage" | "keybindingsHelp";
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

type SidebarEntry = { id: string; title: string; updatedAtMs: number; session: SessionSummaryDto };

function sidebarSessionStatus(session: SessionSummaryDto, unread: boolean) {
  if (session.cleanupPhase === "archived") return "archived";
  if (session.uncertainCount || session.blockerCount) return "attention";
  if (session.pendingApprovalCount) return "approval";
  if (session.checkoutFailedCount) return "attention";
  if (session.runningThreadCount) return "running";
  if (unread) return "unread";
  switch (session.latestAttemptStatus) {
    case "completed": return "completed";
    case "failed": return "failed";
    case "cancelled":
    case "interrupted": return "interrupted";
    default: return "inactive";
  }
}

type SidebarSessionStatus = ReturnType<typeof sidebarSessionStatus>;

const sidebarSessionStatusLabels: Record<SidebarSessionStatus, string> = {
  approval: "Waiting for approval",
  attention: "Needs attention",
  running: "Agent running",
  unread: "Unread agent result",
  completed: "Turn completed",
  failed: "Turn failed",
  interrupted: "Turn interrupted",
  inactive: "Inactive",
  archived: "Archived",
};

const hasLiveCheckout = (session: SessionSummaryDto) =>
  session.checkoutReadyCount > 0 && (session.cleanupPhase === "active" || session.cleanupPhase === "confirming");

const sidebarRowBase = "min-w-0 gap-0.5 rounded-[10px] border px-2.5 py-1.5 focus-visible:border-dev-focus";
const sidebarRowTone = (selected: boolean, cursor: boolean) =>
  cursor
    ? "border-dev-cursor bg-dev-cursor-fill"
    : selected
      ? "border-transparent bg-[#ffffff1a]"
      : "border-transparent hover:bg-[#ffffff0f]";
const actionMenuClass = `${glassPopupClass} w-[184px] gap-0.5 rounded-[12px] p-1`;
const actionMenuItemClass = "h-7 flex-row items-center gap-2 rounded-md px-2 focus:bg-[#26262d] hover:bg-[#26262d]";
const windowActionButtonClass = headerIconButtonClass;

function conversationTitle(conversation: ConversationSummaryDto) {
  switch (conversation.kind) {
    case "session_main": return "Main";
    case "session_child": return conversation.title || "Child thread";
    case "session_review": return conversation.title || "Review";
    default: return conversation.title || "Conversation";
  }
}

function UnreadResult(props: { completedAt: number }) {
  const remaining = props.completedAt + 650 - Date.now();
  const justFinished = signal(remaining > 0);
  if (remaining > 0) {
    const timer = setTimeout(() => justFinished.set(false), Math.min(650, remaining));
    cleanup(() => clearTimeout(timer));
  }
  const motion = createMotion({ enter: "popIn" });
  return (
    <View style={motion.style}>
      {justFinished() ? <Icon name="checkCircle" size={13} color="#54d9a3" />
        : <Icon name="mail" size={13} color="#34d399" />}
    </View>
  );
}

function SidebarConversationRow(props: {
  entry: SidebarEntry;
  timestamp: string;
  selected: boolean;
  cursor?: boolean;
  status: SidebarSessionStatus;
  hasUncommittedChanges: boolean;
  rowRef?: (node: ViewRef | undefined) => void;
  clipRef?: () => ViewRef | undefined;
  onPress: () => void;
  onSecondary?: () => void;
  onToggleRead?: () => void;
  unread: boolean;
  completedAt: number;
  onRename?: () => void;
  onArchive?: () => void;
  onDelete?: () => void;
}) {
  const hasHoverActions = !!(props.onRename || props.onArchive || props.onDelete);

  const t = props.entry.session;
  const secondaryNote = (): { text: string; tone: "warn" | "muted" } | null => {
    if (t.uncertainCount > 0) return { text: "uncertain", tone: "warn" };
    if (t.blockerCount > 0) {
      return { text: `${t.blockerCount} ${t.blockerCount === 1 ? "blocker" : "blockers"}`, tone: "warn" };
    }
    if (t.pendingApprovalCount > 0) {
      return { text: `${t.pendingApprovalCount} ${t.pendingApprovalCount === 1 ? "approval" : "approvals"}`, tone: "warn" };
    }
    if (t.checkoutFailedCount > 0) return { text: "checkout failed", tone: "warn" };
    if (t.cleanupPhase === "archived") return { text: "archived", tone: "muted" };
    return null;
  };
  const secondary = secondaryNote();
  const emphasized = props.selected || props.status === "unread";
  const quiet = props.status === "completed" || props.status === "inactive" || props.status === "archived";

  return (
    <View
      ref={props.rowRef}
      style={{ borderCurve: "continuous" }}
      onContextMenu={({ pagePosition }) => {
        void DesktopMenu.popup([
          props.onToggleRead && { label: props.unread ? "Mark as read" : "Mark as unread", onSelect: props.onToggleRead },
          t.cleanupPhase === "active" && { label: "Rename", onSelect: props.onRename },
          t.cleanupPhase === "active" && { label: "Archive", onSelect: props.onArchive },
          { label: "Delete", onSelect: props.onDelete },
        ], pagePosition);
      }}
      class={`group relative min-w-0 gap-0.5 rounded-[10px] border px-[9px] py-1.5 ${
        props.cursor
          ? "border-dev-cursor bg-dev-cursor-fill"
          : props.selected
            ? "border-transparent bg-[#ffffff1c]"
            : "border-transparent hover:bg-[#ffffff0c]"
      }`}
    >
      {!props.selected && !props.cursor && props.unread && (
        <View
          accessibilityElementsHidden
          class="absolute bottom-2 left-0 top-2 w-[2px] rounded-full bg-[#34d399aa]"
        />
      )}
      <View class="relative min-h-5 flex-row items-start gap-1.5">
        <Button
          accessibilityLabel={props.entry.title}
          accessibilityHint={props.hasUncommittedChanges
            ? `${sidebarSessionStatusLabels[props.status]}. Uncommitted changes.`
            : sidebarSessionStatusLabels[props.status]}
          selected={props.selected}
          onPress={props.onPress}
          class="min-w-0 flex-1 flex-row items-start gap-1.5"
        >
          <Text
            class={`min-w-0 flex-1 truncate text-[12.5px] leading-[17px] ${
              emphasized ? "font-medium text-[#f4f4f8]"
                : quiet ? "text-[#d3d4dc] group-hover:text-dev-foreground" : "text-[#dcdce6]"
            }`}
          >
            {props.entry.title}
          </Text>
          {!quiet && (
            <View accessibilityElementsHidden class="h-[17px] w-3 shrink-0 items-center justify-center">
              {props.status === "running" ? (
                <Spinner size={10} color={runningColor} label={sidebarSessionStatusLabels[props.status]} />
              ) : props.status === "attention" ? (
                <Icon name="alert" size={12} color="#d9a441" />
              ) : props.status === "unread" ? (
                <UnreadResult completedAt={props.completedAt} />
              ) : props.status === "approval" ? (
                <Spinner size={10} color="#fbbf24" />
              ) : props.status === "failed" ? (
                <Icon name="failed" size={12} color="#e47b80" />
              ) : (
                <Icon name="pause" size={11} color="#cf996a" />
              )}
            </View>
          )}
        </Button>

        <Text class={`shrink-0 font-mono text-[10px] ${
          emphasized ? "text-[#9292a2]" : "text-[#868894]"
        } ${hasHoverActions ? "group-hover:opacity-0" : ""}`}>
          {props.timestamp}
        </Text>

        {hasHoverActions && (
          <View class="pointer-events-none absolute right-0 top-0 flex-row items-center gap-0.5 rounded-md bg-[#18181de6] pl-1 opacity-0 group-hover:pointer-events-auto group-hover:opacity-100">
            {props.onToggleRead && (
              <Button accessibilityLabel={props.unread ? "Mark as read" : "Mark as unread"}
                onPress={props.onToggleRead} class="h-5 w-5 items-center justify-center rounded hover:bg-[#24242e]">
                <Icon name={props.unread ? "eye" : "mail"} size={12} color="#9ba5b5" />
              </Button>
            )}
            {props.onRename && t.cleanupPhase === "active" && (
              <Button
                accessibilityLabel={`Rename ${props.entry.title}`}
                onPress={props.onRename}
                class="h-5 w-5 items-center justify-center rounded hover:bg-[#24242e]"
              >
                <Icon name="edit" size={11} color="#8e8e9c" />
              </Button>
            )}
            {props.onArchive && t.cleanupPhase === "active" && (
              <Button
                accessibilityLabel={`Archive ${props.entry.title}`}
                onPress={props.onArchive}
                class="h-5 w-5 items-center justify-center rounded hover:bg-[#24242e]"
              >
                <Icon name="archive" size={11} color="#8e8e9c" />
              </Button>
            )}
            {props.onDelete && (
              <Button
                accessibilityLabel={`Delete ${props.entry.title}`}
                onPress={props.onDelete}
                class="h-5 w-5 items-center justify-center rounded hover:bg-[#2d1a1d]"
              >
                <Icon name="trash" size={11} color="#9a8286" />
              </Button>
            )}
          </View>
        )}
      </View>

      {(secondary || props.hasUncommittedChanges) && (
        <Button
          accessibilityLabel={`Open ${props.entry.title}`}
          selected={props.selected}
          onPress={props.onPress}
          class="min-w-0 flex-row items-center gap-1.5"
        >
          {secondary && (
            <Text class={`shrink-0 font-mono text-[10.5px] ${secondary.tone === "warn" ? "text-[#eab854]" : "text-[#898999]"}`}>
              {secondary.text}
            </Text>
          )}
          {secondary && props.hasUncommittedChanges && <Text class="text-[10px] text-[#555561]">·</Text>}
          {props.hasUncommittedChanges && (
            <View class="min-w-0 flex-row items-center gap-1">
              <View accessibilityElementsHidden class="h-[5px] w-[5px] shrink-0 rounded-full bg-[#c58d35]" />
              <Text class="min-w-0 shrink line-clamp-1 font-mono text-[10.5px] text-[#898999]">uncommitted changes</Text>
            </View>
          )}
        </Button>
      )}
    </View>
  );
}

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
  // --- Host connection & global metadata ---
  const connection = signal<ConnectionDto | null>(null);
  const hostReady = signal(false);
  const connectionError = signal("");
  const connecting = signal(true);
  const hostUpdateDismissed = signal(false);
  const hostRestartPending = signal(false);
  const dataDir = signal<DataDirectoryInfoDto | null>(null);
  const profiles = signal<ProfileDto[]>([]);
  const workspaces = signal<WorkspaceSummaryDto[]>([]);
  const providerLogin = signal<ProviderLoginTarget | null>(null);
  const activeWorkspace = signal<WorkspaceDto | null>(null);

  // --- Navigation & selection ---
  const page = signal<Page>("sessions");
  const settingsPage = signal<"settings" | "workspace-settings">();
  const generalChatTarget = signal<GeneralChatTarget>();
  let generalChatTargetNonce = 0;
  const prTarget = signal<PullRequestTarget>();
  let prTargetNonce = 0;
  const activePrId = signal("");
  const wikiTarget = signal<WikiTarget>();
  const activeWikiSlug = signal("");
  const wikiPasting = signal(false);
  const wikiMounted = computed(() => page() === "wiki" || wikiPasting());
  const wikiDrafts = new Map<string, WikiPageDraft>();
  const settingsSection = signal<SettingsSectionId>("Profiles & Usage");
  const selectedEntryId = signal<string>("");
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
  const editorOptions = computed(() => checkoutList.checkouts().filter((r) => r.workspaceRepoId === selectedRepoId()));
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

  const selectWorkspaceRepo = (repoId: string | null, session?: SessionDto) => {
    chosenSession.set(session);
    checkoutPickerOpen.set(false);
    explorerActions.set(false);
    if (session) repoTerminalOpen.set(false);
    selectedRepoId.set(repoId);
    repoPickerOpen.set(false);
    const wsId = activeWorkspace()?.summary.workspaceId;
    if (wsId && repoId !== null) {
      repoRestoredForWs = wsId;
      const stored = repoId === "" ? "__root__" : repoId;
      lastRepoByWorkspace.update((prev) => {
        const next = { ...prev, [wsId]: stored };
        void Storage.setItem(lastRepoStorageKey, JSON.stringify(next)).catch(() => {});
        return next;
      });
    }
  };
  const selectedArtifact = signal<(ArtifactLocation & { openedFromConversationId?: string }) | null>(null);
  const artifactOrigin = signal<ConversationSummaryDto | null>(null);
  const artifactOriginError = signal(false);
  const loadedArtifactMetadata = signal<ArtifactSummaryDto | null>(null);
  let sidebarBeforeArtifact: boolean | undefined;
  const artifactConversationOpen = computed(() => page() === "artifacts" && !!artifactOrigin());
  const artifactChatDraft = signal<ArtifactChatDraft | null>(null);
  const artifactInspectorOverride = signal<boolean | undefined>();
  const artifactInspectorOpen = () => artifactInspectorOverride() ?? inspectorDocked();
  const useOriginThread = signal(false);
  const showingOrigin = () => useOriginThread() && artifactConversationOpen();
  const hasArtifactSelection = computed(() => selectedArtifact() !== null);
  const artifactList = signal<{ workspaceId: string; entries: ArtifactSummaryDto[] } | null>(null);
  const artifactListError = signal("");
  const artifactVersion = signal(0);
  const sessionDraft = signal<{ focus: number; tasks: TaskSummaryDto[] } | null>(null);
  const selectedTaskId = signal("");
  const taskRevision = signal(0);
  let draftFocus = 0;
  const taskChoices = signal<TaskSummaryDto[]>([]);
  const taskChoiceError = signal("");
  const activeSession = signal<SessionDto | null>(null);
  const activeSessionThreadId = signal<string>("");
  const sessionMainSummary = signal<ConversationSummaryDto | null>(null);
  const activeSnapshot = signal<ConversationSnapshotDto | null>(null);
  const conversationLoaded = computed(() => activeSnapshot() !== null);
  const tool = signal<"diff" | undefined>();
  const toolInitialRepoId = signal<string | undefined>();
  const diffInitialMode = signal<DiffModeOption["id"] | undefined>();
  const diffInitialAttemptId = signal<string | undefined>();
  const diffRefreshToken = signal(0);

  // --- Conversation interaction state ---
  const drafts = signal<Record<string, string>>({});
  const executionOptionsByConv = signal<Record<string, TurnExecutionOptions>>({});
  const draftAnchors = signal<Record<string, MessageAnchor[]>>({});
  const enqueueReceipts = new Map<string, { key: string; commandId: string }>();
  const modelSelections = signal<Record<string, ThreadModelSelection>>({});
  const stream = createStreamingBuffers();
  const actionBusy = signal(false);
  const actionError = signal("");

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
      mode: signal<"preview" | "source">("preview"),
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
  const addPrOpen = signal(false);
  const createChildDialog = signal<{ preferAlternateProviderId?: string } | null>(null);
  const startReviewDialog = signal<{ targetRepos?: string[] } | null>(null);
  const cleanupDialog = signal<(CleanupTarget & { workspaceId: string }) | null>(null);
  const renameDialog = signal<{ workspaceId: string; sessionId: string; inline: boolean } | null>(null);
  const renameValue = signal("");
  const renameBusy = signal(false);
  const renameError = signal("");
  const openRenameSession = (session: SessionSummaryDto, inline = false) => {
    const ws = activeWorkspace();
    if (!ws || session.cleanupPhase !== "active") return;
    renameError.set("");
    renameValue.set(session.title);
    renameDialog.set({
      inline,
      workspaceId: ws.summary.workspaceId,
      sessionId: session.sessionId,
    });
  };
  const submitRename = async () => {
    const target = renameDialog();
    const nextTitle = renameValue().trim();
    if (!target || renameBusy()) return;
    if (target.inline && (!nextTitle || nextTitle === activeSession()?.summary.title)) {
      renameDialog.set(null);
      return;
    }
    if (!nextTitle) return;
    renameBusy.set(true);
    renameError.set("");
    try {
        const updated = await WorkspaceHost.renameSession(
          nextCommandId("rename-session"),
          target.workspaceId,
          target.sessionId,
          nextTitle,
        );
        if (disposed) return;
        renameDialog.set(null);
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
  const terminalSelection = signal<TerminalSelection>();
  const repoTerminalOpen = signal(false);
  const repoTerminalHeight = signal<number | undefined>();
  const defaultTerminalHeight = computed(() => Math.min(460, Math.round(windowSize().height * 0.38)));
  const sidebarDocked = computed(() => windowSize().width >= 1024);
  const inspectorDocked = sidebarDocked;
  const sidebarOverride = signal<boolean | undefined>();
  const inspectorOverride = signal<boolean | undefined>();
  const sidebarSlot = signal<SidebarSlot | null>(null);
  const registerSidebar = (slot: SidebarSlot | null, owner?: SidebarSlot) => {
    if (slot === null) {
      if (!owner || untracked(sidebarSlot) === owner) sidebarSlot.set(null);
    } else {
      sidebarSlot.set(slot);
    }
  };
  const centerHeaderSlot = signal<CenterHeaderSlot | null>(null);
  const registerCenterHeader = (slot: CenterHeaderSlot | null, owner?: CenterHeaderSlot) => {
    if (slot === null) {
      if (!owner || untracked(centerHeaderSlot) === owner) centerHeaderSlot.set(null);
    } else {
      centerHeaderSlot.set(slot);
    }
  };
  const rightPaneSlot = signal<RightPaneSlot | null>(null);
  const registerRightPane = (slot: RightPaneSlot | null, owner?: RightPaneSlot) => {
    if (slot === null) {
      if (!owner || untracked(rightPaneSlot) === owner) rightPaneSlot.set(null);
    } else {
      rightPaneSlot.set(slot);
    }
  };
  const activeSidebarPane = computed<PaneId | null>(() => {
    const slot = sidebarSlot();
    if (slot) return slot.pane ? slot.pane() : null;
    if (page() === "sessions" || page() === "artifacts" || page() === "repositories") return "sidebar";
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
  // Keep the transcript and scroll position when only the workspace section changes.
  const keepSessionChat = computed(() =>
    workspacePage() && conversationLoaded() && !sessionDraft() && !sessionSurfaceOpen()
      && !(page() === "artifacts" && showingOrigin()));
  const prSurface = computed(() => page() === "pull-requests" && !!activeWorkspace());
  const sidebarOpen = computed(() => sidebarOverride() ?? (sidebarDocked() && !onboardingActive()));
  const closeSidebarDrawer = () => { if (!sidebarDocked()) sidebarOverride.set(false); };
  const dirtySessions = signal<{ workspaceId: string; ids: ReadonlySet<string> } | null>(null);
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
  const inspectorOpen = computed(() => inspectorOverride() ?? inspectorDocked());
  const canvasWidth = signal(800);
  // The usage and inbox counters can widen as live data arrives. Reserve equal
  // space on either side to keep navigation centered without obscuring actions.
  const utilityWidth = signal(150);
  const windowControlInset = () => Math.max(titleBar().left,
    platform.os === "macos" && windowState()?.mode !== "fullScreen" ? 76 : 0);
  const headerSpace = computed(() => {
    const windowControls = sidebarOpen() && sidebarDocked() ? 0 : windowControlInset();
    return canvasWidth() - windowControls - titleBar().right - 36 - 2 * Math.max(154, utilityWidth());
  });
  const compactHeader = computed(() => headerSpace() < 300);
  const stackedHeader = computed(() => headerSpace() < 156);
  const hostUpdateVisible = computed(() =>
    !!connection()?.hostUpdateAvailable && !hostUpdateDismissed() && !connectionError(),
  );
  const columnTitleBar = computed(() =>
    !connecting() && !connectionError() && !onboardingActive(),
  );
  const sessionColumns = computed(() => isSessionSelected() && columnTitleBar());
  const repoAssistantOverride = signal<boolean>();
  const repoAssistantOpen = () => !!selectedWorkspaceRepo() && (repoAssistantOverride() ?? inspectorDocked());
  const resizableRightPane = computed(() => {
    const slot = rightPaneSlot();
    return slot?.resizable && slot.open() && (slot.docked ? slot.docked() : true) ? slot : null;
  });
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
    void ContentHost.listArtifacts(workspaceId).then(
      (entries) => { if (current) artifactList.set({ workspaceId, entries }); },
      (error) => { if (current) artifactListError.set(String(error)); },
    );
    return () => { current = false; };
  });
  const focusRingInChatColumn = computed(() => sessionColumns() && !sessionSurfaceOpen());
  const repoTerminalVisible = computed(() =>
    page() === "repositories" && selectedRepoId() !== null && !!activeWorkspace() && repoTerminalOpen(),
  );
  const selectedWorkspaceRepo = computed(() => {
    const id = selectedRepoId();
    if (!id) return null;
    return activeRepos().find((r) => r.workspaceRepoId === id) ?? null;
  });

  effect(() => {
    const ws = activeWorkspace();
    if (!ws || !lastRepoLoaded()) return;
    const wsId = ws.summary.workspaceId;
    if (repoRestoredForWs === wsId) return;
    repoRestoredForWs = wsId;
    const saved = lastRepoByWorkspace()[wsId];
    if (!saved) {
      chosenSession.set(undefined);
      selectedRepoId.set(null);
      return;
    }
    if (saved === "__root__") {
      selectedRepoId.set("");
      return;
    }
    const exists = ws.repos.some((r) => !r.removedAtMs && r.workspaceRepoId === saved);
    selectedRepoId.set(exists ? saved : null);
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
      const latest = loaded ?? await ThreadHost.getConversation(wsId, "", conversationId, timelinePageSize, 0);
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
    const earlier = await ThreadHost.getConversation(wsId, "", conversationId, timelinePageSize, before);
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
        WorkspaceHost.getSession(wsId, sessionId),
        ThreadHost.listConversations(wsId, "", sessionId, "session_main").catch(() => [] as ConversationSummaryDto[]),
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
    if (editorSessionId() === id) selectWorkspaceRepo(null);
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
    void WorkspaceHost.getSession(wsId, id).then((session) => {
      if (disposed || revision !== checkoutRefresh || chosenSession() !== chosen) return;
      chosenSession.set(session);
      diffRefreshToken.update((n) => n + 1);
    }).catch(() => {});
  };

  const resnapshotWorkspace = (wsId: string) => {
    clearPendingEventRefresh();
    refreshOtherCheckout(wsId);
    if (page() === "tasks") taskRevision.update((version) => version + 1);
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

    if (page() === "tasks" && /^(task_|session_|attempt_|pull_request_|artifact_)/.test(env.kind)) {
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
      const sub = await ThreadHost.subscribeEvents(
        wsId,
        "",
        "",
        afterSeq,
        (env) => {
          if (disposed || mySubGen !== subGen || myWsGen !== workspaceGen || activeWorkspaceIdRef !== wsId) {
            return;
          }
          handleWorkspaceEvent(wsId, env);
        },
        (_err) => {
          if (disposed || mySubGen !== subGen || myWsGen !== workspaceGen || activeWorkspaceIdRef !== wsId) {
            return;
          }
          closeSubscription(workspaceSub);
          workspaceSub = null;
          scheduleSubscriptionReconnect(wsId, myWsGen);
        },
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
  const subscribeProfileEvents = async () => {
    clearTimeout(profileRetry);
    profileRetry = undefined;
    closeSubscription(profileSub);
    profileSub = null;
    try {
      const sub = await ThreadHost.subscribeEvents("", "", "host:profiles", 0, handleProfileEvent, scheduleProfileReconnect);
      if (disposed) closeSubscription(sub);
      else profileSub = sub;
    } catch {
      scheduleProfileReconnect();
    }
  };

  const connectToHost = async () => {
    connecting.set(true);
    connectionError.set("");
    try {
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
      await subscribeProfileEvents();
      if (disposed) return;
      await reloadProfilesAndWorkspaces(true);
      if (!disposed) hostReady.set(true);
    } catch (err) {
      if (!disposed) connectionError.set(String(err));
    } finally {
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
      const snapshot = await ThreadHost.getConversation("", "", conversationId, timelinePageSize, 0)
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
      sessionId ? WorkspaceHost.getSession(workspaceId, sessionId) : Promise.resolve(null),
      ThreadHost.getConversation(workspaceId, "", conversationId, timelinePageSize, 0),
      sessionId ? ThreadHost.listConversations(workspaceId, "", sessionId, "session_main").catch(() => []) : Promise.resolve([]),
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
        InboxHost.list(false).catch(() => null),
        InboxHost.list(true).catch(() => null),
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
      sidebarOverride.set(undefined);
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
          const reviewSnap = await ThreadHost.getConversation(wsId, "", req.reviewConversationId, 200, 0);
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
      (next === "sessions" || next === "tasks" || next === "pull-requests" || next === "artifacts" || next === "repositories");
    batch(() => {
      if (next === "settings" || next === "workspace-settings") {
        if (next === "settings" && (settingsSection() === "Workspace & Repos" || settingsSection() === "PR Watch Rules")) {
          settingsSection.set("Profiles & Usage");
        } else if (next === "workspace-settings" && settingsSection() !== "PR Watch Rules") {
          settingsSection.set("Workspace & Repos");
        }
        headerDialog.set(undefined);
        settingsPage.set(next);
        return;
      }
      settingsPage.set(undefined);
      inboxNavigationGen += 1;
      inboxFocus.set(undefined);
      if (page() !== "artifacts" && next === "artifacts") {
        sidebarBeforeArtifact = sidebarOverride();
        artifactOrigin.set(null);
        artifactOriginError.set(false);
        artifactInspectorOverride.set(undefined);
      }
      if (next !== "sessions") sessionDraft.set(null);
      page.set(next);
      tool.set(undefined);
      toolInitialRepoId.set(undefined);
      query.set("");
      artifactFilter.set("all");
      sidebarOverride.set(sidebarDocked());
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
    sidebarOverride.set(sidebarBeforeArtifact);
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
      artifactInspectorOverride.set(undefined);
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
          : ThreadHost.getConversation(workspaceId, "", conversationId, 100, 0));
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

  const openSessionDraft = (task?: TaskSummaryDto) => {
    const workspace = activeWorkspace();
    if (!workspace || actionBusy()) return;
    const workspaceId = workspace.summary.workspaceId;
    const focus = ++draftFocus;
    inboxNavigationGen += 1;
    sessionGen += 1;
    convGen += 1;
    enqueueReceipts.delete(draftComposerId);
    batch(() => {
      sessionDraft.set({ focus, tasks: task ? [task] : [] });
      activeSession.set(null);
      activeSessionThreadId.set("");
      sessionMainSummary.set(null);
      activeSnapshot.set(null);
      inboxFocus.set(undefined);
      tool.set(undefined);
      toolInitialRepoId.set(undefined);
      drafts.update((all) => ({ ...all, [draftComposerId]: "" }));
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
    void TaskHost.list(workspaceId).then(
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
  ) => {
    const workspaceId = activeWorkspaceIdRef;
    actionBusy.set(true);
    actionError.set("");
    try {
      const session = await WorkspaceHost.createSession(
        commandId, workspaceId, taskIds, selection.providerInstanceId, text,
        selection.model, effortToWire(selection.effort), serializeTurnExecutionOptions(options), JSON.stringify(anchors),
      );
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
      }
      void refreshWorkspace(workspaceId);
    } catch (error) {
      if (!disposed && stillSelected()) actionError.set(String(error));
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
    const key = JSON.stringify([draft.focus, selection, text, taskIds, anchors, optionsJson]);
    let receipt = enqueueReceipts.get(draftComposerId);
    if (receipt?.key !== key) {
      receipt = { key, commandId: nextCommandId("create-session") };
      enqueueReceipts.set(draftComposerId, receipt);
    }
    return createSessionFromPrompt(receipt.commandId, text, selection, taskIds, anchors, options,
      () => sessionDraft()?.focus === draft.focus && page() === "sessions");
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
          onPress={() => sessionDraft.update((draft) => draft && ({
            ...draft, tasks: draft.tasks.filter((entry) => entry.taskId !== task.taskId),
          }))}
        >
          <Text class="text-[11px] text-[#a4baf0]">#{task.taskNumber} {task.title}</Text>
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
        <Text class="text-[11px] text-[#b9b9c8]">Attach task</Text>
      </MenuButton>
      {taskChoiceError() && <Text role="alert" class="text-[11px] text-dev-error">{taskChoiceError()}</Text>}
    </View>
  );

  const attachArtifactSelection = (anchor: ArtifactAnchor): string | undefined => {
    const ws = activeWorkspace();
    if (!ws || ws.summary.workspaceId !== activeWorkspaceIdRef) return "The workspace has changed.";
    const origin = artifactOrigin();
    if (!showingOrigin() || !origin) {
      artifactInspectorOverride.set(true);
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
      artifactInspectorOverride.set(true);
      if (!duplicate) draftAnchors.update((all) => ({ ...all, [conversationId]: [...previous, anchor] }));
      actionError.set("");
    });
  };

  const enqueueMessage = async (wsId: string, snap: ConversationSnapshotDto, text: string, sel: ThreadModelSelection) => {
    const convId = snap.summary.conversationId;
    const providerId = sel.providerInstanceId || snap.summary.providerInstanceId;
    const effort = effortToWire(sel.effort);
    const inst = (activeProfile()?.providerInstances ?? []).find((p) => p.providerInstanceId === providerId);
    const execOpts = executionOptionsByConv()[convId] ?? defaultExecutionOptionsForInstance(inst);
    const optionsJson = serializeTurnExecutionOptions(execOpts);
    const anchors = text === "/compact" ? [] : draftAnchors()[convId] ?? [];
    const anchorsJson = JSON.stringify(anchors);
    const initialDraft = drafts()[convId];
    const key = JSON.stringify([wsId, providerId, sel.model, effort, optionsJson, text, anchorsJson]);
    let receipt = enqueueReceipts.get(convId);
    if (receipt?.key !== key) {
      receipt = { key, commandId: nextCommandId("enqueue") };
      enqueueReceipts.set(convId, receipt);
    }
    await ThreadHost.enqueueWork(
      receipt.commandId, wsId, "", convId, providerId, sel.model, effort, optionsJson, text, [], anchorsJson, 0,
    );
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
    actionBusy.set(true);
    actionError.set("");
    try {
      await enqueueMessage(wsId, snap, text, sel);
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

  const checkoutSessionRepo = async (repoId: string, session = activeSession()) => {
    if (!session) return;
    const { workspaceId, sessionId } = session.summary;
    const updated = await WorkspaceHost.checkoutSessionRepos(
      nextCommandId("checkout-repo"), workspaceId, sessionId,
      [{ workspaceRepoId: repoId, baseRef: "", branchName: "" }],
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
    const updated = await WorkspaceHost.updateSessionRepoBase(
      workspaceId, sessionId, repoId, baseRef,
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
      const updated = await WorkspaceHost.retrySessionCheckouts(ws.summary.workspaceId, t.summary.sessionId);
      activeSession.set(updated);
      bumpDirtyCheck();
      void refreshWorkspace(ws.summary.workspaceId);
    } catch (err) {
      actionError.set(String(err));
    }
  };

  const openCheckout = (session: SessionDto, repoId: string | null) => batch(() => {
    selectWorkspaceRepo(repoId, session);
    navigate("repositories");
    setActivePane("sidebar");
  });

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

  const openCheckoutTerminal = (session: SessionDto, repoId?: string) => batch(() => {
    const repo = session.repos.find((r) => r.checkoutPhase === "ready" && (!repoId || r.workspaceRepoId === repoId));
    if (!repo) {
      if (!repoId) {
        terminalSelection.set({ workspaceId: session.summary.workspaceId, repo: "", sessionId: "", branch: "" });
        headerDialog.set("terminal");
      }
      return;
    }
    terminalSelection.set({ workspaceId: session.summary.workspaceId, repo: repo.repoName,
      sessionId: session.summary.sessionId, branch: repo.branchName || "detached" });
    headerDialog.set("terminal");
  });

  const selectTool = (id: SessionTool, repoId?: string) => batch(() => {
    if (id !== "diff") {
      const session = activeSession();
      if (!session) return;
      if (id === "terminal") {
        openCheckoutTerminal(session, repoId);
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
    if (!closingSame) sidebarOverride.set(undefined);
    setActivePane(closingSame ? "center" : "diff-body");
  });

  // --- Shortcuts ---
  const workspaceCommandOpen = signal(false);
  const workspaceMenuOpen = signal(false);
  const modalOpen = () =>
    workspaceMenuOpen()
    || workspaceCommandOpen()
    || createWorkspaceOpen()
    || addPrOpen()
    || !!createChildDialog()
    || !!startReviewDialog()
    || !!cleanupDialog()
    || !!renameDialog();
  const toggleHeaderDialog = (next: HeaderDialog) => {
    if (!modalOpen()) {
      if (next === "terminal" && headerDialog() !== next && page() === "repositories" && editorCheckout()) {
        openCheckoutTerminal(editorSession()!, editorCheckout()!.workspaceRepoId);
        return;
      }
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
  const hasSidebarFilter = computed(() => page() === "sessions" || page() === "artifacts" || page() === "repositories");
  const focusSearch = () => {
    if (settingsPage()) return;
    if (page() === "tools") return toggleHeaderDialog("switcher");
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
  const toggleZenMode = () => batch(() => {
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
    const active: SidebarEntry[] = [];
    const today = sidebarDay();
    const midnight = (daysAgo: number) => new Date(today.getFullYear(), today.getMonth(), today.getDate() - daysAgo).getTime();
    const buckets = [
      { label: "Today", since: midnight(0), items: [] as SidebarEntry[] },
      { label: "Yesterday", since: midnight(1), items: [] as SidebarEntry[] },
      { label: "Previous 7 Days", since: midnight(7), items: [] as SidebarEntry[] },
      { label: "Older", since: -Infinity, items: [] as SidebarEntry[] },
    ];
    for (const entry of sidebarEntries()) {
      if (!filterText(entry.title)
        && !entry.session.linkedTasks.some((task) => filterText(`#${task.taskNumber} ${task.title}`))) continue;
      const status = statuses.get(entry.id);
      const group = status === "running" || status === "approval" || status === "attention" || status === "unread"
        ? active : buckets.find(({ since }) => entry.updatedAtMs >= since)!.items;
      group.push(entry);
    }
    const collapsed = collapsedGroups()();
    return [{ label: "Active", items: active }, ...buckets]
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
      (artifactFilter() === "all" || artifact.mimeType === artifactFilter()) && filterText(`${artifact.title} ${artifactFormat(artifact.mimeType)}`),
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

  const settingsNavigationSections = computed(() => settingsPage() === "settings" ? globalSettingsSectionMeta : workspaceSettingsSectionMeta);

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
        const sections = settingsNavigationSections();
        const index = Math.max(0, sections.findIndex(({ id }) => id === settingsSection()));
        const next = sections[Math.max(0, Math.min(sections.length - 1, index + delta))];
        if (next) {
          settingsSection.set(next.id);
          revealSidebarRow(settingsNavRowRefs, next.id);
        }
      },
      top: () => settingsSection.set(settingsNavigationSections()[0].id),
      bottom: () => {
        const sections = settingsNavigationSections();
        settingsSection.set(sections[sections.length - 1].id);
      },
      activate: () => focusPane("settings-body"),
    });
  });

  effect(() => {
    const dest = page();
    if (!sidebarOpen() || settingsPage() || sessionSurfaceOpen()) return;

    if (dest === "sessions" || dest === "artifacts" || dest === "repositories") {
      const sessionAtCursor = () => page() === "sessions"
        ? filteredSidebarEntries().find((entry) => entry.id === effectiveSidebarCursorId())
        : undefined;
      const hasSessionAtCursor = () => Boolean(sessionAtCursor());
      return registerPane({
        id: "sidebar",
        isVisible: () => sidebarOpen() && !prSurface() && (page() === "sessions" || page() === "artifacts" || page() === "repositories"),
        focusTarget: () => sidebarContainerRef,
        move: (delta) => {
          if (page() === "repositories") {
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
          if (page() === "repositories") {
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
          if (page() === "repositories") {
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
          if (page() !== "repositories") return false;
          const node = repoTreeNodes().find((entry) => entry.key === effectiveRepoFileCursorKey());
          if (node?.kind === "folder" && repoFolderExpansion.isOpen(node.path)) {
            repoFolderExpansion.toggle(node.path);
            return true;
          }
          return false;
        },
        expand: () => {
          if (page() !== "repositories") return false;
          const node = repoTreeNodes().find((entry) => entry.key === effectiveRepoFileCursorKey());
          if (node?.kind === "folder" && !repoFolderExpansion.isOpen(node.path)) {
            repoFolderExpansion.toggle(node.path);
            return true;
          }
          return false;
        },
        activate: () => {
          if (page() === "repositories") {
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

    if (dest === "wiki") {
      const slug = activeWikiSlug() || wikiTarget()?.slug || "";
      return {
        key: `wiki:${slug}`,
        label: slug ? `Wiki: ${slug}` : "Wiki",
        page: dest,
        wikiSlug: slug || undefined,
      };
    }

    if (dest === "settings" || dest === "workspace-settings") {
      const section = settingsSection();
      return {
        key: `${dest}:${wsId}:${section}`,
        label: `Settings · ${section}`,
        workspaceId: dest === "workspace-settings" ? (wsId || undefined) : undefined,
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
      if (loc.workspaceId && loc.workspaceId !== activeWorkspaceIdRef) {
        const targetWs = await WorkspaceHost.get(loc.workspaceId).catch(() => null);
        if (disposed || myGen !== jumpRestoreGen) return;
        if (targetWs) {
          activeJumpOpenWorkspace = true;
          try {
            await openWorkspace(loc.workspaceId, targetWs);
          } finally {
            activeJumpOpenWorkspace = false;
          }
        }
      }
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
        } else if (targetPage === "wiki") {
          const slug = loc.wikiSlug ?? "";
          wikiTarget.set({ slug });
          activeWikiSlug.set(slug);
          page.set("wiki");
        } else if (targetPage === "settings" || targetPage === "workspace-settings") {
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

  const rightSidebarToggle = () => {
    const slot = rightPaneSlot();
    if (slot?.available()) return slot.toggle;
    if (page() === "artifacts" && hasArtifactSelection())
      return () => artifactInspectorOverride.set(!artifactInspectorOpen());
    if (page() === "repositories" && selectedWorkspaceRepo())
      return () => repoAssistantOverride.set(!repoAssistantOpen());
    if (isSessionSelected()) return () => inspectorOverride.set(!inspectorOpen());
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
        when: () => Boolean(activeWorkspace()),
        run: () => codeSearchMode.set("quick-open"),
      },
      {
        id: "search.code",
        title: "Search in Files",
        subtitle: "Full-text code search across workspace repos",
        category: "Search",
        icon: "search",
        defaultShortcut: codeSearchShortcut,
        when: () => Boolean(activeWorkspace()),
        run: () => codeSearchMode.set("search"),
      },
      {
        id: "search.filterPane",
        title: "Filter in Active Pane",
        subtitle: "Focus sidebar search filter",
        category: "Search",
        icon: "search",
        defaultShortcut: "mod+k",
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
        id: "nav.repositories",
        defaultShortcut: "mod+5",
        title: "Go to Editor",
        subtitle: "Workspace repositories & files",
        keywords: ["repositories", "repos", "files", "code", "editor"],
        category: "Surface",
        icon: "folder",
        when: () => Boolean(activeWorkspace()),
        run: () => navigate("repositories"),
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
        id: "nav.tools",
        title: "Go to Tools",
        category: "Surface",
        icon: "tool",
        run: () => navigate("tools"),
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
        when: () => Boolean(activeWorkspace()),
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
        id: "session.terminal",
        title: "Toggle Session Terminal",
        subtitle: "Scoped to session checkouts",
        category: "Session",
        icon: "terminal",
        defaultShortcut: sessionTerminalShortcut,
        when: () => isSessionSelected() && Boolean(activeSession()),
        run: () => selectTool("terminal"),
      },
      {
        id: "repo.terminal",
        title: "Toggle Repository Terminal",
        subtitle: "Scoped to selected repository",
        category: "Workspace",
        icon: "terminal",
        defaultShortcut: sessionTerminalShortcut,
        when: () => page() === "repositories" && selectedRepoId() !== null && Boolean(activeWorkspace()),
        run: () => toggleRepoTerminal(),
      },
      {
        id: "workspace.terminal",
        title: "Toggle Workspace Terminal",
        subtitle: "Persistent PTY at workspace/repos",
        category: "Workspace",
        icon: "terminal",
        defaultShortcut: terminalShortcut,
        neovimShortcut: "t",
        when: () => Boolean(activeWorkspace()),
        run: () => toggleHeaderDialog("terminal"),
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
          else if (page() === "pull-requests") addPrOpen.set(true);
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
        run: () => addPrOpen.set(true),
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
        run: () => sidebarOverride.set(!sidebarOpen()),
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
        ["a", "Artifacts", "artifacts"], ["r", "Editor", "repositories"],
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
    if (!renameDialog()) return;
    const unbind = keymap.bind("escape", () => { if (!renameBusy()) renameDialog.set(null); }, { when: "always", overFocused: true });
    const unregScope = registerShortcutScope({
      id: "rename-session-dialog",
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

  const paletteGroups = (): PaletteGroup[] => {
    const surfaces: PaletteGroup["entries"] = [];
    const currentSession = activeSession();
    if (isSessionSelected() && currentSession) {
      surfaces.push(
        { id: "new-child", title: "New Child Thread", detail: "Spawn interactive scoped child thread", icon: "chip", open: () => createChildDialog.set({}) },
        { id: "start-review", title: "Start Independent Review", detail: "Fresh-context disposable snapshot review", icon: "shield", open: () => startReviewDialog.set({}) },
        { id: "diff", title: "Open Session Diff View", detail: "Against base · Uncommitted · Checkpoints", icon: "code", open: () => selectTool("diff") },
        { id: "editor", title: "Open Session Editor", detail: "Edit session checkout files", icon: "file", open: () => selectTool("editor") },
        { id: "session-terminal", title: "Toggle Session Terminal", detail: "Scoped to session checkouts", icon: "terminal", open: () => selectTool("terminal") },
      );
    }
    const workspaceId = artifactWorkspaceId();
    if (workspaceId) {
      surfaces.push(
        { id: "ws-terminal", title: "Open Workspace Terminal", detail: "Persistent PTY at workspace/repos", icon: "terminal", open: () => toggleHeaderDialog("terminal") },
        { id: "repos", title: "Open Workspace Repositories", detail: "Workspace-root editor", icon: "folder", open: () => navigate("repositories") },
        { id: "artifacts", title: "Open Artifact Gallery", icon: "layers", open: () => navigate("artifacts") },
        { id: "pull-requests", title: "Open Pull Requests", icon: "branch", open: () => navigate("pull-requests") },
      );
    }
    const groups: PaletteGroup[] = [
      {
        title: "Global",
        kind: "destination",
        entries: globalDestinations.map(({ id, label, icon }) => ({
          id: `global:${id}`, title: `Open ${label}`, icon, open: () => navigate(id),
        })),
      },
      {
        title: "Switch Workspace",
        kind: "destination",
        entries: workspaces().map((workspace) => ({
          id: `workspace:${workspace.workspaceId}`,
          title: workspace.name,
          detail: workspaceProfileName(workspace.workspaceId),
          icon: "grid",
          open: () => {
            navigate("sessions");
            if (workspace.workspaceId !== activeWorkspaceIdRef) void openWorkspace(workspace.workspaceId);
          },
        })),
      },
      { title: "Surfaces", kind: "destination", entries: surfaces },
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
    settingsPage() || headerDialog() === "terminal" || headerDialog() === "switcher" || headerDialog() === "keybindingsHelp"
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
                const res = await ContentHost.listFiles(
                  ws.summary.workspaceId,
                  checkedOut.has(repo.workspaceRepoId) ? "session_repo" : "workspace_root",
                  checkedOut.has(repo.workspaceRepoId) ? sessionId : "",
                  repo.workspaceRepoId,
                  "",
                  5000,
                  repoQuery,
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

  const ArtifactOriginControls = () => {
    const origin = artifactOrigin();
    if (!origin) return artifactOriginError() ? <Text role="alert">Origin unavailable</Text> : null;
    const task = artifactTask();
    return (
      <>
        {task && <Button accessibilityLabel={`Open task #${task.taskNumber}`} class={toolbarButtonClass} onPress={() => openTask(task.taskId)}>
          <Text class="font-mono text-[10.5px] text-dev-caption">Task #{task.taskNumber}</Text>
        </Button>}
        <Button accessibilityLabel={origin.sessionId ? "Back to session" : "Back to chat"}
          class={toolbarButtonClass} onPress={() => returnToArtifactConversation()}>
          <Icon name="arrowLeft" size={12} />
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
    const location = () => selectedArtifact();
    const title = () => selectedArtifactMetadata()?.title || "Artifact";
    const markdown = () => selectedArtifactMetadata()?.mimeType === "text/markdown";
    const suggestions = () => markdown() ? [
      ["Summarize Spec", "Summarize this spec."],
      ["Summarize key decisions", "Summarize the key decisions in this spec and their rationale."],
      ["Find open questions & risks", "Identify open questions and risks in this spec."],
    ] : [
      ["Explain Artifact", "Explain this artifact."],
      ["Walk through architecture", "Walk me through the architecture in this artifact."],
      ["Spot edge cases", "What edge cases should I consider in this artifact?"],
    ];
    const details = () => {
      const revision = workspaceTabs().artifact.history().find((item) => item.rev === location()?.rev);
      const task = artifactTask();
      return [`v${location()?.rev}`, task && `Task #${task.taskNumber}`, revision && formatRelativeTime(revision.createdAtMs)].filter(Boolean).join(" · ");
    };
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
        style={{ ...paneGlassStyle, width: windowSize().width >= 1280 ? 340 : 320 }}
        macos={paneMacosProps}
        class={`relative min-h-0 max-w-full shrink-0 ${rightPaneSurfaceClass} ${inspectorDocked() ? "" : "absolute bottom-0 right-0 top-0 z-20 shadow-2xl"}`}
      >
        <PaneFocusRing pane="inspector" />
        {inspectorDocked() && columnTitleBar() ? (
          <TitleBar class="h-[52px] shrink-0 items-center gap-2 px-3">
            <Icon name={markdown() ? "fileCode" : "layers"} size={13} color={markdown() ? "#34d399" : "#aa92ff"} />
            <Text class="min-w-0 flex-1 line-clamp-1 text-[12px] text-dev-foreground">{title()}</Text>
            <Text class="font-mono text-[11px] text-dev-caption">v{location()?.rev}</Text>
            {artifactOrigin() && <IconButton label="Show original conversation" icon="bubble" size={12} onPress={() => useOriginThread.set(true)} />}
          </TitleBar>
        ) : (
          <View class="h-[52px] shrink-0 flex-row items-center gap-2 border-b border-[#24242a] px-2.5">
            <Icon name={markdown() ? "fileCode" : "layers"} size={13} color={markdown() ? "#34d399" : "#aa92ff"} />
            <Text class="min-w-0 flex-1 line-clamp-1 text-[12px] text-dev-foreground">{title()}</Text>
            <Text class="font-mono text-[11px] text-dev-caption">v{location()?.rev}</Text>
            {!inspectorDocked() && <IconButton label="Close artifact inspector" icon="close" size={12} onPress={() => artifactInspectorOverride.set(false)} />}
            {artifactOrigin() && <IconButton label="Show original conversation" icon="bubble" size={12} onPress={() => useOriginThread.set(true)} />}
          </View>
        )}
        <View class="min-h-0 flex-1 items-center justify-center px-6">
          <View class="w-full max-w-[264px] items-center gap-1.5">
            <View class="h-7 w-7 items-center justify-center rounded-lg border border-[#292930] bg-[#19191f]"><Icon name={markdown() ? "fileCode" : "layers"} size={14} color="#aa92ff" /></View>
            <Text class="line-clamp-2 text-center text-[13px] font-semibold text-[#eeeef2]">{title()}</Text>
            <Text class="mb-2 text-center text-[12px] leading-[19px] text-[#90909e]">{markdown() ? "Fresh AI session scoped to this spec. Reference sections or source lines, or ask for a summary and risk review below." : "Start a fresh AI session about this artifact. Ask how it works or explore a specific detail."}</Text>
            {suggestions().map(([label, question], index) => (
              <Button class={`h-7 w-full flex-row items-center gap-2 rounded-md border px-2 hover:bg-[#26262c] ${index ? "border-[#24242a] bg-[#101014]" : "justify-center border-[#39393e] bg-[#39393e]"}`}
                onPress={() => updateArtifactDraft({ prompt: question })}>
                <Icon name={index ? "code" : "spark"} size={11} color="#ad9cea" />
                <Text class="text-[11.5px] text-dev-secondary">{label}</Text>
              </Button>
            ))}
            <View class="mt-2 w-full items-center border-t border-[#24242a] pt-3"><Text class="font-mono text-[10px] text-[#81818f]">{details()}</Text></View>
          </View>
        </View>
        {!!actionError() && <Text role="alert" class="px-3 text-[11px] text-dev-error">{actionError()}</Text>}
        <View class="m-2.5 shrink-0 rounded-[14px] border border-[#ffffff20] bg-[#ffffff0f] p-2.5">
          {artifactChatDraft() && artifactChatDraft()!.anchor.selection.kind !== "document" && (
            <View class="mb-1 flex-row items-center gap-1">
              <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] text-[#b1c5f5]">{artifactChatDraft()!.anchor.selection.quote}</Text>
              <IconButton label="Clear referenced passage" icon="close" size={11} onPress={() => {
                const draft = artifactChatDraft()!;
                updateArtifactDraft({ anchor: { ...draft.anchor, selection: { kind: "document", quote: title() } } });
              }} />
            </View>
          )}
          <Input ref={(node) => { questionInput = node; }} accessibilityLabel="Artifact question" multiline readonly={actionBusy()} value={prompt()} onChange={({ value }) => updateArtifactDraft({ prompt: value })}
            onFocus={() => questionFocused.set(true)} onBlur={() => questionFocused.set(false)}
            placeholder="Ask about this artifact…" class="h-10 text-[12px] text-dev-foreground placeholder:text-[#777785]" />
          <View class="flex-row items-center justify-end gap-1">
            <WorkspaceModelPicker compact instances={activeProfile()?.providerInstances ?? []} value={selection()} onChange={(selection) => updateArtifactDraft({ selection })} />
            <Button accessibilityLabel="Send artifact question" disabled={actionBusy() || !prompt().trim() || !selection().providerInstanceId} onPress={submit}
              class="h-6 w-6 items-center justify-center rounded-full bg-[#393940] disabled:opacity-40"><Icon name="send" size={12} /></Button>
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
        <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] text-[#9696a3]">{artifactSessionTitle()}</Text>
        <MenuButton
          accessibilityLabel="Choose session thread"
          class={`${toolbarButtonClass} min-w-0 flex-1 justify-start`}
          disabled={threads().length < 2}
          items={threads().map((thread) => ({ ...thread, checked: thread.id === conversationId() }))}
          onSelect={({ id }) => selectSessionConversation(id)}
        >
          <Icon name="bubble" size={12} />
          <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] font-semibold text-[#dedee7]">{selected()?.label ?? conversationTitle(origin())}</Text>
          {threads().length > 1 && <Icon name="chevron" size={10} />}
        </MenuButton>
        {!inspectorDocked() && <IconButton label="Close artifact inspector" icon="close" size={12} onPress={() => artifactInspectorOverride.set(false)} />}
        <IconButton label="Fresh artifact chat" icon="plus" size={12} onPress={() => useOriginThread.set(false)} />
      </>
    );

    return (
      <View
        accessibilityLabel="Artifact session thread"
        style={{ ...paneGlassStyle, width: windowSize().width >= 1280 ? 340 : 320 }}
        macos={paneMacosProps}
        class={`min-h-0 max-w-full shrink-0 ${rightPaneSurfaceClass} ${inspectorDocked() ? "" : "absolute bottom-0 right-0 top-0 z-20 shadow-2xl"}`}
      >
        {inspectorDocked() && columnTitleBar() ? (
          <TitleBar class="h-[52px] shrink-0 items-center border-b border-[#24242a] px-2.5">
            {headerContent()}
          </TitleBar>
        ) : (
          <View class="h-[52px] shrink-0 flex-row items-center border-b border-[#24242a] px-2.5">
            {headerContent()}
          </View>
        )}
        {ready() ? (
          <>
            <ConversationSurface workspaceId={artifactWorkspaceId()} snapshot={activeSnapshot()!} session={artifactSession()} sidePane />
          </>
        ) : (
          <Text class="px-3 py-3 text-[12px] text-[#9696a3]">
            {actionError() || "Loading conversation…"}
          </Text>
        )}
      </View>
    );
  };

  const WorkspacePicker = (picker: { inToolbar?: boolean }) => (
    <WorkspaceSwitcher
      openState={workspaceMenuOpen}
      inToolbar={picker.inToolbar}
      workspace={activeWorkspace()?.summary ?? null}
      workspaces={workspaces()}
      profiles={profiles()}
      onSelect={(id) => {
        navigate("sessions");
        if (id !== activeWorkspace()?.summary.workspaceId) void openWorkspace(id);
      }}
      onSettings={() => navigate("workspace-settings")}
      onGlobalSettings={() => navigate("settings")}
      destinations={globalDestinations.filter((destination) => "menuLabel" in destination)
        .map(({ id, menuLabel, description, icon }) => ({ label: menuLabel, description, icon, onSelect: () => navigate(id) }))}
      onNew={() => createWorkspaceOpen.set(true)}
    />
  );

  const WorkspaceSidebarHeader = () => (
    <TitleBar class="h-[52px] shrink-0 items-center gap-1.5 pr-2" style={{ paddingLeft: Math.max(8, windowControlInset()) }}>
      <WorkspacePicker />
      <View class="h-8 items-center justify-center"><DevBadge /></View>
    </TitleBar>
  );

  const ThreadsNewButton = (props: { compact?: boolean }) => (
    <Button
      accessibilityLabel="New Session"
      onPress={() => openSessionDraft()}
      class={`${glassControlClass} h-8`}
      style={glassControlStyle}
    >
      <Icon name="plus" size={14} color="#8bb2f5" />
      {!props.compact && windowSize().width >= 900 && <Text class="text-[12px] font-medium text-[#f1f1f4]">New Session</Text>}
    </Button>
  );

  const renderSidebarRow = (entry: SidebarEntry, group: string) => (
    <SidebarConversationRow
      entry={entry}
      timestamp={group === "Yesterday" ? formatLocalClock(entry.updatedAtMs) ?? "" : formatRelativeTime(entry.updatedAtMs)}
      selected={selectedEntry()?.id === entry.id}
      cursor={isPaneFocused("sidebar") && effectiveSidebarCursorId() === entry.id && selectedEntry()?.id !== entry.id}
      status={sidebarStatusById().get(entry.id) ?? "inactive"}
      hasUncommittedChanges={hasLiveCheckout(entry.session)
        && dirtySessions()?.workspaceId === entry.session.workspaceId
        && !!dirtySessions()?.ids.has(entry.session.sessionId)}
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
              class="flex-row items-center gap-1.5 rounded-md px-2.5 py-1 hover:bg-[#ffffff0c]"
            >
              <Text class="text-[10px] font-semibold tracking-[0.8px] text-dev-subtle">{label.toUpperCase()}</Text>
              <Text class="font-mono text-[10px] text-dev-placeholder">{count}</Text>
              <View class="flex-1" />
              <Icon name={items.length ? "chevron" : "chevronRight"} size={12} color="#878798" />
            </Button>
            {items.map((entry) => renderSidebarRow(entry, label))}
          </View>
        ))}
      </View>
    ) : (
      <Text class="px-2 py-2 text-xs text-[#9696a1]">
        {query() ? "No matching sessions." : "No sessions yet."}
      </Text>
    );
  };

  const workspaceSections = [
    { id: "sessions", hint: "sessions", label: "Sessions", icon: "bubble" },
    { id: "tasks", hint: "tasks", label: "Workspace Tasks", icon: "checkCircle" },
    { id: "pull-requests", hint: "prs", label: "Pull Requests", icon: "branch" },
    { id: "artifacts", hint: "artifacts", label: "Workspace Artifacts", icon: "layers" },
    { id: "repositories", hint: "repos", label: "Workspace Repositories", icon: "folder" },
  ] as const;

  const globalSections = [
    { id: "general-chats", label: "General Chat", icon: "chat" },
    { id: "wiki", label: "Knowledge Wiki", icon: "book" },
    { id: "tools", label: "Tools", icon: "tool" },
  ] as const;
  const tabNames = { sessions: "Sessions", tasks: "Tasks", "pull-requests": "PRs", artifacts: "Artifacts",
    repositories: "Editor", "general-chats": "Chat", wiki: "Wiki", tools: "Tools" };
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
          <View role="toolbar" accessibilityLabel="Workspace sections" class={`${segmentedToolbarClass} h-8 p-[3px] ${platform.os === "macos" ? "" : "shadow-lg"}`} style={glassStyle}>
            {(workspacePage() ? workspaceSections : globalSections).map(({ id, label, icon }) => (
              <Button accessibilityLabel={label} selected={page() === id}
                class={`relative h-6 items-center justify-center rounded-full hover:bg-[#ffffff10] selected:bg-[#ffffff24] ${compactHeader() ? "w-7" : "px-2"}`}
                onPress={() => page() === id && titleVisible() ? scrollToTitle() : navigate(id)}>
                {compactHeader() ? <Icon name={icon} size={13} color={page() === id ? "#f4f5f8" : "#a1a5b2"} /> :
                  <Text class={`text-[11.5px] font-medium ${page() === id ? "text-dev-foreground" : "text-dev-muted"}`}>{tabNames[id]}</Text>}
                {id === "sessions" && page() !== id && sessionsHaveAttention() && (
                  <View accessibilityElementsHidden class="absolute right-1 top-1 h-[5px] w-[5px] rounded-full bg-[#fbbf24]" />
                )}
              </Button>
            ))}
          </View>
        )}
      </View>
    );
  };

  const WorkspaceSidebarControls = () => () => {
    if (sessionSurfaceOpen()) return null;
    if (!hasSidebarFilter()) return sidebarSlot()?.searchAction?.() ?? null;
    const label = page() === "sessions" ? "Filter sessions" : page() === "repositories" ? "Filter files" : "Filter artifacts";
    return (
      <View class="shrink-0 flex-row items-center gap-1.5 px-2 pb-2 pt-0.5">
        <View class={sidebarFilterClass} style={continuousCornerStyle}>
          <Icon name="search" size={12} color={sidebarIconColor} />
          <Input ref={(node) => { searchInput = node; }} autoFocus={focusSearchOnMount}
            class="h-full min-w-0 flex-1 text-[12px] text-dev-foreground placeholder:text-dev-subtle"
            accessibilityLabel={page() === "artifacts" ? "Search artifacts" : label}
            placeholder={`${label}…`} autoCorrect={false} value={query()}
            onFocus={() => { focusSearchOnMount = false; }} onChange={({ value }) => {
              collapsedSearchGroups.set([]);
              query.set(value);
            }} />
          {query() ? <IconButton label="Clear search" icon="close" size={11} class="h-5 w-5" onPress={() => query.set("")} />
            : <Text class="font-mono text-[10px] text-dev-placeholder">⌘K</Text>}
        </View>
        {page() === "artifacts" && (
          <MenuButton accessibilityLabel="Filter artifact format" class="h-[30px] w-[30px] items-center justify-center rounded-lg border border-dev-divider bg-[#ffffff0b]"
            items={["all", "text/markdown", "text/html"].map((id) => ({ id, label: id === "all" ? "All formats" : artifactFormat(id), checked: id === artifactFilter() }))}
            onSelect={({ id }) => artifactFilter.set(id)}>
            <Icon name="sliders" size={13} color={artifactFilter() === "all" ? "#858594" : "#60a5fa"} />
          </MenuButton>
        )}
      </View>
    );
  };

  const WorkspaceUtilities = () => (
    <View role="toolbar" accessibilityLabel="Workspace utilities" class="shrink-0 flex-row items-center gap-1.5">
      <Button accessibilityLabel="Open terminal" selected={headerDialog() === "terminal"}
        class={headerIconButtonClass} style={glassControlStyle} onPress={() => toggleHeaderDialog("terminal")}>
        <Icon name="terminal" size={14} color="#a1a5b2" />
      </Button>
      <View class={`h-8 shrink-0 flex-row items-center rounded-full p-0.5 ${platform.os === "macos" ? "" : "border border-dev-toolbar-outline bg-dev-toolbar shadow-lg"}`} style={glassStyle}>
        <UsageLimitsPopover open={headerDialog() === "usage"}
          onOpenChange={(open) => open ? headerDialog.set("usage") : closeHeaderDialog("usage")}
          profiles={profiles()} activeProfileId={activeProfile()?.profileId}
          selection={activeSnapshot() ? currentSelectionForConversation(activeSnapshot()!) : draftModelSelection()}
          onManageProfiles={() => { settingsSection.set("Profiles & Providers"); navigate("settings"); }} />
        <View class="mx-0.5 h-3 w-px bg-[#ffffff20]" />
        <WorkspaceInbox store={inbox} agentStore={agentActivity}
          currentWorkspaceId={() => activeWorkspace()?.summary.workspaceId ?? ""}
          workspaceName={workspaceName} notifications={props.notifications}
          open={headerDialog() === "inbox"}
          onOpenChange={(open) => open ? headerDialog.set("inbox") : closeHeaderDialog("inbox")}
          onOpenAgent={openAgentConversation}
          onStopAgent={(session) => ThreadHost.cancelAttempt(nextCommandId("cancel"), session.workspaceId, "", session.attemptId)} />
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

  if (desktopAvailable && platform.os === "macos") {
    DesktopMenu.setApplicationMenu([
      {
        label: "Devcroft Next",
        submenu: [
          { role: "about" },
          { type: "separator" },
          { label: "Settings…", symbol: "gearshape", onSelect: () => navigate("settings") },
          { type: "separator" },
          { role: "hide" },
          { role: "hideOthers" },
          { role: "showAll" },
          { type: "separator" },
          { role: "quit" },
        ],
      },
      {
        label: "File",
        submenu: [
          { label: "New Session", symbol: "square.and.pencil", onSelect: () => openSessionDraft() },
          { label: "Open Terminal", symbol: "terminal", onSelect: () => toggleHeaderDialog("terminal") },
          { type: "separator" },
          { role: "close" },
        ],
      },
      {
        label: "Edit",
        submenu: [
          { role: "undo" },
          { role: "redo" },
          { type: "separator" },
          { role: "cut" },
          { role: "copy" },
          { role: "paste" },
          { role: "selectAll" },
        ],
      },
      {
        label: "View",
        submenu: [
          { label: "Toggle Sidebar", symbol: "sidebar.left", onSelect: () => sidebarOverride.set(!sidebarOpen()) },
          { label: "Command Palette", symbol: "command", onSelect: () => toggleHeaderDialog("switcher") },
          { type: "separator" },
          { label: "Actual Size", symbol: "textformat.size", onSelect: () => resetAppFontScale() },
          { label: "Zoom In", symbol: "plus.magnifyingglass", onSelect: () => stepAppFontScale(1) },
          { label: "Zoom Out", symbol: "minus.magnifyingglass", onSelect: () => stepAppFontScale(-1) },
          { type: "separator" },
          { role: "toggleFullScreen" },
        ],
      },
      {
        label: "Window",
        submenu: [
          { role: "minimize" },
          { role: "zoom" },
        ],
      },
    ]);
    DesktopMenu.setDockMenu([
      { label: "New Session", symbol: "square.and.pencil", onSelect: () => openSessionDraft() },
      { label: "Settings…", symbol: "gearshape", onSelect: () => navigate("settings") },
    ]);
    cleanup(() => {
      DesktopMenu.setApplicationMenu(null);
      DesktopMenu.setDockMenu(null);
    });
  }

  const SessionActions = () => () => {
    const session = activeSession();
    if (!session) return null;
    return (
      <Menu
        align="end"
        offset={2}
        popupClass={actionMenuClass}
        popupStyle={glassStyle}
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
            <Text class="text-[12px] text-[#d8d8e0]">Archive Session</Text>
          </MenuItem>
        )}
        <MenuItem accessibilityLabel="Delete Session" class={actionMenuItemClass} onSelect={() => openSessionCleanup(session.summary, "delete")}>
          <Icon name="trash" size={13} color="#ef796f" />
          <Text class="text-[12px] text-[#ef796f]">Delete Session</Text>
        </MenuItem>
      </Menu>
    );
  };

  const SessionTitle = (props: { session: SessionDto }) => (
    <View class="group min-w-0 gap-1.5 pb-2 pt-4">
      {renameDialog()?.inline && renameDialog()?.sessionId === props.session.summary.sessionId ? (
        <>
          <Input accessibilityLabel="Edit session title" autoFocus readonly={renameBusy()}
            value={renameValue()} onChange={({ value }) => renameValue.set(value)}
            submitBehavior="submit" onSubmit={() => void submitRename()}
            onBlur={() => { if (renameDialog()?.inline) void submitRename(); }}
            class="h-9 rounded-md border border-dev-focus bg-dev-field px-1.5 text-[22px] font-semibold text-dev-foreground" />
          {!!renameError() && <Text role="alert" class="text-xs text-dev-error">{renameError()}</Text>}
        </>
      ) : (
        <Button
          accessibilityLabel={`Rename session ${props.session.summary.title}`}
          disabled={props.session.summary.cleanupPhase !== "active"}
          class="flex-row items-center gap-2 self-start rounded-lg focus-visible:bg-[#ffffff10]"
          onPress={() => openRenameSession(props.session.summary, true)}
        >
          <Text class="min-w-0 shrink text-[22px] font-semibold text-[#efeff4]">{props.session.summary.title}</Text>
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
      {sessionColumns() && !sessionSurfaceOpen() && <View class="mt-1.5 h-px bg-[#232326]" />}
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
        <Menu align="start" offset={4} popupClass={`${glassPopupClass} w-[240px] p-1`} popupStyle={glassStyle} popupMacos={popupMacosProps}
          trigger={
            <View role="button" accessibilityLabel="Select session thread"
              class="h-[30px] min-w-0 flex-1 flex-row items-center gap-1.5 rounded-lg px-2 hover:bg-[#232329]">
              <View class="h-1.5 w-1.5 rounded-full bg-[#62c99d]" />
              <Text class="min-w-0 flex-1 line-clamp-1 text-[12px] text-[#efeff4]">
                {threads().find(({ id }) => id === selectedThreadId())?.label ?? "Main"}
              </Text>
              <Text class="min-w-0 shrink line-clamp-1 text-[11px] text-dev-muted">{modelLabel()}</Text>
              <Icon name="chevron" size={10} />
            </View>
          }>
          {threads().map(({ id, label }) => (
            <MenuItem accessibilityLabel={label} role="menuitemradio" checked={id === selectedThreadId()}
              class={actionMenuItemClass} onSelect={() => {
                if (id !== selectedThreadId()) selectSessionConversation(id, true);
              }}>
              <Text class="min-w-0 flex-1 line-clamp-1 text-[12px] text-[#efeff4]">{label}</Text>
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
        class={`min-h-0 max-w-full shrink-0 ${rightPaneSurfaceClass} ${inspectorDocked() ? "" : "absolute bottom-0 right-0 top-0 z-20 shadow-2xl"}`}
        style={{ ...paneGlassStyle, width: Math.min(424, windowSize().width * (inspectorDocked() ? 0.3 : 0.9)) }}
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
            : <Text class="p-3 text-[12px] text-[#a3a3ad]">{actionError() || "Loading thread…"}</Text>;
        }}
      </View>
    );
  };

  const SettingsDialog = () => (
    <Dialog
      accessibilityLabel={settingsPage() === "settings" ? "Global Settings dialog" : "Workspace Settings dialog"}
      animation="fade"
      backdropClass="bg-[#00000099]"
      class="absolute inset-x-0 top-0 items-center justify-center"
      style={{ bottom: navigationPreset() === "neovim" ? 24 : 0 }}
      closeOnEscape={navigationPreset() !== "neovim"}
      onOpenChange={({ open }) => { if (!open) settingsPage.set(undefined); }}
    >
      <View class="overflow-hidden rounded-xl border border-[#303034] bg-dev-field shadow-2xl"
        style={{ width: Math.min(980, windowSize().width - 32), height: Math.min(680, windowSize().height - 32) }}>
        <View class="min-h-0 min-w-0 flex-1 flex-row">
          <View ref={(node) => { settingsNavigationRef = node; }} focusable onFocusIn={() => setActivePane("settings-nav")}
            class="relative min-h-0 shrink-0 border-r border-[#242429] bg-dev-sidebar" style={{ width: windowSize().width >= 900 ? 228 : 172 }}>
            <PaneFocusRing pane="settings-nav" style={{ borderTopLeftRadius: 11, borderBottomLeftRadius: 11 }} />
            <View class="h-11 shrink-0 flex-row items-center justify-between px-3">
              <Text class="text-[13px] font-semibold text-[#efeff2]">
                {settingsPage() === "settings" ? "Settings" : "Workspace Settings"}
              </Text>
              {settingsPage() === "settings" && (
                <Text class="rounded border border-[#2b2b32] bg-[#19191f] px-1 py-0.5 font-mono text-[10px] text-[#858593]">
                  {keymap.label("mod+,")}
                </Text>
              )}
            </View>
            {settingsPage() === "workspace-settings" && (
              <MenuButton accessibilityLabel="Settings workspace" class={`${toolbarButtonClass} mx-2 mt-2 justify-start`}
                items={workspaces().map((workspace) => ({
                  id: workspace.workspaceId, label: workspace.name, checked: workspace.workspaceId === activeWorkspace()?.summary.workspaceId,
                }))}
                onSelect={({ id }) => { if (id !== activeWorkspace()?.summary.workspaceId) void openWorkspace(id); }}>
                <Icon name="folder" size={13} />
                <Text class="min-w-0 flex-1 line-clamp-1 text-[12px] text-[#efeff2]">{activeWorkspace()?.summary.name ?? "Workspace"}</Text>
                <Icon name="chevron" size={11} />
              </MenuButton>
            )}
            <Scroll class="min-h-0 flex-1" scrollbar={false} contentClass="gap-0.5 px-2 pb-2">
              {settingsNavigationSections().map(({ id, icon }) => (
                <Button
                  ref={bindMapRef(settingsNavRowRefs, id)}
                  accessibilityLabel={id}
                  selected={settingsSection() === id}
                  class="h-[34px] flex-row items-center gap-2 rounded-lg px-2.5 hover:bg-[#1a1a20] selected:bg-[#26262d]"
                  onPress={() => settingsSection.set(id)}
                >
                  <Icon name={icon} size={14} color={settingsSection() === id ? "#ededf2" : "#838391"} />
                  <Text class={`min-w-0 flex-1 line-clamp-1 text-[12px] ${settingsSection() === id ? "font-medium text-[#f2f2f5]" : "text-[#9a9aa8]"}`}>{id}</Text>
                </Button>
              ))}
            </Scroll>
            {settingsPage() === "settings" && (
              <Text class="px-3 pb-2.5 text-[10.5px] leading-[15px] text-[#717180]">Shared across all workspaces and profiles.</Text>
            )}
          </View>
          <SettingsView
            section={settingsSection()}
            onSectionChange={settingsSection.set}
            dataDir={dataDir()}
            profiles={profiles()}
            workspace={activeWorkspace()}
            onDataDirChanged={(info) => dataDir.set(info)}
            onProfilesChanged={reloadProfilesAndWorkspaces}
            onWorkspaceChanged={(ws) => activeWorkspace.set(ws)}
            onWorkspaceDeleted={async () => {
              await reloadProfilesAndWorkspaces();
              navigate("sessions");
            }}
            onAddPullRequest={() => { settingsPage.set(undefined); addPrOpen.set(true); }}
          />
          <View class="absolute right-3 top-3">
            <IconButton label="Close settings" icon="close" size={13} class="h-6 w-6 rounded-full bg-[#17171b]" onPress={() => settingsPage.set(undefined)} />
          </View>
        </View>
      </View>
    </Dialog>
  );

  const SidebarToggle = (toggle?: { labels?: { hide: string; show: string } }) => (
    <Button
      accessibilityLabel={sidebarOpen() ? (toggle?.labels?.hide ?? "Hide sidebar") : (toggle?.labels?.show ?? "Show sidebar")}
      selected={sidebarOpen()}
      onPress={() => sidebarOverride.set(!sidebarOpen())}
      class={windowActionButtonClass}
      style={glassControlStyle}
    >
      <Icon name="panelLeft" size={15} color={sidebarOpen() ? "#e2e2e9" : undefined} />
    </Button>
  );

  const DevBadge = () => () => connection()?.devMode && windowSize().width >= 800 && (
    <Text class="shrink-0 rounded-full bg-[#332816] px-1.5 py-0.5 text-[9px] font-semibold text-[#f5c86b]">DEV</Text>
  );

  const rightOpen = () => !!rightSidebarToggle() && (rightPaneSlot()?.open() ?? (page() === "artifacts" ? artifactInspectorOpen()
    : page() === "repositories" ? repoAssistantOpen() : inspectorOpen()));
  const RightToggle = () => () => {
    const toggle = rightSidebarToggle();
    if (!toggle) return null;
    const label = page() === "tasks" ? "Toggle task inspector" : page() === "artifacts" ? "Toggle artifact inspector"
      : page() === "repositories" ? "Toggle repository assistant" : page() === "pull-requests"
      ? (activePrId() ? "Toggle PR review chat" : "Toggle PR inspector") : "Toggle session inspector";
    return (
      <Button accessibilityLabel={label} selected={rightOpen()} class={headerIconButtonClass}
        style={glassControlStyle} onPress={toggle}>
        <Icon name="panelRight" size={15} color={rightOpen() ? "#e2e2e9" : undefined} />
      </Button>
    );
  };

  const sessionInspectorMainSummary = () => {
    const summary = activeSnapshot()?.summary;
    if (summary?.kind === "session_main") return summary;
    const main = sessionMainSummary();
    return main?.sessionId === activeSession()?.summary.sessionId ? main : null;
  };

  const RepositoryHeaderLeading = () => (
    <View class={glassPillClass} style={glassStyle}>
      <Icon name="folder" size={12} color="#7aa2f7" />
      <Text class="line-clamp-1 text-[12px] font-medium text-[#efeff4]">
        {selectedWorkspaceRepo()?.repoName ?? (selectedRepoId() === null ? "Repositories" : "Workspace Root")}
      </Text>
    </View>
  );

  let repositoryQuestion: InputRef | undefined;
  const askAboutFile = (excerpt?: FileExcerpt) => {
    const key = repoExplorerKey();
    repoDrafts.update((all) => ({ ...all, [key]: { ...all[key], excerpt } }));
    repoAssistantOverride.set(true);
    setTimeout(() => repositoryQuestion?.focus(), 0);
  };
  const toggleRepoTerminal = () => {
    const session = editorSession();
    if (session) openCheckoutTerminal(session, selectedRepoId() ?? undefined);
    else if (selectedRepoId() !== null) repoTerminalOpen.update((open) => !open);
    else headerDialog.set("terminal");
  };
  const launchEditor = async () => {
    const repo = selectedWorkspaceRepo();
    if (!repo) return;
    try {
      await HostBridge.openExternalEditor(preferredExternalEditor().target, artifactWorkspaceId(), editorCheckout()?.canonicalRelPath ?? repo.discoveryRelPath);
    } catch (error) {
      showToast(String(error), "error");
    }
  };
  const RepositoryHeaderTrailing = () => (
    <>
      {selectedRepoId() !== null && repoDirty() && (
        <Button accessibilityLabel="Save repository file" onPress={() => saveRepoFile?.()}
          class="h-6 justify-center rounded-md border border-dev-outline bg-dev-card px-2 hover:bg-dev-panel">
          <Text class="text-[11px] font-medium text-[#74d6af]">Save</Text>
        </Button>
      )}
      {selectedWorkspaceRepo() && (
        <Button accessibilityLabel="Open repository in external editor" onPress={launchEditor}
          class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-dev-outline bg-dev-card px-2 hover:bg-dev-panel">
          <Icon name="externalLink" size={11} color="#7eb6fa" />
          <Text class="max-w-[110px] line-clamp-1 text-[11px] text-dev-secondary">{preferredExternalEditor().label}</Text>
        </Button>
      )}
      <Button accessibilityLabel="Open repository terminal" selected={repoTerminalVisible()}
        class="h-6 w-6 items-center justify-center rounded-md hover:bg-[#ffffff10]"
        onPress={toggleRepoTerminal}>
        <Icon name="terminal" size={14} color={repoTerminalVisible() ? "#e2e2e9" : undefined} />
      </Button>
      <MenuButton accessibilityLabel="Repository actions" class="h-6 w-6 items-center justify-center rounded-md hover:bg-[#ffffff10]"
        items={[{ id: "all", label: "All Repositories" }, { id: "root", label: "Workspace Root" }]}
        onSelect={({ id }) => selectWorkspaceRepo(id === "root" ? "" : null)}>
        <Icon name="more" size={15} />
      </MenuButton>
    </>
  );

  type RepoDraft = { excerpt?: FileExcerpt; question?: string; selection?: ThreadModelSelection };
  const repoDrafts = signal<Record<string, RepoDraft>>({});
  const RepositoryAssistant = () => {
    const repo = () => selectedWorkspaceRepo();
    const key = repoExplorerKey;
    const path = () => editorStore.activeTabByRepo()[key()] ?? "";
    const count = () => editorStore.fileListsByRepo()[key()]?.entries.filter((entry) => !entry.isDir).length ?? 0;
    const excerpt = () => repoDrafts()[key()]?.excerpt;
    const question = () => repoDrafts()[key()]?.question ?? "";
    const model = () => repoDrafts()[key()]?.selection ?? defaultSessionSelection(activeWorkspace()!);
    const updateDraft = (patch: RepoDraft) => {
      const id = key();
      repoDrafts.update((all) => ({ ...all, [id]: { ...all[id], ...patch } }));
    };
    const prepare = () => {
      const name = repo()?.repoName;
      if (!name || !question().trim() || actionBusy()) return;
      const reference = excerpt();
      const context = [`Repository: ${name}`];
      if (editorCheckout()) context.push(`Checkout: ${editorBranch()} (${editorSession()!.summary.title})`);
      if (reference) context.push(`File: ${reference.path}:${reference.lines}`, reference.text);
      else if (path()) context.push(`File: ${path()}`);
      const prompt = [...context, "", question().trim()].join("\n");
      const chosen = model();
      batch(() => {
        updateDraft({ question: "", excerpt: undefined });
        openSessionDraft();
        drafts.update((all) => ({ ...all, [draftComposerId]: prompt }));
        modelSelections.update((all) => ({ ...all, [draftComposerId]: chosen }));
      });
    };
    let assistantContainerRef: ViewRef | undefined;
    let assistantScrollRef: ScrollRef | undefined;
    let assistantScrollY = 0;
    const questionFocused = signal(false);
    effect(() => registerPane({
      id: "inspector",
      focusTarget: () => assistantContainerRef,
      move: (delta) => {
        assistantScrollY = Math.max(0, assistantScrollY + delta * 72);
        assistantScrollRef?.scrollTo({ y: assistantScrollY, animated: false });
      },
      halfPage: (dir) => {
        assistantScrollY = Math.max(0, assistantScrollY + dir * 240);
        assistantScrollRef?.scrollTo({ y: assistantScrollY, animated: false });
      },
      top: () => {
        assistantScrollY = 0;
        assistantScrollRef?.scrollTo({ y: 0, animated: false });
      },
      bottom: () => {
        assistantScrollRef?.scrollToEnd({ animated: false });
      },
      primaryInput: () => {
        if (!repositoryQuestion) return false;
        repositoryQuestion.focus();
        return true;
      },
    }));
    effect(() => {
      if (!questionFocused()) return;
      const unbind = keymap.bind("mod+enter", prepare, { when: "always", overFocused: true });
      const unregScope = registerShortcutScope({
        id: "repository-question-input",
        blocksGlobal: false,
        shortcuts: () => ({
          left: [{ key: keymap.label("mod+enter"), label: "Prepare" }],
          right: [{ key: "esc", label: "Normal" }],
        }),
      });
      return () => { unbind(); unregScope(); };
    });
    const assistantHeader = () => (
      <>
        <Icon name="folder" size={12} color="#7aa2f7" />
        <Text class="min-w-0 flex-1 line-clamp-1 text-[12px] text-dev-foreground">{repo()?.repoName}</Text>
        <Text class="font-mono text-[10px] text-[#757584]">{editorBranch()}</Text>
        {!inspectorDocked() && <IconButton label="Close repository assistant" icon="close" size={12} onPress={() => repoAssistantOverride.set(false)} />}
      </>
    );
    return (
      <View
        ref={(node) => { assistantContainerRef = node; }}
        focusable
        onFocusIn={() => setActivePane("inspector")}
        accessibilityLabel="Repository assistant"
        style={{ ...paneGlassStyle, width: windowSize().width >= 1280 ? 340 : 320 }}
        macos={paneMacosProps}
        class={`relative min-h-0 max-w-full shrink-0 ${rightPaneSurfaceClass} ${inspectorDocked() ? "" : "absolute bottom-0 right-0 top-0 z-20 shadow-2xl"}`}
      >
        <PaneFocusRing pane="inspector" />
        {inspectorDocked() && columnTitleBar() ? (
          <TitleBar class="h-[52px] shrink-0 items-center gap-2 px-3">
            {assistantHeader()}
          </TitleBar>
        ) : (
          <View class="h-[52px] shrink-0 flex-row items-center gap-2 border-b border-[#24242a] px-2.5">
            {assistantHeader()}
          </View>
        )}
        <Scroll ref={(node) => { assistantScrollRef = node; }} onScroll={({ offset }) => { assistantScrollY = offset.y; }} class="min-h-0 flex-1" contentClass="grow items-center justify-center px-6 py-4">
          <View class="w-full max-w-[264px] items-center gap-1.5">
            <View class="h-7 w-7 items-center justify-center rounded-lg border border-[#292930] bg-[#19191f]"><Icon name="fileCode" size={15} color="#aa92ff" /></View>
            <Text class="text-center text-[13px] font-semibold text-[#eeeef2]">{repo()?.repoName} Assistant</Text>
            <Text class="mb-2 text-center text-[12px] leading-[19px] text-[#90909e]">Ask about this file or repository, trace how symbols connect, or select lines in the editor to ask about them below.</Text>
            {() => [excerpt() ? "Explain selection" : path() ? `Explain ${path().split("/").pop()}` : "Explain this repository", "Trace symbol references", "Find edge cases"].map((label, index) => (
              <Button class={`h-7 w-full flex-row items-center gap-2 rounded-md border px-2 hover:bg-[#26262c] ${index ? "border-dev-divider bg-[#0c0d11]" : "justify-center border-transparent bg-[#ffffff24]"}`}
                onPress={() => updateDraft({ question: label })}>
                <Icon name={index ? "code" : "spark"} size={11} color="#ad9cea" />
                <Text class="min-w-0 shrink line-clamp-1 text-[11.5px] text-dev-secondary">{label}</Text>
              </Button>
            ))}
            <View class="mt-2 w-full items-center border-t border-[#24242a] pt-3">
              <Text class="font-mono text-[10px] text-[#81818f]">{[editorBranch(), editorSession() ? "session" : shortSha(repo()?.indexedCommitSha ?? ""), `${count()} files`].filter(Boolean).join(" · ")}</Text>
            </View>
          </View>
        </Scroll>
        <View class="m-2.5 shrink-0 rounded-[14px] border border-[#ffffff20] bg-[#ffffff0f] p-2.5">
          {excerpt() && (
            <View class="mb-1 flex-row items-center gap-1">
              <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#b1c5f5]">{excerpt()!.path}:{excerpt()!.lines}</Text>
              <IconButton label="Remove code selection" icon="close" size={11} onPress={() => updateDraft({ excerpt: undefined })} />
            </View>
          )}
          <Input ref={(node) => { repositoryQuestion = node; }} accessibilityLabel="Repository question" multiline value={question()} onChange={({ value }) => updateDraft({ question: value })}
            onFocus={() => questionFocused.set(true)} onBlur={() => questionFocused.set(false)}
            placeholder="Ask about this file or repository…" class="h-10 text-[12px] text-dev-foreground placeholder:text-[#777785]" />
          <View class="flex-row items-center justify-end gap-1">
            <WorkspaceModelPicker compact instances={activeProfile()?.providerInstances ?? []} value={model()} onChange={(selection) => updateDraft({ selection })} />
            <Button accessibilityLabel="Prepare repository session" disabled={actionBusy() || !question().trim()} onPress={prepare}
              class="h-6 w-6 items-center justify-center rounded-full bg-[#393940] disabled:opacity-40"><Icon name="send" size={12} /></Button>
          </View>
        </View>
      </View>
    );
  };

  const dockSessionInspector = computed(() => inspectorDocked() && !sessionSurfaceOpen());
  const showDockedInspector = computed(() => dockSessionInspector() && isSessionSelected()
    && !!sessionInspectorWorkspaceId() && inspectorOpen());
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
        onCheckoutRepo={async (repoId) => { await checkoutSessionRepo(repoId); }}
        artifactVersion={artifactVersion()}
        mainSummary={sessionInspectorMainSummary()}
        activeConversationId={activeConversationId()}
        instances={activeProfile()?.providerInstances ?? []}
        overlay={!inspectorDocked()}
        onRepoTerminal={(repo) => selectTool("terminal", repo.workspaceRepoId)}
        onSelectConversation={(targetId) => selectSessionConversation(targetId)}
        onOpenTask={openTask}
        onNewChild={() => createChildDialog.set({})}
        onOpenArtifact={(artifact) => openArtifact(workspaceId, artifact.artifactId, artifact.latestRev, undefined, activeConversationId())}
        onOpenPullRequest={(pullRequestId) => void openPullRequest(workspaceId, pullRequestId)}
        onOpenRepoDiff={(repo) => selectTool("diff", repo.workspaceRepoId)}
        onOpenRepoEditor={(repo) => selectTool("editor", repo.workspaceRepoId)}
        onUpdateRepoBase={(repo, baseRef) => updateSessionRepoBase(repo.workspaceRepoId, baseRef)}
        onClose={() => inspectorOverride.set(false)}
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
            {!sidebarOpen() && <WorkspacePicker inToolbar />}
            <SidebarToggle labels={slot()?.sidebarToggleLabel?.()} />
            {page() === "sessions" && activeWorkspace() && <ThreadsNewButton compact={compactHeader()} />}
            {page() === "repositories" && editorSession() && (
              <Button accessibilityLabel="Back to session" onPress={() => backToSession()} class={glassPillClass} style={glassStyle}>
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
          if (page() === "repositories" && activeWorkspace() && selectedRepoId() === null) return (
            <View class="shrink-0 flex-row items-center gap-1.5 border-b border-dev-divider px-3 pb-1.5">
              <RepositoryHeaderLeading /><View class="flex-1" /><RepositoryHeaderTrailing />
            </View>
          );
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
    const headerCls = `h-[52px] shrink-0 items-center gap-1.5 px-2.5 ${slot.headerBorder?.() ? "border-b border-[#24242a]" : ""} ${slot.headerClass?.() ?? ""}`;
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
        <View class="shrink-0 flex-row items-center justify-between gap-3 border-b border-[#5f471c] bg-[#241b0d] px-3 py-1.5">
          <View class="min-w-0 flex-1 flex-row items-center gap-2">
            <Icon name="alert" size={13} color="#f0b649" />
            <Text class="truncate text-[11.5px] text-[#f5d28c]">
              A newer Devcroft Next host is installed. Restart the host to apply backend updates (running agents and terminals will stop).
            </Text>
          </View>
          <View class="shrink-0 flex-row items-center gap-1.5">
            <Button
              accessibilityLabel="Restart Devcroft Next host"
              disabled={hostRestartPending()}
              onPress={() => void restartHost()}
              class="h-6 items-center justify-center rounded border border-[#755722] bg-[#362710] px-2.5 hover:bg-[#473416]"
            >
              <Text class="text-[11px] font-medium text-[#fae0a8]">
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

  const renderRepositoriesSidebar = () => {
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
        const updated = await WorkspaceHost.refreshRepoIndex(nextCommandId("refresh-index"), wsId);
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
                  class="h-[30px] flex-row items-center gap-1.5 rounded-[10px] border border-dev-divider bg-[#ffffff08] px-2 hover:bg-[#ffffff12]"
                >
                  <Icon name={!hasSelection ? "grid" : repo ? "folder" : "layers"} size={12} color={hasSelection ? "#7aa2f7" : "#7c7c8a"} />
                  <Text class={`min-w-0 flex-1 line-clamp-1 font-mono text-[11.5px] font-medium ${hasSelection ? "text-[#ececf2]" : "text-dev-muted"}`}>
                    {!hasSelection ? "Select repository…" : repo ? repo.repoName : "Workspace Root"}
                  </Text>
                  <Icon name="chevron" size={10} color="#7c7c8a" />
                </View>
              )}
            >
              <MenuItem
                accessibilityLabel="All Repositories"
                class="flex-row items-center gap-2 rounded-lg px-2 py-1.5 focus:bg-[#24242d] hover:bg-[#24242d]"
                onSelect={() => selectWorkspaceRepo(null)}
              >
                <Icon name="grid" size={12} color={!hasSelection ? "#7aa2f7" : "#7c7c8a"} />
                <Text class={`min-w-0 flex-1 text-[11.5px] ${!hasSelection ? "font-semibold text-[#f0f0f5]" : "text-[#d2d2dc]"}`}>
                  All Repositories
                </Text>
                {!hasSelection && <Icon name="check" size={11} color="#63c798" />}
              </MenuItem>
              <View class="my-1 h-px bg-[#24242c]" />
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
                    class="flex-row items-center gap-2 rounded-lg px-2 py-1.5 focus:bg-[#24242d] hover:bg-[#24242d]"
                    onSelect={() => chooseRepo(item.workspaceRepoId)}
                  >
                    <Icon name="folder" size={12} color={isSelected ? "#7aa2f7" : "#7c7c8a"} />
                    <View class="min-w-0 flex-1 gap-0.5">
                      <Text class={`line-clamp-1 font-mono text-[11.5px] ${isSelected ? "font-semibold text-[#f0f0f5]" : "text-[#d2d2dc]"}`}>
                        {item.repoName}
                      </Text>
                      <View class="flex-row items-center gap-1">
                        <Icon name="branch" size={9} color="#6d6d7b" />
                        <Text class="font-mono text-[10px] text-[#757584]">
                          {item.defaultBranch || "main"}
                          {item.indexedCommitSha ? ` · ${shortSha(item.indexedCommitSha)}` : ""}
                        </Text>
                      </View>
                    </View>
                    {isSelected && <Icon name="check" size={11} color="#63c798" />}
                  </MenuItem>
                );
              })}
              <View class="my-1 h-px bg-[#24242c]" />
              <MenuItem
                accessibilityLabel="Workspace Root"
                class="flex-row items-center gap-2 rounded-lg px-2 py-1.5 focus:bg-[#24242d] hover:bg-[#24242d]"
                onSelect={() => selectWorkspaceRepo("")}
              >
                <Icon name="layers" size={12} color={currentRepoSelection === "" ? "#7aa2f7" : "#7c7c8a"} />
                <View class="min-w-0 flex-1 gap-0.5">
                  <Text class={`line-clamp-1 font-mono text-[11.5px] ${currentRepoSelection === "" ? "font-semibold text-[#f0f0f5]" : "text-[#d2d2dc]"}`}>
                    Workspace Root
                  </Text>
                  <Text class="font-mono text-[10px] text-[#757584]">AGENTS.md · skills/</Text>
                </View>
                {currentRepoSelection === "" && <Icon name="check" size={11} color="#63c798" />}
              </MenuItem>
              <View class="my-1 h-px bg-[#24242c]" />
              <MenuItem
                accessibilityLabel="Sync all repositories"
                class="flex-row items-center gap-2 rounded-lg px-2 py-1.5 focus:bg-[#24242d] hover:bg-[#24242d]"
                onSelect={() => void syncAllRepos()}
              >
                <Icon name="refresh" size={11} color="#7aa2f7" />
                <Text class="text-[11px] font-medium text-[#b8c9f0]">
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
              class="h-[30px] w-[30px] rounded-[10px] border border-dev-divider bg-[#ffffff08]"
              color="#9696a4"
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
            <Text class="text-[11px] text-[#a4baf0]">{checkingOut() ? "Checking out…" : "Check out to edit"}</Text>
          </MenuButton>
        )}
        {hasSelection ? (
          <>
            <View class="shrink-0 flex-row items-center justify-between px-3 pb-1 pt-2">
              <View class="flex-row items-center gap-1.5">
                <Text class="text-[10px] font-semibold uppercase tracking-[0.6px] text-[#6d6d7b]">Files</Text>
                <Text class="font-mono text-[10px] text-[#5e5e6c]">
                  {fileListState?.loading ? "…" : fileCount}
                </Text>
              </View>
              {repo && (
                <View class="min-w-0 shrink flex-row items-center gap-1">
                  {editorCheckout() && !editorCheckout()?.writeLockAttemptId && <IconButton label="Explorer actions" icon="more" size={12}
                    onPress={() => explorerActions.update((open) => !open)} />}
                  <Menu align="end" open={checkoutPickerOpen()} onOpenChange={({ open }) => checkoutPickerOpen.set(open)}
                    popupClass={`${workspaceSurfaceClass} w-[260px] gap-1 rounded-xl p-1.5 shadow-2xl`}
                    trigger={<View role="button" accessibilityLabel="Editor checkout" class="h-6 min-w-0 shrink flex-row items-center gap-1 rounded-md px-1 hover:bg-[#ffffff10]">
                      <Icon name="branch" size={10} color="#7aa2f7" />
                      <Text class="min-w-0 shrink line-clamp-1 font-mono text-[10px] text-dev-muted">{editorBranch() || "main"}</Text>
                      {editorCheckout()?.writeLockAttemptId && <Icon name="lock" size={10} color="#efb742" />}
                      <Icon name="chevron" size={10} />
                    </View>}>
                    <MenuItem accessibilityLabel="Editor canonical checkout" onSelect={() => selectWorkspaceRepo(targetRepoId)}
                      class="flex-row items-center gap-2 rounded-lg px-2 py-1.5 hover:bg-dev-panel">
                      <Icon name="branch" size={11} color="#34d399" />
                      <Text class="flex-1 font-mono text-[11px] text-dev-body">{repo.defaultBranch || "main"} · default</Text>
                      {!editorSession() && <Icon name="check" size={11} />}
                    </MenuItem>
                    <Text class="px-2 text-[10px] uppercase text-dev-muted">Session checkouts</Text>
                    {() => editorOptions().map((checkout) => {
                      const { session } = checkout;
                      return <MenuItem accessibilityLabel={`Editor checkout: ${session.summary.title}`}
                        onSelect={() => selectWorkspaceRepo(targetRepoId, session)}
                        class="flex-row items-center gap-2 rounded-lg px-2 py-1.5 hover:bg-dev-panel">
                        <Icon name={checkout.writeLockAttemptId ? "lock" : "branch"} size={11} color="#7aa2f7" />
                        <View class="min-w-0 flex-1">
                          <Text class="line-clamp-1 font-mono text-[11px] text-dev-body">{checkout.branchName || "detached"}</Text>
                          <Text class="line-clamp-1 text-[10px] text-dev-muted">{session.summary.title}</Text>
                        </View>
                        {editorSessionId() === session.summary.sessionId && <Icon name="check" size={11} />}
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
            <Text class="text-[11.5px] leading-[17px] text-[#757584]">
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
        <Button accessibilityLabel="Clear artifact filter" class="mx-2 h-6 flex-row items-center gap-2 rounded-md bg-[#60a5fa16] px-2"
          onPress={() => artifactFilter.set("all")}>
          <Text class="flex-1 text-[11px] text-[#98c4f8]">Filtered · {artifactFormat(artifactFilter())}</Text>
          <Icon name="close" size={10} color="#98c4f8" />
        </Button>
      )}
      <Scroll class="min-h-0 flex-1" scrollbar={false} contentClass="gap-0.5 px-1 pt-2 pb-14">
        {() => {
          const list = workspaceArtifacts();
          const entries = filteredSidebarArtifacts();
          const selectArtifact = (artifact: ArtifactSummaryDto) => {
            openArtifact(list!.workspaceId, artifact.artifactId, artifact.latestRev);
            if (!docked) sidebarOverride.set(false);
          };
          return (
            <>
              {!!artifactListError() && (
                <View class="gap-2 p-2.5">
                  <Text role="alert" class="text-[12px] text-dev-error-label">Could not load artifacts. {artifactListError()}</Text>
                  <Button class={toolbarButtonClass} onPress={() => artifactVersion.update((n) => n + 1)}>
                    <Text class="text-[11px] text-[#d6d6e0]">Retry</Text>
                  </Button>
                </View>
              )}
              {entries.map((artifact) => {
                const selected = () => selectedArtifact()?.artifactId === artifact.artifactId;
                const cursor = () => isPaneFocused("sidebar") && effectiveArtifactCursorId() === artifact.artifactId;
                return (
                  <Button
                    ref={bindMapRef(artifactRowRefs, artifact.artifactId)}
                    accessibilityLabel={artifact.title}
                    class={`${sidebarRowBase} h-8 flex-row items-center gap-2 ${sidebarRowTone(selected(), cursor())}`}
                    selected={selected()}
                    onPress={() => selectArtifact(artifact)}
                  >
                    <Icon name={artifact.mimeType === "text/markdown" ? "fileCode" : "code"} size={13}
                      color={artifact.mimeType === "text/markdown" ? "#34d399" : "#38bdf8"} />
                    <Text class="min-w-0 flex-1 line-clamp-1 text-[12.5px] text-dev-body">{artifact.title}</Text>
                    <Text class="font-mono text-[10.5px] text-[#848491]">{formatRelativeTime(artifact.updatedAtMs)}</Text>
                  </Button>
                );
              })}
              {!entries.length && !artifactListError() && (
                <Text class="px-2.5 py-3 text-[12px] text-[#9696a3]">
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
      <Scroll class="min-h-0 flex-1" scrollbar={false} contentClass="gap-1.5 px-2 pt-1.5 pb-[68px]"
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
          if (page() === "repositories" && activeWorkspace()) return renderRepositoriesSidebar();
          if (page() === "artifacts") return renderArtifactsSidebar(sidebar.docked);
          if (page() === "sessions") return renderSessionsSidebar();
          return null;
        }}
      </View>
    </View>
  );

  return (
    <View
      ref={(node) => registerNormalFocusSink(node)}
      focusable
      class="min-h-0 flex-1 bg-dev-canvas"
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
          <View class="w-full max-w-[460px] gap-3 rounded-2xl border border-[#3a2a2d] bg-dev-panel p-5">
            <Text class="text-[15px] font-semibold text-[#f3f3f7]">Unable to connect to Devcroft Next Host</Text>
            <Text role="alert" class="text-[12px] leading-[18px] text-dev-error">{connectionError()}</Text>
            <View class="flex-row flex-wrap items-center gap-2">
              <Button
                accessibilityLabel="Retry host connection"
                disabled={hostRestartPending()}
                onPress={() => void connectToHost()}
                class="h-8 items-center justify-center self-start rounded-lg bg-dev-foreground px-3.5 hover:bg-white"
              >
                <Text class="text-[12px] font-semibold text-dev-on-primary">Retry Connection</Text>
              </Button>
              <Button
                accessibilityLabel="Restart host and retry connection"
                disabled={hostRestartPending()}
                onPress={() => void restartHost()}
                class="h-8 items-center justify-center self-start rounded-lg border border-[#32323c] bg-[#1c1c22] px-3.5 hover:bg-[#25252d]"
              >
                <Text class="text-[12px] font-medium text-[#d4d4de]">
                  {hostRestartPending() ? "Restarting…" : "Restart Host & Retry"}
                </Text>
              </Button>
            </View>
          </View>
        </View>
      ) : connecting() ? (
        <View class="min-h-0 flex-1 items-center justify-center">
          <Text class="text-xs text-dev-muted">Connecting to Devcroft Next Host…</Text>
        </View>
      ) : (
        <View class={`relative min-h-0 flex-1 ${sessionSurfaceOpen() ? "m-3 overflow-hidden rounded-[18px] border border-[#ffffff20] bg-dev-canvas shadow-2xl" : ""}`}
          style={{ filter: headerDialogBlur(), marginTop: sessionSurfaceOpen() && platform.os === "macos" ? Math.max(52, titleBar().height) : undefined }}>
          {() => sessionSurfaceOpen() && sidebarSlot()?.surfaceToolbar?.()}
          {sessionSurfaceOpen() && workspaceMenuOpen() && (sidebarDocked() || !sidebarOpen()) && (
            <View class="absolute left-2 top-2 z-30"><WorkspacePicker inToolbar /></View>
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
              class={`absolute bottom-0 left-0 top-0 z-30 shrink-0 border-r border-dev-divider shadow-2xl ${paneSurfaceClass}`}
              style={{ ...paneGlassStyle, width: Math.min(appSidebarWidth(), windowSize().width - 32) }}
              macos={paneMacosProps}
            >
              {() => {
                const pane = activeSidebarPane();
                return pane ? <PaneFocusRing pane={pane} /> : null;
              }}
              <View class="h-[52px] flex-row items-center justify-between pr-2" style={{ paddingLeft: Math.max(12, windowControlInset()) }}>
                <WorkspacePicker /><IconButton icon="close" label="Close sidebar" onPress={() => sidebarOverride.set(false)} />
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
                  class={`relative min-h-0 flex-1 ${paneSurfaceClass}`}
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
                  handleAccessibilityLabel={showDockedInspector() ? "Resize session inspector" : resizableRightPane()?.resizable?.handleLabel ?? "Resize right pane"}
                  handleClass={sidebarResizeHandleClass}
                >
                  <ResizablePanel minSize={180} class="min-h-0 min-w-0 flex-1">
                    <View class={`relative min-h-0 min-w-0 flex-1 ${isSessionSelected() && !sessionSurfaceOpen() ? "bg-dev-conversation" : centerPaneSurfaceClass}`}>
                      {focusRingInChatColumn() && <PaneFocusRing pane="center" />}
                      {columnTitleBar() && !sessionSurfaceOpen() && <CenterPaneHeader />}
                      <ResizablePanelGroup
                        axis="vertical"
                        class="min-h-0 flex-1"
                        handleAccessibilityLabel="Resize repository terminal"
                        handleClass="bg-[#28282e] group-hover:bg-[#50505c] group-active:bg-[#62a78b]"
                        handleThumbClass="h-9 w-[3px] rounded-full bg-[#494953] group-hover:bg-[#848490] group-active:bg-[#79b79e]"
                      >
                    <ResizablePanel minSize={160} class="relative min-h-0 flex-row">
                      {keepSessionChat() && (
                        <View class={page() === "sessions" ? "min-h-0 min-w-0 flex-1" : "hidden"}>
                          <ConversationSurface
                            inactive={page() !== "sessions"}
                            workspaceId={artifactWorkspaceId()}
                            snapshot={activeSnapshot()!}
                            session={activeSession()}
                            focusRingInColumn={focusRingInChatColumn()}
                          />
                        </View>
                      )}
                      {wikiMounted() && (
                        <View class={page() === "wiki" ? "min-h-0 min-w-0 flex-1" : "hidden"}>
                          <WikiView
                            onSidebar={registerSidebar} onChoose={closeSidebarDrawer}
                            target={wikiTarget()}
                            drafts={wikiDrafts}
                            visible={page() === "wiki"}
                            onPastePending={wikiPasting.set}
                            onSelectedChange={(slug) => activeWikiSlug.set(slug)}
                          />
                        </View>
                      )}
                      {() => {
                        if (page() === "wiki") return null;
                        const destination = page();
                        const tabs = workspaceTabs();
                        if (destination === "tools") return <ToolsView onSidebar={registerSidebar} onChoose={closeSidebarDrawer} />;
                        if (destination === "general-chats") {
                          return (
                            <GeneralChatsView
                              onSidebar={registerSidebar} onChoose={closeSidebarDrawer}
                              profiles={profiles()}
                              defaultProfileId={activeProfile()?.profileId ?? ""}
                              target={generalChatTarget()}
                              onVisibleConversation={(id) => generalConversation.set(id)}
                              unreadAttempt={unreadAttempt} onResultSeen={onResultSeen}
                              onOpenWiki={openWikiEntry}
                              onOpenProfiles={() => batch(() => {
                                settingsSection.set("Profiles & Providers");
                                navigate("settings");
                              })}
                            />
                          );
                        }
                        if (destination === "tasks") {
                          const workspaceId = tabs.workspaceId;
                          if (!workspaceId) return null;
                          return (
                            <TasksView
                              tab={tabs.tasks}
                              workspace={activeWorkspace()!}
                              taskId={selectedTaskId()}
                              revision={taskRevision()}
                              width={windowSize().width}
                              sidebarOpen={sidebarOpen()}
                              onSidebar={registerSidebar}
                              onCenterHeader={registerCenterHeader}
                              onRightPane={registerRightPane}
                              onSidebarOpen={(open) => sidebarOverride.set(open)}
                              onSelect={(taskId) => selectedTaskId.set(taskId)}
                              onNewSession={openSessionDraft}
                              onOpenSession={openTaskSession}
                              onOpenArtifact={(id, rev) => openArtifact(workspaceId, id, rev)}
                              onOpenPullRequest={(id) => void openPullRequest(workspaceId, id)}
                            />
                          );
                        }
                        if (destination === "pull-requests") {
                          // Keep the review mounted when workspace events replace its snapshot.
                          if (!prSurface()) {
                            return (
                              <View class="flex-1 items-center justify-center p-6">
                                <Text class="text-[13px] text-[#a3a3b0]">Select a workspace to review pull requests.</Text>
                              </View>
                            );
                          }
                          return (
                            <PullRequestView
                              tab={tabs.prs}
                              onOpenTask={openTask}
                              onOpenSession={openTaskSession}
                              workspace={activeWorkspace()!}
                              instances={activeProfile()?.providerInstances ?? []}
                              target={prTarget()}
                              width={windowSize().width}
                              sidebarOpen={sidebarOpen()}
                              onSidebar={registerSidebar}
                              onCenterHeader={registerCenterHeader}
                              onRightPane={registerRightPane}
                              onSidebarOpen={(open) => sidebarOverride.set(open)}
                              onOpenWiki={openWikiEntry}
                              onOpenArtifactRevision={(id, rev) => {
                                const workspaceId = activeWorkspace()?.summary.workspaceId;
                                if (workspaceId) openArtifact(workspaceId, id, rev);
                              }}
                              onAddPullRequest={() => addPrOpen.set(true)}
                              onSelectedChange={(prId) => activePrId.set(prId)}
                              onVisibleReview={(prId, id) => { visiblePr.set(prId); reviewConversation.set(id); }}
                              unreadAttempt={unreadAttempt} onResultSeen={onResultSeen}
                              onOpenWatchRules={() => batch(() => {
                                settingsSection.set("PR Watch Rules");
                                navigate("workspace-settings");
                              })}
                            />
                          );
                        }

                        if (page() === "repositories" && artifactWorkspaceId()) {
                          if (selectedRepoId() === null) {
                            return (
                              <RepositoriesHome
                                workspace={activeWorkspace()!}
                                onSelectRepo={(repoId) => editorSession() && repoId ? void checkoutForEditor(repoId) : selectWorkspaceRepo(repoId)}
                                onManageRepos={() => {
                                  settingsSection.set("Workspace & Repos");
                                  navigate("workspace-settings");
                                }}
                              />
                            );
                          }
                          return (
                            <RepositoryView
                              workspaceId={artifactWorkspaceId()}
                              repo={selectedWorkspaceRepo()}
                              session={editorSession()}
                              onOpenThread={backToSession}
                              lockOwner={(attemptId) => {
                                const snapshot = activeSnapshot();
                                if (snapshot?.attempts.some((attempt) => attempt.attemptId === attemptId)) {
                                  return { conversationId: snapshot.summary.conversationId, title: conversationTitle(snapshot.summary) };
                                }
                                return agentActivity.agents().sessions.find((agent) =>
                                  agent.workspaceId === artifactWorkspaceId() && agent.sessionId === editorSessionId()
                                  && agent.attemptId === attemptId && agent.conversationId);
                              }}
                              actions={RepositoryHeaderTrailing}
                              onCenterHeader={registerCenterHeader}
                              onAsk={selectedWorkspaceRepo() ? askAboutFile : undefined}
                              store={editorStore}
                              onDirtyChange={(dirty, save) => { repoDirty.set(dirty); saveRepoFile = save; }}
                            />
                          );
                        }

                        if (page() === "artifacts" && artifactWorkspaceId()) {
                          return hasArtifactSelection() ? (
                            <ArtifactView
                              tab={tabs.artifact}
                              workspaceId={artifactWorkspaceId()}
                              selection={selectedArtifact}
                              metadata={selectedArtifactMetadata}
                              historyVersion={artifactVersion}
                              onCenterHeader={registerCenterHeader}
                              originControls={ArtifactOriginControls}
                              onMetadataLoaded={(metadata) => loadedArtifactMetadata.set(metadata)}
                              onAttach={attachArtifactSelection}
                              onOpenRevision={openArtifact}
                            />
                          ) : (
                            <View class="flex-1 items-center justify-center p-6">
                              <Text class="text-[13px] text-[#9696a3]">{artifactListError() ? "Could not load artifacts." : workspaceArtifacts() ? "No artifacts in this workspace" : "Loading artifacts…"}</Text>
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
                          return (
                            <SessionDiff
                              onClose={returnToSessionChat}
                              onChatStart={() => { chatStartRequest.set(activeConversationId()); returnToSessionChat(); }}
                              onEditor={() => selectTool("editor")}
                              onToggleChat={() => inspectorOverride.set(!inspectorOpen())}
                              chatOpen={inspectorOpen()}
                              onToggleSidebar={() => sidebarOverride.set(!sidebarOpen())}
                              onSearch={() => actionRegistry.run("search.code")}
                              provisional={hasBackgroundWork(sessionInspectorMainSummary()) || activeSession()!.childConversations.some(hasBackgroundWork)}
                              workspaceId={workspaceId}
                              session={activeSession()!}
                              attempts={activeSnapshot()?.attempts ?? []}
                              initialRepoId={toolInitialRepoId()}
                              initialMode={diffInitialMode()}
                              initialAttemptId={diffInitialAttemptId()}
                              refreshToken={diffRefreshToken()}
                              onReferenceInChat={(token) => {
                                const convId = activeConversationId();
                                if (convId) {
                                  drafts.update((prev) => ({ ...prev, [convId]: `${prev[convId] ?? ""}${token}` }));
                                }
                                inspectorOverride.set(true);
                              }}
                              sidebarOpen={sidebarOpen()}
                              onSidebar={registerSidebar}
                            />
                          );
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
                                <Text class="text-sm text-[#a1a1ad]">{actionError() || "Loading session…"}</Text>
                              ) : (
                                <Button
                                  accessibilityLabel="Start New Session"
                                  onPress={() => openSessionDraft()}
                                  class="h-8 flex-row items-center gap-1.5 rounded-lg bg-dev-foreground px-3.5 hover:bg-white"
                                >
                                  <Icon name="plus" size={12} color="#141419" />
                                  <Text class="text-[12px] font-semibold text-dev-on-primary">New Session</Text>
                                </Button>
                              )}
                            </View>
                          );
                        }

                        return null;
                      }}
                    </ResizablePanel>

                    <ResizablePanel
                      minSize={112}
                      visible={repoTerminalVisible()}
                      size={repoTerminalHeight() ?? defaultTerminalHeight()}
                      onResize={({ size }) => repoTerminalHeight.set(Math.round(size))}
                    >
                      <RepositoryTerminal
                        open={repoTerminalVisible() && headerDialog() !== "terminal"}
                        workspaceId={activeWorkspace()?.summary.workspaceId ?? ""}
                        repoName={selectedWorkspaceRepo()?.repoName ?? ""}
                        onClose={() => repoTerminalOpen.set(false)}
                      />
                    </ResizablePanel>
                      </ResizablePanelGroup>
                      <NavigationStatusBar
                        paneShortcuts={paneShortcuts}
                        branch={page() === "repositories" ? editorBranch() : activeSession()?.repos[0]?.branchName}
                        viewLabel={workspacePage() ? tabNames[page() as keyof typeof tabNames] : currentGlobalDestination()?.label}
                        onHelp={() => toggleHeaderDialog("keybindingsHelp")}
                        commandOpen={workspaceCommandOpen()}
                        onCommands={() => { if (!modalOpen() && !headerDialog()) workspaceCommandOpen.set(true); }}
                        onCloseCommand={() => workspaceCommandOpen.set(false)}
                        onQuit={() => {
                          if (sessionSurfaceOpen()) returnToSessionChat();
                          else if (repoTerminalVisible()) repoTerminalOpen.set(false);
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
                    size={sessionInspectorWidth.width()}
                    minSize={INSPECTOR_MIN_WIDTH}
                    maxSize={INSPECTOR_MAX_WIDTH}
                    visible={showDockedInspector()}
                    onResize={({ size }) => sessionInspectorWidth.resize(size)}
                    class="min-h-0"
                  >
                    {dockSessionInspector() && <SessionRightSidebar />}
                  </ResizablePanel>
                  <ResizablePanel
                    size={resizableRightPane()?.resizable?.size() ?? 340}
                    minSize={resizableRightPane()?.resizable?.minSize ?? 255}
                    maxSize={resizableRightPane()?.resizable?.maxSize ?? 640}
                    visible={!!resizableRightPane()}
                    class="min-h-0"
                  >
                    {() => {
                      const slot = resizableRightPane();
                      if (!slot) return null;
                      return (
                        <View accessibilityLabel={slot.label()} class={`min-h-0 flex-1 ${paneSurfaceClass}`} style={paneGlassStyle} macos={paneMacosProps}>
                          {renderRightPaneSlotContent(slot, true)}
                        </View>
                      );
                    }}
                  </ResizablePanel>
                </ResizablePanelGroup>
                {() => {
                  const slot = rightPaneSlot();
                  if (!slot || !slot.open()) return null;
                  const docked = slot.docked ? slot.docked() : true;
                  if (docked && slot.resizable) return null;
                  return (
                    <View
                      accessibilityLabel={slot.label()}
                      class={`min-h-0 max-w-full shrink-0 ${rightPaneSurfaceClass} ${docked ? "" : "absolute bottom-0 right-0 top-0 z-20 shadow-2xl"}`}
                      style={{ ...paneGlassStyle, width: slot.width?.() ?? 320 }}
                      macos={paneMacosProps}
                    >
                      {renderRightPaneSlotContent(slot, docked)}
                    </View>
                  );
                }}
                <If when={page() === "artifacts" && !!artifactWorkspaceId() && hasArtifactSelection() && artifactInspectorOpen() && showingOrigin()}><ArtifactThread /></If>
                <If when={page() === "artifacts" && !!artifactWorkspaceId() && hasArtifactSelection() && artifactInspectorOpen() && !showingOrigin()}><ArtifactWelcome /></If>
                {page() === "repositories" && repoAssistantOpen() && <RepositoryAssistant />}
                {!dockSessionInspector() && <SessionRightSidebar />}
              </View>
            </ResizablePanel>
          </ResizablePanelGroup>
          </View>
        </View>
      )}

      {settingsPage() && <SettingsDialog />}
      <ProviderLoginDialog target={providerLogin()} onClose={() => providerLogin.set(null)} />
      <WorkspaceTerminal
        selection={terminalSelection()}
        onSelect={(target) => terminalSelection.set(target)}
        repos={activeRepos()}
        open={headerDialog() === "terminal"}
        workspace={activeWorkspace()}
        onClose={() => closeHeaderDialog("terminal")}
      />

      {() => headerDialog() === "switcher" && (
        <CommandPalette
          groups={paletteGroups()}
          registry={actionRegistry}
          preset={navigationPreset()}
          workspaceId={activeWorkspace()?.summary.workspaceId}
          repoNameById={Object.fromEntries((activeWorkspace()?.repos ?? []).map((r) => [r.workspaceRepoId, r.repoName]))}
          initialQuery={paletteInitialQuery()}
          onOpenWiki={openWikiEntry}
          onOpenTask={openTask}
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
          const session = isSessionSelected() ? activeSession() : page() === "repositories" ? editorSession() : null;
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
              onOpenFile={(repoId, relPath) => {
                batch(() => {
                  if (session) {
                    openCheckout(session, repoId);
                    editorStore.openFile(
                      "session_repo",
                      ws.summary.workspaceId,
                      session.summary.sessionId,
                      repoId,
                      relPath,
                    );

                  } else {
                    selectWorkspaceRepo(repoId);
                    page.set("repositories");
                    editorStore.openFile(
                      "workspace_root",
                      ws.summary.workspaceId,
                      "",
                      repoId,
                      relPath,
                    );
                  }
                });
              }}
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
        if (!addPrOpen()) return null;
        const ws = untracked(activeWorkspace);
        if (!ws) return null;
        return (
          <AddPullRequestDialog
            workspace={ws}
            onClose={() => addPrOpen.set(false)}
            onAdded={(pr) => {
              batch(() => {
                addPrOpen.set(false);
                prTarget.set({ pullRequestId: pr.pullRequestId, nonce: ++prTargetNonce });
                page.set("pull-requests");
              });
            }}
            onConfigureRules={() => {
              batch(() => {
                addPrOpen.set(false);
                settingsSection.set("PR Watch Rules");
                navigate("workspace-settings");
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
          const session = activeSession();
          if (!ws || !session) return null;
          const profile = activeProfile();
          const main = activeSnapshot();
          const initialSelection = main?.summary.conversationId === session.mainConversationId
            ? currentSelectionForConversation(main)
            : modelSelections()[session.mainConversationId] ?? defaultSessionSelection(ws);
          return (
            <CreateChildThreadDialog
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
        const target = renameDialog();
        if (!target || target.inline) return null;
        return (
          <Dialog
            accessibilityLabel={"Rename Session"}
            animation="fade"
            backdropClass="bg-[#000000a6]"
            closeOnBackdropPress={!renameBusy()}
            class="absolute inset-0 items-center justify-center"
            onOpenChange={({ open }) => { if (!open && !renameBusy()) renameDialog.set(null); }}
          >
            <View
              class="overflow-hidden rounded-2xl border border-[#2f2f38] bg-dev-panel shadow-2xl"
              style={{ width: Math.min(440, windowSize().width - 24) }}
            >
              <View class="h-[48px] flex-row items-center justify-between border-b border-[#26262e] px-4">
                <View class="flex-row items-center gap-2">
                  <Icon name="edit" size={13} color={"#7ea9f4"} />
                  <Text class="text-[13.5px] font-semibold text-[#f1f1f5]">
                    {"Rename Session"}
                  </Text>
                </View>
                <IconButton
                  label="Close rename dialog"
                  icon="close"
                  size={12}
                  disabled={renameBusy()}
                  onPress={() => renameDialog.set(null)}
                />
              </View>
              <View class="gap-3 p-4">
                <View class="gap-1.5">
                  <Text class="text-[11.5px] font-medium text-[#b5b5c2]">
                    {"Session Title"}
                  </Text>
                  <Input
                    accessibilityLabel={"Session Title"}
                    autoFocus
                    readonly={renameBusy()}
                    value={renameValue()}
                    onChange={({ value }) => renameValue.set(value)}
                    placeholder={"Enter a session title…"}
                    submitBehavior="submit"
                    onSubmit={() => void submitRename()}
                    class="h-9 rounded-lg border border-dev-field-outline bg-dev-field px-3 text-[12.5px] text-dev-foreground placeholder:text-dev-placeholder focus:border-dev-focus"
                  />
                </View>
                {renameError() ? (
                  <Text role="alert" class="text-[11.5px] text-dev-error">{renameError()}</Text>
                ) : null}
                <View class="flex-row items-center justify-end gap-2 pt-1">
                  <Button
                    accessibilityLabel="Cancel rename"
                    disabled={renameBusy()}
                    onPress={() => renameDialog.set(null)}
                    class="h-8 items-center justify-center rounded-lg px-3 hover:bg-dev-hover disabled:opacity-45"
                  >
                    <Text class="text-[12px] font-medium text-[#a3a3b0]">Cancel</Text>
                  </Button>
                  <Button
                    accessibilityLabel={"Save session title"}
                    disabled={renameBusy() || !renameValue().trim()}
                    onPress={() => void submitRename()}
                    class="h-8 items-center justify-center rounded-lg bg-dev-foreground px-3.5 hover:bg-white disabled:opacity-45"
                  >
                    <Text class="text-[12px] font-semibold text-dev-on-primary">
                      {renameBusy() ? "Saving…" : "Save"}
                    </Text>
                  </Button>
                </View>
              </View>
            </View>
          </Dialog>
        );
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
