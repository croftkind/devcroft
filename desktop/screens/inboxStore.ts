import { batch, cleanup, host, signal } from "nsh";
import {
  InboxHost,
  type AgentSessionsDto,
  type EventEnvelopeDto,
  type EventSubscription,
  type InboxCursorDto,
  type InboxItemDto,
} from "devcroft/native";

const errorMessage = (error: unknown) => error instanceof Error ? error.message : String(error);

interface InboxEventItem {
  inbox_item_id: string;
  workspace_id: string;
  session_id: string;
  conversation_id: string;
  source_kind: string;
  source_id: string;
  severity: string;
  title: string;
  body: string;
  read_at_ms: number;
  resolved_at_ms: number;
  created_at_ms: number;
  updated_at_ms: number;
}

export interface InboxStoreOptions {
  onSnapshot?: (highWaterSeq: number, items: InboxItemDto[]) => void;
  onLiveItem?: (event: EventEnvelopeDto, item: InboxItemDto) => void;
  onItemRead?: (inboxItemId: string) => void;
}

export function createInboxStore(globalNotifications: boolean, options: InboxStoreOptions = {}) {
  const items = signal<InboxItemDto[]>([]);
  const unreadCount = signal(0);
  const nextPage = signal<InboxCursorDto | undefined>(undefined);
  const loading = signal(true);
  const loadingOlder = signal(false);
  const error = signal("");
  const agentError = signal("");
  const agents = signal<AgentSessionsDto>({ sessions: [], attention: [] });
  let subscription: EventSubscription | undefined;
  let retry: ReturnType<typeof setTimeout> | undefined;
  let agentsTimer: ReturnType<typeof setTimeout> | undefined;
  let agentsRequest = 0;
  let generation = 0;
  let lastSeq = 0;
  let disposed = false;

  const stop = () => {
    ++generation;
    if (retry !== undefined) clearTimeout(retry);
    retry = undefined;
    if (agentsTimer !== undefined) clearTimeout(agentsTimer);
    agentsTimer = undefined;
    if (subscription && typeof subscription.close === "function") subscription.close();
    subscription = undefined;
    loadingOlder.set(false);
  };

  const completions = signal<ReadonlyMap<string, InboxItemDto>>(new Map());
  function recordCompletion(item: InboxItemDto) {
    if (!item.conversationId || item.sourceKind !== "attempt_completion") return;
    completions.update((previous) => {
      const current = previous.get(item.conversationId);
      if (current && (current.createdAtMs > item.createdAtMs ||
        (current.createdAtMs === item.createdAtMs && current.inboxItemId > item.inboxItemId) ||
        (current.inboxItemId === item.inboxItemId && current.updatedAtMs > item.updatedAtMs))) return previous;
      return new Map(previous).set(item.conversationId, item);
    });
  }

  const merge = (incoming: InboxItemDto[], preferIncoming: boolean) => {
    items.update((previous) => {
      const byId = new Map(previous.map((item) => [item.inboxItemId, item]));
      for (const item of incoming) {
        const old = byId.get(item.inboxItemId);
        if (!old || (preferIncoming && !(old.updatedAtMs > item.updatedAtMs))) byId.set(item.inboxItemId, item);
      }
      return [...byId.values()].sort((a, b) => b.createdAtMs - a.createdAtMs
        || (a.inboxItemId < b.inboxItemId ? 1 : a.inboxItemId > b.inboxItemId ? -1 : 0));
    });
  };

  const reconnect = (message: string) => {
    stop();
    batch(() => {
      error.set(message);
      loading.set(false);
    });
    retry = setTimeout(() => void refresh(), 1000);
  };

  const refreshAgents = () => {
    if (globalNotifications || agentsTimer !== undefined) return;
    const current = generation;
    agentsTimer = setTimeout(async () => {
      agentsTimer = undefined;
      const request = ++agentsRequest;
      try {
        const snapshot = await InboxHost.listAgentSessions();
        if (current === generation && request === agentsRequest) {
          batch(() => {
            agents.set(snapshot);
            agentError.set("");
          });
        }
      } catch (err) {
        if (current === generation && request === agentsRequest) agentError.set(errorMessage(err));
      }
    }, 25);
  };

  let suppressAlert: (item: InboxItemDto) => boolean = () => false;
  const setAlertFilter = (filter: typeof suppressAlert) => { suppressAlert = filter; };
  const expectedScope = globalNotifications ? "global-inbox" : "inbox";
  const apply = (event: EventEnvelopeDto) => {
    if (event.scope !== expectedScope) return;
    if (event.kind === "agent_sessions_changed") {
      refreshAgents();
      return;
    }
    if (event.resnapshotRequired) {
      void refresh();
      return;
    }
    if (event.seq <= lastSeq) return;
    if (!["inbox_item_upserted", "inbox_item_updated", "inbox_item_resolved"].includes(event.kind)) {
      void refresh();
      return;
    }

    const payload = JSON.parse(event.payloadJson) as { item?: InboxEventItem; unread_count?: number };
    if (!payload.item?.inbox_item_id || typeof payload.unread_count !== "number") {
      void refresh();
      return;
    }
    lastSeq = event.seq;
    const count = payload.unread_count;
    // Event JSON uses the protocol's snake_case fields. NSH exposes native DTOs in camelCase.
    const item: InboxItemDto = {
      inboxItemId: payload.item.inbox_item_id,
      workspaceId: payload.item.workspace_id,
      sessionId: payload.item.session_id,
      conversationId: payload.item.conversation_id,
      sourceKind: payload.item.source_kind,
      sourceId: payload.item.source_id,
      severity: payload.item.severity,
      title: payload.item.title,
      body: payload.item.body,
      readAtMs: payload.item.read_at_ms,
      resolvedAtMs: payload.item.resolved_at_ms,
      createdAtMs: payload.item.created_at_ms,
      updatedAtMs: payload.item.updated_at_ms,
    };
    if (item.sourceKind !== "attempt_completion") refreshAgents();
    batch(() => {
      unreadCount.set(count);
      recordCompletion(item);
      merge([item], true);
    });
    if (item.readAtMs || item.resolvedAtMs || !suppressAlert(item)) options.onLiveItem?.(event, item);
  };

  const refresh = async () => {
    if (disposed) return;
    stop();
    const current = generation;
    loading.set(true);
    try {
      const page = await InboxHost.list({ globalNotifications });
      if (current !== generation) return;
      lastSeq = page.highWaterSeq;
      batch(() => {
        items.set(page.items);
        completions.set(new Map((page.latestCompletions ?? []).map(item => [item.conversationId, item])));
        for (const item of page.items) recordCompletion(item);
        unreadCount.set(page.unreadCount);
        nextPage.set(page.nextPage ?? undefined);
        loading.set(false);
        error.set("");
      });
      options.onSnapshot?.(page.highWaterSeq, page.items);
      const stream = await InboxHost.subscribe({
        globalNotifications,
        afterSeq: lastSeq,
      }, (event) => {
          if (current !== generation) return;
          try {
            apply(event);
          } catch {
            void refresh();
          }
        }, (message) => {
          if (current === generation) reconnect(message);
        }
      );
      if (current === generation) {
        subscription = stream;
        refreshAgents();
      } else if (stream && typeof stream.close === "function") stream.close();
    } catch (err) {
      if (current === generation) reconnect(errorMessage(err));
    }
  };

  const loadOlder = async () => {
    const cursor = nextPage();
    if (!cursor || loading() || loadingOlder()) return;
    const current = generation;
    loadingOlder.set(true);
    try {
      const page = await InboxHost.list({ globalNotifications, before: cursor });
      if (current !== generation) return;
      batch(() => {
        merge(page.items, false);
        nextPage.set(page.nextPage ?? undefined);
        error.set("");
      });
    } catch (err) {
      if (current === generation) error.set(errorMessage(err));
    } finally {
      if (current === generation) loadingOlder.set(false);
    }
  };

  const markRead = async (item: InboxItemDto, read: boolean) => {
    const result = await InboxHost.markRead({ inboxItemId: item.inboxItemId, read });
    batch(() => {
      recordCompletion(result);
      merge([result], true);
    });
    if (read) options.onItemRead?.(item.inboxItemId);
    return result;
  };

  let stopHostInboxEvent: (() => void) | undefined;
  let stopHostInboxError: (() => void) | undefined;
  try {
    stopHostInboxEvent = host.on("devcroft:inbox_event", (payload: unknown) => {
      if (disposed || !payload || typeof payload !== "object") return;
      const event = payload as EventEnvelopeDto;

      try {
        apply(event);
      } catch {
        void refresh();
      }
    });
    stopHostInboxError = host.on("devcroft:inbox_error", (payload: unknown) => {
      if (disposed || !payload || typeof payload !== "object") return;
      const err = payload as { scope?: string; message?: string };
      if (err.scope && err.scope !== expectedScope) return;
      reconnect(err.message || "Inbox stream disconnected");
    });
  } catch {}

  cleanup(() => {
    disposed = true;
    stopHostInboxEvent?.();
    stopHostInboxError?.();
    stop();
  });
  return { setAlertFilter, items, completions, unreadCount, nextPage, loading, loadingOlder, error: () => error() || agentError(), agents, refresh, loadOlder, markRead };
}

export type InboxStore = ReturnType<typeof createInboxStore>;
