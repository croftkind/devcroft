import { Text, View } from "nsh";
import { Button } from "nsh/base";
import type { AgentStatus, InspectorItem } from "./workspacePreview";
import { Icon, toolbarButtonClass, type IconName } from "./workspaceUI";

export { toolbarButtonClass };
export const agentColors: Record<AgentStatus, string> = { Blocked: "#f6a91a", Running: "#71a9fe", Completed: "#44c797" };

export function ToolbarButton(props: { label: string; accessibilityLabel?: string; icon: IconName; selected?: boolean; onPress?: () => void; color?: string; class?: string }) {
  return (
    <Button accessibilityLabel={props.accessibilityLabel ?? props.label} selected={props.selected} onPress={props.onPress} class={`${toolbarButtonClass} ${props.class ?? ""}`}>
      <Icon name={props.icon} size={13} color={props.color} />
      <Text class={`text-[11px] font-medium ${props.selected ? "text-[#f0f2f8]" : "text-[#c6c6d0]"}`}>{props.label}</Text>
    </Button>
  );
}

export function AgentCard(props: { item: InspectorItem; onOpen?: () => void; onAddress?: () => void }) {
  const audit = props.item.id === "audit";
  const color = audit ? "#a78bfa" : agentColors[props.item.status ?? "Running"];
  return (
    <View class="min-w-0 flex-row items-start gap-2.5 rounded-xl border bg-[#111115] px-3 py-2.5" style={{ borderColor: audit ? "#44365c" : props.item.status === "Completed" ? "#23463a" : "#2c2c34" }}>
      <View class="h-6 w-6 shrink-0 items-center justify-center rounded-md bg-[#22222b]">
        <Icon name={audit ? "shield" : props.item.status === "Completed" ? "check" : "chip"} size={13} color={color} />
      </View>
      <View class="min-w-0 flex-1 gap-1">
        <View class="flex-row flex-wrap items-center gap-1.5">
          <Text class="min-w-0 flex-1 text-[12px] font-semibold text-[#ededf1]">{props.item.title}</Text>
          {props.onAddress && <ToolbarButton label="Address in Main" icon="reply" color={color} onPress={props.onAddress} />}
          {props.onOpen && <Button accessibilityLabel={`Open thread: ${props.item.title}`} onPress={props.onOpen} class={toolbarButtonClass}>
            <Text class="text-[10px] text-[#d7d7de]">Open thread</Text>
          </Button>}
        </View>
        <Text class="font-mono text-[10px] text-[#9c9ca9]">{props.item.subtitle}</Text>
        <Text class="text-[12px] leading-[18px] text-[#c5c5ce]">{props.item.detail}</Text>
      </View>
    </View>
  );
}
