import { effect, keymap, signal } from "nsh";
import type { ActionRegistry } from "./actionRegistry";
import {
  activeDiffVisual,
  activePane,
  activeShortcutScope,
  appendCountDigit,
  blurFocusedInput,
  blurFocusedVimEditor,
  clearActiveDiffVisual,
  clearPendingKeys,
  consumeNumericCount,
  escapeTerminalToNormal,
  focusedVimEditorKind,
  formatShortcutHint,
  activeBlockingShortcutScope,
  getFocusedTerminalRef,
  getFocusedVimEditor,
  isGlobalActionAllowedByScope,
  isRecordingShortcut,
  keybindingsHelpShortcut,
  navigationMode,
  navigationPreset,
  numericCount,
  setNavigationMode,
  setPendingKeys,
  setTerminalEscapePending,
  sessionTerminalShortcut,
  terminalEscapeKey,
  terminalEscapePending,
  type StatusBarShortcut,
  type StatusBarShortcuts,
} from "./navigationStore";
import {
  cyclePaneFocus,
  getActivePaneController,
  getPaneController,
  movePaneFocus,
} from "./paneRegistry";

type NormalPrefix = "" | "g" | "z" | "[" | "]";

type PrefixBinding = {
  key: string;
  keyLabel: string;
  label: string;
  actionId: string;
};

const _pendingPrefix = signal<NormalPrefix>("");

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

const PREFIX_BINDINGS: Record<Exclude<NormalPrefix, "">, PrefixBinding[]> = {
  g: [
    { key: "g", keyLabel: "g", label: "Top", actionId: "pane.top" },
    { key: "c", keyLabel: "c", label: "Sessions", actionId: "nav.sessions" },
    { key: "t", keyLabel: "t", label: "Tasks", actionId: "nav.tasks" },
    { key: "p", keyLabel: "p", label: "PRs", actionId: "nav.pullRequests" },
    { key: "a", keyLabel: "a", label: "Artifacts", actionId: "nav.artifacts" },
    { key: "r", keyLabel: "r", label: "Editor", actionId: "nav.repositories" },
    { key: "d", keyLabel: "d", label: "Diff", actionId: "session.diff" },
    { key: "e", keyLabel: "e", label: "Session editor", actionId: "session.editor" },
  ],
  z: [
    { key: "a", keyLabel: "a", label: "Toggle fold", actionId: "pane.toggleFold" },
    { key: "c", keyLabel: "c", label: "Collapse", actionId: "pane.collapse" },
    { key: "o", keyLabel: "o", label: "Expand", actionId: "pane.expand" },
  ],
  "]": [
    { key: "a", keyLabel: "a", label: "Next attention", actionId: "attention.next" },
    { key: "c", keyLabel: "c", label: "Next hunk", actionId: "pane.nextChange" },
    { key: "f", keyLabel: "f", label: "Next file", actionId: "pane.nextFile" },
    { key: "m", keyLabel: "m", label: "Next turn", actionId: "pane.nextSemantic" },
    { key: "t", keyLabel: "t", label: "Next thread", actionId: "session.thread.next" },
  ],
  "[": [
    { key: "a", keyLabel: "a", label: "Prev attention", actionId: "attention.prev" },
    { key: "c", keyLabel: "c", label: "Prev hunk", actionId: "pane.prevChange" },
    { key: "f", keyLabel: "f", label: "Prev file", actionId: "pane.prevFile" },
    { key: "m", keyLabel: "m", label: "Prev turn", actionId: "pane.prevSemantic" },
    { key: "t", keyLabel: "t", label: "Prev thread", actionId: "session.thread.prev" },
  ],
};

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

export type PaneShortcut = { key: string; label: string; run: () => void };

export type KeymapEngineOptions = {
  paneShortcuts: () => PaneShortcut[];
  registry: ActionRegistry;
  isModalOpen: () => boolean;
  isSettingsOpen: () => boolean;
  onCloseSettings?: () => void;
  isGlobalSpace?: () => boolean;
  activeHeaderDialog: () => string | undefined;
  onCloseHeaderDialog: (dialog: string) => void;
  onCommandLine: () => void;
};

