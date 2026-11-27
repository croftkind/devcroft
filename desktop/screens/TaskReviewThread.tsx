import { Text, View, windowSize } from "nsh";
import { Button } from "nsh/base";
import { WorkspaceConversation } from "./WorkspaceConversation";
import type { ModelSelection } from "./workspaceModels";
import type { Conversation, InspectorItem } from "./workspacePreview";
import { Icon } from "./workspaceUI";

export function TaskReviewThread(props: {
  conversation: Conversation;
  item: InspectorItem;
  items: InspectorItem[];
  draft: string;
  compact: boolean;
  onDraft: (draft: string) => void;
  onSubmit: (text: string) => void;
  onCompact: () => void;
  onModel: (selection: ModelSelection) => void;
  onOpen: (item: InspectorItem) => void;
  onBack: () => void;
  onAddressInMain: () => void;
}) {
  const review = () => props.item.review!;
  const reviewConversation = (): Conversation => ({
    ...props.conversation,
    id: `${props.conversation.id}:${props.item.id}`,
    title: props.item.title,
    modelSelection: review().modelSelection,
    messages: review().messages,
  });

  return (
    <View accessibilityLabel="Independent review thread" class="min-h-0 min-w-0 flex-1">
      <View class="h-9 shrink-0 flex-row items-center gap-2 border-b border-[#222228] bg-[#0e0e12] px-2.5">
        <View class="min-w-0 flex-1 flex-row items-center gap-1">
          <Button
            accessibilityLabel="Back to Main"
            onPress={props.onBack}
            class="h-6 shrink-0 flex-row items-center gap-1 rounded-md px-1 hover:bg-[#191922] focus-visible:border-[#729ce3]"
          >
            <Icon name="arrowLeft" size={11} color="#8e8e9c" />
            <Text class="text-[11px] font-medium text-[#9f9fae]">Main</Text>
          </Button>
          <Text class="shrink-0 text-[10.5px] text-[#4b4b57]">·</Text>
          <Icon name="shield" size={11} color="#a78bfa" />
          <Text class="shrink-0 text-[10.5px] font-medium text-[#a78bfa]">Independent Review (no impl history)</Text>
          {windowSize().width >= 980 && review().snapshots.map((snap) => (
            <View class="min-w-0 shrink flex-row items-center gap-1">
              <Text class="shrink-0 text-[10.5px] text-[#4b4b57]">·</Text>
              <Text class="min-w-0 shrink line-clamp-1 font-mono text-[10.5px] text-[#7c7c8a]">{snap.repo} @</Text>
              <Text class="shrink-0 font-mono text-[10.5px] text-[#c8c8d4]">{snap.sha}</Text>
            </View>
          ))}
        </View>
        <Button
          accessibilityLabel="Address findings in Main"
          onPress={props.onAddressInMain}
          class="h-6 shrink-0 items-center justify-center rounded-md border border-[#4a3e6b] bg-[#221c33] px-2 hover:bg-[#2d2544] focus-visible:border-[#a78bfa]"
        >
          <Text class="text-[10.5px] font-medium text-[#cbb8fb]">Address findings in Main</Text>
        </Button>
      </View>

      <WorkspaceConversation
        conversation={reviewConversation()}
        items={props.items}
        draft={props.draft}
        compact={props.compact}
        composerOpen
        placeholder={`Follow up on pinned snapshot (${props.item.title})...`}
        onDraft={props.onDraft}
        onSubmit={props.onSubmit}
        onCompact={props.onCompact}
        onModel={props.onModel}
        onOpen={props.onOpen}
      />
    </View>
  );
}
