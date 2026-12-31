import { SidebarSearch } from "./SidebarSearch";
import {
  type SidebarEntry,
  actionMenuItemClass,
  windowActionButtonClass,
  conversationTitle,
  SidebarConversationRow,
} from "./SidebarConversationRow";
import { token, Scroll, View, batch, cleanup, computed, effect, keymap, platform, signal, untracked, windowSize } from "nsh";
import { Tooltip } from "../ui/Overlay";
import { animateLayout } from "../ui/motion";
import { PaneErrorBoundary } from "../ui/ErrorBoundary";
import { Text } from "./fontScale";
import { formatLocalClock } from "./providerUsage";
import { ResizablePanel, ResizablePanelGroup, TitleBar } from "nsh/base";
import { MenuButton, Button, Menu, MenuItem, Tab, Tabs } from "../ui";
import { isAvailable as desktopAvailable, titleBar } from "nsh/desktop";
import { HostBridge, ThreadHost, WorkspaceHost } from "devcroft/native";
import { createArtifactView, artifactFormat } from "./ArtifactView";
import { createGeneralChatsView } from "./GeneralChatsView";
import { OnboardingView } from "./OnboardingView";
import { formatRelativeTime } from "./hostUtils";
import { preferredExternalEditor } from "./editorPreference";
import { createSharedEditor } from "./SharedEditor";
import { createPullRequestView } from "./PullRequestView";
import { createSessionDiff } from "./SessionDiff";
import type { FileExcerpt } from "./FileEditor";
import { hasBackgroundWork } from "./threadUiHelpers";
import { WorkspaceInbox } from "./WorkspaceInbox";
import { SessionInspector } from "./SessionInspector";
import { findModelOption, modelsForInstance } from "./workspaceModels";
import { createWikiView } from "./WikiView";
import { NavigationStatusBar } from "./navigation/NavigationStatusBar";
import { PaneFocusRing } from "./navigation/PaneFocusRing";
import { registerNormalFocusSink, setActivePane, showToast } from "./navigation/navigationStore";
import { isPaneFocused } from "./navigation/paneRegistry";
import { WorkspaceSwitcher } from "./WorkspaceSwitcher";
import { createTasksView } from "./TasksView";
import { UsageLimitsPopover } from "./UsageLimitsPopover";
import { TerminalDrawer } from "./TerminalDrawer";
import {
  Icon,
  IconButton,
  INSPECTOR_MIN_WIDTH,
  INSPECTOR_MAX_WIDTH,
  appInspectorWidth,
  SIDEBAR_MAX_WIDTH,
  SIDEBAR_MIN_WIDTH,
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
  paneGlassStyle,
  paneMacosProps,
  sidebarResizeHandleClass,
  toolbarButtonClass,
  type RightPaneSlot,
} from "./workspaceUI";
import { createWorkspaceController, type WorkspaceLayoutProps, draftComposerId } from "./workspace/workspaceController";
import { createSessionConversation } from "./workspace/SessionConversation";
import { createWorkspaceActions } from "./workspace/workspaceActions";
import { createArtifactInspectorPane } from "./workspace/ArtifactInspectorPane";
import { createSettingsHost } from "./workspace/SettingsHost";
import { createEditorSidebar } from "./workspace/EditorSidebar";
import { createArtifactsSidebar } from "./workspace/ArtifactsSidebar";
import { createWorkspaceModals } from "./workspace/WorkspaceModals";

export type { WorkspaceLayoutProps } from "./workspace/workspaceController";

