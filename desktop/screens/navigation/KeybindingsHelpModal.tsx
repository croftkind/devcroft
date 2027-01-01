import { token, Scroll, View, cleanup, computed, keymap, signal, windowSize, type InputRef, type ScrollRef } from "nsh";
import { Button, Dialog, DialogSurface } from "../../ui";
import { Input, Text } from "../fontScale";
import { Icon } from "../workspaceUI";
import type { ActionCategory, ActionRegistry } from "./actionRegistry";
import {
  formatShortcutHint,
  navigationMode,
  navigationPreset,
  registerShortcutScope,
  terminalEscapeKey,
  type KeybindingPreset,
} from "./navigationStore";

type ShortcutRow = {
  title: string;
  subtitle?: string;
  binding: string;
  searchText: string;
};

type ShortcutSection = {
  title: string;
  rows: ShortcutRow[];
};

const CATEGORY_ORDER: ActionCategory[] = [
  "Navigation",
  "Search",
  "Surface",
  "Session",
  "Thread",
  "View",
  "Create",
  "Workspace",
  "App",
];

function buildModalModeSections(preset: KeybindingPreset, termEscape: string): ShortcutSection[] {
  if (preset !== "neovim") return [];
  const escapeBadge = formatShortcutHint(termEscape);

  const makeRows = (items: Array<[string, string, string?]>): ShortcutRow[] =>
    items.map(([title, binding, subtitle]) => ({
      title,
      binding,
      subtitle,
      searchText: `${title} ${binding} ${subtitle ?? ""}`.toLowerCase(),
    }));

  return [
    {
      title: "Neovim Pane & List Motions",
      rows: makeRows([
        ["Move cursor / scroll down & up", "j / k", "Supports numeric counts (e.g. 3j, 5k)"],
        ["Half-page down / up", "⌃D / ⌃U"],
        ["Jump to top / bottom", "gg / G"],
        ["Go to tab / surface", "gc · gt · gp · ga · gr · gd · ge", "Sessions · Tasks · PRs · Artifacts · Editor · Diff · Session Editor"],
        ["Command line", ":", ":sessions :tasks :prs :artifacts :editor :diff :term :focus :ws :settings :wiki :general :q"],
        ["Workspace switcher / Inbox / Usage", "w / m / u"],
        ["Spatial pane focus", "⌃H / ⌃J / ⌃K / ⌃L"],
        ["Collapse / expand or move pane", "h / l"],
        ["Activate item / open", "Enter / o"],
        ["Focus primary input (INSERT)", "i"],
        ["Return to NORMAL from INSERT", "Esc"],
        ["Filter active pane", "/"],
        ["Sidebar · Sessions / Tasks / PRs / Artifacts / Editor / Search", "c / t / p / a / r / s"],
        ["Sidebar · Diff / Rename / Archive session", "d / Shift+R / x"],
        ["New item in the active tab", "n", "New session, task, chat or Wiki page · Add PR"],
        ["Session · Chat / Diff / Editor / Model", "c / d / e / Shift+M"],
        ["Tasks · New subtask", "s"],
        ["Inspector · Threads / PRs / Artifacts", "c / p / a"],
        ["Approve once / Allow session / Deny", "y / a / Shift+N", "When an approval card is visible or focused"],
      ]),
    },
    {
      title: "Dialogs & Popovers",
      rows: makeRows([
        ["Inbox · Move / Open", "j/k · Enter"],
        ["Inbox · Mark read / Mark all read / Stop agent", "r · Shift+R · x"],
        ["Usage · Refresh / Move / Fold / Manage profiles", "r · j/k · o · p"],
        ["Model Picker · Model / Effort / Provider / Refresh", "j/k · h/l · p · r"],
        ["Workspace Switcher · New workspace / Settings", "Shift+W · ,"],
        ["Close dialog or popover", "Esc"],
      ]),
    },
    {
      title: "Terminal Mode (Ghostty PTY)",
      rows: makeRows([
        ["Switch repository / checkout", `${keymap.label("mod+shift+[")} / ${keymap.label("mod+shift+]")} · ${keymap.label("mod+shift+b")}`],
        ["New tab / Switch tab / Close tab", `${keymap.label("mod+t")} · ${keymap.label("mod+alt+[")}/${keymap.label("mod+alt+]")} · ${keymap.label("mod+shift+w")}`],
        ["Clear terminal screen", keymap.label("mod+shift+k")],
        ["Authentic Neovim terminal escape", "⌃\\ ⌃n", "Also accepts ⌃\\ n; other keys forward \\x1c raw"],
        ["Fast single-chord terminal escape", escapeBadge, "Customizable in Settings → Keybindings"],
      ]),
    },
    {
      title: "Editor, Diff & Wiki Vim",
      rows: makeRows([
        ["Word & line motions (<Editor>)", "w / b / e · 0 / ^ / $", "Available in <Editor>"],
        ["Paragraph & bracket jump", "{ / } · %"],
        ["Character find & repeat", "f / F / t / T · ; / ,"],
        ["Buffer search & word star", "/ · ? · n / N · *"],
        ["Visual & Visual-Line modes", "v / V", "In DiffView: j/k/gg/G extend, c attaches, y yanks"],
        ["Operators & text objects", "d / c / y + motion or iw / i\" / i( / i{ / i["],
        ["Line shortcuts & put", "dd / cc / yy / D / C · p / P · x / X · r · J"],
        ["Indent, comment, undo & fold", ">> / << · gcc · u / ⌃R · zc / zo / zM / zR"],
        ["Diff hunks, files & fold", "]c / [c · ]f / [f · za"],
        ["Ex commands", ":w · :q · :wq · :<line>"],
        [
          "Wiki <RichEditor> Vim",
          "h / j / k / l · w / b · 0 / ^ / $ · gg / G · ⌃D / ⌃U",
          "Insert & edits: i / I / a / A / o / O · dd · x · u / ⌃R · Esc",
        ],
      ]),
    },
  ];
}

