import { Overlay, View, windowSize } from "nsh";
import { Text } from "../fontScale";
import {
  activeHints,
  flashToast,
  hintAction,
  hintTypedPrefix,
  type HintActionKind,
} from "./hintRegistry";
import { isNeovimPreset, navigationMode } from "./navigationStore";

const BADGE_COLORS: Record<HintActionKind, { bg: string; border: string; text: string; matched: string }> = {
  activate: { bg: "#f2c14e", border: "#ffe394", text: "#111318", matched: "#7e6320" },
  secondary: { bg: "#b695ff", border: "#decbff", text: "#13101d", matched: "#5c478a" },
  yank: { bg: "#62d4a4", border: "#9ef0cb", text: "#0d1c16", matched: "#2a694e" },
};

const TOAST_TONES = {
  info: { bg: "#151a26", border: "#324566", text: "#c7d6f2" },
  success: { bg: "#11221b", border: "#2a664b", text: "#8ee6bd" },
  error: { bg: "#261417", border: "#6e3239", text: "#f2a8ac" },
};

/**
 * Single root overlay rendering active Flash hint badges (`f` / `F` / `yf`) with live
 * prefix filtering and non-blocking clipboard feedback toasts.
 */
export function HintOverlay() {
  return () => {
    const toast = flashToast();
    const showHints = isNeovimPreset() && navigationMode() === "hint";
    const hints = showHints ? activeHints() : [];
    const prefix = showHints ? hintTypedPrefix() : "";
    const action = hintAction();

    if (!hints.length && !toast) return null;

    const win = windowSize();
    const visibleHints = prefix
      ? hints.filter((item) => item.tag.startsWith(prefix))
      : hints;
    const palette = BADGE_COLORS[action];

    return (
      <>
        {visibleHints.length > 0 && (
          <Overlay class="pointer-events-none absolute inset-0">
            <View accessibilityLabel="Flash hints overlay" class="relative h-full w-full">
              {visibleHints.map((item) => {
                const badgeW = item.tag.length > 1 ? 26 : 18;
                const left = Math.max(4, Math.min(win.width - badgeW - 4, Math.round(item.x)));
                const top = Math.max(4, Math.min(win.height - 22, Math.round(item.y)));
                const matchedPart = prefix ? item.tag.slice(0, prefix.length).toUpperCase() : "";
                const restPart = item.tag.slice(prefix.length).toUpperCase();
                return (
                  <View
                    accessibilityLabel={`Flash hint ${item.tag.toUpperCase()}: ${item.label}`}
                    class="absolute flex-row items-center justify-center rounded border px-1 py-0.5 shadow-md"
                    style={{
                      left,
                      top,
                      minWidth: badgeW,
                      backgroundColor: palette.bg,
                      borderColor: palette.border,
                    }}
                  >
                    {matchedPart ? (
                      <Text
                        class="font-mono text-[10px] font-bold leading-[12px]"
                        style={{ color: palette.matched }}
                      >
                        {matchedPart}
                      </Text>
                    ) : null}
                    <Text
                      class="font-mono text-[10px] font-bold leading-[12px]"
                      style={{ color: palette.text }}
                    >
                      {restPart}
                    </Text>
                  </View>
                );
              })}
            </View>
          </Overlay>
        )}

        {toast && (
          <Overlay class="pointer-events-none absolute inset-0 items-end justify-end p-4">
            <View
              accessibilityLabel="Flash feedback toast"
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
