import { token } from "nsh";
import { Button, Tooltip } from "../../ui";
import { Text } from "../fontScale";
import { Icon } from "../workspaceUI";
import type { Mention } from "./mentions";

export function MentionChip(props: {
  mention: Mention;
  onOpenArtifact?: (id: string, rev: number) => void;
  onOpenFile?: (path: string) => void;
  onOpenWiki?: (slug: string) => void;
}) {
  const detail = () => {
    const m = props.mention;
    return m.kind === "artifact" ? `${m.title} · r${m.rev}` : m.kind === "file" ? m.path : m.slug;
  };
  const open = () => {
    const m = props.mention;
    if (m.kind === "artifact") props.onOpenArtifact?.(m.id, m.rev);
    else if (m.kind === "file") props.onOpenFile?.(m.path);
    else props.onOpenWiki?.(m.slug);
  };
  return (
    <Button embedded accessibilityLabel={`Open ${props.mention.kind} ${detail()}`} onPress={open}
      tooltip={<Tooltip class="max-w-80"><Text class="text-xs text-foreground">{detail()}</Text></Tooltip>}
      class="self-start align-middle max-w-56 flex-row items-center gap-1 rounded-md bg-dev-link/12 px-1.5 py-0.5 hover:bg-dev-link/20 active:bg-dev-link/25 focus-visible:outline-2 focus-visible:outline-ring">
      <Icon name={props.mention.kind === "artifact" ? "layers" : props.mention.kind === "file" ? "file" : "book"} size={12} color={token("dev-link")} />
      <Text class="min-w-0 shrink line-clamp-1 text-(length:--text-ui) font-medium leading-4 text-dev-link">{props.mention.title}</Text>
    </Button>
  );
}
