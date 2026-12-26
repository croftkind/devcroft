import { Image, View, cleanup, signal } from "nsh";
import { Dialog } from "nsh/base";
import { Text } from "./fontScale";
import { registerShortcutScope } from "./navigation/navigationStore";
import { IconButton } from "./workspaceUI";

export function ImagePreview(props: { src: string; alt: string; onClose: () => void }) {
  const failed = signal(false);
  cleanup(registerShortcutScope({
    id: "image-preview-dialog",
    shortcuts: () => ({
      left: [],
      right: [{ key: "esc", label: "Close" }],
    }),
  }));
  return (
    <Dialog accessibilityLabel={`Image preview ${props.alt}`} animation="fade"
      backdropClass="bg-[#000000ba]" class="absolute inset-0 items-center justify-center"
      onOpenChange={({ open }) => { if (!open) props.onClose(); }}>
      <View class="h-[85%] w-[90%] gap-3 rounded-xl border border-[#363640] bg-[#17171d] p-4">
        <View class="flex-row items-center gap-2">
          <Text class="min-w-0 flex-1 line-clamp-1 text-[14px] font-semibold text-[#f0f0f6]">{props.alt}</Text>
          <IconButton label="Close image preview" icon="close" size={16} onPress={props.onClose} />
        </View>
        {failed() ? (
          <Text role="alert" class="text-[13px] text-dev-error">Unable to load this image. Check that the file is still available.</Text>
        ) : (
          <Image src={props.src} accessibilityLabel={props.alt}
            class="min-h-0 w-full flex-1 object-contain" onError={() => failed.set(true)} />
        )}
      </View>
    </Dialog>
  );
}