const workspaceShortcuts = [
  { key: "w", label: "Workspace", actionId: "nav.workspaces" },
  { key: "m", label: "Inbox", actionId: "nav.inbox" },
  { key: "u", label: "Usage", actionId: "nav.usage" },
] as const;

const HEADER_DIALOG_SCOPE_IDS: Record<string, string> = {
  switcher: "command-palette",
  terminal: "workspace-terminal",
  keybindingsHelp: "keybindings-help",
  inbox: "inbox-popover",
  usage: "usage-popover",
};

function resolveScopedTerminalActionId(registry: ActionRegistry): "session.terminal" | "repo.terminal" | null {
  if (registry.canRun("session.terminal")) return "session.terminal";
  if (registry.canRun("repo.terminal")) return "repo.terminal";
  return null;
}

function availablePrefixBindings(prefix: Exclude<NormalPrefix, "">, registry: ActionRegistry): PrefixBinding[] {
  const pane = getActivePaneController();
  return PREFIX_BINDINGS[prefix].filter((item) => {
    if (item.actionId === "pane.top") return Boolean(pane?.top);
    if (item.actionId === "pane.collapse") return Boolean(pane?.collapse);
    if (item.actionId === "pane.expand") return Boolean(pane?.expand);
    if (item.actionId === "pane.toggleFold") return Boolean(pane?.toggleFold);
    if (item.actionId === "pane.nextSemantic") return Boolean(pane?.nextSemantic);
    if (item.actionId === "pane.prevSemantic") return Boolean(pane?.prevSemantic);
    return registry.canRun(item.actionId);
  });
}

