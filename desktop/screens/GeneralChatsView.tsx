import { hasBackgroundWork } from "./threadUiHelpers";
import { token, Scroll, View, batch, cleanup, computed, effect, signal, untracked, type InputRef, type ViewRef } from "nsh";
import { isPaneFocused, paneBorderStyle, registerPane } from "./navigation/paneRegistry";
import { registerShortcutScope, setActivePane } from "./navigation/navigationStore";
import { Text, Input } from "./fontScale";
import { Button, Dialog } from "nsh/base";
import {
  ThreadHost,
  type ConversationSnapshotDto,
  type ConversationSummaryDto,
  type EventEnvelopeDto,
  type EventSubscription,
  type ProfileDto,
  type ProviderInstanceDto,
} from "devcroft/native";
import { nextCommandId } from "./hostUtils";
import {
  TURN_END_EVENTS,
  CONVERSATION_LIFECYCLE_EVENTS,
  createConversationActions,
  createStreamingBuffers,
  listenHostEvents,
  parseEventPayload,
  parseTextDelta,
  parseThoughtDelta,
  parseToolCallEvent,
  payloadString,
} from "./conversationStream";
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
  StatusDot,
  type SidebarSlot,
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
  if (chat.activeAttemptStatus === "uncertain") return token("dev-negative");
  if (chat.pendingRequestCount > 0 || chat.activeAttemptStatus === "waiting_for_input") return token("dev-caution");
  if (
    chat.activeAttemptStatus === "dispatching"
    || chat.activeAttemptStatus === "running"
    || chat.activeAttemptStatus === "cancelling"
  ) {
    return token("dev-link");
  }
  return undefined;
}

