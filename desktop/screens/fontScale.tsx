import { Storage, Text as NshText, cleanup, signal, split, type InputRef, type StyleProp, type TextProps, type TextStyle } from "nsh";
import {
  Input as NshInput,
  TextView as NshTextView,
  type InputProps,
  type TextViewClasses,
  type TextViewProps,
  type TextViewStyles,
} from "nsh/base";
import { navigationMode, registerFocusedInput, unregisterFocusedInput } from "./navigation/navigationStore";
import { cancelHintSession } from "./navigation/hintRegistry";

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
    if (index !== null) _presetIndex.set(index);
  })
  .catch(() => {});

function setPresetIndex(index: number): void {
  const clamped = Math.min(FONT_SCALE_PRESETS.length - 1, Math.max(0, index));
  _presetIndex.set(clamped);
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

export function setAppFontScale(next: number): void {
  setPresetIndex(nearestPresetIndexByFactor(next));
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
 * Scales a font size by the active preset and snaps to a crisp integer pixel size
 * so glyphs never render with blurry fractional point sizes.
 */
export function scaleFont(base: number): number {
  return Math.max(8, Math.round(base * appFontScale()));
}

/**
 * Scales a line height and snaps to a crisp integer pixel value while keeping
 * enough vertical room for the scaled font size.
 */
export function scaleLineHeight(baseLine: number, baseFont?: number): number {
  const scaled = Math.round(baseLine * appFontScale());
  if (baseFont !== undefined) {
    return Math.max(scaleFont(baseFont) + 2, scaled);
  }
  return Math.max(10, scaled);
}

const TAILWIND_FONT_SIZES: Record<string, number> = {
  "text-xs": 12,
  "text-sm": 14,
  "text-base": 16,
  "text-lg": 18,
  "text-xl": 20,
  "text-2xl": 24,
  "text-3xl": 30,
};

function parseClassMetrics(className?: string | null): { fontSize?: number; lineHeight?: number } {
  if (!className) return {};
  let fontSize: number | undefined;
  let lineHeight: number | undefined;
  for (const token of className.split(/\s+/)) {
    if (!token) continue;
    const pxMatch = /^text-\[(\d+(?:\.\d+)?)px\]$/.exec(token);
    if (pxMatch) {
      fontSize = Number(pxMatch[1]);
      continue;
    }
    if (token in TAILWIND_FONT_SIZES) {
      fontSize = TAILWIND_FONT_SIZES[token];
      continue;
    }
    const lhMatch = /^leading-\[(\d+(?:\.\d+)?)px\]$/.exec(token);
    if (lhMatch) {
      lineHeight = Number(lhMatch[1]);
    }
  }
  return { fontSize, lineHeight };
}

function extractStyleMetrics(style: unknown): { fontSize?: number; lineHeight?: number } {
  if (!style) return {};
  if (Array.isArray(style)) {
    let fontSize: number | undefined;
    let lineHeight: number | undefined;
    for (const item of style) {
      const m = extractStyleMetrics(item);
      if (m.fontSize !== undefined) fontSize = m.fontSize;
      if (m.lineHeight !== undefined) lineHeight = m.lineHeight;
    }
    return { fontSize, lineHeight };
  }
  if (typeof style === "object") {
    const record = style as { fontSize?: unknown; lineHeight?: unknown };
    return {
      fontSize: typeof record.fontSize === "number" ? record.fontSize : undefined,
      lineHeight: typeof record.lineHeight === "number" ? record.lineHeight : undefined,
    };
  }
  return {};
}

function scaledTextStyle<S extends TextStyle>(
  className: string | undefined,
  style: StyleProp<S>,
  fallbackFontSize?: number,
): StyleProp<S> {
  const factor = appFontScale();
  const parsed = parseClassMetrics(className);
  const inline = extractStyleMetrics(style);
  const baseFont = inline.fontSize ?? parsed.fontSize;
  const baseLine = inline.lineHeight ?? parsed.lineHeight;

  const effectiveFont = baseFont ?? (factor !== 1 ? fallbackFontSize : undefined);
  if (effectiveFont === undefined && baseLine === undefined) return style;

  const nextFont = effectiveFont !== undefined ? scaleFont(effectiveFont) : undefined;
  const nextLine = baseLine !== undefined ? scaleLineHeight(baseLine, effectiveFont) : undefined;

  if (
    factor === 1 &&
    (nextFont === undefined || nextFont === baseFont) &&
    (nextLine === undefined || nextLine === baseLine)
  ) {
    return style;
  }

  const override: TextStyle = {
    ...(nextFont !== undefined ? { fontSize: nextFont } : {}),
    ...(nextLine !== undefined ? { lineHeight: nextLine } : {}),
  };
  return style ? [style, override as S] : (override as S);
}

export function Text(props: TextProps) {
  const [local, rest] = split(props, ["style", "children"]);
  return (
    <NshText {...rest} style={scaledTextStyle(props.class, local.style, DEFAULT_BASE_FONT_SIZE)}>
      {local.children}
    </NshText>
  );
}

export function Input(props: InputProps) {
  const [local, rest] = split(props, ["style", "ref", "onFocus", "onBlur"]);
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
        if (navigationMode() === "hint") cancelHintSession();
        if (node) registerFocusedInput(node);
        local.onFocus?.();
      }}
      onBlur={() => {
        if (node) unregisterFocusedInput(node);
        local.onBlur?.();
      }}
      style={scaledTextStyle(props.class, local.style, DEFAULT_BASE_FONT_SIZE)}
    />
  );
}

