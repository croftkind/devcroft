import { Clipboard } from "nsh";
import type { EditorPosition, EditorRange, EditorRef } from "nsh/base";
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

export type VimRegister = {
  text: string;
  linewise: boolean;
};

let sharedRegister: VimRegister = { text: "", linewise: false };

export function getVimRegister(): VimRegister {
  return sharedRegister;
}

export function setVimRegister(reg: VimRegister): void {
  sharedRegister = reg;
}

const SHIFT_SYMBOL_MAP: Record<string, string> = {
  "shift+1": "!",
  "shift+2": "@",
  "shift+3": "#",
  "shift+4": "$",
  "shift+5": "%",
  "shift+6": "^",
  "shift+7": "&",
  "shift+8": "*",
  "shift+9": "(",
  "shift+0": ")",
  "shift+-": "_",
  "shift+=": "+",
  "shift+[": "{",
  "shift+]": "}",
  "shift+\\": "|",
  "shift+;": ":",
  "shift+'": "\"",
  "shift+,": "<",
  "shift+.": ">",
  "shift+/": "?",
  "shift+`": "~",
};

export function keyToChar(key: string): string | null {
  if (key === "space") return " ";
  if (key.length === 1) return key;
  if (SHIFT_SYMBOL_MAP[key]) return SHIFT_SYMBOL_MAP[key];
  if (key.startsWith("shift+") && key.length === 7) {
    return key.slice(6).toUpperCase();
  }
  return null;
}

export function splitLines(text: string): string[] {
  return text.split("\n");
}

export function clampPosition(lines: string[], pos: EditorPosition, allowPastEnd = false): EditorPosition {
  const maxLine = Math.max(0, lines.length - 1);
  const line = Math.max(0, Math.min(maxLine, pos.line));
  const len = lines[line]?.length ?? 0;
  const maxCol = allowPastEnd ? len : Math.max(0, len - 1);
  const column = Math.max(0, Math.min(maxCol, pos.column));
  return { line, column };
}

export function comparePos(a: EditorPosition, b: EditorPosition): number {
  if (a.line !== b.line) return a.line - b.line;
  return a.column - b.column;
}

function charClass(ch: string): 0 | 1 | 2 {
  if (!ch || /\s/.test(ch)) return 0;
  if (/[A-Za-z0-9_]/.test(ch)) return 1;
  return 2;
}

export function firstNonBlankCol(line: string): number {
  const idx = line.search(/\S/);
  return idx >= 0 ? idx : 0;
}

export function posToOffset(lines: string[], pos: EditorPosition): number {
  let offset = 0;
  for (let i = 0; i < pos.line && i < lines.length; i++) {
    offset += lines[i].length + 1;
  }
  const lineLen = lines[pos.line]?.length ?? 0;
  return offset + Math.max(0, Math.min(lineLen, pos.column));
}

export function offsetToPos(lines: string[], offset: number): EditorPosition {
  let rem = Math.max(0, offset);
  for (let i = 0; i < lines.length; i++) {
    const len = lines[i].length;
    if (rem <= len || i === lines.length - 1) {
      return { line: i, column: Math.min(len, rem) };
    }
    rem -= len + 1;
  }
  return { line: 0, column: 0 };
}

export function sliceRange(lines: string[], range: EditorRange): string {
  const text = lines.join("\n");
  const start = posToOffset(lines, range.start);
  const end = posToOffset(lines, range.end);
  return text.slice(Math.min(start, end), Math.max(start, end));
}

export function moveWordForward(lines: string[], start: EditorPosition, count = 1, forOperator = false): EditorPosition {
  const text = lines.join("\n");
  const len = text.length;
  let off = posToOffset(lines, start);
  for (let step = 0; step < count && off < len; step++) {
    const startCls = charClass(text[off]);
    if (startCls !== 0) {
      while (off < len && charClass(text[off]) === startCls) off++;
    }
    if (forOperator && step === count - 1) {
      while (off < len && text[off] !== "\n" && charClass(text[off]) === 0) off++;
      break;
    }
    while (off < len && charClass(text[off]) === 0) {
      if (text[off] === "\n" && off + 1 < len && text[off + 1] === "\n") {
        off++;
        break;
      }
      off++;
    }
  }
  return offsetToPos(lines, Math.min(off, len));
}

export function moveWordBackward(lines: string[], start: EditorPosition, count = 1): EditorPosition {
  const text = lines.join("\n");
  let off = posToOffset(lines, start);
  for (let step = 0; step < count && off > 0; step++) {
    off--;
    while (off > 0 && charClass(text[off]) === 0) off--;
    const cls = charClass(text[off]);
    while (off > 0 && charClass(text[off - 1]) === cls) off--;
  }
  return offsetToPos(lines, Math.max(0, off));
}

export function moveWordEnd(lines: string[], start: EditorPosition, count = 1): EditorPosition {
  const text = lines.join("\n");
  const len = text.length;
  let off = posToOffset(lines, start);
  for (let step = 0; step < count && off < len - 1; step++) {
    off++;
    while (off < len - 1 && charClass(text[off]) === 0) off++;
    const cls = charClass(text[off]);
    while (off + 1 < len && charClass(text[off + 1]) === cls) off++;
  }
  return offsetToPos(lines, Math.min(off, Math.max(0, len - 1)));
}

export function moveParagraph(lines: string[], start: EditorPosition, dir: -1 | 1, count = 1): EditorPosition {
  let line = start.line;
  const maxLine = Math.max(0, lines.length - 1);
  for (let step = 0; step < count; step++) {
    let i = line + dir;
    while (i >= 0 && i <= maxLine && lines[i].trim() === "") i += dir;
    while (i >= 0 && i <= maxLine && lines[i].trim() !== "") i += dir;
    line = Math.max(0, Math.min(maxLine, i));
  }
  return { line, column: 0 };
}

