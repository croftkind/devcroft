import { Scroll, Text, View, computed, signal, windowSize } from "nsh";
import { Button, Popover } from "nsh/base";
import type { InboxItemDto } from "devcroft-next/native";
import { formatRelativeTime } from "./hostUtils";
import type { InboxStore } from "./inboxStore";
import { Icon, toolbarButtonClass } from "./workspaceUI";

const filterClass = "h-5 items-center justify-center rounded-md px-1.5 hover:bg-[#1d1d23] selected:bg-[#1d1d23] focus-visible:bg-[#292932]";
const itemKey = (item: InboxItemDto) => item.inboxItemId;

export function WorkspaceInbox(props: {
  store: InboxStore;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  workspaceName: (id: string) => string;
}) {
  const unreadOnly = signal(false);
  const actionError = signal("");
  const busy = signal(false);
  const items = computed(() => unreadOnly()
    ? props.store.items().filter((item) => !item.readAtMs)
    : props.store.items());
  const count = props.store.unreadCount;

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

  const select = (item: InboxItemDto) => perform(async () => {
    if (!item.readAtMs) await props.store.markRead(item, true);
  });

  return (
    <Popover open={props.open} onOpenChange={({ open }) => { props.onOpenChange(open); actionError.set(""); }} align="end" offset={3}
      popupClass="overflow-hidden rounded-xl border border-[#303036] bg-[#151518] shadow-xl"
      popupStyle={{ width: Math.min(424, windowSize().width - 16) }}
      trigger={
        <Button accessibilityLabel="Inbox" accessibilityHint={`${count()} unread notifications`} class={toolbarButtonClass} selected={props.open}>
          <Icon name="inbox" size={13} />
          <Text class="text-[11px] text-[#b5b5c0]">Inbox</Text>
          {count() > 0 && <Text class="rounded bg-[#303036] px-1 text-[10px] font-semibold text-[#dddde5]">{count()}</Text>}
        </Button>
      }>
      <View>
        <View class="h-9 shrink-0 flex-row items-center gap-1.5 border-b border-[#25252a] bg-[#121215] px-3">
          <Text class="mr-0.5 text-[12px] font-semibold text-[#ededf1]">Global Inbox</Text>
          <Button accessibilityLabel="All inbox notifications" class={filterClass} selected={!unreadOnly()} onPress={() => unreadOnly.set(false)}>
            <Text class="text-[11px] text-[#c5c5d0]">All</Text>
          </Button>
          <Button accessibilityLabel="Unread inbox notifications" class={filterClass} selected={unreadOnly()} onPress={() => unreadOnly.set(true)}>
            <Text class="text-[11px] text-[#c5c5d0]">Unread</Text>
          </Button>
        </View>
        {(actionError() || props.store.error()) && (
          <Text role="alert" class="border-b border-[#25252a] px-3 py-2 text-[11px] text-[#f0a3a7]">
            {actionError() || props.store.error()}
          </Text>
        )}
        <Scroll accessibilityLabel="Inbox notifications" class="min-h-0 shrink"
          style={{ maxHeight: Math.min(430, windowSize().height - 120) }} scrollbar={false}>
          <View>
            <Each of={items()} key={itemKey}>
              {(item) => (
                <View class="flex-row items-start gap-1 border-b border-[#25252a] px-2 py-1.5 last:border-transparent">
                  <Button accessibilityLabel={item().title} accessibilityHint={item().readAtMs ? item().body : `Unread. ${item().body}`}
                    disabled={busy()} onPress={() => void select(item())}
                    class="min-w-0 flex-1 flex-row items-start gap-2 rounded px-1 py-1 hover:bg-[#1b1b20] focus-visible:bg-[#202027]">
                    <View class={`mt-[5px] h-[5px] w-[5px] shrink-0 rounded-[1px] ${item().readAtMs ? "bg-transparent" : "bg-[#6499fc]"}`} />
                    <View class="min-w-0 flex-1 gap-0.5">
                      <View class="flex-row items-center gap-2">
                        <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] text-[#9a9aa7]">{props.workspaceName(item().workspaceId)}</Text>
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
              )}
            </Each>
            {!items().length && !props.store.error() && (
              <Text class="px-4 py-6 text-center text-[12px] text-[#9a9aa7]">
                {props.store.loading() ? "Loading Inbox…" : unreadOnly() ? "No unread notifications on this page" : "No notifications"}
              </Text>
            )}
          </View>
        </Scroll>
        {props.store.nextPage() && (
          <Button accessibilityLabel="Load older Inbox items" disabled={props.store.loading() || props.store.loadingOlder()}
            onPress={() => void props.store.loadOlder()} class="h-8 items-center justify-center border-t border-[#25252a] hover:bg-[#1b1b20]">
            <Text class="text-[11px] text-[#97b9f7]">{props.store.loadingOlder() ? "Loading…" : "Load older items"}</Text>
          </Button>
        )}
      </View>
    </Popover>
  );
}
