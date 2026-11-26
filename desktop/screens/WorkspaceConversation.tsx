import { Scroll, Text, View, computed, effect, type InputRef, type ScrollRef } from "nsh";
import { Button, Input, MenuButton, TextView } from "nsh/base";
import { models } from "./WorkspaceActionDialog";
import { AgentCard, toolbarButtonClass } from "./WorkspaceActivity";
import type { Conversation, InspectorItem, Message } from "./workspacePreview";
import { Icon, StatusDot } from "./workspaceUI";

function TimelineMessage(props: { message: Message; compact: boolean; items: InspectorItem[]; onOpen: (item: InspectorItem) => void; onAddress: (draft: string) => void }) {
  const agent = props.message.author === "devcroft";
  const card = () => props.items.find(({ id }) => id === props.message.card);
  const artifact = () => props.items.find(({ id }) => id === props.message.artifact);
  return (
    <View class={`gap-2 border-b border-[#242428] last:border-transparent ${props.compact ? "py-2.5" : "py-5"}`}>
      <View class="flex-row items-center gap-2">
        <View class={`h-6 w-6 shrink-0 items-center justify-center border ${agent ? "rounded-[7px] border-[#683e2e] bg-[#36231c]" : "rounded-full border-[#3c3c45] bg-[#1b1b21]"}`}>
          {agent
            ? <Icon name="spark" size={13} color="#da875f" />
            : <Text class="text-[10px] font-bold text-[#dedee5]">EH</Text>}
        </View>
        <View class="min-w-0 flex-1 flex-row flex-wrap items-center gap-x-2 gap-y-0.5">
          <Text class="text-[14px] font-semibold text-[#ebebef]">{agent ? "Devcroft" : "Emruz Hossain"}</Text>
          <Text class="text-[12px] text-[#858591]">
            {props.message.time}{props.message.note ? ` · ${props.message.note}` : ""}
          </Text>
        </View>
        {props.message.model && (
          <Text class="max-w-[48%] line-clamp-1 rounded-md border border-[#27272c] bg-[#151518] px-1.5 py-1 font-mono text-[10px] text-[#9696a1]">
            {props.message.model}
          </Text>
        )}
      </View>
      <View class="gap-2 pl-8">
        {props.message.activity && (
          <View class="flex-row items-center gap-1.5">
            <Icon name="right" size={11} />
            <Text class="font-mono text-[11px] text-[#858591]">{props.message.activity}</Text>
          </View>
        )}
        {artifact() && (
          <Button class={`${toolbarButtonClass} self-start`} onPress={() => props.onOpen(artifact()!)}>
            <Icon name="layers" size={12} color="#79aaff" />
            <Text class="text-[11px] text-[#a6c7fb]">{artifact()?.title} · {artifact()?.meta}</Text>
          </Button>
        )}
        {props.message.markdown && (
          <TextView
            markdown={props.message.markdown}
            options={{ html: false, math: false }}
            selectable
            class="text-[13px] text-[#d5d5dd]"
            classes={{
              root: "gap-2",
              paragraph: "m-0 text-[14px] leading-[22px] text-[#d5d5dd]",
              orderedList: "gap-1",
              listMarker: "text-[13px] text-[#d5d5dd]",
              code: "font-mono text-[12px] text-[#d4d4dc] rounded border border-[#393940] bg-[#202025]",
              blockquote: "border-l-2 border-[#3b3b42] pl-3",
            }}
          />
        )}
        {props.message.text && <Text class="text-[13px] leading-[21px] text-[#d5d5dd]">{props.message.text}</Text>}
        {card() && (
          <AgentCard item={card()!} onOpen={() => props.onOpen(card()!)}
            onAddress={card()?.id === "audit" ? () => props.onAddress("Address the security and routing audit findings.") : undefined} />
        )}
      </View>
    </View>
  );
}

