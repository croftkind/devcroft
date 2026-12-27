import { split } from "nsh";
import {
  AlertDialog,
  Dialog as BaseDialog,
  Menu as BaseMenu,
  MenuItem as BaseMenuItem,
  MenuSeparator as BaseMenuSeparator,
  Popover as BasePopover,
  Toast as BaseToast,
  Tooltip as BaseTooltip,
  type AlertDialogOptions,
  type AlertDialogResult,
  type DialogProps,
  type MenuItemProps,
  type MenuProps,
  type MenuSeparatorProps,
  type PopoverProps,
  type ToastProps,
  type TooltipProps,
} from "nsh/base";
import { glassPopupClass, glassStyle, popoverMacosProps, popupMacosProps } from "../screens/workspaceUI";
import { dialogAnimation, popupMotionProps, popupTransitionClass, rowPressClass } from "./motion";

export function Menu(props: MenuProps) {
  const [local, rest] = split(props, [
    "offset",
    "popupClass",
    "popupStyle",
    "popupMacos",
    "popupStartingStyle",
    "popupEndingStyle",
  ]);
  const motion = () => popupMotionProps(rest.placement);
  return (
    <BaseMenu
      {...rest}
      offset={local.offset ?? 4}
      popupClass={local.popupClass ?? `${glassPopupClass} ${popupTransitionClass} min-w-[180px] gap-0.5 p-1`}
      popupStyle={local.popupStyle ?? glassStyle()}
      popupMacos={local.popupMacos ?? popupMacosProps}
      popupStartingStyle={local.popupStartingStyle ?? motion().popupStartingStyle}
      popupEndingStyle={local.popupEndingStyle ?? motion().popupEndingStyle}
    />
  );
}

export function MenuItem(props: MenuItemProps) {
  const [local, rest] = split(props, ["class"]);
  return (
    <BaseMenuItem
      {...rest}
      class={`min-h-7 flex-row items-center gap-2 rounded-(--radius) corner-squircle px-2 py-1 text-xs text-popover-foreground hover:bg-accent focus:bg-accent disabled:opacity-45 ${rowPressClass} ${local.class ?? ""}`}
    />
  );
}

export function MenuSeparator(props: MenuSeparatorProps) {
  const [local, rest] = split(props, ["class"]);
  return <BaseMenuSeparator {...rest} class={`my-1 h-px bg-border ${local.class ?? ""}`} />;
}

export function Popover(props: PopoverProps) {
  const [local, rest] = split(props, [
    "offset",
    "popupClass",
    "popupStyle",
    "popupMacos",
    "popupStartingStyle",
    "popupEndingStyle",
  ]);
  const motion = () => popupMotionProps(rest.placement);
  return (
    <BasePopover
      {...rest}
      offset={local.offset ?? 6}
      popupClass={local.popupClass ?? `${glassPopupClass} ${popupTransitionClass} p-1.5`}
      popupStyle={local.popupStyle ?? glassStyle()}
      popupMacos={local.popupMacos ?? popoverMacosProps}
      popupStartingStyle={local.popupStartingStyle ?? motion().popupStartingStyle}
      popupEndingStyle={local.popupEndingStyle ?? motion().popupEndingStyle}
    />
  );
}

export function Dialog(props: DialogProps) {
  const [local, rest] = split(props, ["animation", "backdropClass", "class"]);
  return (
    <BaseDialog
      {...rest}
      animation={local.animation ?? dialogAnimation("fade")}
      backdropClass={local.backdropClass ?? "bg-black/60"}
      class={local.class ?? "absolute inset-0 items-center justify-center"}
    />
  );
}

export function Tooltip(props: TooltipProps) {
  const [local, rest] = split(props, ["delay", "class"]);
  return (
    <BaseTooltip
      {...rest}
      delay={local.delay ?? 250}
      class={`rounded-(--radius) corner-squircle border border-border bg-popover px-2 py-1 text-xs text-popover-foreground shadow-md ${local.class ?? ""}`}
    />
  );
}

export type ToastTone = "info" | "success" | "error";

const TOAST_TONE_CLASSES: Record<ToastTone, string> = {
  info: "border-border bg-popover text-popover-foreground",
  success: "border-success/40 bg-popover text-success",
  error: "border-destructive/50 bg-popover text-destructive",
};

export interface UiToastProps extends Omit<ToastProps, "class"> {
  tone?: ToastTone;
  class?: string;
}

export function Toast(props: UiToastProps) {
  const [local, rest] = split(props, ["tone", "class"]);
  return (
    <BaseToast
      {...rest}
      class={`rounded-lg corner-squircle border px-3 py-1.5 shadow-xl ${TOAST_TONE_CLASSES[local.tone ?? "info"]} ${local.class ?? ""}`}
    />
  );
}

/** Shows a native platform AlertDialog (macOS sheet/alert, iOS/Android system alert). */
export function confirmAlert(options: AlertDialogOptions): Promise<AlertDialogResult> {
  return AlertDialog.show(options);
}
