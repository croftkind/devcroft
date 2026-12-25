import { Canvas, Storage, View, createMotion, platform, reduceMotion, signal, type MacOsBackdrop, type ViewRef, type ViewStyle } from "nsh";
import type { JSX } from "nsh/jsx-runtime";
import { Text } from "./fontScale";
import { Button } from "nsh/base";
import { isAvailable as desktopAvailable, windowState } from "nsh/desktop";
import type { PaneId } from "./navigation/navigationStore";
import { Icon, type IconName } from "../ui/Icon";
import { buttonPressClass, colorTransitionClass, iconButtonPressClass, popupTransitionClass } from "../ui/motion";

export { Icon, type IconName };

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
  toggle: () => void;
  /** Whether the right pane is currently open. */
  open: () => boolean;
  /** Whether the right pane is docked inline (true) or overlaid on the center pane (false). */
  docked?: () => boolean;
  /** Accessibility label for the right pane container. */
  label: () => string;
  /** Pane ID for keyboard navigation focus ring & focus tracking. */
  pane?: () => PaneId | null;
  /** Fixed width in pixels (or overlay width when resizable is set). Defaults to 340. */
  width?: () => number;
  /** Optional resizable docked configuration (e.g., PR review chat). */
  resizable?: {
    size: () => number;
    minSize: number;
    maxSize: number;
    handleLabel: string;
  };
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
export const centerPaneSurfaceClass = "bg-dev-canvas";
export const runningColor = "#71a9fe";
export const isMacos = platform.os === "macos";
const macosMajorVersion = isMacos ? parseInt(platform.version, 10) : 0;
/** macOS 26+ renders native Liquid Glass (`glassEffect`); earlier macOS uses `NSVisualEffectView` backdrops. */
export const isPreLiquidMacos = isMacos && (Number.isNaN(macosMajorVersion) || macosMajorVersion < 26);

/** True when the desktop window is unfocused so glass chrome can paint calmly opaque. */
export const isWindowInactive = () => desktopAvailable && windowState()?.focused === false;

export const paneSurfaceClass = isMacos ? "bg-transparent" : "bg-[#1c1d21d8]";
/** Surface class for sidebars and inspector panes; paints calm opaque chrome when unfocused. */
export const chromePaneSurfaceClass = () =>
  !isMacos ? "bg-[#1c1d21d8]" : isWindowInactive() ? "bg-dev-sidebar" : "bg-transparent";
export const rootWindowSurfaceClass = () =>
  !isMacos ? "bg-dev-canvas" : isWindowInactive() ? "bg-dev-sidebar" : "bg-transparent";

export const paneGlassStyle: ViewStyle = isMacos ? {} : { backdropFilter: "blur(40px)" };
export const overlayPaneGlassStyle: ViewStyle = isMacos
  ? {
      glassEffect: "regular",
      glassTintColor: "rgba(22, 23, 28, 0.58)",
      backdropFilter: "blur(24px) saturate(1.4)",
      borderCurve: "continuous",
    }
  : { backdropFilter: "blur(40px)" };

const preLiquidBackdrop = (material: MacOsBackdrop["material"]): { backdrop: MacOsBackdrop } | undefined =>
  isPreLiquidMacos
    ? { backdrop: { material, blending: "behindWindow", state: "followsWindowActiveState" } }
    : undefined;

/** Explicit `NSVisualEffectView` backdrops are only set on macOS < 26 so they never override Liquid Glass on macOS 26+. */
export const paneMacosProps = preLiquidBackdrop("sidebar");
export const popupMacosProps = preLiquidBackdrop("menu");
export const popoverMacosProps = preLiquidBackdrop("popover");

