import { Storage, Text as NshText, cleanup, setFontScale, signal, split, type InputRef } from "nsh";
import { Input as NshInput, TextView as NshTextView, type InputProps } from "nsh/base";
import { registerFocusedInput, unregisterFocusedInput } from "./navigation/navigationStore";

const STORAGE_KEY = "devcroft.ui.fontScale";
export const DEFAULT_BASE_FONT_SIZE = 14;

export const FONT_SCALE_PRESETS = [
  { id: "small", label: "Small", baseSize: 12, factor: 12 / DEFAULT_BASE_FONT_SIZE },
  { id: "compact", label: "Compact", baseSize: 13, factor: 13 / DEFAULT_BASE_FONT_SIZE },
  { id: "default", label: "Default", baseSize: 14, factor: 1 },
  { id: "comfortable", label: "Comfortable", baseSize: 15, factor: 15 / DEFAULT_BASE_FONT_SIZE },
  { id: "large", label: "Large", baseSize: 16, factor: 16 / DEFAULT_BASE_FONT_SIZE },
  { id: "xlarge", label: "Extra Large", baseSize: 18, factor: 18 / DEFAULT_BASE_FONT_SIZE },
] as const;

export type FontScalePreset = (typeof FONT_SCALE_PRESETS)[number];
export type FontScalePresetId = FontScalePreset["id"];

const DEFAULT_PRESET_INDEX = FONT_SCALE_PRESETS.findIndex((p) => p.id === "default");
const _presetIndex = signal(DEFAULT_PRESET_INDEX);

function applyRuntimeFontScale(factor: number): void {
  try {
    setFontScale(factor);
  } catch {
    // Ignore when imported in unit tests outside a mounted NSH runtime.
  }
}

function nearestPresetIndexByFactor(value: number): number {
  if (!Number.isFinite(value)) return DEFAULT_PRESET_INDEX;
  let bestIndex = DEFAULT_PRESET_INDEX;
  let bestDiff = Infinity;
  for (let i = 0; i < FONT_SCALE_PRESETS.length; i++) {
    const diff = Math.abs(FONT_SCALE_PRESETS[i].factor - value);
    if (diff < bestDiff) {
      bestDiff = diff;
      bestIndex = i;
    }
  }
  return bestIndex;
}

function parseStoredPresetIndex(raw: string): number | null {
  const byId = FONT_SCALE_PRESETS.findIndex((p) => p.id === raw);
  if (byId >= 0) return byId;
  const parsed = Number(raw);
  if (!Number.isFinite(parsed) || parsed <= 0) return null;
  if (parsed >= 8) {
    let bestIndex = DEFAULT_PRESET_INDEX;
    let bestDiff = Infinity;
    for (let i = 0; i < FONT_SCALE_PRESETS.length; i++) {
      const diff = Math.abs(FONT_SCALE_PRESETS[i].baseSize - parsed);
      if (diff < bestDiff) {
        bestDiff = diff;
        bestIndex = i;
      }
    }
    return bestIndex;
  }
  return nearestPresetIndexByFactor(parsed);
}

void Storage.getItem(STORAGE_KEY)
  .then((raw) => {
    if (!raw) return;
    const index = parseStoredPresetIndex(raw);
    if (index !== null) {
      _presetIndex.set(index);
      applyRuntimeFontScale(FONT_SCALE_PRESETS[index].factor);
    }
  })
  .catch(() => {});

function setPresetIndex(index: number): void {
  const clamped = Math.min(FONT_SCALE_PRESETS.length - 1, Math.max(0, index));
  _presetIndex.set(clamped);
  applyRuntimeFontScale(FONT_SCALE_PRESETS[clamped].factor);
  void Storage.setItem(STORAGE_KEY, FONT_SCALE_PRESETS[clamped].id).catch(() => {});
}

export function appFontPreset(): FontScalePreset {
  return FONT_SCALE_PRESETS[_presetIndex()];
}

export function appFontScale(): number {
  return appFontPreset().factor;
}

export function appFontSize(): number {
  return appFontPreset().baseSize;
}

export function canDecreaseFontScale(): boolean {
  return _presetIndex() > 0;
}

export function canIncreaseFontScale(): boolean {
  return _presetIndex() < FONT_SCALE_PRESETS.length - 1;
}

export function setAppFontPreset(id: FontScalePresetId): void {
  const index = FONT_SCALE_PRESETS.findIndex((p) => p.id === id);
  if (index >= 0) setPresetIndex(index);
}

export function stepAppFontScale(delta: number): void {
  if (delta === 0) return;
  const step = delta > 0 ? 1 : -1;
  setPresetIndex(_presetIndex() + step);
}

export function resetAppFontScale(): void {
  setPresetIndex(DEFAULT_PRESET_INDEX);
}

/**
 * Scales an explicit point font size (for Editor, DiffView, RichEditor, and GhosttyTerminal)
 * by the active preset and snaps to a crisp integer pixel size.
 */
export function scaleFont(base: number): number {
  return Math.max(8, Math.round(base * appFontScale()));
}

/**
 * Scales an explicit point line height and snaps to a crisp integer pixel value while keeping
 * enough vertical room for the scaled font size.
 */
export function scaleLineHeight(baseLine: number, baseFont?: number): number {
  const scaled = Math.round(baseLine * appFontScale());
  if (baseFont !== undefined) {
    return Math.max(scaleFont(baseFont) + 2, scaled);
  }
  return Math.max(10, scaled);
}

export const Text = NshText;
export const TextView = NshTextView;

export function Input(props: InputProps) {
  const [local, rest] = split(props, ["ref", "onFocus", "onBlur"]);
  let node: InputRef | undefined;
  cleanup(() => {
    if (node) unregisterFocusedInput(node);
  });
  return (
    <NshInput
      {...rest}
      ref={(el) => {
        node = el;
        if (typeof local.ref === "function") local.ref(el);
      }}
      onFocus={() => {
        if (node) registerFocusedInput(node);
        local.onFocus?.();
      }}
      onBlur={() => {
        if (node) unregisterFocusedInput(node);
        local.onBlur?.();
      }}
    />
  );
}
