import { setActivePane } from "./navigation/navigationStore";
import { PaneFocusRing } from "./navigation/PaneFocusRing";
import { TaskForm } from "./CreateTaskDialog";
import { View } from "nsh";
import { Button, Dialog } from "../ui";
import { Text } from "./fontScale";
import { Spinner, toolbarButtonClass } from "./workspaceUI";
import { mutedClass, labelClass } from "./tasks/taskPresentation";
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
      {creating() && <TaskForm workspaceId={workspaceId()} subtask={creating() === "subtask"} busy={busy()} error={mutationError()}
        onCancel={() => creating.set(null)} onCreate={createTask} />}
      {!!detailError() && <Text role="alert" class="p-4 text-[12px] text-dev-error-label">{detailError()}</Text>}
      {displayedTaskId() ? <TaskDetail task={current()!} /> : (
        <View class="flex-1 items-center justify-center gap-2 p-4">
          <NewTaskButton />
          {props.taskId && !detailError() ? <Spinner /> : <Text class={mutedClass}>Select a task or create one.</Text>}
        </View>
      )}
      {confirmDelete() && current() && (
        <Dialog accessibilityLabel="Delete task confirmation" backdropClass="bg-dev-scrim"
          class="absolute inset-0 items-center justify-center" closeOnBackdropPress={false}
          onOpenChange={({ open }) => { if (!open && !busy()) confirmDelete.set(false); }}>
          <View class="w-[360px] gap-3 rounded-xl border border-dev-outline bg-dev-card p-4">
            <Text class="text-[15px] font-semibold text-dev-foreground">Delete task #{current()!.summary.taskNumber}?</Text>
            <Text class={mutedClass}>This permanently deletes the task and all its subtasks, including their comments and links.</Text>
            {!!mutationError() && <Text role="alert" class="text-[12px] text-dev-error-label">{mutationError()}</Text>}
            <View class="flex-row justify-end gap-2">
              <Button accessibilityLabel="Cancel" embedded class={toolbarButtonClass} disabled={busy()} onPress={() => confirmDelete.set(false)}><Text class={labelClass}>Cancel</Text></Button>
              <Button accessibilityLabel="Delete task" embedded class="h-8 justify-center rounded-lg bg-destructive px-3" disabled={busy()} onPress={deleteTask}>
                <Text class="text-[12px] font-semibold text-destructive-foreground">Delete task</Text>
              </Button>
            </View>
          </View>
        </Dialog>
      )}
    </View>
  ) };
}
