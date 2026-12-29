import { token, split } from "nsh";
import { Checkbox as BaseCheckbox, type CheckboxProps as BaseCheckboxProps } from "nsh/base";
import { Icon } from "./Icon";
import { colorTransitionClass } from "./motion";

export interface CheckboxProps extends Omit<BaseCheckboxProps, "indicatorClass" | "indicator" | "class"> {
  class?: string;
  indicatorClass?: string;
  indicatorColor?: string;
}

export function Checkbox(props: CheckboxProps) {
  const [local, rest] = split(props, ["class", "indicatorClass", "indicatorColor"]);
  return (
    <BaseCheckbox
      {...rest}
      class={`flex-row items-center gap-2 focus-visible:outline-2 focus-visible:outline-ring disabled:opacity-45 ${local.class ?? ""}`}
      indicatorClass={`size-4 shrink-0 items-center justify-center rounded-sm corner-squircle border border-input bg-dev-field checked:border-primary checked:bg-primary indeterminate:border-primary indeterminate:bg-primary ${colorTransitionClass} ${local.indicatorClass ?? ""}`}
      indicator={props.checked || props.indeterminate ? <Icon name="check" size={11} color={local.indicatorColor ?? token("primary-foreground")} /> : undefined}
    />
  );
}
