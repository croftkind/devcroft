import { HostBridge } from "devcroft/native";
import { Image, platform, signal, split, token, View, type JSX } from "nsh";
import { Collapsible } from "nsh/base";
import { Text } from "../screens/fontScale";
import { Button, type ButtonProps } from "./Button";
import { Icon, type IconName } from "./Icon";
import { glassControlStyle, materialStyle } from "./glass";
import { headerIconButtonClass, headerPillButtonClass, toolbarButtonClass } from "./toolbar";

const symbols = {
  panelLeft: "sidebar.left", panelRight: "sidebar.right", plus: "plus",
  terminal: "terminal", inbox: "tray", more: "ellipsis", sliders: "slider.horizontal.3", arrowLeft: "arrow.left",
} satisfies Partial<Record<IconName, string>>;
const symbolImages = new Map<string, string | null>();

export function ToolbarIcon(props: { name: keyof typeof symbols; color?: string }) {
  const source = () => {
    if (platform.os !== "macos") return null;
    const name = symbols[props.name];
    if (!symbolImages.has(name)) symbolImages.set(name, HostBridge.toolbarSymbol(name));
    return symbolImages.get(name);
  };
  return () => {
    const src = source();
    if (!src) return <Icon name={props.name} size={16} color={props.color ?? token("dev-body")} />;
    return <Image src={src} accessibilityElementsHidden
      style={{ width: 16, height: 16, objectFit: "contain", tintColor: props.color ?? token("dev-body") }} />;
  };
}

/** Only the outer capsule draws glass. Its segments use translucent states. */
export function ToolbarButton(props: Omit<ButtonProps, "embedded" | "variant" | "size"> & { grouped?: boolean }) {
  const [local, rest] = split(props, ["grouped", "iconOnly", "class", "style"]);
  return <Button {...rest} embedded iconOnly={local.iconOnly}
    class={`${local.grouped ? toolbarButtonClass : local.iconOnly ? headerIconButtonClass : headerPillButtonClass} ${local.grouped && local.iconOnly ? "size-7 px-0" : ""} ${local.class ?? ""}`}
    style={[local.grouped ? undefined : glassControlStyle(), local.style]} />;
}

export function ToolbarGroup(props: { children: JSX.Element }) {
  return <View class="min-h-8 shrink-0 flex-row items-center rounded-full p-0.5" style={materialStyle("group")}>
    {props.children}
  </View>;
}

export function NavigationPill(props: { back: () => void; forward: () => void; canBack: boolean; canForward: boolean }) {
  return <ToolbarGroup>
    <ToolbarButton grouped iconOnly accessibilityLabel="Back" disabled={!props.canBack} onPress={props.back}>
      <Icon name="arrowLeft" size={14} />
    </ToolbarButton>
    <ToolbarButton grouped iconOnly accessibilityLabel="Forward" disabled={!props.canForward} onPress={props.forward}>
      <View style={{ transform: [{ rotate: "180deg" }] }}><Icon name="arrowLeft" size={14} /></View>
    </ToolbarButton>
  </ToolbarGroup>;
}

export const inspectorSectionClass = "border-b border-dev-divider px-1 pb-1.5";

export function InspectorSection(props: {
  label: string; title: string; count: string | number; color?: string;
  hint?: string; action?: JSX.Element; children?: JSX.Element;
}) {
  const open = signal(true);
  return <Collapsible open={open()} class={inspectorSectionClass}
    content={<View class="gap-1 py-1">{props.children}</View>}>
    <View class="min-h-7 flex-row items-center gap-1">
      <Button embedded accessibilityLabel={props.label} accessibilityState={{ expanded: open() }}
        class="min-w-0 flex-1 min-h-7 flex-row items-center gap-1.5 rounded-md px-1 hover:bg-dev-glass-hover"
        onPress={() => open.update(value => !value)}>
        <Icon name={open() ? "chevron" : "right"} size={10} color={token("dev-caption")} />
        <Text class="shrink line-clamp-1 text-xs font-semibold text-dev-caption">{props.title}</Text>
        <Text class="font-mono text-xs" style={{ color: props.color ?? token("dev-caption") }}>{props.count}</Text>
        {props.hint && <Text class="ml-auto font-mono text-xs text-dev-subtle">{props.hint}</Text>}
      </Button>
      {props.action}
    </View>
  </Collapsible>;
}

export function SidebarRow(props: Omit<ButtonProps, "embedded"> & { cursor?: boolean }) {
  const [local, rest] = split(props, ["cursor", "class"]);
  return <Button {...rest} embedded
    class={`min-h-8 min-w-0 flex-row gap-2 rounded-(--radius-row) corner-squircle border px-2 py-1.5 focus-visible:border-dev-focus ${local.cursor ? "border-dev-cursor bg-dev-cursor-fill" : "border-transparent hover:bg-dev-glass-hover selected:bg-dev-glass-selected"} ${local.class ?? ""}`} />;
}
