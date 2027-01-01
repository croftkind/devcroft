import { Image, View, computed, effect, signal, type ViewRef } from "nsh";
import { Button } from "../ui";
import { IconButton } from "./workspaceUI";
import { Text } from "./fontScale";
import { ImagePreview } from "./ImagePreview";
import { fetchImage, peekCachedImage, type MediaSource } from "./conversation/media";
import { isVisual, type MessageAnchor, type FileAttachmentAnchor, type MediaAnchor } from "./artifactAnchors";
import type { PreviewImage } from "./RichMessage";

export function UserMediaStrip(props: {
  anchors: MessageAnchor[];
  workspaceId: string;
  conversationId: string;
  timelineItemSeq?: number;
  onRemove?: (anchor: MessageAnchor) => void;
}) {
  const preview = signal<PreviewImage>();
  const images = computed(() => props.anchors.filter((a): a is FileAttachmentAnchor | MediaAnchor => isVisual(a)));
  const Thumb = (item: { anchor: ReturnType<typeof images>[number] }) => {
    const draft = () => !!props.onRemove;
    let trigger: ViewRef | null = null;
    const loaded = signal<{ key: string; src?: string; width?: number; height?: number }>();
    const edge = () => draft() ? 160 : images().length === 1 ? 720 : 280;
    const source = computed((): MediaSource | undefined => {
      const anchor = item.anchor;
      const workspaceId = props.workspaceId;
      const conversationId = props.conversationId;
      if (anchor.kind === "media") return { kind: "media", workspaceId, conversationId, mediaId: anchor.media_id };
      if (draft() && !anchor.legacyRequestId) return;
      return { kind: "legacy", workspaceId, conversationId, timelineItemSeq: props.timelineItemSeq,
        workRequestId: anchor.legacyRequestId, anchorIndex: anchor.legacyIndex ?? props.anchors.indexOf(anchor) };
    });
    const key = computed(() => JSON.stringify([source(), edge()]));
    effect(() => {
      const target = source();
      if (!target) return;
      const request = key();
      let current = true;
      void fetchImage(target, edge()).then(image => {
        if (current) loaded.set({ key: request, ...image });
      }, () => { if (current) loaded.set({ key: request }); });
      return () => { current = false; };
    });
    const cached = computed(() => {
      const target = source();
      return target ? peekCachedImage(target, edge()) : undefined;
    });
    const image = () => loaded()?.key === key() ? loaded() : cached();
    const src = () => image()?.src || (item.anchor.kind === "file_attachment" ? item.anchor.thumbnailDataUrl : undefined);
    const size = computed(() => {
      const anchor = item.anchor;
      if (draft()) return { width: 56, height: 56 };
      if (images().length > 1) return { width: 140, height: 110 };
      // Use known dimensions from the anchor or synchronous cache; otherwise hold a
      // stable 360x240 frame so historical attachments never shift after loading.
      const w = anchor.width || cached()?.width;
      const h = anchor.height || cached()?.height;
      if (!w || !h) return { width: 360, height: 240 };
      const scale = Math.min(1, 360 / w, 240 / h);
      return { width: w * scale, height: h * scale };
    });
    const open = () => {
      const anchor = item.anchor;
      const uri = src();
      if (!uri) return;
      preview.set({ src: uri, alt: anchor.name, trigger, kind: source()?.kind ?? "local", source: source(),
        path: !source() && anchor.kind === "file_attachment" ? anchor.path : undefined,
        width: anchor.width || image()?.width, height: anchor.height || image()?.height });
    };
    return (
      <View class="relative max-w-full">
        <Button embedded ref={node => { trigger = node; }} accessibilityLabel={`Attached image ${item.anchor.name}`}
          tooltip={`Enlarge ${item.anchor.name}`} disabled={!src()} onPress={open}
          class="max-w-full items-center justify-center overflow-hidden rounded-lg corner-squircle border border-dev-divider bg-dev-panel hover:border-dev-focus focus-visible:outline-2 focus-visible:outline-ring disabled:opacity-60"
          style={size()}>
          {src() ? <Image src={src()!} accessibilityLabel={item.anchor.name} class="h-full w-full object-contain" />
            : <Text class="text-xs text-dev-muted">{image() ? "Unavailable" : "Loading…"}</Text>}
        </Button>
        {props.onRemove && <IconButton label={`Remove attachment ${item.anchor.name}`} icon="close" iconSize={12}
          class="absolute right-0 top-0 h-5 w-5 rounded-full bg-dev-card" onPress={() => props.onRemove?.(item.anchor)} />}
      </View>
    );
  };
  const close = () => {
    const trigger = preview()?.trigger;
    preview.set(undefined);
    trigger?.focus();
  };
  return <>
    {images().length > 0 && <View class="max-w-full flex-row flex-wrap gap-2">
      {images().map(anchor => <Thumb anchor={anchor} />)}
    </View>}
    {preview() && <ImagePreview src={preview()!.src} alt={preview()!.alt} image={preview()} onClose={close} />}
  </>;
}