export function createGeneralChatsView(props: {
  onChoose: () => void;
  profiles: ProfileDto[];
  defaultProfileId: string;
  target?: GeneralChatTarget;
  onOpenWiki?: (slug: string) => void;
  unreadAttempt: (conversationId: string) => string | undefined;
  onResultSeen: (conversationId: string, attemptId: string) => void;
  onVisibleConversation: (id: string) => void;
  onOpenProfiles: () => void;
}) {
  const selectedProfileId = signal("");
  const chats = signal<ConversationSummaryDto[]>([]);
  const filterQuery = signal("");
  const activeConversationId = signal("");
  const activeSnapshot = signal<ConversationSnapshotDto | null>(null);
  effect(() => props.onVisibleConversation(activeSnapshot()?.summary.conversationId ?? ""));
  cleanup(() => props.onVisibleConversation(""));
  const loadingList = signal(false);
  const actionBusy = signal(false);
  const actionError = signal("");
  let filterInput: InputRef | undefined;
  let sidebarContainerRef: ViewRef | undefined;
  const cursorChatId = signal("");
  const draft = signal("");
  const isRenaming = signal(false);
  const renamingTitle = signal("");
  const stream = createStreamingBuffers();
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
  let stopHostEvents: (() => void) | undefined;
  let handledTargetNonce = 0;

  const unsubscribe = () => {
    stopHostEvents?.();
    stopHostEvents = undefined;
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
    stream.dispose();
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
        stream.resetAll();
      });
      return;
    }
    try {
      const snap = initial ?? await ThreadHost.getConversation({
        workspaceId: "",
        profileId,
        conversationId,
        limit: timelinePageSize,
        beforeItemSeq: 0,
      });
      if (disposed || snapGen !== gen) return;
      const profile = props.profiles.find((p) => p.profileId === (snap.summary.profileId || profileId));
      const instances = profile?.providerInstances ?? [];
      const curSel = untracked(selection);
      const validSel = instances.some((i) => i.providerInstanceId === curSel.providerInstanceId);
      const prevConvId = untracked(activeSnapshot)?.summary.conversationId ?? "";
      const switchingConv = prevConvId !== snap.summary.conversationId;
      batch(() => {
        activeSnapshot.set(snap);
        const hasActive = snap.attempts.some((a) =>
          ["dispatching", "running", "waiting_for_input", "cancelling"].includes(a.status),
        );
        if (!hasActive || stream.stepsFor(snap.summary.conversationId).length === 0) {
          stream.hydrateFromSnapshot(snap.summary.conversationId, snap.liveTraceJson, hasActive);
        }
        if (!validSel || (switchingConv && snap.summary.providerInstanceId && curSel.providerInstanceId !== snap.summary.providerInstanceId)) {
          selection.set(defaultSelectionForProfile(instances, snap.summary.providerInstanceId));
        }
        const st = snap.summary.activeAttemptStatus;
        if (st !== "running" && st !== "dispatching" && st !== "waiting_for_input" && st !== "cancelling") {
          stream.clearConversation(snap.summary.conversationId);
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
      const listed = await ThreadHost.listConversations({
        workspaceId: "",
        profileId,
        sessionId: "",
        kind: "general",
      });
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
    const payload = parseEventPayload(event.payloadJson);
    const eventConvId = payloadString(payload, "conversation_id");

    if (event.resnapshotRequired) {
      stream.resetAll();
      void refreshList(profileId, activeId);
      return;
    }

    if (event.kind === "thought_delta") {
      const delta = parseThoughtDelta(payload);
      if (delta && delta.conversationId === activeId) {
        stream.pushThoughtDelta(delta.conversationId, delta.text, delta.timestampMs);
      }
      return;
    }

    if (event.kind === "text_delta") {
      const delta = parseTextDelta(payload);
      if (delta && delta.conversationId === activeId) {
        stream.pushTextDelta(delta.conversationId, delta.text, delta.timestampMs);
      }
      return;
    }

    if (event.kind === "tool_call") {
      const toolEvent = parseToolCallEvent(payload);
      if (toolEvent && toolEvent.conversationId === activeId) {
        stream.applyToolCall(toolEvent);
      }
      return;
    }

    if (
      event.kind === "conversation_created"
      || event.kind === "conversation_renamed"
      || event.kind === "general_chat_deleted"
      || CONVERSATION_LIFECYCLE_EVENTS.has(event.kind)
    ) {
      if (TURN_END_EVENTS.has(event.kind) && eventConvId) {
        stream.clearConversation(eventConvId);
      }
      if (eventConvId && eventConvId === activeId) {
        void loadSnapshot(profileId, activeId);
      }
      if (
        event.kind === "conversation_created"
        || event.kind === "conversation_renamed"
        || event.kind === "general_chat_deleted"
        || event.kind === "attempt_running"
        || event.kind === "background_tasks_updated"
        || event.kind === "attempt_started"
        || TURN_END_EVENTS.has(event.kind)
        || event.kind === "runtime_request_created"
        || event.kind === "runtime_request_answered"
        || event.kind === "work_request_enqueued"
      ) {
        void ThreadHost.listConversations({
          workspaceId: "",
          profileId,
          sessionId: "",
          kind: "general",
        })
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
    stream.resetAll();
    if (!profileId) {
      chats.set([]);
      activeConversationId.set("");
      activeSnapshot.set(null);
      return;
    }
    const profile = props.profiles.find((p) => p.profileId === profileId);
    selection.set(defaultSelectionForProfile(profile?.providerInstances ?? []));
    void refreshList(profileId);
    stopHostEvents = listenHostEvents(handleHostEvent);
    let effectDisposed = false;
    let reconnectTimer: ReturnType<typeof setTimeout> | undefined;
    let reconnectDelay = 500;
    const connectStream = () => {
      if (disposed || effectDisposed || untracked(selectedProfileId) !== profileId) return;
      void ThreadHost.subscribeEvents({
        workspaceId: "",
        profileId,
        scope: "",
        afterSeq: 0,
      }, (evt) => {
          reconnectDelay = 500;
          handleHostEvent(evt);
        }, () => {
          if (disposed || effectDisposed || untracked(selectedProfileId) !== profileId) return;
          if (reconnectTimer !== undefined) return;
          const delay = reconnectDelay;
          reconnectDelay = Math.min(reconnectDelay * 2, 10_000);
          reconnectTimer = setTimeout(() => {
            reconnectTimer = undefined;
            void refreshList(profileId);
            connectStream();
          }, delay);
        }
      )
        .then((sub) => {
          if (disposed || effectDisposed || untracked(selectedProfileId) !== profileId) {
            sub.close();
          } else {
            subscription = sub;
          }
        })
        .catch(() => {
          if (disposed || effectDisposed || untracked(selectedProfileId) !== profileId) return;
          const delay = reconnectDelay;
          reconnectDelay = Math.min(reconnectDelay * 2, 10_000);
          reconnectTimer = setTimeout(() => {
            reconnectTimer = undefined;
            connectStream();
          }, delay);
        });
    };
    connectStream();
    return () => {
      effectDisposed = true;
      if (reconnectTimer !== undefined) clearTimeout(reconnectTimer);
    };
  });

  const createNewChat = async () => {
    const profile = selectedProfile();
    if (!profile || actionBusy()) return;
    actionBusy.set(true);
    actionError.set("");
    try {
      const sel = selection();
      const piId = sel.providerInstanceId || profile.providerInstances[0]?.providerInstanceId || "";
      const snap = await ThreadHost.createConversation({
        workspaceId: "",
        profileId: profile.profileId,
        sessionId: "",
        parentConversationId: "",
        pullRequestId: "",
        kind: "general",
        title: "New general chat",
        providerInstanceId: piId,
      }
      );
      if (disposed) return;
      batch(() => {
        activeConversationId.set(snap.summary.conversationId);
        activeSnapshot.set(snap);
        const hasActive = snap.attempts.some((a) =>
          ["dispatching", "running", "waiting_for_input", "cancelling"].includes(a.status),
        );
        if (!hasActive || stream.stepsFor(snap.summary.conversationId).length === 0) {
          stream.hydrateFromSnapshot(snap.summary.conversationId, snap.liveTraceJson, hasActive);
        }
        draft.set("");
        stream.clearConversation(snap.summary.conversationId);
      });
      await refreshList(profile.profileId, snap.summary.conversationId);
    } catch (error) {
      if (!disposed) actionError.set(String(error));
    } finally {
      if (!disposed) actionBusy.set(false);
    }
  };

  const deleting = signal<ConversationSummaryDto>();
  effect(() => {
    if (!deleting()) return;
    return registerShortcutScope({
      id: "delete-general-chat",
      shortcuts: () => ({ left: [], right: [{ key: "esc", label: "Cancel" }] }),
    });
  });
  const deleteChat = async (conversationId: string) => {
    const profile = selectedProfile();
    if (!profile || !conversationId || actionBusy()) return;
    actionBusy.set(true);
    actionError.set("");
    try {
      await ThreadHost.deleteGeneralChat({
        profileId: profile.profileId,
        conversationId,
      });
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
      const updated = await ThreadHost.renameConversation({
        workspaceId: "",
        profileId: profile.profileId,
        conversationId: snap.summary.conversationId,
        title: nextTitle,
      }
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
    const compacting = text === "/compact";
    const anchors = compacting ? [] : draftAnchorsByKey()[anchorKey] ?? [];
    const anchorsJson = JSON.stringify(anchors);
    actionBusy.set(true);
    actionError.set("");
    if (!compacting) {
      draft.set("");
      draftAnchorsByKey.update((prev) => ({ ...prev, [anchorKey]: [] }));
    }
    stream.clearConversation(snap.summary.conversationId);
    try {
      const inst = profile.providerInstances.find((p) => p.providerInstanceId === piId);
      const opts = executionOptions() ?? defaultExecutionOptionsForInstance(inst);
      await ThreadHost.enqueueWork({
        commandId: nextCommandId("enqueue-general"),
        workspaceId: "",
        profileId: profile.profileId,
        conversationId: snap.summary.conversationId,
        providerInstanceId: piId,
        model: sel.model,
        effort: sel.effort,
        optionsJson: serializeTurnExecutionOptions({ ...opts, networkAccess: true }),
        prompt: text,
        targetRepos: [],
        anchorsJson,
        expectedRevision: snap.summary.revision,
      }
      );
      if (!disposed) {
        await loadSnapshot(profile.profileId, snap.summary.conversationId);
      }
    } catch (error) {
      if (!disposed) {
        if (!compacting) {
          draft.set(text);
          draftAnchorsByKey.update((prev) => ({ ...prev, [anchorKey]: anchors }));
        }
        actionError.set(String(error));
      }
    } finally {
      if (!disposed) actionBusy.set(false);
    }
  };

  const convActions = createConversationActions({
    scope: () => ({
      workspaceId: "",
      profileId: selectedProfile()?.profileId ?? "",
      conversationId: activeConversationId(),
    }),
    prefix: "general",
    onAfter: async (_action, { profileId, conversationId = "" }) => {
      if (profileId && conversationId && activeConversationId() === conversationId) {
        await loadSnapshot(profileId, conversationId);
      }
    },
    onError: (msg) => {
      if (!disposed) actionError.set(msg);
    },
    setBusy: (busy) => {
      if (!disposed) actionBusy.set(busy);
    },
    isCurrent: () => !disposed,
  });

  const loadEarlier = async () => {
    const profile = selectedProfile();
    const snap = activeSnapshot();
    if (!profile || !snap || snap.items.length === 0) return;
    const beforeSeq = snap.items[0]!.itemSeq;
    const earlier = await ThreadHost.getConversation({
      workspaceId: "",
      profileId: profile.profileId,
      conversationId: snap.summary.conversationId,
      limit: timelinePageSize,
      beforeItemSeq: beforeSeq,
    }
    );
    if (disposed || activeConversationId() !== snap.summary.conversationId) return;
    activeSnapshot.set({
      ...snap,
      items: [...earlier.items, ...snap.items],
    });
  };

  if (props.profiles.length === 0) {
    return { render: () => (
      <View class="flex-1 items-center justify-center gap-3 p-6">
        <Text class="text-[14px] font-medium text-dev-foreground">No profiles configured</Text>
        <Text class="text-[12.5px] text-dev-muted">
          Create a profile and connect a provider to start a General Chat.
        </Text>
        <Button
          class="rounded-md bg-dev-link/10 px-3 py-1.5 hover:bg-dev-link/16"
          onPress={props.onOpenProfiles}
        >
          <Text class="text-[12.5px] font-medium text-dev-foreground">Open Profiles &amp; Providers</Text>
        </Button>
      </View>
    )};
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
      itemShortcutLabels: { n: "New chat" },
      canItemAction: { n: () => !actionBusy() },
      itemActions: { n: () => { if (!actionBusy()) void createNewChat(); } },
    });
  });

  const sidebar: SidebarSlot = {
    pane: () => "sidebar",
    create: () => { if (!actionBusy()) void createNewChat(); },
    render: () => (
      <>
        <View class="gap-2 px-2 pb-1">
          <View class="flex-row items-center justify-between gap-2">
            <Text class="text-[11px] font-semibold uppercase tracking-wide text-dev-muted">
              Profile
            </Text>
            <Button
              accessibilityLabel="New General Chat"
              class="rounded-full bg-dev-row px-2.5 py-1 hover:bg-dev-row-selected"
              disabled={actionBusy()}
              onPress={() => void createNewChat()}
            >
              <Text class="text-[12px] font-medium text-dev-link">+ New Chat</Text>
            </Button>
          </View>
          <View class="flex-row flex-wrap gap-1">
            {() => props.profiles.map((profile) => {
              const isSelected = selectedProfileId() === profile.profileId;
              return (
                <Button
                  class={`rounded-md px-2 py-1 ${
                    isSelected
                      ? "bg-dev-link/10"
                      : "bg-dev-card hover:bg-dev-hover"
                  }`}
                  onPress={() => {
                    if (selectedProfileId() !== profile.profileId) {
                      actionError.set("");
                      selectedProfileId.set(profile.profileId);
                    }
                  }}
                >
                  <Text class={`text-[12px] ${isSelected ? "font-medium text-dev-foreground" : "text-dev-muted"}`}>
                    {profile.name}
                  </Text>
                </Button>
              );
            })}
          </View>
          <Input
            ref={(node) => { filterInput = node; }}
            accessibilityLabel="Filter general chats"
            class="h-[30px] rounded-[9px] bg-dev-row px-2.5 text-[12px] text-dev-foreground placeholder:text-dev-subtle"
            placeholder="Filter chats…"
            value={filterQuery()}
            onChange={(e) => filterQuery.set(e.value)}
          />
        </View>

        <View
          ref={(node) => { sidebarContainerRef = node; }}
          focusable
          class="min-h-0 flex-1 border border-transparent"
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
                      ? "border-dev-cursor bg-dev-cursor-fill"
                      : selected
                        ? "border-transparent bg-dev-link/10"
                        : "border-transparent hover:bg-dev-hover"
                  }`}
                >
                  <Button
                    class="min-w-0 flex-1 flex-row items-center gap-2 text-left"
                    onPress={() => {
                      actionError.set("");
                      isRenaming.set(false);
                      props.onChoose();
                      activeConversationId.set(chat.conversationId);
                      void loadSnapshot(chat.profileId || selectedProfileId(), chat.conversationId);
                    }}
                  >
                    {dotColor ? (
                      <StatusDot color={dotColor} />
                    ) : (
                      <Icon name="chat" color={token("dev-caption")} size={13} />
                    )}
                    <Text
                      class={`min-w-0 flex-1 truncate text-[12.5px] ${
                        selected ? "font-medium text-dev-foreground" : "text-dev-secondary"
                      }`}
                    >
                      {chat.title || "New general chat"}{hasBackgroundWork(chat) ? " · Background" : ""}
                    </Text>
                  </Button>
                  <Button
                    accessibilityLabel={`Delete ${chat.title || "New general chat"}`}
                    class="shrink-0 rounded px-1.5 py-0.5 hover:bg-dev-hover"
                    disabled={actionBusy()}
                    onPress={() => deleting.set(chat)}
                  >
                    <Text class="text-[11px] text-dev-caption">Delete</Text>
                  </Button>
                </View>
              );
            })}
            {!loadingList() && filteredChats().length === 0 && (
              <Text class="px-2 py-4 text-[12px] text-dev-caption">
                No general chats in this profile yet.
              </Text>
            )}
          </View>
        </Scroll>
        </View>
      </>
    ),
  };
  return { sidebar, render: () => (
      <View class="min-h-0 min-w-0 flex-1">
        {deleting() && <Dialog accessibilityLabel="Delete general chat confirmation" class="absolute inset-0 items-center justify-center"
          backdropClass="bg-[#00000099]" onOpenChange={({ open }) => { if (!open) deleting.set(undefined); }}>
          <View class="w-[380px] gap-3 rounded-xl border border-dev-divider bg-dev-card p-4">
            <Text class="text-sm font-semibold text-dev-body">Permanently delete “{deleting()!.title || "New general chat"}”?</Text>
            <Text class="text-xs text-dev-caption">This removes the entire conversation and cannot be undone.</Text>
            <View class="flex-row justify-end gap-3">
              <Button accessibilityLabel="Cancel chat deletion" onPress={() => deleting.set(undefined)}><Text class="text-dev-body">Cancel</Text></Button>
              <Button accessibilityLabel="Permanently delete chat" disabled={actionBusy()} onPress={() => {
                const id = deleting()!.conversationId;
                deleting.set(undefined);
                void deleteChat(id);
              }}><Text class="text-dev-error">Delete permanently</Text></Button>
            </View>
          </View>
        </Dialog>}
        <View class="shrink-0 flex-row flex-wrap items-center justify-between gap-2 border-b border-dev-divider bg-dev-canvas px-4 py-2">
          <View class="min-w-0 flex-1 flex-row items-center gap-2">
            {activeSnapshot() && isRenaming() ? (
              <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
                <Input
                  accessibilityLabel="Rename general chat"
                  class="h-7 min-w-[180px] max-w-[360px] flex-1 rounded-md border border-dev-link/35 bg-dev-panel px-2 text-[13px] text-dev-foreground"
                  value={renamingTitle()}
                  onChange={(e) => renamingTitle.set(e.value)}
                  onSubmit={() => void commitRename()}
                />
                <Button
                  accessibilityLabel="Save chat name"
                  class="rounded-md bg-dev-link/10 px-2 py-1 hover:bg-dev-link/16"
                  disabled={actionBusy()}
                  onPress={() => void commitRename()}
                >
                  <Text class="text-[11.5px] font-medium text-dev-foreground">Save</Text>
                </Button>
                <Button
                  accessibilityLabel="Cancel rename"
                  class="rounded-md bg-dev-hover px-2 py-1 hover:bg-dev-hover"
                  onPress={() => isRenaming.set(false)}
                >
                  <Text class="text-[11.5px] text-dev-muted">Cancel</Text>
                </Button>
              </View>
            ) : (
              <View class="min-w-0 flex-row items-center gap-2">
                <Text class="truncate text-[13.5px] font-medium text-dev-foreground">
                  {activeSnapshot()?.summary.title || "General Chats"}
                </Text>
                {activeSnapshot() && (
                  <Button
                    accessibilityLabel="Rename chat"
                    class="shrink-0 rounded px-1.5 py-0.5 hover:bg-dev-hover"
                    disabled={actionBusy()}
                    onPress={() => {
                      renamingTitle.set(activeSnapshot()?.summary.title || "New general chat");
                      isRenaming.set(true);
                    }}
                  >
                    <Text class="text-[11px] text-dev-muted">Rename</Text>
                  </Button>
                )}
                {selectedProfile() && (
                  <Text class="rounded bg-dev-card px-1.5 py-0.5 text-[11px] text-dev-link">
                    {selectedProfile()!.name}
                  </Text>
                )}
              </View>
            )}
          </View>
          <View
            accessibilityLabel="Host access (unsandboxed)"
            class="flex-row items-center gap-1.5 rounded-md border border-dev-caution/35 bg-dev-caution/10 px-2 py-0.5"
          >
            <StatusDot color={token("dev-caution")} />
            <Text class="text-[11px] font-medium text-dev-caution">
              Host access (unsandboxed)
            </Text>
          </View>
        </View>

        {activeSnapshot() ? (
          <WorkspaceConversation
            unreadAttemptId={props.unreadAttempt(activeSnapshot()!.summary.conversationId)}
            onResultSeen={(attemptId) => props.onResultSeen(activeSnapshot()!.summary.conversationId, attemptId)}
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
            liveSteps={stream.stepsFor(activeSnapshot()?.summary.conversationId ?? "")}
            actionBusy={actionBusy()}
            actionError={actionError()}
            onDraft={(value) => draft.set(value)}
            onSubmit={(text) => void submitPrompt(text)}
            onCompact={() => void submitPrompt("/compact")}
            onSelectionChange={(next) => selection.set(next)}
            onStopBackgroundWork={(owner) => void convActions.stopBackgroundWork(owner)}
            onCancelAttempt={(attemptId) => void convActions.cancelAttempt(attemptId)}
            onCancelQueuedWork={(requestId) => void convActions.cancelQueuedWork(requestId)}
            onRetryRequest={(requestId) => void convActions.retryRequest(requestId)}
            onResolveUncertain={(attemptId, res) => void convActions.resolveUncertain(attemptId, res)}
            onAnswerRequest={(rrId, decision, answerJson) => void convActions.answerRequest(rrId, decision, answerJson)}
          />
        ) : (
          <View class="flex-1 items-center justify-center gap-3 p-6">
            {actionError() && (
              <Text class="text-[12.5px] text-dev-negative">{actionError()}</Text>
            )}
            <Text class="text-[14px] font-medium text-dev-foreground">General Chats</Text>
            <Text class="max-w-[420px] text-center text-[12.5px] text-dev-muted">
              Unsandboxed machine assistant scoped to a profile. Great for investigating system issues, scripts, or general notes with Wiki access.
            </Text>
            <Button
              class="rounded-md bg-dev-link/10 px-3 py-1.5 hover:bg-dev-link/16"
              disabled={actionBusy()}
              onPress={() => void createNewChat()}
            >
              <Text class="text-[12.5px] font-medium text-dev-foreground">New General Chat</Text>
            </Button>
          </View>
        )}
      </View>
  ) };
}
