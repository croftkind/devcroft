import { Scroll, Text, View, signal, windowSize } from "nsh";
import { Button, Popover } from "nsh/base";
import type { AgentStatus, InspectorItem } from "./workspacePreview";
import { Icon, type IconName } from "./workspaceUI";

export const toolbarButtonClass = "h-6 shrink-0 flex-row items-center justify-center gap-1.5 rounded-md border border-[#2d2d33] bg-[#141418] px-2 hover:bg-[#232329] selected:bg-[#292632] focus-visible:border-[#819bf6]";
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

export function AgentsPopover(props: { agents: InspectorItem[]; onOpen: (agent: InspectorItem) => void; onStop: (agent: InspectorItem) => void }) {
  const open = signal(false);
  const filter = signal<"All" | AgentStatus>("All");
  const filters = ["All", "Blocked", "Running", "Completed"] as const;
  const count = (status: AgentStatus) => props.agents.filter((agent) => agent.status === status).length;
  return (
    <Popover
      open={open()}
      onOpenChange={({ open: next }) => open.set(next)}
      align="end"
      offset={5}
      popupClass="overflow-hidden rounded-xl border border-[#3b3b43] bg-[#151519] shadow-xl"
      popupStyle={{ width: Math.min(380, windowSize().width - 20) }}
      trigger={
        <Button accessibilityLabel="Agents" class={`${toolbarButtonClass} border-[#775218] bg-[#2c2110]`}>
          <Icon name="agents" size={13} color="#f6b64b" />
          <Text class="text-[11px] font-semibold text-[#f3ddba]">Agents</Text>
          {count("Blocked") > 0 && <Text class="rounded bg-[#f6a91a] px-1 text-[10px] font-semibold text-[#221400]">{count("Blocked")} blocked</Text>}
          {count("Running") > 0 && <Text class="text-[10px] text-[#9cc1fb]">{count("Running")} live</Text>}
        </Button>
      }
    >
      <View class="gap-2.5 p-3">
        <Text class="text-sm font-semibold text-[#f4f4f6]">Agent sessions</Text>
        <View class="flex-row gap-1">
          {filters.map((status) => (
            <Button class={toolbarButtonClass} selected={filter() === status} onPress={() => filter.set(status)}>
              <Text class="text-[11px] text-[#c7c7ce]">{status === "All" ? status : `${status} ${count(status)}`}</Text>
            </Button>
          ))}
        </View>
        <Scroll class="max-h-[340px] shrink" scrollbar={false}>
          <View class="gap-1.5">
            {props.agents.filter((agent) => filter() === "All" || agent.status === filter()).map((agent) => (
              <View class="gap-1 rounded-lg border border-[#2b2b31] bg-[#111115] p-2">
                <Text class="text-[11px] font-semibold" style={{ color: agentColors[agent.status ?? "Running"] }}>{agent.status}{agent.meta ? ` · ${agent.meta}` : ""}</Text>
                <Text class="text-[12px] font-semibold text-[#efeff2]">{agent.title}</Text>
                <Text class="text-[11px] text-[#a6a6b2]">{agent.subtitle}</Text>
                <View class="flex-row gap-1">
                  <ToolbarButton label="Jump to thread" accessibilityLabel={`Jump to thread: ${agent.title}`} icon="bubble" onPress={() => { open.set(false); props.onOpen(agent); }} />
                  {agent.status === "Running" && <ToolbarButton label="Stop" accessibilityLabel={`Stop: ${agent.title}`} icon="stop" onPress={() => props.onStop(agent)} />}
                </View>
              </View>
            ))}
            {!props.agents.some((agent) => filter() === "All" || agent.status === filter()) && <Text class="text-xs text-[#a6a6b2]">No sessions.</Text>}
          </View>
        </Scroll>
      </View>
    </Popover>
  );
}
