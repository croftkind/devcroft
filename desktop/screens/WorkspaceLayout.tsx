import { Scroll, Storage, View, batch, cleanup, computed, effect, host, keymap, signal, untracked, windowSize, type InputRef, type ViewRef } from "nsh";
import { Text, Input, resetAppFontScale, stepAppFontScale } from "./fontScale";
import { applyContextUpdate } from "./providerUsage";
import { Button, Dialog, Menu, MenuButton, MenuItem, ResizablePanel, ResizablePanelGroup } from "nsh/base";
import { titleBar } from "nsh/desktop";
import {
  ContentHost,
  HostBridge,
  InboxHost,
  ThreadHost,
  WorkspaceHost,
  type AgentSessionDto,
  type ArtifactSummaryDto,
  type ConnectionDto,
  type ConversationSnapshotDto,
  type ConversationSummaryDto,
  type DataDirectoryInfoDto,
  type EventEnvelopeDto,
  type EventSubscription,
  type InboxItemDto,
  type ProfileDto,
  type RepoDriftDisclosureDto,
  type TaskDto,
  type TaskSummaryDto,
  type WorkspaceChatDriftResultDto,
  type WorkspaceDto,
  type WorkspaceRepoDto,
  type WorkspaceSummaryDto,
} from "devcroft-next/native";
import { AddPullRequestDialog } from "./AddPullRequestDialog";
import { ArtifactView, artifactFormat, type ArtifactLocation } from "./ArtifactView";
import { ArtifactChatDialog } from "./ArtifactChatDialog";
import { maxArtifactAnchors, type ArtifactAnchor, type MessageAnchor } from "./artifactAnchors";
import { CreateChatDialog } from "./CreateChatDialog";
import { CreateChildThreadDialog } from "./CreateChildThreadDialog";
import { CreateTaskDialog } from "./CreateTaskDialog";
import { CreateWorkspaceDialog } from "./CreateWorkspaceDialog";
import { GeneralChatsView, type GeneralChatTarget } from "./GeneralChatsView";
import { OnboardingView } from "./OnboardingView";
import { createEditorStore, bufferKeyFor, repoKeyFor, scopeIdFor } from "./editorStore";
import { EditorFileList } from "./EditorFileList";
import { createFolderExpansion } from "./FileTree";
import { createInboxStore, type InboxStore } from "./inboxStore";
import type { NotificationCenter } from "./notificationCenter";
import {
  formatRelativeTime,
  labelToTaskState,
  nextCommandId,
  parseRoutingRules,
  shortSha,
  taskStateToLabel,
  taskStatusColors,
  workspaceAccentColor,
  workspaceInitials,
  type TaskStatusLabel,
} from "./hostUtils";
import { RepositoriesHome, RepositoryView } from "./RepositoryView";
import {
  SettingsView,
  globalSettingsSectionMeta,
  workspaceSettingsSectionMeta,
  type SettingsSectionId,
} from "./SettingsView";
import { StartReviewDialog } from "./StartReviewDialog";
import { PullRequestView, type PullRequestTarget } from "./PullRequestView";
import { ConversationCleanupDialog, type CleanupTarget } from "./ConversationCleanupDialog";
import { TaskDiff, type DiffModeOption } from "./TaskDiff";
import { TaskEditor } from "./TaskEditor";
import { ToolsView } from "./ToolsView";
import {
  buildAddressReviewPrompt,
  extractFullReviewFindings,
  primaryReviewShortSha,
} from "./threadUiHelpers";
import { WorkspaceConversation, type AddressReviewRequest, type TaskDraft } from "./WorkspaceConversation";
import { WorkspaceChatStatusBar } from "./WorkspaceChatStatusBar";
import { WorkspaceInbox } from "./WorkspaceInbox";
import { WorkspaceChatInspector, WorkspaceInspector, type TaskInspectorSection, type TaskTool } from "./WorkspaceInspector";
import {
  defaultSelectionForInstances,
  effortToWire,
  prefetchModelsForProfiles,
  reconcileSelectionForInstances,
  defaultExecutionOptionsForInstance,
  serializeTurnExecutionOptions,
  type ThreadModelSelection,
  type TurnExecutionOptions,
} from "./workspaceModels";
import { WikiView, type WikiPageDraft, type WikiTarget } from "./WikiView";
import { CommandPalette, commandPaletteShortcut, type PaletteGroup } from "./navigation/CommandPalette";
import { HintOverlay } from "./navigation/HintOverlay";
import { KeybindingsHelpModal } from "./navigation/KeybindingsHelpModal";
import { cancelHintSession, hintRef, invalidateHintsOnScroll, startHintSession } from "./navigation/hintRegistry";
import { ModeStatusPill } from "./navigation/ModeStatusPill";
import { WhichKeyHud } from "./navigation/WhichKeyHud";
import { createActionRegistry } from "./navigation/actionRegistry";
import { mountKeymapEngine } from "./navigation/keymapEngine";
import {
  beginJumpRestore,
  clearActiveDiffVisual,
  jumpAlternate,
  jumpBack,
  jumpForward,
  navigationMode,
  navigationPreset,
  pushJumpLocation,
  registerNormalFocusSink,
  setActivePane,
  type JumplistLocation,
} from "./navigation/navigationStore";
import {
  focusPane,
  getActivePaneController,
  getPaneController,
  getPaneCursor,
  isPaneFocused,
  paneBorderStyle,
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
import { ProviderLoginDialog, type ProviderLoginTarget } from "./ProviderLoginDialog";
import { RepositoryTerminal, TaskTerminal, terminalShortcut, WorkspaceTerminal } from "./WorkspaceTerminal";
import {
  Icon,
  IconButton,
  SIDEBAR_MAX_WIDTH,
  SIDEBAR_MIN_WIDTH,
  Spinner,
  StatusDot,
  WorkspaceMark,
  appSidebarWidth,
  setAppSidebarWidth,
  sidebarResizeHandleClass,
  toolbarButtonClass,
  workspaceSurfaceClass,
} from "./workspaceUI";

const globalDestinations = [
  { id: "threads", label: "Workspaces", icon: "grid" },
  { id: "general-chats", label: "General Chats", icon: "chat" },
  { id: "wiki", label: "Wiki", icon: "book" },
  { id: "tools", label: "Tools", icon: "tool" },
  { id: "settings", label: "Settings", icon: "settings" },
] as const;

type Page = (typeof globalDestinations)[number]["id"] | "repositories" | "artifacts" | "pull-requests" | "workspace-settings";

type HeaderDialog = "terminal" | "switcher" | "inbox" | "keybindingsHelp";
const timelinePageSize = 100;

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
  createStarted: boolean;
};

type SidebarEntry =
  | { kind: "task"; id: string; title: string; updatedAtMs: number; task: TaskSummaryDto }
  | { kind: "chat"; id: string; title: string; updatedAtMs: number; chat: ConversationSummaryDto };

const shortcutClass = "rounded border border-[#2a2a32] bg-[#1a1a20] px-1 py-0.5 font-mono text-[10px] text-[#7c7c8a]";
const sidebarRowBase = "min-w-0 gap-1 rounded-[10px] border px-2.5 py-2 focus-visible:border-[#729ce3]";
const sidebarRowTone = (selected: boolean, cursor: boolean) =>
  cursor
    ? "border-[#4f7ce0] bg-[#162034]"
    : selected
      ? "border-[#2c2c35] bg-[#17171d]"
      : "border-transparent hover:bg-[#141419]";
const actionMenuClass = `${workspaceSurfaceClass} w-[166px] gap-0.5 rounded-xl p-1 shadow-2xl`;
const actionMenuItemClass = "h-7 flex-row items-center gap-2 rounded-md px-2 focus:bg-[#26262d] hover:bg-[#26262d]";

const taskTools = [
  { id: "diff", title: "Diff", icon: "code" },
  { id: "editor", title: "Editor", icon: "file" },
  { id: "terminal", title: "Terminal", icon: "terminal" },
] as const;

function conversationTitle(conversation: ConversationSummaryDto) {
  switch (conversation.kind) {
    case "task_main": return "Main";
    case "task_child": return conversation.title || "Child thread";
    case "task_review": return conversation.title || "Review";
    default: return conversation.title || "Workspace Chat";
  }
}

