import { effect, keymap, signal } from "nsh";
import type { ActionRegistry } from "./actionRegistry";
import {
  appendCountDigit,
  blurFocusedInput,
  clearPendingKeys,
  enterLeaderMode,
  exitLeaderMode,
  formatLeaderBadge,
  leaderKey,
  navigationMode,
  navigationPreset,
  numericCount,
  updateLeaderMode,
  type WhichKeyItem,
} from "./navigationStore";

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
    { kind: "action", key: "d", keyLabel: "d", label: "Task Diff", actionId: "task.diff" },
    { kind: "action", key: "e", keyLabel: "e", label: "Task Editor", actionId: "task.editor" },
    { kind: "action", key: "t", keyLabel: "t", label: "Task Terminal", actionId: "task.terminal" },
    { kind: "action", key: "shift+t", keyLabel: "T", label: "Workspace Terminal", actionId: "workspace.terminal" },
    { kind: "action", key: "i", keyLabel: "i", label: "Inbox", actionId: "nav.inbox" },
    {
      kind: "group",
      key: "f",
      keyLabel: "f",
      label: "+Find",
      children: [
        { kind: "action", key: "f", keyLabel: "f", label: "Find Files", actionId: "search.quickOpen" },
        { kind: "action", key: "b", keyLabel: "b", label: "Threads & Tasks (@)", actionId: "palette.threads" },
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
        { kind: "action", key: "t", keyLabel: "t", label: "Threads / Workspaces", actionId: "nav.threads" },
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
        { kind: "action", key: "t", keyLabel: "t", label: "New Task", actionId: "create.task" },
        { kind: "action", key: "c", keyLabel: "c", label: "New Workspace Chat", actionId: "create.chat" },
        { kind: "action", key: "h", keyLabel: "h", label: "New Child Thread", actionId: "create.childThread" },
        { kind: "action", key: "r", keyLabel: "r", label: "Start Review", actionId: "create.review" },
        { kind: "action", key: "p", keyLabel: "p", label: "Add Pull Request", actionId: "create.pr" },
        { kind: "action", key: "shift+w", keyLabel: "W", label: "New Workspace", actionId: "create.workspace" },
      ],
    },
    { kind: "action", key: "1", keyLabel: "1", label: "Thread 1 (Main)", actionId: "task.thread.1" },
    { kind: "action", key: "2", keyLabel: "2", label: "Thread 2", actionId: "task.thread.2" },
    { kind: "action", key: "3", keyLabel: "3", label: "Thread 3", actionId: "task.thread.3" },
    { kind: "action", key: "4", keyLabel: "4", label: "Thread 4", actionId: "task.thread.4" },
    { kind: "action", key: "5", keyLabel: "5", label: "Thread 5", actionId: "task.thread.5" },
    { kind: "action", key: "6", keyLabel: "6", label: "Thread 6", actionId: "task.thread.6" },
    { kind: "action", key: "7", keyLabel: "7", label: "Thread 7", actionId: "task.thread.7" },
    { kind: "action", key: "8", keyLabel: "8", label: "Thread 8", actionId: "task.thread.8" },
    { kind: "action", key: "9", keyLabel: "9", label: "Thread 9", actionId: "task.thread.9" },
  ];
}

const NEXT_BRACKET_NODES: KeyTreeNode[] = [
  { kind: "action", key: "t", keyLabel: "t", label: "Next Task Thread", actionId: "task.thread.next" },
];

const PREV_BRACKET_NODES: KeyTreeNode[] = [
  { kind: "action", key: "t", keyLabel: "t", label: "Previous Task Thread", actionId: "task.thread.prev" },
];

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

export type KeymapEngineOptions = {
  registry: ActionRegistry;
  isModalOpen: () => boolean;
  activeHeaderDialog: () => string | undefined;
  onCloseHeaderDialog: (dialog: string) => void;
};

/**
 * Mounts the central keyboard dispatch engine inside the current component scope.
 * Returns a dispose function (pass to `cleanup(...)`).
 */
