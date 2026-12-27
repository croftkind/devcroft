import { token } from "nsh";
import { navigationMode, type NavigationMode } from "./navigationStore";

const modes = {
  normal: { label: "NORMAL", tone: "dev-link" },
  insert: { label: "INSERT", tone: "dev-positive" },
  terminal: { label: "TERMINAL", tone: "dev-caution" },
  editor_normal: { label: "E-NORMAL", tone: "dev-link" },
  editor_visual: { label: "VISUAL", tone: "dev-violet" },
  editor_visual_line: { label: "V-LINE", tone: "dev-violet" },
} as const satisfies Record<NavigationMode, { label: string; tone: string }>;

export function navigationModeStyle() {
  const { label, tone } = modes[navigationMode()];
  const text = token(tone);
  const rgb = text.slice(0, 7);
  return { label, text, bg: rgb + "18", border: rgb + "55", focus: rgb + "82" };
}