export function findMatchingBracket(lines: string[], pos: EditorPosition): EditorPosition | null {
  const pairs: Record<string, { match: string; dir: 1 | -1 }> = {
    "(": { match: ")", dir: 1 },
    "[": { match: "]", dir: 1 },
    "{": { match: "}", dir: 1 },
    ")": { match: "(", dir: -1 },
    "]": { match: "[", dir: -1 },
    "}": { match: "{", dir: -1 },
  };
  const line = lines[pos.line] ?? "";
  let col = pos.column;
  if (!pairs[line[col] ?? ""]) {
    let found = -1;
    for (let i = col; i < line.length; i++) {
      if (pairs[line[i]]) {
        found = i;
        break;
      }
    }
    if (found < 0) return null;
    col = found;
  }
  const ch = line[col];
  const info = pairs[ch];
  if (!info) return null;
  const text = lines.join("\n");
  let off = posToOffset(lines, { line: pos.line, column: col });
  let depth = 0;
  for (let i = off; i >= 0 && i < text.length; i += info.dir) {
    if (text[i] === ch) depth++;
    else if (text[i] === info.match) {
      depth--;
      if (depth === 0) {
        return offsetToPos(lines, i);
      }
    }
  }
  return null;
}

export function findCharOnLine(
  lines: string[],
  pos: EditorPosition,
  kind: "f" | "F" | "t" | "T",
  target: string,
  count = 1,
): EditorPosition | null {
  const line = lines[pos.line] ?? "";
  const dir = kind === "f" || kind === "t" ? 1 : -1;
  let col = pos.column;
  let remaining = count;
  for (let i = col + dir; i >= 0 && i < line.length; i += dir) {
    if (line[i] === target) {
      remaining--;
      if (remaining === 0) {
        const dest = kind === "t" ? i - 1 : kind === "T" ? i + 1 : i;
        if (dest < 0 || dest >= line.length) return null;
        return { line: pos.line, column: dest };
      }
    }
  }
  return null;
}

export function findTextObjectRange(
  lines: string[],
  pos: EditorPosition,
  modifier: "i" | "a",
  obj: string,
): EditorRange | null {
  const line = lines[pos.line] ?? "";
  if (obj === "w") {
    if (!line.length) return null;
    const col = Math.min(pos.column, line.length - 1);
    const cls = charClass(line[col]);
    let startCol = col;
    let endCol = col + 1;
    while (startCol > 0 && charClass(line[startCol - 1]) === cls) startCol--;
    while (endCol < line.length && charClass(line[endCol]) === cls) endCol++;
    if (modifier === "a") {
      const origEnd = endCol;
      while (endCol < line.length && charClass(line[endCol]) === 0) endCol++;
      if (endCol === origEnd) {
        while (startCol > 0 && charClass(line[startCol - 1]) === 0) startCol--;
      }
    }
    return {
      start: { line: pos.line, column: startCol },
      end: { line: pos.line, column: endCol },
    };
  }

  if (obj === "\"" || obj === "'" || obj === "`") {
    const quote = obj;
    const indices: number[] = [];
    for (let i = 0; i < line.length; i++) {
      if (line[i] === quote && (i === 0 || line[i - 1] !== "\\")) {
        indices.push(i);
      }
    }
    for (let i = 0; i + 1 < indices.length; i += 2) {
      const open = indices[i];
      const close = indices[i + 1];
      if (pos.column <= close) {
        return {
          start: { line: pos.line, column: modifier === "i" ? open + 1 : open },
          end: { line: pos.line, column: modifier === "i" ? close : close + 1 },
        };
      }
    }
    return null;
  }

  const bracketPairs: Record<string, [string, string]> = {
    "(": ["(", ")"],
    ")": ["(", ")"],
    b: ["(", ")"],
    "[": ["[", "]"],
    "]": ["[", "]"],
    "{": ["{", "}"],
    "}": ["{", "}"],
    B: ["{", "}"],
  };
  const pair = bracketPairs[obj];
  if (!pair) return null;
  const [openCh, closeCh] = pair;
  const text = lines.join("\n");
  const curOff = posToOffset(lines, pos);

  // Search backwards for the innermost unmatched opening delimiter
  let depth = 0;
  let openOff = -1;
  for (let i = curOff; i >= 0; i--) {
    if (i < curOff && text[i] === closeCh) depth++;
    else if (text[i] === openCh) {
      if (depth === 0) {
        openOff = i;
        break;
      }
      depth--;
    }
  }
  // Fallback: look forward on the same line for an opening delimiter
  if (openOff < 0) {
    const lineStartOff = posToOffset(lines, { line: pos.line, column: 0 });
    const lineEndOff = lineStartOff + line.length;
    for (let i = curOff; i < lineEndOff; i++) {
      if (text[i] === openCh) {
        openOff = i;
        break;
      }
    }
  }
  if (openOff < 0) return null;

  depth = 0;
  let closeOff = -1;
  for (let i = openOff; i < text.length; i++) {
    if (text[i] === openCh) depth++;
    else if (text[i] === closeCh) {
      depth--;
      if (depth === 0) {
        closeOff = i;
        break;
      }
    }
  }
  if (closeOff < 0) return null;
  return {
    start: offsetToPos(lines, modifier === "i" ? openOff + 1 : openOff),
    end: offsetToPos(lines, modifier === "i" ? closeOff : closeOff + 1),
  };
}

export function wordAtPosition(lines: string[], pos: EditorPosition): string {
  const line = lines[pos.line] ?? "";
  if (!line.length) return "";
  let col = Math.min(pos.column, line.length - 1);
  if (charClass(line[col]) !== 1) {
    let found = -1;
    for (let i = col; i < line.length; i++) {
      if (charClass(line[i]) === 1) {
        found = i;
        break;
      }
    }
    if (found < 0) return "";
    col = found;
  }
  let start = col;
  let end = col + 1;
  while (start > 0 && charClass(line[start - 1]) === 1) start--;
  while (end < line.length && charClass(line[end]) === 1) end++;
  return line.slice(start, end);
}

