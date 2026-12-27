import { token, Scroll, View, computed, effect, keymap, signal, windowSize, type ViewRef } from "nsh";
import { Text } from "./fontScale";
import { Button, Popover } from "nsh/base";
import { ThreadHost, type AgentSessionDto, type InboxItemDto } from "devcroft/native";
import { formatRelativeTime, nextCommandId } from "./hostUtils";
import type { InboxStore } from "./inboxStore";
import { registerShortcutScope, type StatusBarShortcut } from "./navigation/navigationStore";
import type { NotificationCenter } from "./notificationCenter";
import { Icon, Spinner, runningColor, glassPopupClass, glassStyle, popoverMacosProps } from "./workspaceUI";
import { popupMotionProps } from "../ui/motion";

const RUNNING_PREVIEW = 3;

function needsReview(item: InboxItemDto) {
  return item.sourceKind === "pull_request_update" && !item.readAtMs && !item.resolvedAtMs
    && (item.severity === "attention" || item.severity === "error");
}

type AttentionRow = {
  id: string;
  workspaceId: string;
  title: string;
  statusLabel: string;
  detail: string;
  critical: boolean;
  createdAtMs: number;
  target: InboxItemDto | AgentSessionDto;
};

type RunningRow = {
  id: string;
  workspaceId: string;
  title: string;
  statusLabel: string;
  createdAtMs: number;
  session: AgentSessionDto;
};

const actionClass = "h-[22px] shrink-0 flex-row items-center gap-1 rounded-[6px] px-2 hover:bg-dev-row-hover selected:bg-dev-row-selected focus-visible:bg-dev-row-hover";
const rowClass = "min-h-[46px] rounded-[10px] hover:bg-dev-row-hover";
const rowContentClass = "min-w-0 w-full flex-row items-center gap-2 rounded-[10px] px-2 py-1.5 focus-visible:bg-dev-row-hover";
const titleClass = "min-w-0 flex-1 line-clamp-1 text-[12.5px] font-medium leading-[17px]";
const detailClass = "text-[11px] leading-[15px] text-dev-caption";
const ageClass = "shrink-0 px-0.5 text-[10px] leading-[17px] text-dev-caption";
const hoverActionClass = "pointer-events-none absolute right-1.5 top-1.5 z-10 h-5 items-center justify-center rounded-md bg-dev-selected px-1.5 opacity-0 group-hover:pointer-events-auto group-hover:opacity-100 hover:bg-dev-hover focus-visible:pointer-events-auto focus-visible:opacity-100 focus-visible:bg-dev-hover";
const attentionKey = (row: AttentionRow) => row.id;
const runningKey = (row: RunningRow) => row.id;
const itemKey = (item: InboxItemDto) => item.inboxItemId;

const sessionStatuses: Record<string, string> = {
  dispatching: "Starting",
  running: "Running",
  background_running: "Running",
  cancelling: "Stopping",
};

function attentionStatusLabel(item: InboxItemDto): { label: string; critical: boolean } {
  switch (item.sourceKind) {
    case "pull_request_update":
      return { label: item.sourceId.includes(":changes_requested") ? "Changes requested" : "Review requested", critical: item.severity === "error" };
    case "runtime_request":
      return {
        label: "Needs input",
        critical: false,
      };
    case "uncertain_attempt":
      return { label: "Uncertain lock", critical: true };
    case "delegation_failed":
      return { label: "Run failed", critical: true };
    case "wake_limit_reached":
      return { label: "Wake limit paused", critical: false };
    case "delegation_blocker":
    case "child_blocker":
      return { label: "Blocked", critical: false };
    default:
      return { label: "Needs attention", critical: item.severity === "error" };
  }
}