export function WorkspaceLayout(props: WorkspaceLayoutProps = {}) {
  const controller = createWorkspaceController(props);
  const {
    workspaceMenuOpen, workspacePage, activeWorkspace, workspaces, profiles, chooseWorkspace, navigate,
    createWorkspaceOpen, windowControlInset, openSessionDraft, selectedEntry, effectiveSidebarCursorId,
    sidebarStatusById, hasUncommittedChanges, bindMapRef, sidebarRowRefs, chooseEntry, tool,
    unreadReadyEntryIds, sessionResults, toggleRead, toggleSessionPin, openRenameSession,
    openSessionCleanup, sidebarGroups, toggleSessionGroup, query, showChatTitlePill, centerHeaderSlot,
    chatStartRequest, activeConversationId, canvasWidth, stackedHeader, headerSpace, activeSession, page,
    compactHeader, sessionsHaveAttention, sessionSurfaceOpen, hasSidebarFilter, sidebarSlot,
    collapsedSearchGroups, artifactFilter, terminalOpen, toggleTerminal, usage, headerDialog,
    closeHeaderDialog, activeProfile, chatScreen, activeSnapshot, currentSelectionForConversation,
    draftModelSelection, settingsSection, sidebarDay, inbox, agentActivity, workspaceName,
    openAgentConversation, activeSessionThreadId, canRollover, rolloverContext,
    selectSessionConversation, createChildDialog, returnToSessionChat, inspectorDocked,
    rightSidebarToggle, actionError, sidebarOpen, toggleSidebar, connection, activePrId, inspectorOpen,
    rightOpen, sessionMainSummary, selectedWorkspaceRepo, actionBusy, editorCheckout, editorBranch,
    editorSession, editorStore, repoExplorerKey, drafts, artifactWorkspaceId, selectedRepoId, repoDirty,
    selectWorkspaceRepo, rightPaneSlot, showingOrigin, sessionInspectorWorkspaceId, hasSelectedSession,
    isSessionSelected, activeRepos, loadSession, checkoutSessionRepo, artifactVersion, selectTool,
    openTask, taskRevision, runSubtask, openArtifact, openPullRequest, updateSessionRepoBase,
    setInspectorOpen, floatingChatToolbarHeight, sidebarDocked, backToSession, utilityWidth,
    columnTitleBar, hostUpdateVisible, hostRestartPending, restartHost, hostUpdateDismissed, wikiMounted,
    wikiScreen, closeSidebarDrawer, wikiTarget, wikiDrafts, activeWikiSlug, chatMounted,
    generalChatTarget, generalConversation, unreadAttempt, onResultSeen, openWikiEntry, workspaceTabs,
    routedScreen, selectedTaskId, sidebarOverride, startTaskSession, openTaskSession, prSurface,
    prTarget, addPrWorkspace, visiblePr, reviewConversation, hasEditorRepo, editorSessionId,
    hasArtifactSelection, selectedArtifact, selectedArtifactMetadata, loadedArtifactMetadata,
    attachArtifactSelection, sessionDiffOpen, toolInitialRepoId, diffInitialMode, diffInitialAttemptId,
    diffRefreshToken, hasConnection, connectionError, connectToHost, connecting, showStartupStatus,
    headerDialogBlur, activeSidebarPane, focusRingInChatColumn, keepSessionChat, artifactListError,
    workspaceArtifacts, dataDir, reloadProfilesAndWorkspaces, activateWorkspaceState, sessionDraft,
    conversationLoaded, currentGlobalDestination, toggleHeaderDialog, workspaceCommandOpen, modalOpen,
    settingsPage, terminalSelection, selectTerminal,
  } = controller;

  const sessionConversation = createSessionConversation(controller);
  const { ConversationSurface, DraftTaskPicker } = sessionConversation;
  const workspaceActions = createWorkspaceActions(controller);
  const { actionRegistry, paneShortcuts } = workspaceActions;
  const { ArtifactThread, ArtifactWelcome, ArtifactOriginControls } = createArtifactInspectorPane(controller, sessionConversation);
  const { SettingsDialog } = createSettingsHost(controller);
  const { renderEditorSidebar } = createEditorSidebar(controller);
  const { renderArtifactsSidebar } = createArtifactsSidebar(controller);
  const { WorkspaceModals } = createWorkspaceModals(controller, workspaceActions);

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
        onGeneral={() => { if (workspacePage()) navigate(controller.lastGeneral); }}
        onNew={() => createWorkspaceOpen.set(true)}
      />
      {picker.placement === "sidebar" && <DevBadge />}
      <IconButton
        label="Settings"
        icon="settings"
        iconSize={15}
        tooltip={<Tooltip><Text class="text-xs text-foreground">Settings {keymap.label("mod+,")}</Text></Tooltip>}
        onPress={() => navigate("settings")}
      />
    </View>
  );

  // TitleBar adds the reported inset itself. Reserve only the missing space
  // when macOS has not reported the window controls yet.
  const titleBarPadding = (gap: number) => Math.max(gap, windowControlInset() - titleBar().left);

  const WorkspaceSidebarHeader = () => (
    <TitleBar class="h-[52px] shrink-0 items-center gap-1.5 pr-2" style={{ paddingLeft: titleBarPadding(8) }}>
      <WorkspacePicker placement="sidebar" />
    </TitleBar>
  );

  const ThreadsNewButton = (props: { compact?: boolean }) => (
    <Button embedded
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
      clipRef={() => controller.sidebarScrollClipRef}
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
            <Button embedded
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
          <Button embedded accessibilityLabel={showChatTitlePill() ? "Go to beginning of chat" : "Scroll to top"}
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
        <SidebarSearch inputRef={(node) => { controller.searchInput = node; }} autoFocus={controller.focusSearchOnMount}
          label={page() === "artifacts" ? "Search artifacts" : label} placeholder={`${label}…`}
          value={query()} onFocus={() => { controller.focusSearchOnMount = false; }}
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
      <Button iconOnly embedded accessibilityLabel="Open terminal" selected={terminalOpen()}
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
          <IconButton label="Add child thread" icon="bubble" iconSize={13} onPress={() => createChildDialog.set({})} />
          <IconButton label="Open thread in Chat" icon="externalLink" iconSize={13} onPress={returnToSessionChat} />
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

  const SidebarToggle = (toggle?: { labels?: { hide: string; show: string } }) => (
    <Button iconOnly embedded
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
      <Button iconOnly embedded accessibilityLabel={label} selected={inspectorOpen()} class={headerIconButtonClass}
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
        <Button embedded accessibilityLabel="Save repository file" onPress={() => controller.saveRepoFile?.()}
          class="h-6 justify-center rounded-md border border-dev-outline bg-dev-card px-2 hover:bg-dev-panel">
          <Text class="text-[11px] font-medium text-dev-positive">Save</Text>
        </Button>
      )}
      {selectedWorkspaceRepo() && (
        <Button embedded accessibilityLabel="Open repository in external editor" onPress={launchEditor}
          class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-dev-outline bg-dev-card px-2 hover:bg-dev-panel">
          <Icon name="externalLink" size={11} color={token("dev-link")} />
          <Text class="max-w-[110px] line-clamp-1 text-[11px] text-dev-secondary">{preferredExternalEditor().label}</Text>
        </Button>
      )}
      <Button iconOnly embedded accessibilityLabel="Open repository terminal" selected={terminalOpen()}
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
          style={{ paddingLeft: sidebarOpen() && sidebarDocked() ? 12 : titleBarPadding(12) }}>
          <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
            {!sidebarOpen() && <WorkspacePicker placement="toolbar" />}
            <SidebarToggle labels={slot()?.sidebarToggleLabel?.()} />
            {page() === "sessions" && activeWorkspace() && <ThreadsNewButton compact={compactHeader()} />}
            {!workspacePage() && sidebarSlot()?.create && (
              <Button embedded accessibilityLabel={page() === "wiki" ? "New Wiki Entry" : "New General Chat"}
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
              <Button embedded accessibilityLabel="Back to session" onPress={() => backToSession()} class={glassPillClass} style={glassStyle()}>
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
            <Button embedded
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
              iconSize={11}
              class="h-5 w-5"
              onPress={() => hostUpdateDismissed.set(true)}
            />
          </View>
        </View>
      ) : null}
    </>
  );

  const renderSessionsSidebar = () => (
    <View ref={(node) => { controller.sidebarScrollClipRef = node; }} class="min-h-0 flex-1">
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
              if (controller.activeWorkspaceIdRef === workspaceId && page() === "tasks" && selectedTaskId() === parent.summary.taskId) {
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
    } else if (destination === "editor" && workspaceId && hasEditorRepo()) {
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
              controller.saveRepoFile = save;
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
              <Button embedded
                accessibilityLabel="Retry host connection"
                disabled={hostRestartPending()}
                onPress={() => void connectToHost()}
                class="h-8 items-center justify-center self-start rounded-lg bg-dev-foreground px-3.5 hover:bg-dev-action-hover"
              >
                <Text class="text-[12px] font-semibold text-dev-on-primary">Retry Connection</Text>
              </Button>
              <Button embedded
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
              ref={(node) => { controller.sidebarContainerRef = node; }}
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
                  ref={(node) => { controller.sidebarContainerRef = node; }}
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
                          if (!hasEditorRepo()) return (
                            <View class="min-h-0 flex-1 items-center justify-center gap-2">
                              <Text class="text-xs text-dev-caption">Check out a repository to edit it, or browse a read-only mirror.</Text>
                              <Button embedded class={toolbarButtonClass} accessibilityLabel="Browse workspace files"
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
                                <Button embedded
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
                          else if (page() === "pull-requests" && activePrId()) prTarget.set({ pullRequestId: "", nonce: ++controller.prTargetNonce });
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
      <WorkspaceModals />
    </View>
  );
}
