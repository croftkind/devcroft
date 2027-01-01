import {
  token,
  effect,
  Canvas,
  Storage,
  View,
  createMotion,
  reduceMotion,
  signal,
  type ViewStyle,
} from "nsh";
import type { JSX } from "nsh/jsx-runtime";
import { Text } from "./fontScale";
import type { PaneId } from "./navigation/navigationStore";
import { iconButtonPressClass } from "../ui/motion";
import { chromePaneSurfaceClass } from "../ui/glass";

export { chromePaneSurfaceClass, rootWindowSurfaceClass, legacyBackdrop, overlayPaneGlassStyle, glassControlStyle, materialStyle } from "../ui/glass";
export { Icon, type IconName } from "../ui/Icon";

export interface WorkspaceScreen {
  sidebar?: SidebarSlot;
  header?: CenterHeaderSlot;
  inspector?: RightPaneSlot;
  render: () => JSX.Element;
}

export interface SidebarSlot {
  /** Pane ID for keyboard navigation focus ring & focus tracking (none when omitted). */
  pane?: () => PaneId | null;
  /** Filter or search control rendered below the workspace picker. */
  searchAction?: () => JSX.Element;
  create?: () => void;
  createDisabled?: () => boolean;
  surfaceToolbar?: () => JSX.Element;
  /** Sidebar body rendered inside the shared sidebar. */
  render: () => JSX.Element;
}

export interface CenterHeaderSlot {
  /** Accessibility labels for the shared sidebar toggle button (defaults to "Hide sidebar" / "Show sidebar"). */
  sidebarToggleLabel?: () => { hide: string; show: string };
  /** Contextual creation or back action next to the sidebar toggle. */
  primary?: () => JSX.Element;
  create?: () => void;
  utilities?: () => JSX.Element;
  scrolledTitle?: () => string | undefined;
  scrollToTop?: () => void;
  /** Item-specific controls below workspace navigation. */
  leading?: () => JSX.Element;
  /** Optional centered control (e.g., Session view picker or Artifact preview/source toggle). */
  center?: () => JSX.Element;
  /** Trailing action buttons rendered on the right edge of the center header. */
  trailing?: () => JSX.Element;
}

export interface RightPaneSlot {
  available: () => boolean;
  /** Accessibility label for the right pane container. */
  label: () => string;
  /** Pane ID for keyboard navigation focus ring & focus tracking. */
  pane?: () => PaneId | null;
  /** Optional header content rendered inside the shared 52px right-pane header. */
  header?: () => JSX.Element;
  /** Optional extra classes for the right-pane header (e.g., "justify-center"). */
  headerClass?: () => string;
  /** Optional bottom border on the right-pane header. */
  headerBorder?: () => boolean;
  /** Right pane body rendered below the shared header. */
  render: () => JSX.Element;
}

export const PANE_HEADER_HEIGHT = 52;
export const paneHeaderClass = "h-[52px] shrink-0 items-center gap-2 px-2.5";
export const floatingWorkspaceMarginClass = "mx-6 mt-11 mb-6";
export const centerPaneSurfaceClass = "bg-dev-canvas";
export const runningColor = () => token("dev-link");
export const continuousCornerStyle = { borderCurve: "continuous" } satisfies ViewStyle;
export const rightPaneSurfaceClass = () => `border-l border-dev-divider ${chromePaneSurfaceClass()}`;
export const sessionSectionClass = "border-b border-dev-divider px-1 pb-1.5";
export const inspectorCardClass = "overflow-hidden rounded-[12px] corner-squircle border border-dev-divider bg-dev-field px-1 py-0.5";
export const inspectorBodyClass = "gap-1.5 px-2 pb-3";
export const sidebarFilterClass = "min-h-[30px] min-w-0 flex-1 flex-row items-center gap-1.5 rounded-[9px] corner-squircle bg-dev-row px-2.5";
export { toolbarButtonClass, glassControlClass, headerIconButtonClass, headerPillButtonClass } from "../ui/toolbar";
export const sidebarControlSurfaceClass = "rounded-full border border-dev-toolbar-outline bg-dev-toolbar";
export const sidebarIconButtonClass = `${sidebarControlSurfaceClass} h-[30px] w-[30px] shrink-0 items-center justify-center hover:bg-dev-row-hover active:bg-dev-row-selected selected:bg-dev-row-selected focus-visible:border-dev-focus ${iconButtonPressClass}`;