export function WorkspaceInbox(props: {
  store: InboxStore;
  agentStore: InboxStore;
  currentWorkspaceId: () => string;
  notifications?: NotificationCenter;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  workspaceName: (id: string) => string;
  onOpenAgent: (target: InboxItemDto | AgentSessionDto) => Promise<void>;
  onStopAgent: (session: AgentSessionDto) => Promise<unknown>;
}) {
  const expanded = signal(false);
  const actionError = signal("");
  const busy = signal(false);

  const otherWorkspace = (id: string) => !id || id !== props.currentWorkspaceId();
  // A source can arrive from both the feed and an agent snapshot. A newer resolution wins.
  const merged = computed(() => {
    const bySource = new Map<string, InboxItemDto>();
    for (const item of [...props.agentStore.agents().attention, ...props.agentStore.items(), ...props.store.items()]) {
      const key = JSON.stringify([item.workspaceId, item.sourceKind, item.sourceId || item.inboxItemId]);
      const previous = bySource.get(key);
      if (!previous || !(previous.updatedAtMs > item.updatedAtMs)) bySource.set(key, item);
    }
    return [...bySource.values()].filter(item => !item.resolvedAtMs);
  });
  const requiresAction = (item: InboxItemDto) => needsReview(item) ||
    ["runtime_request", "uncertain_attempt", "delegation_failed", "wake_limit_reached", "delegation_blocker", "child_blocker"].includes(item.sourceKind);

  const requestKinds = signal(new Map<string, string>());
  const requestSnapshot = (item: InboxItemDto) =>
    ThreadHost.getConversation({
      workspaceId: item.workspaceId,
      profileId: "",
      conversationId: item.conversationId,
      limit: 1,
      beforeItemSeq: 0,
    });
  effect(() => {
    if (!props.open) return;
    let cancelled = false;
    const threads = new Map<string, InboxItemDto[]>();
    for (const item of merged()) {
      if (item.sourceKind !== "runtime_request") continue;
      const items = threads.get(item.conversationId) ?? [];
      items.push(item);
      threads.set(item.conversationId, items);
    }
    for (const items of threads.values()) {
      void requestSnapshot(items[0]).then(snapshot => {
        if (cancelled) return;
        const pending = new Map(snapshot.pendingRequests.filter(r => r.status === "pending").map(r => [r.runtimeRequestId, r.kind]));
        requestKinds.update(previous => {
          const kinds = new Map(previous);
          for (const item of items) kinds.set(item.inboxItemId, pending.get(item.sourceId) ?? "");
          return kinds;
        });
      }).catch(() => { /* Opening the full thread remains available. */ });
    }
    return () => { cancelled = true; };
  });

  const allAttention = computed<AttentionRow[]>(() => {
    const sessions = props.agentStore.agents().sessions;
    const attention = merged().filter(requiresAction);
    const rows: AttentionRow[] = attention.map((item) => {
      const { label, critical } = attentionStatusLabel(item);
      return {
        id: item.inboxItemId,
        workspaceId: item.workspaceId,
        title: item.title,
        statusLabel: requestKinds().get(item.inboxItemId) === "question" ? "Question waiting"
          : requestKinds().get(item.inboxItemId) === "permission" ? "Approval needed" : label,
        detail: item.body,
        critical,
        createdAtMs: item.createdAtMs,
        target: item,
      };
    });
    for (const session of sessions) {
      if (session.status !== "waiting_for_input") continue;
      if (attention.some((item) => item.sourceKind === "runtime_request"
        && item.workspaceId === session.workspaceId && item.conversationId === session.conversationId)) continue;
      rows.push({
        id: session.attemptId,
        workspaceId: session.workspaceId,
        title: session.title,
        statusLabel: "Needs input",
        detail: [session.model, session.lockedRepos.length ? `Lock: ${session.lockedRepos.join(", ")}` : ""].filter(Boolean).join(" · "),
        critical: false,
        createdAtMs: session.createdAtMs,
        target: session,
      });
    }
    const current = props.currentWorkspaceId();
    const priority = (row: AttentionRow) => {
      if (!("sourceKind" in row.target) || row.target.sourceKind === "runtime_request") return 0;
      return row.target.sourceKind === "pull_request_update" ? 2 : 1;
    };
    return rows.sort((a, b) => priority(a) - priority(b) || Number(b.critical) - Number(a.critical)
      || Number(b.workspaceId === current) - Number(a.workspaceId === current)
      || b.createdAtMs - a.createdAtMs);
  });

  const allRunning = computed<RunningRow[]>(() =>
    props.agentStore.agents().sessions
      .filter((session) => session.status !== "waiting_for_input")
      .map((session) => ({
        id: session.attemptId,
        workspaceId: session.workspaceId,
        title: session.title,
        statusLabel: sessionStatuses[session.status] ?? session.status,
        createdAtMs: session.createdAtMs,
        session,
      })),
  );

  const running = computed(() => expanded() ? allRunning() : allRunning().slice(0, RUNNING_PREVIEW));
  const now = signal(Date.now());
  effect(() => {
    if (!props.open || !running().length) return;
    now.set(Date.now());
    const timer = setInterval(() => now.set(Date.now()), 1000);
    return () => clearInterval(timer);
  });
  const elapsed = (start: number) => {
    const seconds = Math.max(0, Math.floor((now() - start) / 1000));
    if (seconds < 60) return `${seconds}s`;
    if (seconds < 3600) return `${Math.floor(seconds / 60)}m ${seconds % 60}s`;
    return `${Math.floor(seconds / 3600)}h ${Math.floor(seconds / 60) % 60}m`;
  };

  const updates = computed(() => merged()
    .filter(item => !requiresAction(item) && otherWorkspace(item.workspaceId))
    .sort((a, b) => Number(!!a.readAtMs) - Number(!!b.readAtMs)
      || Number(b.sourceKind === "attempt_completion") - Number(a.sourceKind === "attempt_completion")
      || b.createdAtMs - a.createdAtMs));
  const unread = computed(() => updates().filter((item) => !item.readAtMs));
  const olderStore = computed(() => props.store.nextPage() ? props.store : props.agentStore);
  const badge = computed(() => allAttention().filter(row => otherWorkspace(row.workspaceId)).length + unread().length);
  const summary = computed(() => `${allAttention().length} urgent · ${allRunning().length} running`);
  const messageIds = computed(() => [
    ...allAttention().map(attentionKey),
    ...running().map(runningKey),
    ...updates().map(itemKey),
  ]);
  const messageRefs = new Map<string, ViewRef>();
  const messageRef = (id: string) => (node: ViewRef | null) => {
    if (node) messageRefs.set(id, node);
    else messageRefs.delete(id);
  };
  const cursor = signal("");
  const focusMessage = (id: string) => {
    cursor.set(id);
    const node = messageRefs.get(id);
    node?.focus();
    node?.reveal({ vertical: "nearest", animated: false });
  };

  type SelectedRow =
    | { kind: "attention"; row: AttentionRow }
    | { kind: "running"; row: RunningRow }
    | { kind: "update"; item: InboxItemDto; completed: boolean };

  const selectedRow = computed<SelectedRow | null>(() => {
    const id = cursor();
    if (!id) return null;
    const urgent = allAttention().find((r) => r.id === id);
    if (urgent) return { kind: "attention", row: urgent };
    const active = running().find((r) => r.id === id);
    if (active) return { kind: "running", row: active };
    const item = updates().find((i) => itemKey(i) === id);
    return item ? { kind: "update", item, completed: item.sourceKind === "attempt_completion" } : null;
  });

  effect(() => {
    if (!props.open) return;
    expanded.set(false);
    cursor.set("");
    const move = (delta: number) => {
      const ids = messageIds();
      if (!ids.length || busy()) return;
      const index = Math.max(0, ids.indexOf(cursor()));
      focusMessage(ids[Math.max(0, Math.min(ids.length - 1, index + delta))]);
    };
    const openSelected = () => {
      const sel = selectedRow();
      if (!sel || busy()) return;
      if (sel.kind === "attention") void openAgentTarget(sel.row.target);
      else if (sel.kind === "running") void openAgentTarget(sel.row.session);
      else void (sel.completed ? openAgentTarget(sel.item) : selectUpdate(sel.item));
    };
    const toggleSelectedRead = () => {
      const sel = selectedRow();
      if (!sel || sel.kind !== "update" || busy()) return;
      const unread = !sel.item.readAtMs;
      void perform(() => (sel.completed ? props.agentStore : props.store).markRead(sel.item, unread));
    };
    const stopSelected = () => {
      const sel = selectedRow();
      if (!sel || sel.kind !== "running" || busy()) return;
      if (sel.row.session.status !== "running" && sel.row.session.status !== "dispatching") return;
      void perform(() => props.onStopAgent(sel.row.session));
    };
    const unbindKeys = keymap.bind({
      j: () => move(1),
      down: () => move(1),
      k: () => move(-1),
      up: () => move(-1),
      o: openSelected,
      r: toggleSelectedRead,
      "shift+r": () => { if (unread().length > 0 && !busy()) void markVisibleRead(); },
      x: stopSelected,
    }, { when: "notEditing", overFocused: true, repeat: true });
    // Let focused action buttons handle Return. Restore row activation if a live reorder lost native focus.
    const unbindEnter = keymap.bind({ enter: openSelected }, { when: "notEditing" });
    const unregScope = registerShortcutScope({
      id: "inbox-popover",
      shortcuts: () => {
        const left: StatusBarShortcut[] = [];
        if (messageIds().length > 0) left.push({ key: "j/k", label: "Move" });
        const sel = selectedRow();
        if (sel) {
          left.push({ key: "↵", label: "Open" });
          if (sel.kind === "update") {
            left.push({ key: "r", label: sel.item.readAtMs ? "Mark unread" : "Mark read" });
          } else if (sel.kind === "running" && (sel.row.session.status === "running" || sel.row.session.status === "dispatching")) {
            left.push({ key: "x", label: "Stop" });
          }
        }
        if (unread().length > 0) left.push({ key: "R", label: "Mark all read" });
        return { left, right: [{ key: "esc", label: "Close" }] };
      },
    });
    return () => {
      unbindKeys();
      unbindEnter();
      unregScope();
    };
  });
  effect(() => {
    if (!props.open || busy()) return;
    const ids = messageIds();
    if (!ids.length || ids.includes(cursor())) return;
    // Wait for the popover and its row refs to mount, including late inbox results.
    const frame = requestAnimationFrame(() => focusMessage(ids[0]));
    return () => cancelAnimationFrame(frame);
  });

  const combinedError = () => actionError() || props.store.error() || props.agentStore.error();
  const loading = () => props.store.loading() && props.agentStore.loading();

  const perform = async (action: () => Promise<unknown>) => {
    if (busy()) return;
    busy.set(true);
    actionError.set("");
    try {
      await action();
    } catch (err) {
      actionError.set(err instanceof Error ? err.message : String(err));
    } finally {
      busy.set(false);
    }
  };

  const answer = (target: AttentionRow["target"], decision: "allow" | "deny") => perform(async () => {
    if (!("sourceKind" in target) || target.sourceKind !== "runtime_request") return;
    try {
      const snapshot = await requestSnapshot(target);
      const request = snapshot.pendingRequests.find(r => r.runtimeRequestId === target.sourceId);
      if (request?.kind !== "permission" || request.status !== "pending") throw new Error("This permission is no longer pending.");
      await ThreadHost.answerRequest({
        workspaceId: target.workspaceId,
        profileId: target.workspaceId ? "" : snapshot.summary.profileId,
        runtimeRequestId: target.sourceId,
        decision,
        answerJson: "{}",
      });
    } finally {
      void props.agentStore.refresh();
    }
  });

  const openAgentTarget = (target: InboxItemDto | AgentSessionDto) => perform(async () => {
    await props.onOpenAgent(target);
    if ("inboxItemId" in target && !target.readAtMs && !["attempt_completion", "pull_request_update"].includes(target.sourceKind)) {
      await props.agentStore.markRead(target, true);
    }
    props.onOpenChange(false);
  });

  const selectUpdate = (item: InboxItemDto) => item.sourceKind === "pull_request_update"
    ? openAgentTarget(item)
    : perform(async () => {
        if (!item.readAtMs) await props.store.markRead(item, true);
      });

  const markVisibleRead = () => perform(async () => {
    for (const item of unread()) {
      await (item.sourceKind === "attempt_completion" ? props.agentStore : props.store).markRead(item, true);
    }
  });

  const workspaceLabel = (id: string) => id ? props.workspaceName(id) : "General Chat";
  const SectionHeader = (section: { label: string; count: number; countColor?: string; urgent?: boolean }) => (
    <View class="h-7 flex-row items-center gap-1.5 px-2">
      <Text class="text-[11px] font-medium text-dev-secondary">{section.label}</Text>
      <Text class="text-[10px] text-dev-link">·</Text>
      <Text class="font-mono text-[10.5px]" style={{ color: section.countColor ?? token("dev-caption") }}>{section.count}</Text>
      {section.urgent && (
        <>
          <View class="flex-1" />
          <Button accessibilityLabel="Open next" disabled={busy()} class={actionClass}
            onPress={() => void openAgentTarget(allAttention()[0].target)}>
            <Text class="text-[11px] text-dev-link">Open next</Text>
            <Icon name="right" size={10} color={token("dev-link")} />
          </Button>
        </>
      )}
    </View>
  );

  const UpdateRow = (rowProps: { item: InboxItemDto }) => {
    const item = () => rowProps.item;
    const completed = () => item().sourceKind === "attempt_completion";
    const unread = () => !item().readAtMs;
    const markRead = () => perform(() => (completed() ? props.agentStore : props.store).markRead(item(), unread()));
    const detail = () => [workspaceLabel(item().workspaceId), item().body].filter(Boolean).join(" · ");

    return (
      <View onFocusIn={() => cursor.set(itemKey(item()))} class={`group ${rowClass}`}>
        <Button ref={messageRef(itemKey(item()))}
          accessibilityLabel={completed() ? `Jump to thread: ${item().title}` : item().title}
          accessibilityHint={item().body || undefined}
          disabled={busy()} onPress={() => void (completed() ? openAgentTarget(item()) : selectUpdate(item()))}
          class={rowContentClass}>
          <View accessibilityElementsHidden class="h-5 w-5 shrink-0 items-center justify-center rounded-md bg-dev-row">
            <Icon name={completed() ? "check" : item().sourceKind.startsWith("pull_request") ? "branch" : "inbox"}
              size={11} color={token("dev-link")} />
          </View>
          <View class="min-w-0 flex-1 gap-0.5">
            <View class="min-w-0 flex-row items-center gap-1">
              <Text class={`${titleClass} ${unread() ? "text-dev-foreground" : "text-dev-muted"}`}>{item().title}</Text>
              <Text class={`${ageClass} group-hover:opacity-0`}>{formatRelativeTime(item().createdAtMs)}</Text>
            </View>
            <Text class={`line-clamp-1 ${detailClass}`}>{detail()}</Text>
          </View>
        </Button>
        <Button accessibilityLabel={`Mark ${item().title} as ${unread() ? "read" : "unread"}`}
          disabled={busy()} onPress={() => void markRead()} class={hoverActionClass}>
          <Icon name={unread() ? "check" : "inbox"} size={11} color={token("dev-secondary")} />
        </Button>
      </View>
    );
  };

  return (
    <Popover open={props.open} onOpenChange={({ open }) => { props.onOpenChange(open); actionError.set(""); }}
      placement="bottom" align="end" offset={6}
      popupClass={glassPopupClass}
      popupStyle={{
        ...glassStyle(),
        width: Math.min(380, windowSize().width - 16),
        height: Math.min(560, Math.max(120, windowSize().height - 88)),
      }}
      popupMacos={popoverMacosProps}
      {...popupMotionProps("bottom")}
      trigger={
        <Button
          accessibilityLabel="Inbox"
          accessibilityHint={summary()}
          selected={props.open}
          class="h-6 flex-row items-center gap-1 rounded-full px-2 hover:bg-dev-row-hover selected:bg-dev-row-selected"
        >
          <Icon name="inbox" size={13} color={allAttention().length ? token("dev-negative") : token("dev-muted")} />
          {badge() > 0 && <Text class="font-mono text-[11px] text-dev-secondary">{badge()}</Text>}
          {allRunning().length > 0 && (
            <View class="ml-1 flex-row items-center gap-0.5">
              <Spinner size={10} color={runningColor()} label={`${allRunning().length} running`} />
              <Text class="font-mono text-[11px]" style={{ color: runningColor() }}>{allRunning().length}</Text>
            </View>
          )}
        </Button>
      }>
      <View class="min-h-0 flex-1 bg-dev-panel">
        <View class="h-[38px] shrink-0 flex-row items-center gap-1.5 border-b border-dev-divider bg-dev-card px-3">
          <Text class="text-[13px] font-semibold text-dev-foreground">Inbox</Text>
          <Text class="min-w-0 flex-1 line-clamp-1 text-[10.5px] text-dev-caption">{summary()}</Text>
          <Button accessibilityLabel="Mark visible Inbox updates read" disabled={busy() || !unread().length}
            onPress={() => void markVisibleRead()} class={`${actionClass} disabled:opacity-50`}>
            <Text class="text-[11px] text-dev-secondary">Mark read</Text>
          </Button>
        </View>

        {combinedError() && (
          <Text role="alert" class="border-b border-dev-divider px-3 py-2 text-[11px] text-dev-negative">
            {combinedError()}
          </Text>
        )}

        <Scroll accessibilityLabel="Inbox notifications" class="min-h-0 flex-1" contentClass="gap-2 px-1.5 pb-1.5"
          scrollbar={{ mode: "always", vertical: { class: "absolute inset-y-0 right-0 w-[5px]", thumbClass: "rounded-full bg-dev-muted/40" } }}>
          {allAttention().length > 0 && (
            <View class="gap-0.5">
              <SectionHeader label="Action required" count={allAttention().length} countColor={token("dev-caution")} urgent />
              <Each of={allAttention()} key={attentionKey}>
                {(row) => (
                  <View onFocusIn={() => cursor.set(attentionKey(row()))}>
                    <Button ref={messageRef(attentionKey(row()))}
                      accessibilityLabel={`Review: ${row().title}`} accessibilityHint={row().detail || row().statusLabel} disabled={busy()}
                      onPress={() => void openAgentTarget(row().target)} class={`${rowClass} ${rowContentClass} ${row().critical ? "bg-dev-negative/10" : "bg-dev-caution/10"}`}>
                      <View accessibilityElementsHidden
                        class={`h-5 w-5 shrink-0 items-center justify-center rounded-[6px] ${row().critical ? "bg-dev-negative/10" : "bg-dev-caution/10"}`}>
                        {row().critical ? <Icon name="alert" size={11} color={token("dev-negative")} /> : <Icon name={row().statusLabel === "Approval needed" ? "shield" : "branch"} size={12} color={token("dev-caution")} />}
                      </View>
                      <View class="min-w-0 flex-1 gap-0.5">
                        <View class="min-w-0 flex-row items-center gap-1">
                          <Text class={`${titleClass} text-dev-foreground`}>{row().title}</Text>
                        </View>
                        <View class="min-w-0 flex-row items-center gap-1">
                          <Text class="shrink-0 text-[11px]" style={{ color: row().critical ? token("dev-negative") : token("dev-caution") }}>{row().statusLabel}</Text>
                          <Text class={`min-w-0 shrink line-clamp-1 font-mono ${detailClass}`}>· {workspaceLabel(row().workspaceId)}</Text>
                          <Text class={ageClass}>· {formatRelativeTime(row().createdAtMs)}</Text>
                        </View>
                      </View>
                      <View class={`shrink-0 rounded-lg px-2 py-1 ${row().critical ? "bg-dev-negative/10" : "bg-dev-caution/10"}`}>
                        <Text class="text-[11px] font-medium" style={{ color: row().critical ? token("dev-negative") : token("dev-caution") }}>
                          {row().critical ? "Inspect" : "Open"}
                        </Text>
                      </View>
                    </Button>
                    {requestKinds().get(row().id) === "permission" && (
                      <View class="flex-row justify-end gap-2 py-1">
                        <Button accessibilityLabel={`Deny: ${row().title}`} disabled={busy()} class={actionClass}
                          onPress={() => void answer(row().target, "deny")}><Text class="text-xs text-dev-error">Deny</Text></Button>
                        <Button accessibilityLabel={`Allow: ${row().title}`} disabled={busy()} class={actionClass}
                          onPress={() => void answer(row().target, "allow")}><Text class="text-xs text-dev-foreground">Allow</Text></Button>
                      </View>
                    )}
                  </View>
                )}
              </Each>
            </View>
          )}

          {running().length > 0 && (
            <View class="gap-0.5 border-t border-dev-divider">
              <SectionHeader label="Running now" count={allRunning().length} countColor={runningColor()} />
              <Each of={running()} key={runningKey}>
                {(row) => {
                  const canStop = () => row().session.status === "running" || row().session.status === "dispatching";
                  return (
                    <View onFocusIn={() => cursor.set(runningKey(row()))} class={`group ${rowClass}`}>
                      <Button ref={messageRef(runningKey(row()))}
                        accessibilityLabel={`Jump to thread: ${row().title}`} disabled={busy()}
                        onPress={() => void openAgentTarget(row().session)} class={rowContentClass}>
                        <View accessibilityElementsHidden class="h-5 w-5 shrink-0 items-center justify-center rounded-[6px] bg-dev-link/10">
                          <Spinner size={10} color={runningColor()} />
                        </View>
                        <View class="min-w-0 flex-1 gap-0.5">
                          <View class="min-w-0 flex-row items-center gap-1">
                            <Text class={`${titleClass} text-dev-foreground`}>{row().title}</Text>
                            <Text class={`${ageClass} ${canStop() ? "group-hover:opacity-0" : ""}`}>{elapsed(row().createdAtMs)}</Text>
                          </View>
                          <View class="min-w-0 flex-row items-center gap-1">
                            <Text class="shrink-0 text-[11px]" style={{ color: runningColor() }}>{row().statusLabel}</Text>
                            <Text class={`min-w-0 shrink line-clamp-1 font-mono ${detailClass}`}>
                              · {workspaceLabel(row().workspaceId)}{row().session.lockedRepos.length > 0 ? ` / ${row().session.lockedRepos.join(", ")}` : ""}
                            </Text>
                          </View>
                        </View>
                      </Button>
                      {canStop() && (
                        <Button accessibilityLabel={`Stop ${row().title}`} disabled={busy()}
                          onPress={() => void perform(() => props.onStopAgent(row().session))} class={hoverActionClass}>
                          <Text class="text-[10px] text-dev-secondary">Stop</Text>
                        </Button>
                      )}
                    </View>
                  );
                }}
              </Each>
              {allRunning().length > RUNNING_PREVIEW && (
                <Button class={actionClass} onPress={() => expanded.set(!expanded())}>
                  <Text class="text-[10.5px] text-dev-muted">
                    {expanded() ? "Show fewer running" : `Show ${allRunning().length - RUNNING_PREVIEW} more running`}
                  </Text>
                </Button>
              )}
            </View>
          )}

          {updates().length > 0 && (
            <View class="gap-0.5 border-t border-dev-divider">
              <SectionHeader label="Updates" count={updates().length} />
              <Each of={updates()} key={itemKey}>
                {(item) => <UpdateRow item={item()} />}
              </Each>
            </View>
          )}

          {!messageIds().length && !combinedError() && (
            <Text class="px-4 py-6 text-center text-[12px] text-dev-muted">
              {loading() ? "Loading Inbox…" : "No notifications"}
            </Text>
          )}

          {olderStore().nextPage() && (
            <Button
              accessibilityLabel="Load older Inbox items"
              disabled={loading() || olderStore().loadingOlder()}
              onPress={() => void olderStore().loadOlder()}
              class="h-8 items-center justify-center border-t border-dev-divider hover:bg-dev-hover"
            >
              <Text class="text-[11px] text-dev-link">
                {olderStore().loadingOlder() ? "Loading…" : "Load older items"}
              </Text>
            </Button>
          )}

          {props.notifications && props.notifications.permission() === "default" && (
            <View class="flex-row items-center justify-between gap-2 border-t border-dev-divider bg-dev-panel px-3 py-2">
              <Text class="min-w-0 flex-1 text-[11px] text-dev-muted">Enable macOS notifications for background alerts</Text>
              <Button accessibilityLabel="Enable desktop notifications" onPress={() => void props.notifications?.requestPermission()}
                class="rounded border border-dev-outline bg-dev-card px-2 py-0.5 hover:bg-dev-hover">
                <Text class="text-[11px] text-dev-foreground">Enable</Text>
              </Button>
            </View>
          )}
          {props.notifications && props.notifications.permission() === "denied" && (
            <View class="border-t border-dev-divider bg-dev-panel px-3 py-1.5">
              <Text class="text-[11px] text-dev-muted">Desktop alerts are off in System Settings. In-app feeds stay active.</Text>
            </View>
          )}
        </Scroll>
      </View>
    </Popover>
  );
}
