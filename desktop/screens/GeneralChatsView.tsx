import { Scroll, View, batch, cleanup, computed, effect, signal, untracked, type InputRef, type ViewRef } from "nsh";
import { isPaneFocused, paneBorderStyle, registerPane } from "./navigation/paneRegistry";
import { setActivePane } from "./navigation/navigationStore";
import { Text, Input } from "./fontScale";
import { Button, ResizablePanel, ResizablePanelGroup } from "nsh/base";
import {
  ThreadHost,
  type ConversationSnapshotDto,
  type ConversationSummaryDto,
  type EventEnvelopeDto,
  type EventSubscription,
  type ProfileDto,
  type ProviderInstanceDto,
} from "devcroft-next/native";
import { nextCommandId } from "./hostUtils";
import { applyContextUpdate } from "./providerUsage";
import { maxArtifactAnchors, type MessageAnchor } from "./artifactAnchors";
import { WorkspaceConversation } from "./WorkspaceConversation";
import {
  defaultExecutionOptionsForInstance,
  serializeTurnExecutionOptions,
  type ThreadModelSelection,
  type TurnExecutionOptions,
} from "./workspaceModels";
import {
  Icon,
  SIDEBAR_MAX_WIDTH,
  SIDEBAR_MIN_WIDTH,
  StatusDot,
  appSidebarWidth,
  setAppSidebarWidth,
  sidebarResizeHandleClass,
} from "./workspaceUI";

const timelinePageSize = 100;

export type GeneralChatTarget = {
  profileId: string;
  conversationId: string;
  nonce: number;
};

function defaultSelectionForProfile(
  instances: ProviderInstanceDto[],
  preferredInstanceId?: string,
): ThreadModelSelection {
  const chosen =
    (preferredInstanceId
      ? instances.find((inst) => inst.providerInstanceId === preferredInstanceId)
      : undefined)
    ?? instances[0];
  return {
    providerInstanceId: chosen?.providerInstanceId ?? "",
    model: chosen?.defaultModel ?? "",
    effort: chosen?.defaultEffort ?? "",
  };
}

function statusDotColor(chat: ConversationSummaryDto): string | undefined {
  if (chat.activeAttemptStatus === "uncertain") return "#eb6f6f";
  if (chat.pendingRequestCount > 0 || chat.activeAttemptStatus === "waiting_for_input") return "#f0b649";
  if (
    chat.activeAttemptStatus === "dispatching"
    || chat.activeAttemptStatus === "running"
    || chat.activeAttemptStatus === "cancelling"
  ) {
    return "#62a0ff";
  }
  return undefined;
}

