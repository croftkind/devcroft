import { getConversationSnapshot } from "./conversationStream";
import { token, Scroll, View, computed, effect, keymap, signal, windowSize, type ViewRef } from "nsh";
import { activityBuckets } from "./SidebarConversationRow";
import { Text } from "./fontScale";
import { Badge, ToolbarIcon, Button, Popover, Tooltip } from "../ui";
import { ThreadHost, type AgentSessionDto, type InboxItemDto } from "devcroft/native";
import { formatRelativeTime, workspaceAccentColor } from "./hostUtils";
import type { InboxStore } from "./inboxStore";
import { registerShortcutScope, type StatusBarShortcut } from "./navigation/navigationStore";
import type { NotificationCenter } from "./notificationCenter";
import { Icon, Spinner, runningColor } from "./workspaceUI";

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

const actionClass = "rounded-lg focus-visible:bg-dev-glass-focus";
const rowClass = "rounded-lg hover:bg-dev-row-hover";
const statusClass = "size-4 shrink-0 self-start items-center justify-center";
const rowContentClass = "min-w-0 w-full gap-2 rounded-lg border-0 px-2 py-1.5 focus-visible:bg-dev-glass-focus";
const detailClass = "text-(length:--text-meta) font-normal text-muted-foreground";
const ageClass = "shrink-0 tabular-nums text-(length:--text-meta) font-normal";
const hoverActionClass = "pointer-events-none absolute right-1 top-1 z-10 rounded-md bg-accent px-1.5 opacity-0 group-hover:pointer-events-auto group-hover:opacity-100 focus-visible:pointer-events-auto focus-visible:opacity-100";

const attentionKey = (row: AttentionRow) => row.id;
const runningKey = (row: RunningRow) => row.id;
const itemKey = (item: InboxItemDto) => item.inboxItemId;

const sessionStatuses: Record<string, string> = {
  dispatching: "Starting",
  running: "",
  background_running: "",
  cancelling: "Stopping",
};

