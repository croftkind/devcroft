import { host } from "nsh";
import {
  ThreadHost,
  type EventEnvelopeDto,
  type EventSubscription,
  type RepoDiffDto,
} from "devcroft-next/native";

export type TaskStatusLabel = "To Do" | "In Progress" | "Done";

const workspacePalette = ["#059669", "#2563eb", "#6d28d9", "#b45309", "#0e7490", "#be185d"];

export function nextCommandId(prefix: string): string {
  return `${prefix}-${Date.now()}-${Math.random().toString(16).slice(2, 10)}`;
}

export function workspaceInitials(name: string): string {
  const words = name.trim().split(/[^\p{L}\p{N}]+/u).filter(Boolean);
  if (words.length > 1) {
    return words.slice(0, 2).map((word) => [...word][0]).join("").toUpperCase();
  }
  return [...(words[0] ?? "WS")].slice(0, 2).join("").toUpperCase();
}

export function workspaceSlug(name: string): string {
  const slug = name
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .slice(0, 48)
    .replace(/^-+|-+$/g, "");
  return slug || "workspace";
}

export function workspaceAccentColor(seed: string): string {
  let hash = 0;
  for (let i = 0; i < seed.length; i++) {
    hash = (hash * 31 + seed.charCodeAt(i)) | 0;
  }
  return workspacePalette[Math.abs(hash) % workspacePalette.length];
}

export function shortSha(oid: string): string {
  return oid ? oid.slice(0, 7) : "";
}

export function formatRelativeTime(ms: number): string {
  if (!ms || ms <= 0) return "";
  const deltaSec = Math.max(0, Math.floor((Date.now() - ms) / 1000));
  if (deltaSec < 45) return "just now";
  const mins = Math.floor(deltaSec / 60);
  if (mins < 60) return `${mins}m`;
  const hrs = Math.floor(mins / 60);
  if (hrs < 24) return `${hrs}h`;
  const days = Math.floor(hrs / 24);
  return `${days}d`;
}

export const taskStatusColors: Record<TaskStatusLabel, string> = {
  "To Do": "#a4a4b1",
  "In Progress": "#7ea9f4",
  Done: "#6ac999",
};

export function taskStateToLabel(userState: string): TaskStatusLabel {
  switch (userState) {
    case "in_progress":
      return "In Progress";
    case "done":
      return "Done";
    default:
      return "To Do";
  }
}

export function labelToTaskState(label: TaskStatusLabel): string {
  switch (label) {
    case "In Progress":
      return "in_progress";
    case "Done":
      return "done";
    default:
      return "todo";
  }
}

export type WorkspaceRoutingRules = {
  defaultProviderInstanceId?: string;
  defaultModel?: string;
  defaultEffort?: string;
  accentColor?: string;
};

export function parseRoutingRules(raw: string): WorkspaceRoutingRules {
  if (!raw || !raw.trim()) return {};
  try {
    const parsed = JSON.parse(raw) as unknown;
    if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
      return parsed as WorkspaceRoutingRules;
    }
  } catch {
    // Ignore malformed routing rules.
  }
  return {};
}

export type ParsedDiffFile = {
  id: string;
  workspaceRepoId: string;
  repo: string;
  folders: string[];
  name: string;
  path: string;
  oldPath?: string;
  additions: number;
  deletions: number;
  baseOid: string;
  headOid: string;
  hunkHeader: string;
  patch: string;
};