export function GeneralChatsView(props: {
  profiles: ProfileDto[];
  defaultProfileId: string;
  target?: GeneralChatTarget;
  onOpenWiki?: (slug: string) => void;
  onOpenProfiles: () => void;
}) {
  const selectedProfileId = signal("");
  const chats = signal<ConversationSummaryDto[]>([]);
  const filterQuery = signal("");
  const activeConversationId = signal("");
  const activeSnapshot = signal<ConversationSnapshotDto | null>(null);
  const loadingList = signal(false);
  const actionBusy = signal(false);
  const actionError = signal("");
  let filterInput: InputRef | undefined;
  let sidebarContainerRef: ViewRef | undefined;
  const cursorChatId = signal("");
  const draft = signal("");
  const isRenaming = signal(false);
  const renamingTitle = signal("");
  const compact = signal(false);
  const streamingText = signal("");
  const toolActivity = signal("");
  const selection = signal<ThreadModelSelection>({
    providerInstanceId: "",
    model: "",
    effort: "",
  });
  const executionOptions = signal<TurnExecutionOptions | undefined>(undefined);
  const draftAnchorsByKey = signal<Record<string, MessageAnchor[]>>({});
  const currentAnchorKey = () => {
    const profile = selectedProfile();
    const convId = activeSnapshot()?.summary.conversationId ?? "";
    return profile && convId ? `${profile.profileId}:${convId}` : "";
  };
  const currentDraftAnchors = () => {
    const key = currentAnchorKey();
    return key ? (draftAnchorsByKey()[key] ?? []) : [];
  };

  let disposed = false;
  let listGen = 0;
  let snapGen = 0;
  let subscription: EventSubscription | undefined;
  let handledTargetNonce = 0;

  const unsubscribe = () => {
    const current = subscription;
    subscription = undefined;
    if (current) {
      try {
        current.close();
      } catch {
        // Ignore teardown errors.
      }
    }
  };

  cleanup(() => {
    disposed = true;
    unsubscribe();
  });

  const selectedProfile = computed(() => {
    const id = selectedProfileId();
    return props.profiles.find((p) => p.profileId === id) ?? props.profiles[0] ?? null;
  });

  const filteredChats = computed(() => {
    const q = filterQuery().trim().toLowerCase();
    const list = chats();
    if (!q) return list;
    return list.filter((c) => (c.title || "New general chat").toLowerCase().includes(q));
  });

  const loadSnapshot = async (profileId: string, conversationId: string, initial?: ConversationSnapshotDto) => {
    const gen = ++snapGen;
    if (!conversationId) {
      batch(() => {
        activeSnapshot.set(null);
        streamingText.set("");
        toolActivity.set("");
      });
      return;
    }
    try {
      const snap = initial ?? await ThreadHost.getConversation("", profileId, conversationId, timelinePageSize, 0);
      if (disposed || snapGen !== gen) return;
      const profile = props.profiles.find((p) => p.profileId === (snap.summary.profileId || profileId));
      const instances = profile?.providerInstances ?? [];
      const curSel = untracked(selection);
      const validSel = instances.some((i) => i.providerInstanceId === curSel.providerInstanceId);
      const prevConvId = untracked(activeSnapshot)?.summary.conversationId ?? "";
      const switchingConv = prevConvId !== snap.summary.conversationId;
      batch(() => {
        activeSnapshot.set(snap);
        if (!validSel || (switchingConv && snap.summary.providerInstanceId && curSel.providerInstanceId !== snap.summary.providerInstanceId)) {
          selection.set(defaultSelectionForProfile(instances, snap.summary.providerInstanceId));
        }
        const st = snap.summary.activeAttemptStatus;
        if (st !== "running" && st !== "dispatching" && st !== "waiting_for_input" && st !== "cancelling") {
          streamingText.set("");
          toolActivity.set("");
        }
      });
    } catch (error) {
      if (!disposed && snapGen === gen) {
        actionError.set(String(error));
      }
    }
  };

  const refreshList = async (profileId: string, preferredConversationId?: string) => {
    const gen = ++listGen;
    if (!profileId) {
      batch(() => {
        chats.set([]);
        activeConversationId.set("");
        activeSnapshot.set(null);
      });
      return;
    }
    loadingList.set(true);
    try {
      const listed = await ThreadHost.listConversations("", profileId, "", "general");
      if (disposed || listGen !== gen) return;
      chats.set(listed);
      const currentId = preferredConversationId ?? untracked(activeConversationId);
      const nextId = listed.some((c) => c.conversationId === currentId)
        ? currentId
        : (listed[0]?.conversationId ?? "");
      activeConversationId.set(nextId);
      if (nextId) {
        await loadSnapshot(profileId, nextId);
      } else {
        activeSnapshot.set(null);
      }
    } catch (error) {
      if (!disposed && listGen === gen) {
        actionError.set(String(error));
      }
    } finally {
      if (!disposed && listGen === gen) {
        loadingList.set(false);
      }
    }
  };

  const handleHostEvent = (event: EventEnvelopeDto) => {
    if (disposed) return;
    if (event.kind === "attempt_context_updated") {
      activeSnapshot.update((snapshot) => applyContextUpdate(snapshot, event.payloadJson));
      return;
    }
    const profileId = untracked(selectedProfileId);
    const activeId = untracked(activeConversationId);
    let payload: Record<string, unknown> = {};
    try {
      payload = JSON.parse(event.payloadJson || "{}");
    } catch {
      payload = {};
    }
    const eventConvId = typeof payload.conversation_id === "string" ? payload.conversation_id : "";

    if (event.resnapshotRequired) {
      void refreshList(profileId, activeId);
      return;
    }

    if (event.kind === "text_delta" && eventConvId === activeId) {
      const delta = typeof payload.text === "string" ? payload.text : "";
      if (delta) streamingText.set(untracked(streamingText) + delta);
      return;
    }

    if (event.kind === "tool_activity" && eventConvId === activeId) {
      const summary = typeof payload.summary === "string" ? payload.summary : "";
      if (summary) toolActivity.set(summary);
      return;
    }

    if (
      event.kind === "conversation_created"
      || event.kind === "conversation_renamed"
      || event.kind === "general_chat_deleted"
      || event.kind === "attempt_started"
      || event.kind === "attempt_acknowledged"
      || event.kind === "attempt_cancelling"
      || event.kind === "attempt_uncertain"
      || event.kind === "attempt_settled"
      || event.kind === "timeline_item_added"
      || event.kind === "runtime_request_created"
      || event.kind === "runtime_request_answered"
      || event.kind === "work_request_enqueued"
      || event.kind === "work_request_retried"
    ) {
      if (event.kind === "attempt_settled" && eventConvId === activeId) {
        streamingText.set("");
        toolActivity.set("");
      }
      if (eventConvId && eventConvId === activeId) {
        void loadSnapshot(profileId, activeId);
      }
      if (
        event.kind === "conversation_created"
        || event.kind === "conversation_renamed"
        || event.kind === "general_chat_deleted"
        || event.kind === "attempt_started"
        || event.kind === "attempt_settled"
        || event.kind === "attempt_uncertain"
        || event.kind === "runtime_request_created"
        || event.kind === "runtime_request_answered"
        || event.kind === "work_request_enqueued"
      ) {
        void ThreadHost.listConversations("", profileId, "", "general")
          .then((listed) => {
            if (!disposed && untracked(selectedProfileId) === profileId) {
              chats.set(listed);
            }
          })
          .catch(() => {});
      }
    }
  };

  // Keep selectedProfileId synchronized with available profiles & defaultProfileId.
  effect(() => {
    const profiles = props.profiles;
    const defId = props.defaultProfileId;
    const cur = untracked(selectedProfileId);
    if (profiles.length === 0) {
      selectedProfileId.set("");
      return;
    }
    if (!cur || !profiles.some((p) => p.profileId === cur)) {
      const next = profiles.find((p) => p.profileId === defId)?.profileId ?? profiles[0]!.profileId;
      selectedProfileId.set(next);
    }
  });

  // Handle explicit deep-link targets (e.g. from Global Inbox / Agents panel).
  effect(() => {
    const target = props.target;
    if (!target || target.nonce === handledTargetNonce) return;
    handledTargetNonce = target.nonce;
    untracked(() => {
      const profileId = target.profileId || selectedProfileId() || props.profiles[0]?.profileId || "";
      if (profileId && selectedProfileId() !== profileId) {
        selectedProfileId.set(profileId);
      }
      activeConversationId.set(target.conversationId);
      if (profileId) {
        void refreshList(profileId, target.conversationId);
      }
    });
  });

  // Load chats and subscribe to host events whenever selectedProfileId changes.
  effect(() => {
    const profileId = selectedProfileId();
    unsubscribe();
    if (!profileId) {
      chats.set([]);
      activeConversationId.set("");
      activeSnapshot.set(null);
      return;
    }
    const profile = props.profiles.find((p) => p.profileId === profileId);
    selection.set(defaultSelectionForProfile(profile?.providerInstances ?? []));
    void refreshList(profileId);
    void ThreadHost.subscribeEvents(
      "",
      profileId,
      "",
      0,
      handleHostEvent,
      (err) => {
        if (!disposed) actionError.set(String(err));
      },
    )
      .then((sub) => {
        if (disposed || untracked(selectedProfileId) !== profileId) {
          sub.close();
        } else {
          subscription = sub;
        }
      })
      .catch(() => {});
  });

  const createNewChat = async () => {
    const profile = selectedProfile();
    if (!profile || actionBusy()) return;
    actionBusy.set(true);
    actionError.set("");
    try {
      const sel = selection();
      const piId = sel.providerInstanceId || profile.providerInstances[0]?.providerInstanceId || "";
      const snap = await ThreadHost.createConversation(
        nextCommandId("create-general-chat"),
        "",
        profile.profileId,
        "",
        "",
        "",
        "general",
        "New general chat",
        piId,
      );
      if (disposed) return;
      batch(() => {
        activeConversationId.set(snap.summary.conversationId);
        activeSnapshot.set(snap);
        draft.set("");
        streamingText.set("");
        toolActivity.set("");
      });
      await refreshList(profile.profileId, snap.summary.conversationId);
    } catch (error) {
      if (!disposed) actionError.set(String(error));
    } finally {
      if (!disposed) actionBusy.set(false);
    }
  };

  const deleteChat = async (conversationId: string) => {
    const profile = selectedProfile();
    if (!profile || !conversationId || actionBusy()) return;
    actionBusy.set(true);
    actionError.set("");
    try {
      await ThreadHost.deleteGeneralChat(nextCommandId("delete-general-chat"), profile.profileId, conversationId);
      if (disposed) return;
      if (activeConversationId() === conversationId) isRenaming.set(false);
      const nextPreferred = activeConversationId() === conversationId ? "" : activeConversationId();
      await refreshList(profile.profileId, nextPreferred);
    } catch (error) {
      if (!disposed) actionError.set(String(error));
    } finally {
      if (!disposed) actionBusy.set(false);
    }
  };

  const commitRename = async () => {
    const profile = selectedProfile();
    const snap = activeSnapshot();
    const nextTitle = renamingTitle().trim();
    if (!profile || !snap || !nextTitle || actionBusy()) {
      isRenaming.set(false);
      return;
    }
    if (nextTitle === snap.summary.title) {
      isRenaming.set(false);
      return;
    }
    actionBusy.set(true);
    actionError.set("");
    try {
      const updated = await ThreadHost.renameConversation(
        nextCommandId("rename-general-chat"),
        "",
        profile.profileId,
        snap.summary.conversationId,
        nextTitle,
      );
      if (disposed) return;
      batch(() => {
        isRenaming.set(false);
        if (activeSnapshot()?.summary.conversationId === updated.conversationId) {
          activeSnapshot.set({ ...activeSnapshot()!, summary: updated });
        }
        chats.set(chats().map((c) => (c.conversationId === updated.conversationId ? updated : c)));
      });
    } catch (error) {
      if (!disposed) actionError.set(String(error));
    } finally {
      if (!disposed) actionBusy.set(false);
    }
  };

  const submitPrompt = async (text: string) => {
    const profile = selectedProfile();
    const snap = activeSnapshot();
    if (!profile || !snap || !text.trim() || actionBusy()) return;
    const sel = selection();
    const piId = sel.providerInstanceId || snap.summary.providerInstanceId || profile.providerInstances[0]?.providerInstanceId || "";
    const anchorKey = `${profile.profileId}:${snap.summary.conversationId}`;
    const anchors = draftAnchorsByKey()[anchorKey] ?? [];
    const anchorsJson = JSON.stringify(anchors);
    actionBusy.set(true);
    actionError.set("");
    draft.set("");
    draftAnchorsByKey.update((prev) => ({ ...prev, [anchorKey]: [] }));
    streamingText.set("");
    toolActivity.set("");
    try {
      const inst = profile.providerInstances.find((p) => p.providerInstanceId === piId);
      const opts = executionOptions() ?? defaultExecutionOptionsForInstance(inst);
      await ThreadHost.enqueueWork(
        nextCommandId("enqueue-general"),
        "",
        profile.profileId,
        snap.summary.conversationId,
        piId,
        sel.model,
        sel.effort,
        serializeTurnExecutionOptions({ ...opts, networkAccess: true }),
        text,
        [],
        anchorsJson,
        snap.summary.revision,
      );
      if (!disposed) {
        await loadSnapshot(profile.profileId, snap.summary.conversationId);
      }
    } catch (error) {
      if (!disposed) {
        draft.set(text);
        draftAnchorsByKey.update((prev) => ({ ...prev, [anchorKey]: anchors }));
        actionError.set(String(error));
      }
    } finally {
      if (!disposed) actionBusy.set(false);
    }
  };

  const cancelAttempt = async (attemptId: string) => {
    const profile = selectedProfile();
    const convId = activeConversationId();
    if (!profile || !attemptId) return;
    actionBusy.set(true);
    actionError.set("");
    try {
      await ThreadHost.cancelAttempt(nextCommandId("cancel-general"), "", profile.profileId, attemptId);
      if (!disposed && convId) await loadSnapshot(profile.profileId, convId);
    } catch (error) {
      if (!disposed) actionError.set(String(error));
    } finally {
      if (!disposed) actionBusy.set(false);
    }
  };

  const retryRequest = async (requestId: string) => {
    const profile = selectedProfile();
    const convId = activeConversationId();
    if (!profile || !requestId) return;
    actionBusy.set(true);
    actionError.set("");
    try {
      await ThreadHost.retryAttempt(nextCommandId("retry-general"), "", profile.profileId, requestId);
      if (!disposed && convId) await loadSnapshot(profile.profileId, convId);
    } catch (error) {
      if (!disposed) actionError.set(String(error));
    } finally {
      if (!disposed) actionBusy.set(false);
    }
  };

  const resolveUncertain = async (attemptId: string, resolution: string) => {
    const profile = selectedProfile();
    const convId = activeConversationId();
    if (!profile || !attemptId) return;
    actionBusy.set(true);
    actionError.set("");
    try {
      await ThreadHost.resolveUncertainAttempt(nextCommandId("resolve-general"), "", profile.profileId, attemptId, resolution, "");
      if (!disposed && convId) await loadSnapshot(profile.profileId, convId);
    } catch (error) {
      if (!disposed) actionError.set(String(error));
    } finally {
      if (!disposed) actionBusy.set(false);
    }
  };

  const answerRequest = async (runtimeRequestId: string, decision: string, answerJson: string) => {
    const profile = selectedProfile();
    const convId = activeConversationId();
    if (!profile || !runtimeRequestId) return;
    actionBusy.set(true);
    actionError.set("");
    try {
      await ThreadHost.answerRequest(nextCommandId("answer-general"), "", profile.profileId, runtimeRequestId, decision, answerJson);
      if (!disposed && convId) await loadSnapshot(profile.profileId, convId);
    } catch (error) {
      if (!disposed) actionError.set(String(error));
    } finally {
      if (!disposed) actionBusy.set(false);
    }
  };

  const loadEarlier = async () => {
    const profile = selectedProfile();
    const snap = activeSnapshot();
    if (!profile || !snap || snap.items.length === 0) return;
    const beforeSeq = snap.items[0]!.itemSeq;
    const earlier = await ThreadHost.getConversation(
      "",
      profile.profileId,
      snap.summary.conversationId,
      timelinePageSize,
      beforeSeq,
    );
    if (disposed || activeConversationId() !== snap.summary.conversationId) return;
    activeSnapshot.set({
      ...snap,
      items: [...earlier.items, ...snap.items],
    });
  };

  if (props.profiles.length === 0) {
    return (
      <View class="flex-1 items-center justify-center gap-3 p-6">
        <Text class="text-[14px] font-medium text-[#ececf4]">No profiles configured</Text>
        <Text class="text-[12.5px] text-[#9696a1]">
          Create a profile and connect a provider to start a General Chat.
        </Text>
        <Button
          class="rounded-md bg-[#2a3b5c] px-3 py-1.5 hover:bg-[#334870]"
          onPress={props.onOpenProfiles}
        >
          <Text class="text-[12.5px] font-medium text-[#e7efff]">Open Profiles &amp; Providers</Text>
        </Button>
      </View>
    );
  }

  effect(() => {
    return registerPane({
      id: "sidebar",
      focusTarget: () => sidebarContainerRef,
      move: (delta) => {
        const list = filteredChats();
        if (!list.length) return;
        const cur = cursorChatId() || activeConversationId() || list[0].conversationId;
        const idx = Math.max(0, list.findIndex((c) => c.conversationId === cur));
        const next = list[Math.max(0, Math.min(list.length - 1, idx + delta))];
        if (next) cursorChatId.set(next.conversationId);
      },
      top: () => {
        const first = filteredChats()[0];
        if (first) cursorChatId.set(first.conversationId);
      },
      bottom: () => {
        const list = filteredChats();
        const last = list[list.length - 1];
        if (last) cursorChatId.set(last.conversationId);
      },
      activate: () => {
        const list = filteredChats();
        const target = list.find((c) => c.conversationId === (cursorChatId() || activeConversationId())) ?? list[0];
        if (target) {
          activeConversationId.set(target.conversationId);
          setActivePane("center");
        }
      },
      focusFilter: () => {
        filterInput?.focus();
        return true;
      },
    });
  });

  return (
    <ResizablePanelGroup
      axis="horizontal"
      handleAccessibilityLabel="Resize sidebar"
      handleClass={sidebarResizeHandleClass}
      class="min-h-0 min-w-0 flex-1"
    >
      {/* Left sidebar: profile switcher + general chat list */}
      <ResizablePanel
        fixed
        size={appSidebarWidth()}
        minSize={SIDEBAR_MIN_WIDTH}
        maxSize={SIDEBAR_MAX_WIDTH}
        onResize={({ size }) => setAppSidebarWidth(size)}
        class="min-h-0 bg-[#121217]"
      >
        <View class="gap-2 border-b border-[#24242c] p-3">
          <View class="flex-row items-center justify-between gap-2">
            <Text class="text-[11px] font-semibold uppercase tracking-wide text-[#8b8b99]">
              Profile
            </Text>
            <Button
              accessibilityLabel="New General Chat"
              class="rounded-md bg-[#222d44] px-2.5 py-1 hover:bg-[#2c3b5a]"
              disabled={actionBusy()}
              onPress={() => void createNewChat()}
            >
              <Text class="text-[12px] font-medium text-[#dce8ff]">+ New Chat</Text>
            </Button>
          </View>
          <View class="flex-row flex-wrap gap-1">
            {() => props.profiles.map((profile) => {
              const isSelected = selectedProfileId() === profile.profileId;
              return (
                <Button
                  class={`rounded-md px-2 py-1 ${
                    isSelected
                      ? "bg-[#26324d]"
                      : "bg-[#191920] hover:bg-[#21212a]"
                  }`}
                  onPress={() => {
                    if (selectedProfileId() !== profile.profileId) {
                      actionError.set("");
                      selectedProfileId.set(profile.profileId);
                    }
                  }}
                >
                  <Text class={`text-[12px] ${isSelected ? "font-medium text-[#e7efff]" : "text-[#9d9dab]"}`}>
                    {profile.name}
                  </Text>
                </Button>
              );
            })}
          </View>
          <Input
            ref={(node) => { filterInput = node; }}
            accessibilityLabel="Filter general chats"
            class="h-8 rounded-md border border-[#2c2c35] bg-[#16161c] px-2 text-[12.5px] text-[#ececf4] placeholder:text-[#7a7a89]"
            placeholder="Filter chats..."
            value={filterQuery()}
            onChange={(e) => filterQuery.set(e.value)}
          />
        </View>

        <View
          ref={(node) => { sidebarContainerRef = node; }}
          focusable
          class="min-h-0 flex-1 border-r border-transparent"
          style={paneBorderStyle("sidebar")}
          onFocusIn={() => setActivePane("sidebar")}
        >
        <Scroll class="min-h-0 flex-1 p-2">
          <View class="gap-1">
            {() => filteredChats().map((chat) => {
              const selected = activeConversationId() === chat.conversationId;
              const isCursor = isPaneFocused("sidebar") && (cursorChatId() || activeConversationId()) === chat.conversationId;
              const dotColor = statusDotColor(chat);
              return (
                <View
                  class={`flex-row items-center gap-1 rounded-md border px-2 py-1.5 ${
                    isCursor
                      ? "border-[#4f7ce0] bg-[#162034]"
                      : selected
                        ? "border-transparent bg-[#202430]"
                        : "border-transparent hover:bg-[#191a22]"
                  }`}
                >
                  <Button
                    class="min-w-0 flex-1 flex-row items-center gap-2 text-left"
                    onPress={() => {
                      actionError.set("");
                      isRenaming.set(false);
                      activeConversationId.set(chat.conversationId);
                      void loadSnapshot(chat.profileId || selectedProfileId(), chat.conversationId);
                    }}
                  >
                    {dotColor ? (
                      <StatusDot color={dotColor} />
                    ) : (
                      <Icon name="chat" color="#787887" size={13} />
                    )}
                    <Text
                      class={`min-w-0 flex-1 truncate text-[12.5px] ${
                        selected ? "font-medium text-[#f0f0f8]" : "text-[#b6b6c4]"
                      }`}
                    >
                      {chat.title || "New general chat"}
                    </Text>
                  </Button>
                  <Button
                    accessibilityLabel={`Delete ${chat.title || "New general chat"}`}
                    class="shrink-0 rounded px-1.5 py-0.5 hover:bg-[#2c2226]"
                    disabled={actionBusy()}
                    onPress={() => void deleteChat(chat.conversationId)}
                  >
                    <Text class="text-[11px] text-[#858594]">Delete</Text>
                  </Button>
                </View>
              );
            })}
            {!loadingList() && filteredChats().length === 0 && (
              <Text class="px-2 py-4 text-[12px] text-[#80808f]">
                No general chats in this profile yet.
              </Text>
            )}
          </View>
        </Scroll>
        </View>
      </ResizablePanel>

      {/* Main conversation pane */}
      <ResizablePanel minSize={300} class="min-h-0 min-w-0 flex-1">
        <View class="shrink-0 flex-row flex-wrap items-center justify-between gap-2 border-b border-[#24242c] bg-[#141419] px-4 py-2">
          <View class="min-w-0 flex-1 flex-row items-center gap-2">
            {activeSnapshot() && isRenaming() ? (
              <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
                <Input
                  accessibilityLabel="Rename general chat"
                  class="h-7 min-w-[180px] max-w-[360px] flex-1 rounded-md border border-[#3a4a6b] bg-[#111218] px-2 text-[13px] text-[#ececf4]"
                  value={renamingTitle()}
                  onChange={(e) => renamingTitle.set(e.value)}
                  onSubmit={() => void commitRename()}
                />
                <Button
                  accessibilityLabel="Save chat name"
                  class="rounded-md bg-[#2a3b5c] px-2 py-1 hover:bg-[#334870]"
                  disabled={actionBusy()}
                  onPress={() => void commitRename()}
                >
                  <Text class="text-[11.5px] font-medium text-[#e7efff]">Save</Text>
                </Button>
                <Button
                  accessibilityLabel="Cancel rename"
                  class="rounded-md bg-[#1e1e26] px-2 py-1 hover:bg-[#282832]"
                  onPress={() => isRenaming.set(false)}
                >
                  <Text class="text-[11.5px] text-[#a8a8b7]">Cancel</Text>
                </Button>
              </View>
            ) : (
              <View class="min-w-0 flex-row items-center gap-2">
                <Text class="truncate text-[13.5px] font-medium text-[#ececf4]">
                  {activeSnapshot()?.summary.title || "General Chats"}
                </Text>
                {activeSnapshot() && (
                  <Button
                    accessibilityLabel="Rename chat"
                    class="shrink-0 rounded px-1.5 py-0.5 hover:bg-[#22222c]"
                    disabled={actionBusy()}
                    onPress={() => {
                      renamingTitle.set(activeSnapshot()?.summary.title || "New general chat");
                      isRenaming.set(true);
                    }}
                  >
                    <Text class="text-[11px] text-[#8f8fa0]">Rename</Text>
                  </Button>
                )}
                {selectedProfile() && (
                  <Text class="rounded bg-[#1f222d] px-1.5 py-0.5 text-[11px] text-[#9fb2d4]">
                    {selectedProfile()!.name}
                  </Text>
                )}
              </View>
            )}
          </View>
          <View
            accessibilityLabel="Host access (unsandboxed)"
            class="flex-row items-center gap-1.5 rounded-md border border-[#5b4622] bg-[#2a2112] px-2 py-0.5"
          >
            <StatusDot color="#f0b649" />
            <Text class="text-[11px] font-medium text-[#f4c977]">
              Host access (unsandboxed)
            </Text>
          </View>
        </View>

        {activeSnapshot() ? (
          <WorkspaceConversation
            snapshot={activeSnapshot()!}
            workspaceId=""
            instances={selectedProfile()?.providerInstances ?? []}
            selection={selection()}
            executionOptions={executionOptions()}
            onExecutionOptionsChange={(next) => executionOptions.set(next)}
            draft={draft()}
            draftAnchors={currentDraftAnchors()}
            onAddDraftAnchor={(anchor) => {
              const key = currentAnchorKey();
              if (!key) return;
              draftAnchorsByKey.update((prev) => {
                const list = prev[key] ?? [];
                if (list.length >= maxArtifactAnchors) return prev;
                if (anchor.kind === "file_attachment" && list.some((a) => a.kind === "file_attachment" && a.path === anchor.path)) {
                  return prev;
                }
                return { ...prev, [key]: [...list, anchor] };
              });
            }}
            onClearDraft={() => {
              const key = currentAnchorKey();
              if (!key) return;
              draftAnchorsByKey.update((prev) => ({ ...prev, [key]: [] }));
            }}
            onOpenArtifactAnchor={() => {}}
            onRemoveArtifactAnchor={(anchor) => {
              const key = currentAnchorKey();
              if (!key) return;
              draftAnchorsByKey.update((prev) => ({
                ...prev,
                [key]: (prev[key] ?? []).filter((item) => item !== anchor),
              }));
            }}
            onOpenArtifact={() => {}}
            onOpenArtifactRevision={() => {}}
            onOpenWiki={props.onOpenWiki}
            onLoadEarlier={loadEarlier}
            compact={compact()}
            streamingText={streamingText()}
            toolActivity={toolActivity()}
            actionBusy={actionBusy()}
            actionError={actionError()}
            onDraft={(value) => draft.set(value)}
            onSubmit={(text) => void submitPrompt(text)}
            onCompact={() => compact.set(!compact())}
            onSelectionChange={(next) => selection.set(next)}
            onCancelAttempt={(attemptId) => void cancelAttempt(attemptId)}
            onRetryRequest={(requestId) => void retryRequest(requestId)}
            onResolveUncertain={(attemptId, res) => void resolveUncertain(attemptId, res)}
            onAnswerRequest={(rrId, decision, answerJson) => void answerRequest(rrId, decision, answerJson)}
            onCreateTaskFromDraft={async () => ""}
            onOpenDraftTask={async () => {}}
          />
        ) : (
          <View class="flex-1 items-center justify-center gap-3 p-6">
            {actionError() && (
              <Text class="text-[12.5px] text-[#f08b8b]">{actionError()}</Text>
            )}
            <Text class="text-[14px] font-medium text-[#ececf4]">General Chats</Text>
            <Text class="max-w-[420px] text-center text-[12.5px] text-[#9696a1]">
              Unsandboxed machine assistant scoped to a profile. Great for investigating system issues, scripts, or general notes with Wiki access.
            </Text>
            <Button
              class="rounded-md bg-[#2a3b5c] px-3 py-1.5 hover:bg-[#334870]"
              disabled={actionBusy()}
              onPress={() => void createNewChat()}
            >
              <Text class="text-[12.5px] font-medium text-[#e7efff]">New General Chat</Text>
            </Button>
          </View>
        )}
      </ResizablePanel>
    </ResizablePanelGroup>
  );
}
