import { platform, signal, Storage, token, type MacOsBackdrop, type ViewStyle } from "nsh";
import { isAvailable as desktopAvailable, windowState } from "nsh/desktop";
import { materialMode } from "./materialPolicy";
import { popupTransitionClass } from "./motion";

export const isMacos = platform.os === "macos";
const preferenceKey = "devcroft.ui.opaqueSurfaces";
export const opaqueSurfaces = signal(false);
export const systemOpaqueSurfaces = signal(false);
let changed = false;
void Storage.getItem(preferenceKey).then(value => {
  if (!changed) opaqueSurfaces.set(value === "true");
}).catch(() => {});
export function setOpaqueSurfaces(value: boolean) {
  changed = true;
  opaqueSurfaces.set(value);
  void Storage.setItem(preferenceKey, String(value)).catch(() => {});
}

export const isWindowInactive = () => desktopAvailable && windowState()?.focused === false;
const mode = () => materialMode(platform.os, platform.version, systemOpaqueSurfaces() || opaqueSurfaces(), !isWindowInactive());
const solid = () => mode() === "solid";

// Explicit AppKit materials take precedence over native glass, even on macOS 26+.
export function legacyBackdrop(material: MacOsBackdrop["material"]) {
  return mode() === "vibrancy" ? {
    backdrop: { material, blending: "behindWindow", state: "followsWindowActiveState" } satisfies MacOsBackdrop,
  } : undefined;
}

export const chromePaneSurfaceClass = () => solid() ? "bg-dev-sidebar"
  : mode() === "vibrancy" ? "bg-dev-legacy-chrome" : "bg-dev-pane-fill";
export const rootWindowSurfaceClass = () => !isMacos ? "bg-dev-canvas" : solid() ? "bg-dev-sidebar" : "bg-transparent";

export type GlassRole = "popup" | "dialog" | "toast" | "composer" | "drawer" | "control" | "group";

export function materialStyle(role: GlassRole): ViewStyle {
  const material = mode();
  const legacy = material === "vibrancy";
  const pill = role === "control" || role === "group";
  const shape = { borderCurve: pill ? "circular" : "continuous" } as const;
  if (material === "solid") return {
    ...shape,
    backgroundColor: token(pill ? "dev-card" : role === "drawer" ? "dev-sidebar" : "popover"),
    boxShadow: pill ? `0 0 0 0.5px ${token("dev-glass-edge")}` : lift(),
  };
  if (pill) return {
    ...shape,
    glassEffect: legacy ? undefined : role === "control" && material === "interactive" ? "regular interactive" : "regular",
    glassTintColor: legacy ? undefined : token("dev-control-tint"),
    backdropFilter: "blur(24px)",
    ...(legacy ? { backgroundColor: token("dev-toolbar") } : {}),
  };
  const tint = role === "composer" ? "dev-composer-tint" : role === "drawer" ? "dev-pane-tint" : "dev-glass";
  const wash = legacy ? "dev-legacy-chrome" : role === "composer" ? "dev-composer"
    : role === "toast" ? "dev-toast-fill" : role === "drawer" ? "dev-drawer-fill"
    : role === "dialog" ? "dev-dialog-fill" : "dev-glass-fill";
  return {
    ...shape,
    glassEffect: legacy ? undefined : "regular",
    glassTintColor: legacy ? undefined : token(tint),
    backdropFilter: "blur(24px) saturate(1.4)",
    backgroundColor: token(wash),
    boxShadow: lift(),
  };
}

function lift() {
  return `0 0 0 0.5px ${token("dev-glass-edge")}, 0 6px 18px ${token("dev-glass-shadow")}`;
}

export const popupClass = `overflow-hidden rounded-(--radius-popup) corner-squircle ${popupTransitionClass}`;
export const glassControlStyle = () => materialStyle("control");
export const overlayPaneGlassStyle = () => materialStyle("drawer");

// A single scroll-edge treatment under the toolbar. The control lenses are
// independent siblings of the content, with no enclosing glass effect.
export function toolbarBackdrop(): ViewStyle {
  return solid() ? { backgroundColor: token("dev-conversation") }
    : { backdropFilter: "blur(20px)", backgroundColor: token("dev-glass-fill") };
}
