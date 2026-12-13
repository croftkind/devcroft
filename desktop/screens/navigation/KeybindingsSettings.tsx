import { View, cleanup, effect, keymap, signal, type KeyEvent, type ViewRef } from "nsh";
import { Button } from "nsh/base";
import { Input, Text } from "../fontScale";
import {
  DEFAULT_LEADER_KEY,
  DEFAULT_TERMINAL_ESCAPE_KEY,
  LEADER_KEY_PRESETS,
  TERMINAL_ESCAPE_PRESETS,
  formatLeaderBadge,
  formatShortcutHint,
  keyEventToKeystroke,
  keybindingsHelpShortcut,
  leaderKey,
  navigationPreset,
  setLeaderKey,
  setNavigationPreset,
  setRecordingShortcut,
  setTerminalEscapeKey,
  sessionTerminalShortcut,
  terminalEscapeKey,
  type KeybindingPreset,
} from "./navigationStore";

const cardClass = "gap-4 rounded-xl border border-[#24242b] bg-[#111115] p-4";
const monoInputClass = "h-9 rounded-lg border border-[#2c2c35] bg-[#0b0b0e] px-3 font-mono text-[12px] text-[#dedee6] placeholder:text-[#666674] focus:border-[#729ce3]";
const secondaryBtnClass = "h-8 shrink-0 flex-row items-center justify-center gap-1.5 rounded-lg border border-[#2d2d36] bg-[#17171d] px-3 hover:bg-[#22222c] disabled:opacity-45";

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
      "Familiar macOS/desktop shortcuts (⌘K Command Palette, ⌘P Quick Open, ⌘F Filter, ⌘[/⌘] Back/Forward, ⌘B Sidebar, ⌘/ Task Terminal) with zero modal chrome.",
  },
  {
    id: "neovim",
    title: "Neovim",
    tagline: "Modal NORMAL / LEADER navigation",
    description:
      "NORMAL mode outside inputs, <Space> leader with delayed which-key HUD, : command mode, Ctrl-o/Ctrl-i/Ctrl-6 jumplist, Flash hints, and Vim editor motions.",
  },
];

