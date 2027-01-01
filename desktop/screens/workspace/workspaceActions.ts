import { bindApplicationMenu } from "./applicationMenu";
import { batch, cleanup, effect, keymap } from "nsh";
import { resetAppFontScale, stepAppFontScale } from "../fontScale";
import { commandPaletteShortcut } from "../navigation/CommandPalette";
import { createActionRegistry } from "../navigation/actionRegistry";
import { mountKeymapEngine, type PaneShortcut } from "../navigation/keymapEngine";
import {
  activePane,
  jumpAlternate,
  jumpBack,
  jumpForward,
  keybindingsHelpShortcut,
  registerShortcutScope,
  setActivePane,
  terminalShortcut,
} from "../navigation/navigationStore";
import { getActivePaneController, getPaneController } from "../navigation/paneRegistry";
import { codeSearchShortcut, quickOpenShortcut } from "../CodeSearchDialog";
import type { WorkspaceController, HeaderDialog } from "./workspaceController";

export function createWorkspaceActions(controller: WorkspaceController) {
  const {
    toggleHeaderDialog, openCommandPalette, activeWorkspace, workspacePage, codeSearchMode, settingsPage,
    focusSearch, restoreJumpLocation, attentionTargets, jumpAttention, navigate, settingsSection,
    hasConnection, workspaceMenuOpen, connection, isSessionSelected, activeSession, selectTool,
    toggleTerminal, orderedSessionThreadIds, stepSessionThread, selectSessionThreadByIndex, sidebarSlot,
    page, centerHeaderSlot, addPrWorkspace, openSessionDraft, createChildDialog, startReviewDialog,
    createWorkspaceOpen, toggleSidebar, rightSidebarToggle, toggleZenMode, sidebarOpen,
    activeSidebarPane, sessionSurfaceOpen, returnToSessionChat, sessionDiffOpen, sessionDraft,
    actionBusy, modalOpen, headerDialog, closeHeaderDialog, workspaceCommandOpen, renameTarget,
    renameBusy,
  } = controller;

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

  bindApplicationMenu(controller, actionRegistry);

  const newItemLabel = () => {
    if (!actionRegistry.canRun("create.session")) return;
    switch (page()) {
      case "sessions": return !sessionDraft() && !actionBusy() ? "New session" : undefined;
      case "tasks": {
        const header = centerHeaderSlot();
        return header?.create && !header.createDisabled?.() ? "New task" : undefined;
      }
      case "pull-requests": return "Add PR";
      case "general-chats":
      case "wiki": {
        const sidebar = sidebarSlot();
        if (sidebar?.create && !sidebar.createDisabled?.()) return page() === "wiki" ? "New page" : "New chat";
      }
    }
  };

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
    }
    const label = newItemLabel();
    if (label) actions.push({ key: "n", label, run: () => actionRegistry.run("create.session") });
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

  return {
    actionRegistry, paneShortcuts,
  };
}
