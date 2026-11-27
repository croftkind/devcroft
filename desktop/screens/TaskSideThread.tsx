import { Scroll, Text, View, computed, signal, windowSize, type InputRef, type ScrollRef } from "nsh";
import { Button, Input, Menu, MenuItem, TextView } from "nsh/base";
import { agentColors, toolbarButtonClass } from "./WorkspaceActivity";
import { WorkspaceModelPicker } from "./WorkspaceModelPicker";
import { defaultModelSelection, type ModelSelection } from "./workspaceModels";
import type { Conversation, InspectorItem, Message } from "./workspacePreview";
import { Icon, IconButton, StatusDot } from "./workspaceUI";

function SideThreadCard(props: { item: InspectorItem; onOpen: () => void }) {
  const audit = props.item.id === "audit";
  const completed = props.item.status === "Completed";
  const color = audit ? "#a78bfa" : agentColors[props.item.status ?? "Running"];
  const parts = (props.item.subtitle ?? "").split(" · ").filter(Boolean);
  const repoIndex = props.item.repository ? parts.indexOf(props.item.repository) : -1;
  const providerLine = repoIndex >= 0 ? parts.slice(0, repoIndex).join(" · ") : props.item.subtitle ?? "";
  const repoLabel = props.item.repository ?? (repoIndex >= 0 ? parts[repoIndex] : undefined);

  return (
    <View
      class="gap-1.5 rounded-xl border bg-[#111115] p-2.5"
      style={{ borderColor: audit ? "#44365c" : completed ? "#23463a" : "#2b2b34" }}
    >
      <View class="flex-row items-start gap-2">
        <View class="mt-0.5 h-5 w-5 shrink-0 items-center justify-center rounded-md bg-[#1d1d25]">
          <Icon name={audit ? "shield" : completed ? "check" : "chip"} size={11} color={color} />
        </View>
        <Text class="min-w-0 flex-1 text-[12px] font-semibold leading-[17px] text-[#ededf1]">{props.item.title}</Text>
        <Button
          accessibilityLabel={`Open thread: ${props.item.title}`}
          onPress={props.onOpen}
          class="h-6 shrink-0 items-center justify-center rounded-md border border-[#2f2f38] bg-[#16161b] px-2 hover:bg-[#22222a] focus-visible:border-[#729ce3]"
        >
          <Text class="text-[10px] font-medium text-[#d5d5de]">Open thread</Text>
        </Button>
      </View>
      <View class="gap-1 pl-7">
        {(props.item.additions || props.item.deletions) && (
          <View class="flex-row items-center gap-1.5">
            {props.item.additions && <Text class="font-mono text-[10px] text-[#58b78f]">{props.item.additions}</Text>}
            {props.item.deletions && <Text class="font-mono text-[10px] text-[#e16764]">{props.item.deletions}</Text>}
          </View>
        )}
        {providerLine && <Text class="font-mono text-[10px] text-[#8f8f9d]">{providerLine}{repoLabel ? " ·" : ""}</Text>}
        {repoLabel && (
          <Text class="font-mono text-[10px] text-[#a8a8b6]">
            {props.item.status === "Blocked" ? `Write lock: ${repoLabel}` : repoLabel}
          </Text>
        )}
        <Text class="text-[11px] leading-[17px] text-[#c4c4ce]">{props.item.detail}</Text>
      </View>
    </View>
  );
}