export type VimEditorControllerOptions = {
  paneId?: PaneId;
  getRef: () => EditorRef | undefined;
  isReadOnly: () => boolean;
  onOpenPrompt: (kind: "search-forward" | "search-backward" | "command") => void;
  onSetSearch: (query: string, direction: "forward" | "backward") => void;
  onSave?: () => Promise<boolean> | boolean;
  onClose?: () => void;
};

export type VimEditorController = {
  onFocus: () => void;
  onBlur: () => void;
  handleKey: (key: string) => boolean;
  executeExCommand: (raw: string) => Promise<void>;
  executeSearch: (query: string, direction: "forward" | "backward") => void;
  returnToNormal: () => void;
  dispose: () => void;
};

export function createVimEditorController(options: VimEditorControllerOptions): VimEditorController {
  const paneId: PaneId = options.paneId ?? "editor-code";
  let countStr = "";
  let operatorCount: number | null = null;
  let pending = "";
  let visualAnchor: EditorPosition | null = null;
  let visualHead: EditorPosition | null = null;
  let lastCharFind: { kind: "f" | "F" | "t" | "T"; char: string } | null = null;
  let lastSearchDirection: "forward" | "backward" = "forward";
  let queue: Promise<void> = Promise.resolve();
  let disposed = false;

  const updatePendingBadge = () => {
    setPendingKeys(`${operatorCount ?? ""}${pending}${countStr}`);
  };

  const resetPending = () => {
    countStr = "";
    operatorCount = null;
    pending = "";
    setPendingKeys("");
  };

  const consumeCount = (): number => {
    const raw = countStr;
    countStr = "";
    const parsed = Number.parseInt(raw, 10);
    return Number.isFinite(parsed) && parsed > 0 ? parsed : 1;
  };

  const consumeCombinedCount = (): { count: number; explicit: boolean } => {
    const motionExplicit = countStr.length > 0;
    const motionCount = motionExplicit ? consumeCount() : 1;
    const opExplicit = operatorCount !== null;
    const opCount = operatorCount ?? 1;
    operatorCount = null;
    return {
      count: opCount * motionCount,
      explicit: opExplicit || motionExplicit,
    };
  };

  const guardWritable = (): boolean => {
    if (options.isReadOnly()) {
      showFlashToast("Buffer is read-only", "info", 1200);
      resetPending();
      return false;
    }
    return true;
  };

  const yankText = (text: string, linewise: boolean) => {
    setVimRegister({ text, linewise });
    void Clipboard.writeText(text).catch(() => {});
  };

  const getEditorState = async () => {
    const ref = options.getRef();
    if (!ref) return null;
    const [text, selections] = await Promise.all([ref.value(), ref.selections()]);
    const lines = splitLines(text);
    const primary = selections[selections.length - 1] ?? {
      anchor: { line: 0, column: 0 },
      head: { line: 0, column: 0 },
    };
    return { ref, text, lines, primary };
  };

  const setCaret = (ref: EditorRef, pos: EditorPosition) => {
    ref.setSelections([{ anchor: pos, head: pos }]);
    ref.revealPosition(pos, false);
  };

  const setVisualRange = (
    ref: EditorRef,
    lines: string[],
    anchor: EditorPosition,
    head: EditorPosition,
    linewise: boolean,
  ) => {
    if (linewise) {
      const startLine = Math.min(anchor.line, head.line);
      const endLine = Math.max(anchor.line, head.line);
      const endCol = lines[endLine]?.length ?? 0;
      ref.setSelections([{
        anchor: { line: startLine, column: 0 },
        head: { line: endLine, column: endCol },
      }]);
    } else {
      const forward = comparePos(head, anchor) >= 0;
      const lineLen = lines[head.line]?.length ?? 0;
      const selHead = forward
        ? { line: head.line, column: Math.min(lineLen, head.column + 1) }
        : head;
      const selAnchor = forward
        ? anchor
        : { line: anchor.line, column: Math.min(lines[anchor.line]?.length ?? 0, anchor.column + 1) };
      ref.setSelections([{ anchor: selAnchor, head: selHead }]);
    }
    ref.revealPosition(head, false);
  };

  const enterInsertMode = (ref: EditorRef, pos?: EditorPosition) => {
    if (!guardWritable()) return;
    resetPending();
    visualAnchor = null;
    visualHead = null;
    if (pos) {
      setCaret(ref, pos);
    }
    setNavigationMode("insert");
    ref.focus();
  };

  const enterNormalMode = (ref?: EditorRef, pos?: EditorPosition) => {
    resetPending();
    visualAnchor = null;
    visualHead = null;
    setNavigationMode("editor_normal");
    if (ref && pos) {
      setCaret(ref, pos);
    }
  };

  const linewiseRangeForLines = (lines: string[], startLine: number, endLine: number): EditorRange => {
    const s = Math.max(0, Math.min(lines.length - 1, startLine));
    const e = Math.max(s, Math.min(lines.length - 1, endLine));
    if (e < lines.length - 1) {
      return { start: { line: s, column: 0 }, end: { line: e + 1, column: 0 } };
    }
    if (s > 0) {
      return {
        start: { line: s - 1, column: lines[s - 1].length },
        end: { line: e, column: lines[e].length },
      };
    }
    return { start: { line: 0, column: 0 }, end: { line: e, column: lines[e].length } };
  };

  const applyLinewiseOperator = (
    ref: EditorRef,
    lines: string[],
    op: "d" | "c" | "y",
    rawStartLine: number,
    rawEndLine: number,
  ) => {
    const sLine = Math.max(0, Math.min(lines.length - 1, Math.min(rawStartLine, rawEndLine)));
    const eLine = Math.max(sLine, Math.min(lines.length - 1, Math.max(rawStartLine, rawEndLine)));
    const captured = `${lines.slice(sLine, eLine + 1).join("\n")}\n`;
    yankText(captured, true);

    if (op === "y") {
      enterNormalMode(ref, { line: sLine, column: 0 });
      showFlashToast("Yanked", "success", 1100);
      return;
    }
    if (!guardWritable()) return;

    if (op === "c") {
      const indentMatch = (lines[sLine] ?? "").match(/^\s*/);
      const indent = indentMatch ? indentMatch[0] : "";
      ref.edit([{
        range: {
          start: { line: sLine, column: 0 },
          end: { line: eLine, column: lines[eLine]?.length ?? 0 },
        },
        text: indent,
      }]);
      enterInsertMode(ref, { line: sLine, column: indent.length });
      return;
    }

    const delRange = linewiseRangeForLines(lines, sLine, eLine);
    ref.edit([{ range: delRange, text: "" }]);
    const remainingLastLine = Math.max(0, lines.length - (eLine - sLine + 1) - 1);
    enterNormalMode(ref, { line: Math.min(sLine, remainingLastLine), column: 0 });
  };

  const applyOperatorRange = (
    ref: EditorRef,
    lines: string[],
    op: "d" | "c" | "y",
    rawRange: EditorRange,
  ) => {
    const start = comparePos(rawRange.start, rawRange.end) <= 0 ? rawRange.start : rawRange.end;
    const end = comparePos(rawRange.start, rawRange.end) <= 0 ? rawRange.end : rawRange.start;
    const range: EditorRange = { start, end };
    const captured = sliceRange(lines, range);
    yankText(captured, false);

    if (op === "y") {
      enterNormalMode(ref, clampPosition(lines, start));
      showFlashToast("Yanked", "success", 1100);
      return;
    }
    if (!guardWritable()) return;

    ref.edit([{ range, text: "" }]);
    if (op === "c") {
      enterInsertMode(ref, start);
    } else {
      enterNormalMode(ref, start);
    }
  };

  const computeMotionTarget = (
    lines: string[],
    head: EditorPosition,
    motionKey: string,
    count: number,
    forOperator: boolean,
    explicitCount: boolean,
  ): { dest: EditorPosition; inclusive?: boolean; linewise?: boolean } | null => {
    const cur = clampPosition(lines, head, true);
    switch (motionKey) {
      case "h":
        return { dest: { line: cur.line, column: Math.max(0, cur.column - count) } };
      case "l": {
        const len = lines[cur.line]?.length ?? 0;
        const maxCol = forOperator ? len : Math.max(0, len - 1);
        return { dest: { line: cur.line, column: Math.min(maxCol, cur.column + count) } };
      }
      case "j": {
        const targetLine = Math.min(lines.length - 1, cur.line + count);
        return {
          dest: clampPosition(lines, { line: targetLine, column: cur.column }),
          linewise: forOperator,
        };
      }
      case "k": {
        const targetLine = Math.max(0, cur.line - count);
        return {
          dest: clampPosition(lines, { line: targetLine, column: cur.column }),
          linewise: forOperator,
        };
      }
      case "w":
        return { dest: moveWordForward(lines, cur, count, forOperator) };
      case "b":
        return { dest: moveWordBackward(lines, cur, count) };
      case "e":
        return { dest: moveWordEnd(lines, cur, count), inclusive: true };
      case "0":
        return { dest: { line: cur.line, column: 0 } };
      case "shift+6": // ^
        return { dest: { line: cur.line, column: firstNonBlankCol(lines[cur.line] ?? "") } };
      case "shift+4": { // $
        const len = lines[cur.line]?.length ?? 0;
        return {
          dest: { line: cur.line, column: forOperator ? len : Math.max(0, len - 1) },
          inclusive: !forOperator,
        };
      }
      case "shift+g": { // G
        const targetLine = explicitCount
          ? Math.min(lines.length - 1, Math.max(0, count - 1))
          : Math.max(0, lines.length - 1);
        return {
          dest: { line: targetLine, column: firstNonBlankCol(lines[targetLine] ?? "") },
          linewise: forOperator,
        };
      }
      case "shift+[": // {
        return { dest: moveParagraph(lines, cur, -1, count), linewise: forOperator };
      case "shift+]": // }
        return { dest: moveParagraph(lines, cur, 1, count), linewise: forOperator };
      case "shift+5": { // %
        const match = findMatchingBracket(lines, cur);
        return match ? { dest: match, inclusive: true } : null;
      }
      case ";":
      case ",": {
        if (!lastCharFind) return null;
        const revMap: Record<"f" | "F" | "t" | "T", "f" | "F" | "t" | "T"> = {
          f: "F",
          F: "f",
          t: "T",
          T: "t",
        };
        const kind = motionKey === ";" ? lastCharFind.kind : revMap[lastCharFind.kind];
        const match = findCharOnLine(lines, cur, kind, lastCharFind.char, count);
        return match ? { dest: match, inclusive: true } : null;
      }
      default:
        return null;
    }
  };

  const processKeyAsync = async (key: string): Promise<void> => {
    if (disposed) return;
    const mode = navigationMode();
    if (mode !== "editor_normal" && mode !== "editor_visual" && mode !== "editor_visual_line") {
      return;
    }

    if (key === "escape") {
      const state = await getEditorState();
      if (!state) {
        resetPending();
        visualAnchor = null;
        visualHead = null;
        setNavigationMode("editor_normal");
        return;
      }
      const landing = visualHead ? clampPosition(state.lines, visualHead) : clampPosition(state.lines, state.primary.head);
      enterNormalMode(state.ref, landing);
      return;
    }

    // Pending single-char arguments: r<ch>, f/F/t/T<ch>, df/cf/yf<ch>, di/da/ci/ca/yi/ya<obj>
    if (pending) {
      const ch = keyToChar(key);
      if (pending === "r") {
        resetPending();
        if (!ch || !guardWritable()) return;
        const state = await getEditorState();
        if (!state) return;
        const cur = clampPosition(state.lines, state.primary.head);
        const line = state.lines[cur.line] ?? "";
        if (cur.column < line.length) {
          state.ref.edit([{
            range: { start: cur, end: { line: cur.line, column: cur.column + 1 } },
            text: ch,
          }]);
          setCaret(state.ref, cur);
        }
        return;
      }

      if (pending === "f" || pending === "F" || pending === "t" || pending === "T") {
        const kind = pending;
        const count = consumeCount();
        pending = "";
        setPendingKeys("");
        if (!ch) return;
        lastCharFind = { kind, char: ch };
        const state = await getEditorState();
        if (!state) return;
        const cur = (mode === "editor_visual" || mode === "editor_visual_line") && visualHead
          ? clampPosition(state.lines, visualHead)
          : clampPosition(state.lines, state.primary.head);
        const match = findCharOnLine(state.lines, cur, kind, ch, count);
        if (!match) return;
        if (mode === "editor_visual" || mode === "editor_visual_line") {
          const anchor = visualAnchor ?? cur;
          visualAnchor = anchor;
          visualHead = match;
          setVisualRange(state.ref, state.lines, anchor, match, mode === "editor_visual_line");
        } else {
          setCaret(state.ref, match);
        }
        return;
      }

      if (pending.length === 2 && (pending[1] === "f" || pending[1] === "F" || pending[1] === "t" || pending[1] === "T")) {
        const op = pending[0] as "d" | "c" | "y";
        const kind = pending[1] as "f" | "F" | "t" | "T";
        const { count } = consumeCombinedCount();
        pending = "";
        setPendingKeys("");
        if (!ch) return;
        lastCharFind = { kind, char: ch };
        const state = await getEditorState();
        if (!state) return;
        const cur = clampPosition(state.lines, state.primary.head);
        const match = findCharOnLine(state.lines, cur, kind, ch, count);
        if (!match) return;
        const forward = comparePos(match, cur) >= 0;
        const range: EditorRange = forward
          ? { start: cur, end: { line: match.line, column: match.column + 1 } }
          : { start: match, end: cur };
        applyOperatorRange(state.ref, state.lines, op, range);
        return;
      }

      if (pending.length === 2 && (pending[1] === "i" || pending[1] === "a")) {
        const op = pending[0] as "d" | "c" | "y";
        const mod = pending[1] as "i" | "a";
        resetPending();
        if (!ch) return;
        const state = await getEditorState();
        if (!state) return;
        const cur = clampPosition(state.lines, state.primary.head);
        const range = findTextObjectRange(state.lines, cur, mod, ch);
        if (!range) return;
        applyOperatorRange(state.ref, state.lines, op, range);
        return;
      }

      if (pending === "g") {
        if (key === "g") {
          const hadCount = countStr.length > 0;
          const count = consumeCount();
          pending = "";
          setPendingKeys("");
          const state = await getEditorState();
          if (!state) return;
          const targetLine = hadCount ? Math.min(state.lines.length - 1, Math.max(0, count - 1)) : 0;
          const dest = { line: targetLine, column: firstNonBlankCol(state.lines[targetLine] ?? "") };
          if (mode === "editor_visual" || mode === "editor_visual_line") {
            const anchor = visualAnchor ?? clampPosition(state.lines, state.primary.anchor);
            visualAnchor = anchor;
            visualHead = dest;
            setVisualRange(state.ref, state.lines, anchor, dest, mode === "editor_visual_line");
          } else {
            state.ref.goToLine(targetLine);
            setCaret(state.ref, dest);
          }
          return;
        }
        if (key === "c") {
          pending = "gc";
          updatePendingBadge();
          return;
        }
        resetPending();
        return;
      }

      if (pending === "gc") {
        resetPending();
        if (key === "c") {
          if (!guardWritable()) return;
          options.getRef()?.run("toggleComment");
        }
        return;
      }

      if (pending === "z") {
        resetPending();
        const ref = options.getRef();
        if (!ref) return;
        if (key === "c") ref.run("fold");
        else if (key === "o") ref.run("unfold");
        else if (key === "shift+m") ref.run("foldAll");
        else if (key === "shift+r") ref.run("unfoldAll");
        else if (key === "z") {
          const state = await getEditorState();
          if (state) state.ref.revealPosition(state.primary.head, true);
        }
        return;
      }

      if (pending === ">" || pending === "<") {
        const dir = pending;
        const { count } = consumeCombinedCount();
        pending = "";
        setPendingKeys("");
        if ((dir === ">" && key === "shift+.") || (dir === "<" && key === "shift+,")) {
          if (!guardWritable()) return;
          const ref = options.getRef();
          if (!ref) return;
          for (let i = 0; i < count; i++) {
            ref.run(dir === ">" ? "indent" : "outdent");
          }
        }
        return;
      }

      if (pending === "dg" || pending === "cg" || pending === "yg") {
        const op = pending[0] as "d" | "c" | "y";
        const { count, explicit } = consumeCombinedCount();
        pending = "";
        setPendingKeys("");
        if (key !== "g") return;
        const state = await getEditorState();
        if (!state) return;
        const curLine = state.primary.head.line;
        const targetLine = explicit ? Math.min(state.lines.length - 1, Math.max(0, count - 1)) : 0;
        applyLinewiseOperator(state.ref, state.lines, op, curLine, targetLine);
        return;
      }

      if (pending === "d" || pending === "c" || pending === "y") {
        const op = pending;
        // Count after operator (e.g. d2w or 2d3w) — kept separate from operatorCount and multiplied on dispatch.
        if (/^[1-9]$/.test(key) || (key === "0" && countStr.length > 0)) {
          countStr = (countStr + key).slice(0, 4);
          updatePendingBadge();
          return;
        }
        // Linewise double-tap: dd, cc, yy
        if (key === op) {
          const { count } = consumeCombinedCount();
          pending = "";
          setPendingKeys("");
          const state = await getEditorState();
          if (!state) return;
          const startLine = state.primary.head.line;
          const endLine = Math.min(state.lines.length - 1, startLine + count - 1);
          applyLinewiseOperator(state.ref, state.lines, op, startLine, endLine);
          return;
        }
        // Text object modifiers: di/da/ci/ca/yi/ya
        if (key === "i" || key === "a") {
          pending = `${op}${key}`;
          updatePendingBadge();
          return;
        }
        // Char-find motions with operator: df/dF/dt/dT etc.
        if (key === "f" || key === "shift+f" || key === "t" || key === "shift+t") {
          const kind = key === "shift+f" ? "F" : key === "shift+t" ? "T" : key;
          pending = `${op}${kind}`;
          updatePendingBadge();
          return;
        }
        if (key === "g") {
          pending = `${op}g`;
          updatePendingBadge();
          return;
        }
        // Operator + motion (dw, db, de, d$, d0, d^, dj, dk, dG, d}, d{, d%, d;, d,)
        const { count, explicit } = consumeCombinedCount();
        pending = "";
        setPendingKeys("");
        const state = await getEditorState();
        if (!state) return;
        const cur = clampPosition(state.lines, state.primary.head);
        const motion = computeMotionTarget(state.lines, cur, key, count, true, explicit);
        if (!motion) return;
        if (motion.linewise) {
          applyLinewiseOperator(state.ref, state.lines, op, cur.line, motion.dest.line);
        } else {
          const forward = comparePos(motion.dest, cur) >= 0;
          const endPos = forward && motion.inclusive
            ? { line: motion.dest.line, column: Math.min((state.lines[motion.dest.line]?.length ?? 0), motion.dest.column + 1) }
            : motion.dest;
          const range: EditorRange = forward
            ? { start: cur, end: endPos }
            : { start: motion.dest, end: cur };
          applyOperatorRange(state.ref, state.lines, op, range);
        }
        return;
      }
    }

    // Numeric count accumulation
    if (/^[1-9]$/.test(key) || (key === "0" && countStr.length > 0)) {
      countStr = (countStr + key).slice(0, 4);
      updatePendingBadge();
      return;
    }

    // Visual mode specific operators & mode toggles
    if (mode === "editor_visual" || mode === "editor_visual_line") {
      if ((key === "v" && mode === "editor_visual") || (key === "shift+v" && mode === "editor_visual_line")) {
        const state = await getEditorState();
        if (state) {
          const landing = visualHead ? clampPosition(state.lines, visualHead) : clampPosition(state.lines, state.primary.head);
          enterNormalMode(state.ref, landing);
        }
        return;
      }
      if (key === "v" || key === "shift+v") {
        const nextMode = key === "shift+v" ? "editor_visual_line" : "editor_visual";
        setNavigationMode(nextMode);
        const state = await getEditorState();
        if (state) {
          const anchor = visualAnchor ?? clampPosition(state.lines, state.primary.anchor);
          const head = visualHead ?? clampPosition(state.lines, state.primary.head);
          visualAnchor = anchor;
          visualHead = head;
          setVisualRange(state.ref, state.lines, anchor, head, nextMode === "editor_visual_line");
        }
        return;
      }
      if (key === "d" || key === "x" || key === "c" || key === "y") {
        resetPending();
        const state = await getEditorState();
        if (!state) return;
        const op: "d" | "c" | "y" = key === "x" ? "d" : key;
        const anchor = visualAnchor ?? clampPosition(state.lines, state.primary.anchor);
        const head = visualHead ?? clampPosition(state.lines, state.primary.head);
        if (mode === "editor_visual_line") {
          applyLinewiseOperator(state.ref, state.lines, op, anchor.line, head.line);
        } else {
          const start = comparePos(anchor, head) <= 0 ? anchor : head;
          const endIncl = comparePos(anchor, head) <= 0 ? head : anchor;
          const endCol = Math.min(state.lines[endIncl.line]?.length ?? 0, endIncl.column + 1);
          applyOperatorRange(state.ref, state.lines, op, {
            start,
            end: { line: endIncl.line, column: endCol },
          });
        }
        return;
      }
      if (key === "shift+." || key === "shift+,") {
        resetPending();
        if (!guardWritable()) return;
        options.getRef()?.run(key === "shift+." ? "indent" : "outdent");
        const state = await getEditorState();
        if (state) {
          const landing = visualHead ? clampPosition(state.lines, visualHead) : clampPosition(state.lines, state.primary.head);
          enterNormalMode(state.ref, landing);
        }
        return;
      }
    }

    // Half-page / full-page scrolling
    if (key === "ctrl+d" || key === "ctrl+u" || key === "ctrl+f" || key === "ctrl+b") {
      const count = consumeCount();
      setPendingKeys("");
      const state = await getEditorState();
      if (!state) return;
      const visible = await state.ref.visibleRange().catch(() => null);
      const pageLines = visible ? Math.max(8, visible.end.line - visible.start.line) : 20;
      const step = (key === "ctrl+d" || key === "ctrl+u") ? Math.max(4, Math.floor(pageLines / 2)) : pageLines;
      const dir = (key === "ctrl+d" || key === "ctrl+f") ? 1 : -1;
      const basePos = (mode === "editor_visual" || mode === "editor_visual_line") && visualHead
        ? visualHead
        : state.primary.head;
      const targetLine = Math.max(0, Math.min(state.lines.length - 1, basePos.line + dir * step * count));
      const dest = clampPosition(state.lines, { line: targetLine, column: basePos.column });
      if (mode === "editor_visual" || mode === "editor_visual_line") {
        const anchor = visualAnchor ?? clampPosition(state.lines, state.primary.anchor);
        visualAnchor = anchor;
        visualHead = dest;
        setVisualRange(state.ref, state.lines, anchor, dest, mode === "editor_visual_line");
      } else {
        setCaret(state.ref, dest);
      }
      return;
    }

    // Prefix / operator starters
    if (key === "g" || key === "z" || key === "f" || key === "shift+f" || key === "t" || key === "shift+t") {
      pending = key === "shift+f" ? "F" : key === "shift+t" ? "T" : key;
      updatePendingBadge();
      return;
    }

    // Pure motions (work in both EDITOR-NORMAL and VISUAL modes)
    const motionKeys = new Set([
      "h", "j", "k", "l", "w", "b", "e", "0", "shift+6", "shift+4",
      "shift+g", "shift+[", "shift+]", "shift+5", ";", ",",
    ]);
    if (motionKeys.has(key)) {
      const hadCount = countStr.length > 0;
      const count = consumeCount();
      setPendingKeys("");
      const state = await getEditorState();
      if (!state) return;
      const cur = (mode === "editor_visual" || mode === "editor_visual_line") && visualHead
        ? clampPosition(state.lines, visualHead)
        : clampPosition(state.lines, state.primary.head);
      const motion = computeMotionTarget(
        state.lines,
        cur,
        key,
        count,
        false,
        hadCount,
      );
      if (!motion) return;
      if (mode === "editor_visual" || mode === "editor_visual_line") {
        const anchor = visualAnchor ?? clampPosition(state.lines, state.primary.anchor);
        visualAnchor = anchor;
        visualHead = motion.dest;
        setVisualRange(state.ref, state.lines, anchor, motion.dest, mode === "editor_visual_line");
      } else {
        setCaret(state.ref, motion.dest);
      }
      return;
    }

    // Search & Ex-command prompts
    if (key === "/" || key === "shift+/") {
      resetPending();
      options.onOpenPrompt(key === "/" ? "search-forward" : "search-backward");
      return;
    }
    if (key === "shift+;") {
      resetPending();
      options.onOpenPrompt("command");
      return;
    }
    if (key === "n" || key === "shift+n") {
      const count = consumeCount();
      setPendingKeys("");
      const ref = options.getRef();
      if (!ref) return;
      const forward = (key === "n") === (lastSearchDirection === "forward");
      for (let i = 0; i < count; i++) {
        ref.run(forward ? "findNext" : "findPrevious");
      }
      return;
    }
    if (key === "shift+8") { // *
      resetPending();
      const state = await getEditorState();
      if (!state) return;
      const word = wordAtPosition(state.lines, clampPosition(state.lines, state.primary.head));
      if (!word) return;
      lastSearchDirection = "forward";
      options.onSetSearch(word, "forward");
      state.ref.run("findNext");
      return;
    }

    // Normal-mode-only commands below
    if (mode !== "editor_normal") return;

    // Enter visual mode
    if (key === "v" || key === "shift+v") {
      resetPending();
      const state = await getEditorState();
      if (!state) return;
      const cur = clampPosition(state.lines, state.primary.head);
      visualAnchor = cur;
      visualHead = cur;
      const nextMode = key === "shift+v" ? "editor_visual_line" : "editor_visual";
      setNavigationMode(nextMode);
      setVisualRange(state.ref, state.lines, cur, cur, nextMode === "editor_visual_line");
      return;
    }

    // Operators (capture any prefix count separately from post-operator motion count)
    if (key === "d" || key === "c" || key === "y" || key === "r") {
      operatorCount = countStr ? consumeCount() : null;
      pending = key;
      updatePendingBadge();
      return;
    }
    if (key === "shift+." || key === "shift+,") {
      operatorCount = countStr ? consumeCount() : null;
      pending = key === "shift+." ? ">" : "<";
      updatePendingBadge();
      return;
    }

    // Insert mode entry
    if (key === "i" || key === "shift+i" || key === "a" || key === "shift+a" || key === "o" || key === "shift+o") {
      resetPending();
      if (!guardWritable()) return;
      const state = await getEditorState();
      if (!state) return;
      const cur = clampPosition(state.lines, state.primary.head);
      const lineLen = state.lines[cur.line]?.length ?? 0;
      if (key === "i") {
        enterInsertMode(state.ref, cur);
      } else if (key === "shift+i") {
        enterInsertMode(state.ref, { line: cur.line, column: firstNonBlankCol(state.lines[cur.line] ?? "") });
      } else if (key === "a") {
        enterInsertMode(state.ref, { line: cur.line, column: Math.min(lineLen, cur.column + 1) });
      } else if (key === "shift+a") {
        enterInsertMode(state.ref, { line: cur.line, column: lineLen });
      } else if (key === "o") {
        state.ref.run("newlineBelow");
        enterInsertMode(state.ref);
      } else if (key === "shift+o") {
        state.ref.run("newlineAbove");
        enterInsertMode(state.ref);
      }
      return;
    }

    // D (d$) and C (c$)
    if (key === "shift+d" || key === "shift+c") {
      resetPending();
      const state = await getEditorState();
      if (!state) return;
      const cur = clampPosition(state.lines, state.primary.head);
      const len = state.lines[cur.line]?.length ?? 0;
      applyOperatorRange(
        state.ref,
        state.lines,
        key === "shift+d" ? "d" : "c",
        { start: cur, end: { line: cur.line, column: len } },
      );
      return;
    }

    // x / X
    if (key === "x" || key === "shift+x") {
      const count = consumeCount();
      setPendingKeys("");
      if (!guardWritable()) return;
      const state = await getEditorState();
      if (!state) return;
      const cur = clampPosition(state.lines, state.primary.head);
      const len = state.lines[cur.line]?.length ?? 0;
      if (key === "x" && cur.column < len) {
        const endCol = Math.min(len, cur.column + count);
        applyOperatorRange(state.ref, state.lines, "d", { start: cur, end: { line: cur.line, column: endCol } });
      } else if (key === "shift+x" && cur.column > 0) {
        const startCol = Math.max(0, cur.column - count);
        applyOperatorRange(state.ref, state.lines, "d", { start: { line: cur.line, column: startCol }, end: cur });
      }
      return;
    }

    // p / P (put from register)
    if (key === "p" || key === "shift+p") {
      const count = consumeCount();
      setPendingKeys("");
      if (!guardWritable()) return;
      const reg = getVimRegister();
      if (!reg.text) return;
      const state = await getEditorState();
      if (!state) return;
      const cur = clampPosition(state.lines, state.primary.head);
      if (reg.linewise) {
        const payload = reg.text.endsWith("\n") ? reg.text.slice(0, -1) : reg.text;
        const repeated = Array.from({ length: count }, () => payload).join("\n");
        if (key === "p") {
          const lineEnd = { line: cur.line, column: state.lines[cur.line]?.length ?? 0 };
          state.ref.edit([{ range: { start: lineEnd, end: lineEnd }, text: `\n${repeated}` }]);
          setCaret(state.ref, { line: cur.line + 1, column: 0 });
        } else {
          const lineStart = { line: cur.line, column: 0 };
          state.ref.edit([{ range: { start: lineStart, end: lineStart }, text: `${repeated}\n` }]);
          setCaret(state.ref, { line: cur.line, column: 0 });
        }
      } else {
        const repeated = reg.text.repeat(count);
        const lineLen = state.lines[cur.line]?.length ?? 0;
        const insertCol = key === "p" ? Math.min(lineLen, cur.column + 1) : cur.column;
        const insertPos = { line: cur.line, column: insertCol };
        state.ref.edit([{ range: { start: insertPos, end: insertPos }, text: repeated }]);
        setCaret(state.ref, { line: cur.line, column: insertCol + Math.max(0, repeated.length - 1) });
      }
      return;
    }

    // J (join lines)
    if (key === "shift+j") {
      const count = consumeCount();
      setPendingKeys("");
      if (!guardWritable()) return;
      const ref = options.getRef();
      if (!ref) return;
      for (let i = 0; i < count; i++) {
        ref.run("joinLines");
      }
      return;
    }

    // u / Ctrl-r (undo / redo)
    if (key === "u" || key === "ctrl+r") {
      const count = consumeCount();
      setPendingKeys("");
      if (!guardWritable()) return;
      const ref = options.getRef();
      if (!ref) return;
      for (let i = 0; i < count; i++) {
        ref.run(key === "u" ? "undo" : "redo");
      }
      return;
    }
  };

  const enqueueKey = (key: string): boolean => {
    queue = queue.then(() => processKeyAsync(key)).catch(() => {});
    return true;
  };

  const activeHandle: ActiveVimEditor = {
    kind: "code",
    paneId,
    handleKey: enqueueKey,
    isAwaitingChar: () =>
      pending === "r" ||
      pending === "f" ||
      pending === "F" ||
      pending === "t" ||
      pending === "T" ||
      (pending.length === 2 && (pending[1] === "f" || pending[1] === "F" || pending[1] === "t" || pending[1] === "T")),
    escapeFromInsert: () => {
      resetPending();
      visualAnchor = null;
      visualHead = null;
      setNavigationMode("editor_normal");
      const ref = options.getRef();
      if (ref) {
        ref.run("singleSelection");
        ref.focus();
      }
    },
    blur: () => {
      resetPending();
      visualAnchor = null;
      visualHead = null;
      options.getRef()?.blur();
    },
  };

  return {
    onFocus: () => {
      if (disposed) return;
      registerFocusedVimEditor(activeHandle);
    },
    onBlur: () => {
      resetPending();
      visualAnchor = null;
      visualHead = null;
      unregisterFocusedVimEditor(activeHandle);
    },
    handleKey: enqueueKey,
    executeExCommand: async (raw: string) => {
      const cmd = raw.trim();
      if (!cmd) {
        options.getRef()?.focus();
        return;
      }
      if (/^\d+$/.test(cmd)) {
        const lineNum = Math.max(0, Number.parseInt(cmd, 10) - 1);
        const ref = options.getRef();
        ref?.goToLine(lineNum);
        ref?.focus();
        return;
      }
      if (cmd === "w" || cmd === "write") {
        if (options.isReadOnly()) {
          showFlashToast("Buffer is read-only", "error", 1600);
          options.getRef()?.focus();
          return;
        }
        const saved = options.onSave ? await Promise.resolve(options.onSave()).catch(() => false) : false;
        if (disposed) return;
        if (saved) {
          showFlashToast("Saved buffer", "success", 1200);
        } else {
          showFlashToast("Save failed", "error", 1800);
        }
        options.getRef()?.focus();
        return;
      }
      if (cmd === "q" || cmd === "q!" || cmd === "quit") {
        unregisterFocusedVimEditor(activeHandle);
        options.onClose?.();
        return;
      }
      if (cmd === "wq" || cmd === "wq!" || cmd === "x") {
        if (options.isReadOnly()) {
          showFlashToast("Buffer is read-only", "error", 1600);
          options.getRef()?.focus();
          return;
        }
        const saved = options.onSave ? await Promise.resolve(options.onSave()).catch(() => false) : false;
        if (disposed) return;
        if (!saved) {
          showFlashToast("Save failed", "error", 1800);
          options.getRef()?.focus();
          return;
        }
        showFlashToast("Saved buffer", "success", 1200);
        unregisterFocusedVimEditor(activeHandle);
        options.onClose?.();
        return;
      }
      showFlashToast(`Unknown command :${cmd}`, "error", 1600);
      options.getRef()?.focus();
    },
    executeSearch: (query: string, direction: "forward" | "backward") => {
      lastSearchDirection = direction;
      options.onSetSearch(query, direction);
      const ref = options.getRef();
      if (ref) {
        ref.focus();
        if (query) {
          ref.run(direction === "forward" ? "findNext" : "findPrevious");
        }
      }
    },
    returnToNormal: () => {
      const ref = options.getRef();
      if (ref) {
        ref.focus();
        if (isNeovimPreset()) {
          registerFocusedVimEditor(activeHandle);
        }
      }
    },
    dispose: () => {
      disposed = true;
      unregisterFocusedVimEditor(activeHandle);
    },
  };
}