export const sidebarResizeHandleClass = "bg-dev-divider group-hover:bg-dev-link/16 group-active:bg-dev-link";

export const SIDEBAR_MIN_WIDTH = 200;
export const SIDEBAR_MAX_WIDTH = 480;
export const INSPECTOR_MIN_WIDTH = 255;
export const INSPECTOR_MAX_WIDTH = 640;

function storedPaneWidth(key: string, initial: number, min: number, max: number) {
  const width = signal(initial);
  let resized = false;
  void Storage.getItem(key).then((raw) => {
    const parsed = Math.round(Number(raw));
    if (!resized && parsed >= min && parsed <= max) width.set(parsed);
  }).catch(() => {});

  const resize = (next: number) => {
    if (!Number.isFinite(next)) return;
    resized = true;
    const value = Math.round(Math.min(max, Math.max(min, next)));
    width.set(value);
    void Storage.setItem(key, String(value)).catch(() => {});
  };
  return { width, resize };
}

export const { width: appSidebarWidth, resize: setAppSidebarWidth } =
  storedPaneWidth("devcroft.ui.sidebarWidth", 304, SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH);
export const appInspectorWidth =
  storedPaneWidth("devcroft.ui.sessionInspectorWidth", 320, INSPECTOR_MIN_WIDTH, INSPECTOR_MAX_WIDTH);

export function Spinner(props: { size?: number; color?: string; label?: string }) {
  const size = () => props.size ?? 14;
  const motion = createMotion();
  effect(() => {
    if (!reduceMotion()) void motion.play("spin");
    return () => motion.reset();
  });
  return (
    <View
      accessibilityLabel={props.label ?? "Loading"}
      class="shrink-0 items-center justify-center"
      style={reduceMotion() ? { width: size(), height: size() } : { width: size(), height: size(), ...motion.style }}
    >
      <Canvas
        accessibilityElementsHidden
        style={{ width: size(), height: size() }}
        draw={(ctx, bounds) => {
          const cx = bounds.width / 2;
          const cy = bounds.height / 2;
          const r = Math.max(2, bounds.width / 2 - 1.5);
          ctx.lineWidth = 1.75;
          ctx.lineCap = "round";
          ctx.strokeStyle = token("dev-glass-edge");
          ctx.beginPath();
          ctx.arc(cx, cy, r, 0, Math.PI * 2);
          ctx.stroke();
          ctx.strokeStyle = props.color ?? runningColor();
          ctx.beginPath();
          ctx.arc(cx, cy, r, -Math.PI / 2, Math.PI * 0.65);
          ctx.stroke();
        }}
      />
    </View>
  );
}

export { IconButton } from "../ui/Button";

export function WorkspaceMark(props: { initials: string; color: string; size?: "large" | "small"; round?: boolean }) {
  const large = () => props.size === "large";
  const dimensions = () => large() ? "h-10 w-10" : props.size === "small" ? "h-4 w-4" : "h-[19px] w-[19px]";
  return (
    <View
      class={`shrink-0 items-center justify-center ${dimensions()} ${props.round ? "rounded-full" : large() ? "rounded-[10px]" : "rounded-[5px]"}`}
      style={{ backgroundColor: props.color }}
    >
      <Text class={`font-bold text-dev-badge-label ${large() ? "text-[13px]" : "text-[10px]"}`}>{props.initials}</Text>
    </View>
  );
}

export function WorkspaceBadge(props: { label: string; compact?: boolean }) {
  const isWork = () => props.label.toLowerCase().includes("work");
  return (
    <Text class={`shrink-0 rounded border text-[10px] ${props.compact ? "max-w-[78px] line-clamp-1 px-1 font-medium" : "px-1.5 py-0.5 font-semibold"} ${isWork()
      ? "border-dev-link/35 bg-dev-link/10 text-dev-link"
      : "border-dev-violet/35 bg-dev-violet/10 text-dev-violet"}`}>
      {props.label}
    </Text>
  );
}

export function StatusDot(props: { color: string }) {
  return <View class="h-1.5 w-1.5 shrink-0 rounded-full" style={{ backgroundColor: props.color }} />;
}