export function mountKeymapEngine(options: KeymapEngineOptions): () => void {
  const { registry, isModalOpen, activeHeaderDialog, onCloseHeaderDialog } = options;
  const prefixStack = signal<PrefixStackEntry[]>([]);

  const isGlobalBlocked = () => isModalOpen() || Boolean(activeHeaderDialog());

  const runIfUnblocked = (actionId: string) => {
    if (isGlobalBlocked()) return;
    registry.run(actionId);
  };

  // 1. Always-active desktop chords (both Default and Neovim presets)
  const unbindGlobal = keymap.bind(
    {
      "mod+k": () => {
        if (isModalOpen()) return;
        const dialog = activeHeaderDialog();
        if (dialog === "switcher") {
          onCloseHeaderDialog("switcher");
          return;
        }
        if (dialog) return;
        registry.run("palette.open");
      },
      "mod+shift+p": () => {
        if (isModalOpen()) return;
        const dialog = activeHeaderDialog();
        if (dialog && dialog !== "switcher") return;
        registry.run("palette.commands");
      },
      "mod+p": () => runIfUnblocked("search.quickOpen"),
      "mod+shift+f": () => runIfUnblocked("search.code"),
      "mod+f": () => runIfUnblocked("search.filterPane"),
      "mod+`": () => {
        if (isModalOpen()) return;
        const dialog = activeHeaderDialog();
        if (dialog === "terminal") {
          onCloseHeaderDialog("terminal");
          return;
        }
        if (dialog) return;
        if (!registry.run("task.terminal")) {
          registry.run("workspace.terminal");
        }
      },
      "mod+shift+`": () => {
        if (isModalOpen()) return;
        const dialog = activeHeaderDialog();
        if (dialog === "terminal") {
          onCloseHeaderDialog("terminal");
          return;
        }
        if (dialog) return;
        registry.run("workspace.terminal");
      },
      "mod+[": () => runIfUnblocked("nav.back"),
      "mod+]": () => runIfUnblocked("nav.forward"),
      "mod+b": () => runIfUnblocked("view.toggleSidebar"),
      "mod+alt+b": () => runIfUnblocked("view.toggleInspector"),
      "mod+,": () => runIfUnblocked("nav.settings"),
      "mod+n": () => runIfUnblocked("create.task"),
      "mod+shift+n": () => runIfUnblocked("create.chat"),
      "mod+shift+d": () => runIfUnblocked("task.diff"),
      "mod+shift+e": () => runIfUnblocked("task.editor"),
      "mod+1": () => runIfUnblocked("task.thread.1"),
      "mod+2": () => runIfUnblocked("task.thread.2"),
      "mod+3": () => runIfUnblocked("task.thread.3"),
      "mod+4": () => runIfUnblocked("task.thread.4"),
      "mod+5": () => runIfUnblocked("task.thread.5"),
      "mod+6": () => runIfUnblocked("task.thread.6"),
      "mod+7": () => runIfUnblocked("task.thread.7"),
      "mod+8": () => runIfUnblocked("task.thread.8"),
      "mod+9": () => runIfUnblocked("task.thread.9"),
      "mod+=": () => registry.run("view.fontZoomIn"),
      "mod+-": () => registry.run("view.fontZoomOut"),
      "mod+0": () => registry.run("view.fontZoomReset"),
    },
    { when: "always" },
  );

  // 2. Escape closes active header dialog (switcher / terminal / inbox)
  effect(() => {
    const dialog = activeHeaderDialog();
    if (!dialog) return;
    if (navigationMode() === "leader") {
      prefixStack.set([]);
      exitLeaderMode();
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
    const blocked = isModalOpen() || Boolean(activeHeaderDialog());
    if (preset !== "neovim" || mode !== "normal" || blocked) return;

    const openPrefix = (prefixLabel: string, nodes: KeyTreeNode[]) => {
      const items = nodesToWhichKeyItems(nodes, registry);
      prefixStack.set([{ prefixLabel, nodes }]);
      enterLeaderMode(prefixLabel, items);
    };

    const bindings: Record<string, () => void> = {
      "shift+;": () => {
        clearPendingKeys();
        registry.run("palette.commands");
      },
      "/": () => {
        clearPendingKeys();
        registry.run("search.filterPane");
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

    const unbindNormal = keymap.bind(bindings, { when: "notEditing" });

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

    return () => {
      unbindNormal();
      unbindLeader();
    };
  });

  // 3b. Neovim INSERT mode: Escape blurs focused input back to NORMAL mode
  effect(() => {
    const preset = navigationPreset();
    const mode = navigationMode();
    const blocked = isModalOpen() || Boolean(activeHeaderDialog());
    if (preset !== "neovim" || mode !== "insert" || blocked) return;

    return keymap.bind(
      "escape",
      () => {
        blurFocusedInput();
      },
      { when: "always", overFocused: true },
    );
  });

  // 4. Neovim LEADER / Prefix mode bindings ({ when: "always", overFocused: true })
  effect(() => {
    const preset = navigationPreset();
    const mode = navigationMode();
    const stack = prefixStack();
    if (preset !== "neovim" || mode !== "leader" || !stack.length) return;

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

    const bindings: Record<string, () => void> = {
      escape: cancel,
      backspace: pop,
    };

    // Consume all common printable keys so unbound keys cancel cleanly without leaking
    for (const k of CONSUMABLE_KEYS) {
      bindings[k] = cancel;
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
          registry.run(node.actionId);
        }
      };
    }

    return keymap.bind(bindings, { when: "always", overFocused: true });
  });

  return () => {
    unbindGlobal();
    prefixStack.set([]);
    exitLeaderMode();
  };
}
