import { platform, token, type MacOsBackdrop, type ViewStyle } from "nsh";
import { popupTransitionClass } from "./motion";

export const isMacos = platform.os === "macos";
const macosMajorVersion = isMacos ? parseInt(platform.version, 10) : 0;
/** macOS 26+ renders native Liquid Glass (`glassEffect`); earlier macOS uses `NSVisualEffectView` backdrops. */
export const isPreLiquidMacos = isMacos && (Number.isNaN(macosMajorVersion) || macosMajorVersion < 26);

const preLiquidBackdrop = (material: MacOsBackdrop["material"]): { backdrop: MacOsBackdrop } | undefined =>
  isPreLiquidMacos
    ? { backdrop: { material, blending: "behindWindow", state: "followsWindowActiveState" } }
    : undefined;

/** Explicit `NSVisualEffectView` backdrops are only set on macOS < 26 so they never override Liquid Glass on macOS 26+. */
export const paneMacosProps = preLiquidBackdrop("sidebar");
export const popupMacosProps = preLiquidBackdrop("menu");
export const popoverMacosProps = preLiquidBackdrop("popover");

export const glassPopupClass = isMacos
  ? `overflow-hidden rounded-2xl corner-squircle bg-dev-glass-fill ${popupTransitionClass}`
  : `overflow-hidden rounded-2xl corner-squircle border border-dev-divider bg-dev-panel shadow-xl ${popupTransitionClass}`;
export const glassStyle = (): ViewStyle => ({
  glassEffect: "regular",
  glassTintColor: token("dev-glass"),
  backdropFilter: "blur(24px) saturate(1.4)",
  borderCurve: "continuous",
  boxShadow: `0 0 0 0.5px ${token("dev-glass-edge")}, 0 10px 28px ${token("dev-glass-shadow")}`,
});
