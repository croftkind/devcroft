import { Notifications, Storage, cleanup, host, signal, type NotificationPermission } from "nsh";
import type { EventEnvelopeDto, InboxItemDto } from "devcroft-next/native";

export const NOTIFICATION_ID_PREFIX = "devcroft:inbox:";
const DELIVERY_STORAGE_KEY = "devcroft.notifications.delivery.v1";
const MAX_DELIVERED_IDS = 256;

type PersistedDeliveryState = {
  globalSeq: number;
  agentSeq: number;
  deliveredIds: string[];
};

export function notificationIdForItem(inboxItemId: string): string {
  return `${NOTIFICATION_ID_PREFIX}${inboxItemId}`;
}

export function parseNotificationItemId(notificationId: string): string | null {
  if (!notificationId.startsWith(NOTIFICATION_ID_PREFIX)) return null;
  const itemId = notificationId.slice(NOTIFICATION_ID_PREFIX.length);
  return itemId.length > 0 ? itemId : null;
}

export function buildSafeNotificationContent(
  item: InboxItemDto,
  workspaceName?: string,
): { title: string; body: string } {
  const ws = workspaceName?.trim() || "";
  const inWs = ws ? ` in ${ws}` : "";
  switch (item.sourceKind) {
    case "runtime_request": {
      const isQuestion = item.title.toLowerCase().includes("question");
      return isQuestion
        ? { title: "Agent question", body: `An agent is waiting for your answer${inWs}.` }
        : { title: "Approval required", body: `An agent needs your approval${inWs}.` };
    }
    case "delegation_blocker":
    case "child_blocker":
      return { title: "Agent blocked", body: `A task needs input${inWs}.` };
    case "delegation_failed":
      return { title: "Agent task failed", body: `A delegated run failed${inWs}.` };
    case "wake_limit_reached":
      return { title: "Agent paused", body: `An agent reached its wake limit${inWs}.` };
    case "uncertain_attempt":
      return { title: "Agent needs attention", body: `Check an uncertain run${inWs}.` };
    case "attempt_completion":
      return { title: "Agent completed", body: `A turn finished${inWs}.` };
    case "pull_request_update": {
      const lower = item.title.toLowerCase();
      if (lower.includes("merged")) {
        return { title: "Pull request merged", body: `A watched pull request was merged${inWs}.` };
      }
      if (lower.includes("approved")) {
        return { title: "Pull request approved", body: `A watched pull request was approved${inWs}.` };
      }
      if (lower.includes("changes requested")) {
        return { title: "Changes requested", body: `Changes were requested on a watched pull request${inWs}.` };
      }
      if (lower.includes("closed")) {
        return { title: "Pull request closed", body: `A watched pull request was closed${inWs}.` };
      }
      if (lower.includes("reopened")) {
        return { title: "Pull request reopened", body: `A watched pull request was reopened${inWs}.` };
      }
      if (lower.includes("ready for review")) {
        return { title: "Pull request ready", body: `A watched pull request is ready for review${inWs}.` };
      }
      if (lower.includes("review requested")) {
        return { title: "Review requested", body: `Your review was requested on a pull request${inWs}.` };
      }
      return { title: "Pull request updated", body: `A watched pull request has new activity${inWs}.` };
    }
    default:
      return { title: "Devcroft Inbox", body: `New notification${inWs}.` };
  }
}

function parsePersistedState(raw: string | null): PersistedDeliveryState {
  if (!raw) return { globalSeq: 0, agentSeq: 0, deliveredIds: [] };
  try {
    const parsed = JSON.parse(raw) as Partial<PersistedDeliveryState>;
    const globalSeq = typeof parsed.globalSeq === "number" && Number.isFinite(parsed.globalSeq) ? parsed.globalSeq : 0;
    const agentSeq = typeof parsed.agentSeq === "number" && Number.isFinite(parsed.agentSeq) ? parsed.agentSeq : 0;
    const deliveredIds = Array.isArray(parsed.deliveredIds)
      ? parsed.deliveredIds.filter((id): id is string => typeof id === "string" && id.length > 0).slice(-MAX_DELIVERED_IDS)
      : [];
    return { globalSeq, agentSeq, deliveredIds };
  } catch {
    return { globalSeq: 0, agentSeq: 0, deliveredIds: [] };
  }
}