function decodeUtf8Bytes(bytes: number[]): string {
  let out = "";
  let i = 0;
  while (i < bytes.length) {
    const b0 = bytes[i++];
    if (b0 < 0x80) {
      out += String.fromCharCode(b0);
    } else if ((b0 & 0xe0) === 0xc0 && i < bytes.length) {
      const b1 = bytes[i++];
      out += String.fromCharCode(((b0 & 0x1f) << 6) | (b1 & 0x3f));
    } else if ((b0 & 0xf0) === 0xe0 && i + 1 < bytes.length) {
      const b1 = bytes[i++];
      const b2 = bytes[i++];
      out += String.fromCharCode(((b0 & 0x0f) << 12) | ((b1 & 0x3f) << 6) | (b2 & 0x3f));
    } else if ((b0 & 0xf8) === 0xf0 && i + 2 < bytes.length) {
      const b1 = bytes[i++];
      const b2 = bytes[i++];
      const b3 = bytes[i++];
      const cp =
        (((b0 & 0x07) << 18) | ((b1 & 0x3f) << 12) | ((b2 & 0x3f) << 6) | (b3 & 0x3f)) - 0x10000;
      out += String.fromCharCode(0xd800 + (cp >> 10), 0xdc00 + (cp & 0x3ff));
    } else {
      out += "\uFFFD";
    }
  }
  return out;
}

function unquoteGitPath(raw: string): string {
  // Never trim unquoted paths: filenames with leading/trailing spaces are valid.
  if (!raw.startsWith("\"") || !raw.endsWith("\"") || raw.length < 2) {
    return raw;
  }
  const inner = raw.slice(1, -1);
  const bytes: number[] = [];
  for (let i = 0; i < inner.length; i++) {
    const ch = inner[i];
    if (ch !== "\\" || i + 1 >= inner.length) {
      const code = inner.charCodeAt(i);
      if (code < 0x80) {
        bytes.push(code);
      } else {
        // Re-encode already-decoded UTF-16 code units into UTF-8 bytes.
        const encoded = unescape(encodeURIComponent(ch));
        for (let j = 0; j < encoded.length; j++) bytes.push(encoded.charCodeAt(j));
      }
      continue;
    }
    const next = inner[i + 1];
    if (next >= "0" && next <= "7" && i + 3 < inner.length) {
      const oct = inner.slice(i + 1, i + 4);
      if (/^[0-7]{3}$/.test(oct)) {
        bytes.push(parseInt(oct, 8));
        i += 3;
        continue;
      }
    }
    i += 1;
    switch (next) {
      case "a": bytes.push(0x07); break;
      case "b": bytes.push(0x08); break;
      case "f": bytes.push(0x0c); break;
      case "n": bytes.push(0x0a); break;
      case "r": bytes.push(0x0d); break;
      case "t": bytes.push(0x09); break;
      case "v": bytes.push(0x0b); break;
      case "\\": bytes.push(0x5c); break;
      case "\"": bytes.push(0x22); break;
      default: bytes.push(next.charCodeAt(0)); break;
    }
  }
  return decodeUtf8Bytes(bytes);
}

function stripGitDiffPrefix(path: string): string {
  // Standard (`a/`, `b/`), mnemonic (`c/`, `i/`, `w/`, `o/`), or merge-stage (`1/`, `2/`) prefixes.
  return /^[abciwo12]\//.test(path) ? path.slice(2) : path;
}

function parseHeaderPath(line: string, prefixLen: number): string {
  const rest = line.slice(prefixLen);
  const withoutTab = rest.includes("\t") ? rest.slice(0, rest.indexOf("\t")) : rest;
  const decoded = unquoteGitPath(withoutTab);
  if (!decoded || decoded === "/dev/null") return "";
  return stripGitDiffPrefix(decoded);
}

