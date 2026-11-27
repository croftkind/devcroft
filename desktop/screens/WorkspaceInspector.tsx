import { Scroll, Text, View } from "nsh";
import { Button, Collapsible } from "nsh/base";
import { agentColors } from "./WorkspaceActivity";
import type { InspectorItem, InspectorSection } from "./workspacePreview";
import { Icon, IconButton } from "./workspaceUI";
import type { TaskTool } from "./WorkspaceViews";

const sections = [
  { id: "repositories", title: "Modified repositories", empty: "No repositories modified yet", showWhenEmpty: true },
  { id: "threads", title: "Threads & Reviews", empty: "No child threads or reviews yet.", showWhenEmpty: true },
  { id: "artifacts", title: "Artifacts", empty: "No linked artifacts yet", showWhenEmpty: true },
  { id: "pull-requests", title: "Pull requests", empty: "No linked pull requests yet", showWhenEmpty: false },
] as const;

const rowText = "min-w-0 flex-1 line-clamp-1 text-[12px] text-[#ececf0]";
const secondary = "line-clamp-1 text-[11px] text-[#818190]";
const mono = "font-mono text-[10px]";
const card = "min-w-0 rounded-xl border border-[#25252b] bg-[#111114]";
const rowFocus = "focus-visible:border-[#729ce3] hover:bg-[#1c1c22]";
const tools = [{ id: "diff", title: "Diff" }, { id: "editor", title: "Editor" }, { id: "review", title: "Review" }] as const;

type RowProps = { item: InspectorItem; selected: boolean; onSelect: (item: InspectorItem, tool?: TaskTool) => void };

function ChangeCounts(props: { item: InspectorItem }) {
  return (
    <View class="shrink-0 flex-row items-center gap-1.5">
      {props.item.additions && <Text class={`${mono} text-[#58b78f]`}>{props.item.additions}</Text>}
      {props.item.deletions && <Text class={`${mono} text-[#e16764]`}>{props.item.deletions}</Text>}
    </View>
  );
}

function RepositoryRow(props: RowProps) {
  const locked = () => props.item.subtitle?.startsWith("Write lock");
  return (
    <View class={`${card} gap-0.5 px-2 pt-1.5 pb-1`}>
      <Button accessibilityLabel={props.item.title} selected={props.selected}
        class={`${rowFocus} min-w-0 flex-row items-center gap-1.5 rounded-md border border-transparent py-0.5`}
        onPress={() => props.onSelect(props.item)}>
        <Icon name={locked() ? "lock" : "folder"} color={locked() ? "#eba736" : "#92929f"} size={12} />
        <Text class={rowText}>{props.item.title}</Text>
        <ChangeCounts item={props.item} />
      </Button>
      {locked() && <Text class={`ml-3.5 line-clamp-1 ${mono} text-[#e9bd52]`}>{props.item.subtitle}</Text>}
      <View class="ml-2.5 min-w-0 flex-row items-center gap-0.5">
        {tools.map(({ id, title }, index) => (
          <>
            {index > 0 && <Text class="text-[10px] text-[#5c5c69]">·</Text>}
            <Button accessibilityLabel={`${title}: ${props.item.title}`}
              class={`${rowFocus} h-[19px] justify-center rounded border border-transparent px-0.5`}
              onPress={() => props.onSelect(props.item, id)}>
              <Text class="text-[11px] text-[#9292a0]">{title}</Text>
            </Button>
          </>
        ))}
        <View class="flex-1" />
        <IconButton label={`Open ${props.item.title} details`} icon="panelRight" size={11} class="h-5 w-5" onPress={() => props.onSelect(props.item)} />
      </View>
    </View>
  );
}

