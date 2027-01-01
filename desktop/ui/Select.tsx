import { split, View, type JSX } from "nsh";
import { Select as BaseSelect, type SelectProps as BaseSelectProps } from "nsh/base";
import { Text } from "../screens/fontScale";
import { Tooltip } from "./Overlay";
import { popupMotionProps, rowPressClass } from "./motion";
import { legacyBackdrop, materialStyle, popupClass } from "./glass";

export interface SelectProps extends Omit<BaseSelectProps, "popupClass" | "popupStyle" | "popupMacos" | "itemClass"> {
  popupMinWidth?: number;
}

export function Select(props: SelectProps) {
  const [local, rest] = split(props, [
    "cover",
    "placement",
    "align",
    "offset",
    "popupMinWidth",
    "popupStartingStyle",
    "popupEndingStyle",
  ]);
  const motion = () => popupMotionProps(local.placement ?? "bottom");
  return (
    <BaseSelect
      {...rest}
      cover={local.cover ?? false}
      placement={local.placement ?? "bottom"}
      align={local.align ?? "end"}
      offset={local.offset ?? 4}
      popupClass={`${popupClass} p-1.5`}
      popupStyle={{ ...materialStyle("popup"), minWidth: local.popupMinWidth ?? 160 }}
      popupMacos={legacyBackdrop("menu")}
      popupStartingStyle={local.popupStartingStyle ?? motion().popupStartingStyle}
      popupEndingStyle={local.popupEndingStyle ?? motion().popupEndingStyle}
      itemClass={`rounded-(--radius) corner-squircle px-2.5 py-1.5 text-xs text-popover-foreground hover:bg-dev-glass-hover focus:bg-dev-glass-focus selected:bg-dev-glass-selected ${rowPressClass}`}
    />
  );
}

/** Compact value picker anchored to a toolbar or inspector control. */
export function Choice(props: {
  label: string; value: string; items: { id: string; label: string }[];
  disabled?: boolean; iconOnly?: boolean; class?: string; onChange: (value: string) => void; children: JSX.Element;
}) {
  return <Select accessibilityLabel={props.label} value={props.value} disabled={props.disabled}
    items={props.items.map(item => ({ value: item.id, title: item.label }))}
    onChange={({ value }) => { if (value !== null) props.onChange(value); }}
    align="start"
    trigger={<View tooltip={props.iconOnly ? <Tooltip><Text class="text-xs text-foreground">{props.label}</Text></Tooltip> : undefined}
      class={`min-w-0 min-h-7 flex-row items-center gap-1.5 rounded-(--radius) corner-squircle px-2 hover:bg-dev-glass-hover active:bg-dev-glass-pressed aria-expanded:bg-dev-glass-selected focus-visible:outline-2 focus-visible:outline-ring disabled:opacity-45 ${props.class ?? ""}`}>
      {props.children}
    </View>} />;
}