function parseDiffGitLine(line: string): string {
  const rest = line.slice("diff --git ".length).trim();
  if (!rest) return "";
  // Extract the second token (dst path), respecting quoted paths containing spaces.
  const tokens: string[] = [];
  let i = 0;
  while (i < rest.length && tokens.length < 2) {
    while (i < rest.length && rest[i] === " ") i++;
    if (i >= rest.length) break;
    if (rest[i] === "\"") {
      let j = i + 1;
      while (j < rest.length) {
        if (rest[j] === "\\") {
          j += 2;
        } else if (rest[j] === "\"") {
          j += 1;
          break;
        } else {
          j += 1;
        }
      }
      tokens.push(rest.slice(i, j));
      i = j;
    } else {
      // Unquoted: for the second token take the remainder of the line to preserve spaces in paths.
      if (tokens.length === 1) {
        tokens.push(rest.slice(i));
        break;
      }
      // Find boundary before the second prefixed token (` b/`, ` i/`, ` w/`, ` c/`, ` o/`).
      const boundary = rest.slice(i).search(/ (?:"?[abciwo12]\/)/);
      if (boundary > 0) {
        tokens.push(rest.slice(i, i + boundary));
        i += boundary + 1;
      } else {
        const space = rest.indexOf(" ", i);
        if (space < 0) {
          tokens.push(rest.slice(i));
          break;
        }
        tokens.push(rest.slice(i, space));
        i = space + 1;
      }
    }
  }
  const target = tokens[1] ?? tokens[0] ?? "";
  const decoded = unquoteGitPath(target);
  if (!decoded || decoded === "/dev/null") return "";
  return stripGitDiffPrefix(decoded);
}

/**
 * Splits a multi-file repo unified diff (`git diff`) into per-file patch records
 * suitable for the grouped diff tree and NSH `DiffView`.
 */
export function parseUnifiedPatch(repoDiff: RepoDiffDto): ParsedDiffFile[] {
  const raw = repoDiff.unifiedPatch ?? "";
  if (!raw.trim()) return [];

  const chunks: string[] = [];
  const lines = raw.split("\n");
  let current: string[] = [];

  for (const line of lines) {
    if (line.startsWith("diff --git ") && current.length > 0) {
      chunks.push(current.join("\n"));
      current = [line];
    } else {
      current.push(line);
    }
  }
  if (current.length > 0) {
    chunks.push(current.join("\n"));
  }

  const parsed: ParsedDiffFile[] = [];
  for (let idx = 0; idx < chunks.length; idx++) {
    const chunk = chunks[idx];
    const chunkLines = chunk.split("\n");
    let path = "";
    let oldPath = "";
    let hunkHeader = "";
    let additions = 0;
    let deletions = 0;

    for (const line of chunkLines) {
      if (line.startsWith("rename from ")) {
        const fromPath = unquoteGitPath(line.slice("rename from ".length));
        if (fromPath) oldPath = fromPath;
      } else if (line.startsWith("rename to ")) {
        const toPath = unquoteGitPath(line.slice("rename to ".length));
        if (toPath) path = toPath;
      } else if (line.startsWith("+++ ")) {
        const nextPath = parseHeaderPath(line, 4);
        if (nextPath) path = nextPath;
      } else if (line.startsWith("--- ")) {
        const prevPath = parseHeaderPath(line, 4);
        if (prevPath) {
          if (!oldPath) oldPath = prevPath;
          if (!path) path = prevPath;
        }
      } else if (!path && line.startsWith("diff --git ")) {
        const gitPath = parseDiffGitLine(line);
        if (gitPath) path = gitPath;
      } else if (!hunkHeader && line.startsWith("@@")) {
        hunkHeader = line;
      } else if (line.startsWith("+") && !line.startsWith("+++")) {
        additions += 1;
      } else if (line.startsWith("-") && !line.startsWith("---")) {
        deletions += 1;
      }
    }

    if (!path) path = `patch-${idx + 1}`;
    const segments = path.split("/").filter(Boolean);
    const name = segments[segments.length - 1] ?? path;
    const folders = segments.length > 1 ? segments.slice(0, -1) : ["."];

    parsed.push({
      id: `${repoDiff.workspaceRepoId}:${path}`,
      workspaceRepoId: repoDiff.workspaceRepoId,
      repo: repoDiff.repoName,
      folders,
      name,
      path,
      oldPath: oldPath && oldPath !== path ? oldPath : undefined,
      additions,
      deletions,
      baseOid: repoDiff.baseOid,
      headOid: repoDiff.headOid,
      hunkHeader: hunkHeader || "@@ file diff @@",
      patch: chunk,
    });
  }

  return parsed;
}

/**
 * Extracts a standalone single-hunk unified patch (file header + matching `@@` hunk)
 * suitable for `git apply -R`.
 */
export function extractHunkPatch(
  filePatch: string,
  hunkIndex: number,
  oldStart?: number,
  newStart?: number,
): string | null {
  const lines = filePatch.split("\n");
  const headerLines: string[] = [];
  const hunks: { oldStart: number; newStart: number; lines: string[] }[] = [];
  let current: { oldStart: number; newStart: number; lines: string[] } | null = null;

  for (const line of lines) {
    if (line.startsWith("@@ ")) {
      const m = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(line);
      current = {
        oldStart: m ? Number(m[1]) : 0,
        newStart: m ? Number(m[2]) : 0,
        lines: [line],
      };
      hunks.push(current);
    } else if (current) {
      current.lines.push(line);
    } else {
      headerLines.push(line);
    }
  }

  if (hunks.length === 0) return null;
  const matched =
    (oldStart !== undefined && newStart !== undefined
      ? hunks.find((h) => h.oldStart === oldStart && h.newStart === newStart)
      : undefined) ?? hunks[hunkIndex];
  if (!matched) return null;

  // For renamed+edited files, strip rename headers and rewrite `---`/`+++` to the
  // destination path so `git apply -R` reverses only this content hunk without undoing
  // the rename itself.
  const isRename = headerLines.some(
    (l) => l.startsWith("rename from ") || l.startsWith("rename to "),
  );
  let effectiveHeaders = headerLines;
  if (isRename) {
    const plusLine = headerLines.find((l) => l.startsWith("+++ "));
    const destSuffix = plusLine
      ? plusLine.slice(4)
      : (() => {
          const renameTo = headerLines.find((l) => l.startsWith("rename to "));
          return renameTo ? `b/${renameTo.slice("rename to ".length)}` : "";
        })();
    if (destSuffix && destSuffix !== "/dev/null") {
      const aPath = destSuffix.startsWith("b/")
        ? `a/${destSuffix.slice(2)}`
        : destSuffix.startsWith("\"b/")
          ? `"a/${destSuffix.slice(3)}`
          : destSuffix;
      effectiveHeaders = [
        `diff --git ${aPath} ${destSuffix}`,
        `--- ${aPath}`,
        `+++ ${destSuffix}`,
      ];
    }
  }

  // Drop trailing empty line from split if any, then ensure single trailing newline.
  const body = [...effectiveHeaders, ...matched.lines];
  while (body.length > 0 && body[body.length - 1] === "") {
    body.pop();
  }
  return `${body.join("\n")}\n`;
}

export type RepoClonePhase = "queued" | "cloning" | "completed" | "failed";

export type RepoCloneProgressPayload = {
  command_id?: string;
  clone_url?: string;
  repo_name?: string;
  index?: number;
  total?: number;
  phase?: RepoClonePhase;
  error?: string;
};

/**
 * Subscribes to live `workspace_repo_clone_progress` events for a workspace creation command.
 * Returns a cleanup callback that tears down the subscription.
 */
export async function subscribeWorkspaceCloneProgress(
  commandId: string,
  onProgress: (payload: RepoCloneProgressPayload) => void,
): Promise<() => void> {
  const handleEnvelope = (env: EventEnvelopeDto) => {
    if (env.kind !== "workspace_repo_clone_progress") return;
    try {
      const parsed = JSON.parse(env.payloadJson) as RepoCloneProgressPayload;
      if (parsed.command_id && parsed.command_id !== commandId) return;
      onProgress(parsed);
    } catch {
      // Ignore malformed progress payloads.
    }
  };

  let stopHostListener: (() => void) | undefined;
  try {
    stopHostListener = host.on("devcroft:event", (payload: unknown) => {
      if (payload && typeof payload === "object") {
        handleEnvelope(payload as EventEnvelopeDto);
      }
    });
  } catch {
    // Standalone runtime without embedding host.
  }

  let sub: EventSubscription | null = null;
  try {
    sub = await ThreadHost.subscribeEvents("", "", "host:workspace_clone", 0, handleEnvelope, () => {});
  } catch {
    // Best-effort subscription.
  }

  return () => {
    stopHostListener?.();
    if (sub && typeof sub.close === "function") {
      sub.close();
    }
  };
}