function SidebarConversationRow(props: {
  entry: SidebarEntry;
  selected: boolean;
  cursor?: boolean;
  ready?: boolean;
  rowRef?: (node: ViewRef | undefined) => void;
  clipRef?: () => ViewRef | undefined;
  onPress: () => void;
  onSecondary?: () => void;
  onRename?: () => void;
  onArchive?: () => void;
  onDelete?: () => void;
}) {
  const isTask = props.entry.kind === "task";
  const isRunning = props.entry.kind === "chat"
    ? props.entry.chat.activeAttemptStatus === "running" || props.entry.chat.activeAttemptStatus === "dispatching"
    : props.entry.task.runningThreadCount > 0;
  const hasApproval = props.entry.kind === "chat"
    ? props.entry.chat.pendingRequestCount > 0
    : props.entry.task.pendingApprovalCount > 0;
  const taskState = props.entry.kind === "task" ? taskStateToLabel(props.entry.task.userState) : undefined;
  const isDone = taskState === "Done";
  const hasWarning = props.entry.kind === "task" && (props.entry.task.uncertainCount > 0 || props.entry.task.checkoutFailedCount > 0);
  const isReady = !!props.ready && !isRunning && !isDone;
  const hasHoverActions = !!(props.onRename || props.onArchive || props.onDelete);

  let primaryButtonRef: ViewRef | undefined;
  const bindHintRowRef = () => hintRef(
    {
      id: `sidebar:${props.entry.id}`,
      label: props.entry.title,
      paneId: "sidebar",
      priority: 10,
      clipRef: props.clipRef,
      getFocusRef: () => primaryButtonRef,
      onActivate: props.onPress,
      onSecondary: props.onSecondary,
      getYankText: () => props.entry.title,
    },
    props.rowRef,
  );

  // Compact single-line row for Workspace Chats (fixed height so hover never shifts layout)
  if (props.entry.kind === "chat") {
    const chat = props.entry.chat;
    const emphasized = isRunning || isReady || props.selected;
    return (
      <View
        ref={bindHintRowRef()}
        class={`group relative h-[30px] min-w-0 flex-row items-center gap-1.5 rounded-[9px] border px-2 ${
          props.cursor
            ? "border-[#4f7ce0] bg-[#162034]"
            : props.selected
              ? "border-[#2c2c35] bg-[#17171d]"
              : "border-transparent hover:bg-[#141419]"
        }`}
      >
        <Button
          ref={(node) => { primaryButtonRef = node; }}
          accessibilityLabel={props.entry.title}
          selected={props.selected}
          onPress={props.onPress}
          class="h-full min-w-0 flex-1 flex-row items-center gap-2"
        >
          {isRunning ? (
            <Spinner size={12} color={hasApproval ? "#eab854" : "#7eaaf7"} label="Agent running" />
          ) : isReady ? (
            <Icon name="mail" size={12} color="#5cc494" />
          ) : (
            <Icon name="bubble" size={12} color="#6f96dc" />
          )}
          <Text
            class={`min-w-0 flex-1 line-clamp-1 text-[12.5px] ${
              emphasized ? "font-medium text-[#f2f2f7]" : "text-[#c8c8d4]"
            }`}
          >
            {props.entry.title}
          </Text>
        </Button>

        {chat.pendingRequestCount > 0 && (
          <Text class="shrink-0 rounded-md border border-[#5e4419] bg-[#261d0e] px-1.5 py-0.5 text-[10px] font-medium text-[#eab854]">
            {chat.pendingRequestCount} approval
          </Text>
        )}

        <Text class={`shrink-0 font-mono text-[10.5px] text-[#666674] ${hasHoverActions ? "group-hover:opacity-0" : ""}`}>
          {formatRelativeTime(props.entry.updatedAtMs)}
        </Text>

        {hasHoverActions && (
          <View class="pointer-events-none absolute right-1.5 top-1/2 -translate-y-1/2 flex-row items-center gap-0.5 rounded-md bg-[#141419] pl-1 opacity-0 group-hover:pointer-events-auto group-hover:opacity-100">
            {props.onRename && (
              <Button
                accessibilityLabel={`Rename ${props.entry.title}`}
                onPress={props.onRename}
                class="h-5 w-5 items-center justify-center rounded hover:bg-[#24242e]"
              >
                <Icon name="edit" size={11} color="#8e8e9c" />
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
    );
  }

  // Compact card for Tasks (fixed-height top row so hover never shifts layout)
  const t = props.entry.task;
  const attentionBadge = (): string | null => {
    if (t.uncertainCount > 0) return "uncertain";
    if (t.blockerCount > 0) return `${t.blockerCount} blocker`;
    if (t.pendingApprovalCount > 0) return `${t.pendingApprovalCount} approval`;
    if (t.checkoutFailedCount > 0) return "checkout failed";
    return null;
  };

  const state = taskStateToLabel(t.userState);
  const archived = t.cleanupPhase === "archived" ? " · archived" : "";
  const repoCount = `${t.checkoutTotalCount} ${t.checkoutTotalCount === 1 ? "repo" : "repos"}`;
  const subtitle = `${repoCount} · ${state}${archived}`;
  const attention = attentionBadge();

  return (
    <View
      ref={bindHintRowRef()}
      class={`group min-w-0 gap-1 rounded-[10px] border px-2.5 py-2 ${
        props.cursor
          ? "border-[#4f7ce0] bg-[#162034]"
          : props.selected
            ? "border-[#2c2c35] bg-[#17171d]"
            : "border-transparent hover:bg-[#141419]"
      } ${isDone && !props.selected ? "opacity-65" : ""}`}
    >
      <View class="relative h-5 flex-row items-center gap-1.5">
        <Button
          ref={(node) => { primaryButtonRef = node; }}
          accessibilityLabel={props.entry.title}
          selected={props.selected}
          onPress={props.onPress}
          class="h-full min-w-0 flex-1 flex-row items-center gap-1.5"
        >
          {isRunning ? (
            <Spinner size={12} color={hasApproval ? "#eab854" : "#7eaaf7"} label="Agent running" />
          ) : isReady ? (
            <Icon name="mail" size={12} color="#5cc494" />
          ) : hasWarning ? (
            <Icon name="alert" size={12} color="#d9a441" />
          ) : isDone ? (
            <Icon name="checkCircle" size={12} color="#5cc494" />
          ) : (
            <Icon name="circle" size={11} color="#6f707d" />
          )}
          <Text
            class={`text-[11px] font-medium ${
              hasWarning
                ? "text-[#d9a441]"
                : isDone
                  ? "text-[#636370]"
                  : "text-[#7d7d8c]"
            }`}
          >
            Task
          </Text>
        </Button>

        <Text class={`shrink-0 font-mono text-[10.5px] text-[#666674] ${hasHoverActions ? "group-hover:opacity-0" : ""}`}>
          {formatRelativeTime(props.entry.updatedAtMs)}
        </Text>

        {hasHoverActions && (
          <View class="pointer-events-none absolute right-0 top-0 flex-row items-center gap-0.5 rounded-md bg-[#141419] pl-1 opacity-0 group-hover:pointer-events-auto group-hover:opacity-100">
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

      <Button
        accessibilityLabel={`Open ${props.entry.title}`}
        selected={props.selected}
        onPress={props.onPress}
        class="min-w-0 gap-1"
      >
        <Text
          class={`line-clamp-1 text-[12.5px] font-medium ${
            isDone
              ? "text-[#8a8a96]"
              : props.selected || isRunning || isReady
                ? "text-[#f2f2f7]"
                : "text-[#d4d4de]"
          }`}
        >
          {props.entry.title}
        </Text>
        <View class="flex-row items-center gap-1.5">
          <Text class={`min-w-0 flex-1 line-clamp-1 font-mono text-[10.5px] ${isDone ? "text-[#5a5a66]" : "text-[#6e6e7c]"}`}>
            {subtitle}
          </Text>
          {attention && (
            <Text class="shrink-0 rounded-md border border-[#5e4419] bg-[#261d0e] px-1.5 py-0.5 text-[10px] font-medium text-[#eab854]">
              {attention}
            </Text>
          )}
        </View>
      </Button>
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
  const page = signal<Page>("threads");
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
  const settingsSection = signal<SettingsSectionId>("Data Directory");
  const selectedEntryId = signal<string>("");
  const lastWorkspaceStorageKey = "devcroft.ui.lastWorkspaceId";
  const lastRepoStorageKey = "devcroft.ui.lastRepoByWorkspace";
  const lastRepoByWorkspace = signal<Record<string, string>>({});
  const lastRepoLoaded = signal(false);
  let repoRestoredForWs = "";
  const selectedRepoId = signal<string | null>(null);
  const repoPickerOpen = signal(false);
  const refreshingRepos = signal(false);
  const repoExplorerKey = computed(() =>
    repoKeyFor("workspace_root", activeWorkspace()?.summary.workspaceId ?? "", "", selectedRepoId() ?? ""),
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

  const selectWorkspaceRepo = (repoId: string | null) => {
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
  const artifactChatOpen = computed(() => artifactChatDraft() !== null);
  const hasArtifactSelection = computed(() => selectedArtifact() !== null);
  const artifactList = signal<{ workspaceId: string; entries: ArtifactSummaryDto[] } | null>(null);
  const artifactListError = signal("");
  const artifactVersion = signal(0);
  const activeTask = signal<TaskDto | null>(null);
  const activeTaskThreadId = signal<string>("");
  const taskMainSummary = signal<ConversationSummaryDto | null>(null);
  const activeSnapshot = signal<ConversationSnapshotDto | null>(null);
  const conversationLoaded = computed(() => activeSnapshot() !== null);
  const chatDrift = signal<WorkspaceChatDriftResultDto | null>(null);
  const taskDriftById = signal<Record<string, RepoDriftDisclosureDto[]>>({});
  const tool = signal<Exclude<TaskTool, "terminal"> | undefined>();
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
  const streamingByConv = signal<Record<string, string>>({});
  const pendingText = new Map<string, string>();
  let textFrame: number | undefined;
  const toolActivityByConv = signal<Record<string, string>>({});
  const actionBusy = signal(false);
  const actionError = signal("");
  const compact = signal(false);

  const resetStreaming = () => {
    cancelAnimationFrame(textFrame);
    textFrame = undefined;
    pendingText.clear();
    streamingByConv.set({});
    toolActivityByConv.set({});
  };

  // --- Shell layout state ---
  const query = signal("");
  const sidebarTab = signal<"all" | "tasks" | "chats">("all");
  const headerDialog = signal<HeaderDialog | undefined>();
  const paletteInitialQuery = signal("");
  const codeSearchMode = signal<CodeSearchMode | null>(null);
  const artifactWorkspaceId = computed(() => activeWorkspace()?.summary.workspaceId ?? "");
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
  const createTaskOpen = signal(false);
  const createChatOpen = signal(false);
  const addPrOpen = signal(false);
  const createChildDialog = signal<{ preferAlternateProviderId?: string } | null>(null);
  const startReviewDialog = signal<{ targetRepos?: string[] } | null>(null);
  const cleanupDialog = signal<(CleanupTarget & { workspaceId: string }) | null>(null);
  const renameDialog = signal<
    | { kind: "chat"; workspaceId: string; profileId: string; conversationId: string; currentTitle: string }
    | { kind: "task"; workspaceId: string; taskId: string; currentTitle: string }
    | null
  >(null);
  const renameValue = signal("");
  const renameBusy = signal(false);
  const renameError = signal("");
  const openRenameChat = (chat: ConversationSummaryDto) => {
    const ws = activeWorkspace();
    if (!ws) return;
    renameError.set("");
    renameValue.set(conversationTitle(chat));
    renameDialog.set({
      kind: "chat",
      workspaceId: ws.summary.workspaceId,
      profileId: ws.summary.profileId,
      conversationId: chat.conversationId,
      currentTitle: conversationTitle(chat),
    });
  };
  const openRenameTask = (task: TaskSummaryDto) => {
    const ws = activeWorkspace();
    if (!ws || task.cleanupPhase !== "active") return;
    renameError.set("");
    renameValue.set(task.title);
    renameDialog.set({
      kind: "task",
      workspaceId: ws.summary.workspaceId,
      taskId: task.taskId,
      currentTitle: task.title,
    });
  };
  const submitRename = async () => {
    const target = renameDialog();
    const nextTitle = renameValue().trim();
    if (!target || !nextTitle || renameBusy()) return;
    renameBusy.set(true);
    renameError.set("");
    try {
      if (target.kind === "chat") {
        const updated = await ThreadHost.renameConversation(
          nextCommandId("rename-chat"),
          target.workspaceId,
          target.profileId,
          target.conversationId,
          nextTitle,
        );
        if (disposed) return;
        renameDialog.set(null);
        if (activeSnapshot()?.summary.conversationId === updated.conversationId) {
          activeSnapshot.update((snap) => (snap ? { ...snap, summary: updated } : snap));
        }
      } else {
        const updated = await WorkspaceHost.updateTaskTitle(
          nextCommandId("rename-task"),
          target.workspaceId,
          target.taskId,
          nextTitle,
        );
        if (disposed) return;
        renameDialog.set(null);
        if (activeTask()?.summary.taskId === updated.summary.taskId) {
          activeTask.set(updated);
        }
      }
      void refreshWorkspace(target.workspaceId);
    } catch (err) {
      if (!disposed) renameError.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (!disposed) renameBusy.set(false);
    }
  };
  const openTaskCleanup = (task: TaskSummaryDto, mode: "archive" | "delete") => {
    const workspaceId = activeWorkspace()?.summary.workspaceId;
    if (workspaceId) cleanupDialog.set({ kind: "task", workspaceId, id: task.taskId, title: task.title, mode });
  };
  const newMenuOpen = signal(false);
  const taskTerminalOpen = signal(false);
  const taskTerminalHeight = signal<number | undefined>();
  const repoTerminalOpen = signal(false);
  const repoTerminalHeight = signal<number | undefined>();
  const defaultTerminalHeight = computed(() => Math.min(460, Math.round(windowSize().height * 0.38)));
  const sidebarDocked = computed(() => windowSize().width >= 800);
  const inspectorDocked = computed(() => windowSize().width >= 1140);
  const sidebarOverride = signal<boolean | undefined>();
  const inspectorOverride = signal<boolean | undefined>();
  const chatInspectorOverride = signal<boolean | undefined>();
  const collapsedInspectorSections = signal(new Set<TaskInspectorSection>());
  const repoDirty = signal(false);
  let saveRepoFile: (() => void) | undefined;
  let searchInput: InputRef | undefined;
  let focusSearchOnMount = false;
  let workspaceSub: EventSubscription | null = null;
  let reconnectTimer: ReturnType<typeof setTimeout> | undefined;
  let reconnectAttempt = 0;
  let lastEventSeq = 0;
  let activeWorkspaceIdRef = "";
  let workspaceGen = 0;
  let workspaceRefreshGen = 0;
  let taskGen = 0;
  let convGen = 0;
  let driftGen = 0;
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

  const editorStore = createEditorStore();
  const inbox = props.inbox ?? createInboxStore(true);
  const agentActivity = props.agentActivity ?? createInboxStore(false);
  const readyEntryIds = signal<ReadonlySet<string>>(new Set());
  const workspaceName = (id: string) => workspaces().find((workspace) => workspace.workspaceId === id)?.name ?? "Unavailable workspace";
  const workspaceProfileName = (id: string) => {
    const profileId = workspaces().find((workspace) => workspace.workspaceId === id)?.profileId;
    return profileId ? profiles().find((p) => p.profileId === profileId)?.name ?? "" : "";
  };
  const inboxFocus = signal<{ item: InboxItemDto } | undefined>(undefined);

  const terminalHeightKey = "workspace.taskTerminalHeight";
  void Storage.getItem(terminalHeightKey)
    .then((value) => {
      const height = Number(value);
      if (Number.isFinite(height) && height > 0 && taskTerminalHeight() === undefined) {
        taskTerminalHeight.set(height);
      }
    })
    .catch(() => {});

  const saveTaskTerminalHeight = ({ size }: { size: number }) => {
    const height = Math.round(size);
    taskTerminalHeight.set(height);
    void Storage.setItem(terminalHeightKey, String(height)).catch(() => {});
  };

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
    const items: SidebarEntry[] = [
      ...ws.tasks.map((task): SidebarEntry => ({
        kind: "task",
        id: `task:${task.taskId}`,
        title: task.title,
        updatedAtMs: task.updatedAtMs || task.createdAtMs,
        task,
      })),
      ...ws.workspaceChats.map((chat): SidebarEntry => ({
        kind: "chat",
        id: `chat:${chat.conversationId}`,
        title: chat.title || "Workspace Chat",
        updatedAtMs: chat.updatedAtMs || chat.createdAtMs,
        chat,
      })),
    ];
    items.sort((a, b) => b.updatedAtMs - a.updatedAtMs);
    return items;
  });

  const selectedEntry = computed(() => {
    const list = sidebarEntries();
    return list.find((e) => e.id === selectedEntryId()) ?? list[0];
  });

  const unreadReadyEntryIds = computed(() => {
    const wsId = activeWorkspace()?.summary.workspaceId;
    const focused = page() === "threads" ? selectedEntry()?.id : undefined;
    const ready = new Set<string>(readyEntryIds());
    if (wsId) {
      for (const item of agentActivity.items()) {
        if (item.workspaceId !== wsId || item.readAtMs || item.sourceKind !== "attempt_completion") continue;
        const entryId = item.taskId ? `task:${item.taskId}` : item.conversationId ? `chat:${item.conversationId}` : "";
        if (entryId) ready.add(entryId);
      }
    }
    if (focused) ready.delete(focused);
    return ready;
  });

  effect(() => {
    const focused = page() === "threads" ? selectedEntry()?.id : undefined;
    const wsId = activeWorkspace()?.summary.workspaceId;
    if (!focused) return;
    untracked(() => {
      if (readyEntryIds().has(focused)) {
        readyEntryIds.update((prev) => {
          const next = new Set(prev);
          next.delete(focused);
          return next;
        });
      }
      if (!wsId) return;
      for (const item of agentActivity.items()) {
        if (item.workspaceId !== wsId || item.readAtMs || item.sourceKind !== "attempt_completion") continue;
        const entryId = item.taskId ? `task:${item.taskId}` : item.conversationId ? `chat:${item.conversationId}` : "";
        if (entryId === focused) void agentActivity.markRead(item, true).catch(() => {});
      }
    });
  });

  const isTaskSelected = computed(() => page() === "threads" && selectedEntry()?.kind === "task" && !!activeTask());
  const artifactTask = computed(() => {
    const task = activeTask();
    return task && task.summary.taskId === artifactOrigin()?.taskId ? task : null;
  });
  const artifactTaskTitle = computed(() => {
    const taskId = artifactOrigin()?.taskId;
    return artifactTask()?.summary.title ?? activeWorkspace()?.tasks.find((task) => task.taskId === taskId)?.title;
  });
  const taskEditorOpen = computed(() => isTaskSelected() && tool() === "editor");
  const taskDiffOpen = computed(() => isTaskSelected() && tool() === "diff");
  const taskSurfaceOpen = computed(() => taskEditorOpen() || taskDiffOpen());
  const onboardingActive = computed(() => !connecting() && !connectionError() && !activeWorkspace() && page() === "threads");
  const currentGlobalDestination = computed(() => globalDestinations.find(({ id }) => id === page()));
  const workspacePage = computed(() => !currentGlobalDestination() || page() === "threads");
  const usesSidebar = computed(() => workspacePage() || page() === "settings");
  const prSurface = computed(() => page() === "pull-requests" && !!activeWorkspace());
  const sidebarOpen = computed(() => usesSidebar()
    && (sidebarOverride() ?? (sidebarDocked() && !taskSurfaceOpen() && !onboardingActive())));
  const inspectorOpen = computed(() => inspectorOverride() ?? inspectorDocked());
  const chatInspectorOpen = computed(() => chatInspectorOverride() ?? inspectorDocked());
  const selectedChatId = computed(() => {
    const entry = selectedEntry();
    return page() === "threads" && entry?.kind === "chat" ? entry.chat.conversationId : "";
  });
  const chatArtifacts = computed(() => activeArtifacts().filter((artifact) => artifact.createdByConversationId === selectedChatId()));
  const chatTasks = computed(() => {
    const chatId = selectedChatId();
    return chatId ? (activeWorkspace()?.tasks ?? []).filter((task) => task.sourceChatId === chatId) : [];
  });
  const artifactIndexVisible = computed(() =>
    page() === "artifacts" || headerDialog() === "switcher" || (!!selectedChatId() && chatInspectorOpen()),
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
  const taskTerminalVisible = computed(() => isTaskSelected() && taskTerminalOpen());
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

  const currentSelectionForConversation = (snap: ConversationSnapshotDto): ThreadModelSelection => {
    const convId = snap.summary.conversationId;
    const profileInstances = activeProfile()?.providerInstances ?? [];
    const saved = modelSelections()[convId];
    if (saved) {
      return reconcileSelectionForInstances(profileInstances, saved);
    }
    const wsRules = parseRoutingRules(activeWorkspace()?.routingRulesJson ?? "");
    const lastReq = snap.workRequests[snap.workRequests.length - 1];
    return defaultSelectionForInstances(profileInstances, {
      providerInstanceId: snap.summary.providerInstanceId || lastReq?.providerInstanceId || wsRules.defaultProviderInstanceId,
      model: lastReq?.model || wsRules.defaultModel,
      effort: (lastReq?.effort || wsRules.defaultEffort) as ThreadModelSelection["effort"] | undefined,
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
      if (snap.summary.kind === "task_main") {
        taskMainSummary.set(snap.summary);
      }
      if (snap.summary.kind === "workspace_chat") {
        const myDriftGen = ++driftGen;
        void WorkspaceHost.getWorkspaceChatDrift(wsId, conversationId, "")
          .then((drift) => {
            if (
              disposed
              || myWsGen !== workspaceGen
              || activeWorkspaceIdRef !== wsId
              || myConvGen !== convGen
              || myDriftGen !== driftGen
            ) {
              return;
            }
            chatDrift.set(drift);
          })
          .catch(() => {});
      } else {
        driftGen += 1;
        chatDrift.set(null);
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

  const taskContainsConversation = (t: TaskDto, convId: string): boolean => {
    if (!convId) return false;
    return (
      t.mainConversationId === convId
      || t.childConversations.some((c) => c.conversationId === convId)
      || t.reviewConversations.some((r) => r.conversationId === convId)
    );
  };

  const loadTask = async (wsId: string, taskId: string, preferredThreadId?: string) => {
    if (!wsId || !taskId) return;
    const isSelectedTask = () => {
      const entry = selectedEntry();
      return !entry || entry.id === `task:${taskId}`
        || (page() === "artifacts" && artifactOrigin()?.taskId === taskId);
    };
    if (!isSelectedTask()) return;
    const myWsGen = workspaceGen;
    const myTaskGen = ++taskGen;
    try {
      const [t, mainList] = await Promise.all([
        WorkspaceHost.getTask(wsId, taskId),
        ThreadHost.listConversations(wsId, "", taskId, "task_main").catch(() => [] as ConversationSummaryDto[]),
      ]);
      if (disposed || myWsGen !== workspaceGen || activeWorkspaceIdRef !== wsId || myTaskGen !== taskGen) {
        return;
      }
      if (!isSelectedTask()) return;
      const mainFromList = mainList.find((c) => c.conversationId === t.mainConversationId) ?? mainList[0] ?? null;
      const desiredConvId =
        (preferredThreadId && taskContainsConversation(t, preferredThreadId) && preferredThreadId)
        || (taskContainsConversation(t, activeTaskThreadId()) && activeTaskThreadId())
        || t.mainConversationId;
      batch(() => {
        activeTask.set(t);
        if (mainFromList) {
          taskMainSummary.set(mainFromList);
        } else if (taskMainSummary()?.taskId !== t.summary.taskId) {
          taskMainSummary.set(null);
        }
        activeTaskThreadId.set(desiredConvId);
      });
      if (desiredConvId) {
        await loadConversationSnapshot(wsId, desiredConvId);
      }
    } catch (err) {
      if (!disposed && myWsGen === workspaceGen && activeWorkspaceIdRef === wsId && myTaskGen === taskGen) {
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

  const removeDeletedEntry = (workspaceId: string, kind: "task" | "chat", id: string) => {
    const ws = activeWorkspace();
    if (!ws || ws.summary.workspaceId !== workspaceId) return;
    const removedSelection = selectedEntry()?.id === `${kind}:${id}`;
    batch(() => {
      if (removedSelection) {
        taskGen += 1;
        convGen += 1;
        driftGen += 1;
        selectedEntryId.set("");
        activeTask.set(null);
        activeTaskThreadId.set("");
        taskMainSummary.set(null);
        activeSnapshot.set(null);
        chatDrift.set(null);
        tool.set(undefined);
        toolInitialRepoId.set(undefined);
        diffInitialMode.set(undefined);
        diffInitialAttemptId.set(undefined);
        actionError.set("");
      }
      activeWorkspace.set(kind === "task"
        ? { ...ws, tasks: ws.tasks.filter((task) => task.taskId !== id) }
        : { ...ws, workspaceChats: ws.workspaceChats.filter((chat) => chat.conversationId !== id) });
      artifactVersion.update((n) => n + 1);
    });
    void refreshWorkspace(workspaceId);
  };

  const resnapshotWorkspace = (wsId: string) => {
    void refreshWorkspace(wsId);
    artifactVersion.update((n) => n + 1);
    const t = activeTask();
    if (t) {
      void loadTask(wsId, t.summary.taskId);
      void editorStore.refreshOpenBuffersForTask(wsId, t.summary.taskId);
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

  const handleWorkspaceEvent = (wsId: string, env: EventEnvelopeDto) => {
    if (disposed || activeWorkspaceIdRef !== wsId) return;
    if (env.seq > lastEventSeq) {
      lastEventSeq = env.seq;
    }
    if (env.resnapshotRequired) {
      lastEventSeq = 0;
      reconnectAttempt = 0;
      resetStreaming();
      resnapshotWorkspace(wsId);
      void subscribeWorkspaceEvents(wsId, 0);
      return;
    }

    if (env.kind === "task_deleted" || env.kind === "workspace_chat_deleted") {
      try {
        const kind = env.kind === "task_deleted" ? "task" : "chat";
        const payload = JSON.parse(env.payloadJson) as { task_id?: string; conversation_id?: string };
        const id = kind === "task" ? payload.task_id : payload.conversation_id;
        if (id) {
          removeDeletedEntry(wsId, kind, id);
          return;
        }
      } catch {
        // Fall through to refreshing the workspace when the event has no usable ID.
      }
    }

    if (env.kind === "attempt_context_updated") {
      activeSnapshot.update((snapshot) => applyContextUpdate(snapshot, env.payloadJson));
      return;
    }

    if (env.kind === "text_delta") {
      try {
        const { conversation_id: id, text } = JSON.parse(env.payloadJson);
        if (typeof id === "string" && id && typeof text === "string" && text) {
          pendingText.set(id, (pendingText.get(id) ?? "") + text);
          textFrame ??= requestAnimationFrame(() => {
            textFrame = undefined;
            if (!pendingText.size) return;
            streamingByConv.update((previous) => {
              const next = { ...previous };
              for (const [id, delta] of pendingText) next[id] = (previous[id] ?? "") + delta;
              return next;
            });
            pendingText.clear();
          });
        }
      } catch {
        // Ignore malformed delta payload.
      }
      return;
    }

    if (env.kind === "tool_activity") {
      try {
        const payload = JSON.parse(env.payloadJson) as { conversation_id?: string; summary?: string };
        if (payload.conversation_id && payload.summary) {
          toolActivityByConv.update((prev) => ({
            ...prev,
            [payload.conversation_id!]: payload.summary!,
          }));
        }
      } catch {
        // Ignore malformed tool payload.
      }
      return;
    }

    if (env.kind === "attempt_settled" || env.kind === "attempt_uncertain" || env.kind === "attempt_uncertain_resolved") {
      try {
        const payload = JSON.parse(env.payloadJson) as { conversation_id?: string; task_id?: string; status?: string };
        if (payload.conversation_id) {
          pendingText.delete(payload.conversation_id);
          batch(() => {
            streamingByConv.update((prev) => ({ ...prev, [payload.conversation_id!]: "" }));
            toolActivityByConv.update((prev) => ({ ...prev, [payload.conversation_id!]: "" }));
          });
        }
        if (env.kind === "attempt_settled" && (!payload.status || payload.status === "completed")) {
          const settledEntryId = payload.task_id
            ? `task:${payload.task_id}`
            : payload.conversation_id
              ? (sidebarEntries().find((e) => e.kind === "chat" && e.chat.conversationId === payload.conversation_id)?.id ?? "")
              : "";
          const focused = page() === "threads" ? selectedEntry()?.id : undefined;
          if (settledEntryId && settledEntryId !== focused) {
            readyEntryIds.update((prev) => {
              const next = new Set(prev);
              next.add(settledEntryId);
              return next;
            });
          }
        }
      } catch {}
    }

    if (env.kind === "artifact_published" || env.kind === "artifact_archived") {
      artifactVersion.update((n) => n + 1);
    }

    // Refresh workspace, active task, active conversation, diffs, and lock-aware editor buffers.
    void refreshWorkspace(wsId);
    const currentTask = activeTask();
    if (currentTask) {
      void loadTask(wsId, currentTask.summary.taskId);
      if (
        env.kind === "task_repo_locks_changed"
        || env.kind === "attempt_settled"
        || env.kind === "attempt_uncertain_resolved"
        || env.kind === "file_saved"
      ) {
        void editorStore.refreshOpenBuffersForTask(wsId, currentTask.summary.taskId);
        diffRefreshToken.update((n) => n + 1);
      }
    } else if (activeConversationId()) {
      void loadConversationSnapshot(wsId, activeConversationId());
    }

    if (env.kind === "file_saved") {
      void editorStore.refreshOpenBuffersForWorkspace(wsId);
    }
  };

  const subscribeWorkspaceEvents = async (wsId: string, afterSeq = lastEventSeq) => {
    clearReconnectTimer();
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
    closeSubscription(workspaceSub);
    workspaceSub = null;
    workspaceGen += 1;
    taskGen += 1;
    convGen += 1;
    driftGen += 1;
    subGen += 1;
    lastEventSeq = 0;
    reconnectAttempt = 0;
    activeWorkspaceIdRef = ws.summary.workspaceId;
    void Storage.setItem(lastWorkspaceStorageKey, ws.summary.workspaceId).catch(() => {});
    batch(() => {
      resetStreaming();
      workspaces.update((list) => [ws.summary, ...list.filter((w) => w.workspaceId !== ws.summary.workspaceId)]);
      activeWorkspace.set(ws);
      activeTask.set(null);
      activeTaskThreadId.set("");
      taskMainSummary.set(null);
      activeSnapshot.set(null);
      chatDrift.set(null);
      selectedEntryId.set("");
      repoRestoredForWs = "";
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
      page.set("threads");
    });
    void subscribeWorkspaceEvents(ws.summary.workspaceId, 0);
  };

  let activeJumpOpenWorkspace = false;
  const openWorkspace = async (workspaceId: string, loaded?: WorkspaceDto) => {
    if (!activeJumpOpenWorkspace) jumpRestoreGen += 1;
    clearReconnectTimer();
    closeSubscription(workspaceSub);
    workspaceSub = null;
    const myWsGen = ++workspaceGen;
    taskGen += 1;
    convGen += 1;
    driftGen += 1;
    subGen += 1;
    lastEventSeq = 0;
    reconnectAttempt = 0;
    activeWorkspaceIdRef = workspaceId;
    void Storage.setItem(lastWorkspaceStorageKey, workspaceId).catch(() => {});
    batch(() => {
      resetStreaming();
      tool.set(undefined);
      toolInitialRepoId.set(undefined);
      diffInitialMode.set(undefined);
      diffInitialAttemptId.set(undefined);
      activeTask.set(null);
      activeTaskThreadId.set("");
      taskMainSummary.set(null);
      activeSnapshot.set(null);
      chatDrift.set(null);
      selectedEntryId.set("");
      repoRestoredForWs = "";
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

  const reloadProfilesAndWorkspaces = async () => {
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
    prefetchModelsForProfiles(profs);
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
      activeTask.set(null);
      activeSnapshot.set(null);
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
      const dd = await HostBridge.getDataDirectory();
      if (disposed) return;
      dataDir.set(dd);
      await reloadProfilesAndWorkspaces();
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
    cancelAnimationFrame(textFrame);
    clearReconnectTimer();
    stopHostEvents?.();
    stopHostStreamError?.();
    closeSubscription(workspaceSub);
  });

  // Load selected entry automatically when selection or workspace changes.
  effect(() => {
    const wsId = activeWorkspace()?.summary.workspaceId;
    const entry = selectedEntry();
    if (!wsId || !entry || page() !== "threads") return;
    if (entry.kind === "task") {
      if (activeTask()?.summary.taskId !== entry.task.taskId) {
        void loadTask(wsId, entry.task.taskId);
      }
    } else {
      activeTask.set(null);
      if (activeSnapshot()?.summary.conversationId !== entry.chat.conversationId) {
        void loadConversationSnapshot(wsId, entry.chat.conversationId);
      }
    }
  });

  // --- User actions ---
  const chooseEntry = (entry: Pick<SidebarEntry, "id">) => {
    inboxNavigationGen += 1;
    taskGen += 1;
    convGen += 1;
    driftGen += 1;
    batch(() => {
      inboxFocus.set(undefined);
      selectedEntryId.set(entry.id);
      activeTaskThreadId.set("");
      taskMainSummary.set(null);
      tool.set(undefined);
      toolInitialRepoId.set(undefined);
      diffInitialMode.set(undefined);
      diffInitialAttemptId.set(undefined);
      page.set("threads");
      if (!sidebarDocked()) sidebarOverride.set(undefined);
    });
  };

  const selectTaskConversation = (conversationId: string) => {
    const ws = activeWorkspace();
    const t = activeTask();
    if (!ws || !t || !conversationId) return;
    inboxNavigationGen += 1;
    batch(() => {
      inboxFocus.set(undefined);
      activeTaskThreadId.set(conversationId);
      tool.set(undefined);
      toolInitialRepoId.set(undefined);
      diffInitialMode.set(undefined);
      diffInitialAttemptId.set(undefined);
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
    const { workspaceId, taskId, conversationId } = item;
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

    const [workspace, task, snapshot, main] = await Promise.all([
      WorkspaceHost.get(workspaceId),
      taskId ? WorkspaceHost.getTask(workspaceId, taskId) : Promise.resolve(null),
      ThreadHost.getConversation(workspaceId, "", conversationId, timelinePageSize, 0),
      taskId ? ThreadHost.listConversations(workspaceId, "", taskId, "task_main").catch(() => []) : Promise.resolve([]),
    ]).catch(() => { throw new Error(unavailable); });
    if (disposed || workspaceGen !== startedIn || inboxNavigationGen !== navigation) return;
    if (snapshot.summary.kind === "pr_review" && snapshot.summary.pullRequestId) {
      await openPullRequest(workspaceId, snapshot.summary.pullRequestId);
      return;
    }
    if (task
      ? task.summary.cleanupPhase === "archived" || !taskContainsConversation(task, conversationId)
        || !workspace.tasks.some((entry) => entry.taskId === taskId)
      : !workspace.workspaceChats.some((chat) => chat.conversationId === conversationId)) {
      throw new Error(unavailable);
    }

    batch(() => {
      if (activeWorkspaceIdRef !== workspaceId) void openWorkspace(workspaceId, workspace);
      else activeWorkspace.set(workspace);
      chooseEntry({ id: taskId ? `task:${taskId}` : `chat:${conversationId}` });
      activeTask.set(task);
      if (task) {
        activeTaskThreadId.set(conversationId);
        taskMainSummary.set(main.find((conversation) => conversation.conversationId === task.mainConversationId) ?? null);
      }
      headerDialog.set(undefined);
      inboxFocus.set("inboxItemId" in item ? { item } : undefined);
      void loadConversationSnapshot(workspaceId, conversationId, snapshot);
    });
  };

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
    if (!item.readAtMs) {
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
      if (item.taskId && targetWs.tasks.some((entry) => entry.taskId === item.taskId)) {
        chooseEntry({ id: `task:${item.taskId}` });
        await loadTask(item.workspaceId, item.taskId);
      } else {
        headerDialog.set("inbox");
      }
    } else {
      headerDialog.set("inbox");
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
    const t = activeTask();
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
    const t = activeTask();
    if (t) {
      return (activeTaskThreadId() || t.mainConversationId) === convId;
    }
    const entry = selectedEntry();
    return entry?.kind === "chat" && entry.chat.conversationId === convId;
  };

  const createTaskFromDraft = async (workspaceId: string, conversationId: string, draft: TaskDraft) => {
    if (isConversationStillSelected(workspaceId, conversationId)) {
      selectedEntryId.set(`chat:${conversationId}`);
    }
    const created = await WorkspaceHost.createTask(
      `accept-task-draft:${draft.id}`, workspaceId, draft.title, conversationId, draft.attemptId,
      draft.basePins, draft.artifactIds, draft.description,
    );
    if (!disposed && activeWorkspaceIdRef === workspaceId) {
      if (created.driftDisclosures.length > 0) {
        taskDriftById.update((prev) => ({
          ...prev,
          [created.summary.taskId]: created.driftDisclosures,
        }));
      }
      void refreshWorkspace(workspaceId);
      if (isConversationStillSelected(workspaceId, conversationId)) {
        void loadConversationSnapshot(workspaceId, conversationId);
      }
    }
    return created.summary.taskId;
  };

  const openDraftTask = async (workspaceId: string, taskId: string) => {
    if (!sidebarEntries().some((entry) => entry.id === `task:${taskId}`)) {
      await refreshWorkspace(workspaceId);
    }
    if (disposed || activeWorkspaceIdRef !== workspaceId) return;
    const entry = sidebarEntries().find((entry) => entry.id === `task:${taskId}`);
    if (!entry) throw new Error("This task is no longer available.");
    chooseEntry(entry);
  };

  const addressReviewInMain = async (req: AddressReviewRequest) => {
    const ws = activeWorkspace();
    const t = activeTask();
    if (!ws || !t || !t.mainConversationId) return;
    const wsId = ws.summary.workspaceId;
    const taskId = t.summary.taskId;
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

    if (disposed || activeWorkspaceIdRef !== wsId || activeTask()?.summary.taskId !== taskId) {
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
      activeTaskThreadId.set(mainId);
      tool.set(undefined);
      toolInitialRepoId.set(undefined);
      diffInitialMode.set(undefined);
      diffInitialAttemptId.set(undefined);
    });
    if (!alreadyViewingMain) {
      void loadConversationSnapshot(wsId, mainId);
    }
  };

  const navigate = (next: Page) => batch(() => {
    inboxNavigationGen += 1;
    inboxFocus.set(undefined);
    if (page() !== "artifacts" && next === "artifacts") {
      sidebarBeforeArtifact = sidebarOverride();
      artifactOrigin.set(null);
      artifactOriginError.set(false);
    }
    page.set(next);
    if (next === "settings" && (settingsSection() === "Workspace & Repos" || settingsSection() === "PR Watch Rules")) {
      settingsSection.set("Data Directory");
    } else if (next === "workspace-settings" && settingsSection() !== "PR Watch Rules") {
      settingsSection.set("Workspace & Repos");
    }
    tool.set(undefined);
    toolInitialRepoId.set(undefined);
    query.set("");
    sidebarOverride.set(true);
  });

  const returnToArtifactConversation = (keepDisplayedThread = false) => batch(() => {
    const origin = artifactOrigin();
    if (page() !== "artifacts" || !origin) return;
    if (origin.taskId && !keepDisplayedThread && activeTaskThreadId() !== origin.conversationId) {
      selectTaskConversation(origin.conversationId);
    }
    page.set("threads");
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
    }
    selectedArtifact.set({ artifactId, rev, anchor, openedFromConversationId: conversationId });
    if (page() !== "artifacts") navigate("artifacts");
    if (!sidebarDocked()) sidebarOverride.set(false);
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
        if (!origin || origin.conversationId !== conversationId || (!origin.taskId && origin.kind !== "workspace_chat")) {
          artifactOriginError.set(true);
          return;
        }
        const task = activeTask();
        const needsTask = !!origin.taskId && (!task || task.summary.taskId !== origin.taskId || !taskContainsConversation(task, origin.conversationId));
        taskGen += 1;
        batch(() => {
          artifactOrigin.set(origin);
          selectedEntryId.set(origin.taskId ? `task:${origin.taskId}` : `chat:${origin.conversationId}`);
          activeTaskThreadId.set(origin.taskId ? origin.conversationId : "");
          if (needsTask || !origin.taskId) {
            activeTask.set(null);
            taskMainSummary.set(null);
          }
          actionError.set("");
          chatDrift.set(null);
          void loadConversationSnapshot(workspaceId, origin.conversationId, snapshot);
        });
        if (needsTask) void loadTask(workspaceId, origin.taskId, origin.conversationId);
      } catch {
        if (current && !disposed && activeWorkspaceIdRef === workspaceId) artifactOriginError.set(true);
      }
    };
    void resolveOrigin();
    return () => { current = false; };
  });

  const defaultChatSelection = (ws: WorkspaceDto) => {
    const rules = parseRoutingRules(ws.routingRulesJson);
    return defaultSelectionForInstances(
      profiles().find((profile) => profile.profileId === ws.summary.profileId)?.providerInstances ?? [],
      {
        providerInstanceId: rules.defaultProviderInstanceId,
        model: rules.defaultModel,
        effort: rules.defaultEffort as ThreadModelSelection["effort"] | undefined,
      },
    );
  };

  const attachArtifactSelection = (anchor: ArtifactAnchor): string | undefined => {
    const ws = activeWorkspace();
    if (!ws || ws.summary.workspaceId !== activeWorkspaceIdRef) return "The workspace has changed.";
    const origin = artifactOrigin();
    if (!artifactConversationOpen() || !origin) {
      if (artifactConversationId()) return "The conversation is unavailable.";
      actionError.set("");
      artifactChatDraft.set({
        workspaceId: ws.summary.workspaceId,
        profileId: ws.summary.profileId,
        anchor,
        selection: defaultChatSelection(ws),
        prompt: "",
        commandId: nextCommandId("artifact-chat"),
        createStarted: false,
      });
      return;
    }

    const task = artifactTask();
    const conversationId = origin.kind === "workspace_chat"
      ? origin.conversationId
      : activeTaskThreadId() || task?.mainConversationId;
    if (!conversationId || (origin.taskId && (!task || !taskContainsConversation(task, conversationId)))) {
      return "The conversation is unavailable.";
    }
    const previous = draftAnchors()[conversationId] ?? [];
    const duplicate = previous.some((item) => JSON.stringify(item) === JSON.stringify(anchor));
    if (!duplicate && previous.length >= maxArtifactAnchors) {
      return `A message can attach up to ${maxArtifactAnchors} artifact selections.`;
    }
    batch(() => {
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
    const anchors = draftAnchors()[convId] ?? [];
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
    enqueueReceipts.delete(convId);
    if (disposed) return;
    batch(() => {
      drafts.update((prev) => prev[convId] === initialDraft ? { ...prev, [convId]: "" } : prev);
      draftAnchors.update((prev) => ({
        ...prev,
        [convId]: (prev[convId] ?? []).filter((anchor) => !anchors.includes(anchor)),
      }));
    });
    if (isConversationStillSelected(wsId, convId)) await loadConversationSnapshot(wsId, convId);
    if (activeWorkspaceIdRef === wsId) void refreshWorkspace(wsId);
  };

  const startNewWorkspaceChat = async (fromArtifact?: ArtifactChatDraft) => {
    const ws = activeWorkspace();
    if (!ws || actionBusy() || ws.summary.workspaceId !== activeWorkspaceIdRef) return;
    const wsId = ws.summary.workspaceId;
    const generation = workspaceGen;
    const current = () => !disposed && workspaceGen === generation && activeWorkspaceIdRef === wsId;
    if (fromArtifact && (fromArtifact.workspaceId !== wsId || fromArtifact.profileId !== ws.summary.profileId)) {
      actionError.set("The originating workspace profile has changed.");
      return;
    }
    if (fromArtifact) {
      if (!fromArtifact.prompt.trim() || !fromArtifact.selection.providerInstanceId) return;
      artifactChatDraft.set({ ...fromArtifact, createStarted: true });
    }
    newMenuOpen.set(false);
    actionBusy.set(true);
    actionError.set("");
    try {
      const created = await ThreadHost.createConversation(
        fromArtifact?.commandId ?? nextCommandId("new-chat"),
        wsId,
        "", "", "", "",
        "workspace_chat",
        "Workspace Chat",
        fromArtifact?.selection.providerInstanceId ?? "",
      );
      if (disposed) return;
      const convId = created.summary.conversationId;
      if (fromArtifact) {
        batch(() => {
          drafts.update((prev) => ({ ...prev, [convId]: fromArtifact.prompt }));
          draftAnchors.update((prev) => ({ ...prev, [convId]: [fromArtifact.anchor] }));
          modelSelections.update((prev) => ({ ...prev, [convId]: fromArtifact.selection }));
        });
      }
      if (!current()) return;
      await refreshWorkspace(wsId);
      if (!current()) return;
      taskGen += 1;
      convGen += 1;
      driftGen += 1;
      batch(() => {
        artifactChatDraft.set(null);
        page.set("threads");
        tool.set(undefined);
        activeTask.set(null);
        activeTaskThreadId.set("");
        chatDrift.set(null);
        activeSnapshot.set(created);
        selectedEntryId.set(`chat:${convId}`);
      });
      if (fromArtifact) {
        await enqueueMessage(wsId, created, fromArtifact.prompt.trim(), fromArtifact.selection);
      } else {
        void loadConversationSnapshot(wsId, convId);
      }
    } catch (err) {
      if (current()) actionError.set(String(err));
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

  const isTaskOpen = (wsId: string, taskId: string) =>
    !disposed && activeWorkspaceIdRef === wsId && (page() === "artifacts"
      ? artifactOrigin()?.taskId === taskId
      : page() === "threads" && selectedEntry()?.id === `task:${taskId}`);

  const startTask = async (wsId: string, taskId: string, snap: ConversationSnapshotDto) => {
    const convId = snap.summary.conversationId;
    const isStartingThreadOpen = () => isTaskOpen(wsId, taskId) && isConversationStillSelected(wsId, convId);
    if (actionBusy() || !isStartingThreadOpen()) return;
    const selection = currentSelectionForConversation(snap);
    if (!selection.providerInstanceId) {
      actionError.set("Configure a provider instance on this workspace's profile first.");
      return;
    }
    actionBusy.set(true);
    actionError.set("");
    try {
      await ThreadHost.startTask(`start-task:${convId}`, wsId, convId, selection.providerInstanceId, selection.model, effortToWire(selection.effort));
    } catch (err) {
      if (isStartingThreadOpen()) actionError.set(String(err));
    } finally {
      if (isStartingThreadOpen()) await loadTask(wsId, taskId, convId);
      if (!disposed) actionBusy.set(false);
      if (!disposed && activeWorkspaceIdRef === wsId) void refreshWorkspace(wsId);
    }
  };

  const saveTaskDescription = async (wsId: string, taskId: string, description: string) => {
    const updated = await WorkspaceHost.updateTaskDescription(nextCommandId("task-description"), wsId, taskId, description);
    if (isTaskOpen(wsId, taskId) && activeTask()?.summary.taskId === taskId) {
      activeTask.set(updated);
      void loadTask(wsId, taskId);
    }
  };

  const cancelAttempt = async (attemptId: string) => {
    const ws = activeWorkspace();
    if (!ws || actionBusy()) return;
    const wsId = ws.summary.workspaceId;
    const convId = activeConversationId();
    actionBusy.set(true);
    actionError.set("");
    try {
      await ThreadHost.cancelAttempt(nextCommandId("cancel"), wsId, "", attemptId);
      if (isConversationStillSelected(wsId, convId)) {
        await loadConversationSnapshot(wsId, convId);
      }
    } catch (err) {
      if (!disposed && activeWorkspaceIdRef === wsId) actionError.set(String(err));
    } finally {
      if (!disposed) actionBusy.set(false);
    }
  };

  const retryRequest = async (requestId: string) => {
    const ws = activeWorkspace();
    if (!ws || actionBusy()) return;
    const wsId = ws.summary.workspaceId;
    const convId = activeConversationId();
    actionBusy.set(true);
    actionError.set("");
    try {
      await ThreadHost.retryAttempt(nextCommandId("retry"), wsId, "", requestId);
      if (isConversationStillSelected(wsId, convId)) {
        await loadConversationSnapshot(wsId, convId);
      }
    } catch (err) {
      if (!disposed && activeWorkspaceIdRef === wsId) actionError.set(String(err));
    } finally {
      if (!disposed) actionBusy.set(false);
    }
  };

  const resolveUncertain = async (attemptId: string, resolution: string) => {
    const ws = activeWorkspace();
    if (!ws || actionBusy()) return;
    const wsId = ws.summary.workspaceId;
    const taskId = activeTask()?.summary.taskId ?? "";
    const convId = activeConversationId();
    actionBusy.set(true);
    actionError.set("");
    try {
      await ThreadHost.resolveUncertainAttempt(
        nextCommandId("resolve-uncertain"),
        wsId,
        "",
        attemptId,
        resolution,
        "Resolved from desktop UI",
      );
      if (disposed || activeWorkspaceIdRef !== wsId) return;
      if (taskId && activeTask()?.summary.taskId === taskId) {
        await loadTask(wsId, taskId);
        void editorStore.refreshOpenBuffersForTask(wsId, taskId);
      } else if (isConversationStillSelected(wsId, convId)) {
        await loadConversationSnapshot(wsId, convId);
      }
      void refreshWorkspace(wsId);
    } catch (err) {
      if (!disposed && activeWorkspaceIdRef === wsId) actionError.set(String(err));
    } finally {
      if (!disposed) actionBusy.set(false);
    }
  };

  const answerRequest = async (runtimeRequestId: string, decision: string, answerJson: string) => {
    const ws = activeWorkspace();
    if (!ws || actionBusy()) return;
    const wsId = ws.summary.workspaceId;
    const convId = activeConversationId();
    actionBusy.set(true);
    actionError.set("");
    try {
      await ThreadHost.answerRequest(
        nextCommandId("answer"),
        wsId,
        "",
        runtimeRequestId,
        decision,
        answerJson,
      );
      if (isConversationStillSelected(wsId, convId)) {
        await loadConversationSnapshot(wsId, convId);
      }
    } catch (err) {
      if (!disposed && activeWorkspaceIdRef === wsId) actionError.set(String(err));
    } finally {
      if (!disposed) actionBusy.set(false);
    }
  };

  const updateTaskStatus = async (label: TaskStatusLabel) => {
    const ws = activeWorkspace();
    const t = activeTask();
    if (!ws || !t) return;
    try {
      const updated = await WorkspaceHost.updateTaskState(
        nextCommandId("task-state"),
        ws.summary.workspaceId,
        t.summary.taskId,
        labelToTaskState(label),
      );
      activeTask.set(updated);
      void refreshWorkspace(ws.summary.workspaceId);
    } catch (err) {
      actionError.set(String(err));
    }
  };

  const retryTaskCheckouts = async () => {
    const ws = activeWorkspace();
    const t = activeTask();
    if (!ws || !t) return;
    try {
      const updated = await WorkspaceHost.retryTaskCheckouts(ws.summary.workspaceId, t.summary.taskId);
      activeTask.set(updated);
      void refreshWorkspace(ws.summary.workspaceId);
    } catch (err) {
      actionError.set(String(err));
    }
  };

  const selectTool = (id: TaskTool, repoId?: string) => batch(() => {
    if (id === "terminal") {
      taskTerminalOpen.update((v) => !v);
      return;
    }
    const closingSame = tool() === id && !repoId;
    tool.set(closingSame ? undefined : id);
    toolInitialRepoId.set(closingSame ? undefined : repoId);
    diffInitialMode.set(undefined);
    diffInitialAttemptId.set(undefined);
    if (!closingSame) sidebarOverride.set(undefined);
  });

  // --- Shortcuts ---
  const modalOpen = () =>
    createWorkspaceOpen()
    || !!artifactChatDraft()
    || createTaskOpen()
    || createChatOpen()
    || addPrOpen()
    || !!createChildDialog()
    || !!startReviewDialog()
    || !!cleanupDialog()
    || !!renameDialog();
  const toggleHeaderDialog = (next: HeaderDialog) => {
    if (!modalOpen()) {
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
  const focusSearch = () => {
    if (!usesSidebar() || page() === "pull-requests") return;
    const input = sidebarOpen() ? searchInput : undefined;
    focusSearchOnMount = !input;
    sidebarOverride.set(true);
    input?.focus();
  };

  let zenSavedLayout: { sidebar: boolean | undefined; inspector: boolean | undefined } | null = null;
  const toggleZenMode = () => batch(() => {
    if (!sidebarOpen() && !inspectorOpen() && zenSavedLayout) {
      sidebarOverride.set(zenSavedLayout.sidebar);
      inspectorOverride.set(zenSavedLayout.inspector);
      zenSavedLayout = null;
    } else {
      zenSavedLayout = { sidebar: sidebarOverride(), inspector: inspectorOverride() };
      sidebarOverride.set(false);
      inspectorOverride.set(false);
    }
  });

  const orderedTaskThreadIds = (): string[] => {
    const t = activeTask();
    if (!isTaskSelected() || !t) return [];
    return [
      t.mainConversationId,
      ...t.childConversations.map((c) => c.conversationId),
      ...t.reviewConversations.map((r) => r.conversationId),
    ];
  };

  const selectTaskThreadByIndex = (oneBasedIndex: number) => {
    const ids = orderedTaskThreadIds();
    const target = ids[oneBasedIndex - 1];
    if (target) selectTaskConversation(target);
  };

  const stepTaskThread = (delta: number) => {
    const ids = orderedTaskThreadIds();
    if (ids.length < 2) return;
    const currentId = activeTaskThreadId() || ids[0];
    const idx = Math.max(0, ids.indexOf(currentId));
    const next = ids[(idx + delta + ids.length) % ids.length];
    if (next) selectTaskConversation(next);
  };

  // --- Cross-task / cross-workspace attention queue (]a / [a / Cmd+Shift+A) ---
  type AttentionTarget =
    | { key: string; kind: "inbox"; item: InboxItemDto }
    | { key: string; kind: "session"; item: AgentSessionDto }
    | { key: string; kind: "task"; workspaceId: string; taskId: string };

  const activeAttentionKey = signal<string>("");

  const attentionTargets = computed<AttentionTarget[]>(() => {
    const out: AttentionTarget[] = [];
    const seenKeys = new Set<string>();
    const coveredConversations = new Set<string>();
    const coveredTasks = new Set<string>();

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
      if (item.taskId) coveredTasks.add(`${item.workspaceId}:${item.taskId}`);
    }

    for (const session of sessions) {
      if (session.status !== "waiting_for_input" && session.status !== "uncertain") continue;
      const convKey = `${session.workspaceId}:${session.conversationId}`;
      if (coveredConversations.has(convKey)) continue;
      const key = `session:${session.workspaceId}:${session.conversationId}:${session.attemptId}`;
      if (seenKeys.has(key)) continue;
      seenKeys.add(key);
      out.push({ key, kind: "session", item: session });
      if (session.conversationId) coveredConversations.add(convKey);
      if (session.taskId) coveredTasks.add(`${session.workspaceId}:${session.taskId}`);
    }

    const ws = activeWorkspace();
    if (ws) {
      const wsId = ws.summary.workspaceId;
      for (const task of ws.tasks) {
        if (task.cleanupPhase === "archived") continue;
        if (task.pendingApprovalCount > 0 || task.blockerCount > 0 || task.uncertainCount > 0) {
          if (!coveredTasks.has(`${wsId}:${task.taskId}`)) {
            const key = `task:${wsId}:${task.taskId}`;
            if (!seenKeys.has(key)) {
              seenKeys.add(key);
              out.push({ key, kind: "task", workspaceId: wsId, taskId: task.taskId });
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
    const currentTaskId = activeTask()?.summary.taskId || "";

    let currentIdx = focusedInboxId
      ? list.findIndex((t) => t.kind === "inbox" && t.item.inboxItemId === focusedInboxId)
      : -1;
    if (currentIdx < 0 && lastKey) {
      currentIdx = list.findIndex((t) => t.key === lastKey);
    }
    if (currentIdx < 0) {
      currentIdx = list.findIndex((target) => {
        if (target.kind === "session") {
          return target.item.workspaceId === currentWsId
            && (target.item.conversationId === currentConvId
              || (Boolean(currentTaskId) && target.item.taskId === currentTaskId && !currentConvId));
        }
        if (target.kind === "task") {
          return target.workspaceId === currentWsId && target.taskId === currentTaskId;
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

    if (target.kind === "inbox" || target.kind === "session") {
      const sameConv =
        page() === "threads"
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
      chooseEntry({ id: `task:${target.taskId}` });
      focusPane("center");
    }
    return true;
  };

  // --- Sidebar & Settings-Nav PaneControllers ---
  const filterText = (value: string) => value.toLowerCase().includes(query().trim().toLowerCase());

  const filteredSidebarEntries = computed(() => {
    const tab = sidebarTab();
    return sidebarEntries().filter((entry) =>
      filterText(entry.title)
      && (tab === "all" || (tab === "tasks" ? entry.kind === "task" : entry.kind === "chat")),
    );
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
  const filteredSidebarArtifacts = computed(() =>
    activeArtifacts().filter((artifact) =>
      filterText(`${artifact.title} ${artifactFormat(artifact.mimeType)}`),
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

  const filteredSettingsSections = computed(() => {
    const sections = page() === "settings" ? globalSettingsSectionMeta : workspaceSettingsSectionMeta;
    return sections.filter(({ id, subtitle }) => filterText(`${id} ${subtitle}`));
  });

  let sidebarContainerRef: ViewRef | undefined;
  let sidebarScrollClipRef: ViewRef | undefined;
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

  // Cancel any active Flash hint snapshot whenever the user navigates (e.g. by pointer click)
  // so stale badges from a previous task/conversation/surface can never fire.
  let lastNavContextKey = "";
  effect(() => {
    const key = [
      page(),
      activeWorkspace()?.summary.workspaceId ?? "",
      selectedEntry()?.id ?? "",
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
        if (navigationMode() === "hint") {
          cancelHintSession();
        }
      });
    }
    lastNavContextKey = key;
  });

  effect(() => {
    const dest = page();
    if (!sidebarOpen() || prSurface()) return;
    if (dest === "settings" || dest === "workspace-settings") {
      return registerPane({
        id: "settings-nav",
        isVisible: () => sidebarOpen() && (page() === "settings" || page() === "workspace-settings"),
        focusTarget: () => sidebarContainerRef,
        clipTarget: () => sidebarScrollClipRef,
        move: (delta) => {
          const visible = filteredSettingsSections();
          if (!visible.length) return;
          const idx = Math.max(0, visible.findIndex((s) => s.id === settingsSection()));
          const next = visible[Math.max(0, Math.min(visible.length - 1, idx + delta))];
          if (next) {
            settingsSection.set(next.id);
            revealSidebarRow(settingsNavRowRefs, next.id);
          }
        },
        top: () => {
          const first = filteredSettingsSections()[0];
          if (first) {
            settingsSection.set(first.id);
            revealSidebarRow(settingsNavRowRefs, first.id);
          }
        },
        bottom: () => {
          const visible = filteredSettingsSections();
          const last = visible[visible.length - 1];
          if (last) {
            settingsSection.set(last.id);
            revealSidebarRow(settingsNavRowRefs, last.id);
          }
        },
        activate: () => {
          focusPane("settings-body");
        },
        focusFilter: () => {
          focusSearch();
          return true;
        },
      });
    }

    if (dest === "threads" || dest === "artifacts" || dest === "repositories") {
      return registerPane({
        id: "sidebar",
        isVisible: () => sidebarOpen() && !prSurface() && (page() === "threads" || page() === "artifacts" || page() === "repositories"),
        focusTarget: () => sidebarContainerRef,
        clipTarget: () => sidebarScrollClipRef,
        move: (delta) => {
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
        activate: () => {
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
        itemActions: {
          d: () => {
            if (page() !== "threads") return false;
            const items = filteredSidebarEntries();
            const target = items.find((e) => e.id === effectiveSidebarCursorId());
            if (!target || target.kind !== "task") return false;
            if (selectedEntry()?.id !== target.id) {
              chooseEntry(target);
            }
            tool.set("diff");
            setActivePane("center");
            return true;
          },
          r: () => {
            if (page() !== "threads") return false;
            const items = filteredSidebarEntries();
            const target = items.find((e) => e.id === effectiveSidebarCursorId());
            if (!target) return false;
            if (target.kind === "chat") openRenameChat(target.chat);
            else openRenameTask(target.task);
            return true;
          },
          x: () => {
            if (page() !== "threads") return false;
            const wsId = activeWorkspace()?.summary.workspaceId ?? "";
            const items = filteredSidebarEntries();
            const target = items.find((e) => e.id === effectiveSidebarCursorId());
            if (!target) return false;
            if (target.kind === "task") {
              openTaskCleanup(target.task, "archive");
              return true;
            }
            if (wsId) {
              cleanupDialog.set({
                kind: "chat",
                workspaceId: wsId,
                id: target.chat.conversationId,
                title: target.title,
              });
              return true;
            }
            return false;
          },
        },
      });
    }
  });

  // --- Global Jumplist tracking & restoration ---
  const currentJumpLocation = computed<JumplistLocation | null>(() => {
    if (connecting() || !hostReady()) return null;
    const dest = page();
    const ws = activeWorkspace();
    const wsId = ws?.summary.workspaceId ?? "";

    if (dest === "threads") {
      if (!wsId) return null;
      const entryId = selectedEntry()?.id ?? "";
      const currentTask = activeTask();
      const isTask = entryId.startsWith("task:");
      const convId = isTask
        ? (activeTaskThreadId() || (currentTask && `task:${currentTask.summary.taskId}` === entryId ? currentTask.mainConversationId : ""))
        : "";
      const activeTool = tool();
      const repoId = activeTool ? toolInitialRepoId() : undefined;
      const diffMode = activeTool === "diff" ? diffInitialMode() : undefined;
      const diffAttemptId = activeTool === "diff" ? diffInitialAttemptId() : undefined;
      return {
        key: `threads:${wsId}:${entryId}:${convId}:${activeTool ?? ""}:${repoId ?? ""}:${diffMode ?? ""}:${diffAttemptId ?? ""}`,
        label: currentTask?.summary.title || ws?.summary.name || "Threads",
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
        current.page === "threads"
        && loc.page === "threads"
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
        if (targetPage === "threads") {
          if (loc.entryId) {
            selectedEntryId.set(loc.entryId);
          }
          activeTaskThreadId.set(loc.conversationId ?? "");
          tool.set(loc.tool);
          toolInitialRepoId.set(loc.toolRepoId);
          diffInitialMode.set(loc.diffMode as DiffModeOption["id"] | undefined);
          diffInitialAttemptId.set(loc.diffAttemptId);
          page.set("threads");
        } else if (targetPage === "pull-requests") {
          const prId = loc.pullRequestId ?? "";
          prTarget.set({ pullRequestId: prId, nonce: ++prTargetNonce });
          activePrId.set(prId);
          page.set("pull-requests");
        } else if (targetPage === "artifacts") {
          if (loc.artifactId) {
            selectedArtifact.set({ artifactId: loc.artifactId, rev: loc.artifactRev ?? 1 });
          } else {
            selectedArtifact.set(null);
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
          page.set(targetPage);
        } else {
          tool.set(undefined);
          toolInitialRepoId.set(undefined);
          diffInitialMode.set(undefined);
          diffInitialAttemptId.set(undefined);
          page.set(targetPage);
        }
      });
      if (myGen === jumpRestoreGen && loc.page === "threads" && loc.conversationId && activeWorkspaceIdRef) {
        const currentTask = activeTask();
        if (currentTask && `task:${currentTask.summary.taskId}` === loc.entryId) {
          void loadConversationSnapshot(activeWorkspaceIdRef, loc.conversationId);
        }
      }
    } finally {
      release();
    }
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
        neovimShortcut: "<Space><Space>",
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
        neovimShortcut: ":",
        run: () => openCommandPalette("> "),
      },
      {
        id: "palette.threads",
        title: "Switch Thread or Task",
        subtitle: "Filter tasks and threads (@)",
        category: "Navigation",
        icon: "bubble",
        neovimShortcut: "<Space>fb",
        run: () => openCommandPalette("@ "),
      },
      {
        id: "palette.prs",
        title: "Switch Pull Request",
        subtitle: "Filter workspace pull requests (#)",
        category: "Navigation",
        icon: "branch",
        neovimShortcut: "<Space>fp",
        when: () => Boolean(activeWorkspace()),
        run: () => openCommandPalette("# "),
      },
      {
        id: "palette.wiki",
        title: "Search Wiki Pages",
        subtitle: "Search Wiki FTS5 index (/)",
        category: "Search",
        icon: "book",
        neovimShortcut: "<Space>fw",
        run: () => openCommandPalette("/ "),
      },
      {
        id: "search.quickOpen",
        title: "Quick Open File",
        subtitle: "Jump to a file in the active workspace or task",
        category: "Search",
        icon: "file",
        defaultShortcut: quickOpenShortcut,
        neovimShortcut: "<Space>ff",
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
        neovimShortcut: "<Space>/",
        when: () => Boolean(activeWorkspace()),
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
        when: () => usesSidebar() && page() !== "pull-requests",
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
        neovimShortcut: "<Space>c",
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
        id: "flash.jump",
        title: "Flash Jump",
        subtitle: "Jump to and activate any visible control",
        category: "Navigation",
        icon: "spark",
        keywords: ["flash", "hint", "jump", "click"],
        neovimShortcut: "f",
        when: () => navigationPreset() === "neovim",
        run: () => { void startHintSession("activate"); },
      },
      {
        id: "flash.secondary",
        title: "Flash Secondary / Focus",
        subtitle: "Focus or run secondary action on a visible target",
        category: "Navigation",
        icon: "spark",
        keywords: ["flash", "hint", "focus", "secondary"],
        neovimShortcut: "F",
        when: () => navigationPreset() === "neovim",
        run: () => { void startHintSession("secondary"); },
      },
      {
        id: "flash.yank",
        title: "Flash Yank",
        subtitle: "Copy a visible SHA, file path, URL, title, or code block",
        category: "Navigation",
        icon: "copy",
        keywords: ["flash", "hint", "yank", "copy", "clipboard"],
        neovimShortcut: "yf",
        when: () => navigationPreset() === "neovim",
        run: () => { void startHintSession("yank"); },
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
        id: "nav.threads",
        title: "Go to Workspaces & Threads",
        category: "Surface",
        icon: "grid",
        neovimShortcut: "<Space>gt",
        run: () => navigate("threads"),
      },
      {
        id: "nav.repositories",
        title: "Go to Workspace Repositories",
        category: "Surface",
        icon: "folder",
        neovimShortcut: "<Space>gr",
        when: () => Boolean(activeWorkspace()),
        run: () => navigate("repositories"),
      },
      {
        id: "nav.artifacts",
        title: "Go to Workspace Artifacts",
        category: "Surface",
        icon: "layers",
        neovimShortcut: "<Space>ga",
        when: () => Boolean(activeWorkspace()),
        run: () => navigate("artifacts"),
      },
      {
        id: "nav.pullRequests",
        title: "Go to Pull Requests",
        category: "Surface",
        icon: "branch",
        neovimShortcut: "<Space>gp",
        when: () => Boolean(activeWorkspace()),
        run: () => navigate("pull-requests"),
      },
      {
        id: "nav.wiki",
        title: "Go to Wiki",
        category: "Surface",
        icon: "book",
        neovimShortcut: "<Space>gw",
        run: () => navigate("wiki"),
      },
      {
        id: "nav.generalChats",
        title: "Go to General Chats",
        category: "Surface",
        icon: "chat",
        neovimShortcut: "<Space>gg",
        run: () => navigate("general-chats"),
      },
      {
        id: "nav.tools",
        title: "Go to Tools",
        category: "Surface",
        icon: "tool",
        neovimShortcut: "<Space>go",
        run: () => navigate("tools"),
      },
      {
        id: "nav.settings",
        title: "Open Settings",
        category: "App",
        icon: "settings",
        defaultShortcut: "mod+,",
        neovimShortcut: "<Space>g,",
        run: () => navigate("settings"),
      },
      {
        id: "nav.settings.keybindings",
        title: "Open Keybindings Settings",
        subtitle: "Switch between Default and Neovim presets",
        category: "App",
        icon: "command",
        keywords: ["neovim", "vim", "preset", "leader", "shortcuts"],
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
        defaultShortcut: "mod+/",
        neovimShortcut: "?",
        run: () => toggleHeaderDialog("keybindingsHelp"),
      },
      {
        id: "nav.workspaceSettings",
        title: "Open Workspace Settings",
        category: "Workspace",
        icon: "settings",
        neovimShortcut: "<Space>gW",
        when: () => Boolean(activeWorkspace()),
        run: () => navigate("workspace-settings"),
      },
      {
        id: "nav.inbox",
        title: "Toggle Inbox",
        category: "Navigation",
        icon: "inbox",
        neovimShortcut: "<Space>i",
        when: () => Boolean(connection()),
        run: () => toggleHeaderDialog("inbox"),
      },
      {
        id: "task.diff",
        title: "Toggle Task Diff View",
        subtitle: "Against base · Uncommitted · Checkpoints",
        category: "Task",
        icon: "code",
        defaultShortcut: "mod+shift+d",
        neovimShortcut: "<Space>d",
        when: () => isTaskSelected() && Boolean(activeTask()),
        run: () => selectTool("diff"),
      },
      {
        id: "task.editor",
        title: "Toggle Task Editor",
        subtitle: "Edit task checkout files",
        category: "Task",
        icon: "file",
        defaultShortcut: "mod+shift+e",
        neovimShortcut: "<Space>e",
        when: () => isTaskSelected() && Boolean(activeTask()),
        run: () => selectTool("editor"),
      },
      {
        id: "task.terminal",
        title: "Toggle Task Terminal",
        subtitle: "Scoped to task checkouts",
        category: "Task",
        icon: "terminal",
        defaultShortcut: terminalShortcut,
        neovimShortcut: "<Space>t",
        when: () => isTaskSelected() && Boolean(activeTask()),
        run: () => taskTerminalOpen.update((v) => !v),
      },
      {
        id: "workspace.terminal",
        title: "Toggle Workspace Terminal",
        subtitle: "Persistent PTY at workspace/repos",
        category: "Workspace",
        icon: "terminal",
        defaultShortcut: "mod+shift+`",
        neovimShortcut: "<Space>T",
        when: () => Boolean(activeWorkspace()),
        run: () => toggleHeaderDialog("terminal"),
      },
      {
        id: "task.thread.next",
        title: "Next Task Thread",
        category: "Thread",
        icon: "bubble",
        neovimShortcut: "]t",
        when: () => orderedTaskThreadIds().length > 1,
        run: () => stepTaskThread(1),
      },
      {
        id: "task.thread.prev",
        title: "Previous Task Thread",
        category: "Thread",
        icon: "bubble",
        neovimShortcut: "[t",
        when: () => orderedTaskThreadIds().length > 1,
        run: () => stepTaskThread(-1),
      },
      ...[1, 2, 3, 4, 5, 6, 7, 8, 9].map((idx) => ({
        id: `task.thread.${idx}`,
        title: idx === 1 ? "Switch to Main Thread (1)" : `Switch to Task Thread ${idx}`,
        category: "Thread" as const,
        icon: "bubble" as const,
        defaultShortcut: `mod+${idx}`,
        neovimShortcut: `<Space>${idx}`,
        when: () => orderedTaskThreadIds().length >= idx,
        run: () => selectTaskThreadByIndex(idx),
      })),
      {
        id: "create.task",
        title: "New Task",
        subtitle: "Create a scoped task with repo checkouts",
        category: "Create",
        icon: "plus",
        defaultShortcut: "mod+n",
        neovimShortcut: "<Space>nt",
        when: () => Boolean(activeWorkspace()),
        run: () => createTaskOpen.set(true),
      },
      {
        id: "create.chat",
        title: "New Workspace Chat",
        subtitle: "Start an exploratory workspace chat",
        category: "Create",
        icon: "chat",
        defaultShortcut: "mod+shift+n",
        neovimShortcut: "<Space>nc",
        when: () => Boolean(activeWorkspace()),
        run: () => createChatOpen.set(true),
      },
      {
        id: "create.childThread",
        title: "New Child Thread",
        subtitle: "Spawn interactive scoped child thread",
        category: "Create",
        icon: "chip",
        neovimShortcut: "<Space>nh",
        when: () => isTaskSelected() && Boolean(activeTask()),
        run: () => createChildDialog.set({}),
      },
      {
        id: "create.review",
        title: "Start Independent Review",
        subtitle: "Fresh-context disposable snapshot review",
        category: "Create",
        icon: "shield",
        neovimShortcut: "<Space>nr",
        when: () => isTaskSelected() && Boolean(activeTask()),
        run: () => startReviewDialog.set({}),
      },
      {
        id: "create.pr",
        title: "Add Pull Request",
        category: "Create",
        icon: "branch",
        neovimShortcut: "<Space>np",
        when: () => Boolean(activeWorkspace()),
        run: () => addPrOpen.set(true),
      },
      {
        id: "create.workspace",
        title: "New Workspace",
        category: "Create",
        icon: "grid",
        neovimShortcut: "<Space>nW",
        run: () => createWorkspaceOpen.set(true),
      },
      {
        id: "view.toggleSidebar",
        title: "Toggle Sidebar",
        category: "View",
        icon: "panelLeft",
        defaultShortcut: "mod+b",
        neovimShortcut: "<Space>wb",
        when: () => usesSidebar(),
        run: () => sidebarOverride.set(!sidebarOpen()),
      },
      {
        id: "view.toggleInspector",
        title: "Toggle Inspector",
        category: "View",
        icon: "panelRight",
        defaultShortcut: "mod+alt+b",
        neovimShortcut: "<Space>wi",
        when: () => isTaskSelected() && !taskSurfaceOpen(),
        run: () => inspectorOverride.set(!inspectorOpen()),
      },
      {
        id: "view.toggleZen",
        title: "Toggle Zen Mode",
        subtitle: "Hide or restore sidebar and inspector",
        category: "View",
        icon: "sliders",
        neovimShortcut: "<Space>wz",
        run: () => toggleZenMode(),
      },
      {
        id: "view.fontZoomIn",
        title: "Increase Font Size",
        category: "View",
        icon: "sliders",
        defaultShortcut: "mod+=",
        run: () => stepAppFontScale(0.1),
      },
      {
        id: "view.fontZoomOut",
        title: "Decrease Font Size",
        category: "View",
        icon: "sliders",
        defaultShortcut: "mod+-",
        run: () => stepAppFontScale(-0.1),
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

  cleanup(
    mountKeymapEngine({
      registry: actionRegistry,
      isModalOpen: modalOpen,
      activeHeaderDialog: () => headerDialog(),
      onCloseHeaderDialog: (dialog) => closeHeaderDialog(dialog as HeaderDialog),
    }),
  );

  effect(() => {
    if (!renameDialog()) return;
    return keymap.bind("escape", () => { if (!renameBusy()) renameDialog.set(null); }, { when: "always", overFocused: true });
  });

  effect(() => {
    if (!newMenuOpen()) return;
    const chat = keymap.bind("c", () => { newMenuOpen.set(false); createChatOpen.set(true); });
    const taskKey = keymap.bind("t", () => { newMenuOpen.set(false); createTaskOpen.set(true); });
    return () => { chat(); taskKey(); };
  });

  const openWikiEntry = (slug: string) => batch(() => {
    wikiTarget.set({ slug });
    activeWikiSlug.set(slug);
    navigate("wiki");
  });

  const paletteGroups = (): PaletteGroup[] => {
    const surfaces: PaletteGroup["entries"] = [];
    const currentTask = activeTask();
    if (isTaskSelected() && currentTask) {
      surfaces.push(
        { id: "new-child", title: "New Child Thread", detail: "Spawn interactive scoped child thread", icon: "chip", open: () => createChildDialog.set({}) },
        { id: "start-review", title: "Start Independent Review", detail: "Fresh-context disposable snapshot review", icon: "shield", open: () => startReviewDialog.set({}) },
        { id: "diff", title: "Open Task Diff View", detail: "Against base · Uncommitted · Checkpoints", icon: "code", open: () => selectTool("diff") },
        { id: "editor", title: "Open Lock-Aware Task Editor", detail: "Edit task checkout files", icon: "file", open: () => selectTool("editor") },
        { id: "task-terminal", title: "Toggle Task Terminal", detail: "Scoped to task checkouts", icon: "terminal", open: () => taskTerminalOpen.update((v) => !v) },
      );
    }
    const workspaceId = artifactWorkspaceId();
    if (workspaceId) {
      surfaces.push(
        { id: "ws-terminal", title: "Open Workspace Terminal", detail: "Persistent PTY at workspace/repos", icon: "terminal", open: () => headerDialog.set("terminal") },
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
            navigate("threads");
            if (workspace.workspaceId !== activeWorkspaceIdRef) void openWorkspace(workspace.workspaceId);
          },
        })),
      },
      { title: "Surfaces", kind: "destination", entries: surfaces },
    ];
    if (isTaskSelected() && currentTask) {
      const threadEntries: PaletteGroup["entries"] = [
        {
          id: `thread:${currentTask.mainConversationId}`,
          title: "Main Thread",
          detail: currentTask.summary.title,
          icon: "bubble",
          open: () => selectTaskConversation(currentTask.mainConversationId),
        },
        ...currentTask.childConversations.map((child) => ({
          id: `thread:${child.conversationId}`,
          title: `Child: ${child.title || "Untitled"}`,
          detail: child.activeAttemptStatus !== "unspecified" ? child.activeAttemptStatus : "idle",
          icon: "chip" as const,
          open: () => selectTaskConversation(child.conversationId),
        })),
        ...currentTask.reviewConversations.map((review) => {
          const sha = primaryReviewShortSha(review.pinnedRefsJson, currentTask.repos);
          return {
            id: `thread:${review.conversationId}`,
            title: review.title || "Independent Review",
            detail: sha ? `Review · ${sha}` : "Independent Review",
            icon: "shield" as const,
            open: () => selectTaskConversation(review.conversationId),
          };
        }),
      ];
      groups.push({ title: "Task Threads & Reviews", kind: "thread", entries: threadEntries });
    }
    groups.push({
      title: "Workspace Conversations",
      kind: "thread",
      entries: sidebarEntries().map((entry) => ({
        id: entry.id,
        title: entry.title,
        detail: entry.kind === "task" ? `Task · ${taskStateToLabel(entry.task.userState)}` : "Workspace Chat",
        icon: entry.kind === "task" ? "chip" : "chat",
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
    headerDialog() === "terminal" || headerDialog() === "switcher" || headerDialog() === "keybindingsHelp"
      ? "blur(3px)"
      : undefined;

  const ConversationSurface = (props: {
    workspaceId: string;
    snapshot: ConversationSnapshotDto;
    task: TaskDto | null;
    sidePane?: boolean;
  }) => {
    const convId = () => props.snapshot?.summary.conversationId ?? "";
    const profileInstances = () => activeProfile()?.providerInstances ?? [];
    const mainTask = () => props.task?.mainConversationId === convId() ? props.task : null;
    const editableTask = () => mainTask()?.summary.cleanupPhase === "active" ? mainTask() : null;
    return (
      <WorkspaceConversation
        snapshot={props.snapshot}
        inboxFocus={inboxFocus()?.item.conversationId === convId() ? inboxFocus() : undefined}
        workspaceId={props.workspaceId}
        onLoadEarlier={() => loadEarlierTimeline(props.workspaceId, convId())}
        onOpenWiki={openWikiEntry}
        onOpenArtifactRevision={(id, rev) => openArtifact(props.workspaceId, id, rev, undefined, convId())}
        sidePane={props.sidePane}
        instances={profileInstances()}
        selection={props.snapshot ? currentSelectionForConversation(props.snapshot) : defaultSelectionForInstances(profileInstances())}
        executionOptions={executionOptionsByConv()[convId()]}
        onExecutionOptionsChange={(next) =>
          executionOptionsByConv.update((current) => ({ ...current, [convId()]: next }))}
        artifacts={workspaceArtifacts()?.entries ?? []}
        onLoadMentionFiles={async (query = "") => {
          const ws = activeWorkspace();
          if (!ws) return { files: [], truncated: false };
          const taskId = props.snapshot?.summary.taskId || "";
          const scope = taskId ? "task_repo" : "workspace_root";
          const results: string[] = [];
          let anyTruncated = false;
          const trimmedQuery = query.trim();
          for (const repo of ws.repos.filter((r) => !r.removedAtMs)) {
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
                scope,
                taskId,
                repo.workspaceRepoId,
                "",
                5000,
                repoQuery,
              );
              if (res.truncated) {
                anyTruncated = true;
              }
              for (const entry of res.entries) {
                if (!entry.isDir) {
                  results.push(`${repo.repoName}/${entry.relPath}`);
                }
              }
            } catch {
              // Ignore repo listing errors during autocomplete.
            }
          }
          return { files: results, truncated: anyTruncated };
        }}
        onOpenProviderLogin={() => {
          const ws = activeWorkspace();
          const snap = props.snapshot;
          if (!ws || !snap) return;
          const sel = currentSelectionForConversation(snap);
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
        compact={compact()}
        streamingText={streamingByConv()[convId()] ?? ""}
        toolActivity={toolActivityByConv()[convId()] ?? ""}
        actionBusy={actionBusy()}
        actionError={actionError()}
        taskRepos={props.task?.repos}
        taskDescription={mainTask()?.description}
        onSaveTaskDescription={editableTask() ? (value) => saveTaskDescription(props.workspaceId, editableTask()!.summary.taskId, value) : undefined}
        onStartTask={editableTask() && editableTask()?.summary.userState !== "done" && props.snapshot.workRequests.length === 0
          ? () => void startTask(props.workspaceId, editableTask()!.summary.taskId, props.snapshot)
          : undefined}
        childConversations={props.task?.childConversations}
        reviewConversations={props.task?.reviewConversations}
        driftDisclosures={props.task ? taskDriftById()[props.task.summary.taskId] : undefined}
        onDraft={(value) => drafts.update((prev) => ({ ...prev, [convId()]: value }))}
        onSubmit={(text) => void sendMessage(text)}
        onCompact={() => compact.update((v) => !v)}
        onSelectionChange={(sel) => modelSelections.update((prev) => ({ ...prev, [convId()]: sel }))}
        onCancelAttempt={(attId) => void cancelAttempt(attId)}
        onRetryRequest={(reqId) => void retryRequest(reqId)}
        onResolveUncertain={(attId, res) => void resolveUncertain(attId, res)}
        onAnswerRequest={(reqId, dec, ans) => void answerRequest(reqId, dec, ans)}
        onCreateTaskFromDraft={(draft) => createTaskFromDraft(props.workspaceId, convId(), draft)}
        onOpenDraftTask={(taskId) => openDraftTask(props.workspaceId, taskId)}
        onRetryCheckouts={props.task ? () => void retryTaskCheckouts() : undefined}
        onBackToMain={
          props.task && props.snapshot.summary.kind !== "task_main"
            ? () => selectTaskConversation(props.task!.mainConversationId)
            : undefined
        }
        onOpenThread={props.task ? (targetId) => selectTaskConversation(targetId) : undefined}
        onOpenCheckpointDiff={props.task ? (attemptId, repoName) => {
          if (props.sidePane) returnToArtifactConversation(true);
          openCheckpointDiff(attemptId, repoName);
        } : undefined}
        onStartReview={
          props.task
            ? (targetRepos) => startReviewDialog.set({ targetRepos })
            : undefined
        }
        onAddressReviewInMain={props.task ? (req) => void addressReviewInMain(req) : undefined}
        onNewChildWithOtherProvider={
          props.task && profileInstances().length > 1
            ? () =>
                createChildDialog.set({
                  preferAlternateProviderId: props.snapshot.summary.providerInstanceId || undefined,
                })
            : undefined
        }
      />
    );
  };

  const ArtifactThread = () => {
    const origin = () => artifactOrigin()!;
    const chat = () => origin().kind === "workspace_chat";
    const conversationId = () => chat() ? origin().conversationId : activeTaskThreadId() || origin().conversationId;
    const threads = computed(() => {
      const task = artifactTask();
      return task ? [
        { id: task.mainConversationId, label: "Main" },
        ...task.childConversations.map((conversation) => ({ id: conversation.conversationId, label: conversationTitle(conversation) })),
        ...task.reviewConversations.map((conversation) => ({ id: conversation.conversationId, label: conversationTitle(conversation) })),
      ] : [];
    });
    const selected = () => threads().find(({ id }) => id === conversationId());
    const ready = () => activeConversationId() === conversationId()
      && (chat() || activeSnapshot()?.summary.taskId === artifactTask()?.summary.taskId);

    return (
      <View
        accessibilityLabel={chat() ? "Artifact Workspace Chat" : "Artifact task thread"}
        class="min-h-0 shrink-0 border-l border-[#26262d] bg-[#0f0f13]"
        style={{ width: Math.min(420, Math.max(260, Math.round(windowSize().width * 0.29))) }}
      >
        <View class="h-10 shrink-0 flex-row items-center border-b border-[#26262d] px-2.5">
          {chat() ? (
            <Text class="min-w-0 flex-1 line-clamp-1 text-[12px] font-semibold text-[#dedee7]">{conversationTitle(origin())}</Text>
          ) : <MenuButton
            accessibilityLabel="Choose task thread"
            class={`${toolbarButtonClass} min-w-0 flex-1 justify-start`}
            disabled={threads().length < 2}
            items={threads().map((thread) => ({ ...thread, checked: thread.id === conversationId() }))}
            onSelect={({ id }) => selectTaskConversation(id)}
          >
            <Icon name="bubble" size={12} />
            <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] font-semibold text-[#dedee7]">{selected()?.label ?? conversationTitle(origin())}</Text>
            {threads().length > 1 && <Icon name="chevron" size={10} />}
          </MenuButton>}
        </View>
        {ready() ? (
          <>
            {chat() && <WorkspaceChatStatusBar drift={chatDrift()} />}
            <ConversationSurface workspaceId={artifactWorkspaceId()} snapshot={activeSnapshot()!} task={artifactTask()} sidePane />
          </>
        ) : (
          <Text class="px-3 py-3 text-[12px] text-[#9696a3]">
            {actionError() || "Loading conversation…"}
          </Text>
        )}
      </View>
    );
  };

  const WorkspaceSidebarHeader = () => (
    <WorkspaceSwitcher
      workspace={activeWorkspace()?.summary ?? null}
      workspaces={workspaces()}
      profiles={profiles()}
      onSelect={(id) => void openWorkspace(id)}
      onNew={() => createWorkspaceOpen.set(true)}
    />
  );

  const ThreadsNewMenu = () => (
    <Menu
      placement="bottom"
      align="end"
      open={newMenuOpen()}
      onOpenChange={({ open }) => newMenuOpen.set(open)}
      offset={6}
      popupClass={`${workspaceSurfaceClass} w-[256px] gap-1 rounded-xl p-1.5 shadow-xl`}
      trigger={
        <View
          role="button"
          accessibilityLabel="New conversation"
          class="h-[29px] w-[29px] shrink-0 items-center justify-center rounded-lg border border-[#2c2c35] bg-[#16161c] hover:border-[#3c3c48] hover:bg-[#1f1f28]"
        >
          <Icon name="plus" size={14} color="#dcdce6" />
        </View>
      }
    >
      <MenuItem
        accessibilityLabel="New Task"
        class="flex-row items-center gap-2.5 rounded-lg p-2 focus:bg-[#27272e] hover:bg-[#27272e]"
        onSelect={() => { newMenuOpen.set(false); createTaskOpen.set(true); }}
      >
        <View class="h-6 w-6 shrink-0 items-center justify-center rounded-lg border border-[#225742] bg-[#112a20]">
          <Icon name="checkCircle" color="#44c797" size={13} />
        </View>
        <View class="min-w-0 flex-1 gap-0.5">
          <Text class="text-xs font-semibold text-[#ededf1]">New Task</Text>
          <Text class="text-[10.5px] leading-[14px] text-[#9696a1]">Isolated git worktrees</Text>
        </View>
        <Text class={shortcutClass}>T</Text>
      </MenuItem>
      <MenuItem
        accessibilityLabel="New Chat"
        class="flex-row items-center gap-2.5 rounded-lg p-2 focus:bg-[#27272e] hover:bg-[#27272e]"
        onSelect={() => { newMenuOpen.set(false); createChatOpen.set(true); }}
      >
        <View class="h-6 w-6 shrink-0 items-center justify-center rounded-lg border border-[#264470] bg-[#121f35]">
          <Icon name="bubble" color="#7ea9f4" size={13} />
        </View>
        <View class="min-w-0 flex-1 gap-0.5">
          <Text class="text-xs font-semibold text-[#ededf1]">New Chat</Text>
          <Text class="text-[10.5px] leading-[14px] text-[#9696a1]">Read-only workspace Q&amp;A</Text>
        </View>
        <Text class={shortcutClass}>C</Text>
      </MenuItem>
    </Menu>
  );

  const WorkspaceSidebarFooter = () => (
    <View class="shrink-0 border-t border-[#242428] bg-[#111115] px-2 py-1.5">
      <View class="flex-row items-center justify-around">
        <IconButton
          buttonRef={hintRef({ id: "footer:threads", label: "Threads", onActivate: () => navigate("threads") })}
          label="Threads"
          icon="bubble"
          size={14}
          selected={page() === "threads"}
          onPress={() => navigate("threads")}
        />
        <IconButton
          buttonRef={hintRef({ id: "footer:repos", label: "Repositories", onActivate: () => navigate("repositories") })}
          label="Workspace Repositories"
          icon="folder"
          size={14}
          selected={page() === "repositories"}
          onPress={() => navigate("repositories")}
        />
        {activeWorkspace() && (
          <IconButton
            buttonRef={hintRef({ id: "footer:artifacts", label: "Artifacts", onActivate: () => navigate("artifacts") })}
            label="Workspace Artifacts"
            icon="layers"
            size={14}
            selected={page() === "artifacts"}
            onPress={() => navigate("artifacts")}
          />
        )}
        {activeWorkspace() && (
          <IconButton
            buttonRef={hintRef({ id: "footer:prs", label: "Pull Requests", onActivate: () => navigate("pull-requests") })}
            label="Pull Requests"
            icon="branch"
            size={14}
            selected={page() === "pull-requests"}
            onPress={() => navigate("pull-requests")}
          />
        )}
        <IconButton
          buttonRef={hintRef({ id: "footer:ws-settings", label: "Workspace Settings", onActivate: () => navigate("workspace-settings") })}
          label="Workspace Settings"
          icon="settings"
          size={14}
          selected={page() === "workspace-settings"}
          onPress={() => navigate("workspace-settings")}
        />
      </View>
    </View>
  );

  return (
    <View
      ref={(node) => registerNormalFocusSink(node)}
      focusable
      class="min-h-0 flex-1 bg-[#0b0b0d]"
    >
      <View
        class="relative shrink-0 flex-row items-center border-b border-[#222228] bg-[#141418]"
        desktop={{ windowDrag: true }}
        style={{ height: titleBar().height || 34, paddingLeft: titleBar().left + 8, paddingRight: titleBar().right + 8, filter: headerDialogBlur() }}
      >
        {usesSidebar() && (
          <IconButton
            buttonRef={hintRef({ id: "header:sidebar-toggle", label: "Toggle sidebar", onActivate: () => sidebarOverride.set(!sidebarOpen()) })}
            label={sidebarOpen() ? "Hide sidebar" : "Show sidebar"}
            icon="panelLeft"
            size={14}
            class="h-6 w-6"
            onPress={() => sidebarOverride.set(!sidebarOpen())}
          />
        )}
        {windowSize().width >= 720 && (
          <View class="pointer-events-none absolute inset-0 flex-row items-center justify-center gap-2">
            <Text class="text-[12px] font-semibold text-[#aaaab4]">Devcroft Next</Text>
            {connection()?.devMode && (
              <View class="rounded border border-[#5f471c] bg-[#2a1f0b] px-1.5 py-0.5">
                <Text class="text-[9px] font-semibold tracking-wider text-[#f5c86b]">DEV</Text>
              </View>
            )}
          </View>
        )}
        <View class="flex-1" />
        <View desktop={{ windowDrag: false }} class="shrink-0 flex-row items-center gap-1.5">
          <ModeStatusPill
            onPress={() => batch(() => {
              settingsSection.set("Keybindings");
              navigate("settings");
            })}
          />
          <Button
            ref={hintRef({ id: "header:terminal", label: "Workspace Terminal", onActivate: () => toggleHeaderDialog("terminal") })}
            accessibilityLabel="Open terminal"
            accessibilityHint={keymap.label(terminalShortcut)}
            class={`${toolbarButtonClass} w-6 px-0`}
            selected={headerDialog() === "terminal"}
            onPress={() => toggleHeaderDialog("terminal")}
          >
            <Icon name="terminal" size={13} />
          </Button>
          <Button
            ref={hintRef({ id: "header:palette", label: "Command Palette", onActivate: () => toggleHeaderDialog("switcher") })}
            accessibilityLabel="Command Palette"
            selected={headerDialog() === "switcher"}
            onPress={() => toggleHeaderDialog("switcher")}
            class={toolbarButtonClass}
          >
            <Icon name="command" size={12} />
            <Text class="text-[11px] font-medium text-[#c6c6d0]">{keymap.label(commandPaletteShortcut)}</Text>
          </Button>
          {connection() && (
            <WorkspaceInbox
              store={inbox}
              agentStore={agentActivity}
              currentWorkspaceId={() => activeWorkspace()?.summary.workspaceId ?? ""}
              workspaceName={workspaceName}
              workspaceProfileName={workspaceProfileName}
              notifications={props.notifications}
              open={headerDialog() === "inbox"}
              onOpenChange={(open) => open ? headerDialog.set("inbox") : closeHeaderDialog("inbox")}
              onOpenAgent={openAgentConversation}
              onStopAgent={(session) => ThreadHost.cancelAttempt(nextCommandId("cancel"), session.workspaceId, "", session.attemptId)}
            />
          )}
        </View>
      </View>

      {() => connection()?.hostUpdateAvailable && !hostUpdateDismissed() && !connectionError() ? (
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

      {() => connectionError() ? (
        <View class="min-h-0 flex-1 items-center justify-center p-6">
          <View class="w-full max-w-[460px] gap-3 rounded-2xl border border-[#3a2a2d] bg-[#141418] p-5">
            <Text class="text-[15px] font-semibold text-[#f3f3f7]">Unable to connect to Devcroft Next Host</Text>
            <Text role="alert" class="text-[12px] leading-[18px] text-[#f09a9e]">{connectionError()}</Text>
            <View class="flex-row flex-wrap items-center gap-2">
              <Button
                accessibilityLabel="Retry host connection"
                disabled={hostRestartPending()}
                onPress={() => void connectToHost()}
                class="h-8 items-center justify-center self-start rounded-lg bg-[#ededf2] px-3.5 hover:bg-white"
              >
                <Text class="text-[12px] font-semibold text-[#141419]">Retry Connection</Text>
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
          <Text class="text-xs text-[#9b9ba9]">Connecting to Devcroft Next Host…</Text>
        </View>
      ) : (
        <View class="relative min-h-0 flex-1 flex-row" style={{ filter: headerDialogBlur() }}>
          <View class="z-20 w-[44px] shrink-0 items-center gap-1.5 border-r border-[#1f1f24] bg-[#0c0c0f] pb-2 pt-1.5">
            {globalDestinations.map(({ id, label, icon }) => (
              <View class={id === "settings" ? "mt-auto" : ""}>
                <IconButton label={label} icon={icon} size={16}
                  selected={id === "threads" ? workspacePage() : page() === id} onPress={() => navigate(id)} />
              </View>
            ))}
          </View>

          {() => sidebarOpen() && !prSurface() && !sidebarDocked() && (
            <View
              ref={(node) => { sidebarContainerRef = node; }}
              focusable
              onFocusIn={() => setActivePane(page() === "settings" || page() === "workspace-settings" ? "settings-nav" : "sidebar")}
              class="absolute bottom-0 left-[44px] top-10 z-10 shrink-0 border-r border-[#1f1f24] bg-[#0f0f12] shadow-2xl"
              style={{ width: appSidebarWidth() }}
            >
              {page() === "settings" ? (
                <View class="flex-row items-center gap-2 px-3 py-3">
                  <Icon name="settings" size={14} color="#7aa2f7" />
                  <Text class="text-[13px] font-semibold text-[#efeff2]">Settings</Text>
                </View>
              ) : (
                <WorkspaceSidebarHeader />
              )}
              {page() !== "pull-requests" && <View class="border-b border-[#1f1f24] px-2.5 pb-2.5">
                <View class="flex-row items-center gap-1.5">
                  <View class="h-[29px] min-w-0 flex-1 flex-row items-center gap-1.5 rounded-lg border border-[#24242b] bg-[#0a0a0c] px-2">
                    <Icon name="search" size={13} />
                    <Input
                      ref={(node) => { searchInput = node; if (focusSearchOnMount) { focusSearchOnMount = false; node.focus(); } }}
                      class="h-full min-w-0 flex-1 text-[12px] text-[#e9e9ee] placeholder:text-[#858591]"
                      accessibilityLabel={page() === "threads" ? "Search conversations" : page() === "repositories" ? "Filter files" : `Search ${page()}`}
                      placeholder={page() === "repositories" ? "Filter files…" : "Search…"}
                      autoCorrect={false}
                      value={query()}
                      onChange={({ value }) => query.set(value)}
                    />
                    {query() ? (
                      <IconButton label="Clear search" icon="close" size={11} class="h-5 w-5" onPress={() => query.set("")} />
                    ) : (
                      <Text class={shortcutClass}>{navigationPreset() === "neovim" ? "/" : keymap.label("mod+f")}</Text>
                    )}
                  </View>
                  {page() === "threads" && activeWorkspace() && <ThreadsNewMenu />}
                </View>
                {page() === "threads" && (() => {
                  const allEntries = sidebarEntries();
                  const taskCount = allEntries.filter((e) => e.kind === "task").length;
                  const chatCount = allEntries.filter((e) => e.kind === "chat").length;
                  const tabs = [
                    { id: "all", label: "All", count: allEntries.length },
                    { id: "tasks", label: "Tasks", count: taskCount },
                    { id: "chats", label: "Chats", count: chatCount },
                  ] as const;
                  return (
                    <View class="mt-2 flex-row items-center gap-1">
                      {tabs.map((tab) => {
                        const active = sidebarTab() === tab.id;
                        return (
                          <Button
                            accessibilityLabel={`Filter conversations: ${tab.label}`}
                            selected={active}
                            onPress={() => sidebarTab.set(tab.id)}
                            class="h-6 flex-1 flex-row items-center justify-center gap-1 rounded-md border border-transparent hover:bg-[#17171e] selected:border-[#2a2a34] selected:bg-[#191920]"
                          >
                            <Text class={`text-[11px] ${active ? "font-semibold text-[#f0f0f5]" : "text-[#8e8e9c]"}`}>
                              {tab.label}
                            </Text>
                            <Text class={`font-mono text-[10px] ${active ? "text-[#a6a6b4]" : "text-[#636370]"}`}>
                              {tab.count}
                            </Text>
                          </Button>
                        );
                      })}
                    </View>
                  );
                })()}
              </View>}
              <View ref={(node) => { sidebarScrollClipRef = node; }} class="min-h-0 flex-1">
              <Scroll class="min-h-0 flex-1" scrollbar={false} contentClass="gap-1.5 px-2 py-2" onScroll={invalidateHintsOnScroll}>
                {() => {
                  if (page() === "settings" || page() === "workspace-settings") {
                    return filteredSettingsSections().map(({ id, subtitle, icon }) => {
                      const active = () => settingsSection() === id;
                      const cursor = () => isPaneFocused("settings-nav") && active();
                      return (
                        <Button
                          ref={hintRef(
                            {
                              id: `settings-nav:${id}`,
                              label: id,
                              paneId: "settings-nav",
                              priority: 10,
                              clipRef: () => sidebarScrollClipRef,
                              onActivate: () => { settingsSection.set(id); sidebarOverride.set(false); },
                            },
                            bindMapRef(settingsNavRowRefs, id),
                          )}
                          accessibilityLabel={id}
                          class={`${sidebarRowBase} flex-row items-start gap-2 ${sidebarRowTone(active(), cursor())}`}
                          selected={active()}
                          onPress={() => { settingsSection.set(id); sidebarOverride.set(false); }}
                        >
                          <View class="pt-0.5"><Icon name={icon} size={13} color={active() ? "#7aa2f7" : "#7c7c8a"} /></View>
                          <View class="min-w-0 flex-1 gap-0.5">
                            <Text class={`text-[12px] font-semibold ${active() ? "text-[#f0f0f5]" : "text-[#c8c8d2]"}`}>{id}</Text>
                            <Text class="line-clamp-1 text-[10.5px] text-[#757584]">{subtitle}</Text>
                          </View>
                        </Button>
                      );
                    });
                  }
                  if (page() === "artifacts") {
                    const list = workspaceArtifacts();
                    const entries = filteredSidebarArtifacts();
                    return (
                      <>
                        {!!artifactListError() && (
                          <View class="gap-2 p-2.5">
                            <Text role="alert" class="text-[12px] text-[#f2a8ac]">Could not load artifacts. {artifactListError()}</Text>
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
                              ref={hintRef(
                                {
                                  id: `sidebar-artifact:${artifact.artifactId}`,
                                  label: artifact.title,
                                  paneId: "sidebar",
                                  priority: 10,
                                  clipRef: () => sidebarScrollClipRef,
                                  onActivate: () => { openArtifact(list!.workspaceId, artifact.artifactId, artifact.latestRev); sidebarOverride.set(false); },
                                  getYankText: () => artifact.artifactId,
                                },
                                bindMapRef(artifactRowRefs, artifact.artifactId),
                              )}
                              accessibilityLabel={artifact.title}
                              class={`${sidebarRowBase} flex-row items-start gap-2 ${sidebarRowTone(selected(), cursor())}`}
                              selected={selected()}
                              onPress={() => { openArtifact(list!.workspaceId, artifact.artifactId, artifact.latestRev); sidebarOverride.set(false); }}
                            >
                              <View class="pt-0.5"><Icon name="layers" size={13} color="#7ea9f4" /></View>
                              <View class="min-w-0 flex-1 gap-0.5">
                                <Text class="line-clamp-1 text-[12px] font-semibold text-[#e7e7ed]">{artifact.title}</Text>
                                <Text class="text-[11px] text-[#9696a3]">{artifactFormat(artifact.mimeType)} · Revision {artifact.latestRev}</Text>
                              </View>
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
                  }
                  const items = filteredSidebarEntries();
                  const readySet = readyEntryIds();
                  return items.length > 0 ? (
                    items.map((entry) => (
                      <SidebarConversationRow
                        entry={entry}
                        selected={selectedEntry()?.id === entry.id}
                        cursor={isPaneFocused("sidebar") && effectiveSidebarCursorId() === entry.id}
                        ready={readySet.has(entry.id)}
                        rowRef={bindMapRef(sidebarRowRefs, entry.id)}
                        clipRef={() => sidebarScrollClipRef}
                        onPress={() => chooseEntry(entry)}
                      />
                    ))
                  ) : (
                    <Text class="px-2 py-2 text-xs text-[#9696a1]">
                      {query() ? "No matching conversations." : "No tasks or chats yet."}
                    </Text>
                  );
                }}
              </Scroll>
              </View>
              {page() !== "settings" && <WorkspaceSidebarFooter />}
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
              visible={sidebarOpen() && !prSurface() && sidebarDocked()}
              onResize={({ size }) => setAppSidebarWidth(size)}
              class="min-h-0 border-r border-transparent bg-[#0f0f12]"
              style={paneBorderStyle(page() === "settings" || page() === "workspace-settings" ? "settings-nav" : "sidebar")}
            >
              {() => sidebarOpen() && !prSurface() && sidebarDocked() && (
                <View
                  ref={(node) => { sidebarContainerRef = node; }}
                  focusable
                  class="min-h-0 flex-1"
                  onFocusIn={() => setActivePane(page() === "settings" || page() === "workspace-settings" ? "settings-nav" : "sidebar")}
                >
              {page() === "settings" ? (
                <View class="flex-row items-center gap-2 px-3 py-3">
                  <Icon name="settings" size={14} color="#7aa2f7" />
                  <Text class="text-[13px] font-semibold text-[#efeff2]">Settings</Text>
                </View>
              ) : (
                <WorkspaceSidebarHeader />
              )}

              {page() !== "pull-requests" && <View class="border-b border-[#1f1f24] px-2.5 pb-2.5">
                <View class="flex-row items-center gap-1.5">
                  <View class="h-[29px] min-w-0 flex-1 flex-row items-center gap-1.5 rounded-lg border border-[#24242b] bg-[#0a0a0c] px-2">
                    <Icon name="search" size={13} />
                    <Input
                      ref={(node) => { searchInput = node; if (focusSearchOnMount) { focusSearchOnMount = false; node.focus(); } }}
                      class="h-full min-w-0 flex-1 text-[12px] text-[#e9e9ee] placeholder:text-[#858591]"
                      accessibilityLabel={page() === "threads" ? "Search conversations" : page() === "repositories" ? "Filter files" : `Search ${page()}`}
                      placeholder={page() === "repositories" ? "Filter files…" : "Search…"}
                      autoCorrect={false}
                      value={query()}
                      onChange={({ value }) => query.set(value)}
                    />
                    {query() ? (
                      <IconButton label="Clear search" icon="close" size={11} class="h-5 w-5" onPress={() => query.set("")} />
                    ) : (
                      <Text class={shortcutClass}>{navigationPreset() === "neovim" ? "/" : keymap.label("mod+f")}</Text>
                    )}
                  </View>
                  {page() === "threads" && activeWorkspace() && <ThreadsNewMenu />}
                </View>
                {page() === "threads" && (() => {
                  const allEntries = sidebarEntries();
                  const taskCount = allEntries.filter((e) => e.kind === "task").length;
                  const chatCount = allEntries.filter((e) => e.kind === "chat").length;
                  const tabs = [
                    { id: "all", label: "All", count: allEntries.length },
                    { id: "tasks", label: "Tasks", count: taskCount },
                    { id: "chats", label: "Chats", count: chatCount },
                  ] as const;
                  return (
                    <View class="mt-2 flex-row items-center gap-1">
                      {tabs.map((tab) => {
                        const active = sidebarTab() === tab.id;
                        return (
                          <Button
                            accessibilityLabel={`Filter conversations: ${tab.label}`}
                            selected={active}
                            onPress={() => sidebarTab.set(tab.id)}
                            class="h-6 flex-1 flex-row items-center justify-center gap-1 rounded-md border border-transparent hover:bg-[#17171e] selected:border-[#2a2a34] selected:bg-[#191920]"
                          >
                            <Text class={`text-[11px] ${active ? "font-semibold text-[#f0f0f5]" : "text-[#8e8e9c]"}`}>
                              {tab.label}
                            </Text>
                            <Text class={`font-mono text-[10px] ${active ? "text-[#a6a6b4]" : "text-[#636370]"}`}>
                              {tab.count}
                            </Text>
                          </Button>
                        );
                      })}
                    </View>
                  );
                })()}
              </View>}

              {() => {
                if (page() === "repositories" && activeWorkspace()) {
                  const ws = activeWorkspace()!;
                  const wsId = ws.summary.workspaceId;
                  const currentRepoSelection = selectedRepoId();
                  const hasSelection = currentRepoSelection !== null;
                  const repo = selectedWorkspaceRepo();
                  const targetRepoId = repo?.workspaceRepoId ?? "";
                  const rKey = repoKeyFor("workspace_root", wsId, "", targetRepoId);
                  const fileListState = hasSelection ? editorStore.fileListsByRepo()[rKey] : undefined;
                  const openTabs = hasSelection ? (editorStore.openTabsByRepo()[rKey] ?? []) : [];
                  const savedTab = hasSelection ? editorStore.activeTabByRepo()[rKey] : undefined;
                  const activeFilePath = savedTab && openTabs.includes(savedTab) ? savedTab : (openTabs[0] ?? "");
                  const fileCount = (fileListState?.entries ?? []).filter((e) => !e.isDir).length;
                  const refreshCurrentFiles = () => {
                    if (hasSelection) void editorStore.loadFiles("workspace_root", wsId, "", targetRepoId);
                  };
                  const syncAllRepos = async () => {
                    if (refreshingRepos()) return;
                    repoPickerOpen.set(false);
                    refreshingRepos.set(true);
                    try {
                      const updated = await WorkspaceHost.refreshRepoIndex(nextCommandId("refresh-index"), wsId);
                      activeWorkspace.set(updated);
                      if (hasSelection) void editorStore.loadFiles("workspace_root", wsId, "", targetRepoId);
                    } finally {
                      refreshingRepos.set(false);
                    }
                  };
                  return (
                    <View class="min-h-0 flex-1">
                      <View class="shrink-0 flex-row items-center gap-1.5 border-b border-[#1f1f24] px-2.5 py-2">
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
                                class="h-7 flex-row items-center gap-1.5 rounded-lg border border-[#2a2a33] bg-[#0d0d11] px-2 hover:bg-[#17171f]"
                              >
                                <Icon name={!hasSelection ? "grid" : repo ? "folder" : "layers"} size={12} color={hasSelection ? "#7aa2f7" : "#7c7c8a"} />
                                <Text class={`min-w-0 flex-1 line-clamp-1 font-mono text-[11.5px] font-medium ${hasSelection ? "text-[#ececf2]" : "text-[#9b9ba9]"}`}>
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
                              <Text class="text-[10px] font-semibold uppercase tracking-wide text-[#7c7c8a]">
                                Repositories
                              </Text>
                              <Text class="font-mono text-[10px] text-[#666674]">{activeRepos().length}</Text>
                            </View>
                            {activeRepos().map((item) => {
                              const isSelected = currentRepoSelection === item.workspaceRepoId;
                              return (
                                <MenuItem
                                  accessibilityLabel={item.repoName}
                                  class="flex-row items-center gap-2 rounded-lg px-2 py-1.5 focus:bg-[#24242d] hover:bg-[#24242d]"
                                  onSelect={() => selectWorkspaceRepo(item.workspaceRepoId)}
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
                            class="h-7 w-7"
                            onPress={refreshCurrentFiles}
                          />
                        )}
                      </View>

                      {hasSelection ? (
                        <>
                          <View class="shrink-0 flex-row items-center justify-between px-3 pb-1 pt-2">
                            <View class="flex-row items-center gap-1.5">
                              <Text class="text-[10px] font-semibold uppercase tracking-[0.6px] text-[#6d6d7b]">Explorer</Text>
                              <Text class="font-mono text-[10px] text-[#5e5e6c]">
                                {fileListState?.loading ? "…" : fileCount}
                              </Text>
                            </View>
                            {repo && (
                              <View class="flex-row items-center gap-1">
                                <Icon name="branch" size={10} color="#6d6d7b" />
                                <Text class="font-mono text-[10px] text-[#757584]">{repo.defaultBranch || "main"}</Text>
                              </View>
                            )}
                          </View>

                          <EditorFileList
                            state={fileListState}
                            expansion={repoFolderExpansion}
                            repository
                            filter={query()}
                            activePath={activeFilePath}
                            isDirty={(path) => {
                              const buffer = editorStore.buffers()[bufferKeyFor("workspace_root", wsId, "", targetRepoId, path)];
                              return !!buffer && buffer.content !== buffer.savedContent;
                            }}
                            onOpen={(path) => {
                              editorStore.openFile("workspace_root", wsId, "", targetRepoId, path);
                              if (!sidebarDocked()) sidebarOverride.set(false);
                            }}
                          />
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
                }
                return (
              <View ref={(node) => { sidebarScrollClipRef = node; }} class="min-h-0 flex-1">
              <Scroll class="min-h-0 flex-1" scrollbar={false} contentClass="gap-1.5 px-2 py-2" onScroll={invalidateHintsOnScroll}>
                {() => {
                  if (page() === "settings" || page() === "workspace-settings") {
                    return filteredSettingsSections().map(({ id, subtitle, icon }) => {
                      const active = () => settingsSection() === id;
                      const cursor = () => isPaneFocused("settings-nav") && active();
                      return (
                        <Button
                          ref={hintRef(
                            {
                              id: `settings-nav:${id}`,
                              label: id,
                              paneId: "settings-nav",
                              priority: 10,
                              clipRef: () => sidebarScrollClipRef,
                              onActivate: () => { settingsSection.set(id); if (!sidebarDocked()) sidebarOverride.set(false); },
                            },
                            bindMapRef(settingsNavRowRefs, id),
                          )}
                          accessibilityLabel={id}
                          class={`${sidebarRowBase} flex-row items-start gap-2 ${sidebarRowTone(active(), cursor())}`}
                          selected={active()}
                          onPress={() => { settingsSection.set(id); if (!sidebarDocked()) sidebarOverride.set(false); }}
                        >
                          <View class="pt-0.5"><Icon name={icon} size={13} color={active() ? "#7aa2f7" : "#7c7c8a"} /></View>
                          <View class="min-w-0 flex-1 gap-0.5">
                            <Text class={`text-[12px] font-semibold ${active() ? "text-[#f0f0f5]" : "text-[#c8c8d2]"}`}>{id}</Text>
                            <Text class="line-clamp-1 text-[10.5px] text-[#757584]">{subtitle}</Text>
                          </View>
                        </Button>
                      );
                    });
                  }
                  if (page() === "artifacts") {
                    const list = workspaceArtifacts();
                    const entries = filteredSidebarArtifacts();
                    return (
                      <>
                        {!!artifactListError() && (
                          <View class="gap-2 p-2.5">
                            <Text role="alert" class="text-[12px] text-[#f2a8ac]">Could not load artifacts. {artifactListError()}</Text>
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
                              ref={hintRef(
                                {
                                  id: `sidebar-artifact:${artifact.artifactId}`,
                                  label: artifact.title,
                                  paneId: "sidebar",
                                  priority: 10,
                                  clipRef: () => sidebarScrollClipRef,
                                  onActivate: () => openArtifact(list!.workspaceId, artifact.artifactId, artifact.latestRev),
                                  getYankText: () => artifact.artifactId,
                                },
                                bindMapRef(artifactRowRefs, artifact.artifactId),
                              )}
                              accessibilityLabel={artifact.title}
                              class={`${sidebarRowBase} flex-row items-start gap-2 ${sidebarRowTone(selected(), cursor())}`}
                              selected={selected()}
                              onPress={() => openArtifact(list!.workspaceId, artifact.artifactId, artifact.latestRev)}
                            >
                              <View class="pt-0.5"><Icon name="layers" size={13} color="#7ea9f4" /></View>
                              <View class="min-w-0 flex-1 gap-0.5">
                                <Text class="line-clamp-1 text-[12px] font-semibold text-[#e7e7ed]">{artifact.title}</Text>
                                <Text class="text-[11px] text-[#9696a3]">{artifactFormat(artifact.mimeType)} · Revision {artifact.latestRev}</Text>
                              </View>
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
                  }

                  if (page() === "pull-requests") return null;
                  const wsId = activeWorkspace()?.summary.workspaceId ?? "";
                  const items = filteredSidebarEntries();
                  const readySet = unreadReadyEntryIds();
                  return items.length > 0 ? (
                    items.map((entry) => (
                      <SidebarConversationRow
                        entry={entry}
                        selected={selectedEntry()?.id === entry.id}
                        cursor={isPaneFocused("sidebar") && effectiveSidebarCursorId() === entry.id}
                        ready={readySet.has(entry.id)}
                        rowRef={bindMapRef(sidebarRowRefs, entry.id)}
                        clipRef={() => sidebarScrollClipRef}
                        onPress={() => chooseEntry(entry)}
                        onSecondary={
                          entry.kind === "task"
                            ? () => {
                                if (selectedEntry()?.id !== entry.id) chooseEntry(entry);
                                tool.set("diff");
                                setActivePane("center");
                              }
                            : () => openRenameChat(entry.chat)
                        }
                        onRename={entry.kind === "chat" ? () => openRenameChat(entry.chat) : () => openRenameTask(entry.task)}
                        onArchive={entry.kind === "task" ? () => openTaskCleanup(entry.task, "archive") : undefined}
                        onDelete={
                          entry.kind === "task"
                            ? () => openTaskCleanup(entry.task, "delete")
                            : wsId
                              ? () => cleanupDialog.set({
                                  kind: "chat",
                                  workspaceId: wsId,
                                  id: entry.chat.conversationId,
                                  title: entry.title,
                                })
                              : undefined
                        }
                      />
                    ))
                  ) : (
                    <Text class="px-2 py-2 text-xs text-[#9696a1]">
                      {query() ? "No matching conversations." : "No tasks or chats yet."}
                    </Text>
                  );
                }}
              </Scroll>
              </View>
                );
              }}

              {page() !== "settings" && (
                <WorkspaceSidebarFooter />
              )}
                </View>
              )}
            </ResizablePanel>

            <ResizablePanel minSize={300} class="min-h-0 min-w-0 flex-1">
            <View class={prSurface() ? "hidden" : "h-10 shrink-0 flex-row items-center gap-2 border-b border-[#242428] px-3"}>
              {() => {
                const ws = activeWorkspace();
                if (page() === "artifacts" && ws) {
                  const origin = artifactOrigin();
                  const taskTitle = artifactTaskTitle();
                  return (
                    <View class="min-w-0 flex-1 flex-row items-center gap-2">
                      {origin && (
                        <Button accessibilityLabel={origin.taskId ? "Back to task" : "Back to chat"} class={toolbarButtonClass} onPress={() => returnToArtifactConversation()}>
                          <Icon name="arrowLeft" size={12} />
                          <Text class="text-[11px] text-[#d8d8e1]">Back</Text>
                        </Button>
                      )}
                      <WorkspaceMark initials={workspaceInitials(ws.summary.name)} color={workspaceAccentColor(ws.summary.workspaceId)} />
                      <Text class="min-w-0 shrink line-clamp-1 text-[12px] text-[#8d8d9b]">{ws.summary.name}</Text>
                      {taskTitle && (
                        <>
                          <Text class="text-[12px] text-[#4e4e5a]">/</Text>
                          <Text class="min-w-0 shrink line-clamp-1 text-[12px] text-[#8d8d9b]">{taskTitle}</Text>
                        </>
                      )}
                      {origin && (
                        <>
                          <Text class="text-[12px] text-[#4e4e5a]">/</Text>
                          <Button
                            accessibilityLabel={`${artifactProducerId() ? "Open originating thread" : "Open conversation"}: ${conversationTitle(origin)}`}
                            class="min-w-0 shrink rounded px-1 py-0.5 hover:bg-[#232329] focus-visible:bg-[#292632]"
                            onPress={() => returnToArtifactConversation()}
                          >
                            <Text class="line-clamp-1 text-[12px] text-[#b5c8ed]">{conversationTitle(origin)}</Text>
                          </Button>
                        </>
                      )}
                      <Text class="text-[12px] text-[#4e4e5a]">/</Text>
                      <Text class="text-[12px] font-semibold text-[#efeff4]">Artifacts</Text>
                      {artifactOriginError() && <Text role="alert" class="text-[11px] text-[#f2a8ac]">Originating conversation unavailable</Text>}
                    </View>
                  );
                }
                if (!usesSidebar() || page() === "pull-requests") {
                  const destination = currentGlobalDestination();
                  return (
                    <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
                      <Icon name={destination?.icon ?? "branch"} size={13} color="#7aa2f7" />
                      <Text class="text-[12px] font-semibold text-[#efeff4]">{destination?.label ?? "Pull Requests"}</Text>
                    </View>
                  );
                }
                if (page() === "settings" || page() === "workspace-settings") {
                  return (
                    <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
                      <Icon name="settings" size={13} color="#7aa2f7" />
                      <Text class="text-[12px] text-[#8d8d9b]">
                        {page() === "workspace-settings" && ws ? `${ws.summary.name} Settings` : "Settings"}
                      </Text>
                      <Text class="text-[12px] text-[#4e4e5a]">/</Text>
                      <Text class="text-[12px] font-semibold text-[#efeff4]">{settingsSection()}</Text>
                    </View>
                  );
                }
                if (page() === "repositories" && ws) {
                  const hasSelection = selectedRepoId() !== null;
                  const repo = selectedWorkspaceRepo();
                  return (
                    <View class="min-w-0 flex-1 flex-row items-center gap-2">
                      <WorkspaceMark initials={workspaceInitials(ws.summary.name)} color={workspaceAccentColor(ws.summary.workspaceId)} />
                      <Text class="text-[12px] text-[#8d8d9b]">{ws.summary.name}</Text>
                      <Text class="text-[12px] text-[#4e4e5a]">/</Text>
                      <Text class="text-[12px] font-semibold text-[#efeff4]">
                        {!hasSelection ? "Repositories" : repo ? repo.repoName : "Workspace Root"}
                      </Text>
                      <View class="flex-1" />
                      {hasSelection && (
                        <Button
                          accessibilityLabel={repoDirty() ? "Save repository file" : "Saved"}
                          disabled={!repoDirty()}
                          onPress={() => saveRepoFile?.()}
                          class={`h-6 flex-row items-center gap-1 rounded-md border px-2 ${
                            repoDirty()
                              ? "border-[#355c4c] bg-[#162922] hover:bg-[#1d362c]"
                              : "border-[#27272e] bg-[#151519] opacity-80"
                          }`}
                        >
                          <Icon name="check" size={11} color={repoDirty() ? "#62c99d" : "#6c6c79"} />
                          <Text class={`text-[11px] font-medium ${repoDirty() ? "text-[#74d6af]" : "text-[#7a7a88]"}`}>
                            {repoDirty() ? "Save" : "Saved"}
                          </Text>
                        </Button>
                      )}
                      <Button
                        accessibilityLabel="Open repository terminal"
                        selected={repoTerminalVisible()}
                        onPress={() => {
                          if (hasSelection) repoTerminalOpen.update((open) => !open);
                          else headerDialog.set("terminal");
                        }}
                        class={`${toolbarButtonClass} selected:border-[#355c4c] selected:bg-[#162922]`}
                      >
                        <Icon name="terminal" size={11} color={repoTerminalVisible() ? "#74d6af" : "#9b9ba9"} />
                        <Text class="text-[11px] font-medium text-[#d2d2dc]">Terminal</Text>
                      </Button>
                    </View>
                  );
                }

                const entry = selectedEntry();
                const currentTask = activeTask();
                return (
                  <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
                    {ws && (
                      <WorkspaceMark initials={workspaceInitials(ws.summary.name)} color={workspaceAccentColor(ws.summary.workspaceId)} />
                    )}
                    {ws && entry && (
                      <>
                        <Text class="shrink-0 text-[12px] text-[#848494]">{ws.summary.name}</Text>
                        <Text class="shrink-0 text-[12px] text-[#454550]">/</Text>
                      </>
                    )}
                    {entry?.kind === "chat" ? (
                      <Button
                        accessibilityLabel={`Rename chat ${entry.title}`}
                        onPress={() => openRenameChat(entry.chat)}
                        class="group h-6 min-w-0 shrink flex-row items-center gap-1.5 rounded-md px-1.5 hover:bg-[#1a1a22]"
                      >
                        <Text class="min-w-0 shrink line-clamp-1 text-[12.5px] font-semibold text-[#efeff4]">
                          {entry.title}
                        </Text>
                        <View class="shrink-0 opacity-0 group-hover:opacity-100">
                          <Icon name="edit" size={11} color="#7c7c8a" />
                        </View>
                      </Button>
                    ) : entry?.kind === "task" && entry.task.cleanupPhase === "active" ? (
                      <Button
                        accessibilityLabel={`Rename task ${entry.title}`}
                        onPress={() => openRenameTask(entry.task)}
                        class="group h-6 min-w-0 shrink flex-row items-center gap-1.5 rounded-md px-1.5 hover:bg-[#1a1a22]"
                      >
                        <Text class="min-w-0 shrink line-clamp-1 text-[12.5px] font-semibold text-[#efeff4]">
                          {entry.title}
                        </Text>
                        <View class="shrink-0 opacity-0 group-hover:opacity-100">
                          <Icon name="edit" size={11} color="#7c7c8a" />
                        </View>
                      </Button>
                    ) : (
                      <Text class="min-w-0 shrink line-clamp-1 text-[12.5px] font-semibold text-[#efeff4]">
                        {entry ? entry.title : ws ? ws.summary.name : "Welcome to Devcroft Next"}
                      </Text>
                    )}
                    {entry?.kind === "chat" && (
                      <Text class="shrink-0 rounded-full border border-[#2b3c61] bg-[#141e33] px-2 py-0.5 font-mono text-[10px] text-[#8ab4fb]">
                        read-only
                      </Text>
                    )}
                    {isTaskSelected() && currentTask && (
                      <>
                        <Menu
                          offset={3}
                          popupClass={actionMenuClass}
                          trigger={
                            <View role="button" accessibilityLabel="Task status" class="h-6 shrink-0 flex-row items-center gap-1.5 rounded-full border border-[#2a2a33] bg-[#141418] px-2 hover:bg-[#1c1c22]">
                              <StatusDot color={taskStatusColors[taskStateToLabel(currentTask.summary.userState)]} />
                              {windowSize().width >= 675 && (
                                <Text class="text-[10.5px] font-medium text-[#d2d2dc]">{taskStateToLabel(currentTask.summary.userState)}</Text>
                              )}
                              <Icon name="chevron" size={10} />
                            </View>
                          }
                        >
                          <Text class="px-2 py-1 text-[10px] font-medium uppercase text-[#8e8e9c]">Status</Text>
                          {(["To Do", "In Progress", "Done"] as const).map((status) => {
                            const selected = status === taskStateToLabel(currentTask.summary.userState);
                            return (
                              <MenuItem
                                accessibilityLabel={status}
                                checked={selected}
                                role="menuitemradio"
                                class={`${actionMenuItemClass} ${selected ? "bg-[#1d1d23]" : ""}`}
                                onSelect={() => void updateTaskStatus(status)}
                              >
                                <StatusDot color={taskStatusColors[status]} />
                                <Text class={`flex-1 text-[12px] ${selected ? "text-[#f1f1f5]" : "text-[#aaaab8]"}`}>{status}</Text>
                                {selected && <Icon name="check" size={12} color="#69c7a0" />}
                              </MenuItem>
                            );
                          })}
                          <View class="my-1 h-px bg-[#2a2a31]" />
                          <MenuItem accessibilityLabel="Archive Task…" class={actionMenuItemClass} onSelect={() => openTaskCleanup(currentTask.summary, "archive")}>
                            <Icon name="archive" size={13} color="#a2a2af" />
                            <Text class="text-[12px] text-[#aaaab8]">Archive Task…</Text>
                          </MenuItem>
                          <MenuItem accessibilityLabel="Delete Task…" class={actionMenuItemClass} onSelect={() => openTaskCleanup(currentTask.summary, "delete")}>
                            <Icon name="trash" size={13} color="#ef536b" />
                            <Text class="text-[12px] text-[#ef536b]">Delete Task…</Text>
                          </MenuItem>
                        </Menu>
                        {windowSize().width >= 900 && currentTask.repos.filter((repo) => !!repo.writeLockAttemptId).map((repo) => (
                          <View
                            accessibilityLabel={`Active repo write lock: ${repo.repoName}`}
                            class="h-5 shrink-0 flex-row items-center gap-1 rounded-full border border-[#5e461d] bg-[#241b0d] px-2"
                          >
                            <Icon name="lock" size={9} color="#eba736" />
                            <Text class="font-mono text-[10px] text-[#f3ca78]">{repo.repoName}</Text>
                          </View>
                        ))}
                      </>
                    )}
                  </View>
                );
              }}

              {selectedChatId() && (
                <View class="shrink-0 flex-row items-center gap-1">
                  <Menu
                    align="end"
                    offset={3}
                    popupClass={actionMenuClass}
                    trigger={
                      <View role="button" accessibilityLabel="Chat actions" class="h-7 w-7 items-center justify-center rounded-md hover:bg-[#232329]">
                        <Icon name="more" size={16} />
                      </View>
                    }
                  >
                    <MenuItem
                      accessibilityLabel="Delete Chat…"
                      class={actionMenuItemClass}
                      onSelect={() => {
                        const entry = selectedEntry();
                        const workspaceId = activeWorkspace()?.summary.workspaceId;
                        if (entry?.kind === "chat" && workspaceId) {
                          cleanupDialog.set({ kind: "chat", workspaceId, id: entry.chat.conversationId, title: entry.title });
                        }
                      }}
                    >
                      <Icon name="trash" size={13} color="#ef536b" />
                      <Text class="text-[12px] text-[#ef536b]">Delete Chat…</Text>
                    </MenuItem>
                  </Menu>
                  <IconButton
                    label="Toggle chat inspector"
                    icon="panelRight"
                    class="h-7 w-7"
                    size={15}
                    selected={chatInspectorOpen()}
                    onPress={() => chatInspectorOverride.set(!chatInspectorOpen())}
                  />
                </View>
              )}
              {isTaskSelected() && (
                <View class="shrink-0 flex-row items-center gap-1">
                  {taskSurfaceOpen() && (
                    <Button
                      accessibilityLabel="Back to thread"
                      onPress={() => batch(() => {
                        tool.set(undefined);
                        toolInitialRepoId.set(undefined);
                        diffInitialMode.set(undefined);
                        diffInitialAttemptId.set(undefined);
                      })}
                      class={toolbarButtonClass}
                    >
                      <Icon name="arrowLeft" size={12} />
                      {windowSize().width >= 1000 && <Text class="text-[11px] text-[#c6c6d0]">Thread</Text>}
                    </Button>
                  )}
                  <Button
                    ref={hintRef({ id: "task-toolbar:review", label: "Start Review", paneId: "center", onActivate: () => startReviewDialog.set({}) })}
                    accessibilityLabel="Start Review"
                    onPress={() => startReviewDialog.set({})}
                    class={toolbarButtonClass}
                  >
                    <Icon name="shield" size={11} color="#a78bfa" />
                    {windowSize().width >= 960 && <Text class="text-[11px] font-medium text-[#d4c6fa]">Review</Text>}
                  </Button>
                  {taskTools.map(({ id, title, icon }) => {
                    const selected = id === "terminal" ? taskTerminalOpen() : tool() === id;
                    return (
                      <Button
                        ref={hintRef({ id: `task-toolbar:${id}`, label: title, paneId: "center", onActivate: () => selectTool(id) })}
                        accessibilityLabel={title}
                        selected={selected}
                        onPress={() => selectTool(id)}
                        class={toolbarButtonClass}
                      >
                        <Icon name={icon} size={12} color={selected ? "#8fb4ff" : undefined} />
                        {windowSize().width >= 960 && (
                          <Text class={`text-[11px] font-medium ${selected ? "text-[#f0f2f8]" : "text-[#c6c6d0]"}`}>{title}</Text>
                        )}
                      </Button>
                    );
                  })}
                  <IconButton
                    buttonRef={hintRef({
                      id: "task-toolbar:inspector",
                      label: "Toggle task inspector",
                      onActivate: () => inspectorOverride.set(!inspectorOpen()),
                    })}
                    label="Toggle task inspector"
                    icon="panelRight"
                    class="h-7 w-7"
                    size={15}
                    selected={!taskSurfaceOpen() && inspectorOpen()}
                    onPress={() => inspectorOverride.set(!inspectorOpen())}
                  />
                </View>
              )}
            </View>

            {selectedChatId() && activeSnapshot()?.summary.conversationId === selectedChatId() && (
              <WorkspaceChatStatusBar drift={chatDrift()} />
            )}
            <ResizablePanelGroup
              axis="vertical"
              class="min-h-0 flex-1"
              handleAccessibilityLabel={repoTerminalVisible() ? "Resize repository terminal" : "Resize task terminal"}
              handleClass="bg-[#28282e] group-hover:bg-[#50505c] group-active:bg-[#62a78b]"
              handleThumbClass="h-9 w-[3px] rounded-full bg-[#494953] group-hover:bg-[#848490] group-active:bg-[#79b79e]"
            >
              <ResizablePanel minSize={160} class="relative min-h-0 flex-row">
                {wikiMounted() && (
                  <View class={page() === "wiki" ? "min-h-0 min-w-0 flex-1" : "hidden"}>
                    <WikiView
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
                  if (page() === "settings" || page() === "workspace-settings") {
                    return (
                      <SettingsView
                        section={settingsSection()}
                        dataDir={dataDir()}
                        profiles={profiles()}
                        workspace={activeWorkspace()}
                        onDataDirChanged={(info) => dataDir.set(info)}
                        onProfilesChanged={reloadProfilesAndWorkspaces}
                        onWorkspaceChanged={(ws) => activeWorkspace.set(ws)}
                        onWorkspaceDeleted={async () => {
                          await reloadProfilesAndWorkspaces();
                          page.set("threads");
                        }}
                        onAddPullRequest={() => addPrOpen.set(true)}
                      />
                    );
                  }

                  const destination = page();
                  if (destination === "tools") return <ToolsView />;
                  if (destination === "general-chats") {
                    return (
                      <GeneralChatsView
                        profiles={profiles()}
                        defaultProfileId={activeProfile()?.profileId ?? ""}
                        target={generalChatTarget()}
                        onOpenWiki={openWikiEntry}
                        onOpenProfiles={() => batch(() => {
                          settingsSection.set("Profiles & Providers");
                          navigate("settings");
                        })}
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
                        workspace={activeWorkspace()!}
                        instances={activeProfile()?.providerInstances ?? []}
                        target={prTarget()}
                        width={windowSize().width}
                        sidebarOpen={sidebarOpen()}
                        sidebarHeader={<WorkspaceSidebarHeader />}
                        sidebarFooter={<WorkspaceSidebarFooter />}
                        onSidebarOpen={(open) => sidebarOverride.set(open)}
                        onOpenWiki={openWikiEntry}
                        onOpenArtifactRevision={(id, rev) => {
                          const workspaceId = activeWorkspace()?.summary.workspaceId;
                          if (workspaceId) openArtifact(workspaceId, id, rev);
                        }}
                        onAddPullRequest={() => addPrOpen.set(true)}
                        onSelectedChange={(prId) => activePrId.set(prId)}
                        onOpenWatchRules={() => batch(() => {
                          settingsSection.set("PR Watch Rules");
                          navigate("workspace-settings");
                        })}
                      />
                    );
                  }

                  if (page() === "repositories" && activeWorkspace()) {
                    if (selectedRepoId() === null) {
                      return (
                        <RepositoriesHome
                          workspace={activeWorkspace()!}
                          onSelectRepo={(repoId) => selectWorkspaceRepo(repoId)}
                          onManageRepos={() => {
                            settingsSection.set("Workspace & Repos");
                            navigate("workspace-settings");
                          }}
                        />
                      );
                    }
                    return (
                      <RepositoryView
                        workspaceId={activeWorkspace()!.summary.workspaceId}
                        repo={selectedWorkspaceRepo()}
                        store={editorStore}
                        onDirtyChange={(dirty, save) => { repoDirty.set(dirty); saveRepoFile = save; }}
                      />
                    );
                  }

                  if (page() === "artifacts" && artifactWorkspaceId()) {
                    return (
                      <>
                        {hasArtifactSelection() ? (
                          <ArtifactView
                            workspaceId={artifactWorkspaceId()}
                            selection={selectedArtifact}
                            metadata={selectedArtifactMetadata}
                            historyVersion={artifactVersion}
                            attachesToConversation={() => !!artifactConversationId()}
                            onMetadataLoaded={(metadata) => loadedArtifactMetadata.set(metadata)}
                            onAttach={attachArtifactSelection}
                            onOpenRevision={openArtifact}
                          />
                        ) : (
                          <View class="flex-1 items-center justify-center p-6">
                            <Text class="text-[13px] text-[#9696a3]">Select an artifact to view its contents and history.</Text>
                          </View>
                        )}
                        <If when={artifactConversationOpen()}><ArtifactThread /></If>
                      </>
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

                  if (taskEditorOpen() && activeTask()) {
                    return (
                      <TaskEditor
                        workspaceId={workspaceId}
                        task={activeTask()!}
                        initialRepoId={toolInitialRepoId()}
                        store={editorStore}
                        onBack={() => batch(() => { tool.set(undefined); toolInitialRepoId.set(undefined); })}
                      />
                    );
                  }

                  if (taskDiffOpen() && activeTask()) {
                    return (
                      <TaskDiff
                        workspaceId={workspaceId}
                        task={activeTask()!}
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
                          batch(() => {
                            tool.set(undefined);
                            toolInitialRepoId.set(undefined);
                            diffInitialMode.set(undefined);
                            diffInitialAttemptId.set(undefined);
                          });
                        }}
                        onOpenEditor={(repoId) => selectTool("editor", repoId)}
                        onBack={() => batch(() => {
                          tool.set(undefined);
                          toolInitialRepoId.set(undefined);
                          diffInitialMode.set(undefined);
                          diffInitialAttemptId.set(undefined);
                        })}
                      />
                    );
                  }

                  if (!conversationLoaded()) {
                    return (
                      <View class="min-w-0 flex-1 items-center justify-center gap-3 p-6">
                        <Text class="text-sm text-[#a1a1ad]">
                          Start exploring {activeWorkspace()?.summary.name} or create a task.
                        </Text>
                        <View class="flex-row gap-2">
                          <Button
                            accessibilityLabel="Start New Task"
                            onPress={() => createTaskOpen.set(true)}
                            class="h-8 flex-row items-center gap-1.5 rounded-lg bg-[#ededf2] px-3.5 hover:bg-white"
                          >
                            <Icon name="plus" size={12} color="#141419" />
                            <Text class="text-[12px] font-semibold text-[#141419]">New Task</Text>
                          </Button>
                          <Button
                            accessibilityLabel="Start Workspace Chat"
                            onPress={() => createChatOpen.set(true)}
                            class="h-8 flex-row items-center gap-1.5 rounded-lg border border-[#30303a] bg-[#17171d] px-3 hover:bg-[#22222b]"
                          >
                            <Icon name="bubble" size={12} color="#8ab4fb" />
                            <Text class="text-[12px] font-medium text-[#e4e4ec]">New Workspace Chat</Text>
                          </Button>
                        </View>
                      </View>
                    );
                  }

                  let lastSnap: ConversationSnapshotDto | null = untracked(activeSnapshot);
                  const snap = () => {
                    const current = activeSnapshot();
                    if (current) lastSnap = current;
                    return lastSnap!;
                  };
                  const currentTask = activeTask;
                  const profileInstances = () => activeProfile()?.providerInstances ?? [];
                  const effectiveMainSummary = () =>
                    snap().summary.kind === "task_main"
                      ? snap().summary
                      : taskMainSummary()?.taskId === currentTask()?.summary.taskId
                        ? taskMainSummary()
                        : null;

                  return (
                    <>
                      <View class="min-h-0 min-w-0 flex-1">
                        <ConversationSurface workspaceId={workspaceId} snapshot={snap()} task={currentTask()} />
                      </View>

                      {snap().summary.conversationId === selectedChatId() && chatInspectorOpen() && (
                        <WorkspaceChatInspector
                          artifacts={chatArtifacts()}
                          tasks={chatTasks()}
                          loading={!workspaceArtifacts()}
                          error={artifactListError()}
                          overlay={!inspectorDocked()}
                          onOpenArtifact={(artifact) => openArtifact(workspaceId, artifact.artifactId, artifact.latestRev)}
                          onOpenTask={(taskId) => {
                            const entry = sidebarEntries().find((entry) => entry.id === `task:${taskId}`);
                            if (entry) chooseEntry(entry);
                          }}
                          onClose={() => chatInspectorOverride.set(false)}
                          onRetry={() => artifactVersion.update((n) => n + 1)}
                        />
                      )}
                      {isTaskSelected() && inspectorOpen() && (
                        <WorkspaceInspector
                          workspaceId={workspaceId}
                          task={currentTask()!}
                          activeRepos={activeRepos()}
                          onProjectionChanged={(taskId) => loadTask(workspaceId, taskId)}
                          mainSummary={effectiveMainSummary()}
                          activeConversationId={activeConversationId()}
                          instances={profileInstances()}
                          collapsed={collapsedInspectorSections()}
                          overlay={!inspectorDocked()}
                          onToggleSection={(section) =>
                            collapsedInspectorSections.update((prev) => {
                              const next = new Set(prev);
                              if (!next.delete(section)) next.add(section);
                              return next;
                            })
                          }
                          onSelectConversation={(targetId) => selectTaskConversation(targetId)}
                          onNewChild={() => createChildDialog.set({})}
                          onOpenArtifact={(artifact) => openArtifact(workspaceId, artifact.artifactId, artifact.latestRev, undefined, activeConversationId())}
                          onOpenPullRequest={(pullRequestId) => void openPullRequest(workspaceId, pullRequestId)}
                          onOpenRepoDiff={(repo) => selectTool("diff", repo.workspaceRepoId)}
                          onOpenRepoEditor={(repo) => selectTool("editor", repo.workspaceRepoId)}
                          onStartRepoReview={(repo) => startReviewDialog.set({ targetRepos: [repo.repoName] })}
                          onClose={() => inspectorOverride.set(false)}
                        />
                      )}
                    </>
                  );
                }}
              </ResizablePanel>

              <ResizablePanel
                minSize={112}
                visible={taskTerminalVisible()}
                size={taskTerminalHeight() ?? defaultTerminalHeight()}
                onResize={saveTaskTerminalHeight}
              >
                <TaskTerminal
                  open={taskTerminalVisible()}
                  workspaceId={activeWorkspace()?.summary.workspaceId ?? ""}
                  task={activeTask()}
                  onClose={() => taskTerminalOpen.set(false)}
                />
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
            </ResizablePanel>
          </ResizablePanelGroup>
        </View>
      )}

      <ProviderLoginDialog target={providerLogin()} onClose={() => providerLogin.set(null)} />
      <WorkspaceTerminal
        open={headerDialog() === "terminal"}
        workspace={activeWorkspace()?.summary ?? null}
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
      <WhichKeyHud />
      <HintOverlay />

      {() => {
        const mode = codeSearchMode();
        const ws = activeWorkspace();
        if (!mode || !ws) return null;
        const task = isTaskSelected() ? activeTask() : null;
        const repos = task
          ? task.repos
              .filter((r) => r.checkoutPhase === "ready")
              .map((r) => ({ workspaceRepoId: r.workspaceRepoId, repoName: r.repoName }))
          : ws.repos
              .filter((r) => !r.removedAtMs)
              .map((r) => ({ workspaceRepoId: r.workspaceRepoId, repoName: r.repoName }));
        return (
          <CodeSearchDialog
            mode={mode}
            workspaceId={ws.summary.workspaceId}
            taskId={task?.summary.taskId ?? ""}
            repos={repos}
            onClose={() => codeSearchMode.set(null)}
            onOpenFile={(repoId, relPath) => {
              batch(() => {
                if (task) {
                  toolInitialRepoId.set(repoId);
                  editorStore.setSelectedRepo(
                    scopeIdFor("task_repo", ws.summary.workspaceId, task.summary.taskId),
                    repoId,
                  );
                  editorStore.openFile(
                    "task_repo",
                    ws.summary.workspaceId,
                    task.summary.taskId,
                    repoId,
                    relPath,
                  );
                  page.set("threads");
                  tool.set("editor");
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
      }}

      {() => artifactChatOpen() && (
        <ArtifactChatDialog
          anchor={artifactChatDraft()!.anchor}
          instances={profiles().find((profile) => profile.profileId === artifactChatDraft()?.profileId)?.providerInstances ?? []}
          selection={artifactChatDraft()!.selection}
          prompt={artifactChatDraft()!.prompt}
          busy={actionBusy()}
          providerLocked={artifactChatDraft()!.createStarted}
          error={actionError()}
          onSelection={(selection) => artifactChatDraft.update((value) =>
            value && !actionBusy() ? {
              ...value,
              selection: value.createStarted ? { ...selection, providerInstanceId: value.selection.providerInstanceId } : selection,
            } : value)}
          onPrompt={(prompt) => artifactChatDraft.update((value) => value ? { ...value, prompt } : value)}
          onSubmit={() => {
            const value = artifactChatDraft();
            if (value) void startNewWorkspaceChat(value);
          }}
          onClose={() => artifactChatDraft.set(null)}
        />
      )}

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
        if (!createTaskOpen()) return null;
        const ws = untracked(activeWorkspace);
        if (!ws) return null;
        const routing = parseRoutingRules(ws.routingRulesJson);
        const instances = activeProfile()?.providerInstances ?? [];
        const initialSelection = defaultSelectionForInstances(instances, {
          providerInstanceId: routing.defaultProviderInstanceId,
          model: routing.defaultModel,
          effort: routing.defaultEffort as ThreadModelSelection["effort"] | undefined,
        });
        return (
        <CreateTaskDialog
          workspace={ws}
          profile={activeProfile()}
          instances={instances}
          initialSelection={initialSelection}
          onClose={() => createTaskOpen.set(false)}
          onCreated={(created, selection) => {
            const wsId = ws.summary.workspaceId;
            batch(() => {
              createTaskOpen.set(false);
              if (created.mainConversationId && selection.providerInstanceId) {
                modelSelections.update((prev) => ({ ...prev, [created.mainConversationId]: selection }));
              }
              if (created.driftDisclosures.length > 0) {
                taskDriftById.update((prev) => ({
                  ...prev,
                  [created.summary.taskId]: created.driftDisclosures,
                }));
              }
              activeTask.set(created);
              activeTaskThreadId.set(created.mainConversationId);
              taskMainSummary.set(null);
              selectedEntryId.set(`task:${created.summary.taskId}`);
              page.set("threads");
              tool.set(undefined);
              toolInitialRepoId.set(undefined);
              diffInitialMode.set(undefined);
              diffInitialAttemptId.set(undefined);
            });
            void refreshWorkspace(wsId);
            if (created.mainConversationId) {
              void loadConversationSnapshot(wsId, created.mainConversationId);
            }
          }}
        />
        );
      }}

      {() => {
        if (!createChatOpen()) return null;
        const ws = untracked(activeWorkspace);
        if (!ws) return null;
        const routing = parseRoutingRules(ws.routingRulesJson);
        const instances = activeProfile()?.providerInstances ?? [];
        const initialSelection = defaultSelectionForInstances(instances, {
          providerInstanceId: routing.defaultProviderInstanceId,
          model: routing.defaultModel,
          effort: routing.defaultEffort as ThreadModelSelection["effort"] | undefined,
        });
        return (
          <CreateChatDialog
            workspace={ws}
            profile={activeProfile()}
            instances={instances}
            initialSelection={initialSelection}
            onClose={() => createChatOpen.set(false)}
            onCreated={(created, selection) => {
              const wsId = ws.summary.workspaceId;
              const convId = created.summary.conversationId;
              taskGen += 1;
              convGen += 1;
              driftGen += 1;
              batch(() => {
                createChatOpen.set(false);
                if (convId && selection.providerInstanceId) {
                  modelSelections.update((prev) => ({ ...prev, [convId]: selection }));
                }
                page.set("threads");
                tool.set(undefined);
                activeTask.set(null);
                activeTaskThreadId.set("");
                chatDrift.set(null);
                activeSnapshot.set(created);
                selectedEntryId.set(`chat:${convId}`);
              });
              void refreshWorkspace(wsId);
              void loadConversationSnapshot(wsId, convId);
            }}
          />
        );
      }}

      {() => {
        const dialog = createChildDialog();
        if (!dialog) return null;
        const ws = untracked(activeWorkspace);
        const task = untracked(activeTask);
        if (!ws || !task) return null;
        return (
        <CreateChildThreadDialog
          workspaceId={ws.summary.workspaceId}
          task={task}
          profile={activeProfile()}
          preferAlternateProviderId={dialog.preferAlternateProviderId}
          initialSelection={defaultSelectionForInstances(
            activeProfile()?.providerInstances ?? [],
            {
              providerInstanceId: parseRoutingRules(ws.routingRulesJson).defaultProviderInstanceId,
              model: parseRoutingRules(ws.routingRulesJson).defaultModel,
              effort: parseRoutingRules(ws.routingRulesJson).defaultEffort as ThreadModelSelection["effort"] | undefined,
            },
          )}
          onClose={() => createChildDialog.set(null)}
          onCreated={(createdSnap) => {
            const wsId = ws.summary.workspaceId;
            const taskId = task.summary.taskId;
            batch(() => {
              createChildDialog.set(null);
              activeTaskThreadId.set(createdSnap.summary.conversationId);
              activeSnapshot.set(createdSnap);
              tool.set(undefined);
              toolInitialRepoId.set(undefined);
            });
            void loadTask(wsId, taskId, createdSnap.summary.conversationId);
            void refreshWorkspace(wsId);
          }}
        />
        );
      }}

      {() => {
        const dialog = startReviewDialog();
        if (!dialog) return null;
        const ws = untracked(activeWorkspace);
        const task = untracked(activeTask);
        if (!ws || !task) return null;
        return (
        <StartReviewDialog
          workspaceId={ws.summary.workspaceId}
          task={task}
          profile={activeProfile()}
          initialTargetRepos={dialog.targetRepos}
          initialSelection={defaultSelectionForInstances(
            activeProfile()?.providerInstances ?? [],
            {
              providerInstanceId: parseRoutingRules(ws.routingRulesJson).defaultProviderInstanceId,
              model: parseRoutingRules(ws.routingRulesJson).defaultModel,
              effort: parseRoutingRules(ws.routingRulesJson).defaultEffort as ThreadModelSelection["effort"] | undefined,
            },
          )}
          onClose={() => startReviewDialog.set(null)}
          onStarted={(result) => {
            const wsId = ws.summary.workspaceId;
            const taskId = task.summary.taskId;
            const reviewConv = result.conversation;
            batch(() => {
              startReviewDialog.set(null);
              tool.set(undefined);
              toolInitialRepoId.set(undefined);
              if (reviewConv) {
                activeTaskThreadId.set(reviewConv.summary.conversationId);
                activeSnapshot.set(reviewConv);
              }
            });
            void loadTask(wsId, taskId, reviewConv?.summary.conversationId);
            void refreshWorkspace(wsId);
          }}
        />
        );
      }}

      {() => {
        const target = renameDialog();
        if (!target) return null;
        const isTask = target.kind === "task";
        return (
          <Dialog
            accessibilityLabel={isTask ? "Rename Task" : "Rename Chat"}
            animation="fade"
            backdropClass="bg-[#000000a6]"
            closeOnBackdropPress={!renameBusy()}
            class="absolute inset-0 items-center justify-center"
            onOpenChange={({ open }) => { if (!open && !renameBusy()) renameDialog.set(null); }}
          >
            <View
              class="overflow-hidden rounded-2xl border border-[#2f2f38] bg-[#141418] shadow-2xl"
              style={{ width: Math.min(440, windowSize().width - 24) }}
            >
              <View class="h-[48px] flex-row items-center justify-between border-b border-[#26262e] px-4">
                <View class="flex-row items-center gap-2">
                  <Icon name="edit" size={13} color={isTask ? "#44c797" : "#7ea9f4"} />
                  <Text class="text-[13.5px] font-semibold text-[#f1f1f5]">
                    {isTask ? "Rename Task" : "Rename Chat"}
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
                    {isTask ? "Task Title" : "Chat Title"}
                  </Text>
                  <Input
                    accessibilityLabel={isTask ? "Task Title" : "Chat Title"}
                    autoFocus
                    readonly={renameBusy()}
                    value={renameValue()}
                    onChange={({ value }) => renameValue.set(value)}
                    placeholder={isTask ? "Enter a task title…" : "Enter a chat title…"}
                    submitBehavior="submit"
                    onSubmit={() => void submitRename()}
                    class="h-9 rounded-lg border border-[#2d2d36] bg-[#0b0b0e] px-3 text-[12.5px] text-[#ededf2] placeholder:text-[#666674] focus:border-[#729ce3]"
                  />
                </View>
                {renameError() ? (
                  <Text role="alert" class="text-[11.5px] text-[#f09a9e]">{renameError()}</Text>
                ) : null}
                <View class="flex-row items-center justify-end gap-2 pt-1">
                  <Button
                    accessibilityLabel="Cancel rename"
                    disabled={renameBusy()}
                    onPress={() => renameDialog.set(null)}
                    class="h-8 items-center justify-center rounded-lg px-3 hover:bg-[#1e1e26] disabled:opacity-45"
                  >
                    <Text class="text-[12px] font-medium text-[#a3a3b0]">Cancel</Text>
                  </Button>
                  <Button
                    accessibilityLabel={isTask ? "Save task title" : "Save chat title"}
                    disabled={renameBusy() || !renameValue().trim()}
                    onPress={() => void submitRename()}
                    class="h-8 items-center justify-center rounded-lg bg-[#ededf2] px-3.5 hover:bg-white disabled:opacity-45"
                  >
                    <Text class="text-[12px] font-semibold text-[#141419]">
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
            if (target.kind === "task" && target.mode === "archive") {
              void loadTask(target.workspaceId, target.id);
              void refreshWorkspace(target.workspaceId);
            } else {
              removeDeletedEntry(target.workspaceId, target.kind, target.id);
            }
          }}
        />;
      }}
    </View>
  );
}
