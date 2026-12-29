export type { AddressReviewRequest } from "./ConversationTimeline";
import { View } from "nsh";
import { paneBorderStyle } from "./navigation/paneRegistry";
import { setActivePane } from "./navigation/navigationStore";
import { createConversationController, type WorkspaceConversationProps } from "./conversation/conversationController";
import { createConversationNotices } from "./conversation/ConversationNotices";
import { createConversationTranscript } from "./conversation/ConversationTranscript";
import { createConversationComposer } from "./conversation/ConversationComposer";

export function WorkspaceConversation(props: WorkspaceConversationProps) {
  const controller = createConversationController(props);
  const {
    paneId, toolbarAboveNotices,
  } = controller;

  const { ConversationNotices } = createConversationNotices(controller);
  const { ConversationTranscript } = createConversationTranscript(controller);
  const { ConversationComposer } = createConversationComposer(controller);

  return (
    <View
      ref={(node) => { controller.paneContainerRef = node; }}
      focusable
      class="min-h-0 min-w-0 flex-1 border border-transparent"
      style={{
        ...(props.focusRingInColumn ? undefined : paneBorderStyle(paneId())),
        paddingTop: toolbarAboveNotices() ? props.toolbarInset : undefined,
      }}
      onFocusIn={() => setActivePane(paneId())}
    >
      <ConversationNotices />
      <ConversationTranscript />
      <ConversationComposer />
    </View>
  );
}
