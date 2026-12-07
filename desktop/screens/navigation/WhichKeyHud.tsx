import { Overlay, View, windowSize } from "nsh";
import { Text } from "../fontScale";
import {
  isNeovimPreset,
  whichKeyItems,
  whichKeyPrefix,
  whichKeyVisible,
} from "./navigationStore";

export function WhichKeyHud() {
  return () => {
    if (!isNeovimPreset() || !whichKeyVisible()) return null;
    const items = whichKeyItems();
    if (!items.length) return null;
    const prefix = whichKeyPrefix();
    const maxWidth = Math.min(540, Math.max(280, windowSize().width - 32));

    return (
      <Overlay class="pointer-events-none absolute inset-0 items-end justify-end p-4">
        <View
          accessibilityLabel="Which-key shortcuts"
          class="overflow-hidden rounded-xl border border-[#343442] bg-[#131318] shadow-xl"
          style={{ width: maxWidth }}
        >
          <View class="flex-row items-center justify-between gap-2 border-b border-[#252530] bg-[#101015] px-3 py-2">
            <View class="flex-row items-center gap-2">
              <View class="rounded border border-[#4a3a70] bg-[#211933] px-1.5 py-0.5">
                <Text class="font-mono text-[10.5px] font-semibold text-[#c7a4ff]">{prefix}</Text>
              </View>
              <Text class="text-[11px] font-medium text-[#9f9fae]">Press a key</Text>
            </View>
            <Text class="font-mono text-[10px] text-[#7c7c8c]">⌫ back · Esc cancel</Text>
          </View>

          <View class="flex-row flex-wrap gap-x-3 gap-y-1.5 px-3 py-2.5">
            {items.map((item) => (
              <View class="min-w-[155px] flex-1 flex-row items-center gap-2 py-0.5">
                <View class="min-w-[26px] items-center justify-center rounded border border-[#2f2f3c] bg-[#1a1a22] px-1.5 py-0.5">
                  <Text class="font-mono text-[10.5px] font-semibold text-[#8cb4ff]">
                    {item.keyLabel}
                  </Text>
                </View>
                <Text
                  class={`line-clamp-1 flex-1 text-[11.5px] ${item.isGroup ? "font-semibold text-[#c7a4ff]" : "text-[#dcdce6]"}`}
                >
                  {item.label}
                </Text>
              </View>
            ))}
          </View>
        </View>
      </Overlay>
    );
  };
}
