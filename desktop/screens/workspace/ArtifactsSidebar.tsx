import { token, Scroll, View, signal, computed } from "nsh";
import { ContentHost } from "devcroft/native";
import { Text, Input } from "../fontScale";
import { Button, SidebarRow, Checkbox, Choice, MenuButton, IconButton } from "../../ui";
import { artifactFormat } from "../ArtifactView";
import { formatRelativeTime } from "../hostUtils";
import { isPaneFocused } from "../navigation/paneRegistry";
import { Icon, toolbarButtonClass } from "../workspaceUI";
import { topicLabel } from "./artifactTopics";
import type { WorkspaceController } from "./workspaceController";

type TopicEdit = { action: "Move" | "Rename" | "Merge" | "Delete"; source: string; workspaceId: string };

export function createArtifactsSidebar(controller: WorkspaceController) {
  const {
    artifactFilter, workspaceArtifacts, artifactTopics, artifactCursorId, openArtifact,
    sidebarOverride, artifactListError, artifactVersion, selectedArtifact, effectiveArtifactCursorId,
    bindMapRef, artifactRowRefs, activeArtifacts, artifactWorkspaceId,
  } = controller;

  const renderArtifactsSidebar = (docked: boolean) => {
    const edit = signal<TopicEdit | null>(null);
    const current = computed(() => edit()?.workspaceId === artifactWorkspaceId() ? edit() : null);
    const selected = signal<string[]>([]);
    const destination = signal("");
    const name = signal("");
    const busy = signal(false);
    const error = signal("");
    const choices = computed(() => artifactTopics.groups().flatMap(([topic]) =>
      topic && topic !== current()?.source ? [{ id: `topic:${topic}`, label: topic }] : []));
    const begin = (action: TopicEdit["action"], source: string, ids: string[] = []) => {
      edit.set({ action, source, workspaceId: artifactWorkspaceId() });
      selected.set(ids);
      error.set("");
      name.set(action === "Rename" ? source : "");
      destination.set(action === "Merge" ? choices()[0]?.id ?? "" : "new");
    };
    const save = async () => {
      const op = current();
      if (!op || busy()) return;
      const topic = op.action === "Delete" ? "" : destination() === "new" ? name().trim() : destination().slice(6);
      busy.set(true);
      error.set("");
      try {
        const canonical = await ContentHost.changeArtifactTopic({
          workspaceId: op.workspaceId, sourceTopic: op.source, artifactIds: selected(), topic, merge: op.action === "Merge",
        });
        if (current() !== op) return;
        artifactTopics.setExpanded(canonical, true);
        artifactCursorId.set(`topic:${canonical}`);
        artifactVersion.update(n => n + 1);
        edit.set(null);
      } catch (failure) {
        if (current() === op) error.set(String(failure));
      } finally {
        busy.set(false);
      }
    };

    const editor = (op: TopicEdit) => (
      <View class="mx-2 mb-2 gap-2 rounded-lg border border-dev-outline bg-dev-panel p-2">
        <Text class="text-xs font-semibold text-dev-body">
          {op.action === "Move" ? `Move artifacts · ${selected().length} selected` : `${op.action} “${op.source}”`}
        </Text>
        {op.action === "Delete" && <Text class="text-xs text-dev-caption">All artifacts in this topic will move to Uncategorized. Their history will be kept.</Text>}
        {op.action === "Merge" && <Text class="text-xs text-dev-caption">Move all artifacts in this topic into the selected topic.</Text>}
        {(op.action === "Move" || op.action === "Merge") && (
          <Choice label="Destination topic" disabled={busy()} value={destination()} onChange={destination.set}
            items={op.action === "Move" ? [{ id: "new", label: "New topic…" }, ...choices(), { id: "topic:", label: "Uncategorized" }] : choices()}>
            <Text class="min-w-0 flex-1 line-clamp-1 text-xs text-dev-body">{destination() === "new" ? "New topic…" : topicLabel(destination().slice(6))}</Text>
            <Icon name="chevron" size={10} />
          </Choice>
        )}
        {destination() === "new" && op.action !== "Delete" && (
          <Input accessibilityLabel="Topic name" placeholder="Topic name" value={name()} onChange={({ value }) => name.set(value)}
            class="h-8 rounded-md border border-dev-outline bg-dev-field px-2 text-xs text-dev-body placeholder:text-dev-caption" />
        )}
        {!!error() && <Text role="alert" class="text-xs text-dev-error-label">{error()}</Text>}
        <View class="flex-row justify-end gap-2">
          <Button size="sm" variant="ghost" disabled={busy()} onPress={() => edit.set(null)}>Cancel</Button>
          <Button size="sm" variant={op.action === "Delete" ? "danger" : "primary"} accessibilityLabel={`Confirm ${op.action.toLowerCase()} topic`}
            disabled={busy() || (op.action === "Move" && !selected().length) || (op.action === "Merge" && !destination())
              || (op.action !== "Delete" && destination() === "new" && !name().trim())}
            onPress={() => void save()}>{op.action}</Button>
        </View>
      </View>
    );

    return (
      <View ref={(node) => { controller.sidebarScrollClipRef = node; }} class="min-h-0 flex-1">
        {artifactFilter() !== "all" && (
          <Button embedded accessibilityLabel="Clear artifact filter" class="mx-2 h-6 flex-row items-center gap-2 rounded-md bg-dev-link/10 px-2"
            onPress={() => artifactFilter.set("all")}>
            <Text class="flex-1 text-xs text-dev-link">Filtered · {artifactFormat(artifactFilter())}</Text>
            <Icon name="close" size={10} color={token("dev-link")} />
          </Button>
        )}
        {() => {
          const op = current();
          return op ? editor(op) : null;
        }}
        <Scroll fadingEdgeLength={12} class="min-h-0 flex-1" scrollbar={false} contentClass="gap-0.5 px-1 pt-2 pb-14">
          {!!artifactListError() && (
            <View class="gap-2 p-2">
              <Text role="alert" class="text-xs text-dev-error-label">Could not load artifacts. {artifactListError()}</Text>
              <Button accessibilityLabel="Retry" embedded class={toolbarButtonClass} onPress={() => artifactVersion.update(n => n + 1)}>
                <Text class="text-xs text-dev-body">Retry</Text>
              </Button>
            </View>
          )}
          {artifactTopics.rows().map(row => {
            const cursor = () => isPaneFocused("sidebar") && effectiveArtifactCursorId() === row.key;
            const artifact = row.artifact;
            if (!artifact) {
              const title = topicLabel(row.topic);
              return (
                <View class="flex-row items-center gap-1">
                  <SidebarRow ref={bindMapRef(artifactRowRefs, row.key)} cursor={cursor()} class="flex-1 items-center"
                    accessibilityLabel={`${row.expanded ? "Collapse" : "Expand"} topic ${title}`}
                    disabled={artifactTopics.filtering()}
                    onPress={() => { artifactCursorId.set(row.key); artifactTopics.setExpanded(row.topic, !row.expanded); }}>
                    {!artifactTopics.filtering() && <Icon name={row.expanded ? "chevron" : "chevronRight"} size={11} color={token("dev-caption")} />}
                    <Text class="min-w-0 flex-1 line-clamp-1 text-xs font-semibold text-dev-body">{title}</Text>
                    <Text class="font-mono text-xs text-dev-caption">{row.count}</Text>
                  </SidebarRow>
                  {!current() && <MenuButton accessibilityLabel={`Actions for ${title}`} class={toolbarButtonClass}
                    items={[
                      { id: "move", label: "Move artifacts…" },
                      ...(row.topic ? [
                        { id: "rename", label: "Rename topic…" },
                        ...(artifactTopics.groups().some(([t]) => !!t && t !== row.topic) ? [{ id: "merge", label: "Merge into…" }] : []),
                        { id: "delete", label: "Delete topic…" },
                      ] : []),
                    ]}
                    onSelect={({ id }) => {
                      if (id === "move") {
                        artifactTopics.setExpanded(row.topic, true);
                        begin("Move", "", artifactTopics.rows().filter(r => r.topic === row.topic && r.artifact).map(r => r.key));
                      } else begin(id === "rename" ? "Rename" : id === "merge" ? "Merge" : "Delete", row.topic);
                    }}>
                    <Icon name="more" size={13} color={token("dev-caption")} />
                  </MenuButton>}
                </View>
              );
            }
            const active = () => selectedArtifact()?.artifactId === row.key;
            return (
              <View class="flex-row items-center pl-4">
                {current()?.action === "Move" && <Checkbox accessibilityLabel={`Select ${artifact.title}`} checked={selected().includes(row.key)} disabled={busy()}
                  onChange={({ checked }) => selected.update(ids => checked ? [...ids, row.key] : ids.filter(id => id !== row.key))} />}
                <SidebarRow ref={bindMapRef(artifactRowRefs, row.key)} accessibilityLabel={artifact.title}
                  cursor={cursor() && !active()} class="flex-1 items-center" selected={active()}
                  onPress={() => {
                    artifactCursorId.set(row.key);
                    openArtifact(artifactWorkspaceId(), row.key, artifact.latestRev);
                    if (!docked) sidebarOverride.set(false);
                  }}>
                  <Icon name={artifact.mimeType.startsWith("image/") ? "image" : artifact.mimeType === "text/markdown" ? "fileCode" : "code"} size={13}
                    color={artifact.mimeType === "text/markdown" ? token("dev-positive") : token("dev-link")} />
                  <Text class="min-w-0 flex-1 line-clamp-2 text-(length:--text-ui) text-dev-body">{artifact.title}</Text>
                  <Text class="font-mono text-(length:--text-meta) text-dev-caption">{formatRelativeTime(artifact.updatedAtMs)}</Text>
                </SidebarRow>
                {!current() && <IconButton size="xs" label={`Move ${artifact.title} to topic`} icon="folder" iconSize={12} color={token("dev-caption")}
                  onPress={() => begin("Move", "", [row.key])} />}
              </View>
            );
          })}
          {!artifactTopics.rows().length && !artifactListError() && (
            <Text class="px-2 py-3 text-xs text-dev-caption">
              {!workspaceArtifacts() ? "Loading artifacts…" : activeArtifacts().length ? "No matching artifacts" : "No artifacts in this workspace"}
            </Text>
          )}
        </Scroll>
      </View>
    );
  };
  return { renderArtifactsSidebar };
}
