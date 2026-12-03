import { renderWikiLinks, wikiLinkTarget } from "./wikiLinks";
import { Text } from "./fontScale";
import { Image, computed, effect, openUrl, signal } from "nsh";
import { TextView, type MarkdownExtension, type TextViewCustomNode, type TextViewImage } from "nsh/base";
import { ContentHost, DiagramRenderer } from "devcroft-next/native";

const maxBase64Length = Math.ceil(2 * 1024 * 1024 / 3) * 4;
const imageData = /^data:image\/(png|jpeg|gif|webp);base64,([a-z0-9+/]+={0,2})$/;
const mermaidExtension: MarkdownExtension[] = [{ name: "mermaid", language: "mermaid" }];

export const messageMarkdownClasses = {
  root: "gap-2",
  paragraph: "m-0 text-[13.5px] leading-[22px] text-[#d8d8e0]",
  orderedList: "gap-1.5",
  listMarker: "text-[13px] text-[#a4a4b2]",
  code: "font-mono text-[12px] text-[#d6d6e0] rounded border border-[#2d2d36] bg-[#1a1a20]",
  blockquote: "border-l-2 border-[#363640] pl-3",
};

export const userMessageMarkdownClasses = {
  root: "gap-1.5",
  paragraph: "m-0 text-[13.5px] leading-[21px] text-[#eef3ff]",
  orderedList: "gap-1",
  listMarker: "text-[13px] text-[#c7dafc]",
  code: "font-mono text-[12px] text-[#e2ecff] rounded border border-[#3d63a6] bg-[#1b3461]",
  blockquote: "border-l-2 border-[#4d74ba] pl-3",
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

function MessageImage(props: { src: string; alt: string }) {
  const size = signal<{ width: number; height: number }>();
  const failedSrc = signal("");
  return (
    <>
      {failedSrc() === props.src ? <Text>{props.alt}</Text> : (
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
      )}
    </>
  );
}

function AttachmentImage(props: { image: TextViewImage; workspaceId: string }) {
  const asset = signal<{ request: string; src: string }>();
  const src = computed(() => props.image.src);
  effect(() => {
    const request = src();
    const target = artifactTarget(request);
    const { workspaceId } = props;
    if (!workspaceId || !target?.path) return;
    let current = true;
    void ContentHost.getArtifactAssets(workspaceId, target.artifactId, target.rev, [target.path]).then(([entry]) => {
      if (!current || entry?.path !== target.path) return;
      const uri = `data:${entry.mimeType};base64,${entry.contentBase64}`;
      if (allowedImage(uri)) asset.set({ request, src: uri });
    }).catch(() => {});
    return () => { current = false; };
  });
  const imageSource = computed(() => allowedImage(src()) ? src() : asset()?.request === src() ? asset()?.src : undefined);
  const alt = () => props.image.alt || "Image attachment";
  return <>{imageSource() ? <MessageImage alt={alt()} src={imageSource()!} /> : <Text>{alt()}</Text>}</>;
}

function MermaidDiagram(props: { source: string; streaming: boolean }) {
  const rendered = signal<{ source: string; image: string }>();
  effect(() => {
    const { source, streaming } = props;
    if (!source || source.length > 16 * 1024) return;
    let current = true;
    const render = () => {
      void DiagramRenderer.renderMermaid(source).then((image) => {
        if (current && image) rendered.set({ source, image });
      }).catch(() => {});
    };
    const timer = streaming ? setTimeout(render, 200) : undefined;
    if (!streaming) render();
    return () => {
      current = false;
      if (timer !== undefined) clearTimeout(timer);
    };
  });
  const diagram = computed(() => {
    const value = rendered();
    return value?.source === props.source ? value : undefined;
  });
  return (
    <>
      {diagram() ? <MessageImage alt="Mermaid diagram" src={diagram()!.image} /> : (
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
  onOpenWiki?: (slug: string) => void;
  onOpenArtifact?: (artifactId: string, rev: number) => void;
}) {
  const renderImage = (image: TextViewImage) => <AttachmentImage image={image} workspaceId={props.workspaceId} />;
  const renderCustom = (node: TextViewCustomNode) => <MermaidDiagram source={node.text ?? ""} streaming={!!props.streaming} />;
  return (
    <TextView
      selectable
      class={props.class ?? (props.variant === "user" ? "text-[13.5px] text-[#eef3ff]" : "text-[13.5px] text-[#d8d8e0]")}
      classes={props.variant === "user" ? userMessageMarkdownClasses : messageMarkdownClasses}
      markdown={props.onOpenWiki ? renderWikiLinks(props.markdown) : props.markdown}
      options={{ html: false, math: false, streaming: props.streaming }}
      extensions={mermaidExtension}
      renderCustom={renderCustom}
      renderImage={renderImage}
      links="report"
      onLinkPress={({ url }) => {
        const wiki = wikiLinkTarget(url);
        if (wiki) {
          props.onOpenWiki?.(wiki);
          return;
        }
        const artifact = artifactTarget(url);
        if (artifact && !artifact.path) {
          props.onOpenArtifact?.(artifact.artifactId, artifact.rev);
          return;
        }
        const external = externalTarget(url);
        if (external) void openUrl(external).catch(() => {});
      }}
    />
  );
}
