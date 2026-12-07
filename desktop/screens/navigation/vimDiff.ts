import { Clipboard } from "nsh";
import type { DiffLineRange, DiffViewRef } from "nsh/base";
import { showFlashToast } from "./hintRegistry";
import {
  clearActiveDiffVisual,
  registerActiveDiffVisual,
  type ActiveDiffVisual,
  type PaneId,
} from "./navigationStore";

/**
 * Extracts the concatenated hunk excerpt lines for the requested diff side ("new" or "old"),
 * matching NSH DiffView's 0-based selection coordinate space.
 */
export function extractDiffSideLines(patch: string, side: "new" | "old"): string[] {
  const out: string[] = [];
  let inHunk = false;
  for (const rawLine of patch.split("\n")) {
    if (rawLine.startsWith("@@ ")) {
      inHunk = true;
      continue;
    }
    if (!inHunk) continue;
    if (rawLine.startsWith("diff --git ") || rawLine.startsWith("--- ") || rawLine.startsWith("+++ ")) {
      inHunk = false;
      continue;
    }
    if (rawLine.startsWith("\\")) continue;
    if (rawLine.startsWith("+")) {
      if (side === "new") out.push(rawLine.slice(1));
    } else if (rawLine.startsWith("-")) {
      if (side === "old") out.push(rawLine.slice(1));
    } else if (rawLine.startsWith(" ")) {
      out.push(rawLine.slice(1));
    }
  }
  return out;
}

export type DiffVisualOptions = {
  paneId: PaneId;
  getDiffRef: () => DiffViewRef | undefined;
  getPatch: () => string;
  onSelectionChange: (range: DiffLineRange | null) => void;
};

export type DiffVisualController = {
  isActive: () => boolean;
  start: () => void;
  move: (delta: number) => void;
  top: () => void;
  bottom: () => void;
  yank: () => void;
  commit: (action: (range: DiffLineRange) => void) => void;
  clear: () => void;
  dispose: () => void;
};

export function createDiffVisualController(options: DiffVisualOptions): DiffVisualController {
  let active = false;
  let initializing = false;
  let side: "new" | "old" = "new";
  let anchorLine = 0;
  let cursorLine = 0;
  let maxLine = 0;
  let sessionSeq = 0;
  let pendingQueue: Array<() => void> = [];

  const currentRange = (): DiffLineRange => {
    const start = Math.max(0, Math.min(anchorLine, cursorLine));
    const end = Math.max(start, Math.min(maxLine, Math.max(anchorLine, cursorLine)));
    return { side, start, end };
  };

  const applyRange = (): DiffLineRange => {
    const range = currentRange();
    options.getDiffRef()?.setSelectedLines(range);
    options.onSelectionChange(range);
    return range;
  };

  const clearInternal = (notifyStore: boolean) => {
    sessionSeq += 1;
    initializing = false;
    pendingQueue = [];
    const wasActive = active;
    active = false;
    if (wasActive) {
      options.getDiffRef()?.setSelectedLines(null);
      options.onSelectionChange(null);
    }
    if (notifyStore) {
      clearActiveDiffVisual(visualHandle);
    }
  };

  const visualHandle: ActiveDiffVisual = {
    paneId: options.paneId,
    clear: () => clearInternal(false),
  };

  const clear = () => clearInternal(true);

  const runWhenReady = (fn: () => void) => {
    if (!active) return;
    if (!initializing) {
      fn();
      return;
    }
    const seq = sessionSeq;
    pendingQueue.push(() => {
      if (!active || seq !== sessionSeq) return;
      fn();
    });
  };

  const start = () => {
    const ref = options.getDiffRef();
    const patch = options.getPatch();
    const newLines = extractDiffSideLines(patch, "new");
    const oldLines = extractDiffSideLines(patch, "old");
    side = newLines.length > 0 ? "new" : "old";
    const lines = side === "new" ? newLines : oldLines;
    if (!lines.length) return;
    maxLine = Math.max(0, lines.length - 1);
    const seq = ++sessionSeq;
    active = true;
    pendingQueue = [];
    anchorLine = 0;
    cursorLine = 0;

    registerActiveDiffVisual(visualHandle);

    if (!ref) {
      initializing = false;
      applyRange();
      return;
    }

    // Buffer subsequent visual commands until hunks()/currentHunk() resolve so fast input
    // after navigating to a later hunk starts from that hunk's true anchor.
    initializing = true;
    void Promise.all([
      ref.hunks().catch(() => []),
      ref.currentHunk().catch(() => null),
    ]).then(([hunks, curIdx]) => {
      if (!active || seq !== sessionSeq) return;
      const hunk = (curIdx !== null ? hunks.find((h) => h.index === curIdx) : undefined) ?? hunks[0];
      if (hunk) {
        const startPos = side === "new" ? hunk.newStart : hunk.oldStart;
        const clamped = Math.max(0, Math.min(maxLine, startPos));
        anchorLine = clamped;
        cursorLine = clamped;
      }
      initializing = false;
      applyRange();
      const queued = pendingQueue;
      pendingQueue = [];
      for (const task of queued) {
        if (!active || seq !== sessionSeq) break;
        task();
      }
    });
  };

  const move = (delta: number) => {
    runWhenReady(() => {
      cursorLine = Math.max(0, Math.min(maxLine, cursorLine + delta));
      applyRange();
    });
  };

  const top = () => {
    runWhenReady(() => {
      cursorLine = 0;
      applyRange();
    });
  };

  const bottom = () => {
    runWhenReady(() => {
      cursorLine = maxLine;
      applyRange();
    });
  };

  const commit = (action: (range: DiffLineRange) => void) => {
    runWhenReady(() => {
      const range = currentRange();
      clear();
      action(range);
    });
  };

  const yank = () => {
    runWhenReady(() => {
      const ref = options.getDiffRef();
      const range = currentRange();
      const fallbackLines = extractDiffSideLines(options.getPatch(), range.side).slice(range.start, range.end + 1);
      const lineCount = range.end - range.start + 1;

      // Capture the native selected text BEFORE clearing the current visual session, and exit
      // this visual session immediately so an async selectedText() completion can never clear a
      // newer visual session started afterward.
      const textPromise = ref
        ? ref.selectedText().catch(() => "")
        : Promise.resolve("");

      clear();

      void textPromise.then((text) => {
        const payload = text || fallbackLines.join("\n");
        if (!payload) {
          showFlashToast("Nothing selected to yank", "info", 1200);
          return;
        }
        void Clipboard.writeText(payload).then((status) => {
          if (status === "failed") {
            showFlashToast("Clipboard unavailable", "error", 1600);
          } else {
            showFlashToast(
              `Yanked ${lineCount} diff ${lineCount === 1 ? "line" : "lines"}`,
              "success",
              1500,
            );
          }
        }).catch(() => {});
      });
    });
  };

  return {
    isActive: () => active,
    start,
    move,
    top,
    bottom,
    yank,
    commit,
    clear,
    dispose: () => clearInternal(true),
  };
}