type TextViewPartKey = keyof TextViewStyles;

// Built-in default typography metrics from nsh-base TextView.
const TEXT_VIEW_DEFAULT_METRICS: Partial<Record<TextViewPartKey, { fontSize: number; lineHeight?: number }>> = {
  root: { fontSize: 15, lineHeight: 26 },
  heading1: { fontSize: 27, lineHeight: 34 },
  heading2: { fontSize: 20, lineHeight: 27 },
  heading3: { fontSize: 17, lineHeight: 23 },
  heading4: { fontSize: 15, lineHeight: 20 },
  heading5: { fontSize: 15, lineHeight: 20 },
  heading6: { fontSize: 15, lineHeight: 20 },
  code: { fontSize: 13 },
  codeBlockCode: { fontSize: 13, lineHeight: 21 },
  tableCell: { fontSize: 14, lineHeight: 22 },
  footnotes: { fontSize: 13, lineHeight: 21 },
  small: { fontSize: 13 },
};

function mergePartStyle(
  existing: StyleProp<TextStyle> | undefined,
  override: TextStyle,
): StyleProp<TextStyle> {
  return existing ? [existing, override] : override;
}

function scaledTextViewStyles(
  rootClass: string | undefined,
  classes: TextViewClasses | undefined,
  styles: TextViewStyles | undefined,
): TextViewStyles {
  const next: TextViewStyles = styles ? { ...styles } : {};
  const partKeys = new Set<TextViewPartKey>(Object.keys(TEXT_VIEW_DEFAULT_METRICS) as TextViewPartKey[]);
  if (classes) {
    for (const key of Object.keys(classes) as TextViewPartKey[]) {
      partKeys.add(key);
    }
  }
  if (styles) {
    for (const key of Object.keys(styles) as TextViewPartKey[]) {
      partKeys.add(key);
    }
  }

  for (const part of partKeys) {
    const defaults = TEXT_VIEW_DEFAULT_METRICS[part];
    const partClass = part === "root"
      ? [rootClass, classes?.root].filter(Boolean).join(" ") || undefined
      : classes?.[part];
    const parsed = parseClassMetrics(partClass);
    const inline = extractStyleMetrics(styles?.[part]);
    const baseFont = inline.fontSize ?? parsed.fontSize ?? defaults?.fontSize;
    const baseLine = inline.lineHeight ?? parsed.lineHeight ?? defaults?.lineHeight;
    if (baseFont === undefined && baseLine === undefined) continue;

    const override: TextStyle = {
      ...(baseFont !== undefined ? { fontSize: scaleFont(baseFont) } : {}),
      ...(baseLine !== undefined ? { lineHeight: scaleLineHeight(baseLine, baseFont) } : {}),
    };
    next[part] = mergePartStyle(styles?.[part], override);
  }

  return next;
}

function ScaledTextView(props: TextViewProps) {
  const [local, rest] = split(props, ["style", "styles"]);
  return (
    <NshTextView
      {...rest}
      style={scaledTextStyle(props.class, local.style as StyleProp<TextStyle>)}
      styles={scaledTextViewStyles(props.class, props.classes, local.styles)}
    />
  );
}

export const TextView = Object.assign(ScaledTextView, {
  parse: NshTextView.parse,
  plainText: NshTextView.plainText,
});
