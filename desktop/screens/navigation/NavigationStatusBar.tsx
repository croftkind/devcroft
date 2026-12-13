import { Scroll, Text, View } from "nsh";
import { Button } from "nsh/base";
import type { ActionRegistry } from "./actionRegistry";
import { normalModeShortcuts, type PaneShortcut } from "./keymapEngine";
import { navigationModeStyle } from "./modeStyle";
import { isNeovimPreset, isRecordingShortcut, navigationMode, pendingKeys } from "./navigationStore";

export function NavigationStatusBar(props: {
  registry: ActionRegistry;
  paneShortcuts: () => PaneShortcut[];
  settingsOpen: boolean;
  shortcutsBlocked: boolean;
  onPress: () => void;
}) {
  return () => {
    if (!isNeovimPreset()) return null;
    const style = navigationModeStyle();
    const pending = pendingKeys();
    const shortcuts = navigationMode() === "normal" && !props.shortcutsBlocked && !isRecordingShortcut()
      ? normalModeShortcuts(props.registry, props.settingsOpen, props.paneShortcuts())
      : null;

    return (
      <View
        testID="navigation-status-bar"
        class="h-[24px] shrink-0 flex-row items-center gap-2 border-t border-[#202026] bg-[#09090d] px-2"
      >
        <Button
          accessibilityLabel={`Navigation mode: ${style.label}`}
          accessibilityHint={pending ? `Pending keys: ${pending}` : "Open keybindings settings"}
          onPress={props.onPress}
          class="h-[18px] shrink-0 flex-row items-center gap-1.5 rounded border px-1.5 focus-visible:border-[#b3caff]"
          style={{ backgroundColor: style.bg, borderColor: style.border }}
        >
          <View class="h-[5px] w-[5px] rounded-full" style={{ backgroundColor: style.text }} />
          <Text class="font-mono text-[10px] font-semibold tracking-wide" style={{ color: style.text }}>
            {style.label}
          </Text>
          {pending ? (
            <Text class="font-mono text-[10px] text-[#e4e4ee]">{pending}</Text>
          ) : null}
        </Button>
        <Scroll horizontal scrollbar={false} class="min-w-0 flex-1" contentClass="flex-row items-center gap-2">
          {shortcuts?.pane.map(renderShortcut)}
        </Scroll>
        {shortcuts?.global.length ? (
          <View class="shrink-0 flex-row items-center gap-2 border-l border-[#303038] pl-2">
            {shortcuts.global.map(renderShortcut)}
          </View>
        ) : null}
      </View>
    );
  };
}

function renderShortcut({ key, label }: { key: string; label: string }) {
  return (
    <View accessibilityLabel={`Shortcut ${key}: ${label}`} class="shrink-0 flex-row items-center gap-1">
      <Text class="font-mono text-[10px] text-[#b5b5c4]">{key}</Text>
      <Text class="font-mono text-[10px] text-[#8a8a9a]">{label}</Text>
    </View>
  );
}
