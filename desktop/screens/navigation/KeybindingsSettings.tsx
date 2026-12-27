import { View, cleanup, effect, keymap, signal } from "nsh";
import { Button, ShortcutInput } from "nsh/base";
import { Input, Text } from "../fontScale";
import { commandPaletteShortcut } from "./CommandPalette";
import {
  DEFAULT_TERMINAL_ESCAPE_KEY,
  TERMINAL_ESCAPE_PRESETS,
  formatShortcutHint,
  keybindingsHelpShortcut,
  navigationPreset,
  setNavigationPreset,
  setRecordingShortcut,
  setTerminalEscapeKey,
  terminalShortcut,
  terminalEscapeKey,
  type KeybindingPreset,
} from "./navigationStore";

const cardClass = "gap-4 rounded-xl corner-squircle border border-border bg-card p-4";
const monoInputClass = "min-h-9 rounded-(--radius) corner-squircle border border-input bg-dev-field px-3 font-mono text-xs text-foreground placeholder:text-muted-foreground focus:border-ring";
const secondaryBtnClass = "min-h-8 shrink-0 flex-row items-center justify-center gap-1.5 rounded-(--radius) corner-squircle border border-input bg-secondary px-3 text-secondary-foreground hover:bg-accent disabled:opacity-45";

const PRESET_CARDS: {
  id: KeybindingPreset;
  title: string;
  tagline: string;
  description: string;
}[] = [
  {
    id: "default",
    title: "Default",
    tagline: "Non-modal desktop shortcuts",
    description:
      "Familiar macOS/desktop shortcuts (⌘K Command Palette, ⌘P Quick Open, ⌘F Filter, ⌘[/⌘] Back/Forward, ⌘B Sidebar, ⌘/ Terminal) with zero modal chrome.",
  },
  {
    id: "neovim",
    title: "Neovim",
    tagline: "Simplified modal navigation",
    description:
      "NORMAL, INSERT, TERMINAL, and Editor Vim modes with a live bottom bar showing every available shortcut for the active pane, dialog, or mode.",
  },
];

function previewRows(preset: KeybindingPreset, termEscape: string): { action: string; binding: string }[] {
  const escapeBadge = formatShortcutHint(termEscape);
  if (preset === "neovim") {
    return [
      { action: "Toggle Terminal", binding: `t · ${keymap.label(terminalShortcut)}` },
      { action: "Command Palette / Command Mode", binding: `${keymap.label(commandPaletteShortcut)} · :` },
      { action: "Keyboard Shortcuts Help", binding: `? · ${keymap.label(keybindingsHelpShortcut)}` },
      { action: "Quick Open / Code Search", binding: `${keymap.label("mod+p")} · ${keymap.label("mod+shift+f")}` },
      { action: "Jump Back / Forward / Alt", binding: "⌃O · ⌃I · ⌃6" },
      { action: "Spatial Pane Focus", binding: "⌃H · ⌃J · ⌃K · ⌃L" },
      { action: "Workspace / Inbox / Usage", binding: "w · m · u" },
      { action: "Session Diff / Editor", binding: "d · e" },
      { action: "Sidebar / Inspector", binding: `${keymap.label("mod+b")} · ${keymap.label("mod+\\")}` },
      { action: "Terminal Repo / Tab Switch", binding: `${keymap.label("mod+shift+[")}/${keymap.label("mod+shift+]")} · ${keymap.label("mod+t")}` },
      { action: "Terminal Escape", binding: `⌃\\ ⌃n · ${escapeBadge}` },
    ];
  }
  return [
    { action: "Command Palette", binding: keymap.label(commandPaletteShortcut) },
    { action: "Command Mode (>)", binding: keymap.label("mod+shift+p") },
    { action: "Keyboard Shortcuts Help", binding: keymap.label(keybindingsHelpShortcut) },
    { action: "Quick Open / Code Search", binding: `${keymap.label("mod+p")} · ${keymap.label("mod+shift+f")}` },
    { action: "Filter in Active Pane", binding: keymap.label("mod+f") },
    { action: "Back / Forward", binding: `${keymap.label("mod+[")} · ${keymap.label("mod+]")}` },
    { action: "Inbox / Usage / Workspace Switcher", binding: ["mod+shift+i", "mod+shift+u", "mod+shift+o"].map((key) => keymap.label(key)).join(" · ") },
    { action: "Terminal", binding: `${keymap.label(terminalShortcut)}` },
    { action: "Sidebar / Inspector", binding: `${keymap.label("mod+b")} · ${keymap.label("mod+\\")}` },
    { action: "New Session", binding: keymap.label("mod+n") },
  ];
}

