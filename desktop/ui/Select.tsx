import { split } from "nsh";
import { Select as BaseSelect, type SelectProps as BaseSelectProps } from "nsh/base";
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
