import { Scroll, Text, View } from "nsh";
import { Button } from "nsh/base";
import type { InspectorItem, InspectorSection } from "./workspacePreview";
import { Icon, IconButton, type IconName } from "./workspaceUI";

const sections: { id: InspectorSection; title: string; icon: IconName; color: string }[] = [
  { id: "repositories", title: "Modified Repositories", icon: "folder", color: "#b9b9c1" },
  { id: "artifacts", title: "Artifacts", icon: "layers", color: "#a18af0" },
  { id: "pull-requests", title: "Pull Requests", icon: "branch", color: "#a18af0" },
  { id: "threads", title: "Threads & Sub-agents", icon: "bubble", color: "#78a5f5" },
];

export function WorkspaceInspector(props: {
  items: InspectorItem[];
  section?: InspectorSection;
  item?: InspectorItem;
  overlay: boolean;
  onSelect: (item: InspectorItem) => void;
  onBack: () => void;
  onClose: () => void;
}) {
  const shownSections = () => sections
    .filter(({ id }) => !props.section || props.section === id)
    .map((section) => ({ ...section, items: props.items.filter((item) => item.section === section.id) }))
    .filter(({ items }) => items.length > 0);

  return (
    <View
      accessibilityLabel="Task inspector"
      class={`w-[272px] shrink-0 p-3.5 ${props.overlay ? "absolute bottom-0 right-0 top-0 z-10" : "min-h-0"}`}
    >
      <Scroll
        class="shrink overflow-hidden rounded-2xl border border-[#29292f] bg-[#141418]"
        scrollbar={false}
      >
        {() => {
          const item = props.item;
          if (item) {
            return (
              <View class="gap-2.5 px-3.5 pb-4 pt-2.5">
                <View class="flex-row items-center justify-between">
                  <Button class="rounded px-1 py-1.5 hover:bg-[#202027]" onPress={props.onBack}>
                    <Text class="text-xs font-semibold text-[#8aaff5]">Back to inspector</Text>
                  </Button>
                  <IconButton label="Close inspector" icon="close" onPress={props.onClose} />
                </View>
                <Text class="text-[14px] font-semibold text-[#e7e7ec]">{item.title}</Text>
                <Text class="text-[12px] leading-[18px] text-[#b4b4be]">{item.detail}</Text>
              </View>
            );
          }
          const groups = shownSections();
          return (
            <View>
              {props.section && (
                <Button class="self-start rounded px-3.5 py-2 hover:bg-[#202027]" onPress={props.onBack}>
                  <Text class="text-xs font-semibold text-[#8aaff5]">All sections</Text>
                </Button>
              )}
              {groups.length === 0 && (
                <Text class="px-3.5 py-3 text-xs text-[#a1a1ac]">No items to show.</Text>
              )}
              {groups.map((section, index) => (
                <View class={`gap-1.5 px-2.5 py-2.5 ${index > 0 ? "border-t border-[#29292f]" : ""}`}>
                  <View class="flex-row items-center justify-between gap-1 px-1 pb-0.5">
                    <Text class="text-[10px] font-bold uppercase tracking-[0.75px] text-[#858591]">{section.title}</Text>
                    <Text class={`text-[10px] font-semibold ${section.id === "threads" ? "font-mono text-[#6ac999]" : "text-[#858591]"}`}>
                      {section.id === "threads" ? "2 LIVE" : section.items.length}
                    </Text>
                  </View>
                  {section.items.map((item) => (
                    <Button
                      accessibilityLabel={item.title}
                      onPress={() => props.onSelect(item)}
                      class={`flex-row items-start gap-1.5 rounded-[10px] border px-2 py-[7px] hover:bg-[#1e1e25] ${section.id === "threads" ? "border-transparent" : "border-[#24242a] bg-[#101014]"}`}
                    >
                      <View class="pt-0.5">
                        <Icon name={item.icon ?? section.icon} size={13} color={item.icon === "shield" ? "#6ac999" : section.color} />
                      </View>
                      <View class="min-w-0 flex-1 gap-0.5">
                        <View class="flex-row items-center justify-between gap-1">
                          <Text class={`min-w-0 flex-1 line-clamp-1 text-[12px] font-medium text-[#dedee5] ${section.id === "pull-requests" ? "font-mono" : ""}`}>{item.title}</Text>
                          {item.additions && (
                            <Text class="shrink-0 font-mono text-[10px] text-[#6ac999]">
                              {item.additions} <Text class="text-[#ed7b76]">{item.deletions}</Text>
                            </Text>
                          )}
                          {!item.subtitle && item.meta && (
                            <Text class="shrink-0 font-mono text-[10px] text-[#858591]">{item.meta}</Text>
                          )}
                        </View>
                        {item.subtitle && (
                          <View class="flex-row items-center justify-between gap-1">
                            <Text class="min-w-0 flex-1 text-[11px]" style={{
                              color: item.tone === "green" ? "#6ac999" : item.tone === "amber" ? "#e2ab68" : "#8b8b97",
                            }}>{item.subtitle}</Text>
                            {item.meta && <Text class="text-[11px] text-[#8b8b97]">{item.meta}</Text>}
                          </View>
                        )}
                      </View>
                    </Button>
                  ))}
                </View>
              ))}
            </View>
          );
        }}
      </Scroll>
    </View>
  );
}
