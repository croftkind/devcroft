import { View, effect, signal } from "nsh";
import { MenuButton } from "nsh/base";
import { TaskHost, type TaskSummaryDto } from "devcroft-next/native";
import { Text } from "./fontScale";
import { nextCommandId } from "./hostUtils";
import { Icon, toolbarButtonClass } from "./workspaceUI";

export function TaskLinkMenu(props: {
  workspaceId: string;
  entityId: string;
  kind: "artifact" | "pull request";
  linkedTaskIds?: readonly string[];
  onLinked?: (taskId: string) => void;
}) {
  const choices = signal<TaskSummaryDto[]>([]);
  const linkedHere = signal<string[]>([]);
  const busy = signal(false);
  const message = signal("");
  const error = signal("");
  const options = () => choices().filter((task) =>
    !props.linkedTaskIds?.includes(task.taskId) && !linkedHere().includes(task.taskId));
  let generation = 0;

  effect(() => {
    const ws = props.workspaceId;
    const id = props.entityId;
    const current = ++generation;
    choices.set([]);
    linkedHere.set([]);
    busy.set(false);
    message.set("");
    error.set("");
    if (ws && id) {
      void TaskHost.list({ workspaceId: ws }).then(
        (tasks) => { if (generation === current) choices.set(tasks); },
        (failure) => { if (generation === current) error.set(String(failure)); },
      );
    }
    return () => { generation++; };
  });

  const link = async (taskId: string) => {
    if (busy()) return;
    const task = options().find((item) => item.taskId === taskId);
    if (!task) return;
    const current = generation;
    const { workspaceId, entityId, kind } = props;
    busy.set(true);
    error.set("");
    message.set("");
    try {
      if (kind === "artifact") {
        await TaskHost.linkArtifact({
          workspaceId,
          taskId,
          artifactId: entityId,
        });
      } else {
        await TaskHost.linkPullRequest({
          workspaceId,
          taskId,
          pullRequestId: entityId,
        });
      }
      if (generation !== current) return;
      linkedHere.update((ids) => [...ids, taskId]);
      message.set(`Linked to task #${task.taskNumber}`);
      props.onLinked?.(taskId);
    } catch (failure) {
      if (generation === current) error.set(String(failure));
    } finally {
      if (generation === current) busy.set(false);
    }
  };

  return (
    <View class="shrink-0 flex-row flex-wrap items-center gap-1.5">
      <MenuButton accessibilityLabel={`Link ${props.kind} to task`} class={toolbarButtonClass}
        disabled={busy() || !options().length}
        items={options().map((task) => ({ id: task.taskId, label: `#${task.taskNumber} ${task.title}` }))}
        onSelect={({ id }) => void link(id)}>
        <Icon name="checkCircle" size={11} color="#9fb8ee" />
        <Text class="text-[11px] text-[#c6d5f2]">Link task</Text>
      </MenuButton>
      {!!message() && <Text class="text-[11px] text-[#9acdb7]">{message()}</Text>}
      {!!error() && <Text role="alert" class="text-[11px] text-dev-error-label">{error()}</Text>}
    </View>
  );
}