export function KeybindingsHelpModal(props: {
  registry: ActionRegistry;
  onOpenSettings: () => void;
  onClose: () => void;
}) {
  const query = signal("");
  let filterRef: InputRef | undefined;
  let scrollRef: ScrollRef | undefined;
  let scrollY = 0;

  cleanup(
    keymap.bind(
      {
        j: () => {
          scrollY = Math.max(0, scrollY + 72);
          scrollRef?.scrollTo({ y: scrollY, animated: false });
        },
        k: () => {
          scrollY = Math.max(0, scrollY - 72);
          scrollRef?.scrollTo({ y: scrollY, animated: false });
        },
        "/": () => filterRef?.focus(),
        s: () => props.onOpenSettings(),
      },
      { when: "notEditing", overFocused: true, repeat: true },
    ),
  );

  cleanup(
    registerShortcutScope({
      id: "keybindings-help",
      allowGlobalActions: ["help.keybindings"],
      shortcuts: () => navigationMode() === "insert"
        ? { left: [], right: [{ key: "esc", label: "Close" }] }
        : {
            left: [
              { key: "/", label: "Filter" },
              { key: "j/k", label: "Scroll" },
              { key: "s", label: "Customize" },
            ],
            right: [{ key: "esc", label: "Close" }],
          },
    }),
  );

  const sections = computed<ShortcutSection[]>(() => {
    const preset = navigationPreset();
    const termEscape = terminalEscapeKey();
    const actions = props.registry.list({ includeUnavailable: true });

    const byCategory = new Map<ActionCategory, ShortcutRow[]>();
    for (const action of actions) {
      const binding = props.registry.shortcutLabel(action, preset);
      if (!binding) continue;
      const row: ShortcutRow = {
        title: action.title,
        subtitle: action.subtitle,
        binding,
        searchText: `${action.category} ${action.title} ${action.subtitle ?? ""} ${binding} ${(action.keywords ?? []).join(" ")}`.toLowerCase(),
      };
      const existing = byCategory.get(action.category) ?? [];
      existing.push(row);
      byCategory.set(action.category, existing);
    }

    const out: ShortcutSection[] = [];
    for (const category of CATEGORY_ORDER) {
      const rows = byCategory.get(category);
      if (rows?.length) {
        out.push({ title: category, rows });
      }
    }
    out.push(...buildModalModeSections(preset, termEscape));

    const q = query().trim().toLowerCase();
    if (!q) return out;
    const tokens = q.split(/\s+/).filter(Boolean);
    return out
      .map((section) => ({
        title: section.title,
        rows: section.rows.filter((row) =>
          tokens.every((tok) => row.searchText.includes(tok) || section.title.toLowerCase().includes(tok)),
        ),
      }))
      .filter((section) => section.rows.length > 0);
  });

  const top = () => Math.max(24, Math.min(72, Math.round(windowSize().height * 0.08)));

  return (
    <Dialog
      accessibilityLabel="Keyboard Shortcuts Help"
      class="absolute inset-0 items-center justify-start"
      style={{ paddingTop: top() }}
      backdropClass="bg-dev-scrim"
      onOpenChange={({ open }) => { if (!open) props.onClose(); }}
    >
      <DialogSurface
        style={{
          width: Math.min(720, windowSize().width - 32),
          height: Math.min(600, windowSize().height - top() - 24),
        }}
      >
        <View class="h-[48px] shrink-0 flex-row items-center justify-between gap-2 border-b border-dev-outline bg-dev-glass-hover px-4">
          <View class="flex-row items-center gap-2">
            <Icon name="command" size={14} color={token("dev-link")} />
            <Text class="text-sm font-semibold text-dev-foreground">Keyboard Shortcuts</Text>
            <View class="rounded-md border border-dev-link/35 bg-dev-link/10 px-2 py-0.5">
              <Text class="font-mono text-(length:--text-meta) font-semibold text-dev-link">
                {navigationPreset() === "neovim" ? "Neovim Preset" : "Default Preset"}
              </Text>
            </View>
          </View>
          <View class="flex-row items-center gap-1.5">
            <Button embedded
              accessibilityLabel="Open Keybindings Settings"
              class="h-6 items-center justify-center rounded-md border border-dev-outline bg-dev-card px-2 hover:bg-dev-glass-hover"
              onPress={props.onOpenSettings}
            >
              <Text class="text-xs font-medium text-dev-link">Customize…</Text>
            </Button>
            <Button embedded
              accessibilityLabel="Close Keyboard Shortcuts Help"
              class="h-6 items-center justify-center rounded border border-dev-outline px-1.5 hover:bg-dev-glass-hover"
              onPress={props.onClose}
            >
              <Text class="font-mono text-(length:--text-meta) text-dev-muted">Esc</Text>
            </Button>
          </View>
        </View>

        <View class="h-[40px] shrink-0 flex-row items-center gap-2 border-b border-dev-outline bg-dev-glass-hover px-3.5">
          <Icon name="search" size={12} color={token("dev-caption")} />
          <Input
            ref={(node) => { filterRef = node; }}
            accessibilityLabel="Filter keyboard shortcuts"
            autoCorrect={false}
            value={query()}
            onChange={({ value }) => query.set(value)}
            placeholder="Filter shortcuts by action, category, or key…"
            class="h-full min-w-0 flex-1 text-xs text-dev-foreground placeholder:text-dev-caption"
          />
          {query() ? (
            <Button embedded
              accessibilityLabel="Clear shortcut filter"
              class="rounded px-1.5 py-0.5 hover:bg-dev-glass-hover"
              onPress={() => query.set("")}
            >
              <Text class="font-mono text-(length:--text-meta) text-dev-muted">Clear</Text>
            </Button>
          ) : null}
        </View>

        <Scroll
          ref={(node) => { scrollRef = node; }}
          onScroll={({ offset }) => { scrollY = offset.y; }}
          accessibilityLabel="Keyboard shortcuts list"
          class="min-h-0 flex-1"
          contentClass="gap-4 p-4"
        >
          {sections().length === 0 ? (
            <Text class="py-8 text-center text-xs text-dev-muted">
              No shortcuts match "{query()}".
            </Text>
          ) : (
            sections().map((section) => (
              <View class="gap-1.5">
                <Text class="text-(length:--text-meta) font-semibold uppercase tracking-wide text-dev-muted">
                  {section.title}
                </Text>
                <View class="overflow-hidden rounded-lg border border-dev-outline bg-dev-glass-hover">
                  {section.rows.map((row, idx) => (
                    <View
                      class={`flex-row items-center justify-between gap-3 px-3 py-1.5 ${
                        idx > 0 ? "border-t border-dev-divider" : ""
                      }`}
                    >
                      <View class="min-w-0 flex-1">
                        <Text class="text-xs text-dev-foreground">{row.title}</Text>
                        {row.subtitle ? (
                          <Text class="text-(length:--text-meta) text-dev-caption">{row.subtitle}</Text>
                        ) : null}
                      </View>
                      <View class="shrink-0 rounded border border-dev-link/35 bg-dev-link/10 px-2 py-0.5">
                        <Text class="font-mono text-(length:--text-meta) font-medium text-dev-link">{row.binding}</Text>
                      </View>
                    </View>
                  ))}
                </View>
              </View>
            ))
          )}
        </Scroll>
      </DialogSurface>
    </Dialog>
  );
}
