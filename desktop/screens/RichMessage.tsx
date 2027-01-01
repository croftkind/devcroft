import { MentionChip } from "./conversation/MentionChip";
import type { Mention, MentionPart } from "./conversation/mentions";
import { fileLinkPath } from "./fileLinks";
import { renderWikiLinks, wikiLinkTarget } from "./wikiLinks";
import { Text, TextView } from "./fontScale";
import { Clipboard, Image, Scroll, View, computed, effect, openUrl, signal, type ViewRef } from "nsh";
import type {
  MarkdownExtension,
  TextViewBlock,
  TextViewCodeBlock,
  TextViewCustomNode,
  TextViewDocument,
  TextViewImage,
  TextViewInline,
} from "nsh/base";
import { Button } from "../ui";
import { ContentHost, DiagramRenderer } from "devcroft/native";
import { fetchImage, peekCachedImage, type MediaSource } from "./conversation/media";
import { ImagePreview } from "./ImagePreview";
import { showToast } from "./navigation/navigationStore";

const maxBase64Length = Math.ceil(2 * 1024 * 1024 / 3) * 4;
const imageData = /^data:image\/(png|jpeg|gif|webp);base64,([A-Za-z0-9+/]+={0,2})$/;
export const mermaidExtension: MarkdownExtension[] = [{ name: "mermaid", language: "mermaid" }];

const bodyType = "text-sm";
const paragraphType = `m-0 ${bodyType} leading-[22px]`;
const codeType = "font-mono text-(length:--text-ui)";

const inlineCode = `rounded border-0 bg-dev-inline-code px-1 py-0.5 ${codeType}`;

const markdownTableClasses = {
  tableGrid: "overflow-hidden rounded-[8px] border-dev-divider",
  tableHead: "bg-dev-card",
  tableCell: "font-normal tabular-nums border-dev-divider px-[12px] py-[10px]",
  tableHeaderCell: "font-semibold text-dev-secondary",
};

export const messageMarkdownClasses = {
  ...markdownTableClasses,
  root: `gap-2 ${bodyType}`,
  paragraph: `${paragraphType} text-dev-body`,
  list: "gap-1",
  listItemContent: "gap-1",
  listMarker: `${bodyType} text-dev-muted`,
  code: `${inlineCode} text-dev-body`,
  blockquote: "border-l-2 border-dev-outline pl-3",
};

const chatMessageMarkdownClasses = {
  ...messageMarkdownClasses,
  root: `gap-2.5 ${bodyType}`,
  paragraph: `${paragraphType} text-dev-reply-text`,
  listMarker: `${bodyType} text-dev-secondary`,
  code: `${inlineCode} text-dev-body`,
};

const userMessageMarkdownClasses = {
  ...markdownTableClasses,
  root: `gap-1.5 ${bodyType}`,
  paragraph: `${paragraphType} text-dev-message-text`,
  list: "gap-1",
  listItemContent: "gap-1",
  listMarker: `${bodyType} text-dev-link`,
  code: `${inlineCode} text-dev-body`,
  blockquote: "border-l-2 border-dev-link/35 pl-3",
};

function allowedImage(src: string) {
  if (src.length > maxBase64Length + 32) return false;
  const match = imageData.exec(src);
  if (!match) return false;
  const [, format, encoded] = match;
  if (encoded.length < 16 || encoded.length > maxBase64Length || encoded.length % 4 !== 0) return false;
  const header = atob(encoded.slice(0, 16));
  switch (format) {
    case "png": return header.startsWith("\x89PNG\r\n\x1a\n");
    case "jpeg": return header.startsWith("\xff\xd8\xff");
    case "gif": return header.startsWith("GIF87a") || header.startsWith("GIF89a");
    case "webp": return header.startsWith("RIFF") && header.slice(8) === "WEBP";
    default: return false;
  }
}

function artifactTarget(url: string) {
  const match = /^devcroft:artifact\/(art-[a-z0-9-]{1,64})\/([1-9][0-9]{0,9})(?:\/(.{1,240}))?$/.exec(url);
  if (!match) return;
  const [, artifactId, revision, path] = match;
  const rev = Number(revision);
  if (rev > 2147483647 || (path && !path.split("/").every((part) => /^[a-z0-9_.-]+$/i.test(part) && part !== "." && part !== ".."))) return;
  return { artifactId, rev, path };
}