function SideThreadMessage(props: {
  message: Message;
  items: InspectorItem[];
  onOpenArtifact: (item: InspectorItem) => void;
  onSelectThread: (item: InspectorItem) => void;
}) {
  const agent = props.message.author === "devcroft";
  const card = () => props.items.find(({ id }) => id === props.message.card);
  const artifact = () => props.items.find(({ id }) => id === props.message.artifact);
  const compactModel = () => props.message.model?.split(" · ").slice(0, 2).join(" · ");

  return (
    <View class="gap-2 border-b border-[#202026] py-3.5 last:border-transparent">
      <View class="flex-row items-center gap-1.5">
        <View class={`h-[22px] w-[22px] shrink-0 items-center justify-center border ${agent ? "rounded-[6px] border-[#683e2e] bg-[#36231c]" : "rounded-full border-[#3c3c45] bg-[#1b1b21]"}`}>
          {agent
            ? <Icon name="spark" size={11} color="#da875f" />
            : <Text class="text-[9px] font-bold text-[#dedee5]">EH</Text>}
        </View>
        <View class="min-w-0 flex-1 flex-row flex-wrap items-center gap-x-1.5 gap-y-0.5">
          <Text class="text-[12px] font-semibold text-[#ebebef]">{agent ? "Devcroft" : "Emruz Hossain"}</Text>
          <Text class="text-[10.5px] text-[#7c7c89]">
            {props.message.time}{props.message.note ? ` · ${props.message.note}` : ""}
          </Text>
        </View>
        {compactModel() && (
          <Text class="shrink-0 font-mono text-[10px] text-[#7c7c89]">{compactModel()}</Text>
        )}
      </View>
      <View class="gap-2 pl-7">
        {props.message.activity && (
          <View class="flex-row items-start gap-1.5">
            <View class="pt-0.5"><Icon name="right" size={10} color="#6f6f7d" /></View>
            <Text class="min-w-0 flex-1 font-mono text-[10px] leading-[15px] text-[#7e7e8c]">{props.message.activity}</Text>
          </View>
        )}
        {artifact() && (
          <Button class={`${toolbarButtonClass} self-start border-[#2b3449] bg-[#141822]`} onPress={() => props.onOpenArtifact(artifact()!)}>
            <Icon name="layers" size={11} color="#78a6f7" />
            <Text class="text-[11px] text-[#a5c5fa]">{artifact()?.title} · {artifact()?.meta}</Text>
          </Button>
        )}
        {props.message.markdown && (
          <TextView
            markdown={props.message.markdown}
            options={{ html: false, math: false }}
            selectable
            class="text-[12px] text-[#d5d5dd]"
            classes={{
              root: "gap-1.5",
              paragraph: "m-0 text-[12px] leading-[19px] text-[#d5d5dd]",
              orderedList: "gap-1",
              listMarker: "text-[12px] text-[#d5d5dd]",
              code: "font-mono text-[11px] text-[#d8d8e2] rounded border border-[#34343d] bg-[#1b1b21]",
              blockquote: "border-l-2 border-[#3b3b42] pl-2.5",
            }}
          />
        )}
        {props.message.text && <Text class="text-[12px] leading-[19px] text-[#d5d5dd]">{props.message.text}</Text>}
        {card() && <SideThreadCard item={card()!} onOpen={() => props.onSelectThread(card()!)} />}
      </View>
    </View>
  );
}

