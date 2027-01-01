import type { EditorPosition, EditorSelection } from "nsh/base";

export type HtmlLocator = { path: number[]; quote: string };
export type MarkdownRange = { kind: "markdown"; start: number; end: number; quote: string };
export type DocumentAnchorSelection = { kind: "document"; quote: string };
export type ArtifactAnchor = {
  kind: "artifact";
  artifact_id: string;
  rev: number;
  selection: MarkdownRange | ({ kind: "html" } & HtmlLocator) | DocumentAnchorSelection;
};
export type PrDiffAnchor = {
  kind: "pr_diff";
  pull_request_id: string;
  head_oid: string;
  file_path: string;
  side: "LEFT" | "RIGHT";
  line_start: number;
  line_end: number;
  quote: string;
};
export type FileAttachmentAnchor = {
  kind: "file_attachment";
  path: string;
  name: string;
  mime_type?: string;
  width?: number;
  height?: number;
  thumbnailDataUrl?: string;
  selectedPath?: string;
  legacyRequestId?: string;
  legacyIndex?: number;
};
export type MediaAnchor = {
  kind: "media";
  media_id: string;
  name: string;
  mime_type: string;
  width: number;
  height: number;
  size_bytes: number;
};
export type MessageAnchor = ArtifactAnchor | PrDiffAnchor | FileAttachmentAnchor | MediaAnchor;

export function isVisual(anchor: MessageAnchor): boolean {
  return anchor.kind === "media" || (anchor.kind === "file_attachment"
    && (!!anchor.mime_type?.startsWith("image/") || /\.(png|jpe?g|gif|webp)$/i.test(anchor.name)));
}

export function duplicateAnchor(list: MessageAnchor[], anchor: MessageAnchor) {
  return list.some(a => (anchor.kind === "media" && a.kind === "media" && a.media_id === anchor.media_id)
    || (anchor.kind === "file_attachment" && a.kind === "file_attachment"
      && (a.selectedPath ?? a.path) === (anchor.selectedPath ?? anchor.path)));
}

type LegacyAttachmentLocator = { kind: "legacy_attachment"; request_id: string; anchor_index: number };

// Reuse host-owned files only through the owning request. Omit preview data.
export function serializeAnchors(anchors: MessageAnchor[]) {
  return JSON.stringify(anchors.map(a => a.kind === "file_attachment"
    ? a.legacyRequestId && a.legacyIndex !== undefined
      ? { kind: "legacy_attachment", request_id: a.legacyRequestId, anchor_index: a.legacyIndex } satisfies LegacyAttachmentLocator
      : { kind: a.kind, path: a.path, name: a.name, mime_type: a.mime_type } : a));
}

export const maxArtifactAnchors = 8;
const maxQuoteBytes = 1024;

export function truncateAnchorQuote(text: string, maxBytes = maxQuoteBytes): string {
  const trimmed = text.trim();
  if (!trimmed) return "";
  let bytes = 0;
  let out = "";
  for (const ch of trimmed) {
    const code = ch.codePointAt(0)!;
    const len = code < 0x80 ? 1 : code < 0x800 ? 2 : code < 0x10000 ? 3 : 4;
    if (bytes + len > maxBytes) break;
    bytes += len;
    out += ch;
  }
  return out;
}

export function formatPrDiffRange(anchor: Pick<PrDiffAnchor, "line_start" | "line_end" | "side">): string {
  const prefix = anchor.side === "LEFT" ? "old " : "";
  return anchor.line_start === anchor.line_end
    ? `${prefix}L${anchor.line_start}`
    : `${prefix}L${anchor.line_start}-L${anchor.line_end}`;
}

function utf8Length(text: string) {
  let bytes = 0;
  for (const character of text) {
    const code = character.codePointAt(0)!;
    bytes += code < 0x80 ? 1 : code < 0x800 ? 2 : code < 0x10000 ? 3 : 4;
  }
  return bytes;
}

export function isHtmlLocator(value: unknown): value is HtmlLocator {
  if (!value || typeof value !== "object") return false;
  const { path, quote } = value as Partial<HtmlLocator>;
  return Array.isArray(path) && path.length <= 24
    && path.every((index) => Number.isInteger(index) && index >= 0 && index <= 65535)
    && typeof quote === "string" && quote.length <= maxQuoteBytes && !!quote.trim()
    && utf8Length(quote) <= maxQuoteBytes;
}

