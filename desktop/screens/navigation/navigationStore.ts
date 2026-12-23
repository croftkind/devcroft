import { Storage, batch, computed, keymap, signal, type InputRef, type KeyEvent, type ViewRef } from "nsh";
import type { GhosttyTerminalRef } from "devcroft-next/native";

export type KeybindingPreset = "default" | "neovim";

export const sessionTerminalShortcut = "mod+/";
export const keybindingsHelpShortcut = "mod+shift+/";

export type NavigationMode =
  | "normal"
  | "insert"
  | "terminal"
  | "editor_normal"
  | "editor_visual"
  | "editor_visual_line";

export type PaneId =
  | "sidebar"
  | "center"
  | "inspector"
  | "terminal"
  | "diff-files"
  | "diff-body"
  | "editor-tree"
  | "editor-code"
  | "pr-list"
  | "pr-diff"
  | "pr-chat"
  | "wiki-tree"
  | "wiki-body"
  | "settings-nav"
  | "settings-body";

export type StatusBarShortcut = {
  key: string;
  label: string;
};

export type StatusBarShortcuts = {
  left: StatusBarShortcut[];
  right: StatusBarShortcut[];
};

export type ShortcutScope = {
  id: string;
  shortcuts: () => StatusBarShortcuts;
  /** Blocks global shortcuts while active (default true). */
  blocksGlobal?: boolean;
  /**
   * Global action IDs explicitly allowed while this scope is the topmost
   * blocking scope (for example, a dialog's own toggle shortcut).
   */
  allowGlobalActions?: readonly string[];
};

export type FeedbackToast = {
  message: string;
  tone: "info" | "success" | "error";
};

export type JumplistLocation = {
  key: string;
  label: string;
  workspaceId?: string;
  page: string;
  entryId?: string;
  conversationId?: string;
  tool?: "diff" | "editor" | "terminal";
  toolRepoId?: string;
  diffMode?: string;
  diffAttemptId?: string;
  pullRequestId?: string;
  artifactId?: string;
  artifactRev?: number;
  wikiSlug?: string;
  settingsSection?: string;
};

export type JumplistState = {
  entries: JumplistLocation[];
  index: number;
  lastLocation: JumplistLocation | null;
};

export const DEFAULT_PRESET: KeybindingPreset = "default";
export const DEFAULT_TERMINAL_ESCAPE_KEY = "mod+escape";

export const TERMINAL_ESCAPE_PRESETS = [
  { key: "mod+escape", label: "⌘Esc" },
  { key: "ctrl+escape", label: "⌃Esc" },
  { key: "alt+escape", label: "⌥Esc" },
  { key: "mod+shift+escape", label: "⇧⌘Esc" },
] as const;

const PRESET_STORAGE_KEY = "devcroft.nav.preset";
const TERMINAL_ESCAPE_STORAGE_KEY = "devcroft.nav.terminalEscape";
const MAX_JUMPLIST_ENTRIES = 100;

const RESERVED_OS_CHORDS = new Set([
  "mod+q",
  "mod+h",
  "mod+m",
  "alt+mod+h",
  "ctrl+mod+f",
  "ctrl+q",
  "alt+f4",
  "f11",
]);

const MODIFIER_ALIAS: Record<string, "ctrl" | "alt" | "mod" | "shift"> = {
  ctrl: "ctrl",
  control: "ctrl",
  alt: "alt",
  opt: "alt",
  option: "alt",
  mod: "mod",
  cmd: "mod",
  command: "mod",
  cmdorctrl: "mod",
  meta: "mod",
  super: "mod",
  win: "mod",
  shift: "shift",
};

const MODIFIER_ORDER: Record<"ctrl" | "alt" | "mod" | "shift", number> = {
  ctrl: 0,
  alt: 1,
  mod: 2,
  shift: 3,
};

function canonicalChordKey(normalized: string): string {
  const parts = normalized.split("+").filter(Boolean);
  if (parts.length <= 1) return normalized;
  const base = parts[parts.length - 1];
  const mods = new Set<"ctrl" | "alt" | "mod" | "shift">();
  for (let i = 0; i < parts.length - 1; i++) {
    const mapped = MODIFIER_ALIAS[parts[i]];
    if (!mapped) return normalized;
    mods.add(mapped);
  }
  const sorted = [...mods].sort((a, b) => MODIFIER_ORDER[a] - MODIFIER_ORDER[b]);
  return `${sorted.join("+")}+${base}`;
}

