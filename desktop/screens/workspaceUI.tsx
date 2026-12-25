import { Canvas, Path2D, Storage, View, createMotion, platform, signal, type MacOsBackdrop, type ViewRef, type ViewStyle } from "nsh";
import type { JSX } from "nsh/jsx-runtime";
import { Text } from "./fontScale";
import { Button } from "nsh/base";
import { isAvailable as desktopAvailable, windowState } from "nsh/desktop";
import type { PaneId } from "./navigation/navigationStore";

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
export const sidebarFilterClass = "h-[30px] min-w-0 flex-1 flex-row items-center gap-1.5 rounded-[9px] corner-squircle bg-[#ffffff10] px-2.5";
export const workspaceSurfaceClass = "border border-[#2c2c34] bg-dev-panel corner-squircle";
export const toolbarButtonClass = "h-7 shrink-0 flex-row items-center justify-center gap-1.5 rounded-full border border-transparent px-2.5 hover:bg-[#ffffff14] selected:bg-[#ffffff1f] focus-visible:border-[#819bf6]";
export const glassControlClass = isMacos
  ? toolbarButtonClass
  : `${toolbarButtonClass} border-dev-toolbar-outline bg-[linear-gradient(to_bottom,#343842dc,#1b1e25df)] shadow-lg`;
export const headerIconButtonClass = `${glassControlClass} h-8 w-8 px-0`;
export const headerPillButtonClass = `${glassControlClass} h-8`;
export const glassPillClass = isMacos
  ? "h-8 shrink-0 flex-row items-center gap-1.5 rounded-full px-2.5"
  : "h-8 shrink-0 flex-row items-center gap-1.5 rounded-full border border-dev-toolbar-outline bg-dev-toolbar px-2.5";
export const segmentedToolbarClass = isMacos
  ? "shrink-0 flex-row items-center gap-0.5 rounded-full p-0.5"
  : "shrink-0 flex-row items-center gap-0.5 rounded-full border border-dev-toolbar-outline bg-dev-toolbar p-0.5";
export const sidebarControlSurfaceClass = "rounded-full border border-dev-toolbar-outline bg-dev-toolbar";
export const sidebarTabsClass = `${sidebarControlSurfaceClass} h-[30px] shrink-0 flex-row items-stretch gap-0.5 p-[3px]`;
export const sidebarTabClass = "relative min-w-0 flex-1 flex-row items-center justify-center gap-1 rounded-full border border-transparent hover:bg-[#ffffff10] selected:bg-[#ffffff20] focus-visible:border-dev-focus";
export const sidebarIconButtonClass = `${sidebarControlSurfaceClass} h-[30px] w-[30px] shrink-0 items-center justify-center hover:bg-[#ffffff14] selected:bg-[#ffffff20] focus-visible:border-dev-focus`;
export const sidebarIconColor = "rgba(255, 255, 255, 0.56)";
export const glassPopupClass = isMacos
  ? "overflow-hidden rounded-2xl corner-squircle bg-[#18191e48]"
  : "overflow-hidden rounded-2xl corner-squircle border border-[#ffffff26] bg-[#22242dea] shadow-xl";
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

