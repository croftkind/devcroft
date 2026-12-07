import { Clipboard, batch, cleanup, signal, windowSize, type ViewRef } from "nsh";
import {
  activePane,
  enterHintMode,
  exitHintMode,
  isNeovimPreset,
  navigationMode,
  setActivePane,
  updateHintPending,
  type PaneId,
} from "./navigationStore";
import { focusPane, getPaneController } from "./paneRegistry";

export type HintActionKind = "activate" | "secondary" | "yank";

export type HintTargetDescriptor = {
  id: string;
  label: string;
  paneId?: PaneId;
  priority?: number;
  getRef: () => ViewRef | undefined;
  /** Optional focusable control ref when `getRef()` measures a composite row container. */
  getFocusRef?: () => ViewRef | undefined;
  /** Optional custom focus handler (e.g. selecting a row inside a `<Tree>`). */
  onFocus?: () => void;
  clipRef?: () => ViewRef | undefined;
  isAvailable?: () => boolean;
  onActivate?: () => void;
  onSecondary?: () => void;
  getYankText?: () => string | null | undefined;
};

export type ActiveHintItem = {
  id: string;
  label: string;
  tag: string;
  x: number;
  y: number;
  width: number;
  height: number;
  paneId?: PaneId;
  target: HintTargetDescriptor;
};

export type FlashToast = {
  message: string;
  tone: "info" | "success" | "error";
};

// Home-row-first ergonomic alphabet (26 unique lowercase letters).
export const HINT_ALPHABET = "asdfjklghqwertyuiopzxcvbnm";

/**
 * Deterministic prefix-free label allocator.
 * - Up to 26 targets receive 1-letter home-row tags (`a`, `s`, `d`, ...).
 * - Above 26 targets, reserves the minimum number of trailing letters as 2-letter
 *   prefixes so the highest-priority targets (active pane first) keep 1-letter tags
 *   with zero prefix ambiguity.
 */
export function allocateHintLabels(count: number, alphabet = HINT_ALPHABET): string[] {
  if (count <= 0) return [];
  const k = alphabet.length;
  if (count <= k) {
    return Array.from({ length: count }, (_, i) => alphabet[i]);
  }
  const capped = Math.min(count, k * k);
  const groupCount = Math.min(k, Math.ceil((capped - k) / (k - 1)));
  const singleCount = k - groupCount;

  const labels: string[] = [];
  for (let i = 0; i < singleCount && labels.length < capped; i++) {
    labels.push(alphabet[i]);
  }
  for (let g = 0; g < groupCount && labels.length < capped; g++) {
    const prefix = alphabet[k - 1 - g];
    for (let j = 0; j < k && labels.length < capped; j++) {
      labels.push(`${prefix}${alphabet[j]}`);
    }
  }
  return labels;
}

type Rect = { x: number; y: number; width: number; height: number };

const targets = new Map<string, HintTargetDescriptor>();

const _activeHints = signal<ActiveHintItem[]>([]);
const _hintAction = signal<HintActionKind>("activate");
const _hintTypedPrefix = signal<string>("");
const _flashToast = signal<FlashToast | null>(null);

let sessionSeq = 0;
let resolvingMatch = false;
let toastTimer: ReturnType<typeof setTimeout> | undefined;

export const activeHints = () => _activeHints();
export const hintAction = () => _hintAction();
export const hintTypedPrefix = () => _hintTypedPrefix();
export const flashToast = () => _flashToast();

export function showFlashToast(message: string, tone: FlashToast["tone"] = "info", durationMs = 1800): void {
  if (toastTimer !== undefined) {
    clearTimeout(toastTimer);
    toastTimer = undefined;
  }
  _flashToast.set({ message, tone });
  toastTimer = setTimeout(() => {
    toastTimer = undefined;
    _flashToast.set(null);
  }, durationMs);
}

function invalidateIfActiveTarget(id: string): void {
  if (navigationMode() !== "hint") return;
  if (_activeHints().some((item) => item.id === id)) {
    cancelHintSession();
  }
}

export function invalidateHintsOnScroll(): void {
  if (navigationMode() === "hint") {
    cancelHintSession();
  }
}

