import { Clipboard } from "nsh";
import {
  RichEditorPlugin,
  command,
  setSuggestionOpen,
  setTextSelection,
  type RichEditorSession,
  type RichNodeJSON,
} from "nsh/base";
import { showFlashToast } from "./hintRegistry";
import {
  isNeovimPreset,
  navigationMode,
  registerFocusedVimEditor,
  setNavigationMode,
  setPendingKeys,
  unregisterFocusedVimEditor,
  type ActiveVimEditor,
  type PaneId,
} from "./navigationStore";

export type RichTextblockInfo = {
  nodeStart: number;
  nodeEnd: number;
  start: number;
  end: number;
  text: string;
};

const TEXTBLOCK_TYPES = new Set(["paragraph", "heading", "codeBlock"]);

function nodeSize(node: RichNodeJSON): number {
  if (node.type === "text") return node.text?.length ?? 0;
  if (!node.content) {
    return TEXTBLOCK_TYPES.has(node.type) ? 2 : 1;
  }
  let inner = 0;
  for (const child of node.content) {
    inner += nodeSize(child);
  }
  return inner + 2;
}

function collectText(node: RichNodeJSON): string {
  if (node.type === "text") return node.text ?? "";
  if (!node.content) return "";
  return node.content.map(collectText).join("");
}

/**
 * Walks a ProseMirror JSON document and collects every textblock's exact document positions.
 */
export function collectRichTextblocks(doc: RichNodeJSON): RichTextblockInfo[] {
  const blocks: RichTextblockInfo[] = [];

  const visit = (node: RichNodeJSON, pos: number) => {
    if (node.type === "doc") {
      let cur = 0;
      for (const child of node.content ?? []) {
        visit(child, cur);
        cur += nodeSize(child);
      }
      return;
    }
    const size = nodeSize(node);
    if (TEXTBLOCK_TYPES.has(node.type)) {
      blocks.push({
        nodeStart: pos,
        nodeEnd: pos + size,
        start: pos + 1,
        end: pos + size - 1,
        text: collectText(node),
      });
      return;
    }
    if (node.content) {
      let cur = pos + 1;
      for (const child of node.content) {
        visit(child, cur);
        cur += nodeSize(child);
      }
    }
  };

  visit(doc, 0);
  return blocks;
}

const RICH_CAPTURED_KEYS: string[] = [
  "Escape",
  "Backspace",
  "Enter",
  "Ctrl-d",
  "Ctrl-u",
  "Ctrl-r",
];

function charClass(ch: string): 0 | 1 | 2 {
  if (!ch || /\s/.test(ch)) return 0;
  if (/[A-Za-z0-9_]/.test(ch)) return 1;
  return 2;
}

export type RichVimController = {
  plugin: RichEditorPlugin;
  attachSession: (session: RichEditorSession) => void;
  syncCapturing: () => void;
  onFocus: () => void;
  onBlur: () => void;
  dispose: () => void;
};

