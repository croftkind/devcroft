import { View, type JSX, type ViewStyle } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { Text } from "../screens/fontScale";
import { Spinner as BaseSpinner } from "../screens/workspaceUI";
import { rowPressClass } from "./motion";

export function Surface(props: { class?: string; style?: ViewStyle; children?: JSX.Element }) {
  return (
    <View
      style={props.style}
      class={`gap-3 rounded-xl corner-squircle border border-border bg-card p-4 ${props.class ?? ""}`}
    >
      {props.children}
    </View>
  );
}

export type BadgeTone = "neutral" | "primary" | "success" | "warning" | "destructive";

const BADGE_CLASSES: Record<BadgeTone, string> = {
  neutral: "border-border bg-muted text-muted-foreground",
  primary: "border-ring/40 bg-dev-cursor-fill text-ring",
  success: "border-success/40 bg-success/15 text-success",
  warning: "border-warning/40 bg-warning/15 text-warning",
  destructive: "border-destructive/40 bg-destructive/15 text-dev-negative",
};

export function Badge(props: { label: string; tone?: BadgeTone; mono?: boolean; class?: string }) {
  return (
    <View class={`shrink-0 items-center justify-center rounded-sm corner-squircle border px-1.5 py-0.5 ${BADGE_CLASSES[props.tone ?? "neutral"]} ${props.class ?? ""}`}>
      <Text class={`text-(length:--text-meta) font-medium ${props.mono ? "font-mono" : ""}`}>{props.label}</Text>
    </View>
  );
}

export function ListItem(props: {
  label: string;
  selected?: boolean;
  disabled?: boolean;
  onPress?: () => void;
  class?: string;
  children?: JSX.Element;
}) {
  return (
    <BaseButton
      accessibilityLabel={props.label}
      selected={props.selected}
      disabled={props.disabled}
      onPress={props.onPress}
      class={`min-h-8 flex-row items-center gap-2 rounded-(--radius) corner-squircle px-2.5 py-1.5 text-foreground hover:bg-accent/70 selected:bg-accent focus-visible:outline-2 focus-visible:outline-ring disabled:opacity-45 ${rowPressClass} ${props.class ?? ""}`}
    >
      {props.children}
    </BaseButton>
  );
}

export function Separator(props: { vertical?: boolean; class?: string }) {
  return <View class={`${props.vertical ? "w-px self-stretch" : "h-px w-full"} bg-border ${props.class ?? ""}`} />;
}

export const Spinner = BaseSpinner;