export function registerHintTarget(descriptor: HintTargetDescriptor): () => void {
  targets.set(descriptor.id, descriptor);
  return () => {
    if (targets.get(descriptor.id) === descriptor) {
      targets.delete(descriptor.id);
      invalidateIfActiveTarget(descriptor.id);
    }
  };
}

/**
 * Component-scoped helper that registers a hint target and automatically unregisters
 * on component cleanup.
 */
export function useHintTarget(descriptor: HintTargetDescriptor): void {
  const dispose = registerHintTarget(descriptor);
  cleanup(dispose);
}

/**
 * Ref callback factory for attaching a Flash hint directly to a `<View ref={hintRef(...)}>`
 * (safe inside components and reactive `.map(...)` scopes; automatically cleans up when the
 * owning scope disposes or unmounts).
 */
export function hintRef(
  descriptor: Omit<HintTargetDescriptor, "getRef">,
  chainRef?: (node: ViewRef) => void,
): (node: ViewRef) => void {
  let registered: HintTargetDescriptor | undefined;
  let disposed = false;
  try {
    cleanup(() => {
      disposed = true;
      if (registered && targets.get(descriptor.id) === registered) {
        targets.delete(descriptor.id);
        invalidateIfActiveTarget(descriptor.id);
      }
      registered = undefined;
    });
  } catch {
    // Allow use outside an active reactive owner (e.g. unit tests)
  }
  return (node: ViewRef) => {
    chainRef?.(node);
    if (disposed) return;
    registered = {
      ...descriptor,
      getRef: () => node,
    };
    targets.set(descriptor.id, registered);
  };
}

function actionPrefixLabel(action: HintActionKind, typed: string): string {
  const base = action === "activate" ? "f" : action === "secondary" ? "F" : "yf";
  return typed ? `${base} ${typed}` : base;
}

function supportsAction(target: HintTargetDescriptor, action: HintActionKind): boolean {
  if (target.isAvailable && !target.isAvailable()) return false;
  if (action === "activate") return typeof target.onActivate === "function";
  if (action === "secondary") return typeof target.onSecondary === "function" || typeof target.onActivate === "function";
  if (action === "yank") {
    if (typeof target.getYankText !== "function") return false;
    const val = target.getYankText();
    return typeof val === "string" && val.length > 0;
  }
  return false;
}

async function measureNode(node: ViewRef | undefined): Promise<Rect | null> {
  if (!node) return null;
  try {
    const res = await node.measure();
    if (!res) return null;
    const width = res.bounds.size.width;
    const height = res.bounds.size.height;
    const x = res.pagePosition.x;
    const y = res.pagePosition.y;
    if (!Number.isFinite(x) || !Number.isFinite(y) || width <= 0 || height <= 0) {
      return null;
    }
    return { x, y, width, height };
  } catch {
    return null;
  }
}

function intersectsViewport(rect: Rect, clip: Rect): boolean {
  const overlapX = Math.min(rect.x + rect.width, clip.x + clip.width) - Math.max(rect.x, clip.x);
  const overlapY = Math.min(rect.y + rect.height, clip.y + clip.height) - Math.max(rect.y, clip.y);
  // Require meaningful overlap so items clipped just off the edge of a Scroll are excluded.
  return overlapX >= Math.min(6, rect.width * 0.5) && overlapY >= Math.min(6, rect.height * 0.5);
}

/**
 * Measures all registered targets matching `action` in parallel, filters out invisible/clipped
 * targets, sorts active-pane + high-priority targets first, and allocates prefix-free tags.
 */
