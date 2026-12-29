import { Canvas, View, signal, token } from "nsh";
import { Collapsible } from "nsh/base";
import { Button } from "../../ui";
import type { JSX } from "nsh/jsx-runtime";
import type { TaskDetailDto, TaskSummaryDto } from "devcroft/native";
import { Text } from "../fontScale";
import { taskStateToLabel } from "../hostUtils";
import { messageMarkdownClasses } from "../RichMessage";
import { Icon, headerPillButtonClass, inspectorCardClass } from "../workspaceUI";

export const statuses = [
  { id: "in_progress", label: "In Progress" },
  { id: "todo", label: "To Do" },
  { id: "done", label: "Done" },
];

export const statusFilters = [{ id: "all", label: "All" }, ...statuses, { id: "archived", label: "Archived" }];

export const labelClass = "text-[12px] font-medium text-dev-body";

export const mutedClass = "text-[11px] text-dev-muted";

export const fieldClass = "min-w-0 rounded-lg border border-dev-outline bg-dev-panel px-2.5 text-[12px] text-dev-foreground placeholder:text-dev-caption";

export const criteriaHeading = "mt-3 text-[13px] font-medium leading-[19px] text-dev-secondary";

export const taskMarkdown = {
  ...messageMarkdownClasses,
  root: "gap-3 text-[14px]",
  heading2: criteriaHeading,
  heading3: criteriaHeading,
  heading4: criteriaHeading,
  codeBlockCode: "font-mono text-[12px] leading-[20px]",
  paragraph: "m-0 text-[14px] leading-[23px] text-dev-body",
  code: "rounded border border-dev-outline bg-dev-panel font-mono text-[12px] text-dev-body",
};

export const pill = `${headerPillButtonClass} disabled:opacity-45`;

export const cardClass = "group min-w-0 flex-row items-center gap-1 rounded-md hover:bg-dev-hover";

export const rowMeta = "line-clamp-1 font-mono text-[10px] text-dev-muted";

export const unlinkClass = "h-5 w-5 opacity-0 group-hover:opacity-100 group-focus-within:opacity-100";

export const rowLabel = (task: Pick<TaskSummaryDto, "taskNumber" | "title">) => `#${task.taskNumber} ${task.title}`;

export function taskImplementationPrompt(
  taskNumber: number,
  options?: { isSubtask?: boolean; parentTaskNumber?: number; inProgress?: boolean },
): string {
  const verb = options?.inProgress ? "Continue implementing" : "Implement";
  if (options?.parentTaskNumber) {
    return `${verb} subtask #${taskNumber} of task #${options.parentTaskNumber}. Verify the changes. Create a PR once finished.`;
  }
  if (options?.isSubtask) {
    return `${verb} subtask #${taskNumber}. Verify the changes. Create a PR once finished.`;
  }
  return `${verb} task #${taskNumber}. Verify the changes. Create a PR once finished.`;
}

export function TaskProgress(props: { task: TaskSummaryDto }) {
  const progress = () => props.task.progress;
  const done = () => progress().subtaskDone + progress().checklistDone;
  const total = () => progress().subtaskTotal + progress().checklistTotal;
  return (
    <View class="h-3.5 w-3.5 shrink-0" accessibilityLabel={total() ? `Progress ${done()}/${total()}` : taskStateToLabel(props.task.status)}>
      {props.task.status === "done" ? <Icon name="checkCircle" size={14} color={token("dev-positive")} /> : (
        <Canvas style={{ width: 14, height: 14 }} draw={(ctx) => {
          const active = props.task.status === "in_progress";
          ctx.lineWidth = 1.6;
          ctx.lineCap = "round";
          ctx.strokeStyle = active ? token("dev-link") : token("dev-subtle");
          ctx.beginPath();
          ctx.arc(7, 7, 5.5, 0, 2 * Math.PI);
          ctx.stroke();
          if (total() && done()) {
            ctx.strokeStyle = active ? token("dev-link") : token("dev-muted");
            ctx.beginPath();
            ctx.arc(7, 7, 5.5, -Math.PI / 2, (2 * done() / total() - 0.5) * Math.PI);
            ctx.stroke();
          }
        }} />
      )}
    </View>
  );
}

export function subtaskCount(task: TaskDetailDto) {
  return `${task.subtasks.filter((subtask) => subtask.status === "done").length}/${task.subtasks.length}`;
}

export function TaskSection(props: { title: string; count: number; action?: JSX.Element; children?: JSX.Element }) {
  const open = signal(true);
  return () => props.count > 0 && (
    <Collapsible open={open()} class={inspectorCardClass}
      content={<View class="gap-0.5 border-t border-dev-divider py-1">{props.children}</View>}>
      <View class="min-h-6 flex-row items-center gap-1">
        <Button embedded accessibilityLabel={`Task inspector ${props.title}`} accessibilityState={{ expanded: open() }}
          class="min-w-0 flex-1 h-6 flex-row items-center gap-1.5 rounded-md px-1 hover:bg-dev-hover"
          onPress={() => open.set(!open())}>
          <Icon name={open() ? "chevron" : "right"} size={10} color={token("dev-caption")} />
          <Text class="text-[10.5px] font-medium tracking-[0.5px] text-dev-caption">{props.title}</Text>
          <Text class="font-mono text-[10.5px] text-dev-caption">{props.count}</Text>
        </Button>
        {props.action}
      </View>
    </Collapsible>
  );
}

export function createTaskTabState() {
  return {
    tasks: signal<TaskSummaryDto[]>([]),
    detail: signal<TaskDetailDto | null>(null),
    loading: signal(true),
    search: signal(""),
    filtersOpen: signal(false),
    collapsed: signal(new Set<string>()),
    status: signal("all"),
    comment: signal(""),
    draftTaskId: "",
    titleDraft: signal<string | null>(null),
    descriptionDraft: signal<string | null>(null),
    expansion: signal<Record<string, boolean>>({}),
    drafts: signal<Record<string, { title: string; description: string }>>({}),
  };
}
