import { split } from "nsh";
import { Button, type ButtonProps } from "./Button";

/** Non-menu actions inside popovers with a six-point inset. */
export function PopupRow(props: Omit<ButtonProps, "embedded">) {
  const [local, rest] = split(props, ["class"]);
  return <Button {...rest} embedded
    class={`min-h-8 flex-row items-center gap-2 rounded-(--radius) corner-squircle px-2.5 py-1.5 hover:bg-dev-glass-hover focus-visible:bg-dev-glass-focus selected:bg-dev-glass-selected ${local.class ?? ""}`} />;
}
