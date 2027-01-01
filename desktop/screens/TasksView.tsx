import { setActivePane } from "./navigation/navigationStore";
import { PaneFocusRing } from "./navigation/PaneFocusRing";
import { CreateTaskDialog } from "./CreateTaskDialog";
import { View } from "nsh";
import { ConfirmationDialog } from "../ui";
import { Text } from "./fontScale";
import { Spinner } from "./workspaceUI";
import { mutedClass, rowLabel } from "./tasks/taskPresentation";
import { createTaskController, type TasksViewProps } from "./tasks/taskController";
import { createTaskSidebar } from "./tasks/TaskSidebar";
import { createTaskInspector } from "./tasks/TaskInspector";
import { createTaskDetail } from "./tasks/TaskDetail";
export { taskImplementationPrompt, createTaskTabState } from "./tasks/taskPresentation";

export function createTasksView(props: TasksViewProps) {
  const controller = createTaskController(props);
  const {
    creating, workspaceId, busy, mutationError, createTask, detailError, displayedTaskId, current,
    confirmDelete, deleteTask,
  } = controller;

  const taskSidebar = createTaskSidebar(controller);
  const { sidebarSlot, NewTaskButton } = taskSidebar;
  const taskInspector = createTaskInspector(controller);
  const { rightPaneSlot } = taskInspector;
  const { centerHeaderSlot, TaskDetail } = createTaskDetail(controller, taskSidebar, taskInspector);

  return { sidebar: sidebarSlot, header: centerHeaderSlot, inspector: rightPaneSlot, render: () => (
    <View accessibilityLabel="Tasks view" class="relative min-h-0 min-w-0 flex-1"
      ref={(node) => { controller.taskPane = node; }} focusable onFocusIn={() => setActivePane("center")}>
      <PaneFocusRing pane="center" />
      {creating() && <CreateTaskDialog workspaceId={workspaceId()} subtask={creating() === "subtask"}
        context={creating() === "subtask" && current() ? rowLabel(current()!.summary) : undefined}
        busy={busy()} error={mutationError()}
        onCancel={() => creating.set(null)} onCreate={createTask} />}
      {!!detailError() && <Text role="alert" class="p-4 text-xs text-dev-error-label">{detailError()}</Text>}
      {displayedTaskId() ? <TaskDetail task={current()!} /> : (
        <View class="flex-1 items-center justify-center gap-2 p-4">
          <NewTaskButton />
          {props.taskId && !detailError() ? <Spinner /> : <Text class={mutedClass}>Select a task or create one.</Text>}
        </View>
      )}
      {confirmDelete() && current() && (
        <ConfirmationDialog label="Delete task confirmation" destructive busy={busy()}
          title={`Delete task #${current()!.summary.taskNumber}?`} action="Delete task"
          onCancel={() => confirmDelete.set(false)} onConfirm={deleteTask}>
          <Text class="text-xs text-dev-muted">This permanently deletes the task and all its subtasks, including their comments and links.</Text>
          {!!mutationError() && <Text role="alert" class="text-xs text-dev-error-label">{mutationError()}</Text>}
        </ConfirmationDialog>
      )}
    </View>
  ) };
}
