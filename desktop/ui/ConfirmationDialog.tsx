import { View, token, type JSX } from "nsh";
import { Text } from "../screens/fontScale";
import { Dialog, DialogSurface } from "./Overlay";
import { Icon } from "./Icon";
import { Button } from "./Button";

/** For confirmations with live checks, pending state or inline recovery. */
export function ConfirmationDialog(props: {
  label: string; title: string; action?: string; actionLabel?: string; cancelLabel?: string;
  destructive?: boolean; busy: boolean; onCancel: () => void; onConfirm: () => void;
  children: JSX.Element;
}) {
  return <Dialog accessibilityLabel={props.label} closeOnBackdropPress={false} closeOnEscape={!props.busy}
    onOpenChange={({ open }) => { if (!open && !props.busy) props.onCancel(); }}>
    <DialogSurface class="w-[420px] max-w-[92%] gap-3 p-4">
      <Icon name={props.destructive ? "alert" : "clock"} size={24}
        color={token(props.destructive ? "dev-caution" : "dev-link")} />
      <Text role="header" class="text-(length:--text-dialog) font-semibold text-foreground">{props.title}</Text>
      {props.children}
      <View class="flex-row gap-2 pt-1">
        <Button accessibilityLabel={props.cancelLabel ?? "Cancel"} disabled={props.busy}
          class="min-w-0 flex-1 rounded-full" onPress={props.onCancel}>
          <Text class="text-xs text-foreground">Cancel</Text>
        </Button>
        {props.action && <Button variant={props.destructive ? "danger" : "primary"}
          accessibilityLabel={props.actionLabel ?? props.action} disabled={props.busy}
          class="min-w-0 flex-1 rounded-full" onPress={props.onConfirm}>
          <Text class={`text-xs font-semibold ${props.destructive ? "text-destructive-foreground" : "text-primary-foreground"}`}>{props.action}</Text>
        </Button>}
      </View>
    </DialogSurface>
  </Dialog>;
}
