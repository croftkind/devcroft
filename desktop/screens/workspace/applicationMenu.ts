import { cleanup, effect, openUrl, platform } from "nsh";
import { Menu, isAvailable, type MenuItem } from "nsh/desktop";
import { appFontPreset, canDecreaseFontScale, canIncreaseFontScale } from "../fontScale";
import type { ActionRegistry } from "../navigation/actionRegistry";
import { canJumpBack, canJumpForward, isRecordingShortcut, isGlobalActionAllowedByScope } from "../navigation/navigationStore";
import { cyclePaneFocus } from "../navigation/paneRegistry";
import type { WorkspaceController } from "./workspaceController";

export function bindApplicationMenu(c: WorkspaceController, registry: ActionRegistry) {
  if (!isAvailable || platform.os !== "macos") return;
  effect(() => {
    const page = c.page();
    const general = !c.workspacePage();
    const recording = isRecordingShortcut();
    const shortcut = (key?: string) => recording ? undefined : key;
    const blocked = (id: string) => c.modalOpen() || !isGlobalActionAllowedByScope(id)
      || (!!c.settingsPage() && !["nav.back", "nav.forward", "nav.settings"].includes(id))
      || (!!c.headerDialog() && c.headerDialog() !== ({
        "palette.open": "switcher", "palette.commands": "switcher", "nav.inbox": "inbox",
        "nav.usage": "usage", "help.keybindings": "keybindingsHelp",
      } as Record<string, string>)[id]);
    const command = (id: string, label?: string, symbol?: string, options: {
      disabled?: boolean; checked?: boolean; key?: string | null;
    } = {}): MenuItem => {
      const action = registry.get(id)!;
      return {
        label: label ?? action.title, symbol, checked: options.checked,
        shortcut: shortcut(options.key === null ? undefined : options.key ?? action.defaultShortcut),
        disabled: options.disabled || blocked(id) || !registry.canRun(id),
        onSelect: () => { if (!blocked(id)) registry.run(id); },
      };
    };
    const separator = { type: "separator" } as const;
    const newLabel = general ? (page === "wiki" ? "New Entry" : "New Chat")
      : page === "tasks" ? "New Task" : page === "pull-requests" ? "Add Pull Request…" : "New Session";
    Menu.setApplicationMenu([
      { label: "Devcroft", submenu: [
        { role: "about" }, separator,
        command("nav.settings", "Settings…", "gearshape"),
        command("nav.workspaceSettings", "Workspace Settings…", "slider.horizontal.3"),
        separator, { role: "hide" }, { role: "hideOthers" }, { role: "showAll" }, separator, { role: "quit" },
      ] },
      { label: "File", submenu: [
        command("create.session", newLabel, "square.and.pencil"),
        command("create.workspace", "New Workspace…", "folder.badge.plus"), separator,
        command("search.quickOpen", "Quick Open…", "doc.text.magnifyingglass"),
        command("search.code", "Search in Files…", "magnifyingglass"), separator, { role: "close" },
      ] },
      { label: "Edit", submenu: [
        { role: "undo" }, { role: "redo" }, separator, { role: "cut" }, { role: "copy" },
        { role: "paste" }, { role: "selectAll" }, separator, command("search.filterPane"),
      ] },
      { label: "View", submenu: [
        command("view.toggleSidebar", c.sidebarOpen() ? "Hide Sidebar" : "Show Sidebar", "sidebar.left"),
        command("view.toggleInspector", c.rightOpen() ? "Hide Inspector" : "Show Inspector", "sidebar.right"),
        command("workspace.terminal", c.terminalOpen() ? "Hide Terminal" : "Show Terminal", "terminal"),
        command("view.toggleZen"), separator,
        command("palette.open", "Command Palette…", "command"), command("palette.commands", "Command Mode…"), separator,
        command("view.fontZoomReset", "Actual Size", "textformat.size", { disabled: appFontPreset().id === "default" }),
        command("view.fontZoomIn", "Zoom In", "plus.magnifyingglass", { key: "mod+plus", disabled: !canIncreaseFontScale() }),
        command("view.fontZoomOut", "Zoom Out", "minus.magnifyingglass", { key: "mod+minus", disabled: !canDecreaseFontScale() }),
        separator, { role: "toggleFullScreen" },
      ] },
      { label: "Go", submenu: [
        command("nav.back", "Back", "chevron.left", { disabled: !canJumpBack() }),
        command("nav.forward", "Forward", "chevron.right", { disabled: !canJumpForward() }),
        command("nav.workspaces", "Switch Workspace…"), command("attention.next"), separator,
        command("nav.sessions", "Sessions", "bubble.left.and.bubble.right", { checked: page === "sessions", disabled: !c.activeWorkspace(), key: general ? null : "mod+1" }),
        command("nav.tasks", "Tasks", "checklist", { checked: page === "tasks", key: general ? null : "mod+2" }),
        command("nav.pullRequests", "Pull Requests", "arrow.triangle.pull", { checked: page === "pull-requests", key: general ? null : "mod+3" }),
        command("nav.artifacts", "Artifacts", "square.stack.3d.up", { checked: page === "artifacts" }),
        command("nav.editor", "Editor", "folder", { checked: page === "editor" }), separator,
        command("nav.generalChats", "General Chat", "message", { checked: page === "general-chats", key: general ? "mod+1" : null }),
        command("nav.wiki", "Knowledge Wiki", "book", { checked: page === "wiki", key: general ? "mod+2" : null }),
        separator, command("nav.inbox", "Inbox", "tray"), command("nav.usage", "Usage Limits", "chart.bar"),
        separator, ...([-1, 1] as const).map(direction => ({
          label: direction < 0 ? "Previous Pane" : "Next Pane",
          shortcut: shortcut(direction < 0 ? "mod+alt+left" : "mod+alt+right"),
          disabled: c.modalOpen() || !!c.headerDialog() || !isGlobalActionAllowedByScope(),
          onSelect: () => cyclePaneFocus(direction),
        })),
      ] },
      { label: "Session", submenu: [
        command("session.diff", "Session Diff", "doc.text.below.ecg", { checked: c.sessionDiffOpen() }),
        command("session.editor", "Session Editor"), command("create.review", "Start Review…", "checkmark.shield"),
        { label: "Roll Over Thread Context", disabled: blocked("session.rollover") || !c.activeSession() || !c.canRollover(),
          onSelect: () => void c.rolloverContext() },
        command("create.childThread", "New Child Thread…", "arrow.branch"),
        { label: "Switch Thread", submenu: Array.from({ length: 9 }, (_, i) => command(`session.thread.${i + 1}`)) },
      ] },
      { label: "Window", submenu: [{ role: "minimize" }, { role: "zoom" }] },
      { label: "Help", submenu: [
        command("help.keybindings", "Keyboard Shortcuts", "keyboard"), separator,
        { label: "Devcroft Documentation", symbol: "book.closed", onSelect: () => void openUrl("https://github.com/croftkind/devcroft#readme") },
        { label: "Report an Issue…", symbol: "exclamationmark.bubble", onSelect: () => void openUrl("https://github.com/croftkind/devcroft/issues") },
      ] },
    ]);
    Menu.setDockMenu([
      { label: newLabel, disabled: !registry.canRun("create.session"), symbol: "square.and.pencil", onSelect: () => { registry.run("create.session"); } },
      { label: "Settings…", symbol: "gearshape", onSelect: () => c.navigate("settings") },
    ]);
  });
  cleanup(() => {
    Menu.setApplicationMenu(null);
    Menu.setDockMenu(null);
  });
}