const iconPaths = {
  agents: "M15 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2 M18 15a4 4 0 0 1 4 4v2 M13 7a4 4 0 1 1-8 0 4 4 0 0 1 8 0Z M17 3a4 4 0 0 1 0 8",
  user: "M5 21v-2a4 4 0 0 1 4-4h6a4 4 0 0 1 4 4v2 M16 7a4 4 0 1 1-8 0 4 4 0 0 1 8 0Z",
  alert: "M12 3 22 20H2Z M12 9v4m0 3v.5",
  file: "M5 3h9l5 5v13H5Z M14 3v6h5 M8 13h8m-8 4h8",
  stop: "M6 6h12v12H6Z",
  grid: "M3 3H10V10H3Z M14 3H21V10H14Z M3 14H10V21H3Z M14 14H21V21H14Z",
  chat: "M21 11.5a8.5 8.5 0 0 1-8.5 8.5H4l1.5-4A8.5 8.5 0 1 1 21 11.5Z",
  bubble: "M4 4h16a1 1 0 0 1 1 1v11a1 1 0 0 1-1 1H9l-5 4v-4H3a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1Z",
  tool: "M14.7 6.3 18 3a5 5 0 0 0-6.8 6.8L4 17a2.12 2.12 0 0 0 3 3l7.2-7.2A5 5 0 0 0 21 6l-3.3 3.3Z",
  book: "M5 3h14v18H6a2 2 0 0 1 0-4h13M5 3a2 2 0 0 0-2 2v14M7 7h8M7 11h5",
  settings: "M10 3h4l.6 3 2 .9 2.5-1.6 2.8 2.8-1.6 2.5.9 2 3 .6v4l-3 .6-.9 2 1.6 2.5-2.8 2.8-2.5-1.6-2 .9-.6 3h-4l-.6-3-2-.9-2.5 1.6-2.8-2.8 1.6-2.5-.9-2-3-.6v-4l3-.6.9-2L2.1 8.1l2.8-2.8 2.5 1.6 2-.9Z M15.4 15.2a3.4 3.4 0 1 0-6.8 0 3.4 3.4 0 1 0 6.8 0Z",
  search: "M16 10a6 6 0 1 0-12 0 6 6 0 0 0 12 0ZM15 15l5 5",
  lock: "M5 10h14v10H5ZM8 10V7a4 4 0 0 1 8 0v3",
  chevron: "m6 9 6 6 6-6",
  chevronRight: "m9 6 6 6-6 6",
  chevronUp: "m18 15-6-6-6 6",
  right: "m9 6 6 6-6 6",
  barChart: "M6 20V14M12 20V6M18 20V10",
  image: "M4 5h16a1 1 0 0 1 1 1v12a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1Z M8.5 10a1.5 1.5 0 1 0 0-3 1.5 1.5 0 0 0 0 3Z M21 15l-5-5-11 9",
  fileCode: "M5 3h9l5 5v13H5Z M14 3v6h5 M10 13l-2 2 2 2 M14 13l2 2-2 2",
  plus: "M12 5v14M5 12h14",
  layers: "m12 3 10 5-10 5L2 8l10-5ZM2 12l10 5 10-5M2 16l10 5 10-5",
  branch: "M8 6a2 2 0 1 0-4 0 2 2 0 0 0 4 0ZM8 18a2 2 0 1 0-4 0 2 2 0 0 0 4 0ZM20 17a2 2 0 1 0-4 0 2 2 0 0 0 4 0ZM6 8v8M18 15v-3a6 6 0 0 0-6-6h-1",
  folder: "M3 5h6l2 3h10v11H3Z",
  terminal: "m4 6 6 6-6 6m9 0h7",
  command: "M9 7V6a2 2 0 1 0-2 2h10a2 2 0 1 0-2-2v12a2 2 0 1 0 2-2H7a2 2 0 1 0 2 2V7Z",
  refresh: "M20 8a8 8 0 1 0 .3 8M20 3v6h-6",
  panelLeft: "M3 4h18v16H3Z M9 4v16",
  listView: "M3 3h6v7H3zM3 14h6v7H3zM13 4h8m-8 5h5m-5 6h8m-8 5h5",
  panelRight: "M3 4h18v16H3Z M15 4v16",
  panelBottom: "M3 4h18v16H3Z M3 14h18",
  inbox: "M3 13l3-7h12l3 7v6H3Z M3 13h5l2 3h4l2-3h5",
  sliders: "M5 3v8m0 4v6m7-18v3m0 4v11m7-18v11m0 4v3M3 11h4m3-5h4m3 12h4",
  spark: "M12 2v20M2 12h20M5 5l14 14M19 5 5 19",
  code: "m8 6-6 6 6 6m8-12 6 6-6 6",
  shield: "M12 3 4 6v5c0 5 3 8 8 10 5-2 8-5 8-10V6Z m-3 9 2 2 4-5",
  chip: "M5 5h14v14H5Z M9 9h6v6H9Z M9 2v3m6-3v3m-6 14v3m6-3v3M2 9h3m-3 6h3m14-6h3m-3 6h3",
  reply: "M5 4v8a4 4 0 0 0 4 4h11m-5-5 5 5-5 5",
  clip: "M19 8 9 18a3 3 0 0 1-4-4L15 4a4 4 0 0 1 6 6L11 20a6 6 0 0 1-8-8l8-8",
  compact: "m4 20 6-6m-5 0h5v5m10-15-6 6m0-5v5h5",
  send: "M12 20V4m-7 7 7-7 7 7",
  arrowLeft: "M19 12H5m6-6-6 6 6 6",
  externalLink: "M14 5h5v5M10 14 19 5M19 14v5H5V5h5",
  link: "M10 13a5 5 0 0 0 7.07 0l2.83-2.83a5 5 0 0 0-7.07-7.07L11 4.93M14 11a5 5 0 0 0-7.07 0L4.1 13.83a5 5 0 0 0 7.07 7.07L13 19.07",
  eye: "M2 12s3.5-6 10-6 10 6 10 6-3.5 6-10 6-10-6-10-6Z M12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6Z",
  edit: "M12 20h9M16.5 3.5a2.12 2.12 0 1 1 3 3L7 19l-4 1 1-4Z",
  close: "m5 5 14 14M19 5 5 19",
  check: "m5 12 4 4L19 6",
  pause: "M8 5v14M16 5v14",
  failed: "M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0Z M9 9l6 6m0-6-6 6",
  hand: "M6 12V6a1.5 1.5 0 0 1 3 0v5-7a1.5 1.5 0 0 1 3 0v7-6a1.5 1.5 0 0 1 3 0v6-4a1.5 1.5 0 0 1 3 0v8a7 7 0 0 1-13 4l-3-6q0-3 4 0Z",
  checkCircle: "M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0Z m-13 0 2 2 4-4",
  circle: "M20 12a8 8 0 1 1-16 0 8 8 0 0 1 16 0Z",
  copy: "M9 9h10v11H9Z M5 15H4a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1h10a1 1 0 0 1 1 1v1",
  mail: "M3 6h18v12H3Z M3 7l9 6 9-6",
  clock: "M12 6v6l4 2 M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0Z",
  trash: "M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 10v7m4-7v7",
  archive: "M3 4h18v5H3ZM5 9v11h14V9M10 13h4",
  more: "M4 12h.1m7.9 0h.1m7.9 0h.1",
} satisfies Record<string, string>;