function ThreadRow(props: RowProps) {
  const main = () => props.item.id === "main";
  const running = () => props.item.status === "Running" && !main();
  const detail = () => {
    const { checkpoint, meta, repository, subtitle } = props.item;
    if (checkpoint) return `@ ${checkpoint}`;
    if (meta && repository && running()) return `${meta} · lock: ${repository}`;
    return main() || props.item.status === "Completed" ? subtitle?.split(" · ")[0] : subtitle;
  };
  const open = () => props.onSelect(props.item);
  return (
    <>
      {props.item.status === "Blocked" ? (
        <View class="gap-1.5 rounded-xl border border-[#775019] bg-[#261f16] px-2.5 py-2">
          <View class="min-w-0 flex-row items-center gap-1">
            <Icon name="alert" color="#eeab36" size={12} />
            <Text class="min-w-0 flex-1 line-clamp-1 text-[10px] font-semibold text-[#f0c265]">{props.item.meta ?? "Blocked"}</Text>
            {props.item.repository && <Text class={`${mono} shrink-0 text-[#a4a0a2]`}>{props.item.repository}</Text>}
          </View>
          <Button accessibilityLabel={props.item.title} class="rounded-md py-0.5 focus-visible:bg-[#3b2b19]" onPress={open}>
            <Text class="line-clamp-2 text-[12px] font-medium leading-[16px] text-[#f0edf0]">{props.item.title}</Text>
          </Button>
          <View class="flex-row items-center gap-1.5">
            <Button accessibilityLabel="Review & Approve" class="h-[23px] flex-1 items-center justify-center rounded-md bg-[#eaa02a] hover:bg-[#f5af41] focus-visible:bg-[#f7b851]" onPress={open}>
              <Text class="text-[11px] font-semibold text-[#181107]">Review &amp; Approve</Text>
            </Button>
            <Button accessibilityLabel={`Open ${props.item.title} details`} class="h-[22px] w-[22px] items-center justify-center rounded-md border border-[#493a28] bg-[#191818] hover:bg-[#36291b] focus-visible:border-[#edad48]" onPress={open}>
              <Icon name="panelRight" size={11} />
            </Button>
          </View>
        </View>
      ) : (
        <Button accessibilityLabel={props.item.title} selected={props.selected}
          class={`${rowFocus} min-w-0 flex-row items-center gap-1.5 rounded-md border border-transparent px-1.5 py-1.5 selected:bg-[#1b1b20]`}
          onPress={open}>
          <View class="w-3 shrink-0 items-center">
            {running()
              ? <View class="h-1 w-1 rounded-full bg-[#80a7f7]" />
              : <Icon name="check" color={agentColors.Completed} size={11} />}
          </View>
          <View class="min-w-0 flex-1 gap-0.5">
            <Text class={rowText}>{props.item.title}</Text>
            {detail() && <Text class={`${mono} ${secondary}`}>{detail()}</Text>}
          </View>
        </Button>
      )}
    </>
  );
}

function ArtifactRow(props: RowProps) {
  return (
    <Button accessibilityLabel={props.item.title} selected={props.selected}
      class={`${card} ${rowFocus} flex-row items-start gap-1.5 p-2 selected:border-[#494062]`} onPress={() => props.onSelect(props.item)}>
      <View class="pt-0.5"><Icon name={props.item.id === "cookie-inspector" ? "code" : "layers"} size={13} color="#ab93f9" /></View>
      <View class="min-w-0 flex-1 gap-0.5">
        <View class="min-w-0 flex-row items-center gap-1.5">
          <Text class={rowText}>{props.item.title}</Text>
          {props.item.meta && <Text class={`${mono} shrink-0 text-[#838390]`}>{props.item.meta}</Text>}
        </View>
        {props.item.subtitle && <Text class={secondary}>{props.item.subtitle}</Text>}
      </View>
    </Button>
  );
}

