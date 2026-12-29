import { fileLinkPath } from "./fileLinks";
import { renderWikiLinks, wikiLinkTarget } from "./wikiLinks";
import { Text, TextView } from "./fontScale";
import { Clipboard, Image, Scroll, View, computed, effect, openUrl, signal, type ViewRef } from "nsh";
import {
  Button,
  type MarkdownExtension,
  type TextViewBlock,
  type TextViewCodeBlock,
  type TextViewCustomNode,
  type TextViewDocument,
  type TextViewImage,
  type TextViewInline,
} from "nsh/base";
import { ContentHost, DiagramRenderer } from "devcroft/native";
import { ImagePreview } from "./ImagePreview";
import { showToast } from "./navigation/navigationStore";

let nextRichMessageId = 0;

const maxBase64Length = Math.ceil(2 * 1024 * 1024 / 3) * 4;
const imageData = /^data:image\/(png|jpeg|gif|webp);base64,([A-Za-z0-9+/]+={0,2})$/;
export const mermaidExtension: MarkdownExtension[] = [{ name: "mermaid", language: "mermaid" }];

const bodyType = "text-[14px]";
const paragraphType = `m-0 ${bodyType} leading-[22px]`;
const codeType = "font-mono text-[13px]";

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

function instrumentRichDocument(doc: TextViewDocument, richId: string, files: boolean): TextViewDocument {
  let linkIdx = 0;
  let codeIdx = 0;

  const mapInlines = (inlines: TextViewInline[]): TextViewInline[] =>
    inlines.map((node) => {
      if (node.type === "link" && isActionableLink(node.url, files) && !hasInlineImage(node.content)) {
        const label = inlinePlainText(node.content) || node.url;
        return {
          type: "custom",
          name: "flashLink",
          text: label,
          attributes: { url: node.url, id: `${richId}:link:${linkIdx++}` },
        };
      }
      if ("content" in node && Array.isArray(node.content)) {
        return { ...node, content: mapInlines(node.content) } as TextViewInline;
      }
      return node;
    });

  const mapBlocks = (blocks: TextViewBlock[]): TextViewBlock[] =>
    blocks.map((block) => {
      switch (block.type) {
        case "paragraph":
        case "heading":
          return { ...block, content: mapInlines(block.content) };
        case "blockquote":
          return { ...block, children: mapBlocks(block.children) };
        case "list":
          return {
            ...block,
            items: block.items.map((item) => ({ ...item, children: mapBlocks(item.children) })),
          };
        case "codeBlock":
          return { ...block, id: `${richId}:code:${codeIdx++}` };
        case "table":
          return {
            ...block,
            head: block.head.map((cell) => ({ ...cell, content: mapInlines(cell.content) })),
            rows: block.rows?.map((row) =>
              row.map((cell) => ({ ...cell, content: mapInlines(cell.content) })),
            ),
          };
        case "details":
          return {
            ...block,
            summary: mapInlines(block.summary),
            children: mapBlocks(block.children),
          };
        default:
          return block;
      }
    });

  return {
    ...doc,
    blocks: mapBlocks(doc.blocks),
    footnotes: doc.footnotes?.map((fn) => ({ ...fn, children: mapBlocks(fn.children) })),
  };
}

export type PreviewImage = { src: string; alt: string; trigger?: ViewRef | null };
type OpenPreview = (image: PreviewImage) => void;

export function MessageImage(props: PreviewImage & { onPreview: OpenPreview }) {
  const size = signal<{ width: number; height: number }>();
  const failedSrc = signal("");
  let trigger: ViewRef | null = null;
  return (
    <>
      {failedSrc() === props.src ? <Text>{props.alt}</Text> : (
        <Button ref={(node) => { trigger = node; }} accessibilityLabel={`Enlarge ${props.alt}`}
          onPress={() => props.onPreview({ src: props.src, alt: props.alt, trigger })}
          class="max-w-full self-start rounded-md focus-visible:bg-dev-hover">
          <Image
            src={props.src}
            accessibilityLabel={props.alt}
            class="max-w-full self-start rounded-md object-contain"
            style={{ width: size()?.width ?? 480, height: size()?.height ?? 120 }}
            onLoad={({ size: pixels }) => {
              const scale = Math.min(1, 680 / pixels.width, 380 / pixels.height);
              size.set({ width: pixels.width * scale, height: pixels.height * scale });
            }}
            onError={() => failedSrc.set(props.src)}
          />
        </Button>
      )}
    </>
  );
}

