import { Text, View } from "nsh";
import { Button } from "nsh/base";
import type { ArtifactAnchor } from "./artifactAnchors";
import { Icon, IconButton } from "./workspaceUI";

export function ArtifactAttachmentChips(props: {
  anchors: ArtifactAnchor[];
  onOpen: (anchor: ArtifactAnchor) => void;
  onRemove?: (anchor: ArtifactAnchor) => void;
}) {
  return (
    <View class="flex-row flex-wrap gap-1.5">
      {props.anchors.map((anchor) => (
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
      ))}
    </View>
  );
}
