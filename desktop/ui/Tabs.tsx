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
import { glassControlStyle } from "./glass";

type TabVariant = { variant?: "default" | "navigation" | "plain" };

export function Tabs(props: BaseTabsProps & TabVariant) {
  const [local, rest] = split(props, ["orientation", "class", "variant"]);
  return (
    <BaseTabs
      {...rest}
      orientation={local.orientation ?? "horizontal"}
      indicatorClass={local.variant === "navigation" ? "inset-y-1 rounded-full" : rest.indicatorClass}
      indicatorStyle={local.variant === "navigation" ? glassControlStyle() : rest.indicatorStyle}
      class={`flex-row ${local.variant === "navigation"
        ? "h-8 shrink-0 items-center gap-0.5 rounded-full bg-dev-row p-1"
        : local.variant === "plain" ? "items-stretch gap-0.5" : "items-center gap-0.5 rounded-full bg-muted p-0.5"} ${local.class ?? ""}`}
    />
  );
}

export function Tab(props: BaseTabProps & TabVariant) {
  const [local, rest] = split(props, ["class", "variant"]);
  return (
    <BaseTab
      {...rest}
      class={`min-h-6 items-center justify-center focus-visible:outline-2 focus-visible:outline-ring disabled:opacity-45 ${colorTransitionClass} ${local.variant === "navigation"
        ? "rounded-full hover:bg-dev-glass-hover active:bg-dev-glass-pressed"
        : local.variant === "plain" ? "hover:bg-dev-row-hover active:bg-dev-row-selected"
        : "rounded-full px-2.5 text-xs font-medium text-muted-foreground hover:bg-accent/60 active:bg-accent/80 selected:bg-card selected:text-foreground"} ${local.class ?? ""}`}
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