export function createRichVimController(options: {
  paneId?: PaneId;
  suggestionKey?: string;
  isEditable: () => boolean;
}): RichVimController {
  const paneId: PaneId = options.paneId ?? "wiki-body";
  const suggestionKey = options.suggestionKey ?? "wiki";
  let session: RichEditorSession | null = null;
  let focused = false;
  let pending = "";
  let countStr = "";
  let disposed = false;

  const resetPending = () => {
    pending = "";
    countStr = "";
    setPendingKeys("");
  };

  const consumeCount = (): number => {
    const raw = countStr;
    countStr = "";
    const parsed = Number.parseInt(raw, 10);
    return Number.isFinite(parsed) && parsed > 0 ? parsed : 1;
  };

  const updatePendingBadge = () => {
    setPendingKeys(`${countStr}${pending}`);
  };

  const plugin = new RichEditorPlugin("vim");

  const syncCapturing = () => {
    if (disposed) return;
    const shouldCapture =
      isNeovimPreset() &&
      focused &&
      navigationMode() === "editor_normal";
    try {
      plugin.capturing = shouldCapture;
    } catch {
      // Ignore if plugin already disposed
    }
  };

  const enterInsert = (pos?: number) => {
    if (!session) return;
    if (!options.isEditable()) {
      showFlashToast("Wiki entry is read-only", "info", 1200);
      resetPending();
      return;
    }
    resetPending();
    if (typeof pos === "number") {
      session.run(setTextSelection(pos));
    }
    setNavigationMode("insert");
    syncCapturing();
    session.focus();
  };

  const enterNormal = () => {
    resetPending();
    setNavigationMode("editor_normal");
    syncCapturing();
    session?.focus();
  };

  const findCurrentBlock = (blocks: RichTextblockInfo[], pos: number): { index: number; block: RichTextblockInfo; col: number } | null => {
    if (!blocks.length) return null;
    for (let i = 0; i < blocks.length; i++) {
      const b = blocks[i];
      if (pos >= b.start && pos <= b.end) {
        return { index: i, block: b, col: pos - b.start };
      }
    }
    if (pos < blocks[0].start) {
      return { index: 0, block: blocks[0], col: 0 };
    }
    const last = blocks[blocks.length - 1];
    return { index: blocks.length - 1, block: last, col: last.text.length };
  };

  const moveWord = (blocks: RichTextblockInfo[], blockIdx: number, col: number, dir: 1 | -1, count: number): number => {
    let idx = blockIdx;
    let c = col;
    for (let step = 0; step < count; step++) {
      const text = blocks[idx].text;
      if (dir === 1) {
        if (c >= text.length) {
          if (idx + 1 < blocks.length) {
            idx++;
            c = 0;
          }
          continue;
        }
        const cls = charClass(text[c]);
        if (cls !== 0) {
          while (c < text.length && charClass(text[c]) === cls) c++;
        }
        while (c < text.length && charClass(text[c]) === 0) c++;
        if (c >= text.length && idx + 1 < blocks.length) {
          idx++;
          c = 0;
        }
      } else {
        if (c <= 0) {
          if (idx > 0) {
            idx--;
            c = blocks[idx].text.length;
          } else {
            continue;
          }
        }
        const curText = blocks[idx].text;
        c = Math.max(0, c - 1);
        while (c > 0 && charClass(curText[c]) === 0) c--;
        const cls = charClass(curText[c]);
        while (c > 0 && charClass(curText[c - 1]) === cls) c--;
      }
    }
    const target = blocks[idx];
    return target.start + Math.max(0, Math.min(target.text.length, c));
  };

  const handleKey = (rawKey: string) => {
    if (disposed || !session || !isNeovimPreset() || navigationMode() !== "editor_normal") {
      return;
    }

    // Normalize both ProseMirror ("Shift-g", "Ctrl-d", "Escape") and NSH keymap ("shift+g", "ctrl+d", "escape") keys
    const key =
      rawKey === "escape" ? "Escape" :
      rawKey === "Shift-g" || rawKey === "shift+g" ? "G" :
      rawKey === "Shift-i" || rawKey === "shift+i" ? "I" :
      rawKey === "Shift-a" || rawKey === "shift+a" ? "A" :
      rawKey === "Shift-o" || rawKey === "shift+o" ? "O" :
      rawKey === "Shift-4" || rawKey === "shift+4" ? "$" :
      rawKey === "Shift-6" || rawKey === "shift+6" ? "^" :
      rawKey === "Control-d" || rawKey === "ctrl+d" ? "Ctrl-d" :
      rawKey === "Control-u" || rawKey === "ctrl+u" ? "Ctrl-u" :
      rawKey === "Control-r" || rawKey === "ctrl+r" ? "Ctrl-r" :
      rawKey;

    if (key === "Escape") {
      resetPending();
      return;
    }

    const blocks = collectRichTextblocks(session.doc);
    const curPos = session.selection.head ?? session.selection.anchor ?? 1;
    const cur = findCurrentBlock(blocks, curPos);

    if (pending) {
      const p = pending;
      if (p === "g") {
        const count = consumeCount();
        pending = "";
        setPendingKeys("");
        if (key === "g" && blocks.length) {
          const targetIdx = Math.min(blocks.length - 1, Math.max(0, count - 1));
          session.run(setTextSelection(blocks[targetIdx].start));
        }
        return;
      }
      if (p === "d") {
        resetPending();
        if (key === "d" && cur && options.isEditable()) {
          const { index, block } = cur;
          void Clipboard.writeText(block.text).catch(() => {});
          if (blocks.length === 1) {
            session.run(setTextSelection(block.start, block.end));
            session.run(command("deleteSelection"));
          } else if (index < blocks.length - 1) {
            // Delete the current textblock and pull the next block up
            session.run(setTextSelection(block.start, block.end));
            if (block.end > block.start) {
              session.run(command("deleteSelection"));
            }
            session.run(command("joinForward"));
          } else {
            session.run(setTextSelection(block.start, block.end));
            if (block.end > block.start) {
              session.run(command("deleteSelection"));
            }
            session.run(command("joinBackward"));
          }
        }
        return;
      }
      resetPending();
      return;
    }

    if (/^[1-9]$/.test(key) || (key === "0" && countStr.length > 0)) {
      countStr = (countStr + key).slice(0, 4);
      updatePendingBadge();
      return;
    }

    if (key === "g" || key === "d") {
      pending = key;
      updatePendingBadge();
      return;
    }

    if (!cur) return;

    switch (key) {
      case "h": {
        const count = consumeCount();
        setPendingKeys("");
        const nextPos = Math.max(cur.block.start, curPos - count);
        session.run(setTextSelection(nextPos));
        return;
      }
      case "l": {
        const count = consumeCount();
        setPendingKeys("");
        const nextPos = Math.min(cur.block.end, curPos + count);
        session.run(setTextSelection(nextPos));
        return;
      }
      case "j": {
        const count = consumeCount();
        setPendingKeys("");
        const nextIdx = Math.min(blocks.length - 1, cur.index + count);
        const target = blocks[nextIdx];
        const nextPos = target.start + Math.min(target.text.length, cur.col);
        session.run(setTextSelection(nextPos));
        return;
      }
      case "k": {
        const count = consumeCount();
        setPendingKeys("");
        const nextIdx = Math.max(0, cur.index - count);
        const target = blocks[nextIdx];
        const nextPos = target.start + Math.min(target.text.length, cur.col);
        session.run(setTextSelection(nextPos));
        return;
      }
      case "Ctrl-d":
      case "Ctrl-u": {
        const count = consumeCount();
        setPendingKeys("");
        const delta = (key === "Ctrl-d" ? 6 : -6) * count;
        const nextIdx = Math.max(0, Math.min(blocks.length - 1, cur.index + delta));
        const target = blocks[nextIdx];
        session.run(setTextSelection(target.start));
        return;
      }
      case "w": {
        const count = consumeCount();
        setPendingKeys("");
        const nextPos = moveWord(blocks, cur.index, cur.col, 1, count);
        session.run(setTextSelection(nextPos));
        return;
      }
      case "b": {
        const count = consumeCount();
        setPendingKeys("");
        const nextPos = moveWord(blocks, cur.index, cur.col, -1, count);
        session.run(setTextSelection(nextPos));
        return;
      }
      case "0":
      case "^": {
        resetPending();
        session.run(setTextSelection(cur.block.start));
        return;
      }
      case "$": {
        resetPending();
        session.run(setTextSelection(cur.block.end));
        return;
      }
      case "G": {
        const hadCount = countStr.length > 0;
        const count = consumeCount();
        setPendingKeys("");
        const targetIdx = hadCount
          ? Math.min(blocks.length - 1, Math.max(0, count - 1))
          : blocks.length - 1;
        session.run(setTextSelection(blocks[targetIdx].start));
        return;
      }
      case "i":
        enterInsert(curPos);
        return;
      case "I":
        enterInsert(cur.block.start);
        return;
      case "a":
        enterInsert(Math.min(cur.block.end, curPos + 1));
        return;
      case "A":
        enterInsert(cur.block.end);
        return;
      case "o": {
        if (!options.isEditable()) {
          showFlashToast("Wiki entry is read-only", "info", 1200);
          return;
        }
        session.run(setTextSelection(cur.block.end));
        session.run(command("splitBlock"));
        enterInsert();
        return;
      }
      case "O": {
        if (!options.isEditable()) {
          showFlashToast("Wiki entry is read-only", "info", 1200);
          return;
        }
        session.run(setTextSelection(cur.block.start));
        session.run(command("splitBlock"));
        session.run(setTextSelection(cur.block.start));
        enterInsert();
        return;
      }
      case "x": {
        const count = consumeCount();
        setPendingKeys("");
        if (!options.isEditable()) return;
        const endPos = Math.min(cur.block.end, curPos + count);
        if (endPos > curPos) {
          session.run(setTextSelection(curPos, endPos));
          session.run(command("deleteSelection"));
        }
        return;
      }
      case "u": {
        const count = consumeCount();
        setPendingKeys("");
        if (!options.isEditable()) return;
        for (let i = 0; i < count; i++) {
          session.run(command("undo"));
        }
        return;
      }
      case "Ctrl-r": {
        const count = consumeCount();
        setPendingKeys("");
        if (!options.isEditable()) return;
        for (let i = 0; i < count; i++) {
          session.run(command("redo"));
        }
        return;
      }
      default:
        resetPending();
        return;
    }
  };

  plugin.captureKeys(RICH_CAPTURED_KEYS, handleKey);
  plugin.capturing = false;

  const activeHandle: ActiveVimEditor = {
    kind: "rich",
    paneId,
    handleKey: (key) => {
      handleKey(key);
      return true;
    },
    escapeFromInsert: () => {
      // If [[wiki-link]] suggestion popup is open, dismiss it first and stay in INSERT.
      const sug = session?.suggestion(suggestionKey);
      if (sug?.active && sug.open) {
        session?.run(setSuggestionOpen(false, suggestionKey));
        return;
      }
      enterNormal();
    },
    blur: () => {
      focused = false;
      resetPending();
      syncCapturing();
      session?.blur();
    },
  };

  return {
    plugin,
    attachSession: (nextSession) => {
      session = nextSession;
      syncCapturing();
    },
    syncCapturing,
    onFocus: () => {
      if (disposed) return;
      focused = true;
      registerFocusedVimEditor(activeHandle);
      syncCapturing();
    },
    onBlur: () => {
      focused = false;
      resetPending();
      unregisterFocusedVimEditor(activeHandle);
      syncCapturing();
    },
    dispose: () => {
      disposed = true;
      focused = false;
      unregisterFocusedVimEditor(activeHandle);
      try {
        plugin.capturing = false;
      } catch {
        // Ignore
      }
    },
  };
}
