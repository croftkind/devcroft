import { batch, cleanup, signal } from "nsh";
import { InboxHost, type AgentSessionsDto, type EventEnvelopeDto, type EventSubscription, type InboxCursorDto, type InboxItemDto } from "devcroft-next/native";
import { nextCommandId } from "./hostUtils";

const errorMessage = (error: unknown) => error instanceof Error ? error.message : String(error);

export function createInboxStore(globalNotifications: boolean) {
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
    subscription?.close();
    subscription = undefined;
    loadingOlder.set(false);
  };

  const merge = (incoming: InboxItemDto[], preferIncoming: boolean) => {
    items.update((previous) => {
      const byId = new Map(previous.map((item) => [item.inboxItemId, item]));
      for (const item of incoming) {
        if (preferIncoming || !byId.has(item.inboxItemId)) byId.set(item.inboxItemId, item);
      }
      return [...byId.values()].sort((a, b) => b.createdAtMs - a.createdAtMs
        || (a.inboxItemId < b.inboxItemId ? 1 : a.inboxItemId > b.inboxItemId ? -1 : 0));
    });
  };

  const reconnect = (message: string) => {
    stop();
    error.set(message);
    loading.set(false);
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

  const apply = (event: EventEnvelopeDto) => {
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

    const payload = JSON.parse(event.payloadJson) as { item?: InboxItemDto; unreadCount?: number };
    if (!payload.item?.inboxItemId || typeof payload.unreadCount !== "number") {
      void refresh();
      return;
    }
    lastSeq = event.seq;
    const { item, unreadCount: count } = payload;
    if (item.sourceKind !== "attempt_completion") refreshAgents();
    batch(() => {
      unreadCount.set(count);
      merge([item], true);
    });
  };

  const refresh = async () => {
    if (disposed) return;
    stop();
    const current = generation;
    loading.set(true);
    try {
      const page = await InboxHost.list(globalNotifications);
      if (current !== generation) return;
      lastSeq = page.highWaterSeq;
      batch(() => {
        items.set(page.items);
        unreadCount.set(page.unreadCount);
        nextPage.set(page.nextPage ?? undefined);
        loading.set(false);
        error.set("");
      });
      const stream = await InboxHost.subscribe(
        globalNotifications,
        lastSeq,
        (event) => {
          if (current !== generation) return;
          try {
            apply(event);
          } catch {
            void refresh();
          }
        },
        (message) => {
          if (current === generation) reconnect(message);
        },
      );
      if (current === generation) {
        subscription = stream;
        refreshAgents();
      } else stream.close();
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
      const page = await InboxHost.list(globalNotifications, cursor);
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

  const markRead = (item: InboxItemDto, read: boolean) =>
    InboxHost.markRead(nextCommandId("inbox-read"), item.inboxItemId, read);

  cleanup(() => {
    disposed = true;
    stop();
  });
  return { items, unreadCount, nextPage, loading, loadingOlder, error: () => error() || agentError(), agents, refresh, loadOlder, markRead };
}

export type InboxStore = ReturnType<typeof createInboxStore>;