export const continuousCornerStyle = { borderCurve: "continuous" } satisfies ViewStyle;
export const rightPaneSurfaceClass = () => `border-l border-dev-divider ${chromePaneSurfaceClass()}`;
export const sessionSectionClass = "border-b border-dev-divider px-1 pb-1.5";
export const inspectorCardClass = "overflow-hidden rounded-[12px] corner-squircle border border-[#ffffff11] bg-[#0c0d11] px-1 py-0.5 shadow-sm";
export const inspectorBodyClass = "gap-1.5 px-2 pb-3";
export const sidebarFilterClass = "min-h-[30px] min-w-0 flex-1 flex-row items-center gap-1.5 rounded-[9px] corner-squircle bg-[#ffffff10] px-2.5";
export const workspaceSurfaceClass = "border border-[#2c2c34] bg-dev-panel corner-squircle";
export const toolbarButtonClass = `min-h-7 shrink-0 flex-row items-center justify-center gap-1.5 rounded-full border border-transparent px-2.5 hover:bg-[#ffffff14] active:bg-[#ffffff1e] selected:bg-[#ffffff1f] focus-visible:border-[#819bf6] ${buttonPressClass}`;
export const glassControlClass = isMacos
  ? toolbarButtonClass
  : `${toolbarButtonClass} border-dev-toolbar-outline bg-[linear-gradient(to_bottom,#343842dc,#1b1e25df)] shadow-lg`;
export const headerIconButtonClass = `${glassControlClass} h-8 w-8 px-0 active:scale-95 motion-reduce:active:scale-100`;
export const headerPillButtonClass = `${glassControlClass} min-h-8`;
export const glassPillClass = isMacos
  ? "min-h-8 shrink-0 flex-row items-center gap-1.5 rounded-full px-2.5"
  : "min-h-8 shrink-0 flex-row items-center gap-1.5 rounded-full border border-dev-toolbar-outline bg-dev-toolbar px-2.5";
export const segmentedToolbarClass = isMacos
  ? "shrink-0 flex-row items-center gap-0.5 rounded-full p-0.5"
  : "shrink-0 flex-row items-center gap-0.5 rounded-full border border-dev-toolbar-outline bg-dev-toolbar p-0.5";
export const sidebarControlSurfaceClass = "rounded-full border border-dev-toolbar-outline bg-dev-toolbar";
export const sidebarTabsClass = `${sidebarControlSurfaceClass} min-h-[30px] shrink-0 flex-row items-stretch gap-0.5 p-[3px]`;
export const sidebarTabClass = `relative min-w-0 flex-1 flex-row items-center justify-center gap-1 rounded-full border border-transparent hover:bg-[#ffffff10] active:bg-[#ffffff1c] selected:bg-[#ffffff20] focus-visible:border-dev-focus ${colorTransitionClass}`;
export const sidebarIconButtonClass = `${sidebarControlSurfaceClass} h-[30px] w-[30px] shrink-0 items-center justify-center hover:bg-[#ffffff14] active:bg-[#ffffff1e] selected:bg-[#ffffff20] focus-visible:border-dev-focus ${iconButtonPressClass}`;
export const sidebarIconColor = "rgba(255, 255, 255, 0.56)";
export const glassPopupClass = isMacos
  ? `overflow-hidden rounded-2xl corner-squircle bg-[#18191e48] ${popupTransitionClass}`
  : `overflow-hidden rounded-2xl corner-squircle border border-[#ffffff26] bg-[#22242dea] shadow-xl ${popupTransitionClass}`;
export const glassStyle: ViewStyle = {
  glassEffect: "regular",
  glassTintColor: "rgba(24, 25, 32, 0.55)",
  backdropFilter: "blur(24px) saturate(1.4)",
  borderCurve: "continuous",
  boxShadow: "0 0 0 0.5px rgba(255, 255, 255, 0.14), 0 10px 28px rgba(0, 0, 0, 0.26)",
};
export const glassControlStyle: ViewStyle = {
  glassEffect: "regular interactive",
  glassTintColor: "rgba(255, 255, 255, 0.06)",
  backdropFilter: "blur(24px)",
  borderCurve: "circular",
};
export const composerGlassClass = isMacos
  ? "rounded-[22px] corner-squircle bg-[#16171d73]"
  : "rounded-[22px] corner-squircle border border-[#ffffff16] bg-dev-panel shadow-xl";
export const composerGlassStyle: ViewStyle = isMacos
  ? {
      glassEffect: "regular",
      glassTintColor: "rgba(22, 23, 30, 0.56)",
      backdropFilter: "blur(24px) saturate(1.4)",
      borderCurve: "continuous",
      boxShadow: "0 0 0 0.5px rgba(255, 255, 255, 0.14), 0 8px 24px rgba(0, 0, 0, 0.24)",
    }
  : { borderCurve: "continuous" };
