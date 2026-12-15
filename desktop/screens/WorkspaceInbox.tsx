import { Scroll, View, computed, effect, keymap, signal, windowSize, type ViewRef } from "nsh";
import { Text } from "./fontScale";
import { Button, Popover } from "nsh/base";
import type { AgentSessionDto, InboxItemDto } from "devcroft-next/native";
import { formatRelativeTime } from "./hostUtils";
import type { InboxStore } from "./inboxStore";
import { registerShortcutScope, type StatusBarShortcut } from "./navigation/navigationStore";
import type { NotificationCenter } from "./notificationCenter";
import { Icon, Spinner, glassControlClass, glassControlStyle, glassPopupClass, glassStyle, sidebarIconColor } from "./workspaceUI";

type Tab = "inbox" | "running" | "all";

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

const tabClass = "h-[22px] shrink-0 flex-row items-center gap-1 rounded-[6px] px-2 hover:bg-[#ffffff0b] selected:bg-[#ffffff20] focus-visible:bg-[#ffffff19]";
const rowClass = "min-h-[46px] rounded-[10px] hover:bg-[#ffffff0d]";
const rowContentClass = "min-w-0 w-full flex-row items-start gap-2 rounded-[10px] px-2 py-2 focus:bg-[#ffffff18]";
const titleClass = "min-w-0 flex-1 line-clamp-1 text-[12.5px] font-medium leading-[17px]";
const detailClass = "text-[11px] leading-[15px] text-[#858593]";
const ageClass = "shrink-0 px-0.5 text-[10px] leading-[17px] text-[#858593]";
const hoverActionClass = "pointer-events-none absolute right-1.5 top-1.5 z-10 h-5 items-center justify-center rounded-md bg-[#24242b] px-1.5 opacity-0 group-hover:pointer-events-auto group-hover:opacity-100 hover:bg-[#33333c] focus-visible:pointer-events-auto focus-visible:opacity-100 focus-visible:bg-[#33333c]";
const attentionKey = (row: AttentionRow) => row.id;
const runningKey = (row: RunningRow) => row.id;
const itemKey = (item: InboxItemDto) => item.inboxItemId;

const sessionStatuses: Record<string, string> = {
  dispatching: "Starting",
  running: "Running",
  waiting_for_input: "Needs input",
  cancelling: "Stopping",
};

