import { signal } from "nsh";
import type { IconName } from "../workspaceUI";
import {
  formatShortcutHint,
  leaderKey,
  type KeybindingPreset,
} from "./navigationStore";

export type ActionCategory =
  | "Navigation"
  | "Workspace"
  | "Session"
  | "Thread"
  | "Surface"
  | "View"
  | "Create"
  | "Search"
  | "App";

export type AppAction = {
  id: string;
  title: string;
  subtitle?: string;
  category: ActionCategory;
  icon: IconName;
  keywords?: string[];
  defaultShortcut?: string;
  neovimShortcut?: string;
  when?: () => boolean;
  run: () => void;
};

export type ActionRegistry = {
  register: (action: AppAction) => () => void;
  registerMany: (actions: AppAction[]) => () => void;
  get: (id: string) => AppAction | undefined;
  canRun: (id: string) => boolean;
  run: (id: string) => boolean;
  list: (options?: { includeUnavailable?: boolean }) => AppAction[];
  shortcutLabel: (action: AppAction, preset: KeybindingPreset) => string;
};

export function createActionRegistry(): ActionRegistry {
  const actions = new Map<string, AppAction>();
  const version = signal(0);

  const register = (action: AppAction): (() => void) => {
    actions.set(action.id, action);
    version.update((v) => v + 1);
    return () => {
      if (actions.get(action.id) === action) {
        actions.delete(action.id);
        version.update((v) => v + 1);
      }
    };
  };

  const registerMany = (items: AppAction[]): (() => void) => {
    for (const action of items) {
      actions.set(action.id, action);
    }
    version.update((v) => v + 1);
    return () => {
      let changed = false;
      for (const action of items) {
        if (actions.get(action.id) === action) {
          actions.delete(action.id);
          changed = true;
        }
      }
      if (changed) version.update((v) => v + 1);
    };
  };

  const get = (id: string): AppAction | undefined => {
    version();
    return actions.get(id);
  };

  const canRun = (id: string): boolean => {
    const action = actions.get(id);
    if (!action) return false;
    return action.when ? action.when() : true;
  };

  const run = (id: string): boolean => {
    const action = actions.get(id);
    if (!action) return false;
    if (action.when && !action.when()) return false;
    action.run();
    return true;
  };

  const list = (options?: { includeUnavailable?: boolean }): AppAction[] => {
    version();
    const out: AppAction[] = [];
    for (const action of actions.values()) {
      if (options?.includeUnavailable || !action.when || action.when()) {
        out.push(action);
      }
    }
    return out;
  };

  const shortcutLabel = (action: AppAction, preset: KeybindingPreset): string => {
    const raw = preset === "neovim"
      ? (action.neovimShortcut ?? action.defaultShortcut)
      : action.defaultShortcut;
    return formatShortcutHint(raw, leaderKey());
  };

  return { register, registerMany, get, canRun, run, list, shortcutLabel };
}
