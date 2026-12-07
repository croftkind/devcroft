import { View } from "nsh";
import { Button } from "nsh/base";
import { Text } from "../fontScale";
import {
  isNeovimPreset,
  navigationMode,
  pendingKeys,
  type NavigationMode,
} from "./navigationStore";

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

export function ModeStatusPill(props: { onPress?: () => void }) {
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
        class="h-6 shrink-0 flex-row items-center gap-1.5 rounded-md border px-2"
        style={{ backgroundColor: style.bg, borderColor: style.border }}
      >
        <Text class="font-mono text-[10px] font-semibold tracking-wide" style={{ color: style.text }}>
          {style.label}
        </Text>
        {pending ? (
          <View class="border-l border-[#3a3a4a] pl-1.5">
            <Text class="font-mono text-[10px] text-[#e4e4ee]">{pending}</Text>
          </View>
        ) : null}
      </Button>
    );
  };
}