export function createNotificationCenter(options: {
  workspaceName: (workspaceId: string) => string | undefined;
  onPressItem: (inboxItemId: string) => void;
}) {
  const permission = signal<NotificationPermission>("default");
  const lastError = signal("");
  let disposed = false;

  const state: PersistedDeliveryState = { globalSeq: 0, agentSeq: 0, deliveredIds: [] };
  const deliveredSet = new Set<string>();

  const persist = () => {
    const payload: PersistedDeliveryState = {
      globalSeq: state.globalSeq,
      agentSeq: state.agentSeq,
      deliveredIds: state.deliveredIds.slice(-MAX_DELIVERED_IDS),
    };
    void Storage.setItem(DELIVERY_STORAGE_KEY, JSON.stringify(payload)).catch(() => {});
  };

  const rememberId = (inboxItemId: string) => {
    if (!inboxItemId || deliveredSet.has(inboxItemId)) return false;
    deliveredSet.add(inboxItemId);
    state.deliveredIds.push(inboxItemId);
    while (state.deliveredIds.length > MAX_DELIVERED_IDS) {
      const evicted = state.deliveredIds.shift();
      if (evicted) deliveredSet.delete(evicted);
    }
    return true;
  };

  const ready = Storage.getItem(DELIVERY_STORAGE_KEY)
    .then((raw) => {
      if (disposed) return;
      const loaded = parsePersistedState(raw);
      state.globalSeq = Math.max(state.globalSeq, loaded.globalSeq);
      state.agentSeq = Math.max(state.agentSeq, loaded.agentSeq);
      for (const id of loaded.deliveredIds) rememberId(id);
    })
    .catch(() => {});

  const refreshPermission = async (): Promise<NotificationPermission> => {
    try {
      const next = await Notifications.permission();
      if (!disposed) {
        permission.set(next);
        lastError.set("");
      }
      return next;
    } catch {
      if (!disposed) permission.set("unavailable");
      return "unavailable";
    }
  };

  const requestPermission = async (): Promise<NotificationPermission> => {
    try {
      const next = await Notifications.requestPermission();
      if (!disposed) {
        permission.set(next);
        lastError.set("");
      }
      return next;
    } catch (err) {
      if (!disposed) {
        permission.set("unavailable");
        lastError.set(err instanceof Error ? err.message : String(err));
      }
      return "unavailable";
    }
  };

  const closeItem = (inboxItemId: string) => {
    if (!inboxItemId) return;
    void Notifications.close(notificationIdForItem(inboxItemId)).catch(() => {});
  };

  const recordSnapshot = (globalNotifications: boolean, highWaterSeq: number, items: InboxItemDto[]) => {
    void ready.then(() => {
      if (disposed) return;
      let changed = false;
      if (globalNotifications) {
        if (highWaterSeq > state.globalSeq) {
          state.globalSeq = highWaterSeq;
          changed = true;
        }
      } else if (highWaterSeq > state.agentSeq) {
        state.agentSeq = highWaterSeq;
        changed = true;
      }
      for (const item of items) {
        if (rememberId(item.inboxItemId)) changed = true;
      }
      if (changed) persist();
    });
  };

  const handleLiveItem = (globalNotifications: boolean, event: EventEnvelopeDto, item: InboxItemDto) => {
    void ready.then(async () => {
      if (disposed) return;
      const prevSeq = globalNotifications ? state.globalSeq : state.agentSeq;
      if (item.resolvedAtMs > 0 || item.readAtMs > 0) {
        closeItem(item.inboxItemId);
        let changed = rememberId(item.inboxItemId);
        if (event.seq > prevSeq) {
          if (globalNotifications) state.globalSeq = event.seq;
          else state.agentSeq = event.seq;
          changed = true;
        }
        if (changed) persist();
        return;
      }

      if (event.kind !== "inbox_item_upserted" && event.kind !== "inbox_item_updated") return;
      if (event.seq <= prevSeq || deliveredSet.has(item.inboxItemId)) return;

      if (globalNotifications) state.globalSeq = event.seq;
      else state.agentSeq = event.seq;
      rememberId(item.inboxItemId);
      persist();

      const currentPermission = await refreshPermission();
      if (disposed || currentPermission === "denied" || currentPermission === "unavailable") return;

      const { title, body } = buildSafeNotificationContent(item, options.workspaceName(item.workspaceId));
      try {
        await Notifications.show({
          id: notificationIdForItem(item.inboxItemId),
          title,
          body,
        });
      } catch (err) {
        if (!disposed) lastError.set(err instanceof Error ? err.message : String(err));
      }
    });
  };

  let stopPress: (() => void) | undefined;
  let stopHostPress: (() => void) | undefined;
  const handlePress = (id: string) => {
    if (disposed) return;
    const itemId = parseNotificationItemId(id);
    if (itemId) options.onPressItem(itemId);
  };
  try {
    stopPress = Notifications.on("press", ({ id }) => handlePress(id));
  } catch {
    permission.set("unavailable");
  }
  try {
    stopHostPress = host.on("devcroft:notification_press", (payload: unknown) => {
      if (payload && typeof payload === "object" && typeof (payload as { id?: unknown }).id === "string") {
        handlePress((payload as { id: string }).id);
      }
    });
  } catch {}

  void refreshPermission();

  cleanup(() => {
    disposed = true;
    stopPress?.();
    stopHostPress?.();
  });

  return {
    permission,
    lastError,
    refreshPermission,
    requestPermission,
    recordSnapshot,
    handleLiveItem,
    closeItem,
  };
}

export type NotificationCenter = ReturnType<typeof createNotificationCenter>;
