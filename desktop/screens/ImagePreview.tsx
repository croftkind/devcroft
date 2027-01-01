import { fetchImage } from "./conversation/media";
import type { PreviewImage } from "./RichMessage";
import { HostBridge } from "devcroft/native";
import { Clipboard, Image, View, cleanup, signal, effect } from "nsh";
import { Button, Dialog } from "../ui";
import { Text } from "./fontScale";
import { registerShortcutScope } from "./navigation/navigationStore";
import { IconButton } from "./workspaceUI";

export function ImagePreview(props: { src: string; alt: string; image?: PreviewImage; onClose: () => void }) {
  const failed = signal(false);
  const original = signal<{src: string; width?: number; height?: number}>();
  const notice = signal("");
  const needsOriginal = () => !!(props.image?.source || props.image?.path);
  const src = () => original()?.src ?? props.src;
  const dimensions = () => {
    const w = original()?.width || props.image?.width;
    const h = original()?.height || props.image?.height;
    return w && h ? `${w}×${h}` : "";
  };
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
  cleanup(registerShortcutScope({
    id: "image-preview-dialog",
    shortcuts: () => ({
      left: [],
      right: [{ key: "esc", label: "Close" }],
    }),
  }));
  return (
    <Dialog accessibilityLabel={`Image preview ${props.alt}`}
      backdropClass="bg-dev-scrim" class="absolute inset-0 items-center justify-center"
      onOpenChange={({ open }) => { if (!open) props.onClose(); }}>
      <View class="h-[85%] w-[90%] gap-3 rounded-xl border border-dev-outline bg-dev-card p-4">
        <View class="flex-row items-center gap-2">
          <Text class="min-w-0 flex-1 line-clamp-1 text-sm font-semibold text-dev-foreground">{props.alt}</Text>
          {props.image?.filename && props.image.filename !== props.alt &&
            <Text class="min-w-0 shrink line-clamp-1 text-xs text-dev-muted">{props.image.filename}</Text>}
          <Text class="text-xs text-dev-muted">{dimensions()}</Text>
          <Text class="text-xs text-dev-muted">{notice()}</Text>
          <Button size="xs" variant="ghost" accessibilityLabel="Copy Image" onPress={() => void copy()}
            disabled={failed() || (needsOriginal() && !original())}><Text class="text-xs text-dev-body">Copy Image</Text></Button>
          <IconButton label="Close image preview" icon="close" iconSize={16} onPress={props.onClose} />
        </View>
        {failed() ? (
          <Text role="alert" class="text-(length:--text-ui) text-dev-error">Unable to load this image. Check that the file is still available.</Text>
        ) : (
          <Image src={src()} accessibilityLabel={props.alt}
            class="min-h-0 w-full flex-1 object-contain" onError={() => failed.set(true)} />
        )}
      </View>
    </Dialog>
  );
}
