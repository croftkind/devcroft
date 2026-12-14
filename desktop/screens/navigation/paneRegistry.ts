import { signal, type ViewRef } from "nsh";
import {
  activeDiffVisual,
  activePane,
  blurFocusedInput,
  blurFocusedVimEditor,
  clearActiveDiffVisual,
  escapeTerminalToNormal,
  focusNormalSink,
  getFocusedVimEditor,
  isNeovimPreset,
  navigationMode,
  setActivePane,
  type PaneId,
} from "./navigationStore";

import { navigationModeStyle } from "./modeStyle";

export type PaneDirection = "left" | "right" | "up" | "down";

export type PaneController = {
  id: PaneId;
  isVisible?: () => boolean;
  /** Optional focusable container ViewRef to receive native focus on spatial navigation */
  focusTarget?: () => ViewRef | undefined;
  /** Optional viewport clipping ViewRef for Flash hint visibility checks (separate from focusTarget) */
  clipTarget?: () => ViewRef | undefined;
  focus?: () => void;
  move?: (delta: number) => void;
  top?: () => void;
  bottom?: () => void;
  halfPage?: (direction: 1 | -1) => void;
  activate?: () => void;
  expand?: () => boolean | void;
  collapse?: () => boolean | void;
  focusFilter?: () => boolean | void;
  openModelPicker?: () => void;
  primaryInput?: () => boolean | void;
  nextSemantic?: () => boolean | void;
  prevSemantic?: () => boolean | void;
  nextChange?: () => boolean | void;
  prevChange?: () => boolean | void;
  nextFile?: () => boolean | void;
  prevFile?: () => boolean | void;
  toggleFold?: () => boolean | void;
  canItemAction?: Record<string, () => boolean>;
  itemActions?: Record<string, () => boolean | void>;
  itemShortcutLabels?: Record<string, string>;
};

const SPATIAL_NEIGHBORS: Record<PaneId, Partial<Record<PaneDirection, PaneId[]>>> = {
  sidebar: {
    right: ["center", "diff-files", "editor-tree", "pr-list", "wiki-tree", "settings-nav", "settings-body", "inspector"],
    down: ["terminal"],
  },
  center: {
    left: ["sidebar"],
    right: ["inspector"],
    down: ["terminal"],
  },
  inspector: {
    left: ["center", "diff-body", "editor-code", "sidebar"],
    down: ["terminal"],
  },
  terminal: {
    up: ["center", "editor-code", "diff-body", "sidebar"],
    left: ["sidebar"],
    right: ["inspector"],
  },
  "diff-files": {
    left: ["sidebar"],
    right: ["diff-body", "pr-diff", "inspector"],
    down: ["terminal"],
  },
  "diff-body": {
    left: ["diff-files", "sidebar"],
    right: ["inspector"],
    down: ["terminal"],
  },
  "editor-tree": {
    left: ["sidebar"],
    right: ["editor-code", "inspector"],
    down: ["terminal"],
  },
  "editor-code": {
    left: ["editor-tree", "sidebar"],
    right: ["inspector"],
    down: ["terminal"],
  },
  "pr-list": {
    left: ["sidebar"],
    right: ["pr-diff", "pr-chat"],
  },
  "pr-diff": {
    left: ["diff-files", "pr-list"],
    right: ["pr-chat"],
  },
  "pr-chat": {
    left: ["pr-diff", "pr-list"],
  },
  "wiki-tree": {
    right: ["wiki-body"],
  },
  "wiki-body": {
    left: ["wiki-tree"],
  },
  "settings-nav": {
    right: ["settings-body"],
  },
  "settings-body": {
    left: ["settings-nav"],
  },
};

const PANE_CYCLE_ORDER: PaneId[] = [
  "sidebar",
  "settings-nav",
  "wiki-tree",
  "pr-list",
  "diff-files",
  "editor-tree",
  "center",
  "diff-body",
  "editor-code",
  "pr-diff",
  "wiki-body",
  "settings-body",
  "pr-chat",
  "inspector",
  "terminal",
];

