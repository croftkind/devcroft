import { HostBridge } from "devcroft/native";
import { Clipboard, Image, PanResponder, View, cleanup, computed, effect, signal, windowSize, type Point, type Size } from "nsh";
import { Button, Dialog, IconButton } from "../ui";
import { materialStyle } from "../ui/glass";
import { fetchImage } from "./conversation/media";
import { Text, appFontScale } from "./fontScale";
import { registerShortcutScope } from "./navigation/navigationStore";
import type { PreviewImage } from "./RichMessage";

const edgeInset = 24;
const maxZoom = 8;
const zoomStep = 1.25;
const center = { x: 0, y: 0 };

function clampOffset(value: number, overflow: number) {
  const limit = Math.max(0, overflow / 2);
  return Math.max(-limit, Math.min(limit, value));
}

export function ImagePreview(props: { src: string; alt: string; image?: PreviewImage; onClose: () => void }) {
  const failed = signal(false);
  const original = signal<{ src: string; width?: number; height?: number }>();
  const decoded = signal<Size>();
  const notice = signal("");
  const needsOriginal = () => !!(props.image?.source || props.image?.path);
  const src = () => original()?.src ?? props.src;
  const pixels = computed(() => {
    const width = original()?.width || props.image?.width;
    const height = original()?.height || props.image?.height;
    return width && height ? { width, height } : decoded();
  });
  effect(() => {
    const image = props.image;
    if (!image?.source && !image?.path) return;
    let active = true;
    const request = image.source ? fetchImage(image.source, 0)
      : HostBridge.draftOriginal(image.path!).then(src => ({ src }));
    void request.then(value => { if (active) original.set(value); },
      () => { if (active) notice.set("Original unavailable"); });
    return () => { active = false; };
  });
  const copy = async () => {
    try { await Clipboard.writeImage(src()); notice.set("Copied"); }
    catch { notice.set("Could not copy image"); }
  };

  // Keep the controls stationary as the image grows. An unset zoom follows window resizes.
  const toolbarHeight = () => Math.ceil(32 * appFontScale()) + 12;
  const toolbarSpace = () => toolbarHeight() + 16;
  const zoom = signal<{ scale: number; offset: Point }>();
  const layout = computed(() => {
    const availableWidth = Math.max(1, windowSize().width - 2 * edgeInset);
    const availableHeight = Math.max(1, windowSize().height - 2 * edgeInset - toolbarSpace());
    const size = pixels() ?? { width: 1, height: 1 };
    const fit = Math.min(1, availableWidth / size.width, availableHeight / size.height);
    const scale = zoom()?.scale ?? fit;
    const width = size.width * scale;
    const height = size.height * scale;
    const frame = { width: Math.min(width, availableWidth), height: Math.min(height, availableHeight) };
    const offset = zoom()?.offset ?? center;
    const x = clampOffset(offset.x, width - frame.width);
    const y = clampOffset(offset.y, height - frame.height);
    return {
      frame, scale, minZoom: Math.min(fit, 0.1), x, y,
      canPan: width > frame.width || height > frame.height,
      image: { width, height, left: (frame.width - width) / 2 + x, top: (frame.height - height) / 2 + y },
    };
  });
  const zoomBy = (factor: number, position?: Point) => {
    const view = layout();
    const scale = Math.min(maxZoom, Math.max(view.minZoom, view.scale * factor));
    if (scale === view.scale) return;
    const ratio = scale / view.scale;
    // Keep the pixel under the pointer anchored once an axis fills the viewport.
    const dx = position ? position.x - view.frame.width / 2 : 0;
    const dy = position ? position.y - view.frame.height / 2 : 0;
    zoom.set({ scale, offset: { x: dx + (view.x - dx) * ratio, y: dy + (view.y - dy) * ratio } });
  };
  let start = center;
  const pan = PanResponder.create({
    onStartShouldSetPanResponder: () => layout().canPan,
    onPanResponderGrant: () => { start = layout(); },
    onPanResponderMove: (_, { dx, dy }) => {
      zoom.set({ scale: layout().scale, offset: { x: start.x + dx, y: start.y + dy } });
    },
  });

  cleanup(registerShortcutScope({
    id: "image-preview-dialog",
    shortcuts: () => ({
      left: [],
      right: [{ key: "esc", label: "Close" }],
    }),
  }));
  return (
    <Dialog autoFocus={false} accessibilityLabel={`Image preview ${props.alt}`}
      style={{ paddingBottom: toolbarSpace() }}
      onOpenChange={({ open }) => { if (!open) props.onClose(); }}>
      {failed() ? (
        <Text role="alert" class="rounded-lg bg-dev-card p-3 text-(length:--text-ui) text-dev-error">Unable to load this image. Check that the file is still available.</Text>
      ) : (
        <View testID="image-preview-frame" class="overflow-hidden"
          style={{ ...layout().frame, cursor: layout().canPan ? "grab" : "default" }}
          {...pan.panHandlers}
          onWheel={({ delta, deltaMode, position }) => zoomBy(Math.exp(-delta.y * (deltaMode === "lines" ? 0.12 : 0.003)), position)}
          onPinch={({ delta, position }) => zoomBy(1 + delta, position)}>
          <Image testID="image-preview-content" src={src()} accessibilityLabel={props.alt}
            class="absolute object-contain" style={layout().image}
            onLoad={({ size }) => decoded.set(size)} onError={() => failed.set(true)} />
        </View>
      )}
      <View class="absolute flex-row items-center gap-1 rounded-full pl-4 pr-2"
        style={{ ...materialStyle("group"), bottom: edgeInset, width: Math.min(480, windowSize().width - 32), height: toolbarHeight() }}>
        <View class="min-w-0 flex-1">
          <Text class="line-clamp-1 text-xs font-semibold text-dev-foreground">{props.alt}</Text>
          <View class="flex-row gap-2">
            {pixels() && <Text class="text-(length:--text-meta) text-dev-muted">{pixels()!.width}×{pixels()!.height}</Text>}
            <Text class="min-w-0 flex-1 line-clamp-1 text-(length:--text-meta) text-dev-muted">
              {notice() || (props.image?.filename !== props.alt ? props.image?.filename : "")}
            </Text>
          </View>
        </View>
        <IconButton label="Zoom out" icon="minus" size="sm" disabled={failed() || layout().scale <= layout().minZoom}
          onPress={() => zoomBy(1 / zoomStep)} />
        <Button size="xs" variant="ghost" accessibilityLabel="Reset zoom" tooltip="Reset zoom to fit"
          disabled={failed()} style={{ width: 60 * appFontScale() }} onPress={() => zoom.set(undefined)}>
          <Text class="text-xs text-dev-body">{Math.max(1, Math.round(layout().scale * 100))}%</Text>
        </Button>
        <IconButton label="Zoom in" icon="plus" size="sm" disabled={failed() || layout().scale >= maxZoom}
          onPress={() => zoomBy(zoomStep)} />
        <View class="mx-1 h-4 w-px bg-dev-divider" />
        <IconButton label="Copy Image" icon="copy" size="sm" onPress={() => void copy()}
          disabled={failed() || (needsOriginal() && !original())} />
        <IconButton label="Close image preview" icon="close" size="sm" iconSize={16} onPress={props.onClose} />
      </View>
    </Dialog>
  );
}
