import { Scroll, Text, View, computed, signal, windowSize } from "nsh";
import { Button, Popover } from "nsh/base";
import type { AgentSessionDto, InboxItemDto } from "devcroft-next/native";
import { formatRelativeTime } from "./hostUtils";
import type { InboxStore } from "./inboxStore";
import { Icon, toolbarButtonClass } from "./workspaceUI";

const filters = ["All", "Blocked", "Running", "Completed"] as const;
type Filter = typeof filters[number];
type AgentRow = {
  id: string;
  group: Exclude<Filter, "All">;
  status: string;
  detail: string;
  target: AgentSessionDto | InboxItemDto;
  canStop?: AgentSessionDto;
};

const colors = { Blocked: "#f6b64b", Running: "#71a9fe", Completed: "#44c797" };
const sessionStatuses: Record<string, string> = {
  dispatching: "Starting",
  running: "Running",
  waiting_for_input: "Needs input",
  cancelling: "Stopping",
};
const rowKey = (row: AgentRow) => row.id;

export function AgentSessions(props: {
  store: InboxStore;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  workspaceName: (id: string) => string;
  onOpen: (target: AgentRow["target"]) => Promise<void>;
  onStop: (session: AgentSessionDto) => Promise<unknown>;
}) {
  const filter = signal<Filter>("All");
  const busy = signal(false);
  const actionError = signal("");
  const rows = computed(() => {
    const { sessions, attention } = props.store.agents();
    const blocked: AgentRow[] = attention.map((item) => ({
      id: item.inboxItemId, group: "Blocked", status: "Needs attention", detail: item.body, target: item,
    }));
    const running: AgentRow[] = [];
    for (const session of sessions) {
      const waiting = session.status === "waiting_for_input";
      if (waiting && attention.some((item) => item.sourceKind === "runtime_request"
        && item.workspaceId === session.workspaceId && item.conversationId === session.conversationId)) continue;
      const row: AgentRow = {
        id: session.attemptId,
        group: waiting ? "Blocked" : "Running",
        status: sessionStatuses[session.status] ?? session.status,
        detail: [session.model, session.lockedRepos.length ? `Lock: ${session.lockedRepos.join(", ")}` : ""].filter(Boolean).join(" · "),
        target: session,
        canStop: session.status === "running" || session.status === "dispatching" ? session : undefined,
      };
      (waiting ? blocked : running).push(row);
    }
    const completed: AgentRow[] = props.store.items()
      .filter((item) => item.sourceKind === "attempt_completion")
      .map((item) => ({ id: item.inboxItemId, group: "Completed", status: "Completed", detail: item.body, target: item }));
    return { All: [...blocked, ...running, ...completed], Blocked: blocked, Running: running, Completed: completed };
  });
  const blockedCount = () => rows().Blocked.length;
  const runningCount = () => rows().Running.length;
  const visible = computed(() => rows()[filter()]);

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

  const jump = (target: AgentRow["target"]) => perform(async () => {
    if ("inboxItemId" in target && !target.readAtMs) await props.store.markRead(target, true);
    await props.onOpen(target);
    props.onOpenChange(false);
  });

  return (
    <Popover open={props.open} onOpenChange={({ open }) => { props.onOpenChange(open); actionError.set(""); }} align="end" offset={3}
      popupClass="overflow-hidden rounded-xl border border-[#303036] bg-[#151518] shadow-xl"
      popupStyle={{ width: Math.min(450, windowSize().width - 16) }}
      trigger={
        <Button accessibilityLabel="Agents" accessibilityHint={`${blockedCount()} blocked, ${runningCount()} live`} selected={props.open}
          class={`${toolbarButtonClass} ${blockedCount() ? "border-[#775218] bg-[#2c2110]" : ""}`}>
          <Icon name="agents" size={13} color={blockedCount() ? colors.Blocked : undefined} />
          <Text class="text-[11px] font-medium text-[#c6c6d0]">Agents</Text>
          {blockedCount() > 0 && <Text class="rounded bg-[#f6a91a] px-1 text-[10px] font-semibold text-[#221400]">{blockedCount()} blocked</Text>}
          {runningCount() > 0 && <Text class="text-[10px] text-[#9cc1fb]">{runningCount()} live</Text>}
        </Button>
      }>
      <View>
        <View class="h-9 shrink-0 flex-row items-center gap-1 border-b border-[#25252a] bg-[#121215] px-3">
          <Text class="mr-1 flex-1 text-[12px] font-semibold text-[#ededf1]">Agent Sessions</Text>
          {filters.map((status) => (
            <Button accessibilityLabel={`${status} agent sessions`} selected={filter() === status} onPress={() => filter.set(status)}
              class="h-5 items-center justify-center rounded-md px-1.5 hover:bg-[#1d1d23] selected:bg-[#1d1d23] focus-visible:bg-[#292932]">
              <Text class="text-[11px] text-[#c5c5d0]">{status}{status === "All" ? "" : ` ${rows()[status].length}`}</Text>
            </Button>
          ))}
        </View>
        {(actionError() || props.store.error()) && (
          <Text role="alert" class="border-b border-[#25252a] px-3 py-2 text-[11px] text-[#f0a3a7]">{actionError() || props.store.error()}</Text>
        )}
        <Scroll accessibilityLabel="Agent activity" class="min-h-0 shrink"
          style={{ maxHeight: Math.min(480, windowSize().height - 120) }} scrollbar={false}>
          <View>
            <Each of={visible()} key={rowKey}>
              {(row) => (
                <View class={`gap-1 border-b border-[#25252a] px-3 py-2 last:border-transparent ${row().group === "Blocked" ? "bg-[#201b16]" : ""}`}>
                  <View class="flex-row items-center gap-2">
                    <Icon name={row().group === "Blocked" ? "alert" : row().group === "Completed" ? "check" : "agents"}
                      size={12} color={colors[row().group]} />
                    <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] text-[#9a9aa7]">{props.workspaceName(row().target.workspaceId)}</Text>
                    <Text class="font-mono text-[10px] text-[#9a9aa7]">{formatRelativeTime(row().target.createdAtMs)}</Text>
                  </View>
                  <Text class="text-[13px] font-medium text-[#eeeef1]">{row().target.title}</Text>
                  {row().detail && <Text class="text-[11px] leading-[15px] text-[#9a9aa7]">{row().detail}</Text>}
                  <View class="flex-row items-center gap-2">
                    <Text class="flex-1 font-mono text-[10px] font-semibold" style={{ color: colors[row().group] }}>{row().status}</Text>
                    {row().canStop && (
                      <Button accessibilityLabel={`Stop ${row().target.title}`} disabled={busy()}
                        onPress={() => void perform(() => props.onStop(row().canStop!))}
                        class="rounded border border-[#303036] px-1.5 py-0.5 hover:bg-[#23232a]">
                        <Text class="text-[11px] text-[#c5c5d0]">Stop</Text>
                      </Button>
                    )}
                    <Button accessibilityLabel={`Jump to thread: ${row().target.title}`} disabled={busy()}
                      onPress={() => void jump(row().target)}
                      class="rounded px-1.5 py-0.5 hover:bg-[#23232a]">
                      <Text class="text-[11px] text-[#c5c5d0]">Jump to thread →</Text>
                    </Button>
                  </View>
                </View>
              )}
            </Each>
            {!visible().length && !props.store.error() && <Text class="px-4 py-6 text-center text-[12px] text-[#9a9aa7]">
              {props.store.loading() ? "Loading agent sessions…" : "No agent sessions"}
            </Text>}
          </View>
        </Scroll>
        {(filter() === "All" || filter() === "Completed") && props.store.nextPage() && (
          <Button accessibilityLabel="Load older agent sessions" disabled={props.store.loadingOlder()}
            onPress={() => void props.store.loadOlder()} class="h-8 items-center justify-center border-t border-[#25252a] hover:bg-[#1b1b20]">
            <Text class="text-[11px] text-[#97b9f7]">{props.store.loadingOlder() ? "Loading…" : "Load older sessions"}</Text>
          </Button>
        )}
      </View>
    </Popover>
  );
}
