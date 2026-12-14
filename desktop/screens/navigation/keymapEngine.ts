import { effect, keymap, signal } from "nsh";
import type { ActionRegistry } from "./actionRegistry";
import {
  activeDiffVisual,
  activePane,
  appendCountDigit,
  blurFocusedInput,
  blurFocusedVimEditor,
  clearActiveDiffVisual,
  clearPendingKeys,
  consumeNumericCount,
  enterLeaderMode,
  escapeTerminalToNormal,
  exitLeaderMode,
  formatLeaderBadge,
  getFocusedTerminalRef,
  getFocusedVimEditor,
  isRecordingShortcut,
  keybindingsHelpShortcut,
  leaderKey,
  navigationMode,
  navigationPreset,
  numericCount,
  setNavigationMode,
  setPendingKeys,
  setTerminalEscapePending,
  sessionTerminalShortcut,
  terminalEscapeKey,
  terminalEscapePending,
  updateLeaderMode,
  type WhichKeyItem,
} from "./navigationStore";
import {
  HINT_ALPHABET,
  cancelHintSession,
  handleHintKey,
  popHintKey,
  startHintSession,
} from "./hintRegistry";
import {
  cyclePaneFocus,
  getActivePaneController,
  getPaneController,
  movePaneFocus,
} from "./paneRegistry";

export type KeyTreeLeaf = {
  kind: "action";
  key: string;
  keyLabel: string;
  label: string;
  actionId: string;
};

export type KeyTreeGroup = {
  kind: "group";
  key: string;
  keyLabel: string;
  label: string;
  children: KeyTreeNode[];
};

export type KeyTreeNode = KeyTreeLeaf | KeyTreeGroup;

type PrefixStackEntry = {
  prefixLabel: string;
  nodes: KeyTreeNode[];
};

const CONSUMABLE_KEYS = [
  "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m",
  "n", "o", "p", "q", "r", "s", "t", "u", "v", "w", "x", "y", "z",
  "shift+a", "shift+b", "shift+c", "shift+d", "shift+e", "shift+f", "shift+g",
  "shift+h", "shift+i", "shift+j", "shift+k", "shift+l", "shift+m", "shift+n",
  "shift+o", "shift+p", "shift+q", "shift+r", "shift+s", "shift+t", "shift+u",
  "shift+v", "shift+w", "shift+x", "shift+y", "shift+z",
  "0", "1", "2", "3", "4", "5", "6", "7", "8", "9",
  "space", "enter", "tab", "/", ",", ".", ";", "shift+;", "[", "]", "-", "=", "`", "'", "\\",
];

