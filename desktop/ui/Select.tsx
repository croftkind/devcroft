import { split } from "nsh";
import { Select as BaseSelect, type SelectProps as BaseSelectProps } from "nsh/base";
import { popupMotionProps, popupTransitionClass, rowPressClass } from "./motion";

export interface SelectProps extends BaseSelectProps {}

export function Select(props: SelectProps) {
  const [local, rest] = split(props, [
    "cover",
    "placement",
    "align",
    "offset",
    "popupClass",
    "itemClass",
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
      popupClass={
        local.popupClass ??
        `min-w-[160px] rounded-xl corner-squircle border border-border bg-popover p-1.5 shadow-xl ${popupTransitionClass}`
      }
      popupStartingStyle={local.popupStartingStyle ?? motion().popupStartingStyle}
      popupEndingStyle={local.popupEndingStyle ?? motion().popupEndingStyle}
      itemClass={
        local.itemClass ??
        `rounded-(--radius) corner-squircle px-2.5 py-1.5 text-xs text-popover-foreground hover:bg-accent focus:bg-accent ${rowPressClass}`
      }
    />
  );
}
