import { Storage, signal } from "nsh";

export type ExternalEditorPreset = "VS Code" | "Cursor" | "Zed" | "Custom";

export const EXTERNAL_EDITOR_PRESETS: readonly ExternalEditorPreset[] = [
  "VS Code",
  "Cursor",
  "Zed",
  "Custom",
] as const;

const PRESET_KEY = "devcroft.ui.externalEditor";
const CUSTOM_KEY = "devcroft.ui.externalEditorCustom";

const _preset = signal<ExternalEditorPreset>("VS Code");
const _customTarget = signal("");

void Storage.getItem(PRESET_KEY)
  .then((raw) => {
    if (raw === "VS Code" || raw === "Cursor" || raw === "Zed" || raw === "Custom") {
      _preset.set(raw);
    }
  })
  .catch(() => {});

void Storage.getItem(CUSTOM_KEY)
  .then((raw) => {
    if (typeof raw === "string") {
      _customTarget.set(raw);
    }
  })
  .catch(() => {});

export function externalEditorPreset(): ExternalEditorPreset {
  return _preset();
}

export function setExternalEditorPreset(next: ExternalEditorPreset): void {
  _preset.set(next);
  void Storage.setItem(PRESET_KEY, next).catch(() => {});
}

export function externalEditorCustomTarget(): string {
  return _customTarget();
}

export function setExternalEditorCustomTarget(next: string): void {
  _customTarget.set(next);
  void Storage.setItem(CUSTOM_KEY, next).catch(() => {});
}

export function preferredExternalEditor(): {
  preset: ExternalEditorPreset;
  customTarget: string;
  label: string;
  target: string;
} {
  const preset = _preset();
  const customTarget = _customTarget().trim();
  if (preset === "Custom") {
    const target = customTarget || "VS Code";
    const label = customTarget ? customTarget.split("/").pop() || customTarget : "VS Code";
    return { preset, customTarget, label, target };
  }
  return { preset, customTarget, label: preset, target: preset };
}