function PullRequestRow(props: RowProps) {
  const parts = () => props.item.title.split(" · ");
  const open = () => props.item.meta === "Open";
  const passing = () => props.item.checks === "Passing";
  return (
    <Button accessibilityLabel={props.item.title} selected={props.selected}
      class={`${card} ${rowFocus} gap-1 p-2 selected:border-[#355548]`} onPress={() => props.onSelect(props.item)}>
      <View class="min-w-0 flex-row items-center gap-1">
        <Icon name="branch" size={12} color={open() ? "#77bb72" : "#888897"} />
        <Text class={`${mono} shrink-0 text-[#e6e6ed]`}>{parts()[0]}</Text>
        <Text class={`${mono} min-w-0 flex-1 line-clamp-1 text-[#8e8e9c]`}>{parts()[1] && `· ${parts()[1]}`}</Text>
        {props.item.meta && <Text class={`shrink-0 rounded border px-1 text-[10px] ${open() ? "border-[#2f542e] bg-[#192a1a] text-[#8ac486]" : "border-[#393942] bg-[#232329] text-[#a4a4b1]"}`}>{props.item.meta}</Text>}
      </View>
      <Text class="line-clamp-1 text-[12px] text-[#dddde5]">{props.item.subtitle ?? props.item.title}</Text>
      {props.item.checks && (
        <View class="flex-row items-center gap-1.5 border-t border-[#26262c] pt-1.5">
          <View class="shrink-0 flex-row items-center gap-0.5">
            {passing() ? <Icon name="check" color="#77bb72" size={10} /> : <View class="h-1 w-1 rounded-full bg-[#d2a443]" />}
            <Text class={`${mono} ${passing() ? "text-[#83be7d]" : "text-[#e2b751]"}`}>{props.item.checks}</Text>
          </View>
          <ChangeCounts item={props.item} />
          <View class="flex-1" />
          {props.item.unresolved !== undefined && (
            <Text class={`${mono} shrink-0 ${props.item.unresolved > 0 ? "text-[#e7b753]" : "text-[#92929f]"}`}>{props.item.unresolved} unresolved</Text>
          )}
        </View>
      )}
    </Button>
  );
}

const sectionRows = {
  repositories: RepositoryRow,
  threads: ThreadRow,
  artifacts: ArtifactRow,
  "pull-requests": PullRequestRow,
};

export function WorkspaceInspector(props: {
  items: InspectorItem[];
  selectedId?: string;
  collapsed: ReadonlySet<InspectorSection>;
  overlay: boolean;
  onToggleSection: (section: InspectorSection) => void;
  onSelect: RowProps["onSelect"];
  onCreateChild: () => void;
  onClose: () => void;
}) {
  return (
    <View accessibilityLabel="Task inspector" class={`w-[296px] shrink-0 px-2.5 py-3 ${props.overlay ? "absolute bottom-0 right-0 top-0 z-10" : "min-h-0"}`}>
      <Scroll class="min-h-0 shrink overflow-hidden rounded-xl border border-[#29292f] bg-[#151518]" scrollbar={false}>
        {props.overlay && <View class="items-end px-1"><IconButton label="Close inspector" icon="close" size={12} onPress={props.onClose} /></View>}
        {sections.map(({ id, title, empty, showWhenEmpty }) => {
          const items = () => props.items.filter((item) => item.section === id);
          const open = () => !props.collapsed.has(id);
          const threads = id === "threads";
          const Row = sectionRows[id];
          return () => (items().length > 0 || showWhenEmpty) && (
            <Collapsible open={open()} class="border-b border-[#29292f] px-2 py-1 last:border-transparent"
              content={
                <View class="gap-1.5 pb-1">
                  {items().map((item) => <Row item={item} selected={props.selectedId === item.id} onSelect={props.onSelect} />)}
                  {!items().length && <Text class="px-1.5 py-1.5 text-[11px] text-[#7a7a88]">{empty}</Text>}
                </View>
              }>
              <View class="min-w-0 flex-row items-center gap-1 pr-0.5">
                <View role="button" accessibilityLabel={title} accessibilityState={{ expanded: open() }} class={`${rowFocus} h-7 min-w-0 flex-1 flex-row items-center gap-1 rounded-md border border-transparent px-1`}
                  onPress={() => props.onToggleSection(id)}>
                  <Icon name={open() ? "chevron" : "right"} size={11} color="#818190" />
                  <Text class={`min-w-0 line-clamp-1 text-[11px] tracking-[0.45px] text-[#8b8b99] ${threads ? "" : "flex-1 uppercase"}`}>{title}</Text>
                  <Text class={`${mono} shrink-0 text-[#878794]`}>{items().length}</Text>
                </View>
                {threads && <Button accessibilityLabel="New child thread" class={`${rowFocus} h-5 shrink-0 flex-row items-center gap-0.5 rounded border border-[#2d2d33] bg-[#121216] px-1.5`}
                  onPress={props.onCreateChild}>
                  <Icon name="plus" size={10} color="#67b38e" />
                  <Text class="text-[11px] text-[#d0d0d9]">Child</Text>
                </Button>}
              </View>
            </Collapsible>
          );
        })}
      </Scroll>
    </View>
  );
}
