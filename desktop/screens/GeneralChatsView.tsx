import { Menu as DesktopMenu } from "nsh/desktop";
import { Menu, MenuItem, Select, confirmAlert, Button, Dialog, DialogSurface } from "../ui";
import { activityBuckets, sidebarRowBase, sidebarRowTone } from "./SidebarConversationRow";
import { SidebarSearch } from "./SidebarSearch";
import { hasBackgroundWork } from "./threadUiHelpers";
import { token, Scroll, View, batch, cleanup, computed, effect, signal, untracked, type InputRef, type ViewRef } from "nsh";
import { isPaneFocused, paneBorderStyle, registerPane } from "./navigation/paneRegistry";
import { registerShortcutScope, setActivePane } from "./navigation/navigationStore";
import { Text, Input } from "./fontScale";
import {
  ThreadHost,
  type ConversationSnapshotDto,
  type ConversationSummaryDto,
  type EventEnvelopeDto,
  type EventSubscription,
  type ProfileDto,
  type ProviderInstanceDto,
} from "devcroft/native";
import { nextCommandId, formatRelativeTime } from "./hostUtils";
import {
  TURN_END_EVENTS,
  CONVERSATION_LIFECYCLE_EVENTS,
  clearEnqueueReceipt,
  enqueueWithReceipt,
  QueuedMessageCancelled,
  createConversationActions,
  createStreamingBuffers,
  enqueueScopeKey,
  getOrCreateEnqueueReceipt,
  listenHostEvents,
  parseEventPayload,
  routeStreamEvent,
  payloadString,
  getConversationSnapshot,
} from "./conversationStream";
import { applyContextUpdate } from "./providerUsage";
import { duplicateAnchor, maxArtifactAnchors, serializeAnchors, type MessageAnchor } from "./artifactAnchors";
import { recordModelUse } from "./recentModels";
import { WorkspaceConversation } from "./WorkspaceConversation";
import {
  defaultExecutionOptionsForInstance,
  serializeTurnExecutionOptions,
  type ThreadModelSelection,
  type TurnExecutionOptions,
} from "./workspaceModels";
import { Icon, StatusDot, type SidebarSlot } from "./workspaceUI";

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
  visible: boolean;
  today: Date;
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
  const composing = signal(false);
  const focusRequest = signal(0);
  const activeSnapshot = signal<ConversationSnapshotDto | null>(null);
  effect(() => props.onVisibleConversation(props.visible ? activeSnapshot()?.summary.conversationId ?? "" : ""));
  cleanup(() => props.onVisibleConversation(""));
  const loadingList = signal(false);
  const actionBusy = signal(false);
  const actionError = signal("");
  let filterInput: InputRef | undefined;
  let sidebarContainerRef: ViewRef | undefined;
  const cursorChatId = signal("");
  const drafts = signal<Record<string, string>>({});
  const setDraft = (key: string, value: string) => drafts.update((prev) => ({ ...prev, [key]: value }));
  const renaming = signal<ConversationSummaryDto>();
  const titleHidden = signal(false);
  const startRequested = signal(false);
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
    return profile ? `${profile.profileId}:${convId}` : "";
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
      const snap = initial ?? await getConversationSnapshot({
        workspaceId: "",
        profileId,
        conversationId,
        limit: timelinePageSize,
        beforeItemSeq: 0,
      });
      if (disposed || snapGen !== gen || profileId !== selectedProfileId() || conversationId !== activeConversationId()) return;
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
      if (composing() && !preferredConversationId) return;
      const currentId = preferredConversationId ?? untracked(activeConversationId);
      const nextId = listed.some((c) => c.conversationId === currentId)
        ? currentId
        : (listed[0]?.conversationId ?? "");
      activeConversationId.set(nextId);
      if (nextId) {
        await loadSnapshot(profileId, nextId);
      } else {
        activeSnapshot.set(null);
        composing.set(true);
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

    if (routeStreamEvent(stream, event.kind, payload, activeId)) return;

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
      composing.set(false);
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
    snapGen++;
    composing.set(false);
    chats.set([]);
    activeSnapshot.set(null);
    executionOptions.set(undefined);
    cursorChatId.set("");
    stream.resetAll();
    if (!profileId) {
      activeConversationId.set("");
      return;
    }
    const profile = untracked(() => props.profiles.find((p) => p.profileId === profileId));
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

  const createNewChat = () => {
    if (!selectedProfile() || actionBusy()) return;
    snapGen++;
    batch(() => {
      composing.set(true);
      activeConversationId.set("");
      activeSnapshot.set(null);
      filterQuery.set("");
      cursorChatId.set("");
      actionError.set("");
      focusRequest.update((n) => n + 1);
    });
  };

  const deleting = signal<ConversationSummaryDto>();
  effect(() => {
    if (!props.visible || (!deleting() && !renaming())) return;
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
      const key = `${profile.profileId}:${conversationId}`;
      setDraft(key, "");
      draftAnchorsByKey.update((prev) => ({ ...prev, [key]: [] }));
      if (activeConversationId() === conversationId) renaming.set(undefined);
      const nextPreferred = activeConversationId() === conversationId ? "" : activeConversationId();
      await refreshList(profile.profileId, nextPreferred);
    } catch (error) {
      if (!disposed) actionError.set(String(error));
    } finally {
      if (!disposed) actionBusy.set(false);
    }
  };

  const confirmDeleteChat = async (chat: ConversationSummaryDto) => {
    if (actionBusy() || deleting()) return;
    const profileId = selectedProfileId();
    deleting.set(chat);
    try {
      const result = await confirmAlert({
        title: `Permanently delete “${chat.title || "New general chat"}”?`,
        description: "This removes the entire conversation and cannot be undone.",
        closeOnEscape: true,
        actions: [{ id: "cancel", label: "Cancel", role: "cancel" },
          { id: "delete", label: "Delete permanently", role: "destructive" }],
      });
      if (!disposed && result.action === "delete" && profileId === selectedProfileId()) {
        await deleteChat(chat.conversationId);
      }
    } catch (error) {
      if (!disposed) actionError.set(String(error));
    } finally {
      if (!disposed) deleting.set(undefined);
    }
  };

  const commitRename = async () => {
    const profile = selectedProfile();
    const snap = renaming();
    const nextTitle = renamingTitle().trim();
    if (!profile || !snap || !nextTitle || actionBusy()) {
      renaming.set(undefined);
      return;
    }
    if (nextTitle === snap.title) {
      renaming.set(undefined);
      return;
    }
    actionBusy.set(true);
    actionError.set("");
    try {
      const updated = await ThreadHost.renameConversation({
        workspaceId: "",
        profileId: profile.profileId,
        conversationId: snap.conversationId,
        title: nextTitle,
      }
      );
      if (disposed) return;
      batch(() => {
        renaming.set(undefined);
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
    let snap = activeSnapshot();
    if (!profile || (snap && snap.summary.conversationId !== activeConversationId()) || (!snap && !composing()) || (!text.trim() && !currentDraftAnchors().length) || actionBusy()) return;
    const sel = selection();
    const piId = sel.providerInstanceId || snap?.summary.providerInstanceId || profile.providerInstances[0]?.providerInstanceId || "";
    let anchorKey = currentAnchorKey();
    const compacting = text === "/compact";
    const anchors = compacting ? [] : draftAnchorsByKey()[anchorKey] ?? [];
    const anchorsJson = serializeAnchors(anchors);
    const inst = profile.providerInstances.find((p) => p.providerInstanceId === piId);
    const opts = executionOptions() ?? defaultExecutionOptionsForInstance(inst);
    const optionsJson = serializeTurnExecutionOptions({ ...opts, networkAccess: true });
    let scopeKey = "";
    const payloadKey = JSON.stringify([piId, sel, optionsJson, text, anchorsJson]);
    batch(() => {
      actionBusy.set(true);
      actionError.set("");
    });
    try {
      if (!snap) {
        const created = await ThreadHost.createConversation({
          workspaceId: "", profileId: profile.profileId, sessionId: "", parentConversationId: "",
          pullRequestId: "", kind: "general", title: "New general chat", providerInstanceId: piId,
        });
        if (disposed) return;
        snap = created;
        const previousKey = anchorKey;
        anchorKey = `${profile.profileId}:${created.summary.conversationId}`;
        batch(() => {
          if (!compacting) {
            setDraft(anchorKey, drafts()[previousKey] ?? text);
            setDraft(previousKey, "");
            draftAnchorsByKey.update(prev => ({ ...prev, [anchorKey]: prev[previousKey] ?? anchors, [previousKey]: [] }));
          }
          if (selectedProfileId() === profile.profileId && composing()) {
            composing.set(false);
            activeConversationId.set(created.summary.conversationId);
            activeSnapshot.set(created);
            chats.update((items) => [created.summary, ...items.filter((c) => c.conversationId !== created.summary.conversationId)]);
          }
        });
      }
      stream.clearConversation(snap.summary.conversationId);
      scopeKey = enqueueScopeKey("", profile.profileId, snap.summary.conversationId);
      const receipt = getOrCreateEnqueueReceipt(scopeKey, payloadKey, () => ({
        commandId: nextCommandId("enqueue-general"),
        expectedRevision: snap!.summary.revision,
      }));
      await enqueueWithReceipt(scopeKey, {
        commandId: receipt.commandId,
        workspaceId: "",
        profileId: profile.profileId,
        conversationId: snap.summary.conversationId,
        providerInstanceId: piId,
        model: sel.model,
        effort: sel.effort,
        optionsJson,
        prompt: text,
        targetRepos: [],
        anchorsJson,
        expectedRevision: receipt.expectedRevision ?? snap.summary.revision,
      });
      if (!compacting && !disposed) batch(() => {
        if (drafts()[anchorKey]?.trim() === text) setDraft(anchorKey, "");
        draftAnchorsByKey.update(prev => ({ ...prev, [anchorKey]: (prev[anchorKey] ?? []).filter(a => !anchors.includes(a)) }));
      });
      recordModelUse(inst, sel);
      if (!disposed && activeConversationId() === snap.summary.conversationId) {
        await loadSnapshot(profile.profileId, snap.summary.conversationId);
      }
    } catch (error) {
      const message = String(error);
      const revisionMismatch = /conversation revision mismatch: expected \d+, actual \d+/.test(message);
      if (snap && (error instanceof QueuedMessageCancelled || revisionMismatch)) {
        if (scopeKey && revisionMismatch) clearEnqueueReceipt(scopeKey, payloadKey);
        if (!disposed && activeConversationId() === snap.summary.conversationId) {
          await loadSnapshot(profile.profileId, snap.summary.conversationId);
        }
      }
      if (!disposed) actionError.set(message);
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
    const earlier = await getConversationSnapshot({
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

  const noProfiles = () => (
    <View class="flex-1 items-center justify-center gap-3 p-6">
      <Text class="text-sm font-medium text-dev-foreground">No profiles configured</Text>
      <Text class="text-(length:--text-ui) text-dev-muted">
        Create a profile and connect a provider to start a General Chat.
      </Text>
      <Button accessibilityLabel="Open Profiles and Providers" embedded
        class="rounded-md bg-dev-link/10 px-3 py-1.5 hover:bg-dev-link/16"
        onPress={props.onOpenProfiles}
      >
        <Text class="text-(length:--text-ui) font-medium text-dev-foreground">Open Profiles &amp; Providers</Text>
      </Button>
    </View>
  );

  effect(() => {
    if (!props.visible) return;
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
          composing.set(false);
          activeConversationId.set(target.conversationId);
          void loadSnapshot(selectedProfileId(), target.conversationId);
          setActivePane("center");
        }
      },
      focusFilter: () => {
        filterInput?.focus();
        return true;
      },
    });
  });

  const rename = (chat: ConversationSummaryDto) => {
    renamingTitle.set(chat.title || "New general chat");
    renaming.set(chat);
  };
  const groups = computed(() => {
    const buckets = activityBuckets<ConversationSummaryDto>(props.today);
    for (const chat of filteredChats()) {
      const time = chat.updatedAtMs || chat.createdAtMs || 0;
      buckets.find(({ since }) => time >= since)!.items.push(chat);
    }
    return buckets.filter(({ items }) => items.length);
  });
  const sidebar: SidebarSlot = {
    pane: () => "sidebar",
    create: () => { if (!actionBusy()) { props.onChoose(); createNewChat(); } },
    createDisabled: () => actionBusy() || !selectedProfile(),
    render: () => (
      <>
        <View class="gap-2 px-2 pb-2">
          <Select accessibilityLabel="Chat profile" align="start" disabled={actionBusy()}
            items={props.profiles.map((p) => ({ value: p.profileId, title: p.name }))}
            value={selectedProfileId()} onChange={({ value }) => {
              if (!value || value === selectedProfileId()) return;
              actionError.set("");
              filterQuery.set("");
              selectedProfileId.set(value);
            }}
            trigger={<View class="h-8 flex-row items-center gap-2 rounded-lg px-2 hover:bg-dev-row-hover">
              <Icon name="user" size={13} />
              <Text class="min-w-0 flex-1 line-clamp-1 text-(length:--text-ui) font-medium text-dev-foreground">{selectedProfile()?.name}</Text>
              <Icon name="chevron" size={11} />
            </View>} />
          <View class="flex-row">
            <SidebarSearch inputRef={(node) => { filterInput = node; }}
              label="Filter general chats" placeholder="Filter chats…" value={filterQuery()} onChange={filterQuery.set} />
          </View>
        </View>

        <View
          ref={(node) => { sidebarContainerRef = node; }}
          focusable
          class="min-h-0 flex-1 border border-transparent"
          style={paneBorderStyle("sidebar")}
          onFocusIn={() => setActivePane("sidebar")}
        >
          <Scroll fadingEdgeLength={12} class="min-h-0 flex-1" contentClass="p-2">
            <View class="gap-1">
              {() => groups().map(({ label, items }) => (
                <View class="gap-0.5">
                  <Text class="px-2 py-1 text-xs font-medium text-dev-muted">{label}</Text>
                  {items.map((chat) => {
                    const selected = activeConversationId() === chat.conversationId;
                    const isCursor = isPaneFocused("sidebar") && (cursorChatId() || activeConversationId()) === chat.conversationId;
                    const dotColor = statusDotColor(chat);
                    return (
                      <View
                        class={`${sidebarRowBase} flex-row items-center ${sidebarRowTone(selected, isCursor)}`}
                        onContextMenu={({ pagePosition }) => {
                          if (!actionBusy()) void DesktopMenu.popup([
                            { label: "Rename", onSelect: () => rename(chat) },
                            { label: "Delete", onSelect: () => void confirmDeleteChat(chat) },
                          ], pagePosition);
                        }}
                      >
                        <Button accessibilityLabel={chat.title || "New general chat"} selected={selected} embedded
                          class="min-w-0 flex-1 flex-row items-center gap-2 text-left"
                          onPress={() => {
                            actionError.set("");
                            renaming.set(undefined);
                            props.onChoose();
                            composing.set(false);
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
                            class={`min-w-0 flex-1 truncate text-(length:--text-ui) ${
                              selected ? "font-medium text-dev-foreground" : "text-dev-secondary"
                            }`}
                          >
                            {chat.title || "New general chat"}{hasBackgroundWork(chat) ? " · Background" : ""}
                          </Text>
                        </Button>
                        <Text class="font-mono text-(length:--text-meta) text-dev-caption">{formatRelativeTime(chat.updatedAtMs || chat.createdAtMs)}</Text>
                        <Menu align="end" trigger={<View role="button" accessibilityLabel={`Chat actions for ${chat.title}`}
                          class="h-6 w-6 items-center justify-center rounded-md hover:bg-dev-row-selected focus-visible:border-dev-focus">
                          <Icon name="more" size={13} />
                        </View>}>
                          <MenuItem accessibilityLabel="Rename chat" disabled={actionBusy()} onSelect={() => rename(chat)}>
                            <Text class="text-xs text-dev-body">Rename</Text>
                          </MenuItem>
                          <MenuItem accessibilityLabel={`Delete ${chat.title}`} disabled={actionBusy()} onSelect={() => void confirmDeleteChat(chat)}>
                            <Text class="text-xs text-dev-negative">Delete</Text>
                          </MenuItem>
                        </Menu>
                      </View>
                    );
                  })}
                </View>
              ))}
              {!loadingList() && filteredChats().length === 0 && (
                <Text class="px-2 py-4 text-xs text-dev-caption">
                  {filterQuery().trim() ? "No matching chats." : "No general chats in this profile yet."}
                </Text>
              )}
            </View>
          </Scroll>
        </View>
      </>
    ),
  };
  const hostNotice = () => (
    <View class="flex-row items-center justify-center gap-1.5 py-1">
      <StatusDot color={token("dev-caution")} />
      <Text class="text-xs font-medium text-dev-caution">Host access (unsandboxed)</Text>
      <Text class="text-xs text-dev-caption">· {selectedProfile()?.name}</Text>
    </View>
  );
  return { sidebar, selectedProfileId, selection, header: {
    scrolledTitle: () => titleHidden() ? activeSnapshot()?.summary.title : undefined,
    scrollToTop: () => startRequested.set(true),
  }, render: () => !selectedProfile() ? noProfiles() : (
      <View class="min-h-0 min-w-0 flex-1">
        {props.visible && renaming() && (
          <Dialog accessibilityLabel="Rename chat dialog" class="absolute inset-0 items-center justify-center"
            onOpenChange={({ open }) => { if (!open) renaming.set(undefined); }}>
            <DialogSurface class="w-[420px] flex-row items-center gap-2 p-4">
              <Input
                autoFocus accessibilityLabel="Rename general chat"
                class="h-7 min-w-[180px] max-w-[360px] flex-1 rounded-md border border-dev-link/35 bg-dev-panel px-2 text-(length:--text-ui) text-dev-foreground"
                value={renamingTitle()}
                onChange={(e) => renamingTitle.set(e.value)}
                onSubmit={() => void commitRename()}
              />
              <Button embedded
                accessibilityLabel="Save chat name"
                class="rounded-md bg-dev-link/10 px-2 py-1 hover:bg-dev-link/16"
                disabled={actionBusy()}
                onPress={() => void commitRename()}
              >
                <Text class="text-xs font-medium text-dev-foreground">Save</Text>
              </Button>
              <Button embedded
                accessibilityLabel="Cancel rename"
                class="rounded-md bg-dev-hover px-2 py-1 hover:bg-dev-glass-hover"
                onPress={() => renaming.set(undefined)}
              >
                <Text class="text-xs text-dev-muted">Cancel</Text>
              </Button>
            </DialogSurface>
          </Dialog>
        )}
        {activeSnapshot() || composing() ? (
          <WorkspaceConversation
            inactive={!props.visible}
            draftKind="general"
            composerFocusRequest={focusRequest()}
            composerActions={hostNotice()}
            timelineHeader={<View class="py-4">
              <Text class="text-lg font-semibold text-dev-foreground">{activeSnapshot()?.summary.title || "New Chat"}</Text>
            </View>}
            startRequested={startRequested()}
            onStartHandled={() => startRequested.set(false)}
            onTimelineHeaderHiddenChange={titleHidden.set}
            unreadAttemptId={props.unreadAttempt(activeConversationId())}
            onResultSeen={(attemptId) => props.onResultSeen(activeConversationId(), attemptId)}
            snapshot={activeSnapshot() ?? undefined}
            workspaceId=""
            instances={selectedProfile()?.providerInstances ?? []}
            selection={selection()}
            executionOptions={executionOptions()}
            onExecutionOptionsChange={(next) => executionOptions.set(next)}
            draftIdentity={currentAnchorKey() + (composing() ? focusRequest() : "")}
            draft={drafts()[currentAnchorKey()] ?? ""}
            draftAnchors={currentDraftAnchors()}
            onRestoreDraft={(text, anchors) => {
              const key = currentAnchorKey();
              setDraft(key, text);
              draftAnchorsByKey.update(all => ({ ...all, [key]: anchors }));
            }}
            onAddDraftAnchor={(anchor) => {
              const key = currentAnchorKey();
              if (!key) return;
              draftAnchorsByKey.update((prev) => {
                const list = prev[key] ?? [];
                if (list.length >= maxArtifactAnchors) return prev;
                if (duplicateAnchor(list, anchor)) {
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
            onDraft={(value) => setDraft(currentAnchorKey(), value)}
            onSubmit={(text) => void submitPrompt(text)}
            onCompact={() => void submitPrompt("/compact")}
            onSelectionChange={(next) => selection.set(next)}
            onStopBackgroundWork={(owner) => void convActions.stopBackgroundWork(owner)}
            onCancelAttempt={(attemptId) => void convActions.cancelAttempt(attemptId)}
            onCancelQueuedWork={(requestId, priorAttempts) => convActions.cancelQueuedWork(requestId, priorAttempts)}
            onRetryRequest={(requestId) => void convActions.retryRequest(requestId)}
            onResolveUncertain={(attemptId, res) => void convActions.resolveUncertain(attemptId, res)}
            onAnswerRequest={(rrId, decision, answerJson) => void convActions.answerRequest(rrId, decision, answerJson)}
          />
        ) : (
          <View class="flex-1 items-center justify-center gap-3 p-6">
            {actionError() && (
              <Text class="text-(length:--text-ui) text-dev-negative">{actionError()}</Text>
            )}
            {loadingList() && <Text class="text-xs text-dev-muted">Opening chats…</Text>}
          </View>
        )}
      </View>
  ) };
}