const MODIFIER_ONLY_KEYS = new Set([
  "Shift",
  "Control",
  "Alt",
  "Meta",
  "OS",
  "Super",
  "AltGraph",
  "CapsLock",
  "NumLock",
  "ScrollLock",
  "Dead",
  "Unidentified",
  "",
]);

const NAMED_KEY_MAP: Record<string, string> = {
  " ": "space",
  Spacebar: "space",
  Escape: "escape",
  Enter: "enter",
  Return: "enter",
  Tab: "tab",
  Backspace: "backspace",
  Delete: "delete",
  Insert: "insert",
  Home: "home",
  End: "end",
  PageUp: "pageup",
  PageDown: "pagedown",
  ArrowUp: "up",
  ArrowDown: "down",
  ArrowLeft: "left",
  ArrowRight: "right",
};

const SHIFTED_SYMBOL_TO_BASE: Record<string, string> = {
  "!": "1",
  "@": "2",
  "#": "3",
  "$": "4",
  "%": "5",
  "^": "6",
  "&": "7",
  "*": "8",
  "(": "9",
  ")": "0",
  "_": "-",
  "+": "=",
  "{": "[",
  "}": "]",
  "|": "\\",
  ":": ";",
  "\"": "'",
  "<": ",",
  ">": ".",
  "?": "/",
  "~": "`",
};

/**
 * Converts a live NSH `KeyEvent` into a canonical keystroke string (e.g. `"mod+escape"`,
 * `"ctrl+space"`, `","`, `"f11"`), or returns `null` for modifier-only / unidentified events.
 */
export function keyEventToKeystroke(event: Pick<KeyEvent, "key" | "modifiers">): string | null {
  const rawKey = event.key ?? "";
  if (MODIFIER_ONLY_KEYS.has(rawKey)) return null;

  let base = NAMED_KEY_MAP[rawKey];
  let impliedShift = false;
  if (!base) {
    if (/^F(?:[1-9]|1\d|2[0-4])$/i.test(rawKey)) {
      base = rawKey.toLowerCase();
    } else if (SHIFTED_SYMBOL_TO_BASE[rawKey]) {
      base = SHIFTED_SYMBOL_TO_BASE[rawKey];
      impliedShift = true;
    } else if (rawKey.length === 1) {
      base = rawKey.toLowerCase();
    } else {
      return null;
    }
  }

  const mods: string[] = [];
  if (event.modifiers.platform) mods.push("mod");
  if (event.modifiers.control) mods.push("ctrl");
  if (event.modifiers.alt) mods.push("alt");
  if (event.modifiers.shift || impliedShift) mods.push("shift");

  return mods.length ? `${mods.join("+")}+${base}` : base;
}

export function normalizeKeystroke(raw: string): string {
  return raw.trim().toLowerCase().replace(/\s+/g, "");
}

export function validateKeystroke(raw: string): { valid: true; normalized: string; label: string } | { valid: false; error: string } {
  const normalized = normalizeKeystroke(raw);
  if (!normalized) {
    return { valid: false, error: "Keystroke cannot be empty." };
  }
  if (RESERVED_OS_CHORDS.has(canonicalChordKey(normalized))) {
    return { valid: false, error: "This shortcut is reserved by the operating system." };
  }
  try {
    const label = keymap.label(normalized);
    return { valid: true, normalized, label };
  } catch {
    return { valid: false, error: `Invalid keystroke "${raw}". Try formats like "mod+escape", "ctrl+escape", or "alt+escape".` };
  }
}

export function validateTerminalEscapeKey(raw: string): { valid: true; normalized: string; label: string } | { valid: false; error: string } {
  const base = validateKeystroke(raw);
  if (!base.valid) return base;
  const hasModifier = /(?:^|\+)(?:mod|cmd|command|meta|super|win|ctrl|control|alt|opt|option)\+/.test(base.normalized);
  const isFunctionKey = /^f(?:[1-9]|1\d|2[0-4])$/.test(base.normalized);
  if (!hasModifier && !isFunctionKey) {
    return {
      valid: false,
      error: `Terminal escape "${raw}" must include a modifier (e.g. "mod+escape", "ctrl+escape", "alt+escape") or a function key so typing and bare Esc still reach the terminal.`,
    };
  }
  return base;
}

