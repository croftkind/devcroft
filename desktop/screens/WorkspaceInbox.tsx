import { Scroll, View, computed, signal, windowSize } from "nsh";
import { Text } from "./fontScale";
import { Button, Popover } from "nsh/base";
import type { AgentSessionDto, InboxItemDto } from "devcroft-next/native";
import { formatRelativeTime } from "./hostUtils";
import type { InboxStore } from "./inboxStore";
import type { NotificationCenter } from "./notificationCenter";
import { Icon, Spinner, glassControlClass, glassControlStyle, glassPopupClass, glassStyle, sidebarIconColor } from "./workspaceUI";

type Tab = "inbox" | "agents" | "all";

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
  detail: string;
  createdAtMs: number;
  session: AgentSessionDto;
};

const tabClass = "h-6 flex-row items-center gap-1 rounded-md px-2 hover:bg-[#1d1d23] selected:bg-[#1f1f26] focus-visible:bg-[#292932]";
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
  workspaceProfileName?: (id: string) => string;
  onOpenAgent: (target: InboxItemDto | AgentSessionDto) => Promise<void>;
  onStopAgent: (session: AgentSessionDto) => Promise<unknown>;
}) {
  const tab = signal<Tab>("inbox");
  const otherWorkspacesOnly = signal(true);
  const actionError = signal("");
  const busy = signal(false);

  const matchesWorkspaceFilter = (workspaceId: string) => {
    if (!otherWorkspacesOnly()) return true;
    const current = props.currentWorkspaceId();
    return !current || workspaceId !== current;
  };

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
        detail: [session.model, session.lockedRepos.length ? `Lock: ${session.lockedRepos.join(", ")}` : ""].filter(Boolean).join(" · "),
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

  // Filtered lists for the popover body
  const visibleAttention = computed(() =>
    allAttention().filter((row) => matchesWorkspaceFilter(row.workspaceId)),
  );
  const visibleRunning = computed(() =>
    allRunning().filter((row) => matchesWorkspaceFilter(row.workspaceId)),
  );
  const visibleCompleted = computed(() => {
    const filtered = allCompleted().filter((item) => matchesWorkspaceFilter(item.workspaceId));
    return tab() === "inbox" ? filtered.filter((item) => !item.readAtMs) : filtered;
  });
  const visibleUpdates = computed(() => {
    const items = props.store.items();
    return tab() === "inbox" ? items.filter((item) => !item.readAtMs) : items;
  });

  const inboxTabCount = computed(() =>
    visibleAttention().length
    + allCompleted().filter((item) => !item.readAtMs && matchesWorkspaceFilter(item.workspaceId)).length
    + props.store.items().filter((item) => !item.readAtMs).length,
  );
  const agentsTabCount = computed(() =>
    visibleAttention().length
    + visibleRunning().length
    + allCompleted().filter((item) => matchesWorkspaceFilter(item.workspaceId)).length,
  );

  const showAttention = computed(() => visibleAttention().length > 0);
  const showRunning = computed(() => (tab() === "agents" || tab() === "all") && visibleRunning().length > 0);
  const showCompleted = computed(() => visibleCompleted().length > 0);
  const showUpdates = computed(() => tab() !== "agents" && visibleUpdates().length > 0);
  const isEmpty = computed(() => !showAttention() && !showRunning() && !showCompleted() && !showUpdates());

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
    if ("inboxItemId" in target && !target.readAtMs) await props.agentStore.markRead(target, true);
    await props.onOpenAgent(target);
    props.onOpenChange(false);
  });

  const selectUpdate = (item: InboxItemDto) => perform(async () => {
    if (!item.readAtMs) await props.store.markRead(item, true);
  });

  const unreadUpdates = computed(() => tab() === "agents" ? [] : visibleUpdates().filter((item) => !item.readAtMs));
  const unreadCompletions = computed(() => visibleCompleted().filter((item) => !item.readAtMs));
  const markVisibleRead = () => perform(async () => {
    for (const item of unreadUpdates()) await props.store.markRead(item, true);
    for (const item of unreadCompletions()) await props.agentStore.markRead(item, true);
  });

  const workspaceMeta = (workspaceId: string) => {
    const name = props.workspaceName(workspaceId);
    const isCurrent = !!props.currentWorkspaceId() && workspaceId === props.currentWorkspaceId();
    return {
      profile: props.workspaceProfileName?.(workspaceId) ?? "",
      name,
      isCurrent,
    };
  };

  return (
    <Popover open={props.open} onOpenChange={({ open }) => { props.onOpenChange(open); actionError.set(""); }}
      placement={props.aboveTrigger ? "top" : "right"} align="start" offset={6}
      popupClass={glassPopupClass}
      popupStyle={{ ...glassStyle, width: Math.min(460, windowSize().width - 16) }}
      trigger={
        <Button
          accessibilityLabel="Inbox"
          accessibilityHint={triggerHint()}
          selected={props.open}
          style={props.aboveTrigger ? undefined : glassControlStyle}
          class={props.aboveTrigger
            ? "h-7 min-w-0 shrink flex-row items-center gap-1 rounded-full border border-transparent px-1.5 hover:bg-[#ffffff0c] selected:bg-[#ffffff14] focus-visible:border-[#729ce3]"
            : `${glassControlClass} ${otherBlockedCount() > 0
              ? "border-[#775218] bg-[#2c2110]"
              : otherFinishedCount() > 0
                ? "border-[#1f5641] bg-[#12261e]"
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
      <View>
        <View class="h-10 shrink-0 flex-row items-center gap-1 border-b border-[#25252a] bg-[#121215] px-2.5">
          <Button accessibilityLabel="Inbox tab" class={tabClass} selected={tab() === "inbox"} onPress={() => tab.set("inbox")}>
            <Text class="text-[11px] font-semibold text-[#ededf1]">Inbox</Text>
            {inboxTabCount() > 0 && <Text class="text-[10px] font-semibold text-[#f6b64b]">{inboxTabCount()}</Text>}
          </Button>
          <Button accessibilityLabel="Agents tab" class={tabClass} selected={tab() === "agents"} onPress={() => tab.set("agents")}>
            <Text class="text-[11px] font-medium text-[#c5c5d0]">Agents</Text>
            {agentsTabCount() > 0 && <Text class="text-[10px] font-semibold text-[#f6b64b]">{agentsTabCount()}</Text>}
          </Button>
          <Button accessibilityLabel="All notifications tab" class={tabClass} selected={tab() === "all"} onPress={() => tab.set("all")}>
            <Text class="text-[11px] font-medium text-[#c5c5d0]">All</Text>
          </Button>
          <View class="flex-1" />
          <Button
            accessibilityLabel="Other workspaces only"
            selected={otherWorkspacesOnly()}
            onPress={() => otherWorkspacesOnly.set(!otherWorkspacesOnly())}
            class="h-6 items-center justify-center rounded-md border border-[#2b2b33] px-2 hover:bg-[#1d1d23] selected:border-[#3c3c48] selected:bg-[#1f1f27]"
          >
            <Text class="text-[10px] font-medium text-[#c5c5d0]">Other workspaces</Text>
          </Button>
        </View>

        {(unreadUpdates().length > 0 || unreadCompletions().length > 0) && (
          <View class="shrink-0 flex-row justify-end border-b border-[#25252a] px-2.5 py-1">
            <Button accessibilityLabel="Mark visible Inbox updates read" disabled={busy()} onPress={() => void markVisibleRead()}
              class={tabClass}>
              <Icon name="check" size={11} />
              <Text class="text-[11px] text-[#c5c5d0]">Mark read</Text>
            </Button>
          </View>
        )}

        {combinedError() && (
          <Text role="alert" class="border-b border-[#25252a] px-3 py-2 text-[11px] text-[#f0a3a7]">
            {combinedError()}
          </Text>
        )}

        <Scroll accessibilityLabel="Inbox notifications" class="min-h-0 shrink"
          style={{ maxHeight: Math.min(480, windowSize().height - 120) }} scrollbar={false}>
          <View>
            {showAttention() && (
              <View>
                <View class="flex-row items-center justify-between border-b border-[#25252a] bg-[#181512] px-3 py-1.5">
                  <Text class="font-mono text-[10px] font-semibold text-[#f6b64b]">
                    NEEDS ATTENTION · {visibleAttention().length}
                  </Text>
                  {visibleRunning().length > 0 && (
                    <Button accessibilityLabel="Show running agents" onPress={() => tab.set("agents")}
                      class="flex-row items-center gap-1 rounded px-1 py-0.5 hover:bg-[#23232a]">
                      <Spinner size={9} color="#71a9fe" />
                      <Text class="font-mono text-[10px] text-[#71a9fe]">{visibleRunning().length} running</Text>
                    </Button>
                  )}
                </View>
                <Each of={visibleAttention()} key={attentionKey}>
                  {(row) => {
                    const meta = () => workspaceMeta(row().workspaceId);
                    return (
                      <View class={`gap-1 border-b border-[#25252a] px-3 py-2 ${row().critical ? "bg-[#221518]" : "bg-[#1d1914]"}`}>
                        <View class="flex-row items-center gap-1.5">
                          <Icon name="alert" size={12} color={row().critical ? "#f07c86" : "#f6b64b"} />
                          {meta().profile && (
                            <Text class="rounded bg-[#1a2740] px-1.5 py-0.5 text-[10px] font-medium text-[#7fb0ff]">{meta().profile}</Text>
                          )}
                          <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] text-[#a5a5b2]">
                            {meta().name}{meta().isCurrent ? " (current)" : ""}
                          </Text>
                          <Text class="shrink-0 font-mono text-[10px] text-[#8f8f9d]">{formatRelativeTime(row().createdAtMs)}</Text>
                        </View>
                        <Text class="text-[13px] font-semibold leading-[17px] text-[#f2f2f6]">{row().title}</Text>
                        <View class="flex-row items-center gap-2">
                          <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] font-medium"
                            style={{ color: row().critical ? "#f07c86" : "#eab854" }}>
                            {row().statusLabel}{row().detail ? ` · ${row().detail}` : ""}
                          </Text>
                          <Button accessibilityLabel={`Review: ${row().title}`} disabled={busy()}
                            onPress={() => void openAgentTarget(row().target)}
                            class="shrink-0 rounded px-1.5 py-0.5 hover:bg-[#2a2520]">
                            <Text class="text-[11px] font-medium text-[#d8d8e2]">Review →</Text>
                          </Button>
                        </View>
                      </View>
                    );
                  }}
                </Each>
              </View>
            )}

            {showCompleted() && (
              <View>
                <View class="flex-row items-center justify-between border-b border-[#25252a] bg-[#121916] px-3 py-1.5">
                  <Text class="font-mono text-[10px] font-semibold text-[#44c797]">
                    FINISHED · {visibleCompleted().length}
                  </Text>
                  {!showAttention() && visibleRunning().length > 0 && (
                    <Button accessibilityLabel="Show running agents" onPress={() => tab.set("agents")}
                      class="flex-row items-center gap-1 rounded px-1 py-0.5 hover:bg-[#23232a]">
                      <Spinner size={9} color="#71a9fe" />
                      <Text class="font-mono text-[10px] text-[#71a9fe]">{visibleRunning().length} running</Text>
                    </Button>
                  )}
                </View>
                <Each of={visibleCompleted()} key={itemKey}>
                  {(item) => {
                    const meta = () => workspaceMeta(item().workspaceId);
                    return (
                      <View class="gap-1 border-b border-[#25252a] px-3 py-2">
                        <View class="flex-row items-center gap-1.5">
                          <Icon name="check" size={12} color="#44c797" />
                          {meta().profile && (
                            <Text class="rounded bg-[#1a2740] px-1.5 py-0.5 text-[10px] font-medium text-[#7fb0ff]">{meta().profile}</Text>
                          )}
                          <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] text-[#a5a5b2]">
                            {meta().name}{meta().isCurrent ? " (current)" : ""}
                          </Text>
                          <Text class="shrink-0 font-mono text-[10px] text-[#8f8f9d]">{formatRelativeTime(item().createdAtMs)}</Text>
                        </View>
                        <Text class="text-[13px] font-medium leading-[17px] text-[#eeeef1]">{item().title}</Text>
                        {item().body && <Text class="line-clamp-2 text-[11px] leading-[15px] text-[#9a9aa7]">{item().body}</Text>}
                        <View class="flex-row items-center gap-2">
                          <Text class="flex-1 font-mono text-[10px] font-semibold text-[#44c797]">Completed</Text>
                          <Button accessibilityLabel={`Mark ${item().title} as ${item().readAtMs ? "unread" : "read"}`} disabled={busy()}
                            onPress={() => void perform(() => props.agentStore.markRead(item(), !item().readAtMs))}
                            class="rounded px-1.5 py-0.5 hover:bg-[#23232a]">
                            <Text class="text-[10px] text-[#97b9f7]">{item().readAtMs ? "Unread" : "Read"}</Text>
                          </Button>
                          <Button accessibilityLabel={`Jump to thread: ${item().title}`} disabled={busy()}
                            onPress={() => void openAgentTarget(item())}
                            class="rounded px-1.5 py-0.5 hover:bg-[#23232a]">
                            <Text class="text-[11px] text-[#d0d0da]">Open →</Text>
                          </Button>
                        </View>
                      </View>
                    );
                  }}
                </Each>
              </View>
            )}

            {showRunning() && (
              <View>
                <View class="flex-row items-center justify-between border-b border-[#25252a] bg-[#12151c] px-3 py-1.5">
                  <Text class="font-mono text-[10px] font-semibold text-[#71a9fe]">
                    RUNNING · {visibleRunning().length}
                  </Text>
                </View>
                <Each of={visibleRunning()} key={runningKey}>
                  {(row) => {
                    const meta = () => workspaceMeta(row().workspaceId);
                    const canStop = () => row().session.status === "running" || row().session.status === "dispatching";
                    return (
                      <View class="gap-1 border-b border-[#25252a] px-3 py-2">
                        <View class="flex-row items-center gap-1.5">
                          <Spinner size={11} color="#71a9fe" />
                          {meta().profile && (
                            <Text class="rounded bg-[#1a2740] px-1.5 py-0.5 text-[10px] font-medium text-[#7fb0ff]">{meta().profile}</Text>
                          )}
                          <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] text-[#a5a5b2]">
                            {meta().name}{meta().isCurrent ? " (current)" : ""}
                          </Text>
                          <Text class="shrink-0 font-mono text-[10px] text-[#8f8f9d]">{formatRelativeTime(row().createdAtMs)}</Text>
                        </View>
                        <Text class="text-[13px] font-medium text-[#eeeef1]">{row().title}</Text>
                        {row().detail && <Text class="text-[11px] leading-[15px] text-[#9a9aa7]">{row().detail}</Text>}
                        <View class="flex-row items-center gap-2">
                          <Text class="flex-1 font-mono text-[10px] font-semibold text-[#71a9fe]">{row().statusLabel}</Text>
                          {canStop() && (
                            <Button accessibilityLabel={`Stop ${row().title}`} disabled={busy()}
                              onPress={() => void perform(() => props.onStopAgent(row().session))}
                              class="rounded border border-[#303036] px-1.5 py-0.5 hover:bg-[#23232a]">
                              <Text class="text-[11px] text-[#c5c5d0]">Stop</Text>
                            </Button>
                          )}
                          <Button accessibilityLabel={`Jump to thread: ${row().title}`} disabled={busy()}
                            onPress={() => void openAgentTarget(row().session)}
                            class="rounded px-1.5 py-0.5 hover:bg-[#23232a]">
                            <Text class="text-[11px] text-[#c5c5d0]">Open →</Text>
                          </Button>
                        </View>
                      </View>
                    );
                  }}
                </Each>
              </View>
            )}

            {showUpdates() && (
              <View>
                <View class="flex-row items-center justify-between border-b border-[#25252a] bg-[#121215] px-3 py-1.5">
                  <Text class="font-mono text-[10px] font-semibold text-[#9a9aa7]">
                    {tab() === "inbox" ? "UNREAD UPDATES" : "UPDATES"} · {visibleUpdates().length}
                  </Text>
                  {!showAttention() && !showCompleted() && visibleRunning().length > 0 && (
                    <Button accessibilityLabel="Show running agents" onPress={() => tab.set("agents")}
                      class="flex-row items-center gap-1 rounded px-1 py-0.5 hover:bg-[#23232a]">
                      <Spinner size={9} color="#71a9fe" />
                      <Text class="font-mono text-[10px] text-[#71a9fe]">{visibleRunning().length} running</Text>
                    </Button>
                  )}
                </View>
                <Each of={visibleUpdates()} key={itemKey}>
                  {(item) => {
                    const meta = () => workspaceMeta(item().workspaceId);
                    return (
                      <View class="flex-row items-start gap-1 border-b border-[#25252a] px-2 py-1.5 last:border-transparent">
                        <Button accessibilityLabel={item().title} accessibilityHint={item().readAtMs ? item().body : `Unread. ${item().body}`}
                          disabled={busy()} onPress={() => void selectUpdate(item())}
                          class="min-w-0 flex-1 flex-row items-start gap-2 rounded px-1 py-1 hover:bg-[#1b1b20] focus-visible:bg-[#202027]">
                          <View class={`mt-[5px] h-[5px] w-[5px] shrink-0 rounded-[1px] ${item().readAtMs ? "bg-transparent" : "bg-[#6499fc]"}`} />
                          <View class="min-w-0 flex-1 gap-0.5">
                            <View class="flex-row items-center gap-1.5">
                              {meta().profile && (
                                <Text class="rounded bg-[#1a2740] px-1.5 py-0.5 text-[10px] font-medium text-[#7fb0ff]">{meta().profile}</Text>
                              )}
                              <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] text-[#9a9aa7]">
                                {meta().name}{meta().isCurrent ? " (current)" : ""}
                              </Text>
                              {item().resolvedAtMs > 0 && <Text class="text-[10px] text-[#9a9aa7]">Resolved</Text>}
                              <Text class="shrink-0 font-mono text-[10px] text-[#9a9aa7]">{formatRelativeTime(item().createdAtMs)}</Text>
                            </View>
                            <Text class="text-[13px] font-medium leading-[17px] text-[#eeeef1]">{item().title}</Text>
                            {item().body && <Text class="text-[12px] leading-[16px] text-[#9a9aa7]">{item().body}</Text>}
                          </View>
                        </Button>
                        <Button accessibilityLabel={`Mark ${item().title} as ${item().readAtMs ? "unread" : "read"}`} disabled={busy()}
                          onPress={() => void perform(() => props.store.markRead(item(), !item().readAtMs))}
                          class="mt-1 items-center justify-center rounded px-1.5 py-0.5 hover:bg-[#23232a]">
                          <Text class="text-[10px] text-[#97b9f7]">{item().readAtMs ? "Unread" : "Read"}</Text>
                        </Button>
                      </View>
                    );
                  }}
                </Each>
              </View>
            )}

            {isEmpty() && !combinedError() && (
              <View class="items-center gap-1.5 px-4 py-6">
                <Text class="text-center text-[12px] text-[#9a9aa7]">
                  {loading()
                    ? "Loading Inbox…"
                    : tab() === "agents"
                      ? otherWorkspacesOnly() ? "No agent activity in other workspaces" : "No agent sessions"
                      : "No unread notifications"}
                </Text>
                {visibleRunning().length > 0 && tab() === "inbox" && (
                  <Button accessibilityLabel="Show running agents" onPress={() => tab.set("agents")}
                    class="flex-row items-center gap-1 rounded px-2 py-1 hover:bg-[#23232a]">
                    <Spinner size={10} color="#71a9fe" />
                    <Text class="text-[11px] text-[#71a9fe]">{visibleRunning().length} running in {otherWorkspacesOnly() ? "other workspaces" : "all workspaces"}</Text>
                  </Button>
                )}
              </View>
            )}
          </View>
        </Scroll>

        {(props.store.nextPage() || props.agentStore.nextPage()) && (
          <Button
            accessibilityLabel="Load older Inbox items"
            disabled={loading() || props.store.loadingOlder() || props.agentStore.loadingOlder()}
            onPress={() => {
              if (tab() === "agents" && props.agentStore.nextPage()) void props.agentStore.loadOlder();
              else if (props.store.nextPage()) void props.store.loadOlder();
              else if (props.agentStore.nextPage()) void props.agentStore.loadOlder();
            }}
            class="h-8 items-center justify-center border-t border-[#25252a] hover:bg-[#1b1b20]"
          >
            <Text class="text-[11px] text-[#97b9f7]">
              {props.store.loadingOlder() || props.agentStore.loadingOlder() ? "Loading…" : "Load older items"}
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
      </View>
    </Popover>
  );
}
