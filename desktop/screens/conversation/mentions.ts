import type { ArtifactAnchor, MessageAnchor } from "../artifactAnchors";
import { fileLinkPath } from "../fileLinks";
import { validWikiSlug } from "../wikiLinks";

export type Mention =
  | { kind: "artifact"; title: string; id: string; rev: number }
  | { kind: "file"; title: string; path: string }
  | { kind: "wiki"; title: string; slug: string };

export type MentionPart = { text: string; mention?: Mention };

// Keep the actual destination in the prompt, including when two titles coincide.
// Markdown links also remain useful to the agent and outside the chat UI.
export function mentionSource(mention: Mention) {
  if (mention.kind === "wiki") return `[[${mention.slug}]]`;
  const title = mention.title.replace(/[\\[\]]/g, "\\$&");
  if (mention.kind === "artifact") return `[$${title}](devcroft:artifact/${mention.id}/${mention.rev})`;
  const path = mention.path.split("/").map(part => encodeURIComponent(part).replace(/\(/g, "%28").replace(/\)/g, "%29")).join("/");
  return `[@${title}](${path})`;
}

export function represents(mention: Mention, anchor: MessageAnchor) {
  return mention.kind === "artifact" && anchor.kind === "artifact" && anchor.selection.kind === "document"
    && anchor.artifact_id === mention.id && anchor.rev === mention.rev;
}

export function remainingAttachments(anchors: MessageAnchor[], parts: MentionPart[]) {
  return anchors.filter(anchor => !parts.some(p => p.mention && represents(p.mention, anchor)));
}

function linkedMention(label: string, url: string): Mention | undefined {
  if (label.startsWith("@")) {
    const path = fileLinkPath(url);
    if (path) return { kind: "file", title: path.split("/").pop()!, path };
  }
  const target = /^devcroft:artifact\/(art-[a-f0-9]{32})\/([1-9]\d{0,9})$/.exec(url);
  if (label.startsWith("$") && target && +target[2] <= 2147483647) {
    return { kind: "artifact", title: label.slice(1).replace(/\\(.)/g, "$1"), id: target[1], rev: +target[2] };
  }
}

export function mentionParts(source: string, anchors: MessageAnchor[], files: boolean, wiki: boolean) {
  const documents = anchors.filter((a): a is ArtifactAnchor => a.kind === "artifact" && a.selection.kind === "document")
    .sort((a, b) => b.selection.quote.length - a.selection.quote.length);
  const parts: MentionPart[] = [];
  let start = 0;
  let fence = "";
  let inline = "";
  // Skip escaped text, code, images and ordinary links. Legacy $title is
  // meaningful only with an unambiguous document anchor on this message.
  const tokens = /^ {0,3}(?:> ?)*(`{3,}|~{3,}).*$|^(?: {4}|\t).*|^[ \t]*$|\\.|`+|!?\[((?:\\.|[^\[\]\\\n])*)\]\(([^)\n]*)\)|\[\[([^\[\]\s]+)\]\]|[$@]/gm;
  for (let match; (match = tokens.exec(source));) {
    const [token, marker, label, url, slug] = match;
    if (!token.trim()) {
      if (!token) tokens.lastIndex++;
      inline = "";
      continue;
    }
    if (marker) {
      if (!fence) fence = marker;
      else if (marker[0] === fence[0] && marker.length >= fence.length) fence = "";
      inline = "";
      continue;
    }
    if (fence) continue;
    if (token.startsWith("`")) {
      if (!inline) inline = token;
      else if (inline === token) inline = "";
    }
    if (inline) continue;
    let mention: Mention | undefined;
    if (label !== undefined && !token.startsWith("!")) {
      mention = linkedMention(label, url);
      if (mention?.kind === "file" && !files) mention = undefined;
    } else if (slug && wiki && validWikiSlug(slug)) {
      mention = { kind: "wiki", title: slug.split("/").pop()!, slug };
    } else if (!match.index || /\s/.test(source[match.index - 1])) {
      if (token === "$") {
        const pos = tokens.lastIndex;
        const doc = documents.find(a => source.startsWith(a.selection.quote, pos)
          && !/[\p{L}\p{N}_]/u.test(source[pos + a.selection.quote.length] ?? ""));
        if (doc && !documents.some(a => a.selection.quote === doc.selection.quote
          && (a.artifact_id !== doc.artifact_id || a.rev !== doc.rev))) {
          mention = { kind: "artifact", title: doc.selection.quote, id: doc.artifact_id, rev: doc.rev };
          tokens.lastIndex += mention.title.length;
        }
      } else if (token === "@" && files) {
        const raw = /^[\w.-]+(?:\/[\w.-]+)+/.exec(source.slice(tokens.lastIndex))?.[0].replace(/\.+$/, "");
        if (raw && fileLinkPath(raw)) {
          mention = { kind: "file", title: raw.split("/").pop()!, path: raw };
          tokens.lastIndex += raw.length;
        }
      }
    }
    if (!mention) continue;
    if (start < match.index) parts.push({ text: source.slice(start, match.index) });
    parts.push({ text: source.slice(match.index, tokens.lastIndex), mention });
    start = tokens.lastIndex;
  }
  if (start < source.length) parts.push({ text: source.slice(start) });
  return parts;
}
