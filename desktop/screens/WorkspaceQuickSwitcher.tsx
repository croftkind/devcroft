import { Scroll, View, batch, cleanup, computed, effect, keymap, signal, windowSize, type InputRef, type ScrollRef, type ViewRef } from "nsh";
import { Text, Input } from "./fontScale";
import { Button, Dialog } from "nsh/base";
import { WikiHost } from "devcroft-next/native";
import { Icon, type IconName } from "./workspaceUI";

export const quickSwitcherShortcut = "mod+j";

type SwitcherEntry = {
  id: string;
  title: string;
  detail?: string;
  icon: IconName;
  status?: { label: string; color: string };
  open: () => void;
};

export type SwitcherGroup = { title: string; entries: SwitcherEntry[] };

export function WorkspaceQuickSwitcher(props: { groups: SwitcherGroup[]; onClose: () => void; onOpenWiki?: (slug: string) => void }) {
  const query = signal("");
  const selected = signal(0);
  const wikiEntries = signal<SwitcherEntry[]>([]);
  effect(() => {
    const term = query().trim();
    const open = props.onOpenWiki;
    wikiEntries.set([]);
    if (!term || !open) return;
    let active = true;
    const timer = setTimeout(() => {
      void WikiHost.search(term, "", 15).then((matches) => {
        if (!active) return;
        wikiEntries.set(matches.map((entry) => ({
          id: `wiki:${entry.slug}`, title: entry.title, detail: entry.slug,
          icon: "book", open: () => open(entry.slug),
        })));
      }).catch(() => {});
    }, 90);
    return () => { active = false; clearTimeout(timer); };
  });
  const groups = computed(() => {
    const words = query().toLowerCase().trim().split(/\s+/).filter(Boolean);
    const local = props.groups.map(({ title, entries }) => ({
      title,
      entries: entries.filter((entry) => {
        const text = `${title} ${entry.title} ${entry.detail ?? ""} ${entry.status?.label ?? ""}`.toLowerCase();
        return words.every((word) => text.includes(word));
      }),
    })).filter(({ entries }) => entries.length);
    return wikiEntries().length ? [...local, { title: "Wiki Pages", entries: wikiEntries() }] : local;
  });
  const results = computed(() => groups().flatMap(({ entries }) => entries));
  const selectedIndex = () => Math.min(selected(), results().length - 1);
  const active = () => results()[selectedIndex()];
  const rowRefs = new Map<string, ViewRef>();
  let input: InputRef | undefined;
  let list: ScrollRef | undefined;
  const top = () => Math.min(150, Math.round(windowSize().height * 0.12));

  const search = (value: string) => batch(() => {
    query.set(value);
    selected.set(0);
    list?.scrollTo({ y: 0, animated: false });
  });
  const move = (delta: number) => {
    const entries = results();
    if (!entries.length) return;
    const next = (selectedIndex() + delta + entries.length) % entries.length;
    selected.set(next);
    rowRefs.get(entries[next].id)?.reveal({ vertical: "nearest", animated: false });
    input?.focus();
  };
  const openEntry = (entry: SwitcherEntry | undefined) => batch(() => {
    if (!entry) return;
    props.onClose();
    entry.open();
  });
  cleanup(keymap.bind({ down: () => move(1), up: () => move(-1) }, { when: "always", overFocused: true, repeat: true }));

  return (
    <Dialog accessibilityLabel="Quick Switcher" animation="fade" class="absolute inset-0 items-center justify-start"
      style={{ paddingTop: top() }} backdropClass="bg-[#00000099]"
      onOpenChange={({ open }) => { if (!open) props.onClose(); }}>
      <View class="overflow-hidden rounded-xl border border-[#36363c] bg-[#151518] shadow-xl"
        style={{ width: Math.min(560, windowSize().width - 32), height: Math.min(500, windowSize().height - top() - 18) }}>
        <View class="h-[46px] shrink-0 flex-row items-center gap-2 border-b border-[#27272c] bg-[#121215] px-3">
          <Icon name="command" size={14} color="#83abf5" />
          <Input ref={(node) => { input = node; }} autoFocus autoCorrect={false} submitBehavior="submit" accessibilityLabel="Search Quick Switcher"
            class="h-full min-w-0 flex-1 text-[13px] text-[#ededf2] placeholder:text-[#898997]"
            placeholder="Jump to a workspace, thread, or Wiki page…"
            value={query()} onChange={({ value }) => search(value)} onSubmit={() => openEntry(active())} />
          <Button accessibilityLabel="Close Quick Switcher" class="justify-center rounded border border-[#29292f] px-1.5 py-0.5 hover:bg-[#222229]" onPress={props.onClose}>
            <Text class="font-mono text-[10px] text-[#9b9bab]">Esc</Text>
          </Button>
        </View>
        <Scroll ref={(node) => { list = node; }} accessibilityLabel="Quick Switcher results" class="min-h-0 flex-1" contentClass="px-1.5 pb-1.5">
          {groups().map(({ title, entries }) => (
            <View class="gap-0.5">
              <Text class="px-2.5 pb-1 pt-2.5 text-[10px] font-semibold uppercase text-[#858593]">{title}</Text>
              {entries.map((entry) => (
                <Button ref={(node) => { rowRefs.set(entry.id, node); }} accessibilityLabel={entry.title}
                  accessibilityHint={entry.detail} selected={active()?.id === entry.id} onPress={() => openEntry(entry)}
                  class="h-12 min-w-0 flex-row items-center gap-2.5 rounded-lg border border-transparent px-2.5 hover:bg-[#222227] selected:bg-[#202025] focus-visible:border-[#729ce3]">
                  <Icon name={entry.icon} size={13} color={active()?.id === entry.id ? "#cbcbd4" : "#898997"} />
                  <View class="min-w-0 flex-1 gap-0.5">
                    <Text class="line-clamp-1 text-[13px] text-[#ebebf0]">{entry.title}</Text>
                    {entry.detail && <Text class="line-clamp-1 font-mono text-[11px] text-[#8c8c9a]">{entry.detail}</Text>}
                  </View>
                  {entry.status && <Text class="shrink-0 font-mono text-[10px]" style={{ color: entry.status.color }}>{entry.status.label}</Text>}
                </Button>
              ))}
            </View>
          ))}
          {!groups().length && <Text class="px-3 py-5 text-[12px] text-[#a3a3b1]">No matching destinations</Text>}
        </Scroll>
        <View class="h-8 shrink-0 flex-row items-center justify-between gap-2 border-t border-[#27272c] bg-[#121215] px-3">
          <Text class="font-mono text-[10px] text-[#9393a1]">↑↓ navigate · ↵ jump</Text>
          <Text class="font-mono text-[10px] text-[#9393a1]">{keymap.label(quickSwitcherShortcut)} Quick Switcher</Text>
        </View>
      </View>
    </Dialog>
  );
}
