import { split } from "nsh";
import { Switch as BaseSwitch, type SwitchProps as BaseSwitchProps } from "nsh/base";

export interface SwitchProps extends Omit<BaseSwitchProps, "trackClass" | "thumbClass" | "class"> {
  class?: string;
  trackClass?: string;
  thumbClass?: string;
}

export function Switch(props: SwitchProps) {
  const [local, rest] = split(props, ["class", "trackClass", "thumbClass"]);
  return (
    <BaseSwitch
      {...rest}
      class={`flex-row items-center gap-2.5 focus-visible:outline-2 focus-visible:outline-ring disabled:opacity-45 ${local.class ?? ""}`}
      trackClass={`h-5 w-9 shrink-0 justify-center rounded-full border border-border bg-muted p-0.5 transition-colors duration-150 motion-reduce:transition-none checked:border-primary checked:bg-primary ${local.trackClass ?? ""}`}
      thumbClass={`size-3.5 rounded-full bg-background shadow-sm transition-transform duration-150 motion-reduce:transition-none checked:translate-x-4 ${local.thumbClass ?? ""}`}
    />
  );
}