const attachmentImageCache = new Map<string, string>();
const MAX_ATTACHMENT_IMAGE_CACHE = 100;

function cacheAttachmentImage(key: string, uri: string) {
  if (attachmentImageCache.size >= MAX_ATTACHMENT_IMAGE_CACHE) {
    const oldest = attachmentImageCache.keys().next().value;
    if (oldest !== undefined) attachmentImageCache.delete(oldest);
  }
  attachmentImageCache.set(key, uri);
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
  if (!workspaceId || !target?.path) return;
  const cacheKey = `${workspaceId}:${request}`;
  const cached = attachmentImageCache.get(cacheKey);
  if (cached) return cached;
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

export function AttachmentImage(props: { image: TextViewImage; workspaceId: string; onPreview: OpenPreview }) {
  const asset = signal<{ request: string; src: string }>();
  const src = computed(() => props.image.src);
  effect(() => {
    const request = src();
    let current = true;
    void loadArtifactImage(props.workspaceId, request).then((src) => {
      if (current && src) asset.set({ request, src });
    }).catch(() => {});
    return () => { current = false; };
  });
  const imageSource = computed(() => allowedImage(src()) ? src() : asset()?.request === src() ? asset()?.src : undefined);
  const alt = () => props.image.alt || "Image attachment";
  return <>{imageSource() ? <MessageImage onPreview={props.onPreview} alt={alt()} src={imageSource()!} /> : <Text>{alt()}</Text>}</>;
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
  workspaceId: string;
  class?: string;
  variant?: "assistant" | "user";
  streaming?: boolean;
  onOpenFile?: (path: string) => void;
  onOpenWiki?: (slug: string) => void;
  onOpenArtifact?: (artifactId: string, rev: number) => void;
}) {
  const richId = `rich-${++nextRichMessageId}`;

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

  const throttledMarkdown = signal(props.markdown);
  let lastStreamCommitMs = 0;
  effect(() => {
    const next = props.markdown;
    const isStreaming = Boolean(props.streaming);
    if (!isStreaming) {
      lastStreamCommitMs = 0;
      throttledMarkdown.set(next);
      return;
    }
    const now = Date.now();
    const elapsed = now - lastStreamCommitMs;
    if (elapsed >= 80) {
      lastStreamCommitMs = now;
      throttledMarkdown.set(next);
      return;
    }
    const timer = setTimeout(() => {
      lastStreamCommitMs = Date.now();
      throttledMarkdown.set(next);
    }, 80 - elapsed);
    return () => clearTimeout(timer);
  });

  const parsedDoc = computed(() => {
    const md = throttledMarkdown();
    const source = props.onOpenWiki ? renderWikiLinks(md) : md;
    const raw = TextView.parse(
      source,
      { html: false, math: false, streaming: props.streaming },
      mermaidExtension,
    );
    return instrumentRichDocument(raw, richId, !!props.onOpenFile);
  });

  const preview = signal<PreviewImage>();
  const openPreview: OpenPreview = (image) => preview.set(image);
  const closePreview = () => {
    const trigger = preview()?.trigger;
    preview.set(undefined);
    trigger?.focus();
  };
  const renderImage = (image: TextViewImage) => <AttachmentImage onPreview={openPreview} image={image} workspaceId={props.workspaceId} />;

  const renderCustom = (node: TextViewCustomNode) => {
    if (node.name === "flashLink") {
      const url = node.attributes?.url ?? "";
      const id = node.attributes?.id ?? `${richId}:link:${url}`;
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
          <Text class="font-mono text-[10.5px] text-dev-muted">{block.language || "code"}</Text>
          <Button
            accessibilityLabel={`Copy ${label}`}
            onPress={copyCode}
            class="h-5 items-center justify-center rounded px-1.5 hover:bg-dev-hover"
          >
            <Text class="font-mono text-[10px] text-dev-muted">Copy</Text>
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
      {preview() && <ImagePreview src={preview()!.src} alt={preview()!.alt} onClose={closePreview} />}
    </>
  );
}