export type IconName = keyof typeof iconPaths;

const iconPathCache = new Map<IconName, Path2D>();

function cachedIconPath(name: IconName): Path2D {
  let path = iconPathCache.get(name);
  if (!path) {
    path = new Path2D(iconPaths[name]);
    iconPathCache.set(name, path);
  }
  return path;
}

export function Icon(props: { name: IconName; size?: number; color?: string }) {
  return (
    <Canvas
      accessibilityElementsHidden
      style={{ width: props.size ?? 16, height: props.size ?? 16, flexShrink: 0 }}
      draw={(ctx, size) => {
        const scale = size.width / (props.name === "settings" ? 30 : 24);
        ctx.scale(scale, scale);
        if (props.name === "settings") ctx.translate(3, 0);
        ctx.strokeStyle = props.color ?? "#90909a";
        ctx.lineWidth = 1.75;
        ctx.lineCap = "round";
        ctx.lineJoin = "round";
        ctx.stroke(cachedIconPath(props.name));
      }}
    />
  );
}

export function Spinner(props: { size?: number; color?: string; label?: string }) {
  const size = props.size ?? 14;
  const color = props.color ?? "#7aa2f7";
  const motion = createMotion({ enter: "spin" });
  return (
    <View
      accessibilityLabel={props.label ?? "Loading"}
      class="shrink-0 items-center justify-center"
      style={{ width: size, height: size, ...motion.style }}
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
      class={`relative h-8 w-8 shrink-0 items-center justify-center rounded-full border border-transparent hover:bg-[#ffffff14] selected:bg-[#ffffff24] focus-visible:border-dev-focus disabled:opacity-40 ${props.class ?? ""}`}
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