const NAMED_KEY_RE = /^(?:space|enter|escape|tab|backspace|delete|insert|up|down|left|right|home|end|pageup|pagedown|plus|minus|equal|f(?:[1-9]|1\d|2[0-4]))$/i;

export function formatShortcutHint(shortcut: string | undefined): string {
  if (!shortcut) return "";
  if (!shortcut.includes("+") && !NAMED_KEY_RE.test(shortcut)) {
    return shortcut;
  }
  try {
    return keymap.label(shortcut);
  } catch {
    return shortcut;
  }
}

// --- Persisted preference signals ---
const _preset = signal<KeybindingPreset>(DEFAULT_PRESET);
const _terminalEscapeKey = signal<string>(DEFAULT_TERMINAL_ESCAPE_KEY);

// --- Live navigation state machine signals ---
const _mode = signal<NavigationMode>("normal");
const _activePane = signal<PaneId>("center");
const _pendingKeys = signal<string>("");
const _count = signal<string>("");
const _jumplist = signal<JumplistState>({ entries: [], index: -1, lastLocation: null });
const _terminalEscapePending = signal<boolean>(false);
const _recordingShortcut = signal<boolean>(false);
const _shortcutScopes = signal<ShortcutScope[]>([]);
const _focusedVimEditorKind = signal<"code" | "rich" | null>(null);
const _feedbackToast = signal<FeedbackToast | null>(null);

let toastTimer: ReturnType<typeof setTimeout> | undefined;

export function showToast(message: string, tone: FeedbackToast["tone"] = "info", durationMs = 1600): void {
  if (toastTimer !== undefined) {
    clearTimeout(toastTimer);
    toastTimer = undefined;
  }
  _feedbackToast.set({ message, tone });
  toastTimer = setTimeout(() => {
    toastTimer = undefined;
    _feedbackToast.set(null);
  }, durationMs);
}

export const feedbackToast = () => _feedbackToast();

export function registerShortcutScope(scope: ShortcutScope): () => void {
  _shortcutScopes.update((prev) => [...prev.filter((s) => s !== scope), scope]);
  return () => {
    _shortcutScopes.update((prev) => prev.filter((s) => s !== scope));
  };
}

export const activeShortcutScope = computed<ShortcutScope | undefined>(() => {
  const scopes = _shortcutScopes();
  return scopes.length ? scopes[scopes.length - 1] : undefined;
});

export const blockingShortcutScopes = computed<ShortcutScope[]>(() =>
  _shortcutScopes().filter((scope) => scope.blocksGlobal !== false),
);

export const activeBlockingShortcutScope = computed<ShortcutScope | undefined>(() => {
  const scopes = blockingShortcutScopes();
  return scopes.length ? scopes[scopes.length - 1] : undefined;
});

export const isGlobalShortcutBlockedByScope = computed<boolean>(() =>
  Boolean(activeBlockingShortcutScope()),
);

export function isGlobalActionAllowedByScope(actionId?: string): boolean {
  const topBlocking = activeBlockingShortcutScope();
  if (!topBlocking) return true;
  if (!actionId) return false;
  return Boolean(topBlocking.allowGlobalActions?.includes(actionId));
}

export const isRecordingShortcut = () => _recordingShortcut();
export function setRecordingShortcut(recording: boolean): void {
  _recordingShortcut.set(recording);
}

export type ActiveVimEditor = {
  kind: "code" | "rich";
  paneId: PaneId;
  handleKey?: (key: string) => boolean;
  isAwaitingChar?: () => boolean;
  escapeFromInsert: () => void;
  blur: () => void;
};

export type ActiveDiffVisual = {
  paneId: PaneId;
  clear: () => void;
};

const _activeDiffVisual = signal<ActiveDiffVisual | null>(null);

let restoringJumpDepth = 0;
let focusedInputRef: InputRef | null = null;
let focusedVimEditor: ActiveVimEditor | null = null;
let focusedTerminalRef: GhosttyTerminalRef | null = null;
let focusedTerminalOnEscape: (() => void) | null = null;
let normalFocusSink: ViewRef | null = null;
let terminalReturnPane: PaneId = "center";

