import { split } from "nsh";
import type { InputProps as BaseInputProps } from "nsh/base";
import { Input as FocusTrackedInput } from "../screens/fontScale";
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