export async function startHintSession(action: HintActionKind): Promise<boolean> {
  if (!isNeovimPreset()) return false;

  const seq = ++sessionSeq;
  resolvingMatch = false;
  const win = windowSize();
  const winRect: Rect = { x: 0, y: 0, width: win.width, height: win.height };
  const focusedPane = activePane();

  const candidates = [...targets.values()].filter((t) => supportsAction(t, action));

  if (!candidates.length) {
    if (action === "yank") {
      showFlashToast("No copyable targets visible", "info", 1400);
    }
    return false;
  }

  // Enter hint mode immediately so rapid keystrokes while measure() resolves don't leak.
  batch(() => {
    _hintAction.set(action);
    _hintTypedPrefix.set("");
    _activeHints.set([]);
  });
  enterHintMode(actionPrefixLabel(action, ""));

  // Measure explicit pane clipTarget containers (never focusTarget) alongside targets in parallel.
  const paneIds = new Set<PaneId>();
  const customClips = new Map<ViewRef, Promise<Rect | null>>();
  for (const t of candidates) {
    if (t.paneId) paneIds.add(t.paneId);
    const clipNode = t.clipRef?.();
    if (clipNode && !customClips.has(clipNode)) {
      customClips.set(clipNode, measureNode(clipNode));
    }
  }

  const paneClipPromises = new Map<PaneId, Promise<Rect | null>>();
  for (const pid of paneIds) {
    const paneClipNode = getPaneController(pid)?.clipTarget?.();
    if (paneClipNode) {
      paneClipPromises.set(pid, measureNode(paneClipNode));
    }
  }

  const [measuredTargets, paneClipsEntries, customClipEntries] = await Promise.all([
    Promise.all(candidates.map(async (target) => ({ target, rect: await measureNode(target.getRef()) }))),
    Promise.all([...paneClipPromises.entries()].map(async ([pid, p]) => [pid, await p] as const)),
    Promise.all([...customClips.entries()].map(async ([node, p]) => [node, await p] as const)),
  ]);

  // Abort if cancelled or superseded while measurements were in flight.
  if (seq !== sessionSeq || navigationMode() !== "hint") {
    return false;
  }

  const paneClips = new Map<PaneId, Rect>();
  for (const [pid, rect] of paneClipsEntries) {
    if (rect) paneClips.set(pid, rect);
  }
  const resolvedCustomClips = new Map<ViewRef, Rect>();
  for (const [node, rect] of customClipEntries) {
    if (rect) resolvedCustomClips.set(node, rect);
  }

  const visible: { target: HintTargetDescriptor; rect: Rect }[] = [];
  for (const { target, rect } of measuredTargets) {
    if (!rect) continue;
    if (!intersectsViewport(rect, winRect)) continue;
    const customClipNode = target.clipRef?.();
    const customClip = customClipNode ? resolvedCustomClips.get(customClipNode) : undefined;
    if (customClip && !intersectsViewport(rect, customClip)) continue;
    const paneClip = target.paneId ? paneClips.get(target.paneId) : undefined;
    if (paneClip && !intersectsViewport(rect, paneClip)) continue;
    visible.push({ target, rect });
  }

  if (!visible.length) {
    cancelHintSession();
    if (action === "yank") {
      showFlashToast("No copyable targets visible", "info", 1400);
    }
    return false;
  }

  // Deterministic order: active pane first -> higher priority -> top-to-bottom -> left-to-right.
  visible.sort((a, b) => {
    const aActive = a.target.paneId === focusedPane ? 1 : 0;
    const bActive = b.target.paneId === focusedPane ? 1 : 0;
    if (aActive !== bActive) return bActive - aActive;
    const aPrio = a.target.priority ?? 0;
    const bPrio = b.target.priority ?? 0;
    if (aPrio !== bPrio) return bPrio - aPrio;
    const rowDiff = Math.round(a.rect.y / 12) - Math.round(b.rect.y / 12);
    if (rowDiff !== 0) return rowDiff;
    return a.rect.x - b.rect.x;
  });

  const tags = allocateHintLabels(visible.length);
  const items: ActiveHintItem[] = [];
  for (let i = 0; i < tags.length; i++) {
    const { target, rect } = visible[i];
    items.push({
      id: target.id,
      label: target.label,
      tag: tags[i],
      x: rect.x,
      y: rect.y,
      width: rect.width,
      height: rect.height,
      paneId: target.paneId,
      target,
    });
  }

  _activeHints.set(items);
  return true;
}

export function cancelHintSession(): void {
  sessionSeq += 1;
  resolvingMatch = false;
  batch(() => {
    _activeHints.set([]);
    _hintTypedPrefix.set("");
  });
  exitHintMode();
}

export function popHintKey(): void {
  const cur = _hintTypedPrefix();
  if (!cur) {
    cancelHintSession();
    return;
  }
  const next = cur.slice(0, -1);
  _hintTypedPrefix.set(next);
  updateHintPending(actionPrefixLabel(_hintAction(), next));
}

