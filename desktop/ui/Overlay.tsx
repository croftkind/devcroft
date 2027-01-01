import { split, View, type ViewProps } from "nsh";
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
import { legacyBackdrop, materialStyle, popupClass } from "./glass";
import { dialogAnimation, popupMotionProps, rowPressClass } from "./motion";

type PopupProps<T> = Omit<T, "popupClass" | "popupStyle" | "popupMacos"> & {
  popupWidth?: number;
  flush?: boolean;
};

export function Menu(props: PopupProps<MenuProps>) {
  const [local, rest] = split(props, [
    "offset",
    "popupWidth",
    "flush",
    "popupStartingStyle",
    "popupEndingStyle",
  ]);
  const motion = () => popupMotionProps(rest.placement);
  return (
    <BaseMenu
      {...rest}
      offset={local.offset ?? 4}
      popupClass={`${popupClass} ${local.flush ? "" : "gap-0.5 p-1"}`}
      popupStyle={{ ...materialStyle("popup"), minWidth: local.popupWidth ? undefined : 180, width: local.popupWidth }}
      popupMacos={legacyBackdrop("menu")}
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
      class={`min-h-7 flex-row items-center gap-2 rounded-(--radius-row) corner-squircle px-2 py-1 text-xs text-popover-foreground hover:bg-dev-glass-hover focus:bg-dev-glass-focus disabled:opacity-45 ${rowPressClass} ${local.class ?? ""}`}
    />
  );
}

export function MenuSeparator(props: MenuSeparatorProps) {
  const [local, rest] = split(props, ["class"]);
  return <BaseMenuSeparator {...rest} class={`my-1 h-px bg-border ${local.class ?? ""}`} />;
}

export function Popover(props: PopupProps<PopoverProps>) {
  const [local, rest] = split(props, [
    "offset",
    "popupWidth",
    "flush",
    "popupStartingStyle",
    "popupEndingStyle",
  ]);
  const motion = () => popupMotionProps(rest.placement);
  return (
    <BasePopover
      {...rest}
      offset={local.offset ?? 6}
      popupClass={`${popupClass} ${local.flush ? "" : "p-1.5"}`}
      popupStyle={{ ...materialStyle("popup"), width: local.popupWidth }}
      popupMacos={legacyBackdrop("popover")}
      popupStartingStyle={local.popupStartingStyle ?? motion().popupStartingStyle}
      popupEndingStyle={local.popupEndingStyle ?? motion().popupEndingStyle}
    />
  );
}

export function DialogSurface(props: ViewProps) {
  const [local, rest] = split(props, ["class", "style", "children"]);
  return <View {...rest} class={`overflow-hidden rounded-(--radius-dialog) corner-squircle ${local.class ?? ""}`}
    style={[materialStyle("dialog"), local.style]}>{local.children}</View>;
}

export function Dialog(props: DialogProps) {
  const [local, rest] = split(props, ["animation", "backdropClass", "class"]);
  return (
    <BaseDialog
      {...rest}
      animation={local.animation ?? dialogAnimation("fade")}
      backdropClass={local.backdropClass ?? "bg-dev-scrim"}
      class={local.class ?? "absolute inset-0 items-center justify-center"}
    />
  );
}

export function Tooltip(props: TooltipProps) {
  const [local, rest] = split(props, ["delay", "class", "style"]);
  return (
    <BaseTooltip
      {...rest}
      delay={local.delay ?? 250}
      style={[materialStyle("popup"), local.style]}
      class={`rounded-(--radius) corner-squircle px-2 py-1 text-xs text-popover-foreground ${local.class ?? ""}`}
    />
  );
}

export type ToastTone = "info" | "success" | "error";

const TOAST_TONE_CLASSES: Record<ToastTone, string> = {
  info: "text-popover-foreground",
  success: "text-success",
  error: "text-dev-negative",
};

export interface UiToastProps extends Omit<ToastProps, "class"> {
  tone?: ToastTone;
  class?: string;
}

export function Toast(props: UiToastProps) {
  const [local, rest] = split(props, ["tone", "class", "style"]);
  return (
    <BaseToast
      {...rest}
      style={[materialStyle("toast"), local.style]}
      class={`rounded-(--radius-popup) corner-squircle px-3 py-1.5 ${TOAST_TONE_CLASSES[local.tone ?? "info"]} ${local.class ?? ""}`}
    />
  );
}

/** Shows a native platform AlertDialog (macOS sheet/alert, iOS/Android system alert). */
export function confirmAlert(options: AlertDialogOptions): Promise<AlertDialogResult> {
  return AlertDialog.show(options);
}
