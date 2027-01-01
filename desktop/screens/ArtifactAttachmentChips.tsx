import { token, View } from "nsh";
import { Text } from "./fontScale";
import { Button } from "../ui";
import { formatPrDiffRange, isVisual, type MessageAnchor } from "./artifactAnchors";
import { Icon, IconButton } from "./workspaceUI";

export function ArtifactAttachmentChips(props: {
  anchors: MessageAnchor[];
  onOpen: (anchor: MessageAnchor) => void;
  onRemove?: (anchor: MessageAnchor) => void;
}) {
  return (
    <View class="flex-row flex-wrap gap-1.5">
      {props.anchors.map((anchor) => {
        if (anchor.kind === "media") return null;
        if (anchor.kind === "pr_diff") {
          const baseName = anchor.file_path.split("/").pop() || anchor.file_path;
          const rangeLabel = formatPrDiffRange(anchor);
          return (
            <View class="max-w-full flex-row items-center rounded-md border border-dev-link/35 bg-dev-card">
              <Button embedded
                accessibilityLabel={`Open PR diff selection ${anchor.file_path} ${rangeLabel}`}
                class="min-w-0 max-w-[330px] shrink flex-row items-center gap-1 px-1.5 py-0.5 hover:bg-dev-link/16"
                onPress={() => props.onOpen(anchor)}
              >
                <Icon name="code" size={11} color={token("dev-link")} />
                <Text class="min-w-0 shrink line-clamp-1 font-mono text-(length:--text-meta) text-dev-link">{baseName}</Text>
                <Text class="shrink-0 font-mono text-(length:--text-meta) text-dev-link">{rangeLabel}</Text>
                {!props.onRemove && !!anchor.quote && (
                  <Text class="min-w-0 flex-1 line-clamp-1 text-xs text-dev-link">{anchor.quote}</Text>
                )}
              </Button>
              {props.onRemove && (
                <IconButton label="Remove PR diff selection" icon="close" iconSize={11} class="h-[18px] w-[18px] shrink-0" onPress={() => props.onRemove?.(anchor)} />
              )}
            </View>
          );
        }
        if (anchor.kind === "file_attachment") {
          if (isVisual(anchor)) return null;
          return (
            <View class="max-w-full flex-row items-center rounded-md border border-dev-divider bg-dev-panel">
              <Button embedded accessibilityLabel={`Attached file ${anchor.name}`}
                class="min-w-0 shrink flex-row items-center gap-2 px-2 py-1 hover:bg-dev-row-hover"
                onPress={() => props.onOpen(anchor)}>
                <Icon name="file" size={11} color={token("dev-muted")} />
                <Text class="min-w-0 shrink line-clamp-1 font-mono text-(length:--text-meta) text-dev-body">{anchor.name}</Text>
              </Button>
              {props.onRemove && (
                <IconButton label={`Remove attachment ${anchor.name}`} icon="close" iconSize={11} class="h-[18px] w-[18px] shrink-0" onPress={() => props.onRemove?.(anchor)} />
              )}
            </View>
          );
        }
        return (
          <View class="max-w-full flex-row items-center rounded-md border border-dev-divider bg-dev-panel">
            <Button embedded
              accessibilityLabel={`Open artifact selection, revision ${anchor.rev}`}
              class="min-w-0 max-w-[300px] flex-row items-center gap-1.5 px-2 py-1 hover:bg-dev-link/16"
              onPress={() => props.onOpen(anchor)}
            >
              <Icon name="layers" size={12} color={token("dev-link")} />
              <Text class="shrink-0 font-mono text-(length:--text-meta) text-dev-link">r{anchor.rev}</Text>
              <Text class="min-w-0 flex-1 line-clamp-1 text-xs text-dev-body">{anchor.selection.quote}</Text>
            </Button>
            {props.onRemove && (
              <IconButton label="Remove artifact selection" icon="close" iconSize={11} onPress={() => props.onRemove?.(anchor)} />
            )}
          </View>
        );
      })}
    </View>
  );
}
