import { LayoutAnimation, reduceMotion, type LayoutAnimationConfig, type ViewStyle } from "nsh";

/**
 * Shared motion tokens aligned with NSH Design Guides for macOS.
 *
 * Keep motion crisp, purposeful, and never ambient decoration.
 * Every transition, popup animation, `createMotion`, and `LayoutAnimation`
 * honors `reduceMotion()` / `motion-reduce:`.
 */
export const MOTION_DURATION = {
  /** Micro state feedback (hover tint, focus ring). */
  instant: 90,
  /** Control press, switch thumb, menu/popover entrance & exit. */
  fast: 150,
  /** Pane toggles (sidebar, inspector, terminal drawer) and dialogs. */
  base: 200,
  /** Larger view reveals where spatial continuity matters. */
  slow: 280,
} as const;

export const MOTION_EASING = {
  /** Smooth macOS deceleration for entrances and layout shifts. */
  standard: [0.22, 1, 0.36, 1] as const,
  /** Faster exit without overshoot. */
  exit: [0.4, 0, 1, 1] as const,
  /** Linear curve for continuous progress/spinners. */
  linear: "linear" as const,
} as const;

export const MOTION_DISTANCE = {
  /** Points a popup slides from its trigger edge on enter. */
  popupEnter: 4,
  /** Points a popup slides back toward its trigger edge on exit. */
  popupExit: 2,
  /** Points a dialog rises on enter. */
  dialog: 10,
  /** Points a toast slides from its edge. */
  toast: 8,
} as const;

export const MOTION_SCALE = {
  /** Tactile press scale for buttons and toggles. */
  buttonPress: 0.97,
  /** Slightly deeper tactile press for compact icon buttons. */
  iconPress: 0.95,
  /** Starting/ending scale for menus and popovers. */
  popup: 0.97,
  /** Starting/ending scale for dialogs. */
  dialog: 0.97,
} as const;

/**
 * Screen motion inventory:
 * - Buttons / Toggles (`desktop/ui/Button.tsx`, `Tabs.tsx`, `workspaceUI.tsx`):
 *   `buttonPressClass` (150ms color + transform, `active:scale-[0.97]`, instant under reduced motion).
 * - Icon buttons (`desktop/ui/Button.tsx`, `workspaceUI.tsx`):
 *   `iconButtonPressClass` (150ms color + transform, `active:scale-95`, instant under reduced motion).
 * - List / Menu / Sidebar rows (`desktop/ui/Surface.tsx`, `Overlay.tsx`, `Select.tsx`, `SidebarConversationRow.tsx`):
 *   `rowPressClass` (150ms color wash on hover/active, instant under reduced motion).
 * - Switches / Checkboxes / Inputs (`desktop/ui/Switch.tsx`, `Checkbox.tsx`, `Input.tsx`):
 *   150ms track/border color and thumb transform transitions with `motion-reduce:transition-none`.
 * - Popups (`Menu`, `Popover`, `Select` in `desktop/ui/Overlay.tsx`, `Select.tsx`, and glass popups):
 *   `popupTransitionClass` + `popupMotionProps()` (`popupStartingStyle` / `popupEndingStyle` scaling from 0.97 + 4pt shift),
 *   disabled when `reduceMotion()` is true.
 * - Dialogs (`desktop/ui/Overlay.tsx`):
 *   `dialogAnimation()` returns `"fade"` normally and `"none"` when `reduceMotion()` is true.
 * - Inline composer suggestions: use the row wash for pointer and keyboard selection.
 *   Reveal the selected row instantly so repeated arrow presses stay synchronized.
 * - Scroll-to-top: animate only when the user allows motion.
 * - Pane layout toggles (`WorkspaceLayout.tsx` sidebar, inspector, terminal drawer, zen mode):
 *   `animateLayout("pane")` runs a 200ms `LayoutAnimation` on user-triggered toggles, no-op when `reduceMotion()` is true.
 * - Live indicators (`Spinner` in `workspaceUI.tsx`, `UnreadResult` in `SidebarConversationRow.tsx`):
 *   `createMotion` guarded by `reduceMotion()` so spinners rest statically and badges appear without bounce.
 */