function externalTarget(raw: string) {
  if (raw.length > 4096 || !/^https?:\/\//i.test(raw) || /[\s\\]/.test(raw)) return;
  try {
    const url = new URL(raw);
    if (url.hostname && !url.username && !url.password) return url.href;
  } catch {
    // An invalid URL has no action.
  }
}

function isActionableLink(url: string, files: boolean): boolean {
  if (wikiLinkTarget(url)) return true;
  if (artifactTarget(url) || (files && fileLinkPath(url))) return true;
  return Boolean(externalTarget(url));
}

function inlinePlainText(inlines: TextViewInline[]): string {
  let out = "";
  for (const node of inlines) {
    if (node.type === "text") out += node.text;
    else if (node.type === "code") out += node.code;
    else if (node.type === "keyboard") out += node.text;
    else if (node.type === "math") out += node.tex;
    else if (node.type === "custom") out += node.text ?? (node.content ? inlinePlainText(node.content) : "");
    else if ("content" in node && Array.isArray(node.content)) out += inlinePlainText(node.content);
  }
  return out;
}

function hasInlineImage(inlines: TextViewInline[]): boolean {
  for (const node of inlines) {
    if (node.type === "image") return true;
    if ("content" in node && Array.isArray(node.content) && hasInlineImage(node.content)) {
      return true;
    }
  }
  return false;
}

// TextView.parse returns a fresh document. Only replace actionable inline links,
// leaving code blocks, images and the rest of the parsed tree intact.
function bindMessageLinks(doc: TextViewDocument, files: boolean, parts?: MentionPart[]) {
  function visitInlines(inlines: TextViewInline[]) {
    inlines.forEach((node, index) => {
      const part = node.type === "link" && parts ? /^devcroft:mention\/(\d+)$/.exec(node.url)?.[1] : undefined;
      const mention = part && parts?.[+part]?.mention;
      if (mention) {
        inlines[index] = { type: "custom", name: "mention", text: mention.title, data: mention };
      } else if (node.type === "link" && isActionableLink(node.url, files) && !hasInlineImage(node.content)) {
        inlines[index] = {
          type: "custom", name: "flashLink",
          text: inlinePlainText(node.content) || node.url,
          attributes: { url: node.url },
        };
      } else if ("content" in node && Array.isArray(node.content)) {
        visitInlines(node.content);
      }
    });
  }

  function visitBlocks(blocks: TextViewBlock[]) {
    for (const block of blocks) {
      switch (block.type) {
        case "paragraph":
        case "heading":
          visitInlines(block.content);
          break;
        case "blockquote":
          visitBlocks(block.children);
          break;
        case "list":
          block.items.forEach(item => visitBlocks(item.children));
          break;
        case "table":
          block.head.forEach(cell => visitInlines(cell.content));
          block.rows?.forEach(row => row.forEach(cell => visitInlines(cell.content)));
          break;
        case "details":
          visitInlines(block.summary);
          visitBlocks(block.children);
      }
    }
  }
  visitBlocks(doc.blocks);
  doc.footnotes?.forEach(fn => visitBlocks(fn.children));
}

export type PreviewImage = {
  kind?: "media" | "legacy" | "local" | "artifact";
  source?: MediaSource;
  filename?: string;
  width?: number;
  height?: number;
  path?: string;
  src: string; alt: string; trigger?: ViewRef | null };
type OpenPreview = (image: PreviewImage) => void;

export function MessageImage(props: PreviewImage & { onPreview: OpenPreview }) {
  const loaded = signal<{ src: string; width: number; height: number }>();
  const size = computed(() => {
    const pixels = loaded()?.src === props.src ? loaded() : props;
    if (!pixels?.width || !pixels.height) return { width: 480, height: 120 };
    const scale = Math.min(1, 680 / pixels.width, 380 / pixels.height);
    return { width: pixels.width * scale, height: pixels.height * scale };
  });
  const failedSrc = signal("");
  let trigger: ViewRef | null = null;
  return (
    <>
      {failedSrc() === props.src ? <Text>{props.alt}</Text> : (
        <Button embedded ref={(node) => { trigger = node; }} accessibilityLabel={`Enlarge ${props.alt}`}
          onPress={() => props.onPreview({ src: props.src, alt: props.alt, trigger, kind: props.kind, filename: props.filename, source: props.source, width: props.width, height: props.height })}
          class="max-w-full self-start rounded-md hover:bg-dev-hover focus-visible:outline-2 focus-visible:outline-ring">
          <Image
            src={props.src}
            accessibilityLabel={props.alt}
            class="max-w-full self-start rounded-md object-contain"
            style={size()}
            onLoad={({ size: pixels }) => loaded.set({ src: props.src, width: pixels.width, height: pixels.height })}
            onError={() => failedSrc.set(props.src)}
          />
        </Button>
      )}
    </>
  );
}

// Artifact bodies and assets are immutable by revision. Keep these separate
// from conversation-scoped media and bound their data URLs by bytes too.
const attachmentImageCache = new Map<string, string>();
const artifactImageLimit = 24 * 1024 * 1024;
let artifactBytes = 0;

function cacheAttachmentImage(key: string, uri: string) {
  const previous = attachmentImageCache.get(key);
  if (previous) {
    attachmentImageCache.delete(key);
    artifactBytes -= previous.length * 2;
  }
  const cost = uri.length * 2;
  if (cost > artifactImageLimit) return;
  while (artifactBytes + cost > artifactImageLimit) {
    const oldest = attachmentImageCache.keys().next().value;
    if (oldest === undefined) break;
    artifactBytes -= attachmentImageCache.get(oldest)!.length * 2;
    attachmentImageCache.delete(oldest);
  }
  attachmentImageCache.set(key, uri);
  artifactBytes += cost;
}

const mermaidRenderCache = new Map<string, string | null>();
const MAX_MERMAID_CACHE = 64;

function cacheMermaidRender(source: string, image: string | null) {
  if (mermaidRenderCache.size >= MAX_MERMAID_CACHE) {
    const oldest = mermaidRenderCache.keys().next().value;
    if (oldest !== undefined) mermaidRenderCache.delete(oldest);
  }
  mermaidRenderCache.set(source, image);
}

async function loadArtifactImage(workspaceId: string, request: string) {
  const target = artifactTarget(request);
  if (!workspaceId || !target) return;
  const cacheKey = `${workspaceId}:${request}`;
  const cached = attachmentImageCache.get(cacheKey);
  if (cached) {
    cacheAttachmentImage(cacheKey, cached);
    return cached;
  }
  if (!target.path) {
    const body = await ContentHost.getArtifact({ workspaceId, artifactId: target.artifactId, rev: target.rev });
    if (/^image\/(png|jpeg|gif|webp)$/.test(body.artifact.mimeType) && allowedImage(body.content)) {
      cacheAttachmentImage(cacheKey, body.content);
      return body.content;
    }
    return;
  }
  const [entry] = await ContentHost.getArtifactAssets({
    workspaceId, artifactId: target.artifactId, rev: target.rev,
    paths: [target.path], rasterizeSvg: true,
  });
  if (entry?.path !== target.path) return;
  const uri = `data:${entry.mimeType};base64,${entry.contentBase64}`;
  if (!allowedImage(uri)) return;
  cacheAttachmentImage(cacheKey, uri);
  return uri;
}

export function AttachmentImage(props: { image: TextViewImage; workspaceId: string; requestingConversationId?: string; onPreview: OpenPreview }) {
  const asset = signal<{ key: string; src?: string; failed?: boolean; width?: number; height?: number; filename?: string; source?: MediaSource }>();
  const failedSrc = signal("");
  const key = computed(() => JSON.stringify([props.workspaceId, props.requestingConversationId, props.image.src]));
  const mediaSource = computed((): MediaSource | undefined => {
    const mediaId = /^devcroft:media\/(med-[a-f0-9]{32})$/.exec(props.image.src)?.[1];
    const conversationId = props.requestingConversationId;
    if (!mediaId || !conversationId) return undefined;
    return { kind: "media", mediaId, workspaceId: props.workspaceId, conversationId };
  });
  const isAsyncTarget = computed(() => !!mediaSource() || !!artifactTarget(props.image.src));
  const initialCached = computed(() => {
    const source = mediaSource();
    if (source) {
      const cached = peekCachedImage(source, 960);
      if (cached) return { ...cached, source };
    } else if (artifactTarget(props.image.src) && props.workspaceId) {
      const cached = attachmentImageCache.get(`${props.workspaceId}:${props.image.src}`);
      if (cached) return { src: cached };
    }
    return undefined;
  });

  effect(() => {
    const request = props.image.src;
    const identity = key();
    const source = mediaSource();
    let current = true;
    if (source) {
      const cached = peekCachedImage(source, 960);
      if (cached) {
        asset.set({ ...cached, key: identity, source });
      } else {
        void fetchImage(source, 960).then(image => {
          if (current) asset.set({ ...image, key: identity, source });
        }).catch(() => {
          if (current) asset.set({ key: identity, failed: true, source });
        });
      }
    } else if (artifactTarget(request)) {
      const cached = props.workspaceId ? attachmentImageCache.get(`${props.workspaceId}:${request}`) : undefined;
      if (cached) {
        asset.set({ key: identity, src: cached });
      } else {
        void loadArtifactImage(props.workspaceId, request).then(src => {
          if (current) asset.set(src ? { key: identity, src } : { key: identity, failed: true });
        }).catch(() => {
          if (current) asset.set({ key: identity, failed: true });
        });
      }
    }
    return () => { current = false; };
  });

  const resolved = computed(() => {
    const cur = asset();
    if (cur?.key === key()) return cur;
    const cached = initialCached();
    return cached ? { ...cached, key: key() } : undefined;
  });
  const imageSource = computed(() => allowedImage(props.image.src) ? props.image.src : resolved()?.src);
  const alt = () => props.image.alt || "Image attachment";
  // Reserve a bounded, geometrically stable frame across loading, loaded, and failed states.
  const reservedFrame = computed(() => {
    const cached = initialCached();
    if (cached && "width" in cached && cached.width && cached.height) {
      const scale = Math.min(1, 680 / cached.width, 380 / cached.height);
      return { width: cached.width * scale, height: cached.height * scale };
    }
    return { width: 360, height: 220 };
  });

  let trigger: ViewRef | null = null;
  return (
    <>
      {allowedImage(props.image.src) ? (
        <MessageImage onPreview={props.onPreview} alt={alt()} src={props.image.src} kind="artifact" />
      ) : isAsyncTarget() ? (
        imageSource() && failedSrc() !== imageSource() ? (
          <Button embedded ref={(node) => { trigger = node; }} accessibilityLabel={`Enlarge ${alt()}`}
            onPress={() => props.onPreview({
              src: imageSource()!,
              alt: alt(),
              trigger,
              kind: resolved()?.source ? "media" : "artifact",
              filename: resolved()?.filename,
              source: resolved()?.source,
              width: resolved()?.width,
              height: resolved()?.height,
            })}
            class="max-w-full self-start items-center justify-center overflow-hidden rounded-md border border-dev-divider bg-dev-panel hover:border-dev-focus focus-visible:outline-2 focus-visible:outline-ring"
            style={reservedFrame()}>
            <Image
              src={imageSource()!}
              accessibilityLabel={alt()}
              class="h-full w-full object-contain"
              onError={() => failedSrc.set(imageSource()!)}
            />
          </Button>
        ) : (
          <View
            class="max-w-full self-start items-center justify-center overflow-hidden rounded-md border border-dev-divider bg-dev-panel px-3"
            style={reservedFrame()}>
            <Text class="text-xs text-dev-muted">{alt()}</Text>
          </View>
        )
      ) : (
        <Text>{alt()}</Text>
      )}
    </>
  );
}

export function MermaidDiagram(props: { source: string; streaming: boolean; onPreview: OpenPreview }) {
  const rendered = signal<{ source: string; image: string }>();
  effect(() => {
    const { source, streaming } = props;
    if (!source || source.length > 16 * 1024) return;
    if (streaming) return;
    if (mermaidRenderCache.has(source)) {
      const cached = mermaidRenderCache.get(source);
      if (cached) rendered.set({ source, image: cached });
      return;
    }
    let current = true;
    void DiagramRenderer.renderMermaid(source).then((image) => {
      cacheMermaidRender(source, image ?? null);
      if (current && image) rendered.set({ source, image });
    }).catch(() => {});
    return () => {
      current = false;
    };
  });
  const diagram = computed(() => {
    const value = rendered();
    return value?.source === props.source ? value : undefined;
  });
  return (
    <>
      {diagram() ? <MessageImage onPreview={props.onPreview} alt="Mermaid diagram" src={diagram()!.image} /> : (
        <TextView selectable document={{ blocks: [{ type: "codeBlock", language: "mermaid", code: props.source }] }} />
      )}
    </>
  );
}

export function RichMessage(props: {
  markdown: string;
  requestingConversationId?: string;
  workspaceId: string;
  class?: string;
  variant?: "assistant" | "user";
  parts?: MentionPart[];
  streaming?: boolean;
  onOpenFile?: (path: string) => void;
  onOpenWiki?: (slug: string) => void;
  onOpenArtifact?: (artifactId: string, rev: number) => void;
}) {
  const activateLink = (url: string) => {
    const wiki = wikiLinkTarget(url);
    if (wiki) {
      props.onOpenWiki?.(wiki);
      return;
    }
    const artifact = artifactTarget(url);
    if (artifact?.path) {
      const alt = artifact.path.split("/").pop()!;
      void loadArtifactImage(props.workspaceId, url).catch(() => undefined).then((src) => {
        if (src) openPreview({ src, alt });
        else showToast("Image unavailable for this artifact revision.", "error");
      });
      return;
    }
    if (artifact) {
      props.onOpenArtifact?.(artifact.artifactId, artifact.rev);
      return;
    }
    const path = fileLinkPath(url);
    if (path) {
      props.onOpenFile?.(path);
      return;
    }
    const external = externalTarget(url);
    if (external) void openUrl(external).catch(() => {});
  };

  const streamedMarkdown = signal(props.markdown);
  let lastStreamCommitMs = 0;
  effect(() => {
    if (!props.streaming) {
      lastStreamCommitMs = 0;
      return;
    }
    const next = props.markdown;
    const elapsed = Date.now() - lastStreamCommitMs;
    const timer = setTimeout(() => {
      lastStreamCommitMs = Date.now();
      streamedMarkdown.set(next);
    }, Math.max(0, 80 - elapsed));
    return () => clearTimeout(timer);
  });

  const parsedDoc = computed(() => {
    const md = props.streaming ? streamedMarkdown() : props.markdown;
    // Keep mention labels out of Markdown parsing (titles may contain arbitrary syntax).
    const source = props.parts
      ? props.parts.map(({ text, mention }, i) => mention ? `[reference](devcroft:mention/${i})` : text).join("")
      : props.onOpenWiki ? renderWikiLinks(md) : md;
    const raw = TextView.parse(
      source,
      { html: false, math: false, streaming: props.streaming },
      mermaidExtension,
    );
    if (source.includes("[") || source.includes(":")) bindMessageLinks(raw, !!props.onOpenFile, props.parts);
    return raw;
  });

  const preview = signal<PreviewImage>();
  const openPreview: OpenPreview = (image) => preview.set(image);
  const closePreview = () => {
    const trigger = preview()?.trigger;
    preview.set(undefined);
    trigger?.focus();
  };
  const renderImage = (image: TextViewImage) => <AttachmentImage onPreview={openPreview} image={image} requestingConversationId={props.requestingConversationId} workspaceId={props.workspaceId} />;

  const renderCustom = (node: TextViewCustomNode) => {
    if (node.name === "mention") {
      return <MentionChip mention={node.data as Mention}
        onOpenArtifact={props.onOpenArtifact} onOpenFile={props.onOpenFile} onOpenWiki={props.onOpenWiki} />;
    }
    if (node.name === "flashLink") {
      const url = node.attributes?.url ?? "";
      const label = node.text || url;
      return (
        <Text
          role="link"
          accessibilityLabel={label}
          onPress={() => activateLink(url)}
          class={
            props.variant === "user"
              ? "self-start text-dev-link underline"
              : "self-start text-dev-link hover:underline"
          }
        >
          {label}
        </Text>
      );
    }
    return <MermaidDiagram onPreview={openPreview} source={node.text ?? ""} streaming={!!props.streaming} />;
  };

  const renderCodeBlock = (block: TextViewCodeBlock) => {
    const label = block.language ? `code (${block.language})` : "code block";
    const copyCode = () => {
      void Clipboard.writeText(block.code).then((status) => {
        if (status !== "failed") {
          showToast(`Copied ${label}`, "success", 1600);
        }
      }).catch(() => {});
    };
    return (
      <View
        class="my-1 overflow-hidden rounded-lg border border-dev-divider bg-dev-panel"
      >
        <View class="flex-row items-center justify-between border-b border-dev-divider bg-dev-card px-2.5 py-1">
          <Text class="font-mono text-(length:--text-meta) text-dev-muted">{block.language || "code"}</Text>
          <Button embedded
            accessibilityLabel={`Copy ${label}`}
            onPress={copyCode}
            class="h-5 items-center justify-center rounded px-1.5 hover:bg-dev-hover"
          >
            <Text class="font-mono text-(length:--text-meta) text-dev-muted">Copy</Text>
          </Button>
        </View>
        <Scroll horizontal scrollbar={false} class="px-3 py-2">
          <View selectable>
            <Text class={`${codeType} leading-[21px] text-dev-body`}>
              {block.code}
            </Text>
          </View>
        </Scroll>
      </View>
    );
  };

  return (
    <>
      <TextView
        selectable
        class={props.class ?? (props.variant === "user" ? "text-dev-message-text" : "text-dev-reply-text")}
        classes={props.variant === "user" ? userMessageMarkdownClasses : chatMessageMarkdownClasses}
        document={parsedDoc()}
        options={{ html: false, math: false, streaming: props.streaming }}
        extensions={mermaidExtension}
        renderCustom={renderCustom}
        renderCodeBlock={renderCodeBlock}
        renderImage={renderImage}
        links="report"
        onLinkPress={({ url }) => activateLink(url)}
      />
      {preview() && <ImagePreview src={preview()!.src} alt={preview()!.alt} image={preview()} onClose={closePreview} />}
    </>
  );
}
