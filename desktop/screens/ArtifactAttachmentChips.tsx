import { View, signal } from "nsh";
import { Text } from "./fontScale";
import { Button, Tooltip } from "nsh/base";
import { formatPrDiffRange, type FileAttachmentAnchor, type MessageAnchor } from "./artifactAnchors";
import { ImagePreview } from "./ImagePreview";
import { Icon, IconButton } from "./workspaceUI";

export function ArtifactAttachmentChips(props: {
  anchors: MessageAnchor[];
  onOpen: (anchor: MessageAnchor) => void;
  onRemove?: (anchor: MessageAnchor) => void;
}) {
  const preview = signal<FileAttachmentAnchor>();
  return (
    <View class="flex-row flex-wrap gap-1.5">
      {props.anchors.map((anchor) => {
        if (anchor.kind === "pr_diff") {
          const baseName = anchor.file_path.split("/").pop() || anchor.file_path;
          const rangeLabel = formatPrDiffRange(anchor);
          return (
            <View class="max-w-full flex-row items-center rounded-md border border-[#344463] bg-[#171b25]">
              <Button
                accessibilityLabel={`Open PR diff selection ${anchor.file_path} ${rangeLabel}`}
                class="min-w-0 max-w-[330px] shrink flex-row items-center gap-1 px-1.5 py-0.5 hover:bg-[#242c3e]"
                onPress={() => props.onOpen(anchor)}
              >
                <Icon name="code" size={11} color="#9bb8f5" />
                <Text class="min-w-0 shrink line-clamp-1 font-mono text-[10px] text-[#9bb8f5]">{baseName}</Text>
                <Text class="shrink-0 font-mono text-[10px] text-[#9bb8f5]">{rangeLabel}</Text>
                {!props.onRemove && !!anchor.quote && (
                  <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] text-[#cdd6ea]">{anchor.quote}</Text>
                )}
              </Button>
              {props.onRemove && (
                <IconButton label="Remove PR diff selection" icon="close" size={11} class="h-[18px] w-[18px] shrink-0" onPress={() => props.onRemove?.(anchor)} />
              )}
            </View>
          );
        }
        if (anchor.kind === "file_attachment") {
          const isImage = (anchor.mime_type ?? "").startsWith("image/")
            || /\.(png|jpe?g|gif|webp|bmp|svg|heic)$/i.test(anchor.name);
          const isClipboardImage = isImage && /^clipboard-/i.test(anchor.name);
          const displayName = isClipboardImage ? "Clipboard image" : anchor.name;
          return (
            <View class="max-w-full flex-row items-center rounded-md border border-[#32463d] bg-[#14201b]">
              <Button
                accessibilityLabel={`Attached ${isImage ? "image" : "file"} ${anchor.name}`}
                tooltip={isClipboardImage ? (
                  <Tooltip delay={250} class="rounded-md border border-[#353741] bg-[#1c1e26] px-2 py-1">
                    <Text class="font-mono text-[10.5px] text-[#d8dce8]">{anchor.name}</Text>
                  </Tooltip>
                ) : undefined}
                class="min-w-0 max-w-[260px] shrink flex-row items-center gap-1.5 px-2 py-0.5 hover:bg-[#1c2e27]"
                onPress={() => isImage ? preview.set(anchor) : props.onOpen(anchor)}
              >
                <Icon name={isImage ? "eye" : "file"} size={11} color="#7ed4ad" />
                <Text class={`min-w-0 shrink line-clamp-1 text-[#c7eedc] ${isClipboardImage ? "text-[11px] font-medium" : "font-mono text-[10.5px]"}`}>{displayName}</Text>
              </Button>
              {props.onRemove && (
                <IconButton label={`Remove attachment ${anchor.name}`} icon="close" size={11} class="h-[18px] w-[18px] shrink-0" onPress={() => props.onRemove?.(anchor)} />
              )}
            </View>
          );
        }
        return (
          <View class="max-w-full flex-row items-center rounded-md border border-[#282831] bg-[#121217]">
            <Button
              accessibilityLabel={`Open artifact selection, revision ${anchor.rev}`}
              class="min-w-0 max-w-[300px] flex-row items-center gap-1.5 px-2 py-1 hover:bg-[#1b202d]"
              onPress={() => props.onOpen(anchor)}
            >
              <Icon name="layers" size={12} color="#86aff3" />
              <Text class="shrink-0 font-mono text-[10px] text-[#b1c5f5]">r{anchor.rev}</Text>
              <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] text-[#e0e6f6]">{anchor.selection.quote}</Text>
            </Button>
            {props.onRemove && (
              <IconButton label="Remove artifact selection" icon="close" size={11} onPress={() => props.onRemove?.(anchor)} />
            )}
          </View>
        );
      })}
      {preview() && <ImagePreview src={preview()!.path} alt={preview()!.name} onClose={() => preview.set(undefined)} />}
    </View>
  );
}
