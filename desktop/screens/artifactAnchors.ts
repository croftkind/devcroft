import type { EditorPosition, EditorSelection } from "nsh/base";

export type HtmlLocator = { path: number[]; quote: string };
export type MarkdownRange = { kind: "markdown"; start: number; end: number; quote: string };
export type ArtifactAnchor = {
  kind: "artifact";
  artifact_id: string;
  rev: number;
  selection: MarkdownRange | ({ kind: "html" } & HtmlLocator);
};

export const maxArtifactAnchors = 8;
const maxQuoteBytes = 1024;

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

export function parseArtifactAnchors(json: string): ArtifactAnchor[] {
  if (!json || json.length > 64 * 1024) return [];
  try {
    const entries: unknown = JSON.parse(json);
    if (!Array.isArray(entries) || entries.length > maxArtifactAnchors) return [];
    return entries.filter((entry): entry is ArtifactAnchor => {
      if (entry?.kind !== "artifact" || typeof entry.artifact_id !== "string"
          || !/^art-[a-f0-9]{32}$/.test(entry.artifact_id)
          || !Number.isSafeInteger(entry.rev) || entry.rev < 1 || entry.rev > 2147483647) return false;
      const range = entry.selection;
      if (range?.kind === "html") return isHtmlLocator(range);
      return range?.kind === "markdown" && Number.isSafeInteger(range.start) && range.start >= 0
        && Number.isSafeInteger(range.end) && typeof range.quote === "string"
        && !!range.quote.trim() && range.quote.length <= maxQuoteBytes
        && utf8Length(range.quote) === range.end - range.start && range.end - range.start <= maxQuoteBytes;
    });
  } catch {
    return [];
  }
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
  const stop = start + text.length - 1;
  let first = 0;
  let last = 0;
  for (let i = 0; i <= stop; i++) {
    last = source.indexOf(rendered[i]!, i === 0 ? 0 : last + 1);
    if (last < 0) return null;
    if (i === start) first = last;
  }
  let reverse = source.length;
  for (let i = rendered.length - 1; i >= start; i--) {
    if (!reverse) return null;
    reverse = source.lastIndexOf(rendered[i]!, reverse - 1);
    if (reverse < 0 || (i === stop && reverse !== last)) return null;
  }
  return first === reverse ? markdownRange(source, first, last + 1) : null;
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
