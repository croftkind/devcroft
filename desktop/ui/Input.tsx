import { split, View, type JSX } from "nsh";
import type { InputProps as BaseInputProps } from "nsh/base";
import { Text, Input as FocusTrackedInput } from "../screens/fontScale";
import { colorTransitionClass } from "./motion";

export type InputSize = "sm" | "md" | "lg";

const SIZE_CLASSES: Record<InputSize, string> = {
  sm: "min-h-7 px-2.5 py-1 text-xs",
  md: "min-h-8 px-3 py-1.5 text-xs",
  lg: "min-h-9 px-3 py-2 text-sm",
};

export interface InputProps extends Omit<BaseInputProps, "class"> {
  size?: InputSize;
  mono?: boolean;
  invalid?: boolean;
  class?: string;
}

export function Input(props: InputProps) {
  const [local, rest] = split(props, ["size", "mono", "invalid", "class"]);
  const classes = () =>
    `rounded-(--radius) corner-squircle border bg-dev-field text-foreground placeholder:text-muted-foreground focus:border-ring ${colorTransitionClass} ${
      local.invalid ? "border-destructive" : "border-input"
    } ${local.mono ? "font-mono" : ""} ${SIZE_CLASSES[local.size ?? "md"]} ${local.class ?? ""}`;
  return <FocusTrackedInput {...rest} class={classes()} />;
}

/** Caption and validation stay next to the control at each text scale. */
export function Field(props: { label: string; class?: string; description?: string; error?: string; children: JSX.Element }) {
  return <View class={`min-w-0 gap-1 ${props.class ?? ""}`}>
    <Text class="text-xs font-medium text-dev-body">{props.label}</Text>
    {props.children}
    {props.error ? <Text role="alert" class="text-xs text-dev-error-label">{props.error}</Text>
      : props.description && <Text class="text-xs text-muted-foreground">{props.description}</Text>}
  </View>;
}
