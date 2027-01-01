import { token, View, cleanup, effect, keymap, signal } from "nsh";
import { ShortcutInput } from "nsh/base";
import { Button, Icon, Input, SettingPresets, SettingRow, Surface, Toggle } from "../../ui";
import { Text } from "../fontScale";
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

const PRESET_CARDS = [
  {
    id: "default",
    title: "Default",
    icon: "command",
    description: "Use familiar macOS shortcuts across all panes.",
  },
  {
    id: "neovim",
    title: "Neovim",
    icon: "terminal",
    description: "Use Vim modes with shortcut hints in the status bar.",
  },
] as const;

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
      { action: "Terminal Repo / Tab Switch", binding: `${keymap.label("mod+shift+[")} · ${keymap.label("mod+shift+]")} · ${keymap.label("mod+t")}` },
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
      <Surface>
        <SettingRow title="Navigation Preset" description="Changes take effect immediately on this Mac." />
        <View class="flex-row flex-wrap gap-3">
          {PRESET_CARDS.map((card) => {
            const active = () => navigationPreset() === card.id;
            return (
              <Button embedded
                accessibilityLabel={`Keybinding preset: ${card.title}`}
                selected={active()}
                onPress={() => setNavigationPreset(card.id)}
                class="min-w-56 flex-1 gap-2 rounded-lg corner-squircle border border-border p-3 hover:bg-accent selected:border-ring selected:bg-dev-cursor-fill"
              >
                <View class="flex-row items-center gap-2">
                  <Icon name={card.icon} size={16} color={token(active() ? "dev-link" : "muted-foreground")} />
                  <Text class="flex-1 text-(length:--text-ui) font-semibold text-foreground">{card.title}</Text>
                  <Icon name={active() ? "checkCircle" : "circle"} size={16} color={token(active() ? "dev-link" : "muted-foreground")} />
                </View>
                <Text class="text-xs leading-relaxed text-muted-foreground">{card.description}</Text>
              </Button>
            );
          })}
        </View>
      </Surface>

      <Surface>
        <SettingRow title="Terminal Escape Shortcut" description="Return to Normal mode from the terminal. Ctrl+\ Ctrl+n always works in Neovim mode.">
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
            <Button
              accessibilityLabel="Reset terminal escape shortcut"
              disabled={terminalEscapeKey() === DEFAULT_TERMINAL_ESCAPE_KEY}
              onPress={() => applyTerminalEscape(DEFAULT_TERMINAL_ESCAPE_KEY)}
            >
              <Text class="text-xs font-medium text-dev-body">Reset</Text>
            </Button>
          </View>
        </SettingRow>

        <SettingPresets count={4}>
          {TERMINAL_ESCAPE_PRESETS.map((opt) => (
            <Toggle
              accessibilityLabel={`Terminal escape preset: ${opt.key}`}
              pressed={terminalEscapeKey() === opt.key}
              onChange={({ pressed }) => { if (pressed) applyTerminalEscape(opt.key); }}
              class="min-w-0 gap-1 px-1 py-2"
            >
              <Text class="text-(length:--text-ui) font-medium text-foreground">{opt.label}</Text>
              <Text class="font-mono text-(length:--text-meta) text-muted-foreground">{opt.key}</Text>
            </Toggle>
          ))}
        </SettingPresets>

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
            mono
            class="min-w-0 flex-1"
          />
          <Button
            accessibilityLabel="Save custom terminal escape shortcut"
            onPress={() => applyTerminalEscape(escapeDraft())}
          >
            <Text class="text-xs font-medium text-dev-foreground">Apply</Text>
          </Button>
        </View>
        {!!escapeError() && <Text role="alert" class="text-xs text-dev-negative">{escapeError()}</Text>}
      </Surface>

      <Surface>
        <SettingRow
          title={`Active Preset Reference (${navigationPreset() === "neovim" ? "Neovim" : "Default"})`}
          description={`Press ${navigationPreset() === "neovim" ? "? or " : ""}${keymap.label(keybindingsHelpShortcut)} to search all shortcuts.`}
        />
        <View>
          {previewRows(navigationPreset(), terminalEscapeKey()).map((row) => (
            <View class="min-h-9 flex-row items-center gap-3 border-t border-dev-divider py-1">
              <Text class="min-w-0 flex-1 text-xs text-secondary-foreground">{row.action}</Text>
              <View class="flex-row items-center gap-1">
                {row.binding.split(" · ").map((key) => (
                  <View class="min-h-6 min-w-6 items-center justify-center rounded-sm corner-squircle border border-border bg-secondary px-1.5">
                    <Text class="font-mono text-xs font-medium text-foreground">{key}</Text>
                  </View>
                ))}
              </View>
            </View>
          ))}
        </View>
      </Surface>
    </View>
  );
}
