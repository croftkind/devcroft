import { View, cleanup, effect, keymap, signal } from "nsh";
import { ShortcutInput } from "nsh/base";
import { Button } from "../../ui";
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
          <Text class="text-(length:--text-ui) font-semibold text-dev-foreground">Navigation Preset</Text>
          <Text class="text-xs leading-[18px] text-dev-muted">
            Choose between familiar non-modal desktop shortcuts and simplified modal Neovim navigation. Changes take effect immediately and persist locally.
          </Text>
        </View>

        <View class="flex-row flex-wrap gap-2.5">
          {PRESET_CARDS.map((card) => {
            const active = () => navigationPreset() === card.id;
            return (
              <Button embedded
                accessibilityLabel={`Keybinding preset: ${card.title}`}
                selected={active()}
                onPress={() => setNavigationPreset(card.id)}
                class="min-w-[220px] flex-1 items-start gap-1.5 rounded-xl border border-dev-outline bg-dev-canvas p-3.5 hover:bg-dev-hover selected:border-dev-link/35 selected:bg-dev-link/10"
              >
                <View class="w-full flex-row items-center justify-between gap-2">
                  <Text class={`text-(length:--text-ui) font-semibold ${active() ? "text-dev-foreground" : "text-dev-foreground"}`}>
                    {card.title}
                  </Text>
                  <View
                    class={`rounded-md border px-1.5 py-0.5 ${active() ? "border-dev-link/35 bg-dev-link/10" : "border-dev-outline bg-dev-card"}`}
                  >
                    <Text class={`font-mono text-(length:--text-meta) ${active() ? "font-semibold text-dev-link" : "text-dev-caption"}`}>
                      {active() ? "Active" : card.tagline}
                    </Text>
                  </View>
                </View>
                <Text class="text-xs leading-[17px] text-dev-muted">{card.description}</Text>
              </Button>
            );
          })}
        </View>
      </View>

      <View class={cardClass}>
        <View class="flex-row items-start justify-between gap-3">
          <View class="min-w-0 flex-1 gap-1">
            <Text class="text-(length:--text-ui) font-semibold text-dev-foreground">Terminal Escape Shortcut</Text>
            <Text class="text-xs leading-[18px] text-dev-muted">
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
              class="h-8 min-w-[96px] shrink-0 items-center justify-center rounded-lg border border-dev-link/35 bg-dev-link/10 px-3 font-mono text-(length:--text-meta) font-medium text-dev-link hover:bg-dev-link/20 focus:border-dev-link/35 focus:bg-dev-link/10 focus:text-dev-link"
            />
            <Button embedded
              accessibilityLabel="Reset terminal escape shortcut"
              disabled={terminalEscapeKey() === DEFAULT_TERMINAL_ESCAPE_KEY}
              onPress={() => applyTerminalEscape(DEFAULT_TERMINAL_ESCAPE_KEY)}
              class={secondaryBtnClass}
            >
              <Text class="text-xs font-medium text-dev-body">Reset</Text>
            </Button>
          </View>
        </View>

        <View class="flex-row flex-wrap gap-2">
          {TERMINAL_ESCAPE_PRESETS.map((opt) => {
            const active = () => terminalEscapeKey() === opt.key;
            return (
              <Button embedded
                accessibilityLabel={`Terminal escape preset: ${opt.key}`}
                selected={active()}
                onPress={() => applyTerminalEscape(opt.key)}
                class="min-w-[110px] flex-1 items-center gap-0.5 rounded-lg border border-dev-outline bg-dev-canvas px-3 py-2 hover:bg-dev-hover selected:border-dev-link/35 selected:bg-dev-link/10"
              >
                <Text class={`font-mono text-xs font-semibold ${active() ? "text-dev-foreground" : "text-dev-body"}`}>
                  {formatShortcutHint(opt.key)}
                </Text>
                <Text class={`font-mono text-(length:--text-meta) ${active() ? "text-dev-link" : "text-dev-caption"}`}>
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
          <Button embedded
            accessibilityLabel="Save custom terminal escape shortcut"
            onPress={() => applyTerminalEscape(escapeDraft())}
            class={secondaryBtnClass}
          >
            <Text class="text-xs font-medium text-dev-foreground">Apply</Text>
          </Button>
        </View>
        {escapeError() ? (
          <Text role="alert" class="text-xs text-dev-negative">{escapeError()}</Text>
        ) : (
          <Text class="font-mono text-(length:--text-meta) text-dev-caption">
            Active escape: {formatShortcutHint(terminalEscapeKey())} (plus Ctrl+\ Ctrl+n)
          </Text>
        )}
      </View>

      <View class={cardClass}>
        <View class="gap-1">
          <Text class="text-(length:--text-ui) font-semibold text-dev-foreground">
            Active Preset Reference ({navigationPreset() === "neovim" ? "Neovim" : "Default"})
          </Text>
          <Text class="text-xs leading-[18px] text-dev-muted">
            Press {navigationPreset() === "neovim" ? `? or ${keymap.label(keybindingsHelpShortcut)}` : keymap.label(keybindingsHelpShortcut)} for the full searchable cheat sheet.
          </Text>
        </View>

        <View class="gap-1.5 rounded-lg border border-dev-outline bg-dev-field p-3">
          {previewRows(navigationPreset(), terminalEscapeKey()).map((row) => (
            <View class="flex-row items-center justify-between gap-3 py-0.5">
              <Text class="text-xs text-dev-secondary">{row.action}</Text>
              <View class="rounded border border-dev-outline bg-dev-panel px-2 py-0.5">
                <Text class="font-mono text-(length:--text-meta) text-dev-link">{row.binding}</Text>
              </View>
            </View>
          ))}
        </View>
      </View>
    </View>
  );
}
