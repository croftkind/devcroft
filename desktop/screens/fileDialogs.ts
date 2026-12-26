import { FileDialog } from "nsh/desktop";

function normalizeDirectory(dir?: string): string | undefined {
  const trimmed = dir?.trim();
  if (!trimmed || !trimmed.startsWith("/")) return undefined;
  return trimmed.length > 1 ? trimmed.replace(/\/+$/, "") : trimmed;
}

export async function pickFolder(title: string, initialDir?: string): Promise<string | null> {
  const directory = normalizeDirectory(initialDir);
  const picked = await FileDialog.openFolder({
    title: title.trim() || "Choose Folder",
    ...(directory ? { directory } : {}),
  });
  if (!picked) return null;
  return picked.length > 1 ? picked.replace(/\/+$/, "") : picked;
}

export async function pickFiles(title: string, initialDir?: string): Promise<string[]> {
  const directory = normalizeDirectory(initialDir);
  return FileDialog.openFiles({
    title: title.trim() || "Attach Files or Images",
    ...(directory ? { directory } : {}),
  });
}
