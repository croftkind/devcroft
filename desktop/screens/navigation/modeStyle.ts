import { navigationMode, type NavigationMode } from "./navigationStore";

const MODE_STYLE: Record<NavigationMode, { label: string; bg: string; border: string; text: string }> = {
  normal: { label: "NORMAL", bg: "#152036", border: "#324c7d", text: "#8cb4ff" },
  insert: { label: "INSERT", bg: "#142a1f", border: "#2f644a", text: "#7de0ad" },
  terminal: { label: "TERMINAL", bg: "#2b2113", border: "#6b4f24", text: "#e8bb74" },
  editor_normal: { label: "E-NORMAL", bg: "#152036", border: "#324c7d", text: "#8cb4ff" },
  editor_visual: { label: "VISUAL", bg: "#2c1926", border: "#6e3459", text: "#f28cb8" },
  editor_visual_line: { label: "V-LINE", bg: "#2c1926", border: "#6e3459", text: "#f28cb8" },
  hint: { label: "FLASH", bg: "#122933", border: "#2c677d", text: "#7cd8f5" },
  leader: { label: "LEADER", bg: "#231a35", border: "#553b82", text: "#c7a4ff" },
};

export const navigationModeStyle = () => MODE_STYLE[navigationMode()];
