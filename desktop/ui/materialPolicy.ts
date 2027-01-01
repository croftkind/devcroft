/** AppKit vibrancy and native glass are mutually exclusive on the same view. */
export function materialMode(os: string, version: string, opaque: boolean, focused: boolean) {
  if (os !== "macos" || opaque || !focused) return "solid";
  const major = parseInt(version, 10);
  if (major >= 27) return "interactive";
  if (major >= 26) return "glass";
  return "vibrancy";
}
