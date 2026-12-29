import { sidebarRowBase, sidebarRowTone } from "../SidebarConversationRow";
import { token, Scroll, View } from "nsh";
import { Text } from "../fontScale";
import { Button } from "../../ui";
import type { ArtifactSummaryDto } from "devcroft/native";
import { artifactFormat } from "../ArtifactView";
import { formatRelativeTime } from "../hostUtils";
import { isPaneFocused } from "../navigation/paneRegistry";
import { Icon, toolbarButtonClass } from "../workspaceUI";
import type { WorkspaceController } from "./workspaceController";

export function createArtifactsSidebar(controller: WorkspaceController) {
  const {
    artifactFilter, workspaceArtifacts, filteredSidebarArtifacts, artifactCursorId, openArtifact,
    sidebarOverride, artifactListError, artifactVersion, selectedArtifact, effectiveArtifactCursorId,
    bindMapRef, artifactRowRefs, activeArtifacts,
  } = controller;

  const renderArtifactsSidebar = (docked: boolean) => (
    <View ref={(node) => { controller.sidebarScrollClipRef = node; }} class="min-h-0 flex-1">
      {artifactFilter() !== "all" && (
        <Button embedded accessibilityLabel="Clear artifact filter" class="mx-2 h-6 flex-row items-center gap-2 rounded-md bg-dev-link/10 px-2"
          onPress={() => artifactFilter.set("all")}>
          <Text class="flex-1 text-[11px] text-dev-link">Filtered · {artifactFormat(artifactFilter())}</Text>
          <Icon name="close" size={10} color={token("dev-link")} />
        </Button>
      )}
      <Scroll class="min-h-0 flex-1" scrollbar={false} contentClass="gap-0.5 px-1 pt-2 pb-14">
        {() => {
          const list = workspaceArtifacts();
          const entries = filteredSidebarArtifacts();
          const today = new Date();
          today.setHours(0, 0, 0, 0);
          const week = new Date(today.getTime());
          week.setDate(week.getDate() - 7);
          const group = (ms: number) => ms >= today.getTime() ? "Today" : ms >= week.getTime() ? "Previous 7 days" : "Older";
          const projectPrefix = (title: string) => title.includes(" · ") ? title.split(" · ", 1)[0] : "";
          const prefixes = new Map<string, number>();
          for (const { title } of entries) {
            const prefix = projectPrefix(title);
            if (prefix) prefixes.set(prefix, (prefixes.get(prefix) ?? 0) + 1);
          }
          const selectArtifact = (artifact: ArtifactSummaryDto) => {
            artifactCursorId.set(artifact.artifactId);
            openArtifact(list!.workspaceId, artifact.artifactId, artifact.latestRev);
            if (!docked) sidebarOverride.set(false);
          };
          return (
            <>
              {!!artifactListError() && (
                <View class="gap-2 p-2.5">
                  <Text role="alert" class="text-[12px] text-dev-error-label">Could not load artifacts. {artifactListError()}</Text>
                  <Button accessibilityLabel="Retry" embedded class={toolbarButtonClass} onPress={() => artifactVersion.update((n) => n + 1)}>
                    <Text class="text-[11px] text-dev-body">Retry</Text>
                  </Button>
                </View>
              )}
              {entries.map((artifact, index) => {
                const section = group(artifact.updatedAtMs);
                const showSection = entries.length > 7 && (!index || group(entries[index - 1].updatedAtMs) !== section);
                const prefix = projectPrefix(artifact.title);
                const muted = (prefixes.get(prefix) ?? 0) > 1;
                const selected = () => selectedArtifact()?.artifactId === artifact.artifactId;
                const cursor = () => isPaneFocused("sidebar") && effectiveArtifactCursorId() === artifact.artifactId && !selected();
                return (
                  <>
                    {showSection && <Text class="px-3 pb-1 pt-2 text-[11px] font-semibold text-dev-caption">{section}</Text>}
                    <Button embedded
                      ref={bindMapRef(artifactRowRefs, artifact.artifactId)}
                      accessibilityLabel={artifact.title}
                      class={`${sidebarRowBase} min-h-8 flex-row items-center gap-2 ${sidebarRowTone(selected(), cursor())}`}
                      selected={selected()}
                      onPress={() => selectArtifact(artifact)}
                    >
                      <Icon name={artifact.mimeType === "text/markdown" ? "fileCode" : "code"} size={13}
                        color={artifact.mimeType === "text/markdown" ? token("dev-positive") : token("dev-link")} />
                      <Text class="min-w-0 flex-1 line-clamp-2 text-[12.5px] text-dev-body">
                        {muted && <Text class="text-dev-caption">{prefix} · </Text>}{muted ? artifact.title.slice(prefix.length + 3) : artifact.title}
                      </Text>
                      <Text class="font-mono text-[10.5px] text-dev-caption">{formatRelativeTime(artifact.updatedAtMs)}</Text>
                    </Button>
                  </>
                );
              })}
              {!entries.length && !artifactListError() && (
                <Text class="px-2.5 py-3 text-[12px] text-dev-caption">
                  {!list ? "Loading artifacts…" : activeArtifacts().length ? "No matching artifacts" : "No artifacts in this workspace"}
                </Text>
              )}
            </>
          );
        }}
      </Scroll>
    </View>
  );

  return {
    renderArtifactsSidebar,
  };
}
