import { Overlay, Scroll, Text, View } from "nsh";
import { Button } from "nsh/base";
import type { ActionRegistry } from "./actionRegistry";
import { resolveStatusBarShortcuts, type PaneShortcut } from "./keymapEngine";
import { navigationModeStyle } from "./modeStyle";
import { feedbackToast, isNeovimPreset, pendingKeys, type StatusBarShortcut } from "./navigationStore";

const TOAST_TONES = {
  info: { bg: "#151a26", border: "#324566", text: "#c7d6f2" },
  success: { bg: "#11221b", border: "#2a664b", text: "#8ee6bd" },
  error: { bg: "#261417", border: "#6e3239", text: "#f2a8ac" },
};

export function NavigationStatusBar(props: {
  registry: ActionRegistry;
  paneShortcuts: () => PaneShortcut[];
  settingsOpen: boolean;
  onPress: () => void;
}) {
  return () => {
    const toast = feedbackToast();
    const showBar = isNeovimPreset();
    if (!showBar && !toast) return null;

    const style = showBar ? navigationModeStyle() : null;
    const pending = showBar ? pendingKeys() : "";
    const shortcuts = showBar
      ? resolveStatusBarShortcuts(props.registry, props.settingsOpen, props.paneShortcuts())
      : null;

    return (
      <>
        {showBar && style && shortcuts && (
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
              {shortcuts.left.map(renderShortcut)}
            </Scroll>
            {shortcuts.right.length ? (
              <View class="shrink-0 flex-row items-center gap-2 border-l border-[#303038] pl-2">
                {shortcuts.right.map(renderShortcut)}
              </View>
            ) : null}
          </View>
        )}

        {toast && (
          <Overlay class="pointer-events-none absolute inset-0 items-end justify-end p-4 pb-8">
            <View
              accessibilityLabel="Status feedback toast"
              class="rounded-lg border px-3 py-1.5 shadow-xl"
              style={{
                backgroundColor: TOAST_TONES[toast.tone].bg,
                borderColor: TOAST_TONES[toast.tone].border,
              }}
            >
              <Text
                class="font-mono text-[11px] font-medium"
                style={{ color: TOAST_TONES[toast.tone].text }}
              >
                {toast.message}
              </Text>
            </View>
          </Overlay>
        )}
      </>
    );
  };
}

function renderShortcut({ key, label }: StatusBarShortcut) {
  return (
    <View accessibilityLabel={`Shortcut ${key}: ${label}`} class="shrink-0 flex-row items-center gap-1">
      <Text class="font-mono text-[10px] text-[#b5b5c4]">{key}</Text>
      <Text class="font-mono text-[10px] text-[#8a8a9a]">{label}</Text>
    </View>
  );
}