export function buildLeaderTree(leader: string): KeyTreeNode[] {
  const leaderBadge = formatLeaderBadge(leader);
  return [
    { kind: "action", key: leader, keyLabel: leaderBadge, label: "Command Palette", actionId: "palette.open" },
    { kind: "action", key: "shift+;", keyLabel: ":", label: "Command Mode (>)", actionId: "palette.commands" },
    { kind: "action", key: "/", keyLabel: "/", label: "Search in Files", actionId: "search.code" },
    { kind: "action", key: "d", keyLabel: "d", label: "Session Diff", actionId: "session.diff" },
    { kind: "action", key: "e", keyLabel: "e", label: "Session Editor", actionId: "session.editor" },
    { kind: "action", key: "c", keyLabel: "c", label: "Focus Composer", actionId: "composer.focus" },
    { kind: "action", key: "t", keyLabel: "t", label: "Session Terminal", actionId: "session.terminal" },
    { kind: "action", key: "shift+t", keyLabel: "T", label: "Workspace Terminal", actionId: "workspace.terminal" },
    { kind: "action", key: "r", keyLabel: "r", label: "Toggle Right Sidebar", actionId: "view.toggleInspector" },
    { kind: "action", key: "i", keyLabel: "i", label: "Inbox", actionId: "nav.inbox" },
    {
      kind: "group",
      key: "f",
      keyLabel: "f",
      label: "+Find",
      children: [
        { kind: "action", key: "f", keyLabel: "f", label: "Find Files", actionId: "search.quickOpen" },
        { kind: "action", key: "b", keyLabel: "b", label: "Sessions (@)", actionId: "palette.threads" },
        { kind: "action", key: "w", keyLabel: "w", label: "Search Wiki (/)", actionId: "palette.wiki" },
        { kind: "action", key: "p", keyLabel: "p", label: "Pull Requests (#)", actionId: "palette.prs" },
        { kind: "action", key: "/", keyLabel: "/", label: "Search in Files", actionId: "search.code" },
      ],
    },
    {
      kind: "group",
      key: "g",
      keyLabel: "g",
      label: "+Go to",
      children: [
        { kind: "action", key: "t", keyLabel: "t", label: "Sessions / Workspaces", actionId: "nav.sessions" },
        { kind: "action", key: "k", keyLabel: "k", label: "Tasks", actionId: "nav.tasks" },
        { kind: "action", key: "r", keyLabel: "r", label: "Repositories", actionId: "nav.repositories" },
        { kind: "action", key: "a", keyLabel: "a", label: "Artifacts", actionId: "nav.artifacts" },
        { kind: "action", key: "p", keyLabel: "p", label: "Pull Requests", actionId: "nav.pullRequests" },
        { kind: "action", key: "w", keyLabel: "w", label: "Wiki", actionId: "nav.wiki" },
        { kind: "action", key: "g", keyLabel: "g", label: "General Chats", actionId: "nav.generalChats" },
        { kind: "action", key: "o", keyLabel: "o", label: "Tools", actionId: "nav.tools" },
        { kind: "action", key: ",", keyLabel: ",", label: "Settings", actionId: "nav.settings" },
        { kind: "action", key: "shift+w", keyLabel: "W", label: "Workspace Settings", actionId: "nav.workspaceSettings" },
      ],
    },
    {
      kind: "group",
      key: "w",
      keyLabel: "w",
      label: "+Window",
      children: [
        { kind: "action", key: "b", keyLabel: "b", label: "Toggle Sidebar", actionId: "view.toggleSidebar" },
        { kind: "action", key: "i", keyLabel: "i", label: "Toggle Inspector", actionId: "view.toggleInspector" },
        { kind: "action", key: "z", keyLabel: "z", label: "Toggle Zen Mode", actionId: "view.toggleZen" },
      ],
    },
    {
      kind: "group",
      key: "n",
      keyLabel: "n",
      label: "+New",
      children: [
        { kind: "action", key: "s", keyLabel: "s", label: "New Session", actionId: "create.session" },
        { kind: "action", key: "h", keyLabel: "h", label: "New Child Thread", actionId: "create.childThread" },
        { kind: "action", key: "r", keyLabel: "r", label: "Start Review", actionId: "create.review" },
        { kind: "action", key: "p", keyLabel: "p", label: "Add Pull Request", actionId: "create.pr" },
        { kind: "action", key: "shift+w", keyLabel: "W", label: "New Workspace", actionId: "create.workspace" },
      ],
    },
    { kind: "action", key: "1", keyLabel: "1", label: "Thread 1 (Main)", actionId: "session.thread.1" },
    { kind: "action", key: "2", keyLabel: "2", label: "Thread 2", actionId: "session.thread.2" },
    { kind: "action", key: "3", keyLabel: "3", label: "Thread 3", actionId: "session.thread.3" },
    { kind: "action", key: "4", keyLabel: "4", label: "Thread 4", actionId: "session.thread.4" },
    { kind: "action", key: "5", keyLabel: "5", label: "Thread 5", actionId: "session.thread.5" },
    { kind: "action", key: "6", keyLabel: "6", label: "Thread 6", actionId: "session.thread.6" },
    { kind: "action", key: "7", keyLabel: "7", label: "Thread 7", actionId: "session.thread.7" },
    { kind: "action", key: "8", keyLabel: "8", label: "Thread 8", actionId: "session.thread.8" },
    { kind: "action", key: "9", keyLabel: "9", label: "Thread 9", actionId: "session.thread.9" },
  ];
}

const NEXT_BRACKET_NODES: KeyTreeNode[] = [
  { kind: "action", key: "a", keyLabel: "a", label: "Next Attention Item", actionId: "attention.next" },
  { kind: "action", key: "c", keyLabel: "c", label: "Next Hunk / Change", actionId: "pane.nextChange" },
  { kind: "action", key: "f", keyLabel: "f", label: "Next Changed File", actionId: "pane.nextFile" },
  { kind: "action", key: "m", keyLabel: "m", label: "Next Message Turn", actionId: "pane.nextSemantic" },
  { kind: "action", key: "t", keyLabel: "t", label: "Next Session Thread", actionId: "session.thread.next" },
];

const PREV_BRACKET_NODES: KeyTreeNode[] = [
  { kind: "action", key: "a", keyLabel: "a", label: "Previous Attention Item", actionId: "attention.prev" },
  { kind: "action", key: "c", keyLabel: "c", label: "Previous Hunk / Change", actionId: "pane.prevChange" },
  { kind: "action", key: "f", keyLabel: "f", label: "Previous Changed File", actionId: "pane.prevFile" },
  { kind: "action", key: "m", keyLabel: "m", label: "Previous Message Turn", actionId: "pane.prevSemantic" },
  { kind: "action", key: "t", keyLabel: "t", label: "Previous Session Thread", actionId: "session.thread.prev" },
];

const G_PREFIX_NODES: KeyTreeNode[] = [
  { kind: "action", key: "g", keyLabel: "g", label: "Jump to Top", actionId: "pane.top" },
];

const Z_PREFIX_NODES: KeyTreeNode[] = [
  { kind: "action", key: "a", keyLabel: "a", label: "Toggle Fold / File", actionId: "pane.toggleFold" },
  { kind: "action", key: "c", keyLabel: "c", label: "Collapse Section", actionId: "pane.collapse" },
  { kind: "action", key: "o", keyLabel: "o", label: "Expand Section", actionId: "pane.expand" },
];