export function KeybindingsSettings() {
  const escapeDraft = signal(terminalEscapeKey());
  const escapeError = signal("");
  const recordingEscape = signal(false);

  effect(() => {
    setRecordingShortcut(recordingEscape());
  });

  cleanup(() => {
    recordingEscape.set(false);
    setRecordingShortcut(false);
  });

  effect(() => {
    escapeDraft.set(terminalEscapeKey());
    escapeError.set("");
  });

  const applyTerminalEscape = (raw: string) => {
    const res = setTerminalEscapeKey(raw);
    if (!res.ok) {
      escapeError.set(res.error);
      return;
    }
    escapeError.set("");
    escapeDraft.set(res.key);
  };

  return (
    <View class="gap-4">
      <View class={cardClass}>
        <View class="gap-1">
          <Text class="text-[13px] font-semibold text-[#ededf2]">Navigation Preset</Text>
          <Text class="text-[12px] leading-[18px] text-[#9b9ba9]">
            Choose between familiar non-modal desktop shortcuts and simplified modal Neovim navigation. Changes take effect immediately and persist locally.
          </Text>
        </View>

        <View class="flex-row flex-wrap gap-2.5">
          {PRESET_CARDS.map((card) => {
            const active = () => navigationPreset() === card.id;
            return (
              <Button
                accessibilityLabel={`Keybinding preset: ${card.title}`}
                selected={active()}
                onPress={() => setNavigationPreset(card.id)}
                class="min-w-[220px] flex-1 items-start gap-1.5 rounded-xl border border-[#262630] bg-[#0e0e12] p-3.5 hover:bg-[#15151c] selected:border-[#4f7ce0] selected:bg-[#131d33]"
              >
                <View class="w-full flex-row items-center justify-between gap-2">
                  <Text class={`text-[13px] font-semibold ${active() ? "text-[#f2f5ff]" : "text-[#e2e2ea]"}`}>
                    {card.title}
                  </Text>
                  <View
                    class={`rounded-md border px-1.5 py-0.5 ${active() ? "border-[#4c76d4] bg-[#1a2b4d]" : "border-[#2a2a34] bg-[#16161c]"}`}
                  >
                    <Text class={`font-mono text-[10px] ${active() ? "font-semibold text-[#9ec0ff]" : "text-[#7c7c8a]"}`}>
                      {active() ? "Active" : card.tagline}
                    </Text>
                  </View>
                </View>
                <Text class="text-[11.5px] leading-[17px] text-[#9c9caa]">{card.description}</Text>
              </Button>
            );
          })}
        </View>
      </View>

      <View class={cardClass}>
        <View class="flex-row items-start justify-between gap-3">
          <View class="min-w-0 flex-1 gap-1">
            <Text class="text-[13px] font-semibold text-[#ededf2]">Terminal Escape Shortcut</Text>
            <Text class="text-[12px] leading-[18px] text-[#9b9ba9]">
              Fast single-chord escape out of TERMINAL mode back to NORMAL mode. Authentic Neovim Ctrl+\ Ctrl+n always stays enabled alongside this shortcut.
            </Text>
          </View>
          <View class="flex-row items-center gap-1.5">
            <ShortcutInput
              accessibilityLabel="Record terminal escape shortcut"
              value={terminalEscapeKey()}
              placeholder="Press shortcut…"
              onFocus={() => {
                escapeError.set("");
                recordingEscape.set(true);
              }}
              onBlur={() => {
                recordingEscape.set(false);
              }}
              onChange={({ value }) => {
                if (!value) {
                  applyTerminalEscape(DEFAULT_TERMINAL_ESCAPE_KEY);
                  return;
                }
                applyTerminalEscape(value);
              }}
              class="h-8 min-w-[96px] shrink-0 items-center justify-center rounded-lg border border-[#324670] bg-[#142038] px-3 font-mono text-[11.5px] font-medium text-[#b8d2ff] hover:bg-[#1a2b4d] focus:border-[#5f8df0] focus:bg-[#162442] focus:text-[#cde0ff]"
            />
            <Button
              accessibilityLabel="Reset terminal escape shortcut"
              disabled={terminalEscapeKey() === DEFAULT_TERMINAL_ESCAPE_KEY}
              onPress={() => applyTerminalEscape(DEFAULT_TERMINAL_ESCAPE_KEY)}
              class={secondaryBtnClass}
            >
              <Text class="text-[11.5px] font-medium text-[#d4d4de]">Reset</Text>
            </Button>
          </View>
        </View>

        <View class="flex-row flex-wrap gap-2">
          {TERMINAL_ESCAPE_PRESETS.map((opt) => {
            const active = () => terminalEscapeKey() === opt.key;
            return (
              <Button
                accessibilityLabel={`Terminal escape preset: ${opt.key}`}
                selected={active()}
                onPress={() => applyTerminalEscape(opt.key)}
                class="min-w-[110px] flex-1 items-center gap-0.5 rounded-lg border border-[#262630] bg-[#0e0e12] px-3 py-2 hover:bg-[#16161d] selected:border-[#4f7ce0] selected:bg-[#142038]"
              >
                <Text class={`font-mono text-[12px] font-semibold ${active() ? "text-[#f2f5ff]" : "text-[#d4d4de]"}`}>
                  {formatShortcutHint(opt.key)}
                </Text>
                <Text class={`font-mono text-[10px] ${active() ? "text-[#8cb4ff]" : "text-[#7c7c8a]"}`}>
                  {opt.key}
                </Text>
              </Button>
            );
          })}
        </View>

        <View class="flex-row items-center gap-2">
          <Input
            accessibilityLabel="Custom terminal escape shortcut"
            value={escapeDraft()}
            onChange={({ value }) => {
              escapeDraft.set(value);
              escapeError.set("");
            }}
            onSubmit={() => applyTerminalEscape(escapeDraft())}
            placeholder="e.g. mod+escape, ctrl+escape"
            autoCorrect={false}
            autoCapitalize="none"
            class={`${monoInputClass} min-w-0 flex-1`}
          />
          <Button
            accessibilityLabel="Save custom terminal escape shortcut"
            onPress={() => applyTerminalEscape(escapeDraft())}
            class={secondaryBtnClass}
          >
            <Text class="text-[11.5px] font-medium text-[#e4e4ee]">Apply</Text>
          </Button>
        </View>
        {escapeError() ? (
          <Text role="alert" class="text-[11.5px] text-[#f09a9e]">{escapeError()}</Text>
        ) : (
          <Text class="font-mono text-[11px] text-[#7c7c8a]">
            Active escape: {formatShortcutHint(terminalEscapeKey())} (plus Ctrl+\ Ctrl+n)
          </Text>
        )}
      </View>

      <View class={cardClass}>
        <View class="gap-1">
          <Text class="text-[13px] font-semibold text-[#ededf2]">
            Active Preset Reference ({navigationPreset() === "neovim" ? "Neovim" : "Default"})
          </Text>
          <Text class="text-[12px] leading-[18px] text-[#9b9ba9]">
            Press {navigationPreset() === "neovim" ? `? or ${keymap.label(keybindingsHelpShortcut)}` : keymap.label(keybindingsHelpShortcut)} for the full searchable cheat sheet.
          </Text>
        </View>

        <View class="gap-1.5 rounded-lg border border-[#22222a] bg-[#0b0b0e] p-3">
          {previewRows(navigationPreset(), terminalEscapeKey()).map((row) => (
            <View class="flex-row items-center justify-between gap-3 py-0.5">
              <Text class="text-[12px] text-[#c4c4d0]">{row.action}</Text>
              <View class="rounded border border-[#2a2a34] bg-[#14141a] px-2 py-0.5">
                <Text class="font-mono text-[11px] text-[#9ec0ff]">{row.binding}</Text>
              </View>
            </View>
          ))}
        </View>
      </View>
    </View>
  );
}
