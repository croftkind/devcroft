import { actionMenuItemClass, conversationTitle } from "../SidebarConversationRow";
import { WorkspaceModelPicker } from "../WorkspaceModelPicker";
import { token, Scroll, View, computed, effect, keymap, signal, type InputRef, type ViewRef } from "nsh";
import { Text, Input } from "../fontScale";
import { TitleBar } from "nsh/base";
import { MenuButton, Button } from "../../ui";
import { PaneFocusRing } from "../navigation/PaneFocusRing";
import { registerShortcutScope, setActivePane } from "../navigation/navigationStore";
import { registerPane } from "../navigation/paneRegistry";
import {
  Icon,
  IconButton,
  appInspectorWidth,
  isWindowInactive,
  overlayPaneGlassStyle,
  rightPaneSurfaceClass,
  paneGlassStyle,
  paneMacosProps,
  toolbarButtonClass,
} from "../workspaceUI";
import type { WorkspaceController } from "./workspaceController";
import type { createSessionConversation } from "./SessionConversation";

export function createArtifactInspectorPane(controller: WorkspaceController, { ConversationSurface }: ReturnType<typeof createSessionConversation>) {
  const {
    activeWorkspace, artifactOrigin, artifactOriginError, openTask, returnToArtifactConversation,
    artifactChatDraft, defaultSessionSelection, selectedArtifactMetadata, sendArtifactSession,
    inspectorDocked, columnTitleBar, setInspectorOpen, activeSessionThreadId, selectSessionConversation,
    useOriginThread, updateArtifactDraft, actionError, actionBusy, activeProfile, artifactSession,
    activeConversationId, activeSnapshot, artifactSessionTitle, artifactWorkspaceId,
  } = controller;

  const artifactTask = computed(() => {
    const tasks = activeWorkspace()?.sessions.find((session) => session.sessionId === artifactOrigin()?.sessionId)?.linkedTasks;
    return tasks?.length === 1 ? tasks[0] : undefined;
  });

  const ArtifactOriginControls = (close: () => void) => {
    const origin = artifactOrigin();
    if (!origin) return artifactOriginError() ? <Text role="alert">Origin unavailable</Text> : null;
    const task = artifactTask();
    return (
      <>
        {task && <Button embedded accessibilityLabel={`Open task #${task.taskNumber}`} class={toolbarButtonClass} onPress={() => { close(); openTask(task.taskId); }}>
          <Text class="font-mono text-[10.5px] text-dev-caption">Task #{task.taskNumber}</Text>
        </Button>}
        <Button embedded accessibilityLabel={origin.sessionId ? "Back to session" : "Back to chat"}
          class={toolbarButtonClass} onPress={() => { close(); returnToArtifactConversation(); }}>
          <Icon name="arrowLeft" size={12} />
          <Text class="text-xs text-dev-body">Open origin thread</Text>
        </Button>
      </>
    );
  };

  const ArtifactWelcome = () => {
    const prompt = () => artifactChatDraft()?.prompt ?? "";
    const selection = () => artifactChatDraft()?.selection ?? defaultSessionSelection(activeWorkspace()!);
    const title = () => selectedArtifactMetadata()?.title || "Artifact";
    const markdown = () => selectedArtifactMetadata()?.mimeType === "text/markdown";
    const suggestions = () => markdown() ? [
      ["Summarize", "Summarize this artifact."],
      ["Explain key decisions", "Summarize the key decisions in this artifact and their rationale."],
      ["Identify risks", "Identify open questions and risks in this artifact."],
    ] : [
      ["Explain artifact", "Explain this artifact."],
      ["Walk through architecture", "Walk me through the architecture in this artifact."],
      ["Spot edge cases", "What edge cases should I consider in this artifact?"],
    ];
    const submit = () => {
      const draft = artifactChatDraft();
      if (draft) void sendArtifactSession(draft);
    };
    let containerRef: ViewRef | undefined;
    let questionInput: InputRef | undefined;
    const questionFocused = signal(false);
    effect(() => registerPane({
      id: "inspector",
      focusTarget: () => containerRef,
      primaryInput: () => {
        if (!questionInput) return false;
        questionInput.focus();
        return true;
      },
    }));
    effect(() => {
      if (!questionFocused()) return;
      const unbind = keymap.bind("mod+enter", submit, { when: "always", overFocused: true });
      const unregScope = registerShortcutScope({
        id: "artifact-question-input",
        blocksGlobal: false,
        shortcuts: () => ({
          left: [{ key: keymap.label("mod+enter"), label: "Send" }],
          right: [{ key: "esc", label: "Normal" }],
        }),
      });
      return () => { unbind(); unregScope(); };
    });
    return (
      <View
        ref={(node) => { containerRef = node; }}
        focusable
        onFocusIn={() => setActivePane("inspector")}
        accessibilityLabel="Artifact chat"
        style={{ ...(!inspectorDocked() && !isWindowInactive() ? overlayPaneGlassStyle() : paneGlassStyle), width: inspectorDocked() ? "100%" : appInspectorWidth.width() }}
        macos={paneMacosProps}
        class={`min-h-0 max-w-full ${rightPaneSurfaceClass()} ${inspectorDocked() ? "relative flex-1" : "absolute bottom-0 right-0 top-0 z-20 shrink-0 shadow-2xl"}`}
      >
        <PaneFocusRing pane="inspector" />
        {inspectorDocked() && columnTitleBar() ? (
          <TitleBar class="h-[52px] shrink-0 items-center gap-2 px-3">
            <Text class="flex-1 text-xs font-semibold text-dev-body">Discussion</Text>
          </TitleBar>
        ) : (
          <View class="h-[52px] shrink-0 flex-row items-center gap-2 border-b border-dev-divider px-2.5">
            <Text class="flex-1 text-xs font-semibold text-dev-body">Discussion</Text>
            {!inspectorDocked() && <IconButton label="Close artifact inspector" icon="close" iconSize={12} onPress={() => setInspectorOpen(false)} />}
          </View>
        )}
        {artifactOrigin() && (
          <Button embedded accessibilityLabel="Show original conversation" class={toolbarButtonClass} onPress={() => {
            const origin = artifactOrigin()!;
            if (activeSessionThreadId() !== origin.conversationId) selectSessionConversation(origin.conversationId);
            useOriginThread.set(true);
          }}>
            <Icon name="bubble" size={12} />
            <Text class="min-w-0 shrink line-clamp-1 text-xs text-dev-body">Origin thread · {conversationTitle(artifactOrigin()!)}</Text>
          </Button>
        )}
        <Scroll class="min-h-0 flex-1" contentClass="gap-1 px-3 pt-4">
          <Button embedded accessibilityLabel="Discuss in new session" class={toolbarButtonClass} onPress={() => questionInput?.focus()}>
            <Text class="text-[13px] font-semibold text-dev-body">Ask about this artifact</Text>
          </Button>
          {suggestions().map(([label, question]) => (
            <Button accessibilityLabel={label} embedded class={actionMenuItemClass} onPress={() => {
              updateArtifactDraft({ prompt: question });
              questionInput?.focus();
            }}>
              <Icon name="spark" size={11} color={token("dev-violet")} />
              <Text class="text-xs text-dev-secondary">{label}</Text>
            </Button>
          ))}
        </Scroll>
        {!!actionError() && <Text role="alert" class="px-3 text-[11px] text-dev-error">{actionError()}</Text>}
        <View class="m-2.5 shrink-0 rounded-[14px] border border-dev-divider bg-dev-row p-2.5">
          {artifactChatDraft() && artifactChatDraft()!.anchor.selection.kind !== "document" && (
            <View class="mb-1 flex-row items-center gap-1">
              <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] text-dev-link">{artifactChatDraft()!.anchor.selection.quote}</Text>
              <IconButton label="Clear referenced passage" icon="close" iconSize={11} onPress={() => {
                const draft = artifactChatDraft()!;
                updateArtifactDraft({ anchor: { ...draft.anchor, selection: { kind: "document", quote: title() } } });
              }} />
            </View>
          )}
          <Input ref={(node) => { questionInput = node; }} accessibilityLabel="Artifact question" multiline readonly={actionBusy()} value={prompt()} onChange={({ value }) => updateArtifactDraft({ prompt: value })}
            onFocus={() => questionFocused.set(true)} onBlur={() => questionFocused.set(false)}
            placeholder="Ask a question…" class="h-10 text-[12px] text-dev-foreground placeholder:text-dev-placeholder" />
          <View class="flex-row items-center justify-end gap-1">
            <WorkspaceModelPicker compact instances={activeProfile()?.providerInstances ?? []} value={selection()} onChange={(selection) => updateArtifactDraft({ selection })} />
            <Button iconOnly embedded accessibilityLabel="Send artifact question" disabled={actionBusy() || !prompt().trim() || !selection().providerInstanceId} onPress={submit}
              class="h-6 w-6 items-center justify-center rounded-full bg-dev-selected disabled:opacity-40"><Icon name="send" size={12} /></Button>
          </View>
        </View>
      </View>
    );
  };

  const ArtifactThread = () => {
    const origin = () => artifactOrigin()!;
    const conversationId = () => activeSessionThreadId() || origin().conversationId;
    const threads = computed(() => {
      const session = artifactSession();
      return session ? [
        { id: session.mainConversationId, label: "Main" },
        ...session.childConversations.map((conversation) => ({ id: conversation.conversationId, label: conversationTitle(conversation) })),
        ...session.reviewConversations.map((conversation) => ({ id: conversation.conversationId, label: conversationTitle(conversation) })),
      ] : [];
    });
    const selected = () => threads().find(({ id }) => id === conversationId());
    const ready = () => activeConversationId() === conversationId()
      && activeSnapshot()?.summary.sessionId === artifactSession()?.summary.sessionId;

    const headerContent = () => (
      <>
        <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] text-dev-muted">{artifactSessionTitle()}</Text>
        <MenuButton
          accessibilityLabel="Choose session thread"
          class={`${toolbarButtonClass} min-w-0 flex-1 justify-start`}
          disabled={threads().length < 2}
          items={threads().map((thread) => ({ ...thread, checked: thread.id === conversationId() }))}
          onSelect={({ id }) => selectSessionConversation(id)}
        >
          <Icon name="bubble" size={12} />
          <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] font-semibold text-dev-body">{selected()?.label ?? conversationTitle(origin())}</Text>
          {threads().length > 1 && <Icon name="chevron" size={10} />}
        </MenuButton>
        {!inspectorDocked() && <IconButton label="Close artifact inspector" icon="close" iconSize={12} onPress={() => setInspectorOpen(false)} />}
      </>
    );

    return (
      <View
        accessibilityLabel="Artifact session thread"
        style={{ ...(!inspectorDocked() && !isWindowInactive() ? overlayPaneGlassStyle() : paneGlassStyle), width: inspectorDocked() ? "100%" : appInspectorWidth.width() }}
        macos={paneMacosProps}
        class={`min-h-0 max-w-full ${rightPaneSurfaceClass()} ${inspectorDocked() ? "relative flex-1" : "absolute bottom-0 right-0 top-0 z-20 shrink-0 shadow-2xl"}`}
      >
        {inspectorDocked() && columnTitleBar() ? (
          <TitleBar class="h-[52px] shrink-0 items-center border-b border-dev-divider px-2.5">
            {headerContent()}
          </TitleBar>
        ) : (
          <View class="h-[52px] shrink-0 flex-row items-center border-b border-dev-divider px-2.5">
            {headerContent()}
          </View>
        )}
        <Button embedded accessibilityLabel="Discuss in new session" class={toolbarButtonClass} onPress={() => useOriginThread.set(false)}>
          <Text class="text-xs text-dev-body">Discuss in new session</Text>
        </Button>
        {ready() ? (
          <>
            <ConversationSurface workspaceId={artifactWorkspaceId()} snapshot={activeSnapshot()!} session={artifactSession()} sidePane />
          </>
        ) : (
          <Text class="px-3 py-3 text-[12px] text-dev-muted">
            {actionError() || "Loading conversation…"}
          </Text>
        )}
      </View>
    );
  };

  return {
    ArtifactThread, ArtifactWelcome, ArtifactOriginControls,
  };
}