export function registerNormalFocusSink(node: ViewRef | null): void {
  normalFocusSink = node;
}

export function focusNormalSink(): void {
  if (!normalFocusSink) return;
  try {
    normalFocusSink.focus();
  } catch {
    // Ignore if sink node already unmounted
  }
}

export function registerFocusedTerminal(
  ref: GhosttyTerminalRef,
  returnPane?: PaneId,
  onEscape?: () => void,
): void {
  clearActiveDiffVisual();
  focusedTerminalRef = ref;
  focusedTerminalOnEscape = onEscape ?? null;
  if (returnPane && returnPane !== "terminal") {
    terminalReturnPane = returnPane;
  } else if (_activePane() !== "terminal") {
    terminalReturnPane = _activePane();
  }
  _terminalEscapePending.set(false);
  if (_preset() === "neovim") {
    batch(() => {
      _activePane.set("terminal");
      _mode.set("terminal");
      _pendingKeys.set("");
      _count.set("");
    });
  }
}

export function unregisterFocusedTerminal(ref: GhosttyTerminalRef): void {
  if (focusedTerminalRef !== ref) return;
  focusedTerminalRef = null;
  focusedTerminalOnEscape = null;
  _terminalEscapePending.set(false);
  if (_mode() === "terminal") {
    batch(() => {
      _mode.set("normal");
      _pendingKeys.set("");
      if (_activePane() === "terminal") {
        _activePane.set(terminalReturnPane);
      }
    });
  }
}

export function getFocusedTerminalRef(): GhosttyTerminalRef | null {
  return focusedTerminalRef;
}

export function terminalEscapePending(): boolean {
  return _terminalEscapePending();
}

export function setTerminalEscapePending(pending: boolean): void {
  batch(() => {
    _terminalEscapePending.set(pending);
    _pendingKeys.set(pending ? "⌃\\" : "");
  });
}

export function escapeTerminalToNormal(targetPane?: PaneId): boolean {
  const ref = focusedTerminalRef;
  const onEscape = focusedTerminalOnEscape;
  focusedTerminalRef = null;
  focusedTerminalOnEscape = null;
  _terminalEscapePending.set(false);
  if (ref) {
    try {
      ref.node?.blur?.();
    } catch {
      // Ignore if host node already unmounted
    }
  }
  const dest = targetPane ?? (terminalReturnPane !== "terminal" ? terminalReturnPane : "center");
  batch(() => {
    _mode.set("normal");
    _pendingKeys.set("");
    _count.set("");
    _activePane.set(dest);
  });
  onEscape?.();
  if (normalFocusSink) {
    try {
      normalFocusSink.focus();
      normalFocusSink.blur();
    } catch {
      // Ignore if sink node already unmounted
    }
  }
  return Boolean(ref);
}

export function registerActiveDiffVisual(visual: ActiveDiffVisual): void {
  const prev = _activeDiffVisual();
  if (prev && prev !== visual) {
    _activeDiffVisual.set(null);
    prev.clear();
  }
  _activeDiffVisual.set(visual);
  if (_preset() === "neovim") {
    batch(() => {
      _activePane.set(visual.paneId);
      _mode.set("editor_visual_line");
      _pendingKeys.set("");
      _count.set("");
    });
  }
}

export function clearActiveDiffVisual(expected?: ActiveDiffVisual): void {
  const cur = _activeDiffVisual();
  if (!cur) return;
  if (expected && cur !== expected) return;
  _activeDiffVisual.set(null);
  if (!expected) {
    try {
      cur.clear();
    } catch {
      // Ignore if unmounted
    }
  }
  if (_mode() === "editor_visual_line" && !focusedVimEditor) {
    batch(() => {
      _mode.set("normal");
      _pendingKeys.set("");
      _count.set("");
    });
  }
}

export const activeDiffVisual = () => _activeDiffVisual();

export function registerFocusedVimEditor(editor: ActiveVimEditor): void {
  clearActiveDiffVisual();
  focusedVimEditor = editor;
  focusedInputRef = null;
  _focusedVimEditorKind.set(editor.kind);
  if (_preset() === "neovim") {
    batch(() => {
      _activePane.set(editor.paneId);
      _mode.set("editor_normal");
      _pendingKeys.set("");
      _count.set("");
    });
  }
}

