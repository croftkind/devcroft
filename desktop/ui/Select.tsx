import { split } from "nsh";
import { Select as BaseSelect, type SelectProps as BaseSelectProps } from "nsh/base";

export interface SelectProps extends BaseSelectProps {}

export function Select(props: SelectProps) {
  const [local, rest] = split(props, ["cover", "placement", "align", "offset", "popupClass", "itemClass"]);
  return (
    <BaseSelect
      {...rest}
      cover={local.cover ?? false}
      placement={local.placement ?? "bottom"}
      align={local.align ?? "end"}
      offset={local.offset ?? 4}
      popupClass={local.popupClass ?? "min-w-[160px] rounded-xl corner-squircle border border-border bg-popover p-1.5 shadow-xl"}
      itemClass={local.itemClass ?? "rounded-(--radius) corner-squircle px-2.5 py-1.5 text-xs text-popover-foreground hover:bg-accent focus:bg-accent"}
    />
  );
}