function RowTitle(props: { title: string }) {
  return (
    <Text class="min-w-0 flex-1 line-clamp-1 text-(length:--text-ui) font-medium text-foreground"
      tooltip={<Tooltip delay={600} class="max-w-80"><Text class="text-xs text-foreground">{props.title}</Text></Tooltip>}>
      {props.title}
    </Text>
  );
}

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
  today: Date;
  store: InboxStore;
  agentStore: InboxStore;
  currentWorkspaceId: () => string;
  notifications?: NotificationCenter;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  workspaceName: (id: string) => string;
  workspaceColor: (id: string) => string | undefined;
  currentSessionTitle: (sessionId: string) => string | undefined;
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
    getConversationSnapshot({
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

  const sessionKey = (item: InboxItemDto) => JSON.stringify([item.workspaceId, item.sessionId || item.conversationId]);
  const collapsed = signal(new Set<string>());
  const visible = (label: string) => !collapsed().has(label);
  const groups = computed(() => {
    const items: InboxItemDto[] = [];
    const loaded = new Set<string>();
    for (const item of merged()) {
      if (item.sourceKind === "attempt_completion") loaded.add(item.inboxItemId);
      else if (!requiresAction(item) && otherWorkspace(item.workspaceId)) items.push(item);
    }
    // A live thread replaces its earlier result, but can still publish a new reply while running in the background.
    const completions = props.agentStore.completions();
    const superseded = new Set<string>();
    for (const session of props.agentStore.agents().sessions) {
      const result = completions.get(session.conversationId);
      if (result && result.createdAtMs < session.createdAtMs) superseded.add(result.inboxItemId);
    }
    // Each conversation contributes only its latest turn. Prefer unseen siblings in the same session.
    const unreadBySession = new Map<string, InboxItemDto[]>();
    const readBySession = new Map<string, InboxItemDto>();
    const newestFirst = (a: InboxItemDto, b: InboxItemDto) =>
      b.createdAtMs - a.createdAtMs || b.inboxItemId.localeCompare(a.inboxItemId);
    for (const item of [...completions.values()].sort(newestFirst)) {
      if (item.resolvedAtMs || superseded.has(item.inboxItemId)) continue;
      const key = sessionKey(item);
      if (item.readAtMs) {
        if (loaded.has(item.inboxItemId) && !readBySession.has(key)) readBySession.set(key, item);
        continue;
      }
      const siblings = unreadBySession.get(key);
      if (siblings) siblings.push(item);
      else {
        unreadBySession.set(key, [item]);
        items.push(item);
      }
    }
    for (const [key, item] of readBySession) {
      if (!unreadBySession.has(key)) items.push(item);
    }
    items.sort((a, b) => Number(!!a.readAtMs) - Number(!!b.readAtMs) || newestFirst(a, b));
    return { items, unreadBySession };
  });
  const sections = computed(() => {
    const buckets = activityBuckets<InboxItemDto>(props.today, false);
    for (const item of groups().items) {
      buckets.find(bucket => item.createdAtMs >= bucket.since)!.items.push(item);
    }
    return buckets.filter(bucket => bucket.items.length);
  });
  const updates = computed(() => sections().flatMap(section => visible(section.label) ? section.items : []));
  const unread = computed(() => groups().items.filter(item => !item.readAtMs));
  const olderStore = computed(() => props.store.nextPage() ? props.store : props.agentStore);
  const badge = computed(() => allAttention().filter(row => otherWorkspace(row.workspaceId)).length + unread().length);
  const summary = computed(() => [
    allAttention().length && `${allAttention().length} urgent`,
    allRunning().length && `${allRunning().length} running`,
  ].filter(Boolean).join(" · "));
  const messageIds = computed(() => [
    ...(visible("Needs attention") ? allAttention().map(attentionKey) : []),
    ...(visible("Running now") ? running().map(runningKey) : []),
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
    if (!messageIds().includes(id)) return null;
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
      void perform(() => toggleUpdate(sel.item));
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

  const toggleUpdate = async (item: InboxItemDto) => {
    if (item.sourceKind !== "attempt_completion") return props.store.markRead(item, !item.readAtMs);
    const targets = item.readAtMs ? [item] : groups().unreadBySession.get(sessionKey(item)) ?? [item];
    for (const target of targets) await props.agentStore.markRead(target, !item.readAtMs);
  };
  const markVisibleRead = () => perform(async () => {
    for (const item of unread()) await toggleUpdate(item);
  });

  const workspaceLabel = (id: string) => id ? props.workspaceName(id) : "General Chat";
  const SectionHeader = (section: { label: string; count: number; running?: boolean; urgent?: boolean }) => (
    <View>
      <Button variant="ghost" size="xs" class={`${actionClass} group min-h-8 w-full border-0`}
        accessibilityLabel={`${visible(section.label) ? "Collapse" : "Expand"} ${section.label}`}
        onPress={() => collapsed.update(previous => {
          const next = new Set(previous);
          if (!next.delete(section.label)) next.add(section.label);
          return next;
        })}>
        <Text class="text-xs font-medium text-muted-foreground">{section.label}</Text>
        {section.running
          ? <Badge label={String(section.count)} tone="primary" class="min-w-5 rounded-full border-0 bg-dev-link/15 text-dev-link" />
          : <Text class={`tabular-nums text-(length:--text-meta) ${section.urgent ? "text-dev-caution" : "text-muted-foreground"}`}>{section.count}</Text>}
        <View class="flex-1" />
        <View testID={`inbox-chevron-${section.label}`} class="opacity-60 group-hover:opacity-100">
          <Icon name={visible(section.label) ? "chevron" : "chevronRight"} size={12} color={token("foreground")} />
        </View>
      </Button>
      {section.urgent && (
        <Button variant="ghost" size="xs" accessibilityLabel="Open next" disabled={busy()}
          class={`${actionClass} absolute right-7 top-1`} onPress={() => void openAgentTarget(allAttention()[0].target)}>
          <Text class="text-xs text-ring">Open next</Text>
        </Button>
      )}
    </View>
  );

  const WorkspaceLabel = (row: { id: string; repos?: string[] }) => {
    const label = () => {
      const name = workspaceLabel(row.id);
      const repos = row.repos;
      if (!repos?.length || (repos.length === 1 && repos[0].toLowerCase() === name.toLowerCase())) return name;
      return `${name} / ${repos.join(", ")}`;
    };
    return (
      <View class="min-w-0 shrink flex-row items-center gap-1">
        <Icon name="folder" size={12} color={props.workspaceColor(row.id) || workspaceAccentColor(row.id)} />
        <Text class="min-w-0 shrink line-clamp-1 text-xs font-normal text-muted-foreground">{label()}</Text>
      </View>
    );
  };

  const UpdateRow = (rowProps: { item: InboxItemDto }) => {
    const item = () => rowProps.item;
    const completed = () => item().sourceKind === "attempt_completion";
    const title = () => completed() && !otherWorkspace(item().workspaceId)
      ? props.currentSessionTitle(item().sessionId) || item().title
      : item().title;
    const unread = () => !item().readAtMs;
    const markRead = () => perform(() => toggleUpdate(item()));
    const detail = () => item().body.replace(/!?\[([^\]]*)\]\([^)]+\)/g, "$1")
      .replace(/(^|\n)\s*(?:#{1,6}|[-*>])\s+/g, " ").replace(/(\*\*|__|~~|`+)/g, "").replace(/\s+/g, " ").trim();

    return (
      <View onFocusIn={() => cursor.set(itemKey(item()))} class={`group ${rowClass}`}>
        <Button variant="ghost" size="xs" ref={messageRef(itemKey(item()))}
          accessibilityLabel={completed() ? `Jump to thread: ${title()}` : title()}
          accessibilityHint={[workspaceLabel(item().workspaceId), detail()].filter(Boolean).join(" · ")}
          disabled={busy()} onPress={() => void (completed() ? openAgentTarget(item()) : selectUpdate(item()))}
          class={rowContentClass}>
          <View class={statusClass} accessibilityElementsHidden>
            {item().severity === "error" ? <Icon name="alert" size={12} color={token("dev-negative")} />
              : unread() && <View testID="inbox-unread-dot" class="size-2 rounded-full bg-dev-link" />}
          </View>
          <View class="min-w-0 flex-1 gap-0.5">
            <View class="min-w-0 flex-row items-center gap-1">
              <RowTitle title={title()} />
              <Text class={`${ageClass} text-muted-foreground group-hover:opacity-0`}>{formatRelativeTime(item().createdAtMs)}</Text>
            </View>
            <WorkspaceLabel id={item().workspaceId} />
            {unread() && detail() && <Text class={`line-clamp-1 ${detailClass}`}>{detail()}</Text>}
          </View>
        </Button>
        <Button iconOnly variant="ghost" size="xs" accessibilityLabel={`Mark ${title()} as ${unread() ? "read" : "unread"}`}
          disabled={busy()} onPress={() => void markRead()} class={hoverActionClass}>
          <Icon name={unread() ? "check" : "inbox"} size={11} color={token("dev-secondary")} />
        </Button>
      </View>
    );
  };

  return (
    <Popover open={props.open} onOpenChange={({ open }) => { props.onOpenChange(open); actionError.set(""); }}
      placement="bottom" align="end" offset={10}
      popupWidth={Math.min(420, windowSize().width - 16)}
      trigger={
        <Button variant="ghost" size="xs"
          accessibilityLabel="Inbox"
          accessibilityHint={summary()}
          tooltip={<Tooltip><Text class="text-xs text-foreground">{summary() ? `Inbox · ${summary()}` : "Inbox"}</Text></Tooltip>}
          selected={props.open}
          class="h-7 min-w-7 rounded-full px-1.5 hover:bg-dev-glass-hover selected:bg-dev-glass-selected active:bg-dev-glass-pressed"
        >
          <ToolbarIcon name="inbox" color={allAttention().length ? token("dev-negative") : undefined} />
          {badge() > 0 && <Text class="tabular-nums text-(length:--text-meta) text-dev-secondary">{badge()}</Text>}
          {allRunning().length > 0 && (
            <View class="ml-1 flex-row items-center gap-0.5">
              <Spinner size={12} color={runningColor()} label={`${allRunning().length} running`} />
              <Text class="tabular-nums text-(length:--text-meta)" style={{ color: runningColor() }}>{allRunning().length}</Text>
            </View>
          )}
        </Button>
      }>
      <View testID="inbox-popover">
        <View class="min-h-9 flex-row items-center gap-2 pl-2">
          <Text class="flex-1 text-(length:--text-heading) font-semibold text-foreground">Inbox</Text>
          {unread().length > 0 && (
            <Button variant="ghost" size="xs" accessibilityLabel="Mark visible Inbox updates read" disabled={busy()}
              onPress={() => void markVisibleRead()} class={actionClass}>
              <Text class="text-xs font-medium text-dev-link">Mark all read</Text>
            </Button>
          )}
        </View>

        {combinedError() && (
          <Text role="alert" class="border-b border-dev-divider px-3 py-2 text-xs text-dev-negative">
            {combinedError()}
          </Text>
        )}

        <Scroll accessibilityLabel="Inbox notifications" class="min-h-0 shrink" contentClass="gap-1"
          style={{ maxHeight: Math.min(512, Math.max(72, windowSize().height - 150)) }}>
          {allAttention().length > 0 && (
            <View>
              <SectionHeader label="Needs attention" count={allAttention().length} urgent />
              <Each of={visible("Needs attention") ? allAttention() : []} key={attentionKey}>
                {(row) => (
                  <View onFocusIn={() => cursor.set(attentionKey(row()))}>
                    <Button variant="ghost" size="xs" ref={messageRef(attentionKey(row()))}
                      accessibilityLabel={`Review: ${row().title}`} accessibilityHint={row().detail || row().statusLabel} disabled={busy()}
                      onPress={() => void openAgentTarget(row().target)} class={`${rowClass} ${rowContentClass}`}>
                      <View class={statusClass} accessibilityElementsHidden>
                        {row().critical ? <Icon name="alert" size={11} color={token("dev-negative")} /> : <Icon name={row().statusLabel === "Approval needed" ? "shield" : "branch"} size={12} color={token("dev-caution")} />}
                      </View>
                      <View class="min-w-0 flex-1 gap-0.5">
                        <View class="min-w-0 flex-row items-center gap-1">
                          <RowTitle title={row().title} />
                        </View>
                        <View class="min-w-0 flex-row items-center gap-1">
                          <Text class="shrink-0 text-xs" style={{ color: row().critical ? token("dev-negative") : token("dev-caution") }}>{row().statusLabel}</Text>
                          <WorkspaceLabel id={row().workspaceId} />
                          <Text class={`${ageClass} text-muted-foreground`}>· {formatRelativeTime(row().createdAtMs)}</Text>
                        </View>
                      </View>
                      <Text class="shrink-0 text-xs font-medium" style={{ color: row().critical ? token("dev-negative") : token("dev-caution") }}>
                        {row().critical ? "Inspect" : "Open"}
                      </Text>
                    </Button>
                    {requestKinds().get(row().id) === "permission" && (
                      <View class="flex-row justify-end gap-2 py-1">
                        <Button variant="ghost" size="xs" accessibilityLabel={`Deny: ${row().title}`} disabled={busy()} class={actionClass}
                          onPress={() => void answer(row().target, "deny")}><Text class="text-xs text-dev-error">Deny</Text></Button>
                        <Button variant="ghost" size="xs" accessibilityLabel={`Allow: ${row().title}`} disabled={busy()} class={actionClass}
                          onPress={() => void answer(row().target, "allow")}><Text class="text-xs text-foreground">Allow</Text></Button>
                      </View>
                    )}
                  </View>
                )}
              </Each>
            </View>
          )}

          {running().length > 0 && (
            <View class="rounded-xl corner-squircle bg-dev-link/6 pb-1">
              <SectionHeader label="Running now" count={allRunning().length} running />
              <Each of={visible("Running now") ? running() : []} key={runningKey}>
                {(row) => {
                  const canStop = () => row().session.status === "running" || row().session.status === "dispatching";
                  return (
                    <View onFocusIn={() => cursor.set(runningKey(row()))} class={`group ${rowClass}`}>
                      <Button variant="ghost" size="xs" ref={messageRef(runningKey(row()))}
                        accessibilityLabel={`Jump to thread: ${row().title}`} disabled={busy()}
                        onPress={() => void openAgentTarget(row().session)} class={rowContentClass}>
                        <View testID="inbox-running-spinner" accessibilityElementsHidden class={statusClass}>
                          <Spinner size={12} color={runningColor()} />
                        </View>
                        <View class="min-w-0 flex-1 gap-0.5">
                          <View class="min-w-0 flex-row items-center gap-1">
                            <RowTitle title={row().title} />
                            <Text class={`${ageClass} text-dev-link/85 ${canStop() ? "group-hover:opacity-0" : ""}`}>{elapsed(row().createdAtMs)}</Text>
                          </View>
                          <View class="min-w-0 flex-row items-center gap-1">
                            {row().statusLabel && (
                              <Text class="shrink-0 text-xs" style={{ color: runningColor() }}>{row().statusLabel}</Text>
                            )}
                            <WorkspaceLabel id={row().workspaceId} repos={row().session.lockedRepos} />
                          </View>
                        </View>
                      </Button>
                      {canStop() && (
                        <Button variant="ghost" size="xs" accessibilityLabel={`Stop ${row().title}`} disabled={busy()}
                          onPress={() => void perform(() => props.onStopAgent(row().session))} class={hoverActionClass}>
                          <Text class="text-(length:--text-meta) text-dev-secondary">Stop</Text>
                        </Button>
                      )}
                    </View>
                  );
                }}
              </Each>
              {visible("Running now") && allRunning().length > RUNNING_PREVIEW && (
                <Button accessibilityLabel={expanded() ? "Show fewer running" : "Show more running"} variant="ghost" size="xs" class={actionClass} onPress={() => expanded.set(!expanded())}>
                  <Text class="text-(length:--text-meta) text-muted-foreground">
                    {expanded() ? "Show fewer running" : `Show ${allRunning().length - RUNNING_PREVIEW} more running`}
                  </Text>
                </Button>
              )}
            </View>
          )}

          <Each of={sections()} key={section => section.label}>
            {(section) => (
              <View class="border-t border-dev-divider/70">
                <SectionHeader label={section().label} count={section().items.length} />
                <Each of={visible(section().label) ? section().items : []} key={itemKey}>
                  {(item) => <UpdateRow item={item()} />}
                </Each>
              </View>
            )}
          </Each>

          {!allAttention().length && !running().length && !sections().length && !combinedError() && (
            <Text class="px-4 py-6 text-center text-xs text-muted-foreground">
              {loading() ? "Loading Inbox…" : "No notifications"}
            </Text>
          )}

          {olderStore().nextPage() && (
            <Button variant="ghost" size="xs"
              accessibilityLabel="Load older Inbox items"
              disabled={loading() || olderStore().loadingOlder()}
              onPress={() => void olderStore().loadOlder()}
              class="h-8 items-center justify-center border-t border-dev-divider hover:bg-dev-glass-hover"
            >
              <Text class="text-xs text-ring">
                {olderStore().loadingOlder() ? "Loading…" : "Load older items"}
              </Text>
            </Button>
          )}

          {props.notifications && props.notifications.permission() === "default" && (
            <View class="flex-row items-center justify-between gap-2 border-t border-dev-divider px-2 py-2">
              <Text class="min-w-0 flex-1 text-xs text-muted-foreground">Enable macOS notifications for background alerts</Text>
              <Button variant="ghost" size="xs" accessibilityLabel="Enable desktop notifications" onPress={() => void props.notifications?.requestPermission()}
                class={actionClass}>
                <Text class="text-xs font-medium text-ring">Enable</Text>
              </Button>
            </View>
          )}
          {props.notifications && props.notifications.permission() === "denied" && (
            <View class="border-t border-dev-divider px-2 py-1.5">
              <Text class="text-xs text-muted-foreground">Desktop alerts are off in System Settings. In-app feeds stay active.</Text>
            </View>
          )}
        </Scroll>
      </View>
    </Popover>
  );
}
