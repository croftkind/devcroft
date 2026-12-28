import { cleanup, effect, openUrl, platform } from "nsh";
import { Menu as DesktopMenu, isAvailable as desktopAvailable } from "nsh/desktop";
import type { Page } from "../workspaceNavigation";

export interface ApplicationMenuBindings {
  isRecordingShortcut: () => boolean;
  hasWorkspace: () => boolean;
  hasActiveSession: () => boolean;
  sidebarShown: () => boolean;
  canToggleInspector: () => boolean;
  inspectorShown: () => boolean;
  terminalShown: () => boolean;
  currentPage: () => Page;
  diffActive: () => boolean;
  canZoomIn: () => boolean;
  canZoomOut: () => boolean;
  isDefaultZoom: () => boolean;
  shortcuts: {
    quickOpen: string;
    codeSearch: string;
    terminal: string;
    commandPalette: string;
    keybindingsHelp: string;
  };
  onNavigate: (page: Page) => void;
  onNewSession: () => void;
  onNewWorkspace: () => void;
  onOpenCodeSearch: (mode: "quick-open" | "search") => void;
  onToggleSidebar: () => void;
  onToggleInspector: () => void;
  onToggleTerminal: () => void;
  onToggleDialog: (dialog: "switcher" | "inbox" | "usage" | "keybindingsHelp") => void;
  onResetZoom: () => void;
  onStepZoom: (delta: 1 | -1) => void;
  onToggleSessionDiff: () => void;
  onStartReview: () => void;
  canRollover: () => boolean;
  onRollover: () => void;
  onNewChildThread: () => void;
}

/**
 * Keeps the macOS Application Menu and Dock Menu reactively in sync with live
 * workspace state, checkmarks, enabled states, and shortcut recording mode.
 */