export function TaskSideThread(props: {
  open: boolean;
  conversation: Conversation;
  items: InspectorItem[];
  selectedThreadId: string;
  draft: string;
  placeholderFor: (threadTitle: string) => string;
  onSelectThread: (id: string) => void;
  onDraftMessage: (draft: string) => void;
  onSubmitMessage: (text: string) => void;
  onModel: (selection: ModelSelection) => void;
  onApprove: (item: InspectorItem) => void;
  onOpenItem: (item: InspectorItem) => void;
  onBack: () => void;
  inputRef?: (ref: InputRef | undefined) => void;
}) {
  const sideThreadMessages = signal<Record<string, string[]>>({});
  const sideDraft = signal("");
  let composerInput: InputRef | undefined;
  let timelineScroll: ScrollRef | undefined;

  const threads = computed(() => {
    const taskThreads = props.items.filter(({ section }) => section === "threads");
    const hasMain = taskThreads.some(({ id }) => id === "main");
    if (hasMain) return taskThreads;
    return [{
      id: "main",
      section: "threads" as const,
      title: "Main",
      status: "Running" as const,
      detail: props.conversation.title,
    }, ...taskThreads];
  });

  const activeSideThread = computed(() => threads().find(({ id }) => id === props.selectedThreadId) ?? threads()[0]);
  const isMainSideThread = computed(() => activeSideThread().id === "main");
  const sideThreadDotColor = () => {
    const thread = activeSideThread();
    if (thread.id === "main") return "#44c797";
    if (thread.id === "audit") return "#a78bfa";
    return agentColors[thread.status ?? "Running"];
  };

  const showSideThread = computed(() => props.open && windowSize().width >= 1040);
  const showSideThreadOverlay = computed(() => props.open && windowSize().width < 1040 && windowSize().width >= 640);

  const openFullSideThread = () => {
    const thread = activeSideThread();
    if (thread.id === "main") props.onBack();
    else props.onOpenItem(thread);
  };

  const composerValue = () => isMainSideThread() ? props.draft : sideDraft();
  const updateComposer = (value: string) => {
    if (isMainSideThread()) props.onDraftMessage(value);
    else sideDraft.set(value);
  };
  const submitComposer = (raw: string) => {
    const text = raw.trim();
    if (!text) return;
    if (isMainSideThread()) {
      props.onSubmitMessage(text);
    } else {
      const id = activeSideThread().id;
      sideThreadMessages.update((entries) => ({ ...entries, [id]: [...(entries[id] ?? []), text] }));
      sideDraft.set("");
    }
    timelineScroll?.scrollToEnd({ animated: false });
  };

  return (
    <>
      {() => (showSideThread() || showSideThreadOverlay()) && (
        <View
          accessibilityLabel="Task thread panel"
          class={`w-[336px] shrink-0 border-l border-[#24242a] bg-[#0e0e12] ${showSideThreadOverlay() ? "absolute bottom-0 right-0 top-0 z-10 shadow-xl" : "min-h-0"}`}
        >
          <View class="h-10 shrink-0 flex-row items-center gap-2 border-b border-[#24242a] px-2.5">
            <Menu
              align="start"
              offset={4}
              popupClass="rounded-xl border border-[#303037] bg-[#151518] p-1 shadow-xl"
              popupStyle={{ width: 292 }}
              trigger={
                <View
                  role="button"
                  accessibilityLabel="Active side thread"
                  accessibilityHint={activeSideThread().title}
                  class="h-7 min-w-0 flex-1 flex-row items-center gap-2 rounded-lg border border-[#2a2a32] bg-[#141418] px-2.5 hover:bg-[#1d1d24] focus-visible:border-[#729ce3]"
                >
                  <StatusDot color={sideThreadDotColor()} />
                  <Text class="min-w-0 flex-1 line-clamp-1 text-[12px] font-semibold text-[#e8e8ee]">{activeSideThread().title}</Text>
                  <Text class="shrink-0 font-mono text-[10px] text-[#7f7f8d]">{threads().length}</Text>
                  <Icon name="chevron" size={11} color="#7f7f8d" />
                </View>
              }
            >
              {threads().map((thread) => {
                const dotColor = thread.id === "main" ? "#44c797" : thread.id === "audit" ? "#a78bfa" : agentColors[thread.status ?? "Running"];
                return (
                  <MenuItem
                    accessibilityLabel={`Side thread: ${thread.title}`}
                    role="menuitemradio"
                    checked={thread.id === activeSideThread().id}
                    class="relative min-h-7 flex-row items-center gap-2 rounded-md px-2 py-1.5 pr-6 hover:bg-[#202026] checked:bg-[#232329] focus:bg-[#282830]"
                    indicatorClass="absolute right-2"
                    indicator={<View>{thread.id === activeSideThread().id && <Icon name="check" size={11} color="#62c99d" />}</View>}
                    onSelect={() => props.onSelectThread(thread.id)}
                  >
                    <StatusDot color={dotColor} />
                    <View class="min-w-0 flex-1">
                      <Text class="line-clamp-1 text-[11px] font-medium text-[#e4e4ec]">{thread.title}</Text>
                      {thread.subtitle && <Text class="line-clamp-1 font-mono text-[9px] text-[#838391]">{thread.subtitle}</Text>}
                    </View>
                  </MenuItem>
                );
              })}
            </Menu>
            <IconButton label="Open full thread" icon="externalLink" size={13} class="h-7 w-7" onPress={openFullSideThread} />
          </View>

          <Scroll ref={(node) => { timelineScroll = node; }} class="min-h-0 flex-1" scrollbar={false} contentClass="px-3 pb-2">
            {() => isMainSideThread() ? (
              props.conversation.messages.length > 0 ? (
                props.conversation.messages.map((message) => (
                  <SideThreadMessage
                    message={message}
                    items={props.items}
                    onOpenArtifact={props.onOpenItem}
                    onSelectThread={(item) => props.onSelectThread(item.id)}
                  />
                ))
              ) : (
                <Text class="py-4 text-[12px] text-[#8b8b98]">Write a message to start the conversation.</Text>
              )
            ) : (
              <View class="gap-3 py-3">
                <View class="gap-1.5 rounded-xl border border-[#2a2a33] bg-[#121217] p-3">
                  <View class="flex-row items-center gap-1.5">
                    <StatusDot color={sideThreadDotColor()} />
                    <Text class="text-[11px] font-semibold" style={{ color: sideThreadDotColor() }}>
                      {activeSideThread().status ?? "Active"}{activeSideThread().meta ? ` · ${activeSideThread().meta}` : ""}
                    </Text>
                  </View>
                  <Text class="text-[13px] font-semibold text-[#ededf2]">{activeSideThread().title}</Text>
                  {activeSideThread().subtitle && <Text class="font-mono text-[10px] text-[#8f8f9e]">{activeSideThread().subtitle}</Text>}
                  <Text class="text-[12px] leading-[18px] text-[#c5c5cf]">{activeSideThread().detail}</Text>
                  {activeSideThread().status === "Blocked" && (
                    <Button
                      accessibilityLabel="Approve request"
                      onPress={() => props.onApprove(activeSideThread())}
                      class="mt-1 h-7 self-start flex-row items-center gap-1.5 rounded-md bg-[#eaa02a] px-2.5 hover:bg-[#f5af41] focus-visible:bg-[#f7b851]"
                    >
                      <Icon name="check" size={11} color="#181107" />
                      <Text class="text-[11px] font-semibold text-[#181107]">Approve request</Text>
                    </Button>
                  )}
                </View>
                {(sideThreadMessages()[activeSideThread().id] ?? []).map((text) => (
                  <View class="gap-1 rounded-xl border border-[#262630] bg-[#15151b] p-2.5">
                    <Text class="text-[11px] font-semibold text-[#e6e6ee]">Emruz Hossain</Text>
                    <Text class="text-[12px] leading-[18px] text-[#d5d5dd]">{text}</Text>
                  </View>
                ))}
              </View>
            )}
          </Scroll>

          <View class="shrink-0 p-2.5">
            <View class="gap-2 rounded-xl border border-[#2d2d35] bg-[#141418] px-3 pb-2 pt-2">
              <Input
                ref={(node) => { composerInput = node; props.inputRef?.(node); }}
                class="h-8 text-[12px] text-[#ededf1] placeholder:text-[#7d7d8a]"
                accessibilityLabel="Thread side message"
                placeholder={props.placeholderFor(activeSideThread().title)}
                value={composerValue()}
                onChange={({ value }) => updateComposer(value)}
                onSubmit={({ text }) => submitComposer(text)}
                multiline
                submitBehavior="submit"
              />
              <View class="flex-row items-center justify-between gap-1.5">
                <Button disabled accessibilityLabel="Attach file" class="h-6 w-6 items-center justify-center opacity-55">
                  <Icon name="clip" size={14} />
                </Button>
                <View class="min-w-0 flex-row items-center gap-1">
                  <WorkspaceModelPicker compact value={props.conversation.modelSelection ?? defaultModelSelection} onChange={props.onModel} />
                  <Button
                    accessibilityLabel="Send side thread message"
                    disabled={!composerValue().trim()}
                    class="h-6 w-6 shrink-0 items-center justify-center rounded-full bg-[#e8e8ee] hover:bg-white disabled:opacity-65"
                    onPress={() => { submitComposer(composerValue()); composerInput?.focus(); }}
                  >
                    <Icon name="send" size={12} color="#1b1b21" />
                  </Button>
                </View>
              </View>
            </View>
          </View>
        </View>
      )}
    </>
  );
}