function previewRows(preset: KeybindingPreset, leader: string, termEscape: string): { action: string; binding: string }[] {
  const leaderBadge = formatLeaderBadge(leader);
  const escapeBadge = formatShortcutHint(termEscape, leader);
  if (preset === "neovim") {
    return [
      { action: "Command Palette", binding: `${leaderBadge}${leaderBadge} · ${keymap.label("mod+k")}` },
      { action: "Command Mode (>)", binding: `: · ${leaderBadge}:` },
      { action: "Keyboard Shortcuts Help", binding: `? · ${keymap.label(keybindingsHelpShortcut)}` },
      { action: "Quick Open / Search", binding: `${leaderBadge}ff · ${leaderBadge}/` },
      { action: "Jump Back / Forward / Alt", binding: "⌃O · ⌃I · ⌃6" },
      { action: "Go to Surface", binding: `${leaderBadge}g → t/k/r/a/p/w/g/o/,` },
      { action: "Session Diff / Editor / Terminal", binding: `${leaderBadge}d · ${leaderBadge}e · ${leaderBadge}t or ${keymap.label(sessionTerminalShortcut)}` },
      { action: "Sidebar / Inspector / Zen", binding: `${leaderBadge}wb · ${leaderBadge}wi · ${leaderBadge}wz` },
      { action: "Flash Jump / Focus / Yank", binding: "f · F · yf" },
      { action: "Terminal Escape", binding: `⌃\\ ⌃n · ${escapeBadge}` },
    ];
  }
  return [
    { action: "Command Palette", binding: keymap.label("mod+k") },
    { action: "Command Mode (>)", binding: keymap.label("mod+shift+p") },
    { action: "Keyboard Shortcuts Help", binding: keymap.label(keybindingsHelpShortcut) },
    { action: "Quick Open / Code Search", binding: `${keymap.label("mod+p")} · ${keymap.label("mod+shift+f")}` },
    { action: "Filter in Active Pane", binding: keymap.label("mod+f") },
    { action: "Back / Forward", binding: `${keymap.label("mod+[")} · ${keymap.label("mod+]")}` },
    { action: "Inbox / Usage / Workspace Switcher", binding: "M · U · W" },
    { action: "Session / Workspace Terminal", binding: `${keymap.label(sessionTerminalShortcut)} · ${keymap.label("mod+`")}` },
    { action: "Sidebar / Inspector", binding: `${keymap.label("mod+b")} · ${keymap.label("mod+alt+b")}` },
    { action: "New Session", binding: keymap.label("mod+n") },
  ];
}

const RECORDER_BASE_KEYS = [
  "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m",
  "n", "o", "p", "q", "r", "s", "t", "u", "v", "w", "x", "y", "z",
  "0", "1", "2", "3", "4", "5", "6", "7", "8", "9",
  "space", "escape", "enter", "tab", "backspace",
  ",", ".", "/", ";", "'", "[", "]", "\\", "`", "-", "=",
  "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12",
] as const;

const RECORDER_MOD_PREFIXES = [
  "ctrl+",
  "alt+",
  "mod+",
  "shift+",
  "mod+shift+",
  "ctrl+shift+",
  "alt+shift+",
  "ctrl+mod+",
  "mod+alt+",
] as const;

const PLATFORM_UNBINDABLE_KEYS = new Set([
  "mod+q",
  "mod+h",
  "mod+m",
  "ctrl+mod+f",
  "mod+alt+h",
]);

const RECORDER_KEYMAP_KEYS: readonly string[] = (() => {
  const keys: string[] = [...RECORDER_BASE_KEYS];
  for (const prefix of RECORDER_MOD_PREFIXES) {
    for (const base of RECORDER_BASE_KEYS) {
      const chord = `${prefix}${base}`;
      if (!PLATFORM_UNBINDABLE_KEYS.has(chord)) {
        keys.push(chord);
      }
    }
  }
  return keys;
})();

function bindRecorderKeys(onChord: (chord: string) => void): () => void {
  const buildMap = (exclude: Set<string>) => {
    const bindings: Record<string, (e: { keystroke: string }) => void> = {};
    for (const key of RECORDER_KEYMAP_KEYS) {
      if (exclude.has(key)) continue;
      bindings[key] = (e) => onChord(e.keystroke);
    }
    return bindings;
  };
  try {
    return keymap.bind(buildMap(new Set()), { when: "always", overFocused: true });
  } catch {
    // Non-Apple platforms also reject ctrl+q, alt+f4, f11 at the native keymap layer.
    return keymap.bind(
      buildMap(new Set(["ctrl+q", "alt+f4", "f11"])),
      { when: "always", overFocused: true },
    );
  }
}

function ShortcutRecorder(props: {
  label: string;
  captureLabel: string;
  recording: () => boolean;
  onStart: () => void;
  onStop: () => void;
  onRecord: (chord: string) => void;
}) {
  let captureRef: ViewRef | undefined;

  const commitChord = (chord: string | null) => {
    if (!props.recording() || !chord) return;
    props.onStop();
    if (chord === "escape") return;
    props.onRecord(chord);
  };

  effect(() => {
    if (!props.recording()) return;
    queueMicrotask(() => {
      try {
        captureRef?.focus();
      } catch {
        // Ignore if unmounted
      }
    });
    return bindRecorderKeys(commitChord);
  });

  const handleKeyDown = (event: KeyEvent) => {
    if (!props.recording() || event.repeat) return;
    commitChord(keyEventToKeystroke(event));
  };

  return () => {
    if (!props.recording()) {
      return (
        <Button
          accessibilityLabel={props.label}
          onPress={props.onStart}
          class="h-8 shrink-0 flex-row items-center justify-center gap-1.5 rounded-lg border border-[#324670] bg-[#142038] px-3 hover:bg-[#1a2b4d]"
        >
          <Text class="text-[11.5px] font-medium text-[#b8d2ff]">Record</Text>
        </Button>
      );
    }

    return (
      <View class="flex-row items-center gap-1.5">
        <View
          ref={(node) => {
            captureRef = node;
            if (props.recording()) {
              try {
                node.focus();
              } catch {
                // Ignore if unmounted
              }
            }
          }}
          focusable
          captureKeys="all"
          accessibilityLabel={props.captureLabel}
          onKeyDown={handleKeyDown}
          onBlur={() => {
            if (props.recording()) props.onStop();
          }}
          class="h-8 flex-row items-center justify-center rounded-lg border border-[#5f8df0] bg-[#162442] px-3"
        >
          <Text class="font-mono text-[11px] font-semibold text-[#cde0ff]">
            Press shortcut… (Esc to cancel)
          </Text>
        </View>
        <Button
          accessibilityLabel={`Cancel ${props.label.toLowerCase()}`}
          onPress={props.onStop}
          class={secondaryBtnClass}
        >
          <Text class="text-[11.5px] font-medium text-[#c4c4d0]">Cancel</Text>
        </Button>
      </View>
    );
  };
}

export function KeybindingsSettings() {
  const leaderDraft = signal(leaderKey());
  const leaderError = signal("");
  const escapeDraft = signal(terminalEscapeKey());
  const escapeError = signal("");
  const recordingTarget = signal<"leader" | "escape" | null>(null);

  effect(() => {
    setRecordingShortcut(recordingTarget() !== null);
  });

  cleanup(() => {
    recordingTarget.set(null);
    setRecordingShortcut(false);
  });

  effect(() => {
    leaderDraft.set(leaderKey());
    leaderError.set("");
  });

  effect(() => {
    escapeDraft.set(terminalEscapeKey());
    escapeError.set("");
  });

  const applyLeader = (raw: string) => {
    const res = setLeaderKey(raw);
    if (!res.ok) {
      leaderError.set(res.error);
      return;
    }
    leaderError.set("");
    leaderDraft.set(res.key);
  };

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
            Choose between familiar non-modal desktop shortcuts and modal Neovim navigation. Changes take effect immediately and persist locally.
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
            <Text class="text-[13px] font-semibold text-[#ededf2]">Neovim Leader Key</Text>
            <Text class="text-[12px] leading-[18px] text-[#9b9ba9]">
              Prefix key used in Neovim NORMAL mode to trigger multi-key chords and the delayed which-key HUD.
              {navigationPreset() === "default" ? " Switch to the Neovim preset above to activate." : ""}
            </Text>
          </View>
          <View class="flex-row items-center gap-1.5">
            <ShortcutRecorder
              label="Record leader key"
              captureLabel="Recording leader key"
              recording={() => recordingTarget() === "leader"}
              onStart={() => {
                leaderError.set("");
                recordingTarget.set("leader");
              }}
              onStop={() => {
                if (recordingTarget() === "leader") recordingTarget.set(null);
              }}
              onRecord={applyLeader}
            />
            <Button
              accessibilityLabel="Reset leader key"
              disabled={leaderKey() === DEFAULT_LEADER_KEY}
              onPress={() => applyLeader(DEFAULT_LEADER_KEY)}
              class={secondaryBtnClass}
            >
              <Text class="text-[11.5px] font-medium text-[#d4d4de]">Reset</Text>
            </Button>
          </View>
        </View>

        <View class="flex-row flex-wrap gap-2">
          {LEADER_KEY_PRESETS.map((opt) => {
            const active = () => leaderKey() === opt.key;
            return (
              <Button
                accessibilityLabel={`Leader key preset: ${opt.label}`}
                selected={active()}
                onPress={() => applyLeader(opt.key)}
                class="min-w-[100px] flex-1 items-center gap-0.5 rounded-lg border border-[#262630] bg-[#0e0e12] px-3 py-2 hover:bg-[#16161d] selected:border-[#4f7ce0] selected:bg-[#142038]"
              >
                <Text class={`font-mono text-[12px] font-semibold ${active() ? "text-[#f2f5ff]" : "text-[#d4d4de]"}`}>
                  {opt.badge}
                </Text>
                <Text class={`text-[10.5px] ${active() ? "text-[#8cb4ff]" : "text-[#7c7c8a]"}`}>
                  {opt.label}
                </Text>
              </Button>
            );
          })}
        </View>

        <View class="flex-row items-center gap-2">
          <Input
            accessibilityLabel="Custom leader key"
            value={leaderDraft()}
            onChange={({ value }) => {
              leaderDraft.set(value);
              leaderError.set("");
            }}
            onSubmit={() => applyLeader(leaderDraft())}
            placeholder="e.g. space, ,, ;, \\"
            autoCorrect={false}
            autoCapitalize="none"
            class={`${monoInputClass} min-w-0 flex-1`}
          />
          <Button
            accessibilityLabel="Save custom leader key"
            onPress={() => applyLeader(leaderDraft())}
            class={secondaryBtnClass}
          >
            <Text class="text-[11.5px] font-medium text-[#e4e4ee]">Apply</Text>
          </Button>
        </View>
        {leaderError() ? (
          <Text role="alert" class="text-[11.5px] text-[#f09a9e]">{leaderError()}</Text>
        ) : (
          <Text class="font-mono text-[11px] text-[#7c7c8a]">
            Active leader: {formatLeaderBadge(leaderKey())} ({leaderKey()})
          </Text>
        )}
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
            <ShortcutRecorder
              label="Record terminal escape shortcut"
              captureLabel="Recording terminal escape shortcut"
              recording={() => recordingTarget() === "escape"}
              onStart={() => {
                escapeError.set("");
                recordingTarget.set("escape");
              }}
              onStop={() => {
                if (recordingTarget() === "escape") recordingTarget.set(null);
              }}
              onRecord={applyTerminalEscape}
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
          {previewRows(navigationPreset(), leaderKey(), terminalEscapeKey()).map((row) => (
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