export function WorkspaceConversation(props: {
  conversation: Conversation;
  items: InspectorItem[];
  draft: string;
  compact: boolean;
  composerOpen: boolean;
  model: string;
  effort: string;
  onDraft: (draft: string) => void;
  onSubmit: (text: string) => void;
  onCompact: () => void;
  onModel: (id: string) => void;
  onOpen: (item: InspectorItem) => void;
}) {
  let input: InputRef | undefined;
  let timeline: ScrollRef | undefined;
  const conversationId = computed(() => props.conversation.id);
  effect(() => {
    conversationId();
    timeline?.scrollTo({ y: 0, animated: false });
  });

  const submit = (text: string) => {
    if (!text.trim()) return;
    props.onSubmit(text.trim());
    timeline?.scrollToEnd({ animated: false });
  };
  const model = () => models.find(({ id }) => id === props.model) ?? models[0];

  return (
    <View class="min-h-0 min-w-0 flex-1">
      <Scroll
        ref={(node) => { timeline = node; }}
        class="min-h-0 flex-1"
        scrollbar={false}
      >
        <View class="w-full max-w-[752px] self-center px-5 pb-3 pt-0.5">
          {() => props.conversation.messages.length > 0
            ? props.conversation.messages.map((message) => (
              <TimelineMessage message={message} compact={props.compact} items={props.items} onOpen={props.onOpen} onAddress={(value) => { props.onDraft(value); input?.focus(); }} />
            ))
            : <Text class="py-5 text-[13px] text-[#9696a1]">Write a message to start the conversation.</Text>}
        </View>
      </Scroll>
      {props.composerOpen && (
        <View class="w-full max-w-[752px] shrink-0 self-center gap-2 px-5 pb-4 pt-2">
          {props.conversation.suggestions && (
            <View class="shrink-0">
              <View class="flex-row flex-wrap items-center gap-1.5">
                {props.conversation.suggestions.map((suggestion) => (
                  <Button
                    class="h-6 shrink-0 flex-row items-center gap-1 rounded-lg border border-[#2c2c32] bg-[#141418] px-2 hover:bg-[#202026] focus-visible:border-[#729ce3]"
                    onPress={() => { props.onDraft(suggestion); input?.focus(); }}
                  >
                    <Icon name="reply" size={12} />
                    <Text class="text-[11px] text-[#aeaeb9]">{suggestion}</Text>
                  </Button>
                ))}
              </View>
            </View>
          )}
          <View class="gap-1.5 rounded-2xl border border-[#33333b] bg-[#141418] px-3 pb-2.5 pt-2">
            <Input
              ref={(node) => { input = node; }}
              class="h-10 text-[13px] text-[#ededf1] placeholder:text-[#858591]"
              accessibilityLabel="Message"
              placeholder="Ask anything. @ files, $ artifacts, [[wiki]], / commands"
              value={props.draft}
              onChange={(event) => props.onDraft(event.value)}
              onSubmit={(event) => submit(event.text)}
              multiline
              submitBehavior="submit"
            />
            <View class="flex-row items-center justify-between gap-2">
              <View class="flex-row items-center gap-1.5">
                <Button disabled accessibilityLabel="Attach file" class="h-7 w-6 items-center justify-center opacity-55">
                  <Icon name="clip" size={15} />
                </Button>
                <Button
                  accessibilityLabel="Compact conversation"
                  selected={props.compact}
                  onPress={props.onCompact}
                  class="h-7 flex-row items-center gap-1 rounded-md px-1 hover:bg-[#202027] selected:bg-[#272730]"
                >
                  <Icon name="compact" size={13} />
                  <Text class="text-[11px] text-[#aeaeb9]">Compact</Text>
                </Button>
              </View>
              <View class="min-w-0 flex-row items-center gap-1.5">
                <MenuButton
                  accessibilityLabel="Model"
                  class="h-7 min-w-0 flex-row items-center gap-1.5 rounded-lg border border-[#38383f] bg-[#1b1b21] px-2"
                  items={models.map(({ id, label }) => ({ id, label, checked: id === props.model }))}
                  onSelect={({ id }) => props.onModel(id)}
                >
                  <StatusDot color={model().color} />
                  <Text class="min-w-0 shrink line-clamp-1 text-[11px] text-[#dedee6]">{model().label} · {props.effort}</Text>
                  <Icon name="chevron" size={12} />
                </MenuButton>
                <Button
                  accessibilityLabel="Send message"
                  disabled={!props.draft.trim()}
                  class="h-7 w-7 shrink-0 items-center justify-center rounded-full bg-[#ededf1] hover:bg-white disabled:opacity-65"
                  onPress={() => submit(props.draft)}
                >
                  <Icon name="send" size={14} color="#24242b" />
                </Button>
              </View>
            </View>
          </View>
        </View>
      )}
    </View>
  );
}
