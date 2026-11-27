import { Scroll, Text, View } from "nsh";
import { Button, Collapsible } from "nsh/base";
import type { ConversationSummaryDto, TaskDto, TaskRepoDto } from "devcroft-next/native";
import { shortSha } from "./hostUtils";
import { Icon, IconButton } from "./workspaceUI";

export type TaskInspectorSection = "repositories" | "threads";
export type TaskTool = "diff" | "editor" | "terminal";

const rowText = "min-w-0 flex-1 line-clamp-1 text-[12px] text-[#ececf0]";
const mono = "font-mono text-[10px]";
const card = "min-w-0 rounded-xl border border-[#25252b] bg-[#111114]";
const rowFocus = "focus-visible:border-[#729ce3] hover:bg-[#1c1c22]";

function RepoRow(props: {
  repo: TaskRepoDto;
  onOpenDiff: (repo: TaskRepoDto) => void;
  onOpenEditor: (repo: TaskRepoDto) => void;
}) {
  const locked = () => !!props.repo.writeLockAttemptId;
  const failed = () => props.repo.checkoutPhase === "failed";

  return (
    <View class={`${card} gap-1 px-2.5 py-2`}>
      <View class="min-w-0 flex-row items-center gap-1.5">
        <Icon
          name={failed() ? "alert" : locked() ? "lock" : "folder"}
          color={failed() ? "#f07178" : locked() ? "#eba736" : "#92929f"}
          size={12}
        />
        <Text class={rowText}>{props.repo.repoName}</Text>
        <View class="shrink-0 flex-row items-center gap-1">
          {props.repo.linesAdded > 0 && <Text class={`${mono} text-[#58b78f]`}>+{props.repo.linesAdded}</Text>}
          {props.repo.linesDeleted > 0 && <Text class={`${mono} text-[#e16764]`}>-{props.repo.linesDeleted}</Text>}
        </View>
      </View>

      <View class="ml-4 flex-row flex-wrap items-center gap-1.5">
        {props.repo.branchName ? (
          <Text class={`${mono} text-[#7c7c8a]`}>{props.repo.branchName}</Text>
        ) : null}
        {props.repo.latestCheckpointOid ? (
          <Text class={`${mono} text-[#9584d6]`}>@{shortSha(props.repo.latestCheckpointOid)}</Text>
        ) : null}
      </View>

      {locked() && (
        <Text class={`ml-4 line-clamp-1 ${mono} text-[#e9bd52]`}>
          Write lock · {props.repo.writeLockAttemptId.slice(0, 10)}
        </Text>
      )}
      {failed() && (
        <Text class={`ml-4 line-clamp-2 ${mono} text-[#f09a9e]`}>
          {props.repo.checkoutError || "Checkout failed"}
        </Text>
      )}

      <View class="ml-3.5 mt-0.5 flex-row items-center gap-1">
        <Button
          accessibilityLabel={`Diff: ${props.repo.repoName}`}
          onPress={() => props.onOpenDiff(props.repo)}
          class={`${rowFocus} h-5 justify-center rounded border border-transparent px-1`}
        >
          <Text class="text-[11px] text-[#9292a0]">Diff</Text>
        </Button>
        <Text class="text-[10px] text-[#5c5c69]">·</Text>
        <Button
          accessibilityLabel={`Editor: ${props.repo.repoName}`}
          onPress={() => props.onOpenEditor(props.repo)}
          class={`${rowFocus} h-5 justify-center rounded border border-transparent px-1`}
        >
          <Text class="text-[11px] text-[#9292a0]">Editor</Text>
        </Button>
      </View>
    </View>
  );
}

