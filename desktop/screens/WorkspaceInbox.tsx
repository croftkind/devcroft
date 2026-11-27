import { Scroll, Text, View, batch, computed, signal, windowSize, type ScrollRef } from "nsh";
import { Button, Popover } from "nsh/base";
import { toolbarButtonClass } from "./WorkspaceActivity";
import { previewInbox, type InboxNotification } from "./workspacePreview";
import { Icon } from "./workspaceUI";

const pageSize = 6;
const filterClass = "h-5 items-center justify-center rounded-md px-1.5 hover:bg-[#1d1d23] selected:bg-[#1d1d23] focus-visible:bg-[#292932]";
const pageButtonClass = "h-5 min-w-[23px] items-center justify-center rounded-md border border-transparent px-1.5 hover:bg-[#1d1d23] selected:border-[#3a3a43] selected:bg-[#202026] focus-visible:border-[#729ce3]";

function NotificationRow(props: { notification: InboxNotification; unread: boolean; onPress: () => void }) {
  const item = props.notification;
  const work = item.category === "Work";
  return (
    <Button accessibilityLabel={item.title} accessibilityHint={props.unread ? `Unread. ${item.detail}` : item.detail} onPress={props.onPress}
      class="flex-row items-start gap-2 border-b border-[#25252a] px-3 py-2.5 last:border-transparent hover:bg-[#1b1b20] focus-visible:bg-[#202027]">
      <View class={`mt-[5px] h-[5px] w-[5px] shrink-0 rounded-[1px] ${props.unread ? "bg-[#6499fc]" : "bg-transparent"}`} />
      <View class="min-w-0 flex-1 gap-0.5">
        <View class="flex-row items-center gap-1.5">
          <Text class={`shrink-0 rounded border px-1 font-mono text-[10px] leading-[13px] ${work ? "border-[#2d466b] bg-[#19273a] text-[#86acf1]" : "border-[#493459] bg-[#271c32] text-[#c9a6e5]"}`}>{item.category}</Text>
          <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#9a9aa7]">{item.workspace}</Text>
          <Text class="shrink-0 font-mono text-[10px] text-[#777783]">{item.time}</Text>
        </View>
        <Text class="text-[13px] font-medium leading-[17px] text-[#eeeef1]">{item.title}</Text>
        <Text class="text-[12px] leading-[16px] text-[#8b8b99]">{item.detail}</Text>
      </View>
    </Button>
  );
}

export function WorkspaceInbox(props: { onOpenPullRequest: (id: string) => void }) {
  const open = signal(false);
  const unreadOnly = signal(false);
  const unread = signal(new Set(previewInbox.filter((item) => item.unread).map(({ id }) => id)));
  const page = signal(1);
  const items = computed(() => unreadOnly() ? previewInbox.filter(({ id }) => unread().has(id)) : previewInbox);
  const pageCount = () => Math.ceil(items().length / pageSize);
  const start = () => (page() - 1) * pageSize;
  const end = () => Math.min(start() + pageSize, items().length);
  let list: ScrollRef | undefined;

  const showPage = (next: number) => {
    page.set(next);
    list?.scrollTo({ y: 0, animated: false });
  };
  const filter = (next: boolean) => batch(() => {
    unreadOnly.set(next);
    showPage(1);
  });
  const select = (item: InboxNotification) => batch(() => {
    if (unread().has(item.id)) unread.set(new Set([...unread()].filter((id) => id !== item.id)));
    if (item.pullRequestId) {
      open.set(false);
      props.onOpenPullRequest(item.pullRequestId);
    }
  });

  return (
    <Popover open={open()} onOpenChange={({ open: next }) => open.set(next)} align="end" offset={3}
      popupClass="overflow-hidden rounded-xl border border-[#303036] bg-[#151518] shadow-xl"
      popupStyle={{ width: Math.min(424, windowSize().width - 16) }}
      trigger={
        <Button accessibilityLabel="Inbox" accessibilityHint={`${unread().size} unread notifications`} class={toolbarButtonClass} selected={open()}>
          <Icon name="inbox" size={13} />
          <Text class="text-[11px] text-[#b5b5c0]">Inbox</Text>
          {unread().size > 0 && <Text class="rounded bg-[#303036] px-1 text-[10px] font-semibold text-[#dddde5]">{unread().size}</Text>}
        </Button>
      }>
      <View>
        <View class="h-9 shrink-0 flex-row items-center gap-1.5 border-b border-[#25252a] bg-[#121215] px-3">
          <Text class="mr-0.5 text-[12px] font-semibold text-[#ededf1]">Global Inbox</Text>
          <Button accessibilityLabel="All inbox notifications" class={filterClass} selected={!unreadOnly()} onPress={() => filter(false)}>
            <Text class={`text-[11px] ${unreadOnly() ? "text-[#8e8e9d]" : "text-[#eeeef2]"}`}>All</Text>
          </Button>
          <Button accessibilityLabel="Unread inbox notifications" class={filterClass} selected={unreadOnly()} onPress={() => filter(true)}>
            <Text class={`text-[11px] ${unreadOnly() ? "text-[#eeeef2]" : "text-[#8e8e9d]"}`}>Unread</Text>
          </Button>
          <View class="flex-1" />
          <Button disabled={!unread().size} onPress={() => unread.set(new Set())}
            class="h-6 justify-center rounded-md px-0.5 hover:bg-[#1c2431] disabled:opacity-40 focus-visible:bg-[#222d40]">
            <Text class="text-[11px] text-[#83adfb]">Mark all read</Text>
          </Button>
        </View>
        <Scroll ref={(node) => { list = node; }} accessibilityLabel="Inbox notifications" class="min-h-0 shrink"
          style={{ maxHeight: windowSize().height - 120 }} scrollbar={false}>
          {items().slice(start(), end()).map((notification) => (
            <NotificationRow notification={notification} unread={unread().has(notification.id)} onPress={() => select(notification)} />
          ))}
          {!items().length && (
            <Text class="px-4 py-6 text-center text-[12px] text-[#9a9aa7]">No unread notifications</Text>
          )}
        </Scroll>
        <View class="h-[34px] shrink-0 flex-row items-center justify-between border-t border-[#25252a] bg-[#121215] px-3">
          <Text class="font-mono text-[10px] text-[#898997]">{items().length ? `${start() + 1}–${end()}` : "0"} of {items().length}</Text>
          <View class="flex-row items-center gap-1">
            <Button accessibilityLabel="Previous inbox page" disabled={page() === 1} onPress={() => showPage(page() - 1)}
              class={`${pageButtonClass} border-[#2b2b32] disabled:opacity-40`}>
              <Text class="text-[11px] text-[#d4d4de]">Prev</Text>
            </Button>
            {Array.from({ length: pageCount() }, (_, index) => index + 1).map((number) => (
              <Button accessibilityLabel={`Inbox page ${number}`} class={pageButtonClass} selected={page() === number} onPress={() => showPage(number)}>
                <Text class={`font-mono text-[10px] ${page() === number ? "font-semibold text-[#f1f1f5]" : "text-[#9292a0]"}`}>{number}</Text>
              </Button>
            ))}
            <Button accessibilityLabel="Next inbox page" disabled={page() >= pageCount()} onPress={() => showPage(page() + 1)}
              class={`${pageButtonClass} border-[#2b2b32] disabled:opacity-40`}>
              <Text class="text-[11px] text-[#d4d4de]">Next</Text>
            </Button>
          </View>
        </View>
      </View>
    </Popover>
  );
}