export function resolveStatusBarShortcuts(
  registry: ActionRegistry,
  settingsOpen: boolean,
  actions: PaneShortcut[],
): StatusBarShortcuts {
  if (isRecordingShortcut()) {
    return {
      left: [{ key: "key", label: "Press shortcut" }],
      right: [{ key: "esc", label: "Cancel" }],
    };
  }

  const scope = activeShortcutScope();
  if (scope) {
    return scope.shortcuts();
  }

  const mode = navigationMode();

  if (mode === "terminal") {
    return {
      left: [],
      right: [{ key: formatShortcutHint(terminalEscapeKey()), label: "Normal" }],
    };
  }

  if (mode === "insert") {
    const left: StatusBarShortcut[] = [];
    if (focusedVimEditorKind()) {
      left.push({ key: keymap.label("mod+s"), label: "Save" });
    }
    return {
      left,
      right: [{ key: "esc", label: "Normal" }],
    };
  }

  if (mode === "editor_normal") {
    const kind = focusedVimEditorKind();
    const left: StatusBarShortcut[] = kind === "rich"
      ? [
          { key: "i/a/o", label: "Insert" },
          { key: "h/j/k/l", label: "Move" },
          { key: "w/b", label: "Word" },
          { key: "dd", label: "Delete" },
          { key: "u/⌃r", label: "Undo/Redo" },
          { key: keymap.label("mod+s"), label: "Save" },
        ]
      : [
          { key: "i/a/o", label: "Insert" },
          { key: "h/j/k/l", label: "Move" },
          { key: "w/b", label: "Word" },
          { key: "v/V", label: "Visual" },
          { key: "d/c/y", label: "Edit" },
          { key: "u/⌃r", label: "Undo/Redo" },
          { key: "/", label: "Search" },
          { key: ":", label: "Cmd" },
          { key: keymap.label("mod+s"), label: "Save" },
        ];
    return {
      left,
      right: [
        { key: "⌃h/j/k/l", label: "Pane" },
        { key: "esc", label: "Clear" },
      ],
    };
  }

  if (mode === "editor_visual") {
    return {
      left: [
        { key: "h/j/k/l", label: "Extend" },
        { key: "d", label: "Delete" },
        { key: "c", label: "Change" },
        { key: "y", label: "Yank" },
      ],
      right: [{ key: "esc", label: "E-Normal" }],
    };
  }

  if (mode === "editor_visual_line") {
    if (activeDiffVisual()) {
      return {
        left: [
          { key: "j/k", label: "Extend" },
          { key: "gg/G", label: "Top/Bottom" },
          { key: "c", label: "Attach" },
          { key: "y", label: "Yank" },
        ],
        right: [{ key: "esc", label: "Normal" }],
      };
    }
    return {
      left: [
        { key: "j/k", label: "Extend" },
        { key: "d", label: "Delete" },
        { key: "c", label: "Change" },
        { key: "y", label: "Yank" },
      ],
      right: [{ key: "esc", label: "E-Normal" }],
    };
  }

  // NORMAL mode
  const prefix = _pendingPrefix();
  if (prefix) {
    const items = availablePrefixBindings(prefix, registry);
    return {
      left: items.map((item) => ({ key: item.keyLabel, label: item.label })),
      right: [{ key: "esc", label: "Cancel" }],
    };
  }

  const pane = getPaneController(activePane());
  const left: StatusBarShortcut[] = [];
  const right: StatusBarShortcut[] = [];
  if (pane?.primaryInput) left.push({ key: "i", label: "Insert" });
  if (settingsOpen) {
    right.push({ key: "⌃h/l", label: "Pane" }, { key: "esc", label: "Close" });
  } else if (!actions.some(({ key }) => key === "t") && registry.canRun("workspace.terminal")) {
    right.push({ key: "t", label: "Terminal" });
  }

  // A focused approval takes precedence over general session actions.
  const items: StatusBarShortcut[] = [];
  for (const [key, label] of Object.entries(pane?.itemShortcutLabels ?? {})) {
    if (!actions.some((action) => action.key === key) && pane?.itemActions?.[key] && (pane.canItemAction?.[key]?.() ?? true)) {
      items.push({ key, label });
    }
  }
  if (pane?.primaryInput) left.push(...items);
  if (pane?.move) left.push({ key: "j/k", label: "Move" });
  const search = actions.find(({ key }) => key === "s");
  if (search) left.push(search);
  else if (pane?.focusFilter) left.push({ key: "/", label: "Filter" });
  left.push(...actions.filter((action) => action !== search));
  if (!pane?.primaryInput) left.push(...items);
  if (pane?.activate) left.push({ key: "o", label: "Open" });
  if (pane?.collapse || pane?.expand) left.push({ key: "h/l", label: "Fold" });
  if (pane?.nextChange) left.push({ key: "]c/[c", label: "Hunk" });
  if (pane?.nextFile) left.push({ key: "]f/[f", label: "File" });
  if (pane?.toggleFold) left.push({ key: "za", label: "Fold" });

  return { left: left.slice(0, 5 - right.length), right };
}

/**
 * Mounts the central keyboard dispatch engine inside the current component scope.
 * Returns a dispose function (pass to `cleanup(...)`).
 */