const FALLBACK_PRIORITY: PaneId[] = [
  "center",
  "diff-body",
  "editor-code",
  "pr-diff",
  "pr-list",
  "wiki-body",
  "wiki-tree",
  "settings-body",
  "settings-nav",
  "sidebar",
  "inspector",
  "terminal",
];

const controllers = new Map<PaneId, PaneController>();
const cursorMemory = new Map<PaneId, string | number>();
const registryVersion = signal(0);

function isControllerVisible(controller: PaneController | undefined): controller is PaneController {
  if (!controller) return false;
  if (controllers.has("settings-nav") && controller.id !== "settings-nav" && controller.id !== "settings-body") {
    return false;
  }
  return controller.isVisible ? controller.isVisible() : true;
}

export function registerPane(controller: PaneController): () => void {
  controllers.set(controller.id, controller);
  registryVersion.update((v) => v + 1);
  return () => {
    if (controllers.get(controller.id) === controller) {
      controllers.delete(controller.id);
      registryVersion.update((v) => v + 1);
      if (activeDiffVisual()?.paneId === controller.id) {
        clearActiveDiffVisual();
      }
      if (activePane() === controller.id) {
        ensureValidActivePane();
      }
    }
  };
}

export function getPaneController(id: PaneId): PaneController | undefined {
  registryVersion();
  const ctrl = controllers.get(id);
  return isControllerVisible(ctrl) ? ctrl : undefined;
}

export function getVisiblePaneIds(): PaneId[] {
  registryVersion();
  const out: PaneId[] = [];
  for (const id of PANE_CYCLE_ORDER) {
    if (isControllerVisible(controllers.get(id))) {
      out.push(id);
    }
  }
  return out;
}

export function ensureValidActivePane(): PaneId {
  const current = activePane();
  if (isControllerVisible(controllers.get(current))) {
    return current;
  }
  for (const candidate of FALLBACK_PRIORITY) {
    if (isControllerVisible(controllers.get(candidate))) {
      setActivePane(candidate);
      return candidate;
    }
  }
  return current;
}

export function getActivePaneController(): PaneController | undefined {
  const id = ensureValidActivePane();
  return getPaneController(id);
}

export function focusPane(id: PaneId): boolean {
  const ctrl = controllers.get(id);
  if (!isControllerVisible(ctrl)) return false;
  if (id !== "terminal" && navigationMode() === "terminal") {
    escapeTerminalToNormal(id);
  }
  const activeEditor = getFocusedVimEditor();
  if (activeEditor && activeEditor.paneId !== id) {
    blurFocusedVimEditor();
  }
  blurFocusedInput();
  setActivePane(id);
  if (ctrl.focus) {
    ctrl.focus();
  } else {
    const target = ctrl.focusTarget?.();
    if (target) {
      try {
        target.focus();
      } catch {
        focusNormalSink();
      }
    } else {
      focusNormalSink();
    }
  }
  return true;
}

export function movePaneFocus(direction: PaneDirection): boolean {
  const current = ensureValidActivePane();
  const candidates = SPATIAL_NEIGHBORS[current]?.[direction] ?? [];
  for (const target of candidates) {
    if (isControllerVisible(controllers.get(target))) {
      return focusPane(target);
    }
  }
  return false;
}

export function cyclePaneFocus(delta: 1 | -1): boolean {
  const visible = getVisiblePaneIds();
  if (visible.length < 2) return false;
  const current = ensureValidActivePane();
  const idx = Math.max(0, visible.indexOf(current));
  const next = visible[(idx + delta + visible.length) % visible.length];
  return next ? focusPane(next) : false;
}

export function getPaneCursor<T extends string | number = number>(id: PaneId): T | undefined {
  return cursorMemory.get(id) as T | undefined;
}

export function setPaneCursor(id: PaneId, value: string | number): void {
  cursorMemory.set(id, value);
}

export function isPaneFocused(id: PaneId): boolean {
  return isNeovimPreset() && activePane() === id;
}

export function paneBorderStyle(id: PaneId): { borderColor?: string } | undefined {
  return isPaneFocused(id) ? { borderColor: `${navigationModeStyle().text}b3` } : undefined;
}