const Y_PREFIX_NODES: KeyTreeNode[] = [
  { kind: "action", key: "f", keyLabel: "f", label: "Flash Yank", actionId: "flash.yank" },
];

const Y_APPROVAL_PREFIX_NODES: KeyTreeNode[] = [
  { kind: "action", key: "f", keyLabel: "f", label: "Flash Yank", actionId: "flash.yank" },
  { kind: "action", key: "y", keyLabel: "y", label: "Allow once", actionId: "approval.allowOnce" },
];

// Non-overFocused fallback chords bound ONLY while GhosttyTerminal has a pending Ctrl+\ prefix.
// Because overFocused is false, nsh_base::Terminal's own view bindings (arrows, Ctrl+A..Z including
// Ctrl+Q on macOS, Cmd+Left/Right/Backspace, Alt+Left/Right/Backspace, Enter, Tab, Esc, etc.) always
// take priority and emit their exact native sequences into GhosttyTerminal::on_data. This fallback
// only fires for chords nsh_base::Terminal does not bind (e.g., Shift+Left, Alt+x, F-keys, Cmd+chords)
// so they clear the pending prefix and flush \x1c instead of leaving Ctrl+\ armed for a later 'n'.
const TERMINAL_FALLBACK_KEYS: string[] = (() => {
  const nshTerminalNative = new Set([
    "alt+left",
    "alt+right",
    "alt+backspace",
    "ctrl+\\",
  ]);
  const bases = [
    "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m",
    "n", "o", "p", "q", "r", "s", "t", "u", "v", "w", "x", "y", "z",
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9",
    "space", "enter", "tab", "backspace", "escape",
    "up", "down", "left", "right", "home", "end", "insert", "delete", "pageup", "pagedown",
    ";", "/", ",", ".", "[", "]", "-", "=", "`", "'", "\\",
    "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f12",
  ];
  const modifiers = [
    "shift+",
    "ctrl+",
    "alt+",
    "mod+",
    "ctrl+shift+",
    "alt+shift+",
    "mod+shift+",
    "ctrl+alt+",
    "mod+alt+",
    "ctrl+alt+shift+",
  ];
  const out: string[] = [];
  for (const base of ["f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f12"]) {
    out.push(base);
  }
  for (const prefix of modifiers) {
    for (const base of bases) {
      // Shift+single printable character or Shift+Tab are handled by the terminal input/view natively.
      if (prefix === "shift+" && (base.length === 1 || base === "tab" || base === "space" || base === "enter")) {
        continue;
      }
      // Ctrl+a..z are handled by nsh_base::Terminal natively.
      if (prefix === "ctrl+" && base.length === 1 && base >= "a" && base <= "z") {
        continue;
      }
      const chord = `${prefix}${base}`;
      if (nshTerminalNative.has(chord)) continue;
      out.push(chord);
    }
  }
  return out;
})();

function nodesToWhichKeyItems(nodes: KeyTreeNode[], registry: ActionRegistry): WhichKeyItem[] {
  const items: WhichKeyItem[] = [];
  for (const node of nodes) {
    if (node.kind === "group") {
      items.push({
        key: node.key,
        keyLabel: node.keyLabel,
        label: node.label,
        isGroup: true,
      });
    } else {
      const available = registry.canRun(node.actionId);
      if (available) {
        items.push({
          key: node.key,
          keyLabel: node.keyLabel,
          label: node.label,
          disabled: false,
        });
      }
    }
  }
  return items;
}

export type PaneShortcut = { key: string; label: string; run: () => void };

export type KeymapEngineOptions = {
  paneShortcuts: () => PaneShortcut[];
  registry: ActionRegistry;
  isModalOpen: () => boolean;
  isSettingsOpen: () => boolean;
  activeHeaderDialog: () => string | undefined;
  onCloseHeaderDialog: (dialog: string) => void;
};

type Shortcut = { key: string; label: string };

const workspaceShortcuts = [
  { key: "w", label: "Workspace", actionId: "nav.workspaces" },
  { key: "m", label: "Inbox", actionId: "nav.inbox" },
  { key: "u", label: "Usage", actionId: "nav.usage" },
] as const;

export function normalModeShortcuts(
  registry: ActionRegistry,
  settingsOpen: boolean,
  actions: PaneShortcut[],
): { pane: Shortcut[]; global: Shortcut[] } {
  const pane = getPaneController(activePane());
  const shortcuts: Shortcut[] = [...actions];
  const global: Shortcut[] = [];
  if (pane?.move) shortcuts.push({ key: "j/k", label: "Move" });
  if (pane?.collapse || pane?.expand) shortcuts.push({ key: "h/l", label: "Fold" });
  if (pane?.activate) shortcuts.push({ key: "o", label: "Open" });
  if (pane?.focusFilter && !actions.some(action => action.key === "s")) shortcuts.push({ key: "/", label: "Filter" });
  if (pane?.primaryInput) shortcuts.push({ key: "i", label: "Insert" });
  for (const [key, label] of Object.entries(pane?.itemShortcutLabels ?? {})) {
    if (!actions.some(action => action.key === key) && pane?.itemActions?.[key] && (pane.canItemAction?.[key]?.() ?? true)) {
      shortcuts.push({ key, label });
    }
  }
  if (!settingsOpen) {
    if (pane?.canItemAction?.y?.()) {
      shortcuts.push({ key: "yy", label: "Allow once" }, { key: "a", label: "Allow session" }, { key: "N", label: "Deny" });
    }
    if (pane?.top) shortcuts.push({ key: "gg", label: "Top" });
    for (const shortcut of workspaceShortcuts) {
      if (registry.canRun(shortcut.actionId)) global.push(shortcut);
    }
    if (!actions.some(action => action.key === "t") && registry.canRun("session.terminal")) global.push({ key: "t", label: "Terminal" });
    global.push({ key: "f", label: "Flash" }, { key: "?", label: "Help" });
  }
  if (pane?.bottom) shortcuts.push({ key: "G", label: "Bottom" });
  return { pane: shortcuts, global };
}