export function WorkspaceInspector(props: {
  task: TaskDto;
  mainSummary?: ConversationSummaryDto;
  collapsed: ReadonlySet<TaskInspectorSection>;
  overlay: boolean;
  onToggleSection: (section: TaskInspectorSection) => void;
  onOpenRepoDiff: (repo: TaskRepoDto) => void;
  onOpenRepoEditor: (repo: TaskRepoDto) => void;
  onArchiveTask: () => void;
  onDeleteTask: () => void;
  onClose: () => void;
}) {
  const modifiedOrAllRepos = () => {
    const modified = props.task.repos.filter((r) => r.modified || !!r.writeLockAttemptId || r.checkoutPhase === "failed");
    return modified.length > 0 ? modified : props.task.repos;
  };
  const reposOpen = () => !props.collapsed.has("repositories");
  const threadsOpen = () => !props.collapsed.has("threads");

  return (
    <View
      accessibilityLabel="Task inspector"
      class={`w-[296px] shrink-0 px-2.5 py-3 ${props.overlay ? "absolute bottom-0 right-0 top-0 z-10" : "min-h-0"}`}
    >
      <Scroll class="min-h-0 shrink overflow-hidden rounded-xl border border-[#29292f] bg-[#151518]" scrollbar={false}>
        {props.overlay && (
          <View class="items-end px-1 pt-1">
            <IconButton label="Close inspector" icon="close" size={12} onPress={props.onClose} />
          </View>
        )}

        <Collapsible
          open={reposOpen()}
          class="border-b border-[#29292f] px-2 py-1"
          content={
            <View class="gap-1.5 pb-1.5">
              {modifiedOrAllRepos().map((repo) => (
                <RepoRow
                  repo={repo}
                  onOpenDiff={props.onOpenRepoDiff}
                  onOpenEditor={props.onOpenRepoEditor}
                />
              ))}
              {modifiedOrAllRepos().length === 0 && (
                <Text class="px-1.5 py-1.5 text-[11px] text-[#7a7a88]">No repositories in this task.</Text>
              )}
            </View>
          }
        >
          <View
            role="button"
            accessibilityLabel="Repositories"
            accessibilityState={{ expanded: reposOpen() }}
            class={`${rowFocus} h-7 flex-row items-center gap-1 rounded-md border border-transparent px-1`}
            onPress={() => props.onToggleSection("repositories")}
          >
            <Icon name={reposOpen() ? "chevron" : "right"} size={11} color="#818190" />
            <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] uppercase tracking-[0.45px] text-[#8b8b99]">
              Repositories
            </Text>
            <Text class={`${mono} shrink-0 text-[#878794]`}>{props.task.repos.length}</Text>
          </View>
        </Collapsible>

        <Collapsible
          open={threadsOpen()}
          class="border-b border-[#29292f] px-2 py-1"
          content={
            <View class="gap-1.5 pb-1.5">
              <View class={`${card} flex-row items-center gap-2 px-2.5 py-2`}>
                <Icon
                  name={props.mainSummary?.activeAttemptStatus === "running" ? "chip" : "check"}
                  color={props.mainSummary?.activeAttemptStatus === "running" ? "#7aa2f7" : "#44c797"}
                  size={12}
                />
                <View class="min-w-0 flex-1">
                  <Text class={rowText}>Main Thread</Text>
                  <Text class={`${mono} text-[#818190]`}>
                    {props.mainSummary?.activeAttemptStatus && props.mainSummary.activeAttemptStatus !== "unspecified"
                      ? props.mainSummary.activeAttemptStatus
                      : "idle"}
                    {props.mainSummary?.queuedCount ? ` · ${props.mainSummary.queuedCount} queued` : ""}
                  </Text>
                </View>
              </View>
            </View>
          }
        >
          <View
            role="button"
            accessibilityLabel="Threads"
            accessibilityState={{ expanded: threadsOpen() }}
            class={`${rowFocus} h-7 flex-row items-center gap-1 rounded-md border border-transparent px-1`}
            onPress={() => props.onToggleSection("threads")}
          >
            <Icon name={threadsOpen() ? "chevron" : "right"} size={11} color="#818190" />
            <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] uppercase tracking-[0.45px] text-[#8b8b99]">
              Threads
            </Text>
            <Text class={`${mono} shrink-0 text-[#878794]`}>
              {1 + props.task.childConversations.length + props.task.reviewConversations.length}
            </Text>
          </View>
        </Collapsible>

        <View class="flex-row items-center gap-1.5 p-2.5">
          <Button
            accessibilityLabel="Archive task"
            onPress={props.onArchiveTask}
            class="h-7 flex-1 items-center justify-center rounded-md border border-[#2c2c35] bg-[#16161c] hover:bg-[#21212a]"
          >
            <Text class="text-[11px] font-medium text-[#c8c8d4]">Archive</Text>
          </Button>
          <Button
            accessibilityLabel="Delete task"
            onPress={props.onDeleteTask}
            class="h-7 flex-1 items-center justify-center rounded-md border border-[#5a2c30] bg-[#241315] hover:bg-[#351b1e]"
          >
            <Text class="text-[11px] font-medium text-[#f2a8ac]">Delete</Text>
          </Button>
        </View>
      </Scroll>
    </View>
  );
}
