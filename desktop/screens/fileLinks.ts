import type { SessionDto, WorkspaceDto } from "devcroft/native";

// Parse Markdown destinations only. The editor still reads by repository ID and relative path.
export function fileLinkPath(url: string): string | undefined {
  if (!url || url.length > 4096) return;
  const raw = url.replace(/^file:\/\/(?=\/)/i, "").replace(/^\.\//, "")
    .replace(/(?:#L\d+(?:-L?\d+)?|:L?\d+(?::\d+)?)$/, "");
  if (/[?#]/.test(raw)) return;
  try {
    const path = decodeURIComponent(raw);
    if (/[\x00-\x1f\x7f\\:]/.test(path)) return;
    const parts = path.replace(/^\//, "").split("/");
    if (parts.some((part) => !part || part === "." || part === "..")) return;
    return path;
  } catch {
    return;
  }
}

export function resolveFileLink(path: string, dataDir: string, ws: WorkspaceDto, session: SessionDto | null) {
  const root = dataDir && `${dataDir}/workspaces/${ws.summary.workspaceId}/`;
  const absolute = path.startsWith("/");
  if (absolute && !root) return;
  const checkouts = session?.repos.filter((repo) => repo.checkoutPhase === "ready") ?? [];
  const mirrors = ws.repos.filter((repo) => !repo.removedAtMs);
  for (const repo of checkouts) {
    const prefix = absolute ? root + repo.canonicalRelPath + "/" : repo.repoName + "/";
    if (path.startsWith(prefix) && path.length > prefix.length) {
      return { session, repoId: repo.workspaceRepoId, relPath: path.slice(prefix.length) };
    }
  }
  for (const repo of mirrors) {
    const prefix = absolute ? root + repo.discoveryRelPath + "/" : repo.repoName + "/";
    if (path.startsWith(prefix) && path.length > prefix.length) {
      return { session: null, repoId: repo.workspaceRepoId, relPath: path.slice(prefix.length) };
    }
  }
  if (!absolute && checkouts.length === 1) {
    return { session, repoId: checkouts[0].workspaceRepoId, relPath: path };
  }
}