export function mountKeymapEngine(options: KeymapEngineOptions): () => void {
  const { registry, isModalOpen, isSettingsOpen, activeHeaderDialog, onCloseHeaderDialog } = options;

  type GlobalShortcutEligibility = {
    actionId?: string;
    allowInSettings?: boolean;
    toggleHeaderDialog?: string;
  };

  const canRunGlobalShortcut = (opts?: GlobalShortcutEligibility): boolean => {
    if (isRecordingShortcut() || isModalOpen()) return false;
    if (!opts?.allowInSettings && isSettingsOpen()) return false;
    const dialog = activeHeaderDialog();
    if (dialog && dialog !== opts?.toggleHeaderDialog) return false;
    return isGlobalActionAllowedByScope(opts?.actionId);
  };

  const isGlobalBlocked = () => !canRunGlobalShortcut();

  const runGlobalShortcut = (actionId: string, opts?: Omit<GlobalShortcutEligibility, "actionId">) => {
    if (!canRunGlobalShortcut({ ...opts, actionId })) return;
    if (opts?.toggleHeaderDialog && activeHeaderDialog() === opts.toggleHeaderDialog && actionId !== "palette.commands") {
      onCloseHeaderDialog(opts.toggleHeaderDialog);
      return;
    }
    registry.run(actionId);
  };

  const runIfUnblocked = (actionId: string) => runGlobalShortcut(actionId);

  const clearPrefix = () => {
    if (_pendingPrefix()) {
      _pendingPrefix.set("");
    }
    clearPendingKeys();
  };

  // Clear pending prefix if we leave NORMAL mode or become blocked.
  effect(() => {
    const blocked = !canRunGlobalShortcut({ allowInSettings: true });
    if (navigationMode() !== "normal" || blocked) {
      if (_pendingPrefix()) {
        _pendingPrefix.set("");
        clearPendingKeys();
      }
    }
  });

  // 0. Quick workspace utility shortcuts (Neovim NORMAL mode only, when not editing and unblocked)
  effect(() => {
    if (navigationPreset() !== "neovim" || isGlobalBlocked() || navigationMode() !== "normal" || getFocusedTerminalRef()) return;
    if (_pendingPrefix()) return;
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
        "mod+k": () => runGlobalShortcut("search.filterPane"),
        "mod+j": () => runGlobalShortcut("palette.open", { toggleHeaderDialog: "switcher" }),
        "mod+shift+p": () => runGlobalShortcut("palette.commands", { toggleHeaderDialog: "switcher" }),
        [sessionTerminalShortcut]: () => {
          const actionId = resolveScopedTerminalActionId(registry);
          if (actionId) runGlobalShortcut(actionId, { toggleHeaderDialog: "terminal" });
        },
        [keybindingsHelpShortcut]: () => runGlobalShortcut("help.keybindings", { toggleHeaderDialog: "keybindingsHelp" }),
        "mod+p": () => runGlobalShortcut("search.quickOpen"),
        "mod+shift+f": () => runGlobalShortcut("search.code"),
        "mod+f": () => runGlobalShortcut("search.filterPane"),
        "mod+`": () => runGlobalShortcut("workspace.terminal", { toggleHeaderDialog: "terminal" }),
        "mod+[": () => runGlobalShortcut("nav.back", { allowInSettings: true }),
        "mod+]": () => runGlobalShortcut("nav.forward", { allowInSettings: true }),
        "mod+shift+a": () => runGlobalShortcut("attention.next"),
        "mod+alt+left": () => {
          if (canRunGlobalShortcut({ allowInSettings: true })) cyclePaneFocus(-1);
        },
        "mod+alt+right": () => {
          if (canRunGlobalShortcut({ allowInSettings: true })) cyclePaneFocus(1);
        },
        "mod+b": () => runGlobalShortcut("view.toggleSidebar"),
        "mod+\\": () => runGlobalShortcut("view.toggleInspector"),
        "mod+.": () => runGlobalShortcut("view.toggleZen"),
        "mod+shift+i": () => runGlobalShortcut("nav.inbox", { toggleHeaderDialog: "inbox" }),
        "mod+shift+u": () => runGlobalShortcut("nav.usage", { toggleHeaderDialog: "usage" }),
        "mod+shift+o": () => runGlobalShortcut("nav.workspaces"),
        "mod+,": () => runGlobalShortcut("nav.settings"),
        "mod+n": () => runGlobalShortcut("create.session"),
        "mod+shift+d": () => runGlobalShortcut("session.diff"),
        "mod+shift+e": () => runGlobalShortcut("session.editor"),
        "mod+1": () => runGlobalShortcut(options.isGlobalSpace?.() ? "nav.generalChats" : "nav.sessions"),
        "mod+2": () => runGlobalShortcut(options.isGlobalSpace?.() ? "nav.wiki" : "nav.tasks"),
        "mod+3": () => runGlobalShortcut(options.isGlobalSpace?.() ? "nav.tools" : "nav.pullRequests"),
        "mod+4": () => runGlobalShortcut("nav.artifacts"),
        "mod+5": () => runGlobalShortcut("nav.repositories"),
        "mod+alt+1": () => runGlobalShortcut("session.thread.1"),
        "mod+alt+2": () => runGlobalShortcut("session.thread.2"),
        "mod+alt+3": () => runGlobalShortcut("session.thread.3"),
        "mod+alt+4": () => runGlobalShortcut("session.thread.4"),
        "mod+alt+5": () => runGlobalShortcut("session.thread.5"),
        "mod+alt+6": () => runGlobalShortcut("session.thread.6"),
        "mod+alt+7": () => runGlobalShortcut("session.thread.7"),
        "mod+alt+8": () => runGlobalShortcut("session.thread.8"),
        "mod+alt+9": () => runGlobalShortcut("session.thread.9"),
        "mod+=": () => registry.run("view.fontZoomIn"),
        "mod+-": () => registry.run("view.fontZoomOut"),
        "mod+0": () => registry.run("view.fontZoomReset"),
      },
      { when: "always" },
    );
  });

  // 2. Escape closes active header dialog (switcher / terminal / inbox / usage / keybindingsHelp),
  //    except while TERMINAL mode is active inside WorkspaceTerminal so Esc passes raw to PTY,
  //    or when a nested blocking scope is active on top of the header dialog.
  effect(() => {
    if (isRecordingShortcut()) return;
    const dialog = activeHeaderDialog();
    if (!dialog) return;
    if (dialog === "terminal" && navigationMode() === "terminal") return;
    const expectedScopeId = HEADER_DIALOG_SCOPE_IDS[dialog];
    return keymap.bind("escape", () => {
      const topBlocking = activeBlockingShortcutScope();
      if (topBlocking && expectedScopeId && topBlocking.id !== expectedScopeId) return;
      onCloseHeaderDialog(dialog);
    }, {
      when: "always",
      overFocused: true,
    });
  });

  let justExitedInsert = false;

  // 3. Neovim NORMAL mode bindings ({ when: "notEditing" })
  effect(() => {
    const preset = navigationPreset();
    const mode = navigationMode();
    const prefix = _pendingPrefix();
    const blocked = !canRunGlobalShortcut({ allowInSettings: true });
    if (preset !== "neovim" || mode !== "normal" || blocked) return;

    // 3a. Active 2-key motion prefix (g / z / [ / ])
    if (prefix) {
      const items = availablePrefixBindings(prefix, registry);
      const bindings: Record<string, () => void> = {
        escape: clearPrefix,
        backspace: clearPrefix,
      };
      for (const k of CONSUMABLE_KEYS) {
        bindings[k] = clearPrefix;
      }
      for (const item of items) {
        bindings[item.key] = () => {
          clearPrefix();
          registry.run(item.actionId);
        };
      }
      return keymap.bind(bindings, { when: "notEditing", overFocused: true });
    }

    const startPrefix = (next: Exclude<NormalPrefix, "">) => {
      if (isSettingsOpen() && next !== "g") return;
      clearPendingKeys();
      _pendingPrefix.set(next);
      setPendingKeys(next);
    };

    const runPaneAction = (key: string) => {
      clearPrefix();
      const action = options.paneShortcuts().find((a) => a.key === key);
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
        clearPrefix();
        if (!isGlobalBlocked()) options.onCommandLine();
      },
      "shift+/": () => {
        clearPrefix();
        runIfUnblocked("help.keybindings");
      },
      "/": () => {
        clearPrefix();
        const ctrl = getActivePaneController();
        if (ctrl?.focusFilter?.() !== true) {
          registry.run("search.filterPane");
        }
      },
      "ctrl+o": () => {
        clearPrefix();
        registry.run("nav.back");
      },
      "ctrl+i": () => {
        clearPrefix();
        registry.run("nav.forward");
      },
      "ctrl+6": () => {
        clearPrefix();
        registry.run("nav.alternate");
      },
      "ctrl+h": () => {
        clearPrefix();
        movePaneFocus("left");
      },
      "ctrl+j": () => {
        clearPrefix();
        movePaneFocus("down");
      },
      "ctrl+k": () => {
        clearPrefix();
        movePaneFocus("up");
      },
      "ctrl+l": () => {
        clearPrefix();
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
        clearPrefix();
        const ctrl = getActivePaneController();
        if (ctrl?.collapse?.() !== true) {
          movePaneFocus("left");
        }
      },
      l: () => {
        clearPrefix();
        const ctrl = getActivePaneController();
        if (ctrl?.expand?.() !== true) {
          movePaneFocus("right");
        }
      },
      "ctrl+d": () => {
        clearPrefix();
        getActivePaneController()?.halfPage?.(1);
      },
      "ctrl+u": () => {
        clearPrefix();
        getActivePaneController()?.halfPage?.(-1);
      },
      "shift+g": () => {
        clearPrefix();
        focusActivePaneContainer();
        getActivePaneController()?.bottom?.();
      },
      g: () => startPrefix("g"),
      z: () => startPrefix("z"),
      o: () => {
        clearPrefix();
        getActivePaneController()?.activate?.();
      },
      t: () => {
        clearPrefix();
        const task = options.paneShortcuts().find((action) => action.key === "t");
        if (task) task.run();
        else runIfUnblocked("workspace.terminal");
      },
      i: () => {
        clearPrefix();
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
      y: () => runPaneAction("y"),
      a: () => runPaneAction("a"),
      "shift+m": () => runPaneAction("M"),
      n: () => runPaneAction("n"),
      "shift+n": () => runPaneAction("N"),
      "]": () => startPrefix("]"),
      "[": () => startPrefix("["),
      escape: () => {
        if (justExitedInsert) return;
        if (_pendingPrefix() || numericCount()) clearPrefix();
        else if (isSettingsOpen()) options.onCloseSettings?.();
      },
    };

    for (const digit of ["1", "2", "3", "4", "5", "6", "7", "8", "9"]) {
      bindings[digit] = () => appendCountDigit(digit);
    }
    bindings["0"] = () => {
      if (numericCount()) appendCountDigit("0");
    };

    const unbindNormal = keymap.bind(bindings, { when: "notEditing", repeat: true, overFocused: true });

    // Bind Return without forFocus so natively focused buttons/controls always keep
    // standard Return activation, while unfocused pane containers activate their cursor item.
    const unbindEnter = keymap.bind(
      "enter",
      () => {
        clearPrefix();
        getActivePaneController()?.activate?.();
      },
      { when: "notEditing", overFocused: true },
    );

    return () => {
      unbindNormal();
      unbindEnter();
    };
  });

  // 3b. Neovim INSERT mode: Escape returns to EDITOR-NORMAL inside a Vim editor, or blurs <Input> to NORMAL
  effect(() => {
    const preset = navigationPreset();
    const mode = navigationMode();
    const blocked = !canRunGlobalShortcut({ allowInSettings: true });
    if (preset !== "neovim" || mode !== "insert" || blocked) return;

    return keymap.bind(
      "escape",
      () => {
        justExitedInsert = true;
        queueMicrotask(() => { justExitedInsert = false; });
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

  // 3c. Neovim EDITOR-NORMAL / EDITOR-VISUAL / EDITOR-VISUAL-LINE modes
  effect(() => {
    const preset = navigationPreset();
    const mode = navigationMode();
    const blocked = isGlobalBlocked();
    const isEditorMode =
      mode === "editor_normal" || mode === "editor_visual" || mode === "editor_visual_line";
    if (preset !== "neovim" || !isEditorMode || blocked) return;

    const vimEditor = getFocusedVimEditor();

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

    return keymap.bind(bindings, { when: "always", repeat: true, overFocused: true });
  });

  // 3d. Neovim TERMINAL mode: 100% raw PTY passthrough.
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

  return () => {
    clearPrefix();
  };
}