/**
 * Mounts the central keyboard dispatch engine inside the current component scope.
 * Returns a dispose function (pass to `cleanup(...)`).
 */
export function mountKeymapEngine(options: KeymapEngineOptions): () => void {
  const { registry, isModalOpen, isSettingsOpen, activeHeaderDialog, onCloseHeaderDialog } = options;
  const prefixStack = signal<PrefixStackEntry[]>([]);

  const isWorkspaceBlocked = () => isModalOpen() || isSettingsOpen();
  const isGlobalBlocked = () => isWorkspaceBlocked() || Boolean(activeHeaderDialog()) || isRecordingShortcut();

  const runIfUnblocked = (actionId: string) => {
    if (isGlobalBlocked()) return;
    registry.run(actionId);
  };

  effect(() => {
    if (isGlobalBlocked() || navigationMode() !== "normal" || getFocusedTerminalRef()) return;
    const bindings: Record<string, () => void> = {};
    for (const { key, actionId } of workspaceShortcuts) {
      bindings[key] = () => runIfUnblocked(actionId);
    }
    return keymap.bind(bindings, { when: "notEditing" });
  });

  // 1. Always-active desktop chords (both Default and Neovim presets), paused while recording a shortcut
  effect(() => {
    if (isRecordingShortcut()) return;
    return keymap.bind(
      {
        "mod+k": () => {
          if (isWorkspaceBlocked()) return;
          const dialog = activeHeaderDialog();
          if (dialog === "switcher") {
            onCloseHeaderDialog("switcher");
            return;
          }
          if (dialog) return;
          registry.run("palette.open");
        },
        "mod+shift+p": () => {
          if (isWorkspaceBlocked()) return;
          const dialog = activeHeaderDialog();
          if (dialog && dialog !== "switcher") return;
          registry.run("palette.commands");
        },
        [sessionTerminalShortcut]: () => runIfUnblocked("session.terminal"),
        [keybindingsHelpShortcut]: () => {
          if (isWorkspaceBlocked()) return;
          const dialog = activeHeaderDialog();
          if (dialog === "keybindingsHelp") {
            onCloseHeaderDialog("keybindingsHelp");
            return;
          }
          if (dialog) return;
          registry.run("help.keybindings");
        },
        "mod+p": () => runIfUnblocked("search.quickOpen"),
        "mod+shift+f": () => runIfUnblocked("search.code"),
        "mod+f": () => runIfUnblocked("search.filterPane"),
        "mod+`": () => {
          if (isWorkspaceBlocked()) return;
          const dialog = activeHeaderDialog();
          if (dialog === "terminal") {
            onCloseHeaderDialog("terminal");
            return;
          }
          if (dialog) return;
          registry.run("workspace.terminal");
        },
        "mod+[": () => { if (!isModalOpen() && !activeHeaderDialog()) registry.run("nav.back"); },
        "mod+]": () => { if (!isModalOpen() && !activeHeaderDialog()) registry.run("nav.forward"); },
        "mod+shift+a": () => runIfUnblocked("attention.next"),
        "mod+alt+left": () => { if (!isModalOpen() && !activeHeaderDialog()) cyclePaneFocus(-1); },
        "mod+alt+right": () => { if (!isModalOpen() && !activeHeaderDialog()) cyclePaneFocus(1); },
        "mod+b": () => runIfUnblocked("view.toggleSidebar"),
        "mod+alt+b": () => runIfUnblocked("view.toggleInspector"),
        "mod+,": () => runIfUnblocked("nav.settings"),
        "mod+n": () => runIfUnblocked("create.session"),
        "mod+shift+d": () => runIfUnblocked("session.diff"),
        "mod+shift+e": () => runIfUnblocked("session.editor"),
        "mod+1": () => runIfUnblocked("session.thread.1"),
        "mod+2": () => runIfUnblocked("session.thread.2"),
        "mod+3": () => runIfUnblocked("session.thread.3"),
        "mod+4": () => runIfUnblocked("session.thread.4"),
        "mod+5": () => runIfUnblocked("session.thread.5"),
        "mod+6": () => runIfUnblocked("session.thread.6"),
        "mod+7": () => runIfUnblocked("session.thread.7"),
        "mod+8": () => runIfUnblocked("session.thread.8"),
        "mod+9": () => runIfUnblocked("session.thread.9"),
        "mod+=": () => registry.run("view.fontZoomIn"),
        "mod+-": () => registry.run("view.fontZoomOut"),
        "mod+0": () => registry.run("view.fontZoomReset"),
      },
      { when: "always" },
    );
  });

  // 2. Escape closes active header dialog (switcher / terminal / inbox / keybindingsHelp),
  //    except while TERMINAL mode is active inside WorkspaceTerminal so Esc passes raw to PTY.
  effect(() => {
    if (isRecordingShortcut()) return;
    const dialog = activeHeaderDialog();
    if (!dialog) return;
    if (dialog === "terminal" && navigationMode() === "terminal") return;
    if (navigationMode() === "leader") {
      prefixStack.set([]);
      exitLeaderMode();
    } else if (navigationMode() === "hint") {
      cancelHintSession();
    }
    return keymap.bind("escape", () => onCloseHeaderDialog(dialog), {
      when: "always",
      overFocused: true,
    });
  });

  // 3. Neovim NORMAL mode bindings ({ when: "notEditing" })
  effect(() => {
    const preset = navigationPreset();
    const mode = navigationMode();
    const leader = leaderKey();
    const blocked = isModalOpen() || Boolean(activeHeaderDialog()) || isRecordingShortcut();
    if (preset !== "neovim" || mode !== "normal" || blocked) return;

    const openPrefix = (prefixLabel: string, nodes: KeyTreeNode[]) => {
      if (isSettingsOpen()) return;
      const items = nodesToWhichKeyItems(nodes, registry);
      prefixStack.set([{ prefixLabel, nodes }]);
      enterLeaderMode(prefixLabel, items);
    };

    const runPaneAction = (key: string) => {
      clearPendingKeys();
      const action = options.paneShortcuts().find(action => action.key === key);
      if (action) action.run();
      else getActivePaneController()?.itemActions?.[key]?.();
    };

    const focusActivePaneContainer = () => {
      const target = getActivePaneController()?.focusTarget?.();
      if (target) {
        try {
          target.focus();
        } catch {
          // Ignore if unmounted
        }
      }
    };

    const bindings: Record<string, () => void> = {
      "shift+;": () => {
        clearPendingKeys();
        runIfUnblocked("palette.commands");
      },
      "shift+/": () => {
        clearPendingKeys();
        runIfUnblocked("help.keybindings");
      },
      "/": () => {
        clearPendingKeys();
        const ctrl = getActivePaneController();
        if (ctrl?.focusFilter?.() !== true) {
          registry.run("search.filterPane");
        }
      },
      "ctrl+o": () => {
        clearPendingKeys();
        registry.run("nav.back");
      },
      "ctrl+i": () => {
        clearPendingKeys();
        registry.run("nav.forward");
      },
      "ctrl+6": () => {
        clearPendingKeys();
        registry.run("nav.alternate");
      },
      "ctrl+h": () => {
        clearPendingKeys();
        movePaneFocus("left");
      },
      "ctrl+j": () => {
        clearPendingKeys();
        movePaneFocus("down");
      },
      "ctrl+k": () => {
        clearPendingKeys();
        movePaneFocus("up");
      },
      "ctrl+l": () => {
        clearPendingKeys();
        movePaneFocus("right");
      },
      j: () => {
        const count = consumeNumericCount();
        focusActivePaneContainer();
        getActivePaneController()?.move?.(count);
      },
      k: () => {
        const count = consumeNumericCount();
        focusActivePaneContainer();
        getActivePaneController()?.move?.(-count);
      },
      h: () => {
        clearPendingKeys();
        const ctrl = getActivePaneController();
        if (ctrl?.collapse?.() !== true) {
          movePaneFocus("left");
        }
      },
      l: () => {
        clearPendingKeys();
        const ctrl = getActivePaneController();
        if (ctrl?.expand?.() !== true) {
          movePaneFocus("right");
        }
      },
      "ctrl+d": () => {
        clearPendingKeys();
        getActivePaneController()?.halfPage?.(1);
      },
      "ctrl+u": () => {
        clearPendingKeys();
        getActivePaneController()?.halfPage?.(-1);
      },
      "shift+g": () => {
        clearPendingKeys();
        focusActivePaneContainer();
        getActivePaneController()?.bottom?.();
      },
      g: () => openPrefix("g", G_PREFIX_NODES),
      z: () => openPrefix("z", Z_PREFIX_NODES),
      f: () => {
        clearPendingKeys();
        if (!isSettingsOpen()) void startHintSession("activate");
      },
      "shift+f": () => {
        clearPendingKeys();
        if (!isSettingsOpen()) void startHintSession("secondary");
      },
      o: () => {
        clearPendingKeys();
        getActivePaneController()?.activate?.();
      },
      t: () => {
        clearPendingKeys();
        const task = options.paneShortcuts().find(action => action.key === "t");
        if (task) task.run();
        else runIfUnblocked("session.terminal");
      },
      i: () => {
        clearPendingKeys();
        const ctrl = getActivePaneController();
        if (ctrl?.primaryInput?.() !== true && !isSettingsOpen()) {
          getPaneController("center")?.primaryInput?.();
        }
      },
      c: () => runPaneAction("c"),
      "shift+c": () => runPaneAction("C"),
      d: () => runPaneAction("d"),
      e: () => runPaneAction("e"),
      p: () => runPaneAction("p"),
      s: () => runPaneAction("s"),
      r: () => runPaneAction("r"),
      "shift+r": () => runPaneAction("R"),
      v: () => runPaneAction("v"),
      "shift+v": () => runPaneAction("V"),
      x: () => runPaneAction("x"),
      y: () => {
        clearPendingKeys();
        const canApprove = getActivePaneController()?.canItemAction?.["y"]?.() === true;
        openPrefix("y", canApprove ? Y_APPROVAL_PREFIX_NODES : Y_PREFIX_NODES);
      },
      a: () => runPaneAction("a"),
      "shift+m": () => runPaneAction("M"),
      n: () => runPaneAction("n"),
      "shift+n": () => runPaneAction("N"),
      "]": () => openPrefix("]", NEXT_BRACKET_NODES),
      "[": () => openPrefix("[", PREV_BRACKET_NODES),
      escape: () => clearPendingKeys(),
    };

    for (const digit of ["1", "2", "3", "4", "5", "6", "7", "8", "9"]) {
      bindings[digit] = () => appendCountDigit(digit);
    }
    bindings["0"] = () => {
      if (numericCount()) appendCountDigit("0");
    };

    const unbindNormal = keymap.bind(bindings, { when: "notEditing", repeat: true, overFocused: true });

    // Bind leader with forFocus + overFocused so Space enters leader mode even when a button
    // has focus, while respecting when: "notEditing" so text inputs are never intercepted.
    let unbindLeader = () => {};
    try {
      unbindLeader = keymap.bind(
        leader,
        () => openPrefix(formatLeaderBadge(leader), buildLeaderTree(leader)),
        { when: "notEditing", forFocus: true, overFocused: true },
      );
    } catch {
      // Fallback safely if stored leader keystroke is invalid on this platform
    }

    // Bind Return without forFocus so natively focused buttons/controls always keep
    // standard Return activation, while unfocused pane containers activate their cursor item.
    const unbindEnter = keymap.bind(
      "enter",
      () => {
        clearPendingKeys();
        getActivePaneController()?.activate?.();
      },
      { when: "notEditing", overFocused: true },
    );

    return () => {
      unbindNormal();
      unbindLeader();
      unbindEnter();
    };
  });

  // 3b. Neovim INSERT mode: Escape returns to EDITOR-NORMAL inside a Vim editor, or blurs <Input> to NORMAL
  effect(() => {
    const preset = navigationPreset();
    const mode = navigationMode();
    const blocked = isModalOpen() || Boolean(activeHeaderDialog()) || isRecordingShortcut();
    if (preset !== "neovim" || mode !== "insert" || blocked) return;

    return keymap.bind(
      "escape",
      () => {
        const vimEditor = getFocusedVimEditor();
        if (vimEditor) {
          vimEditor.escapeFromInsert();
        } else {
          blurFocusedInput();
        }
      },
      { when: "always", overFocused: true },
    );
  });

  // 3d. Neovim EDITOR-NORMAL / EDITOR-VISUAL / EDITOR-VISUAL-LINE modes
  effect(() => {
    const preset = navigationPreset();
    const mode = navigationMode();
    const leader = leaderKey();
    const blocked = isWorkspaceBlocked() || Boolean(activeHeaderDialog()) || isRecordingShortcut();
    const isEditorMode =
      mode === "editor_normal" || mode === "editor_visual" || mode === "editor_visual_line";
    if (preset !== "neovim" || !isEditorMode || blocked) return;

    const vimEditor = getFocusedVimEditor();
    const openLeader = () => {
      const nodes = buildLeaderTree(leader);
      const items = nodesToWhichKeyItems(nodes, registry);
      prefixStack.set([{ prefixLabel: formatLeaderBadge(leader), nodes }]);
      enterLeaderMode(formatLeaderBadge(leader), items);
    };

    // Case 1: DiffView V-LINE selection (no focused text editor) — strictly scoped to owning pane
    if (!vimEditor) {
      const diffVisual = activeDiffVisual();
      const currentPane = activePane();
      if (!diffVisual || diffVisual.paneId !== currentPane) {
        clearActiveDiffVisual();
        if (mode === "editor_visual_line") {
          setNavigationMode("normal");
        }
        return;
      }

      let pendingG = false;
      const clearG = () => {
        if (pendingG) {
          pendingG = false;
          setPendingKeys("");
        }
      };

      const exitVisual = () => {
        clearG();
        clearActiveDiffVisual();
      };

      const bindings: Record<string, () => void> = {
        j: () => {
          clearG();
          const count = consumeNumericCount();
          getActivePaneController()?.move?.(count);
        },
        k: () => {
          clearG();
          const count = consumeNumericCount();
          getActivePaneController()?.move?.(-count);
        },
        "ctrl+d": () => {
          clearG();
          getActivePaneController()?.halfPage?.(1);
        },
        "ctrl+u": () => {
          clearG();
          getActivePaneController()?.halfPage?.(-1);
        },
        g: () => {
          if (pendingG) {
            clearG();
            getActivePaneController()?.top?.();
          } else {
            pendingG = true;
            setPendingKeys("g");
          }
        },
        "shift+g": () => {
          clearG();
          getActivePaneController()?.bottom?.();
        },
        c: () => {
          clearG();
          getActivePaneController()?.itemActions?.["c"]?.();
        },
        y: () => {
          clearG();
          getActivePaneController()?.itemActions?.["y"]?.();
        },
        v: exitVisual,
        "shift+v": exitVisual,
        escape: exitVisual,
        "ctrl+h": () => {
          exitVisual();
          movePaneFocus("left");
        },
        "ctrl+j": () => {
          exitVisual();
          movePaneFocus("down");
        },
        "ctrl+k": () => {
          exitVisual();
          movePaneFocus("up");
        },
        "ctrl+l": () => {
          exitVisual();
          movePaneFocus("right");
        },
      };
      for (const digit of ["1", "2", "3", "4", "5", "6", "7", "8", "9"]) {
        bindings[digit] = () => {
          clearG();
          appendCountDigit(digit);
        };
      }
      bindings["0"] = () => {
        clearG();
        if (numericCount()) appendCountDigit("0");
      };
      return keymap.bind(bindings, { when: "notEditing", repeat: true, overFocused: true });
    }

    // Case 2: Focused Vim editor (<Editor> in FileEditor or <RichEditor> in WikiEditor) —
    // intercept keys overFocused in EDITOR-NORMAL/VISUAL so nothing leaks into the editor.
    const bindings: Record<string, () => void> = {
      "ctrl+h": () => {
        blurFocusedVimEditor();
        movePaneFocus("left");
      },
      "ctrl+j": () => {
        blurFocusedVimEditor();
        movePaneFocus("down");
      },
      "ctrl+k": () => {
        blurFocusedVimEditor();
        movePaneFocus("up");
      },
      "ctrl+l": () => {
        blurFocusedVimEditor();
        movePaneFocus("right");
      },
      "ctrl+d": () => { vimEditor.handleKey?.("ctrl+d"); },
      "ctrl+u": () => { vimEditor.handleKey?.("ctrl+u"); },
      "ctrl+f": () => { vimEditor.handleKey?.("ctrl+f"); },
      "ctrl+b": () => { vimEditor.handleKey?.("ctrl+b"); },
      "ctrl+r": () => { vimEditor.handleKey?.("ctrl+r"); },
      escape: () => { vimEditor.handleKey?.("escape"); },
      backspace: () => { vimEditor.handleKey?.("backspace"); },
    };

    const editorKeys = [
      ...CONSUMABLE_KEYS,
      "shift+1", "shift+2", "shift+3", "shift+4", "shift+5", "shift+6", "shift+7", "shift+8", "shift+9", "shift+0",
      "shift+-", "shift+=", "shift+[", "shift+]", "shift+\\", "shift+'", "shift+,", "shift+.", "shift+/", "shift+`",
    ];
    for (const k of editorKeys) {
      bindings[k] = () => {
        vimEditor.handleKey?.(k);
      };
    }

    // Bind the configured Leader chord independently of `editorKeys` so modifier leaders
    // (e.g. `ctrl+space`) open LEADER mode cleanly from E-NORMAL in both <Editor> and <RichEditor>.
    if (mode === "editor_normal" && leader) {
      bindings[leader] = () => {
        if (vimEditor.isAwaitingChar?.()) {
          vimEditor.handleKey?.(leader);
        } else {
          openLeader();
        }
      };
    }

    return keymap.bind(bindings, { when: "always", repeat: true, overFocused: true });
  });

  // 3c. Neovim TERMINAL mode: 100% raw PTY passthrough.
  //     Ctrl+\ -> Ctrl+n / n is intercepted natively on GhosttyTerminal's byte stream so
  //     nsh_base::Terminal's own bindings (arrows, Ctrl+Q, Cmd+Left, etc.) always run untouched.
  //     Only the customizable fast single-chord escape (default mod+escape) is bound overFocused.
  effect(() => {
    const preset = navigationPreset();
    const mode = navigationMode();
    const escapeChord = terminalEscapeKey();
    const pending = terminalEscapePending();
    if (preset !== "neovim" || mode !== "terminal") return;

    const unbinds: (() => void)[] = [];

    try {
      unbinds.push(
        keymap.bind(
          escapeChord,
          () => {
            escapeTerminalToNormal();
          },
          { when: "always", overFocused: true },
        ),
      );
    } catch {
      // Ignore invalid platform chord
    }

    if (pending) {
      const flushPending = () => {
        const term = getFocusedTerminalRef();
        if (term) {
          void term.flushEscapePrefix().catch(() => {});
        } else {
          setTerminalEscapePending(false);
        }
      };
      for (const chord of TERMINAL_FALLBACK_KEYS) {
        if (chord === escapeChord || chord === sessionTerminalShortcut) continue;
        try {
          unbinds.push(
            keymap.bind(chord, flushPending, {
              when: "always",
              passThrough: true,
            }),
          );
        } catch {
          // Skip platform-reserved chords (e.g. Cmd+Q on macOS, Alt+F4 on Windows/Linux)
        }
      }
    }

    return () => {
      for (const unbind of unbinds) unbind();
    };
  });

  // 4. Neovim LEADER / Prefix mode bindings, including while a Vim editor owns focus.
  effect(() => {
    const preset = navigationPreset();
    const mode = navigationMode();
    const stack = prefixStack();
    if (preset !== "neovim" || mode !== "leader" || !stack.length || isRecordingShortcut()) return;
    if (isSettingsOpen()) {
      prefixStack.set([]);
      exitLeaderMode();
      return;
    }

    const top = stack[stack.length - 1];
    const nodeByKey = new Map<string, KeyTreeNode>();
    for (const node of top.nodes) {
      if (!nodeByKey.has(node.key)) {
        nodeByKey.set(node.key, node);
      }
    }

    const cancel = () => {
      prefixStack.set([]);
      exitLeaderMode();
    };

    const pop = () => {
      if (stack.length <= 1) {
        cancel();
        return;
      }
      const nextStack = stack.slice(0, -1);
      const prev = nextStack[nextStack.length - 1];
      prefixStack.set(nextStack);
      updateLeaderMode(prev.prefixLabel, nodesToWhichKeyItems(prev.nodes, registry));
    };

    const focusActivePaneContainer = () => {
      const target = getActivePaneController()?.focusTarget?.();
      if (target) {
        try {
          target.focus();
        } catch {
          // Ignore if unmounted
        }
      }
    };

    const bindings: Record<string, () => void> = {
      escape: cancel,
      backspace: pop,
    };

    // Consume all common printable keys so unbound keys cancel cleanly without leaking
    for (const k of CONSUMABLE_KEYS) {
      bindings[k] = cancel;
    }

    // From the 'y' prefix (yf / approval disambiguation), immediately hand off to common NORMAL
    // prefixes (<Leader>, ], [) instead of eating the user's next chord, and allow Enter to
    // immediately confirm pending approval when available.
    if (stack.length === 1 && top.prefixLabel === "y") {
      const switchPrefix = (prefixLabel: string, nodes: KeyTreeNode[]) => {
        const items = nodesToWhichKeyItems(nodes, registry);
        prefixStack.set([{ prefixLabel, nodes }]);
        enterLeaderMode(prefixLabel, items);
      };
      const leader = leaderKey();
      bindings[leader] = () => switchPrefix(formatLeaderBadge(leader), buildLeaderTree(leader));
      bindings["]"] = () => switchPrefix("]", NEXT_BRACKET_NODES);
      bindings["["] = () => switchPrefix("[", PREV_BRACKET_NODES);
      if (nodeByKey.has("y")) {
        bindings.enter = () => {
          cancel();
          getActivePaneController()?.itemActions?.["y"]?.();
        };
      }
    }

    for (const [key, node] of nodeByKey.entries()) {
      bindings[key] = () => {
        if (node.kind === "group") {
          const nextPrefix = `${top.prefixLabel} ${node.keyLabel}`;
          const nextStack = [...stack, { prefixLabel: nextPrefix, nodes: node.children }];
          prefixStack.set(nextStack);
          updateLeaderMode(nextPrefix, nodesToWhichKeyItems(node.children, registry));
        } else {
          cancel();
          if (node.actionId === "approval.allowOnce") {
            getActivePaneController()?.itemActions?.["y"]?.();
          } else {
            registry.run(node.actionId);
          }
        }
      };
    }

    return keymap.bind(bindings, { when: getFocusedVimEditor() ? "always" : "notEditing", overFocused: true });
  });

  // 5. Neovim FLASH spatial hints mode outside text editing.
  effect(() => {
    const preset = navigationPreset();
    const mode = navigationMode();
    if (preset !== "neovim" || mode !== "hint") return;
    if (isWorkspaceBlocked() || Boolean(activeHeaderDialog()) || isRecordingShortcut()) {
      cancelHintSession();
      return;
    }

    const bindings: Record<string, () => void> = {
      escape: () => cancelHintSession(),
      backspace: () => popHintKey(),
    };
    for (const k of CONSUMABLE_KEYS) {
      bindings[k] = () => cancelHintSession();
    }
    for (const ch of HINT_ALPHABET) {
      bindings[ch] = () => { handleHintKey(ch); };
      bindings[`shift+${ch}`] = () => { handleHintKey(ch); };
    }

    return keymap.bind(bindings, { when: "notEditing", overFocused: true });
  });

  return () => {
    prefixStack.set([]);
    exitLeaderMode();
    cancelHintSession();
  };
}