async function executeHintMatch(seq: number, item: ActiveHintItem, action: HintActionKind): Promise<void> {
  const live = targets.get(item.id);
  if (!live || live !== item.target || !supportsAction(live, action)) {
    if (seq === sessionSeq) cancelHintSession();
    return;
  }

  // Revalidate live visibility and clipping before executing so scrolled/shifted targets cannot fire.
  const customClipNode = live.clipRef?.();
  const paneClipNode = live.paneId ? getPaneController(live.paneId)?.clipTarget?.() : undefined;
  const [rect, customClip, paneClip] = await Promise.all([
    measureNode(live.getRef()),
    customClipNode ? measureNode(customClipNode) : Promise.resolve(null),
    paneClipNode ? measureNode(paneClipNode) : Promise.resolve(null),
  ]);

  if (seq !== sessionSeq) return;

  const win = windowSize();
  const winRect: Rect = { x: 0, y: 0, width: win.width, height: win.height };
  const stillLive = targets.get(item.id);
  const visible =
    stillLive === item.target &&
    supportsAction(stillLive, action) &&
    rect !== null &&
    intersectsViewport(rect, winRect) &&
    (!customClipNode || (customClip !== null && intersectsViewport(rect, customClip))) &&
    (!paneClipNode || (paneClip !== null && intersectsViewport(rect, paneClip)));

  cancelHintSession();
  if (!visible) return;

  if (action === "activate") {
    stillLive.onActivate?.();
    return;
  }
  if (action === "secondary") {
    if (stillLive.onSecondary) {
      stillLive.onSecondary();
    } else if (stillLive.onFocus) {
      if (item.paneId) {
        setActivePane(item.paneId);
      }
      stillLive.onFocus();
    } else {
      if (item.paneId) {
        setActivePane(item.paneId);
      }
      const focusTarget = stillLive.getFocusRef?.() ?? stillLive.getRef();
      let focused = false;
      if (focusTarget) {
        try {
          focusTarget.focus();
          focused = true;
        } catch {
          // Ignore if non-focusable
        }
      }
      if (!focused && item.paneId) {
        focusPane(item.paneId);
      }
    }
    return;
  }
  if (action === "yank") {
    const payload = stillLive.getYankText?.();
    if (!payload) {
      showFlashToast("Nothing to copy", "info", 1400);
      return;
    }
    void Clipboard.writeText(payload).then((status) => {
      if (status === "failed") {
        showFlashToast("Clipboard unavailable", "error", 1800);
      } else {
        const preview = payload.length > 44 ? `${payload.slice(0, 41)}…` : payload.replace(/\s+/g, " ");
        showFlashToast(`Copied ${item.label}: ${preview}`, "success", 1800);
      }
    }).catch(() => {
      showFlashToast("Clipboard unavailable", "error", 1800);
    });
  }
}

/**
 * Feeds a typed letter into the active Flash hint session.
 * Returns `true` if the key matched or narrowed hints, `false` if it cancelled.
 */
export function handleHintKey(char: string): boolean {
  if (resolvingMatch) return true;
  const key = char.toLowerCase();
  const hints = _activeHints();
  if (!hints.length) {
    cancelHintSession();
    return false;
  }
  const action = _hintAction();
  const nextPrefix = _hintTypedPrefix() + key;

  const exact = hints.find((h) => h.tag === nextPrefix);
  if (exact) {
    resolvingMatch = true;
    const seq = sessionSeq;
    void executeHintMatch(seq, exact, action);
    return true;
  }

  const remaining = hints.filter((h) => h.tag.startsWith(nextPrefix));
  if (remaining.length > 0) {
    _hintTypedPrefix.set(nextPrefix);
    updateHintPending(actionPrefixLabel(action, nextPrefix));
    return true;
  }

  cancelHintSession();
  return false;
}

export function resetHintRegistryForTest(): void {
  sessionSeq += 1;
  resolvingMatch = false;
  targets.clear();
  if (toastTimer !== undefined) {
    clearTimeout(toastTimer);
    toastTimer = undefined;
  }
  batch(() => {
    _activeHints.set([]);
    _hintTypedPrefix.set("");
    _flashToast.set(null);
  });
}