export function unregisterFocusedVimEditor(editor: ActiveVimEditor): void {
  if (focusedVimEditor !== editor) return;
  focusedVimEditor = null;
  _focusedVimEditorKind.set(null);
  const cur = _mode();
  if (cur === "editor_normal" || cur === "editor_visual" || cur === "editor_visual_line" || cur === "insert") {
    batch(() => {
      _mode.set("normal");
      _pendingKeys.set("");
      _count.set("");
    });
  }
}

export function getFocusedVimEditor(): ActiveVimEditor | null {
  return focusedVimEditor;
}

export const focusedVimEditorKind = () => _focusedVimEditorKind();

export function blurFocusedVimEditor(): boolean {
  const target = focusedVimEditor;
  focusedVimEditor = null;
  _focusedVimEditorKind.set(null);
  if (target) {
    try {
      target.blur();
    } catch {
      // Ignore if unmounted
    }
  }
  const cur = _mode();
  if (cur === "editor_normal" || cur === "editor_visual" || cur === "editor_visual_line" || cur === "insert") {
    batch(() => {
      _mode.set("normal");
      _pendingKeys.set("");
      _count.set("");
    });
    return true;
  }
  return Boolean(target);
}

export function setPendingKeys(keys: string): void {
  _pendingKeys.set(keys);
}

export function registerFocusedInput(ref: InputRef): void {
  clearActiveDiffVisual();
  focusedInputRef = ref;
  focusedVimEditor = null;
  _focusedVimEditorKind.set(null);
  if (_preset() === "neovim") setNavigationMode("insert");
}

export function unregisterFocusedInput(ref: InputRef): void {
  if (focusedInputRef !== ref) return;
  focusedInputRef = null;
  if (_mode() === "insert") {
    _mode.set("normal");
  }
}

export function blurFocusedInput(): boolean {
  const target = focusedInputRef;
  focusedInputRef = null;
  if (target) {
    try {
      target.blur();
    } catch {
      // Ignore if node was already unmounted
    }
  }
  if (_mode() === "insert") {
    _mode.set("normal");
    return true;
  }
  return Boolean(target);
}

export function hydrateNavigationPreferences(): Promise<void> {
  return Promise.all([
    Storage.getItem(PRESET_STORAGE_KEY).catch(() => null),
    Storage.getItem(TERMINAL_ESCAPE_STORAGE_KEY).catch(() => null),
  ]).then(([rawPreset, rawEscape]) => {
    batch(() => {
      if (rawPreset === "default" || rawPreset === "neovim") {
        _preset.set(rawPreset);
      }
      if (rawEscape) {
        const res = validateTerminalEscapeKey(rawEscape);
        if (res.valid) _terminalEscapeKey.set(res.normalized);
      }
    });
  });
}

void hydrateNavigationPreferences();

// --- Public getters ---
export const navigationPreset = () => _preset();
export const isNeovimPreset = computed(() => _preset() === "neovim");
export const navigationMode = () => _mode();
export const activePane = () => _activePane();
export const pendingKeys = () => _pendingKeys();
export const numericCount = () => _count();
export const terminalEscapeKey = () => _terminalEscapeKey();
export const jumplistState = () => _jumplist();
export const canJumpBack = computed(() => _jumplist().index > 0);
export const canJumpForward = computed(() => {
  const jl = _jumplist();
  return jl.index >= 0 && jl.index < jl.entries.length - 1;
});

// --- Preference setters ---
export function setNavigationPreset(next: KeybindingPreset): void {
  clearActiveDiffVisual();
  batch(() => {
    _preset.set(next);
    _mode.set("normal");
    _pendingKeys.set("");
    _count.set("");
  });
  void Storage.setItem(PRESET_STORAGE_KEY, next).catch(() => {});
}

export function setTerminalEscapeKey(raw: string): { ok: true; key: string } | { ok: false; error: string } {
  const res = validateTerminalEscapeKey(raw);
  if (!res.valid) return { ok: false, error: res.error };
  _terminalEscapeKey.set(res.normalized);
  void Storage.setItem(TERMINAL_ESCAPE_STORAGE_KEY, res.normalized).catch(() => {});
  return { ok: true, key: res.normalized };
}

