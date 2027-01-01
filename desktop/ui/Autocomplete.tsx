import { computed, effect, keymap, Scroll, linkedSignal, View, type ViewRef } from "nsh";
import { Text } from "../screens/fontScale";
import { Button } from "./Button";
import { materialStyle } from "./glass";

export interface Suggestion {
  id: string;
  label: string;
  detail: string;
  onSelect: () => void;
}

/** Keep editing in the multiline composer. Only the final token is completed. */
export function createAutocomplete(items: () => Suggestion[], focused: () => boolean) {
  const cursor = linkedSignal(() => items()[0]?.id);
  const dismissed = linkedSignal(() => { items(); return false; });
  const visible = computed(() => !dismissed() && items().length > 0);
  const current = computed(() => items().find(item => item.id === cursor()) ?? items()[0]);
  const rows = new Map<string, ViewRef>();
  function move(delta: number) {
    const list = items();
    const item = list[(list.indexOf(current()) + delta + list.length) % list.length];
    if (!item) return;
    cursor.set(item.id);
    rows.get(item.id)?.reveal({ vertical: "nearest", animated: false });
  }
  function accept(item = current()) {
    if (!item || !visible()) return;
    item.onSelect();
  }
  effect(() => {
    if (!focused() || !visible()) return;
    return keymap.bind({
      down: () => move(1), up: () => move(-1),
      tab: () => accept(), enter: () => accept(),
      escape: () => dismissed.set(true),
    }, { when: "always", forFocus: true, overFocused: true });
  });
  function Autocomplete(props: { embedded?: boolean }) {
    return () => visible() && (
      <View accessibilityLabel="Composer autocomplete" role="group"
        class={`rounded-(--radius-popup) corner-squircle p-1.5 ${props.embedded ? "bg-dev-row" : ""}`}
        style={props.embedded ? undefined : materialStyle("popup")}>
        <Scroll class="max-h-40" contentClass="gap-0.5">
          {items().map(item => (
            <Button embedded accessibilityLabel={`Autocomplete ${item.label}`} accessibilityHint={item.detail}
              ref={node => { if (node) rows.set(item.id, node); else rows.delete(item.id); }}
              selected={current()?.id === item.id}
              onPress={() => accept(item)}
              class="min-h-7 flex-row items-center justify-between gap-2 rounded-(--radius) corner-squircle px-2 py-1 hover:bg-dev-glass-hover selected:bg-dev-glass-selected">
              <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-xs text-dev-foreground">{item.label}</Text>
              <Text class="min-w-0 max-w-[55%] line-clamp-1 text-xs text-dev-muted">{item.detail}</Text>
            </Button>
          ))}
        </Scroll>
        <Text accessibilityLiveRegion="polite" class="absolute size-px overflow-hidden">
          {current()?.label} {current()?.detail}
        </Text>
      </View>
    );
  }
  return { Autocomplete, visible, accept };
}
