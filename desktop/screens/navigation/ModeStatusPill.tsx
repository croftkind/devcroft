import { View } from "nsh";
import { Button } from "nsh/base";
import { Text } from "../fontScale";
import {
  isNeovimPreset,
  navigationMode,
  pendingKeys,
  type NavigationMode,
} from "./navigationStore";

const MODE_STYLE: Record<NavigationMode, { label: string; shortLabel: string; bg: string; border: string; text: string }> = {
  normal: { label: "NORMAL", shortLabel: "N", bg: "#152036", border: "#324c7d", text: "#8cb4ff" },
  insert: { label: "INSERT", shortLabel: "I", bg: "#142a1f", border: "#2f644a", text: "#7de0ad" },
  terminal: { label: "TERMINAL", shortLabel: "T", bg: "#2b2113", border: "#6b4f24", text: "#e8bb74" },
  editor_normal: { label: "E-NORMAL", shortLabel: "EN", bg: "#152036", border: "#324c7d", text: "#8cb4ff" },
  editor_visual: { label: "VISUAL", shortLabel: "V", bg: "#2c1926", border: "#6e3459", text: "#f28cb8" },
  editor_visual_line: { label: "V-LINE", shortLabel: "VL", bg: "#2c1926", border: "#6e3459", text: "#f28cb8" },
  hint: { label: "FLASH", shortLabel: "F", bg: "#122933", border: "#2c677d", text: "#7cd8f5" },
  leader: { label: "LEADER", shortLabel: "L", bg: "#231a35", border: "#553b82", text: "#c7a4ff" },
};

export function ModeStatusPill(props: { compact?: boolean; onPress?: () => void }) {
  return () => {
    if (!isNeovimPreset()) return null;
    const mode = navigationMode();
    const pending = pendingKeys();
    const style = MODE_STYLE[mode];

    return (
      <Button
        accessibilityLabel={`Navigation mode: ${style.label}`}
        accessibilityHint={pending ? `Pending keys: ${pending}` : "Open keybindings settings"}
        onPress={props.onPress}
        class={props.compact
          ? "min-h-6 w-8 shrink-0 items-center justify-center rounded-md border px-1 py-0.5"
          : "h-6 shrink-0 flex-row items-center gap-1.5 rounded-md border px-2"}
        style={{ backgroundColor: style.bg, borderColor: style.border }}
      >
        <Text class="font-mono text-[10px] font-semibold tracking-wide" style={{ color: style.text }}>
          {props.compact ? style.shortLabel : style.label}
        </Text>
        {pending ? (
          <View class={props.compact ? "max-w-full" : "border-l border-[#3a3a4a] pl-1.5"}>
            <Text class="line-clamp-1 font-mono text-[10px] text-[#e4e4ee]">{pending}</Text>
          </View>
        ) : null}
      </Button>
    );
  };
}
