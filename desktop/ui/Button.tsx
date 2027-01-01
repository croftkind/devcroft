import { Text } from "../screens/fontScale";
import { Tooltip } from "./Overlay";
import { View, token, split, type ViewStyle, type JSX, type ViewRef } from "nsh";
import { Button as BaseButton, MenuButton as BaseMenuButton, type ButtonProps as BaseButtonProps, type MenuButtonProps } from "nsh/base";
import { Icon, type IconName } from "./Icon";
import { buttonPressClass, iconButtonPressClass, rowPressClass } from "./motion";

export type ButtonVariant = "default" | "primary" | "secondary" | "outline" | "ghost" | "danger";
export type ButtonSize = "xs" | "sm" | "md" | "lg";

const VARIANT_CLASSES: Record<ButtonVariant, string> = {
  default: "border border-input bg-secondary text-secondary-foreground hover:bg-accent active:bg-accent/80",
  primary: "border border-transparent bg-primary text-primary-foreground hover:bg-primary/90 active:bg-primary/80",
  secondary: "border border-border bg-card text-card-foreground hover:bg-accent active:bg-accent/80",
  outline: "border border-border bg-transparent text-foreground hover:bg-dev-glass-hover active:bg-dev-glass-pressed",
  ghost: "border border-transparent bg-transparent text-foreground hover:bg-dev-glass-hover active:bg-dev-glass-pressed",
  danger: "border border-transparent bg-destructive text-destructive-foreground hover:bg-destructive/90 active:bg-destructive/80",
};

const SIZE_CLASSES: Record<ButtonSize, string> = {
  xs: "min-h-6 gap-1 rounded-sm px-2 py-0.5 text-xs",
  sm: "min-h-7 gap-1.5 rounded-(--radius) px-2.5 py-1 text-xs",
  md: "min-h-8 gap-1.5 rounded-(--radius) px-3 py-1.5 text-xs",
  lg: "min-h-9 gap-2 rounded-lg px-4 py-2 text-sm",
};

const ICON_SIZE_CLASSES: Record<ButtonSize, string> = {
  xs: "size-6 rounded-sm",
  sm: "size-7 rounded-(--radius)",
  md: "size-8 rounded-(--radius)",
  lg: "size-9 rounded-lg",
};

export interface ButtonProps extends Omit<BaseButtonProps, "class"> {
  variant?: ButtonVariant;
  size?: ButtonSize;
  class?: string;
  /** Rows and embedded controls supply their own sizing and surface. */
  embedded?: boolean;
  iconOnly?: boolean;
}

export function Button(props: ButtonProps) {
  const [local, rest] = split(props, ["variant", "size", "class", "embedded", "iconOnly", "tooltip"]);
  const classes = () => local.embedded
    ? `focus-visible:outline-2 focus-visible:outline-ring disabled:opacity-45 hover:bg-dev-row-hover ${rowPressClass} ${local.class ?? ""}`
    : `shrink-0 flex-row items-center justify-center corner-squircle font-medium focus-visible:outline-2 focus-visible:outline-ring disabled:opacity-45 ${buttonPressClass} ${VARIANT_CLASSES[local.variant ?? "default"]} ${SIZE_CLASSES[local.size ?? "md"]} ${local.class ?? ""}`;
  const hint = () => local.tooltip ?? (local.iconOnly ? props.accessibilityLabel : undefined);
  return <BaseButton {...rest} class={classes()} tooltip={buttonTooltip(hint())} />;
}

function buttonTooltip(content: JSX.Element) {
  return typeof content === "string"
    ? <Tooltip><Text class="text-xs text-foreground">{content}</Text></Tooltip>
    : content;
}

/** Keep system menu behavior and provide the same focus and help affordances as buttons. */
export function MenuButton(props: MenuButtonProps) {
  const [local, rest] = split(props, ["class", "tooltip"]);
  return (
    <BaseMenuButton
      {...rest}
      class={`focus-visible:outline-2 focus-visible:outline-ring disabled:opacity-45 hover:bg-dev-row-hover ${rowPressClass} ${local.class ?? ""}`}
      tooltip={buttonTooltip(local.tooltip ?? props.accessibilityLabel)}
    />
  );
}

export interface IconButtonProps {
  label: string;
  icon: IconName;
  tooltip?: JSX.Element;
  style?: ViewStyle;
  variant?: ButtonVariant;
  size?: ButtonSize;
  iconSize?: number;
  color?: string;
  selected?: boolean;
  disabled?: boolean;
  badgeColor?: string;
  class?: string;
  buttonRef?: (node: ViewRef) => void;
  onPress?: () => void;
  children?: JSX.Element;
}

export function IconButton(props: IconButtonProps) {
  const classes = () =>
    `relative shrink-0 items-center justify-center corner-squircle focus-visible:outline-2 focus-visible:outline-ring disabled:opacity-45 selected:bg-dev-glass-selected ${iconButtonPressClass} ${VARIANT_CLASSES[props.variant ?? "ghost"]} ${ICON_SIZE_CLASSES[props.size ?? "md"]} ${props.class ?? ""}`;
  return (
    <BaseButton
      ref={props.buttonRef}
      tooltip={buttonTooltip(props.tooltip ?? props.label)}
      style={props.style}
      accessibilityLabel={props.label}
      selected={props.selected}
      disabled={props.disabled}
      onPress={props.onPress}
      class={classes()}
    >
      <Icon name={props.icon} size={props.iconSize ?? 14} color={props.selected ? token("dev-body") : props.color} />
      {props.children}
      {props.badgeColor && (
        <View
          accessibilityElementsHidden
          class="pointer-events-none absolute end-1 top-1 size-1.5 rounded-full"
          style={{ backgroundColor: props.badgeColor }}
        />
      )}
    </BaseButton>
  );
}