export const sidebarResizeHandleClass = "bg-dev-divider group-hover:bg-[#4e6fb5] group-active:bg-[#6e95e8]";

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
export const sessionInspectorWidth =
  storedPaneWidth("devcroft.ui.sessionInspectorWidth", 320, INSPECTOR_MIN_WIDTH, INSPECTOR_MAX_WIDTH);

export function Spinner(props: { size?: number; color?: string; label?: string }) {
  const size = props.size ?? 14;
  const color = props.color ?? "#7aa2f7";
  const motion = reduceMotion() ? null : createMotion({ enter: "spin" });
  return (
    <View
      accessibilityLabel={props.label ?? "Loading"}
      class="shrink-0 items-center justify-center"
      style={reduceMotion() || !motion ? { width: size, height: size } : { width: size, height: size, ...motion.style }}
    >
      <Canvas
        accessibilityElementsHidden
        style={{ width: size, height: size }}
        draw={(ctx, bounds) => {
          const cx = bounds.width / 2;
          const cy = bounds.height / 2;
          const r = Math.max(2, bounds.width / 2 - 1.5);
          ctx.lineWidth = 1.75;
          ctx.lineCap = "round";
          ctx.strokeStyle = "rgba(255, 255, 255, 0.14)";
          ctx.beginPath();
          ctx.arc(cx, cy, r, 0, Math.PI * 2);
          ctx.stroke();
          ctx.strokeStyle = color;
          ctx.beginPath();
          ctx.arc(cx, cy, r, -Math.PI / 2, Math.PI * 0.65);
          ctx.stroke();
        }}
      />
    </View>
  );
}

export function IconButton(props: {
  label: string;
  icon: IconName;
  class?: string;
  style?: ViewStyle;
  size?: number;
  color?: string;
  selected?: boolean;
  disabled?: boolean;
  badgeColor?: string;
  buttonRef?: (node: ViewRef) => void;
  onPress?: () => void;
}) {
  return (
    <Button
      ref={props.buttonRef}
      accessibilityLabel={props.label}
      onPress={props.onPress}
      selected={props.selected}
      disabled={props.disabled}
      style={props.style}
      class={`relative h-8 w-8 shrink-0 items-center justify-center rounded-full border border-transparent hover:bg-[#ffffff14] active:bg-[#ffffff1e] selected:bg-[#ffffff24] focus-visible:border-dev-focus disabled:opacity-40 ${iconButtonPressClass} ${props.class ?? ""}`}
    >
      <Icon name={props.icon} size={props.size} color={props.selected ? "#e2e2e9" : props.color} />
      {props.badgeColor && (
        <View
          accessibilityElementsHidden
          class="pointer-events-none absolute right-1 top-1 h-[5px] w-[5px] rounded-full"
          style={{ backgroundColor: props.badgeColor }}
        />
      )}
    </Button>
  );
}

export function WorkspaceMark(props: { initials: string; color: string; size?: "large" | "small"; round?: boolean }) {
  const large = props.size === "large";
  const dimensions = large ? "h-10 w-10" : props.size === "small" ? "h-4 w-4" : "h-[19px] w-[19px]";
  return (
    <View
      class={`shrink-0 items-center justify-center ${dimensions} ${props.round ? "rounded-full" : large ? "rounded-[10px]" : "rounded-[5px]"}`}
      style={{ backgroundColor: props.color }}
    >
      <Text class={`font-bold text-[#f5f6ff] ${large ? "text-[13px]" : "text-[10px]"}`}>{props.initials}</Text>
    </View>
  );
}

export function WorkspaceBadge(props: { label: string; compact?: boolean }) {
  const isWork = props.label.toLowerCase().includes("work");
  return (
    <Text class={`shrink-0 rounded border text-[10px] ${props.compact ? "max-w-[78px] line-clamp-1 px-1 font-medium" : "px-1.5 py-0.5 font-semibold"} ${isWork
      ? "border-[#304569] bg-[#1a2940] text-[#8ab4fb]"
      : "border-[#493c64] bg-[#262035] text-[#bba4f6]"}`}>
      {props.label}
    </Text>
  );
}

export function StatusDot(props: { color: string }) {
  return <View class="h-1.5 w-1.5 shrink-0 rounded-full" style={{ backgroundColor: props.color }} />;
}
