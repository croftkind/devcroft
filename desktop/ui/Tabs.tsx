import { split } from "nsh";
import {
  Tab as BaseTab,
  Tabs as BaseTabs,
  Toggle as BaseToggle,
  ToggleGroup as BaseToggleGroup,
  type TabProps as BaseTabProps,
  type TabsProps as BaseTabsProps,
  type ToggleGroupProps as BaseToggleGroupProps,
  type ToggleProps as BaseToggleProps,
} from "nsh/base";
import { buttonPressClass, colorTransitionClass } from "./motion";

export function Tabs(props: BaseTabsProps) {
  const [local, rest] = split(props, ["orientation", "class"]);
  return (
    <BaseTabs
      {...rest}
      orientation={local.orientation ?? "horizontal"}
      class={`flex-row items-center gap-0.5 rounded-full bg-muted p-0.5 ${local.class ?? ""}`}
    />
  );
}

export function Tab(props: BaseTabProps) {
  const [local, rest] = split(props, ["class"]);
  return (
    <BaseTab
      {...rest}
      class={`min-h-6 items-center justify-center rounded-full px-2.5 text-xs font-medium text-muted-foreground hover:bg-accent/60 active:bg-accent/80 selected:bg-card selected:text-foreground focus-visible:outline-2 focus-visible:outline-ring disabled:opacity-45 ${colorTransitionClass} ${local.class ?? ""}`}
    />
  );
}

export function ToggleGroup(props: BaseToggleGroupProps) {
  const [local, rest] = split(props, ["axis", "class"]);
  return (
    <BaseToggleGroup
      {...rest}
      axis={local.axis ?? "horizontal"}
      class={`flex-row flex-wrap items-center gap-1.5 ${local.class ?? ""}`}
    />
  );
}

export function Toggle(props: BaseToggleProps) {
  const [local, rest] = split(props, ["class"]);
  return (
    <BaseToggle
      {...rest}
      class={`min-h-7 items-center justify-center rounded-(--radius) corner-squircle border border-border bg-card px-2.5 py-1 text-xs font-medium text-muted-foreground hover:bg-accent aria-pressed:border-ring aria-pressed:bg-dev-cursor-fill aria-pressed:text-foreground focus-visible:outline-2 focus-visible:outline-ring disabled:opacity-45 ${buttonPressClass} ${local.class ?? ""}`}
    />
  );
}