// --- Mode & pending key transitions ---
export function setNavigationMode(next: NavigationMode): void {
  batch(() => {
    _mode.set(next);
    if (next === "insert" || next === "terminal") {
      _pendingKeys.set("");
      _count.set("");
    }
  });
}

export function setActivePane(pane: PaneId): void {
  const diffVisual = _activeDiffVisual();
  if (diffVisual && diffVisual.paneId !== pane) {
    clearActiveDiffVisual();
  }
  _activePane.set(pane);
}

export function appendCountDigit(digit: string): void {
  const next = (_count() + digit).slice(0, 4);
  batch(() => {
    _count.set(next);
    _pendingKeys.set(next);
  });
}

export function consumeNumericCount(): number {
  const raw = _count();
  if (raw) {
    batch(() => {
      _count.set("");
      if (_pendingKeys() === raw) _pendingKeys.set("");
    });
  }
  const parsed = Number.parseInt(raw, 10);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : 1;
}

export function clearPendingKeys(): void {
  batch(() => {
    _pendingKeys.set("");
    _count.set("");
  });
}

// --- Global Jumplist ---
export function isRestoringJump(): boolean {
  return restoringJumpDepth > 0;
}

export function beginJumpRestore(): () => void {
  restoringJumpDepth += 1;
  let released = false;
  return () => {
    if (released) return;
    released = true;
    restoringJumpDepth = Math.max(0, restoringJumpDepth - 1);
  };
}

export function pushJumpLocation(location: JumplistLocation, options?: { replaceIfSamePrefix?: (current: JumplistLocation) => boolean }): void {
  if (restoringJumpDepth > 0) return;
  _jumplist.update((prev) => {
    const current = prev.index >= 0 ? prev.entries[prev.index] : undefined;
    if (current && current.key === location.key) {
      return prev;
    }
    if (current && options?.replaceIfSamePrefix?.(current)) {
      const entries = [...prev.entries];
      entries[prev.index] = location;
      return { ...prev, entries };
    }
    const base = prev.index >= 0 ? prev.entries.slice(0, prev.index + 1) : [];
    const nextEntries = [...base, location];
    const trimmed = nextEntries.length > MAX_JUMPLIST_ENTRIES
      ? nextEntries.slice(nextEntries.length - MAX_JUMPLIST_ENTRIES)
      : nextEntries;
    return {
      entries: trimmed,
      index: trimmed.length - 1,
      lastLocation: current ?? prev.lastLocation,
    };
  });
}

export function jumpBack(): JumplistLocation | null {
  const current = _jumplist();
  if (current.index <= 0) return null;
  const from = current.entries[current.index] ?? null;
  const nextIndex = current.index - 1;
  const target = current.entries[nextIndex];
  if (!target) return null;
  _jumplist.set({
    entries: current.entries,
    index: nextIndex,
    lastLocation: from,
  });
  return target;
}

export function jumpForward(): JumplistLocation | null {
  const current = _jumplist();
  if (current.index < 0 || current.index >= current.entries.length - 1) return null;
  const from = current.entries[current.index] ?? null;
  const nextIndex = current.index + 1;
  const target = current.entries[nextIndex];
  if (!target) return null;
  _jumplist.set({
    entries: current.entries,
    index: nextIndex,
    lastLocation: from,
  });
  return target;
}

export function jumpAlternate(): JumplistLocation | null {
  const current = _jumplist();
  const target = current.lastLocation;
  const from = current.index >= 0 ? current.entries[current.index] : null;
  if (!target || (from && target.key === from.key)) return null;
  const existingIdx = current.entries.findIndex((entry) => entry.key === target.key);
  if (existingIdx >= 0) {
    _jumplist.set({
      entries: current.entries,
      index: existingIdx,
      lastLocation: from,
    });
  } else {
    const entries = [...current.entries, target].slice(-MAX_JUMPLIST_ENTRIES);
    _jumplist.set({
      entries,
      index: entries.length - 1,
      lastLocation: from,
    });
  }
  return target;
}

export function resetJumplist(): void {
  _jumplist.set({ entries: [], index: -1, lastLocation: null });
}