export function bindApplicationMenu(bindings: ApplicationMenuBindings): void {
  if (!desktopAvailable || platform.os !== "macos") return;

  effect(() => {
    const recording = bindings.isRecordingShortcut();
    const sc = (key: string) => (recording ? undefined : key);
    const hasWorkspace = bindings.hasWorkspace();
    const hasActiveSession = bindings.hasActiveSession();
    const sidebarShown = bindings.sidebarShown();
    const canToggleInspector = bindings.canToggleInspector();
    const inspectorShown = bindings.inspectorShown();
    const terminalShown = bindings.terminalShown();
    const currentPage = bindings.currentPage();
    const general = currentPage === "general-chats" || currentPage === "wiki";
    const diffActive = bindings.diffActive();
    const canZoomIn = bindings.canZoomIn();
    const canZoomOut = bindings.canZoomOut();
    const isDefaultZoom = bindings.isDefaultZoom();

    DesktopMenu.setApplicationMenu([
      {
        label: "Devcroft",
        submenu: [
          { role: "about" },
          { type: "separator" },
          { label: "Settings…", shortcut: sc("mod+,"), symbol: "gearshape", onSelect: () => bindings.onNavigate("settings") },
          { label: "Workspace Settings…", disabled: general || !hasWorkspace, symbol: "slider.horizontal.3", onSelect: () => bindings.onNavigate("workspace-settings") },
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
          { label: general ? (currentPage === "wiki" ? "New Entry" : "New Chat") : "New Session", shortcut: sc("mod+n"), disabled: !general && !hasWorkspace, symbol: "square.and.pencil", onSelect: () => bindings.onNewSession() },
          { label: "New Workspace…", symbol: "folder.badge.plus", onSelect: () => bindings.onNewWorkspace() },
          { type: "separator" },
          { label: "Quick Open…", shortcut: sc(bindings.shortcuts.quickOpen), disabled: general || !hasWorkspace, symbol: "doc.text.magnifyingglass", onSelect: () => bindings.onOpenCodeSearch("quick-open") },
          { label: "Search in Files…", shortcut: sc(bindings.shortcuts.codeSearch), disabled: general || !hasWorkspace, symbol: "magnifyingglass", onSelect: () => bindings.onOpenCodeSearch("search") },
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
          { label: sidebarShown ? "Hide Sidebar" : "Show Sidebar", shortcut: sc("mod+b"), symbol: "sidebar.left", onSelect: () => bindings.onToggleSidebar() },
          { label: inspectorShown ? "Hide Inspector" : "Show Inspector", shortcut: sc("mod+\\"), disabled: !canToggleInspector, symbol: "sidebar.right", onSelect: () => bindings.onToggleInspector() },
          { label: terminalShown ? "Hide Terminal" : "Show Terminal", shortcut: sc(bindings.shortcuts.terminal), disabled: !general && !hasWorkspace, symbol: "terminal", onSelect: () => bindings.onToggleTerminal() },
          { type: "separator" },
          { label: "Command Palette…", shortcut: sc(bindings.shortcuts.commandPalette), symbol: "command", onSelect: () => bindings.onToggleDialog("switcher") },
          { type: "separator" },
          { label: "Actual Size", shortcut: sc("mod+0"), disabled: isDefaultZoom, symbol: "textformat.size", onSelect: () => bindings.onResetZoom() },
          { label: "Zoom In", shortcut: sc("mod+plus"), disabled: !canZoomIn, symbol: "plus.magnifyingglass", onSelect: () => bindings.onStepZoom(1) },
          { label: "Zoom Out", shortcut: sc("mod+minus"), disabled: !canZoomOut, symbol: "minus.magnifyingglass", onSelect: () => bindings.onStepZoom(-1) },
          { type: "separator" },
          { role: "toggleFullScreen" },
        ],
      },
      {
        label: "Go",
        submenu: [
          { label: "Sessions", checked: currentPage === "sessions", disabled: !hasWorkspace, symbol: "bubble.left.and.bubble.right", onSelect: () => bindings.onNavigate("sessions") },
          { label: "Tasks", checked: currentPage === "tasks", disabled: !hasWorkspace, symbol: "checklist", onSelect: () => bindings.onNavigate("tasks") },
          { label: "Pull Requests", checked: currentPage === "pull-requests", disabled: !hasWorkspace, symbol: "arrow.triangle.pull", onSelect: () => bindings.onNavigate("pull-requests") },
          { label: "Artifacts", checked: currentPage === "artifacts", disabled: !hasWorkspace, symbol: "square.stack.3d.up", onSelect: () => bindings.onNavigate("artifacts") },
          { label: "Editor", checked: currentPage === "editor", disabled: !hasWorkspace, symbol: "folder", onSelect: () => bindings.onNavigate("editor") },
          { type: "separator" },
          { label: "General Chat", checked: currentPage === "general-chats", symbol: "message", onSelect: () => bindings.onNavigate("general-chats") },
          { label: "Knowledge Wiki", checked: currentPage === "wiki", symbol: "book", onSelect: () => bindings.onNavigate("wiki") },
          { type: "separator" },
          { label: "Inbox", shortcut: sc("mod+shift+i"), symbol: "tray", onSelect: () => bindings.onToggleDialog("inbox") },
          { label: "Usage Limits", shortcut: sc("mod+shift+u"), symbol: "chart.bar", onSelect: () => bindings.onToggleDialog("usage") },
        ],
      },
      {
        label: "Session",
        submenu: [
          {
            label: "Session Diff",
            disabled: !hasActiveSession,
            checked: diffActive,
            symbol: "doc.text.below.ecg",
            onSelect: () => bindings.onToggleSessionDiff(),
          },
          {
            label: "Start Review…",
            disabled: !hasActiveSession,
            symbol: "checkmark.shield",
            onSelect: () => bindings.onStartReview(),
          },
          {
            label: "Roll Over Thread Context",
            disabled: !hasActiveSession || !bindings.canRollover(),
            onSelect: bindings.onRollover,
          },
          {
            label: "New Child Thread…",
            disabled: !hasActiveSession,
            symbol: "arrow.branch",
            onSelect: () => bindings.onNewChildThread(),
          },
        ],
      },
      {
        label: "Window",
        submenu: [
          { role: "minimize" },
          { role: "zoom" },
        ],
      },
      {
        label: "Help",
        submenu: [
          { label: "Keyboard Shortcuts", shortcut: sc(bindings.shortcuts.keybindingsHelp), symbol: "keyboard", onSelect: () => bindings.onToggleDialog("keybindingsHelp") },
          { type: "separator" },
          { label: "Devcroft Documentation", symbol: "book.closed", onSelect: () => { void openUrl("https://github.com/croftkind/devcroft#readme"); } },
          { label: "Report an Issue…", symbol: "exclamationmark.bubble", onSelect: () => { void openUrl("https://github.com/croftkind/devcroft/issues"); } },
        ],
      },
    ]);

    DesktopMenu.setDockMenu([
      { label: "New Session", disabled: !hasWorkspace, symbol: "square.and.pencil", onSelect: () => bindings.onNewSession() },
      { label: "Settings…", symbol: "gearshape", onSelect: () => bindings.onNavigate("settings") },
    ]);
  });

  cleanup(() => {
    DesktopMenu.setApplicationMenu(null);
    DesktopMenu.setDockMenu(null);
  });
}
