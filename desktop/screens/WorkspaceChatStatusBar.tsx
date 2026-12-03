import { View, computed } from "nsh";
import { Text } from "./fontScale";
import type { WorkspaceChatDriftResultDto } from "devcroft-next/native";
import { shortSha } from "./hostUtils";
import { Icon } from "./workspaceUI";

export function WorkspaceChatStatusBar(props: { drift: WorkspaceChatDriftResultDto | null }) {
  const repos = () => props.drift?.repos ?? [];
  const driftedRepos = computed(() => repos().filter((repo) => repo.headMoved || repo.hasUncommittedChanges));

  return (
    <View
      accessibilityLabel="Workspace chat status bar"
      class={`shrink-0 border-b px-4 py-2 ${driftedRepos().length
        ? "border-[#63481c] bg-[#21180c]"
        : "border-[#22222a] bg-[#101014]"}`}
    >
      {driftedRepos().length ? (
        <View class="min-w-0 flex-row items-center gap-2">
          <Icon name="alert" size={13} color="#f0b649" />
          <Text class="min-w-0 flex-1 text-[11.5px] text-[#f2cf88]">
            {driftedRepos().map((repo) => repo.summary || `${repo.repoName} drifted`).join(" · ")}
          </Text>
        </View>
      ) : (
        <View class="min-w-0 flex-row flex-wrap items-center gap-1.5">
          <Icon name="branch" size={11} color="#7aa2f7" />
          <Text class="text-[11px] text-[#8d8d9c]">Workspace exploration (read-only)</Text>
          {repos().slice(0, 4).map((repo) => (
            <Text class="rounded border border-[#282832] bg-[#15151b] px-1.5 py-0.5 font-mono text-[10px] text-[#b4b4c2]">
              {repo.repoName}@{repo.liveRefName || shortSha(repo.liveOid)}
            </Text>
          ))}
        </View>
      )}
    </View>
  );
}
