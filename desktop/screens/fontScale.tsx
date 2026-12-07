import { Storage, Text as NshText, cleanup, signal, split, type InputRef, type StyleProp, type TextProps, type TextStyle } from "nsh";
import { Input as NshInput, type InputProps } from "nsh/base";
import { registerFocusedInput, unregisterFocusedInput } from "./navigation/navigationStore";

const STORAGE_KEY = "devcroft.ui.fontScale";
const MIN_SCALE = 0.85;
const MAX_SCALE = 1.5;

export const FONT_SCALE_PRESETS = [
  { id: "compact", label: "Compact", factor: 0.9 },
  { id: "default", label: "Default", factor: 1.0 },
  { id: "comfortable", label: "Comfortable", factor: 1.1 },
  { id: "large", label: "Large", factor: 1.2 },
  { id: "xlarge", label: "Extra Large", factor: 1.35 },
] as const;

const _fontScale = signal(1.0);

function clampScale(value: number): number {
  if (!Number.isFinite(value)) return 1.0;
  return Math.round(Math.min(MAX_SCALE, Math.max(MIN_SCALE, value)) * 100) / 100;
}

void Storage.getItem(STORAGE_KEY)
  .then((raw) => {
    if (!raw) return;
    const parsed = Number(raw);
    if (Number.isFinite(parsed) && parsed >= MIN_SCALE && parsed <= MAX_SCALE) {
      _fontScale.set(clampScale(parsed));
    }
  })
  .catch(() => {});

export function appFontScale(): number {
  return _fontScale();
}

export function setAppFontScale(next: number): void {
  const clamped = clampScale(next);
  _fontScale.set(clamped);
  void Storage.setItem(STORAGE_KEY, String(clamped)).catch(() => {});
}

export function stepAppFontScale(delta: number): void {
  setAppFontScale(_fontScale() + delta);
}

export function resetAppFontScale(): void {
  setAppFontScale(1.0);
}

export function scaleFont(base: number): number {
  const factor = _fontScale();
  if (factor === 1) return base;
  return Math.round(base * factor * 10) / 10;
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

function parseClassMetrics(className?: string): { fontSize?: number; lineHeight?: number } {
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
): StyleProp<S> {
  const factor = _fontScale();
  if (factor === 1) return style;
  const parsed = parseClassMetrics(className);
  const inline = extractStyleMetrics(style);
  const baseFont = inline.fontSize ?? parsed.fontSize;
  const baseLine = inline.lineHeight ?? parsed.lineHeight;
  if (baseFont === undefined && baseLine === undefined) return style;
  const override: TextStyle = {
    ...(baseFont !== undefined ? { fontSize: Math.round(baseFont * factor * 10) / 10 } : {}),
    ...(baseLine !== undefined ? { lineHeight: Math.round(baseLine * factor * 10) / 10 } : {}),
  };
  return style ? [style, override as S] : (override as S);
}

export function Text(props: TextProps) {
  const [local, rest] = split(props, ["style", "children"]);
  return (
    <NshText {...rest} style={scaledTextStyle(props.class, local.style)}>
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
        if (node) registerFocusedInput(node);
        local.onFocus?.();
      }}
      onBlur={() => {
        if (node) unregisterFocusedInput(node);
        local.onBlur?.();
      }}
      style={scaledTextStyle(props.class, local.style)}
    />
  );
}