function attentionStatusLabel(item: InboxItemDto): { label: string; critical: boolean } {
  switch (item.sourceKind) {
    case "runtime_request":
      return {
        label: item.title.toLowerCase().includes("question") ? "Question waiting" : "Approval needed",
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
  aboveTrigger?: boolean;
  onOpenChange: (open: boolean) => void;
  workspaceName: (id: string) => string;
  onOpenAgent: (target: InboxItemDto | AgentSessionDto) => Promise<void>;
  onStopAgent: (session: AgentSessionDto) => Promise<unknown>;
}) {
  const tab = signal<Tab>("inbox");
  const actionError = signal("");
  const busy = signal(false);

  // All agent data normalized from agentStore
  const allAttention = computed<AttentionRow[]>(() => {
    const { sessions, attention } = props.agentStore.agents();
    const rows: AttentionRow[] = attention.map((item) => {
      const { label, critical } = attentionStatusLabel(item);
      return {
        id: item.inboxItemId,
        workspaceId: item.workspaceId,
        title: item.title,
        statusLabel: label,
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
    return rows;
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

  const allCompleted = computed<InboxItemDto[]>(() =>
    props.agentStore.items().filter((item) => item.sourceKind === "attempt_completion"),
  );

  // Inbox trigger indicators strictly reflect OTHER workspaces for agent state, plus global unread updates.
  const otherBlockedCount = computed(() => {
    const current = props.currentWorkspaceId();
    return allAttention().filter((row) => !current || row.workspaceId !== current).length;
  });
  const otherFinishedCount = computed(() => {
    const current = props.currentWorkspaceId();
    return allCompleted().filter((item) => !item.readAtMs && (!current || item.workspaceId !== current)).length;
  });
  const otherRunningCount = computed(() => {
    const current = props.currentWorkspaceId();
    return allRunning().filter((row) => !current || row.workspaceId !== current).length;
  });
  const globalUnreadCount = props.store.unreadCount;

  const unreadUpdates = computed(() => props.store.items().filter((item) => !item.readAtMs));
  const unreadCompletions = computed(() => allCompleted().filter((item) => !item.readAtMs));
  const updates = computed(() => tab() === "inbox"
    ? [...unreadUpdates(), ...unreadCompletions()].sort((a, b) => b.createdAtMs - a.createdAtMs)
    : props.store.items());
  const unreadCount = computed(() => unreadUpdates().length + unreadCompletions().length);
  const inboxTabCount = computed(() => allAttention().length + unreadCount());
  const showAttention = computed(() => tab() !== "running" && allAttention().length > 0);
  const showRunning = computed(() => tab() !== "inbox" && allRunning().length > 0);
  const showCompleted = computed(() => tab() !== "inbox" && allCompleted().length > 0);
  const showUpdates = computed(() => tab() !== "running" && updates().length > 0);
  const isEmpty = computed(() => !showAttention() && !showRunning() && !showCompleted() && !showUpdates());
  const olderStore = computed(() =>
    tab() !== "running" && props.store.nextPage() ? props.store : props.agentStore,
  );

  // Keep keyboard order aligned with the visible sections, excluding secondary actions.
  const messageIds = computed(() => [
    ...(showAttention() ? allAttention().map(attentionKey) : []),
    ...(showRunning() ? allRunning().map(runningKey) : []),
    ...(showCompleted() ? allCompleted().map(itemKey) : []),
    ...(showUpdates() ? updates().map(itemKey) : []),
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
    if (showAttention()) {
      const row = allAttention().find((r) => attentionKey(r) === id);
      if (row) return { kind: "attention", row };
    }
    if (showRunning()) {
      const row = allRunning().find((r) => runningKey(r) === id);
      if (row) return { kind: "running", row };
    }
    if (showCompleted()) {
      const item = allCompleted().find((i) => itemKey(i) === id);
      if (item) return { kind: "update", item, completed: true };
    }
    if (showUpdates()) {
      const item = updates().find((i) => itemKey(i) === id);
      if (item) return { kind: "update", item, completed: item.sourceKind === "attempt_completion" };
    }
    return null;
  });

  const canMarkAllRead = computed(() => tab() !== "running" && unreadCount() > 0);
  const tabsOrder: readonly Tab[] = ["inbox", "running", "all"];
  const stepTab = (delta: 1 | -1) => {
    const idx = Math.max(0, tabsOrder.indexOf(tab()));
    tab.set(tabsOrder[(idx + delta + tabsOrder.length) % tabsOrder.length]);
  };

  effect(() => {
    if (!props.open) return;
    tab();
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
      if (!unread && tab() !== "all") return;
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
      tab: () => stepTab(1),
      "shift+tab": () => stepTab(-1),
      l: () => stepTab(1),
      right: () => stepTab(1),
      h: () => stepTab(-1),
      left: () => stepTab(-1),
      "1": () => tab.set("inbox"),
      "2": () => tab.set("running"),
      "3": () => tab.set("all"),
      o: openSelected,
      r: toggleSelectedRead,
      "shift+r": () => { if (canMarkAllRead() && !busy()) void markVisibleRead(); },
      x: stopSelected,
    }, { when: "notEditing", overFocused: true, repeat: true });
    const unregScope = registerShortcutScope({
      id: "inbox-popover",
      shortcuts: () => {
        const left: StatusBarShortcut[] = [{ key: "tab", label: "Tab" }];
        if (messageIds().length > 0) left.push({ key: "j/k", label: "Move" });
        const sel = selectedRow();
        if (sel) {
          left.push({ key: "↵", label: "Open" });
          if (sel.kind === "update" && (!sel.item.readAtMs || tab() === "all")) {
            left.push({ key: "r", label: sel.item.readAtMs ? "Mark unread" : "Mark read" });
          } else if (sel.kind === "running" && (sel.row.session.status === "running" || sel.row.session.status === "dispatching")) {
            left.push({ key: "x", label: "Stop" });
          }
        }
        if (canMarkAllRead()) left.push({ key: "R", label: "Mark all read" });
        return { left, right: [{ key: "esc", label: "Close" }] };
      },
    });
    return () => {
      unbindKeys();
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

  const triggerHint = computed(() => {
    const parts: string[] = [];
    if (otherBlockedCount() > 0) parts.push(`${otherBlockedCount()} stuck`);
    if (otherFinishedCount() > 0) parts.push(`${otherFinishedCount()} finished`);
    if (otherRunningCount() > 0) parts.push(`${otherRunningCount()} running`);
    if (globalUnreadCount() > 0) parts.push(`${globalUnreadCount()} unread`);
    return parts.length ? parts.join(", ") : "No unread notifications";
  });

  const perform = async (action: () => Promise<unknown>) => {
    if (busy()) return;
    busy.set(true);
    actionError.set("");
    try {
      await action();
    } catch (err) {
      actionError.set(String(err));
    } finally {
      busy.set(false);
    }
  };

  const openAgentTarget = (target: InboxItemDto | AgentSessionDto) => perform(async () => {
    if ("inboxItemId" in target && (!target.sessionId || target.sourceKind !== "attempt_completion") && !target.readAtMs) await props.agentStore.markRead(target, true);
    await props.onOpenAgent(target);
    props.onOpenChange(false);
  });

  const selectUpdate = (item: InboxItemDto) => perform(async () => {
    if (!item.readAtMs) await props.store.markRead(item, true);
  });

  const markVisibleRead = () => perform(async () => {
    for (const item of unreadUpdates()) await props.store.markRead(item, true);
    for (const item of unreadCompletions()) await props.agentStore.markRead(item, true);
  });

  const workspaceLabel = (id: string) => id ? props.workspaceName(id) : "General Chat";
  const SectionHeader = (section: { label: string; count: number; color?: string; countColor?: string }) => (
    <View class="min-h-[23px] flex-row items-center justify-between gap-2 px-2 pt-1">
      <Text class="text-[10px] font-medium tracking-[0.7px]" style={{ color: section.color ?? "#858593" }}>{section.label}</Text>
      <Text class="text-[10px]" style={{ color: section.countColor ?? "#858593" }}>{section.count}</Text>
    </View>
  );

  const UpdateRow = (rowProps: { item: InboxItemDto; history?: boolean }) => {
    const item = () => rowProps.item;
    const completed = () => item().sourceKind === "attempt_completion";
    const unread = () => !item().readAtMs;
    const hasAction = () => unread() || tab() === "all";
    const markRead = () => perform(() => (completed() ? props.agentStore : props.store).markRead(item(), unread()));
    const detail = () => [workspaceLabel(item().workspaceId), item().body].filter(Boolean).join(" · ");

    return (
      <View onFocusIn={() => cursor.set(itemKey(item()))} class={`group ${rowClass}`}>
        <Button ref={messageRef(itemKey(item()))}
          accessibilityLabel={completed() ? `Jump to thread: ${item().title}` : item().title}
          accessibilityHint={!rowProps.history && item().body ? item().body : undefined}
          disabled={busy()} onPress={() => void (completed() ? openAgentTarget(item()) : selectUpdate(item()))}
          class={rowContentClass}>
          <View accessibilityElementsHidden class={`h-[18px] w-[18px] shrink-0 items-center justify-center ${rowProps.history ? "rounded-[6px] bg-[#ffffff09]" : ""}`}>
            {rowProps.history
              ? <Icon name="check" size={10} color="#64bd9a" />
              : unread() && <View class="h-1.5 w-1.5 rounded-full bg-[#71a9fe]" />}
          </View>
          <View class="min-w-0 flex-1 gap-0.5">
            <View class="min-w-0 flex-row items-center gap-1">
              <Text class={`${titleClass} ${rowProps.history ? "text-[#b7b7c5]" : "text-[#f0f0f5]"}`}>{item().title}</Text>
              <Text class={`${ageClass} ${hasAction() ? "group-hover:opacity-0" : ""}`}>{formatRelativeTime(item().createdAtMs)}</Text>
            </View>
            {rowProps.history
              ? <Text class={`line-clamp-1 ${detailClass}`}>Completed · {workspaceLabel(item().workspaceId)}</Text>
              : <Text class={`${detailClass} ${tab() === "inbox" ? "line-clamp-1" : ""}`}>{detail()}</Text>}
          </View>
        </Button>
        {hasAction() && (
          <Button accessibilityLabel={`Mark ${item().title} as ${unread() ? "read" : "unread"}`}
            disabled={busy()} onPress={() => void markRead()} class={hoverActionClass}>
            <Icon name={unread() ? "check" : "inbox"} size={11} color="#aaaab8" />
          </Button>
        )}
      </View>
    );
  };

  return (
    <Popover open={props.open} onOpenChange={({ open }) => { props.onOpenChange(open); actionError.set(""); }}
      placement={props.aboveTrigger ? "top" : "right"} align="start" offset={6}
      popupClass={glassPopupClass}
      popupStyle={{
        ...glassStyle,
        width: Math.min(344, windowSize().width - 16),
        height: Math.min(480, Math.max(120, windowSize().height - 88)),
      }}
      trigger={
        <Button
          accessibilityLabel="Inbox"
          accessibilityHint={triggerHint()}
          selected={props.open}
          style={props.aboveTrigger ? undefined : {
            ...glassControlStyle,
            ...(otherBlockedCount() > 0
              ? { glassTintColor: "#77521866" }
              : otherFinishedCount() > 0
                ? { glassTintColor: "#1f564166" }
                : {}),
          }}
          class={props.aboveTrigger
            ? "h-7 min-w-0 shrink flex-row items-center gap-1 rounded-full border border-transparent px-1.5 hover:bg-[#ffffff0c] selected:bg-[#ffffff14] focus-visible:border-dev-focus"
            : `${glassControlClass} ${otherBlockedCount() > 0
              ? "border-[#775218]"
              : otherFinishedCount() > 0
                ? "border-[#1f5641]"
                : ""}`}
        >
          <Icon
            name="inbox"
            size={13}
            color={otherBlockedCount() > 0 ? "#f6b64b" : otherFinishedCount() > 0 ? "#44c797" : props.aboveTrigger ? sidebarIconColor : undefined}
          />
          {props.aboveTrigger && <Text class="min-w-0 shrink line-clamp-1 text-[11px] text-[#aaaab6]">Inbox</Text>}
          {props.aboveTrigger && otherBlockedCount() > 0 && (
            <Text class="shrink-0 rounded-full bg-[#463319] px-1 text-[10px] text-[#f6b64b]">{otherBlockedCount()}</Text>
          )}
          {props.aboveTrigger && otherFinishedCount() > 0 && (
            <Text class="shrink-0 rounded-full bg-[#1a362d] px-1 text-[10px] text-[#62c79f]">{otherFinishedCount()}</Text>
          )}
          {props.aboveTrigger && globalUnreadCount() > 0 && (
            <Text class="rounded bg-[#303036] px-1 text-[10px] font-semibold text-[#dddde5]">{globalUnreadCount()}</Text>
          )}
          {otherRunningCount() > 0 && (
            <View class="shrink-0 flex-row items-center gap-0.5">
              <Spinner size={props.aboveTrigger ? 8 : 10} color="#71a9fe" />
              {props.aboveTrigger && <Text class="text-[9px] text-[#71a9fe]">{otherRunningCount()}</Text>}
            </View>
          )}
        </Button>
      }>
      <View class="min-h-0 flex-1">
        <View class="h-[42px] shrink-0 flex-row items-center gap-1 px-2">
          <View class="flex-row items-center rounded-[8px] border border-[#ffffff12] bg-[#ffffff0a] p-0.5">
            <Button accessibilityLabel="Inbox tab" class={tabClass} selected={tab() === "inbox"} onPress={() => tab.set("inbox")}>
              <Text class={tab() === "inbox" ? "text-[12px] text-[#f0f0f5]" : "text-[12px] text-[#9696a4]"}>Inbox</Text>
              {inboxTabCount() > 0 && <Text class="text-[10px] text-[#f6b64b]">{inboxTabCount()}</Text>}
            </Button>
            <Button accessibilityLabel="Running tab" class={tabClass} selected={tab() === "running"} onPress={() => tab.set("running")}>
              <Text class={tab() === "running" ? "text-[12px] text-[#f0f0f5]" : "text-[12px] text-[#9696a4]"}>Running</Text>
              {allRunning().length > 0 && <Text class="text-[10px] text-[#71a9fe]">{allRunning().length}</Text>}
            </Button>
          </View>
          <View class="flex-1" />
          <Button accessibilityLabel="All notifications tab" class={tabClass} selected={tab() === "all"} onPress={() => tab.set("all")}>
            <Text class="text-[11px] text-[#9696a4]">All</Text>
          </Button>
          {tab() !== "running" && unreadCount() > 0 && (
            <Button accessibilityLabel="Mark visible Inbox updates read" disabled={busy()} onPress={() => void markVisibleRead()}
              class={tabClass}>
              <Text class="text-[11px] text-[#9696a4]">Mark read</Text>
            </Button>
          )}
        </View>

        {combinedError() && (
          <Text role="alert" class="border-b border-[#25252a] px-3 py-2 text-[11px] text-[#f0a3a7]">
            {combinedError()}
          </Text>
        )}

        <Scroll accessibilityLabel="Inbox notifications" class="min-h-0 flex-1" contentClass="gap-2 px-1.5 pb-1.5"
          scrollbar={{ mode: "always", vertical: { class: "absolute inset-y-0 right-0 w-[5px]", thumbClass: "rounded-full bg-[#45454e]" } }}>
          {showAttention() && (
            <View class="gap-0.5">
              <SectionHeader label="NEEDS ATTENTION" count={allAttention().length} color="#eab854" />
              <Each of={allAttention()} key={attentionKey}>
                {(row) => (
                  <View onFocusIn={() => cursor.set(attentionKey(row()))}>
                    <Button ref={messageRef(attentionKey(row()))}
                      accessibilityLabel={`Review: ${row().title}`} accessibilityHint={row().detail || row().statusLabel} disabled={busy()}
                      onPress={() => void openAgentTarget(row().target)} class={`${rowClass} ${rowContentClass}`}>
                      <View accessibilityElementsHidden
                        class={`h-[18px] w-[18px] shrink-0 items-center justify-center rounded-[6px] ${row().critical ? "bg-[#42252d]" : "bg-[#493a25]"}`}>
                        {row().critical ? <Icon name="alert" size={11} color="#f07c86" /> : <Spinner size={10} color="#eab854" />}
                      </View>
                      <View class="min-w-0 flex-1 gap-0.5">
                        <View class="min-w-0 flex-row items-center gap-1">
                          <Text class={`${titleClass} text-[#f0f0f5]`}>{row().title}</Text>
                          <Text class={ageClass}>{formatRelativeTime(row().createdAtMs)}</Text>
                        </View>
                        <View class="min-w-0 flex-row items-center gap-1">
                          <Text class="shrink-0 text-[11px]" style={{ color: row().critical ? "#f07c86" : "#eab854" }}>{row().statusLabel}</Text>
                          <Text class={`min-w-0 shrink line-clamp-1 font-mono ${detailClass}`}>· {workspaceLabel(row().workspaceId)}</Text>
                        </View>
                      </View>
                    </Button>
                  </View>
                )}
              </Each>
            </View>
          )}

          {showRunning() && (
            <View class="gap-0.5">
              <SectionHeader label="ACTIVE" count={allRunning().length} countColor="#71a9fe" />
              <Each of={allRunning()} key={runningKey}>
                {(row) => {
                  const canStop = () => row().session.status === "running" || row().session.status === "dispatching";
                  return (
                    <View onFocusIn={() => cursor.set(runningKey(row()))} class={`group ${rowClass}`}>
                      <Button ref={messageRef(runningKey(row()))}
                        accessibilityLabel={`Jump to thread: ${row().title}`} disabled={busy()}
                        onPress={() => void openAgentTarget(row().session)} class={rowContentClass}>
                        <View accessibilityElementsHidden class="h-[18px] w-[18px] shrink-0 items-center justify-center rounded-[6px] bg-[#243044]">
                          <Spinner size={10} color="#71a9fe" />
                        </View>
                        <View class="min-w-0 flex-1 gap-0.5">
                          <View class="min-w-0 flex-row items-center gap-1">
                            <Text class={`${titleClass} text-[#f0f0f5]`}>{row().title}</Text>
                            <Text class={`${ageClass} ${canStop() ? "group-hover:opacity-0" : ""}`}>{formatRelativeTime(row().createdAtMs)}</Text>
                          </View>
                          <View class="min-w-0 flex-row items-center gap-1">
                            <Text class="shrink-0 text-[11px] text-[#71a9fe]">{row().statusLabel}</Text>
                            <Text class={`min-w-0 shrink line-clamp-1 font-mono ${detailClass}`}>
                              · {workspaceLabel(row().workspaceId)}{row().session.lockedRepos.length > 0 ? ` / ${row().session.lockedRepos.join(", ")}` : ""}
                            </Text>
                          </View>
                        </View>
                      </Button>
                      {canStop() && (
                        <Button accessibilityLabel={`Stop ${row().title}`} disabled={busy()}
                          onPress={() => void perform(() => props.onStopAgent(row().session))} class={hoverActionClass}>
                          <Text class="text-[10px] text-[#aaaab8]">Stop</Text>
                        </Button>
                      )}
                    </View>
                  );
                }}
              </Each>
            </View>
          )}

          {showCompleted() && (
            <View class="gap-0.5">
              <SectionHeader label="RECENTLY FINISHED" count={allCompleted().length} />
              <Each of={allCompleted()} key={itemKey}>
                {(item) => <UpdateRow item={item()} history />}
              </Each>
            </View>
          )}

          {showUpdates() && (
            <View class="gap-0.5">
              <SectionHeader label={tab() === "inbox" ? "UNREAD" : "UPDATES"} count={updates().length} />
              <Each of={updates()} key={itemKey}>
                {(item) => <UpdateRow item={item()} />}
              </Each>
            </View>
          )}

          {isEmpty() && !combinedError() && (
            <Text class="px-4 py-6 text-center text-[12px] text-[#9a9aa7]">
              {loading() ? "Loading Inbox…" : tab() === "running" ? "No agent activity" : tab() === "inbox" ? "No unread notifications" : "No notifications"}
            </Text>
          )}

          {olderStore().nextPage() && (
            <Button
              accessibilityLabel="Load older Inbox items"
              disabled={loading() || olderStore().loadingOlder()}
              onPress={() => void olderStore().loadOlder()}
              class="h-8 items-center justify-center border-t border-[#25252a] hover:bg-[#1b1b20]"
            >
              <Text class="text-[11px] text-[#97b9f7]">
                {olderStore().loadingOlder() ? "Loading…" : "Load older items"}
              </Text>
            </Button>
          )}

          {props.notifications && props.notifications.permission() === "default" && (
            <View class="flex-row items-center justify-between gap-2 border-t border-[#25252a] bg-[#121215] px-3 py-2">
              <Text class="min-w-0 flex-1 text-[11px] text-[#9a9aa7]">Enable macOS notifications for background alerts</Text>
              <Button accessibilityLabel="Enable desktop notifications" onPress={() => void props.notifications?.requestPermission()}
                class="rounded border border-[#303036] bg-[#1d1d23] px-2 py-0.5 hover:bg-[#26262f]">
                <Text class="text-[11px] text-[#ededf1]">Enable</Text>
              </Button>
            </View>
          )}
          {props.notifications && props.notifications.permission() === "denied" && (
            <View class="border-t border-[#25252a] bg-[#121215] px-3 py-1.5">
              <Text class="text-[11px] text-[#9a9aa7]">Desktop alerts are off in System Settings. In-app feeds stay active.</Text>
            </View>
          )}
        </Scroll>
      </View>
    </Popover>
  );
}
