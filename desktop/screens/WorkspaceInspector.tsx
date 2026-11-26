import { Scroll, Text, View } from "nsh";
import { Button } from "nsh/base";
import { agentColors, ToolbarButton, toolbarButtonClass } from "./WorkspaceActivity";
import type { InspectorItem, InspectorSection } from "./workspacePreview";
import { Icon, IconButton, type IconName } from "./workspaceUI";
import type { TaskTool } from "./WorkspaceViews";

const sections: { id: InspectorSection; title: string; icon: IconName; color: string }[] = [
  { id: "repositories", title: "Modified repositories", icon: "folder", color: "#a2a2ae" },
  { id: "threads", title: "Threads & reviews", icon: "bubble", color: "#78a5f5" },
  { id: "artifacts", title: "Artifacts", icon: "layers", color: "#a78bfa" },
  { id: "pull-requests", title: "Pull requests", icon: "branch", color: "#5bcc9f" },
];

function InspectorRow(props: { item: InspectorItem; icon: IconName; color: string; onSelect: (item: InspectorItem, tool?: TaskTool) => void }) {
  const thread = props.item.section === "threads";
  const repository = props.item.section === "repositories";
  const blocked = () => props.item.status === "Blocked";
  const color = () => props.item.status ? agentColors[props.item.status] : props.color;
  return (
    <View class={`gap-1 rounded-lg border py-1.5 ${blocked() ? "border-[#795318] bg-[#322516] px-2" : thread ? "border-transparent px-1" : "border-[#2b2b31] bg-[#101014] px-2"}`}>
      {blocked() && <Text class="text-[10px] font-semibold text-[#f6b134]">⚠ {props.item.meta ?? "Blocked"}</Text>}
      <Button accessibilityLabel={props.item.title} class="min-w-0 flex-row items-center gap-1.5 rounded hover:bg-[#26262c]" onPress={() => props.onSelect(props.item)}>
        <Icon name={blocked() ? "alert" : props.item.status === "Completed" ? "check" : props.icon} color={color()} size={12} />
        <Text class="min-w-0 flex-1 line-clamp-1 text-[12px] font-semibold text-[#dddde5]">{props.item.title}</Text>
        {props.item.additions && repository && <Text class="shrink-0 font-mono text-[10px] text-[#5bcc9f]">{props.item.additions} <Text class="text-[#ed7b76]">{props.item.deletions}</Text></Text>}
        {props.item.meta && !thread && <Text class="text-[10px] text-[#a4a4b0]">{props.item.meta}</Text>}
      </Button>
      {props.item.subtitle && <Text class={`ml-[17px] line-clamp-1 text-[10px] ${repository ? "font-mono text-[#e8b454]" : "text-[#a1a1ad]"}`}>{props.item.subtitle}</Text>}
      {repository && (
        <View class="ml-3 flex-row gap-1">
          {(["diff", "editor", "review"] as const).map((tool) => (
            <Button class={`${toolbarButtonClass} h-[19px] px-1.5`} onPress={() => props.onSelect(props.item, tool)}>
              <Text class="text-[10px] capitalize text-[#aaaab7]">{tool}</Text>
            </Button>
          ))}
        </View>
      )}
      {blocked() && <ToolbarButton label="Review & Approve" icon="alert" color="#f6b134" onPress={() => props.onSelect(props.item)} />}
      {props.item.section === "pull-requests" && props.item.checks && (
        <View class="flex-row flex-wrap items-center justify-between gap-1">
          <Text class="font-mono text-[10px] text-[#69cfa5]">{props.item.checks} {props.item.additions} <Text class="text-[#ed7b76]">{props.item.deletions}</Text></Text>
          <Text class="font-mono text-[10px] text-[#efbb62]">{props.item.unresolved} unresolved</Text>
        </View>
      )}
    </View>
  );
}

export function WorkspaceInspector(props: { items: InspectorItem[]; overlay: boolean; onSelect: (item: InspectorItem, tool?: TaskTool) => void; onClose: () => void }) {
  return (
    <View accessibilityLabel="Task inspector" class={`w-[272px] shrink-0 px-2.5 py-3 ${props.overlay ? "absolute bottom-0 right-0 top-0 z-10" : "min-h-0"}`}>
      <Scroll class="shrink overflow-hidden rounded-xl border border-[#29292f] bg-[#141418]" scrollbar={false}>
        {props.overlay && <View class="items-end px-1"><IconButton label="Close inspector" icon="close" size={12} onPress={props.onClose} /></View>}
        {() => !props.items.length ? <Text class="p-3 text-xs text-[#a1a1ac]">No task activity yet.</Text> : sections.map((section) => {
          const items = props.items.filter((item) => item.section === section.id);
          if (!items.length) return null;
          const blocked = items.filter((item) => item.status === "Blocked").length;
          return (
            <View class="gap-1 border-b border-[#29292f] px-2 py-2 last:border-transparent">
              <View class="flex-row items-center justify-between gap-1 px-1 pb-0.5">
                <Text class="text-[10px] font-bold uppercase tracking-[0.6px] text-[#90909d]">{section.title}</Text>
                <Text class={`text-[10px] ${blocked ? "text-[#f6b134]" : "text-[#90909d]"}`}>{blocked ? `${blocked} blocked` : items.length}</Text>
              </View>
              {items.map((item) => <InspectorRow item={item} icon={section.icon} color={section.color} onSelect={props.onSelect} />)}
            </View>
          );
        })}
      </Scroll>
    </View>
  );
}
