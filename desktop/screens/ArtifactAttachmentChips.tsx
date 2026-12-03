import { Text, View } from "nsh";
import { Button } from "nsh/base";
import { formatPrDiffRange, type MessageAnchor } from "./artifactAnchors";
import { Icon, IconButton } from "./workspaceUI";

export function ArtifactAttachmentChips(props: {
  anchors: MessageAnchor[];
  onOpen: (anchor: MessageAnchor) => void;
  onRemove?: (anchor: MessageAnchor) => void;
}) {
  return (
    <View class="flex-row flex-wrap gap-1.5">
      {props.anchors.map((anchor) => {
        if (anchor.kind === "pr_diff") {
          const baseName = anchor.file_path.split("/").pop() || anchor.file_path;
          const rangeLabel = formatPrDiffRange(anchor);
          return (
            <View class="max-w-full flex-row items-center rounded-lg border border-[#344956] bg-[#16232b]">
              <Button
                accessibilityLabel={`Open PR diff selection ${anchor.file_path} ${rangeLabel}`}
                class="min-w-0 max-w-[320px] flex-row items-center gap-1.5 px-2 py-1 hover:bg-[#1f323d]"
                onPress={() => props.onOpen(anchor)}
              >
                <Icon name="branch" size={11} color="#68c2a3" />
                <Text class="shrink-0 font-mono text-[10px] text-[#8ad9bc]">{baseName} {rangeLabel}</Text>
                {!!anchor.quote && (
                  <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] text-[#d6ebe3]">{anchor.quote}</Text>
                )}
              </Button>
              {props.onRemove && (
                <IconButton label="Remove PR diff selection" icon="close" size={11} onPress={() => props.onRemove?.(anchor)} />
              )}
            </View>
          );
        }
        return (
          <View class="max-w-full flex-row items-center rounded-lg border border-[#343c56] bg-[#1b2130]">
            <Button
              accessibilityLabel={`Open artifact selection, revision ${anchor.rev}`}
              class="min-w-0 max-w-[300px] flex-row items-center gap-1.5 px-2 py-1 hover:bg-[#29334b]"
              onPress={() => props.onOpen(anchor)}
            >
              <Icon name="file" size={12} color="#9bb3f1" />
              <Text class="shrink-0 font-mono text-[10px] text-[#b1c5f5]">r{anchor.rev}</Text>
              <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] text-[#e0e6f6]">{anchor.selection.quote}</Text>
            </Button>
            {props.onRemove && (
              <IconButton label="Remove artifact selection" icon="close" size={11} onPress={() => props.onRemove?.(anchor)} />
            )}
          </View>
        );
      })}
    </View>
  );
}