export const SCREEN_MOTION_INVENTORY = {
  controls: "150ms color/transform press feedback (0.97 buttons, 0.95 icon buttons, deeper wash on rows)",
  popups: "150ms opacity + 0.97 scale + 4pt slide out of trigger via popupStartingStyle/popupEndingStyle",
  dialogs: "Fade backdrop/content (instant under reduced motion)",
  paneToggles: "200ms easeInEaseOut LayoutAnimation on user-triggered sidebar, inspector, terminal, and zen toggles",
  liveIndicators: "Spinner rotation and unread badge popIn guarded by reduceMotion()",
} as const;

/** Color-only transition for rows, inputs, checkboxes, and tabs. */
export const colorTransitionClass = "transition-colors duration-150 motion-reduce:transition-none";

/** Tactile button press feedback (scale 0.97 + color transition). */
export const buttonPressClass =
  "transition-[background-color,border-color,color,opacity,transform] duration-150 active:scale-[0.97] motion-reduce:transition-none motion-reduce:active:scale-100";

/** Tactile icon button press feedback (scale 0.95 + color transition). */
export const iconButtonPressClass =
  "transition-[background-color,border-color,color,opacity,transform] duration-150 active:scale-95 motion-reduce:transition-none motion-reduce:active:scale-100";

/** Subtle deeper wash on pressed list/menu rows. */
export const rowPressClass = "transition-colors duration-150 active:bg-dev-glass-pressed motion-reduce:transition-none";

/** Opacity + transform transition for menus, popovers, and select popups. */
export const popupTransitionClass = "transition-[opacity,transform] duration-150 motion-reduce:transition-none";

export type PopupPlacementHint = "top" | "bottom" | "left" | "right" | (string & {});

function normalizePlacement(placement?: string): "top" | "bottom" | "left" | "right" {
  if (!placement) return "bottom";
  if (placement.startsWith("top")) return "top";
  if (placement.startsWith("left")) return "left";
  if (placement.startsWith("right")) return "right";
  return "bottom";
}

function popupOrigin(placement?: PopupPlacementHint): string {
  switch (normalizePlacement(placement)) {
    case "top":
      return "bottom center";
    case "left":
      return "center right";
    case "right":
      return "center left";
    default:
      return "top center";
  }
}

function popupShift(placement: PopupPlacementHint | undefined, distance: number): ViewStyle["transform"] {
  switch (normalizePlacement(placement)) {
    case "top":
      return [{ translateY: distance }, { scale: MOTION_SCALE.popup }];
    case "left":
      return [{ translateX: distance }, { scale: MOTION_SCALE.popup }];
    case "right":
      return [{ translateX: -distance }, { scale: MOTION_SCALE.popup }];
    default:
      return [{ translateY: -distance }, { scale: MOTION_SCALE.popup }];
  }
}

/**
 * Returns `popupStartingStyle` and `popupEndingStyle` so menus, popovers, and selects
 * animate out of their trigger and leave cleanly. Returns empty styles when `reduceMotion()` is enabled.
 */
export function popupMotionProps(placement?: PopupPlacementHint): {
  popupStartingStyle?: ViewStyle;
  popupEndingStyle?: ViewStyle;
} {
  if (reduceMotion()) return {};
  const transformOrigin = popupOrigin(placement);
  return {
    popupStartingStyle: {
      opacity: 0,
      transformOrigin,
      transform: popupShift(placement, MOTION_DISTANCE.popupEnter),
    },
    popupEndingStyle: {
      opacity: 0,
      transformOrigin,
      transform: popupShift(placement, MOTION_DISTANCE.popupExit),
    },
  };
}

/** Dialog animation mode that respects system Reduce Motion. */
export function dialogAnimation(preferred: "slide" | "fade" | "none" = "fade"): "slide" | "fade" | "none" {
  return reduceMotion() ? "none" : preferred;
}

const PANE_LAYOUT_ANIMATION: LayoutAnimationConfig = LayoutAnimation.create(
  MOTION_DURATION.base,
  "easeInEaseOut",
  "opacity",
);

const LIST_LAYOUT_ANIMATION: LayoutAnimationConfig = LayoutAnimation.create(
  MOTION_DURATION.fast,
  "easeInEaseOut",
  "opacity",
);

/**
 * Schedules a native `LayoutAnimation` for the next state commit.
 * Automatically skipped when system Reduce Motion is enabled.
 */
export function animateLayout(preset: "pane" | "list" = "pane"): void {
  if (reduceMotion()) return;
  LayoutAnimation.configureNext(preset === "list" ? LIST_LAYOUT_ANIMATION : PANE_LAYOUT_ANIMATION);
}
