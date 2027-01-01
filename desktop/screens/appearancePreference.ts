import { Storage, platform, setColorScheme, signal } from "nsh";
import { HostBridge } from "devcroft/native";
import { systemOpaqueSurfaces } from "../ui/glass";

export function refreshSystemMaterials() {
  if (platform.os === "macos") systemOpaqueSurfaces.set(HostBridge.prefersOpaqueSurfaces());
}

export type AppearancePreference = "system" | "light" | "dark";

export const APPEARANCE_OPTIONS: readonly { id: AppearancePreference; label: string }[] = [
  { id: "system", label: "System" },
  { id: "light", label: "Light" },
  { id: "dark", label: "Dark" },
];

const STORAGE_KEY = "devcroft.ui.appearance";
const _appearance = signal<AppearancePreference>("system");

function applyScheme(scheme: AppearancePreference): void {
  try {
    setColorScheme(scheme);
  } catch {
    // Ignore when imported outside a mounted NSH runtime.
  }
}

void Storage.getItem(STORAGE_KEY)
  .then((raw) => {
    if (raw === "system" || raw === "light" || raw === "dark") {
      _appearance.set(raw);
      applyScheme(raw);
    }
  })
  .catch(() => {});

export function appearancePreference(): AppearancePreference {
  return _appearance();
}

export function setAppearancePreference(next: AppearancePreference): void {
  _appearance.set(next);
  applyScheme(next);
  void Storage.setItem(STORAGE_KEY, next).catch(() => {});
}