export function parseMessageAnchors(json: string): MessageAnchor[] {
  if (!json || json.length > 64 * 1024) return [];
  try {
    const entries: unknown = JSON.parse(json);
    if (!Array.isArray(entries) || entries.length > maxArtifactAnchors) return [];
    return entries.filter((entry): entry is MessageAnchor => {
      if (!entry || typeof entry !== "object") return false;
      if (entry.kind === "artifact") {
        if (typeof entry.artifact_id !== "string"
            || !/^art-[a-f0-9]{32}$/.test(entry.artifact_id)
            || !Number.isSafeInteger(entry.rev) || entry.rev < 1 || entry.rev > 2147483647) return false;
        const range = entry.selection;
        if (range?.kind === "html") return isHtmlLocator(range);
        if (range?.kind === "document") {
          return typeof range.quote === "string" && !!range.quote.trim() && utf8Length(range.quote) <= maxQuoteBytes;
        }
        return range?.kind === "markdown" && Number.isSafeInteger(range.start) && range.start >= 0
          && Number.isSafeInteger(range.end) && typeof range.quote === "string"
          && !!range.quote.trim() && range.quote.length <= maxQuoteBytes
          && utf8Length(range.quote) === range.end - range.start && range.end - range.start <= maxQuoteBytes;
      }
      if (entry.kind === "pr_diff") {
        const quote = typeof entry.quote === "string" ? entry.quote : "";
        return typeof entry.pull_request_id === "string" && !!entry.pull_request_id.trim()
          && typeof entry.head_oid === "string" && !!entry.head_oid.trim()
          && typeof entry.file_path === "string" && !!entry.file_path.trim()
          && (entry.side === "LEFT" || entry.side === "RIGHT")
          && Number.isSafeInteger(entry.line_start) && entry.line_start >= 1
          && Number.isSafeInteger(entry.line_end) && entry.line_end >= entry.line_start
          && utf8Length(quote) <= maxQuoteBytes;
      }
      if (entry.kind === "media") {
        return typeof entry.media_id === "string" && /^med-[a-f0-9]{32}$/.test(entry.media_id)
          && typeof entry.name === "string" && /^image\/(png|jpeg|gif|webp)$/.test(entry.mime_type)
          && [entry.width, entry.height, entry.size_bytes].every(n => Number.isSafeInteger(n) && n > 0);
      }
      if (entry.kind === "file_attachment") {
        return typeof entry.path === "string" && !!entry.path.trim()
          && typeof entry.name === "string" && !!entry.name.trim()
          && (entry.mime_type === undefined || typeof entry.mime_type === "string");
      }
      return false;
    });
  } catch {
    return [];
  }
}

export function parseArtifactAnchors(json: string): ArtifactAnchor[] {
  return parseMessageAnchors(json).filter((entry): entry is ArtifactAnchor => entry.kind === "artifact");
}

function editorOffset(source: string, position: EditorPosition) {
  let lineStart = 0;
  for (let line = 0; line < position.line; line++) {
    const end = source.indexOf("\n", lineStart);
    if (end < 0) return -1;
    lineStart = end + 1;
  }
  const end = source.indexOf("\n", lineStart);
  const offset = lineStart + position.column;
  return offset <= (end < 0 ? source.length : end) ? offset : -1;
}

function editorPosition(source: string, offset: number): EditorPosition {
  const before = source.slice(0, offset);
  return { line: before.split("\n").length - 1, column: offset - before.lastIndexOf("\n") - 1 };
}

function markdownRange(source: string, first: number, second: number): MarkdownRange | null {
  const start = Math.min(first, second);
  const end = Math.max(first, second);
  if (start < 0 || end > source.length || end - start > maxQuoteBytes
      || /^[\uDC00-\uDFFF]$/.test(source[start] ?? "") || /^[\uDC00-\uDFFF]$/.test(source[end] ?? "")) return null;
  const quote = source.slice(start, end);
  const length = utf8Length(quote);
  if (!quote.trim() || length > maxQuoteBytes) return null;
  const startBytes = utf8Length(source.slice(0, start));
  return { kind: "markdown", start: startBytes, end: startBytes + length, quote };
}

export function markdownEditorRange(source: string, selected: EditorSelection) {
  return markdownRange(source, editorOffset(source, selected.anchor), editorOffset(source, selected.head));
}

export function markdownPreviewRange(source: string, rendered: string, text: string, start?: number | null) {
  // Source-only selections handle markup and layout where a preview range is ambiguous.
  if (start == null || rendered.slice(start, start + text.length) !== text || !text.trim()
      || text.length > maxQuoteBytes) return null;
  // Keep UTF-16 offsets stable while excluding diagram code omitted from the preview.
  // Otherwise a label in a diagram can consume the first character of the next paragraph.
  const searchable = source.replace(/^ {0,3}(`{3,}|~{3,})[ \t]*mermaid\b[^\n]*\n([\s\S]*?)^ {0,3}\1[ \t]*$/gim,
    (block: string, _fence: string, code: string) =>
      rendered.includes(code.trim()) ? block : " ".repeat(block.length));
  const stop = start + text.length - 1;
  let first = 0;
  let last = 0;
  for (let i = 0; i <= stop; i++) {
    last = searchable.indexOf(rendered[i]!, i === 0 ? 0 : last + 1);
    if (last < 0) return null;
    if (i === start) first = last;
  }
  let reverse = source.length;
  for (let i = rendered.length - 1; i >= start; i--) {
    if (!reverse) return null;
    reverse = searchable.lastIndexOf(rendered[i]!, reverse - 1);
    if (reverse < 0 || (i === stop && reverse !== last)) return null;
  }
  // A rendered diagram can collapse an entire fenced block into a selection boundary.
  if (first !== reverse || /(?:`{3,}|~{3,})\s*mermaid\b/i.test(source.slice(first, last + 1))) return null;
  return markdownRange(source, first, last + 1);
}

export function revealMarkdownRange(source: string, range: MarkdownRange): EditorSelection | null {
  let bytes = 0;
  let offset = 0;
  for (const character of source) {
    if (bytes >= range.start) break;
    bytes += utf8Length(character);
    offset += character.length;
  }
  const end = offset + range.quote.length;
  if (bytes !== range.start || source.slice(offset, end) !== range.quote
      || bytes + utf8Length(range.quote) !== range.end) return null;
  return { anchor: editorPosition(source, offset), head: editorPosition(source, end) };
}
