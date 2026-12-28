import { TaskDescriptionEditor, TaskImage } from "./TaskDescription";
import { isPaneFocused, registerPane } from "./navigation/paneRegistry";
import { registerShortcutScope, setActivePane } from "./navigation/navigationStore";
import { PaneFocusRing } from "./navigation/PaneFocusRing";
import { TaskForm } from "./CreateTaskDialog";
import { Canvas, keymap, Scroll, View, batch, cleanup, computed, effect, signal, token, untracked, type InputRef, type ScrollRef, type ViewRef } from "nsh";
import { Button, Checkbox, Collapsible, Dialog, MenuButton } from "nsh/base";
import { Button as UIButton } from "../ui/Button";
import type { JSX } from "nsh/jsx-runtime";
import {
  ContentHost, TaskHost, type ArtifactSummaryDto, type PullRequestDto, type TaskDetailDto, type SubtaskDto,
  type TaskSummaryDto, type TaskUpdateDto, type WorkspaceDto,
} from "devcroft/native";
import { Input, Text, TextView } from "./fontScale";
import { formatRelativeTime, nextCommandId, taskStateToLabel, taskStatusColors } from "./hostUtils";
import { messageMarkdownClasses } from "./RichMessage";
import {
  Icon, IconButton, Spinner, StatusDot,
  glassControlStyle, headerPillButtonClass,
  sidebarIconButtonClass, toolbarButtonClass, inspectorCardClass, inspectorBodyClass, sidebarFilterClass,
  type CenterHeaderSlot, type RightPaneSlot, type SidebarSlot,
} from "./workspaceUI";

const statuses = [
  { id: "in_progress", label: "In Progress" },
  { id: "todo", label: "To Do" },
  { id: "done", label: "Done" },
];
const statusFilters = [{ id: "all", label: "All" }, ...statuses, { id: "archived", label: "Archived" }];
const labelClass = "text-[12px] font-medium text-[#d6d6e2]";
const mutedClass = "text-[11px] text-[#90909f]";
const fieldClass = "min-w-0 rounded-lg border border-[#363641] bg-[#101015] px-2.5 text-[12px] text-[#e9e9f0] placeholder:text-[#757585]";
const criteriaHeading = "mt-3 text-[13px] font-medium leading-[19px] text-[#b7b7c3]";
const taskMarkdown = {
  ...messageMarkdownClasses,
  root: "gap-3 text-[14px]",
  heading2: criteriaHeading,
  heading3: criteriaHeading,
  heading4: criteriaHeading,
  codeBlockCode: "font-mono text-[12px] leading-[20px]",
  paragraph: "m-0 text-[14px] leading-[23px] text-[#d0d0da]",
  code: "rounded border border-[#242429] bg-[#151518] font-mono text-[12px] text-[#e1e1e8]",
};
const pill = `${headerPillButtonClass} disabled:opacity-45`;
const cardClass = "group min-w-0 flex-row items-center gap-1 rounded-md hover:bg-[#1a1a21]";
const rowMeta = "line-clamp-1 font-mono text-[10px] text-[#82828f]";
const unlinkClass = "h-5 w-5 opacity-0 group-hover:opacity-100 group-focus-within:opacity-100";
const rowLabel = (task: Pick<TaskSummaryDto, "taskNumber" | "title">) => `#${task.taskNumber} ${task.title}`;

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

function TaskProgress(props: { task: TaskSummaryDto }) {
  const progress = () => props.task.progress;
  const done = () => progress().subtaskDone + progress().checklistDone;
  const total = () => progress().subtaskTotal + progress().checklistTotal;
  return (
    <View class="h-3.5 w-3.5 shrink-0" accessibilityLabel={total() ? `Progress ${done()}/${total()}` : taskStateToLabel(props.task.status)}>
      {props.task.status === "done" ? <Icon name="checkCircle" size={14} color="#63cd9c" /> : (
        <Canvas style={{ width: 14, height: 14 }} draw={(ctx) => {
          const active = props.task.status === "in_progress";
          ctx.lineWidth = 1.6;
          ctx.lineCap = "round";
          ctx.strokeStyle = active ? "#26344d" : "#37373e";
          ctx.beginPath();
          ctx.arc(7, 7, 5.5, 0, 2 * Math.PI);
          ctx.stroke();
          if (total() && done()) {
            ctx.strokeStyle = active ? "#72a8fa" : "#9999a7";
            ctx.beginPath();
            ctx.arc(7, 7, 5.5, -Math.PI / 2, (2 * done() / total() - 0.5) * Math.PI);
            ctx.stroke();
          }
        }} />
      )}
    </View>
  );
}

function subtaskCount(task: TaskDetailDto) {
  return `${task.subtasks.filter((subtask) => subtask.status === "done").length}/${task.subtasks.length}`;
}

function TaskSection(props: { title: string; count: number; action?: JSX.Element; children?: JSX.Element }) {
  const open = signal(true);
  return () => props.count > 0 && (
    <Collapsible open={open()} class={inspectorCardClass}
      content={<View class="gap-0.5 border-t border-dev-divider py-1">{props.children}</View>}>
      <View class="min-h-6 flex-row items-center gap-1">
        <Button accessibilityLabel={`Task inspector ${props.title}`} accessibilityState={{ expanded: open() }}
          class="min-w-0 flex-1 h-6 flex-row items-center gap-1.5 rounded-md px-1 hover:bg-[#17171e]"
          onPress={() => open.set(!open())}>
          <Icon name={open() ? "chevron" : "right"} size={10} color="#686876" />
          <Text class="text-[10.5px] font-medium tracking-[0.5px] text-[#777787]">{props.title}</Text>
          <Text class="font-mono text-[10.5px] text-[#686876]">{props.count}</Text>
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

export function createTasksView(props: {
  tab: ReturnType<typeof createTaskTabState>;
  workspace: WorkspaceDto;
  taskId: string;
  revision: number;
  width: number;
  inspectorOpen: boolean;
  onInspectorOpen: (open: boolean) => void;
  sidebarOpen: boolean;
  onSidebarOpen: (open: boolean) => void;
  onSelect: (taskId: string) => void;
  onNewSession: (task: TaskDetailDto) => void;
  onRunSubtask: (sessionId: string, parent: TaskDetailDto, subtask: SubtaskDto) => Promise<void>;
  onStartTask: (
    task: Pick<TaskSummaryDto, "taskId" | "taskNumber" | "title" | "status">,
    prompt: string,
    draftTask?: TaskSummaryDto,
  ) => Promise<string | undefined>;
  onOpenSession: (sessionId: string, conversationId?: string) => void;
  onOpenArtifact: (artifactId: string, rev: number) => void;
  onOpenPullRequest: (pullRequestId: string) => void;
}) {
  const { tasks, detail, loading, search, filtersOpen, collapsed, status, comment } = props.tab;
  const linking = signal(false);
  const creating = signal<"task" | "subtask" | null>(null);
  const { titleDraft, descriptionDraft, expansion, drafts } = props.tab;
  const artifacts = signal<ArtifactSummaryDto[]>([]);
  const pullRequests = signal<PullRequestDto[]>([]);
  const inspectorDocked = () => props.width >= 1024;
  const inspectorOpen = () => props.inspectorOpen;
  const listError = signal("");
  const detailError = signal("");
  const linkOptionsError = signal("");
  const mutationError = signal("");
  const busy = signal(false);
  const startingTaskId = signal<string | null>(null);
  const refresh = signal(0);
  const confirmDelete = signal(false);
  const workspaceId = () => props.workspace.summary.workspaceId;
  const sidebarDocked = () => props.width >= 1024;
  const current = computed(() => detail()?.summary.taskId === props.taskId ? detail() : null);
  const displayedTaskId = computed(() => current()?.summary.taskId);
  const editable = () => !!current() && !current()?.summary.archivedAtMs && !busy();
  let disposed = false;
  cleanup(() => { disposed = true; });
  let latestDetailRead = 0;
  let appliedDetailRead = 0;

  const loadDetail = async (ws: string, taskId: string) => {
    const read = ++latestDetailRead;
    const canApply = () => !disposed && workspaceId() === ws && props.taskId === taskId && read > appliedDetailRead;
    try {
      const task = await TaskHost.get({ workspaceId: ws, taskId });
      if (!canApply()) return;
      appliedDetailRead = read;
      batch(() => {
        detail.set(task);
        detailError.set("");
      });
    } catch (error) {
      if (!canApply()) return;
      appliedDetailRead = read;
      detail.set(null);
      detailError.set(String(error));
    }
  };

  let lastListWs = "";
  let lastListRefresh = -1;
  effect(() => {
    const ws = workspaceId();
    const selectedAtStart = untracked(() => props.taskId);
    props.revision;
    const rev = refresh();
    let active = true;
    const isImmediate = ws !== lastListWs || rev !== lastListRefresh;
    lastListWs = ws;
    lastListRefresh = rev;
    const load = () => {
      if (!active) return;
      listError.set("");
      void TaskHost.list({ workspaceId: ws, includeArchived: true }).then((list) => {
        if (!active) return;
        batch(() => {
          tasks.set(list);
          loading.set(false);
          if (selectedAtStart === props.taskId && !list.some((task) => task.taskId === selectedAtStart)) {
            props.onSelect(list.find((task) => !task.parentTaskId && !task.archivedAtMs)?.taskId ?? "");
          }
        });
      }, (error) => {
        if (!active) return;
        listError.set(String(error));
        loading.set(false);
      });
    };
    if (isImmediate) {
      load();
      return () => { active = false; };
    }
    const timer = setTimeout(load, 150);
    return () => {
      active = false;
      clearTimeout(timer);
    };
  });

  effect(() => {
    const ws = workspaceId();
    const taskId = props.taskId;
    props.revision;
    detailError.set("");
    if (taskId) void loadDetail(ws, taskId);
  });

  let lastLinkWs = "";
  let lastLinkRefresh = -1;
  effect(() => {
    const ws = workspaceId();
    props.revision;
    const rev = refresh();
    let active = true;
    const isImmediate = ws !== lastLinkWs || rev !== lastLinkRefresh;
    lastLinkWs = ws;
    lastLinkRefresh = rev;
    const loadLinks = () => {
      if (!active) return;
      linkOptionsError.set("");
      void Promise.allSettled([
        ContentHost.listArtifacts({ workspaceId: ws }), ContentHost.listPullRequests({
          workspaceId: ws,
          state: "",
          watchedOnly: false,
          sessionId: "",
          author: "",
          participatingOnly: false,
          workspaceRepoId: "",
        }),
      ]).then(([artifactResult, prResult]) => {
        if (!active) return;
        if (artifactResult.status === "fulfilled") artifacts.set(artifactResult.value.filter((artifact) => !artifact.archived));
        if (prResult.status === "fulfilled") pullRequests.set(prResult.value);
        if (artifactResult.status === "rejected" || prResult.status === "rejected") {
          linkOptionsError.set("Could not load artifacts or pull requests.");
        }
      });
    };
    if (isImmediate) {
      loadLinks();
      return () => { active = false; };
    }
    const timer = setTimeout(loadLinks, 150);
    return () => {
      active = false;
      clearTimeout(timer);
    };
  });

  effect(() => {
    if (props.tab.draftTaskId === props.taskId) return;
    props.tab.draftTaskId = props.taskId;
    comment.set("");
    expansion.set({});
    linking.set(false);
    drafts.set({});
    creating.set(null);
    titleDraft.set(null);
    descriptionDraft.set(null);
    mutationError.set("");
    confirmDelete.set(false);
  });

  const visibleTasks = computed(() => {
    const needle = search().trim().toLowerCase();
    const filter = status();
    return tasks().filter((task) => {
      if (task.parentTaskId) return false;
      if (filter === "archived" ? !task.archivedAtMs : task.archivedAtMs) return false;
      return (filter === "all" || filter === "archived" || task.status === filter)
        && (!needle || rowLabel(task).toLowerCase().includes(needle));
    });
  });

  const taskGroups = computed(() => {
    const rows = visibleTasks();
    if (status() === "archived") return [{ id: "archived", label: "Archived", rows }];
    return statuses.map((group) => ({ ...group, rows: rows.filter((task) => task.status === group.id) }))
      .filter((group) => group.rows.length);
  });

  const runningTasks = computed(() => new Set(props.workspace.sessions
    .filter((session) => session.runningThreadCount > 0)
    .flatMap((session) => session.linkedTasks.map((task) => task.taskId))));

  const openTask = (taskId: string) => {
    props.onSelect(taskId);
    if (!sidebarDocked()) props.onSidebarOpen(false);
  };

  const run = async (operation: (ws: string, taskId: string) => Promise<unknown>, onDone?: () => void) => {
    if (busy()) return;
    const ws = workspaceId();
    const taskId = props.taskId;
    busy.set(true);
    mutationError.set("");
    try {
      await operation(ws, taskId);
      if (disposed || workspaceId() !== ws) return;
      if (props.taskId === taskId) onDone?.();
      refresh.update((version) => version + 1);
      if (taskId && props.taskId === taskId) await loadDetail(ws, taskId);
    } catch (error) {
      if (!disposed && workspaceId() === ws && props.taskId === taskId) mutationError.set(String(error));
    } finally {
      busy.set(false);
    }
  };

  const update = (taskId: string, changes: TaskUpdateDto, onDone?: () => void) => {
    const prevTasks = untracked(tasks);
    const prevDetail = untracked(detail);
    const nextStatus = typeof changes.status === "string" ? changes.status : undefined;
    const nextTitle = typeof changes.title === "string" ? changes.title : undefined;
    const nextDesc = typeof changes.description === "string" ? changes.description : undefined;
    batch(() => {
      if (nextStatus !== undefined || nextTitle !== undefined) {
        tasks.update((list) =>
          list.map((t) =>
            t.taskId === taskId
              ? {
                  ...t,
                  ...(nextStatus !== undefined ? { status: nextStatus } : {}),
                  ...(nextTitle !== undefined ? { title: nextTitle } : {}),
                }
              : t,
          ),
        );
      }
      if (prevDetail) {
        if (prevDetail.summary.taskId === taskId) {
          detail.set({
            ...prevDetail,
            ...(nextDesc !== undefined ? { description: nextDesc } : {}),
            summary: {
              ...prevDetail.summary,
              ...(nextStatus !== undefined ? { status: nextStatus } : {}),
              ...(nextTitle !== undefined ? { title: nextTitle } : {}),
            },
          });
        } else if (prevDetail.subtasks.some((s) => s.taskId === taskId)) {
          detail.set({
            ...prevDetail,
            subtasks: prevDetail.subtasks.map((s) =>
              s.taskId === taskId
                ? {
                    ...s,
                    ...(nextStatus !== undefined ? { status: nextStatus } : {}),
                    ...(nextTitle !== undefined ? { title: nextTitle } : {}),
                    ...(nextDesc !== undefined ? { description: nextDesc } : {}),
                  }
                : s,
            ),
          });
        }
      }
    });
    return run(async (ws) => {
      try {
        await TaskHost.update({
          workspaceId: ws,
          taskId,
          changes,
        });
      } catch (err) {
        batch(() => {
          tasks.set(prevTasks);
          detail.set(prevDetail);
        });
        throw err;
      }
    }, onDone);
  };

  const createTask = (title: string, description: string) => {
    const asSubtask = creating() === "subtask";
    void run(async (ws, taskId) => {
      const created = await TaskHost.create({
        workspaceId: ws,
        title,
        description,
        sessionIds: [],
        parentTaskId: asSubtask ? taskId : undefined,
      });
      if (disposed || workspaceId() !== ws) return;
      if (asSubtask) {
        if (props.taskId === taskId) {
          creating.set(null);
          expansion.update((prev) => ({ ...prev, [created.taskId]: true }));
        }
      } else {
        creating.set(null);
        search.set("");
        status.set("all");
        openTask(created.taskId);
      }
    });
  };

  const archiveTask = () => {
    const task = current()?.summary;
    if (!task) return;
    void run((ws) => TaskHost.archive({
      workspaceId: ws,
      taskId: task.taskId,
      archived: !task.archivedAtMs,
    }), () => {
      if (!task.parentTaskId) status.set(task.archivedAtMs ? "all" : "archived");
    });
  };
  const deleteTask = () => void run(async (ws, taskId) => {
    if (!await TaskHost.delete({ workspaceId: ws, taskId })) throw new Error("Task no longer exists.");
  }, () => {
    confirmDelete.set(false);
    detail.set(null);
    props.onSelect("");
    props.onSidebarOpen(true);
  });

  const newTask = () => {
    if (busy() || creating()) return;
    if (!props.sidebarOpen) props.onSidebarOpen(true);
    mutationError.set("");
    creating.set("task");
  };
  let taskSearch: InputRef | undefined;
  let taskPane: ViewRef | undefined;
  let taskCommentInput: InputRef | undefined;
  let taskDetailScrollY = 0;

  type TaskSidebarItem =
    | { kind: "group"; key: string; groupId: string }
    | { kind: "task"; key: string; taskId: string };
  const taskSidebarItems = computed<TaskSidebarItem[]>(() => {
    const out: TaskSidebarItem[] = [];
    for (const group of taskGroups()) {
      out.push({ kind: "group", key: `group:${group.id}`, groupId: group.id });
      if (!collapsed().has(group.id)) {
        for (const task of group.rows) {
          out.push({ kind: "task", key: `task:${task.taskId}`, taskId: task.taskId });
        }
      }
    }
    return out;
  });
  const taskSidebarCursor = signal<string>("");
  const effectiveTaskSidebarCursor = computed(() => {
    const items = taskSidebarItems();
    const cur = taskSidebarCursor();
    if (cur && items.some((item) => item.key === cur)) return cur;
    if (props.taskId && items.some((item) => item.key === `task:${props.taskId}`)) return `task:${props.taskId}`;
    return items[0]?.key ?? "";
  });
  const taskSidebarRowRefs = new Map<string, ViewRef>();
  const setTaskSidebarCursorByIndex = (nextIdx: number) => {
    const items = taskSidebarItems();
    if (!items.length) return;
    const clamped = Math.max(0, Math.min(items.length - 1, nextIdx));
    const target = items[clamped];
    if (!target) return;
    taskSidebarCursor.set(target.key);
    taskSidebarRowRefs.get(target.key)?.reveal({ vertical: "nearest", animated: false });
  };
  const toggleTaskGroup = (id: string) => {
    collapsed.update((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const NewTaskButton = () => (
    <Button accessibilityLabel="New Task" disabled={busy()} class={pill} style={glassControlStyle}
      onPress={newTask}>
      <Icon name="plus" size={12} color="#7caaf8" />
      <Text class="text-[12px] font-medium text-[#efeff2]">New Task</Text>
    </Button>
  );

  const TaskListBody = () => (
    <View accessibilityLabel="Task list" class="min-h-0 flex-1">
      <View class="shrink-0 flex-row items-center gap-1.5 px-2 pb-2 pt-0.5">
        <View class={sidebarFilterClass}>
          <Icon name="search" size={12} />
          <Input ref={(node) => { taskSearch = node; }} accessibilityLabel="Search tasks" placeholder="Filter tasks…" value={search()}
            onChange={({ value }) => search.set(value)} class="h-full min-w-0 flex-1 text-[12px] text-dev-foreground placeholder:text-dev-subtle" />
          <Text class="font-mono text-[10px] text-dev-placeholder">⌘F</Text>
        </View>
        <IconButton icon="sliders" label="Search tasks and filters" size={13} selected={filtersOpen()}
          badgeColor={status() !== "all" ? "#80aaff" : undefined} class={sidebarIconButtonClass}
          onPress={() => { filtersOpen.update((open) => !open); taskSearch?.focus(); }} />
      </View>
      {filtersOpen() && <View class="px-3 pb-2">
        <View class="flex-row items-center gap-2">
          <MenuButton accessibilityLabel="Filter task status" class={toolbarButtonClass}
            items={statusFilters.map((entry) => ({ ...entry, checked: status() === entry.id }))}
            onSelect={({ id }) => status.set(id)}>
            <Text class={labelClass}>{statusFilters.find((entry) => entry.id === status())?.label}</Text>
            <Icon name="chevron" size={10} />
          </MenuButton>
        </View>
      </View>}
      <Scroll class="min-h-0 flex-1" contentClass="gap-2 px-1.5 pb-14">
        {loading() && <Spinner />}
        {!!listError() && <Text role="alert" class="px-2 py-2 text-[12px] text-dev-error-label">{listError()}</Text>}
        {!loading() && !listError() && !visibleTasks().length && (
          <Text class="px-2 py-2 text-[12px] text-[#9393a3]">{status() === "all" && !search() ? "No tasks yet." : "No matching tasks."}</Text>
        )}
        {taskGroups().map(({ id, label, rows }) => {
          const groupKey = `group:${id}`;
          const groupCursor = () => isPaneFocused("sidebar") && effectiveTaskSidebarCursor() === groupKey;
          return (
          <View class="gap-0.5">
            <Button
              ref={(node) => { if (node) taskSidebarRowRefs.set(groupKey, node); else taskSidebarRowRefs.delete(groupKey); }}
              accessibilityLabel={`Toggle ${label} tasks`}
              class={`h-6 flex-row items-center gap-1 rounded border px-1 hover:bg-[#19191f] ${
                groupCursor() ? "border-[#4b679e] bg-[#192030]" : "border-transparent"
              }`}
              onPress={() => toggleTaskGroup(id)}>
              <Icon name={collapsed().has(id) ? "right" : "chevron"} size={10} color="#70707c" />
              <Icon name={id === "done" ? "checkCircle" : "circle"} size={12} color={taskStatusColors[taskStateToLabel(id)]} />
              <Text class="text-[10px] font-semibold uppercase tracking-[0.8px] text-dev-subtle">{label}</Text>
              <Text class="font-mono text-[10px] text-[#676775]">{rows.length}</Text>
            </Button>
            {!collapsed().has(id) && rows.map((task) => {
              const rowKey = `task:${task.taskId}`;
              const rowCursor = () => isPaneFocused("sidebar") && effectiveTaskSidebarCursor() === rowKey;
              return (
              <Button
                ref={(node) => { if (node) taskSidebarRowRefs.set(rowKey, node); else taskSidebarRowRefs.delete(rowKey); }}
                accessibilityLabel={`Open task ${rowLabel(task)}`} selected={props.taskId === task.taskId}
                class={`min-h-8 min-w-0 flex-row items-start gap-1.5 rounded-[10px] border px-2 py-1.5 hover:bg-[#ffffff0e] selected:bg-[#ffffff24] ${
                  rowCursor() && props.taskId !== task.taskId ? "border-[#4b679e] bg-[#192030]" : "border-transparent"
                }`}
                onPress={() => openTask(task.taskId)}>
                <TaskProgress task={task} />
                <Text class="min-w-0 flex-1 line-clamp-2 text-[12.5px] leading-[17px] font-medium text-[#dbdbe2]"
                  style={task.status === "done" ? { textDecorationLine: "line-through", color: "#858594" } : undefined}>{task.title}</Text>
                {runningTasks().has(task.taskId) && <View accessibilityLabel="Agent running"><StatusDot color="#79a9ff" /></View>}
              </Button>
              );
            })}
          </View>
          );
        })}
      </Scroll>
    </View>
  );

  effect(() => registerPane({
    id: "sidebar",
    isVisible: () => props.sidebarOpen,
    move: (delta) => {
      const items = taskSidebarItems();
      const idx = Math.max(0, items.findIndex((item) => item.key === effectiveTaskSidebarCursor()));
      setTaskSidebarCursorByIndex(idx + delta);
    },
    top: () => setTaskSidebarCursorByIndex(0),
    bottom: () => setTaskSidebarCursorByIndex(taskSidebarItems().length - 1),
    collapse: () => {
      const cur = taskSidebarItems().find((item) => item.key === effectiveTaskSidebarCursor());
      if (cur?.kind === "group" && !collapsed().has(cur.groupId)) {
        toggleTaskGroup(cur.groupId);
        return true;
      }
      return false;
    },
    expand: () => {
      const cur = taskSidebarItems().find((item) => item.key === effectiveTaskSidebarCursor());
      if (cur?.kind === "group" && collapsed().has(cur.groupId)) {
        toggleTaskGroup(cur.groupId);
        return true;
      }
      return false;
    },
    activate: () => {
      const cur = taskSidebarItems().find((item) => item.key === effectiveTaskSidebarCursor());
      if (!cur) return;
      if (cur.kind === "group") {
        toggleTaskGroup(cur.groupId);
      } else {
        openTask(cur.taskId);
        setActivePane("center");
      }
    },
    focusFilter: () => {
      taskSearch?.focus();
      return true;
    },
  }));
  const sidebarSlot: SidebarSlot = {
    pane: () => "sidebar",
    render: () => <TaskListBody />,
  };

  const submitComment = () => {
    const body = comment().trim();
    if (!body || !editable()) return;
    void run((ws, taskId) => TaskHost.addComment({
      workspaceId: ws,
      taskId,
      body,
    }), () => comment.set(""));
  };
  const commentFocused = signal(false);
  effect(() => {
    if (!commentFocused()) return;
    const unbind = keymap.bind("mod+enter", submitComment, { when: "always", overFocused: true });
    const unregScope = registerShortcutScope({
      id: "task-comment-input",
      blocksGlobal: false,
      shortcuts: () => ({
        left: [{ key: keymap.label("mod+enter"), label: "Comment" }],
        right: [{ key: "esc", label: "Normal" }],
      }),
    });
    return () => {
      unbind();
      unregScope();
    };
  });

  effect(() => {
    if (!confirmDelete() || !current()) return;
    const unbind = keymap.bind({
      "mod+enter": deleteTask,
      escape: () => { if (!busy()) confirmDelete.set(false); },
    }, { when: "always", overFocused: true });
    const unregScope = registerShortcutScope({
      id: "delete-task-dialog",
      shortcuts: () => ({
        left: !busy() ? [{ key: keymap.label("mod+enter"), label: "Delete" }] : [],
        right: !busy() ? [{ key: "esc", label: "Cancel" }] : [],
      }),
    });
    return () => {
      unbind();
      unregScope();
    };
  });

  const Description = (item: { taskId: string; body: string }) => (
    <TextView selectable class="text-[#dadae7]" classes={taskMarkdown}
      markdown={item.body} options={{ html: false, math: false, images: true }}
      renderImage={(image) => <TaskImage workspaceId={workspaceId()} src={image.src} alt={image.alt ?? ""} />}
      onTaskPress={editable() ? ({ index, checked }) => {
        const description = TaskHost.setChecklistItem({ description: item.body, index, checked });
        if (description !== item.body) void update(item.taskId, { description });
      } : undefined} />
  );

  const linkedSessions = (id: string) => props.workspace.sessions.filter((session) =>
    session.linkedTasks.some((task) => task.taskId === id));
  const activeImplementationSession = (id: string) => {
    const detailSessions = current()?.summary.taskId === id ? current()!.sessions : null;
    const implementations = detailSessions
      ? detailSessions.filter((session) => session.implementation)
      : props.workspace.sessions.filter((session) =>
        session.linkedTasks.some((task) => task.taskId === id && task.implementation));
    const active = implementations.filter((session) => session.cleanupPhase === "active");
    return active.find((session) => session.runningThreadCount > 0) ?? active[0];
  };
  const linkedPrs = (id: string) => pullRequests().filter((pr) => pr.taskIds.includes(id));
  const criteria = (id: string) => {
    const progress = tasks().find((item) => item.taskId === id)?.progress;
    return progress?.checklistTotal ? `${progress.checklistDone}/${progress.checklistTotal}` : "";
  };

  const SubtaskCheck = (item: { subtask: SubtaskDto }) => (
    <Checkbox accessibilityLabel={`Mark ${rowLabel(item.subtask)} ${item.subtask.status === "done" ? "to do" : "done"}`}
      disabled={!editable()} checked={item.subtask.status === "done"}
      class="shrink-0 rounded-full hover:bg-[#23232b]"
      indicatorClass={`h-3.5 w-3.5 items-center justify-center rounded-full border border-[#4a4a53] checked:border-[#489c75] checked:bg-[#19382e]`}
      indicator={item.subtask.status === "done" ? <Icon name="check" size={9} color="#61c797" /> : undefined}
      onChange={({ checked }) => void update(item.subtask.taskId, { status: checked ? "done" : "todo" })} />
  );

  const SubtaskBody = (item: { subtask: SubtaskDto }) => {
    const id = item.subtask.taskId;
    const pending = signal(false);
    const draft = () => drafts()[id];
    const editing = computed(() => !!draft());
    const edit = (change: Partial<{ title: string; description: string }>) => drafts.update((prev) => ({
      ...prev, [id]: { ...(prev[id] ?? { title: item.subtask.title, description: item.subtask.description }), ...change },
    }));
    const cancel = () => drafts.update(({ [id]: removed, ...rest }) => rest);
    const available = () => [
      ...props.workspace.sessions.filter((session) => session.cleanupPhase === "active" && !session.linkedTasks.some((task) => task.taskId === id))
        .map((session) => ({ id: `session:${session.sessionId}`, label: `Session · ${session.title}` })),
      ...pullRequests().filter((pr) => !pr.taskIds.includes(id))
        .map((pr) => ({ id: `pr:${pr.pullRequestId}`, label: `${pr.repoName} #${pr.prNumber} ${pr.title}` })),
    ];
    return (
      <View class="gap-3 border-t border-[#222228] p-3.5">
        {editing() ? (
          <View class="gap-2">
            <Input accessibilityLabel="Subtask name" class={`${fieldClass} h-8`} defaultValue={untracked(() => draft().title)}
              readonly={busy()} onChange={({ value }) => edit({ title: value })} />
            <TaskDescriptionEditor workspaceId={workspaceId()} label="Subtask description" markdown={draft().description}
              busy={busy()} onChange={(description) => edit({ description })} onPending={pending.set} />
            <View class="flex-row gap-2">
              <Button class={toolbarButtonClass} disabled={!editable() || pending() || !draft().title.trim()}
                onPress={() => void update(id, { title: draft().title.trim(), description: draft().description }, cancel)}>
                <Text class={labelClass}>Save subtask</Text>
              </Button>
              <Button class={toolbarButtonClass} disabled={busy()} onPress={cancel}><Text class={mutedClass}>Cancel</Text></Button>
            </View>
          </View>
        ) : item.subtask.description ? (
          <Description taskId={id} body={item.subtask.description} />
        ) : <Text class={mutedClass}>No description.</Text>}
        {linkedSessions(id).map((session) => (
          <View class="min-w-0 flex-row items-center gap-1 self-start rounded-md border border-[#29292e] bg-[#151519] px-2">
            <Button class="h-6 min-w-0 shrink flex-row items-center gap-1" onPress={() => props.onOpenSession(session.sessionId)}>
              <Icon name="bubble" size={11} /><Text class="min-w-0 shrink line-clamp-1 text-[11px] text-[#ccccd8]">{session.title}</Text>
            </Button>
            {editable() && <IconButton label={`Unlink session ${session.title} from ${rowLabel(item.subtask)}`} icon="close" size={10} class="h-5 w-5"
              onPress={() => void run((ws) => TaskHost.unlinkSession({
                workspaceId: ws,
                sessionId: session.sessionId,
                taskId: id,
              }))} />}
          </View>
        ))}
        {linkedPrs(id).map((pr) => (
          <View class="min-w-0 flex-row items-center gap-1 self-start rounded-md border border-[#29292e] bg-[#151519] px-2">
            <Button class="h-6 min-w-0 shrink flex-row items-center gap-1" onPress={() => props.onOpenPullRequest(pr.pullRequestId)}>
              <Icon name="branch" size={11} /><Text class="min-w-0 shrink line-clamp-1 text-[11px] text-[#ccccd8]">#{pr.prNumber} {pr.title}</Text>
            </Button>
            {editable() && <IconButton label={`Unlink PR #${pr.prNumber} from ${rowLabel(item.subtask)}`} icon="close" size={10} class="h-5 w-5"
              onPress={() => void run((ws) => TaskHost.unlinkPullRequest({
                workspaceId: ws,
                taskId: id,
                pullRequestId: pr.pullRequestId,
              }))} />}
          </View>
        ))}
        {!editing() && (
          <View class="flex-row flex-wrap items-center gap-2 border-t border-[#1d1d22] pt-2">
            {editable() && (
              <>
                <Button accessibilityLabel={`Edit subtask ${rowLabel(item.subtask)}`} onPress={() => edit({})}>
                  <Text class={mutedClass}>Edit details</Text>
                </Button>
                <MenuButton accessibilityLabel={`Link to ${rowLabel(item.subtask)}`} disabled={!available().length}
                  class="flex-row items-center gap-1 disabled:opacity-45"
                  items={available()}
                  onSelect={({ id: target }) => void run((ws) => target.startsWith("session:")
                    ? TaskHost.linkSession({
                      workspaceId: ws,
                      sessionId: target.slice(8),
                      taskId: id,
                    })
                    : TaskHost.linkPullRequest({
                      workspaceId: ws,
                      taskId: id,
                      pullRequestId: target.slice(3),
                    }))}>
                  <Icon name="link" size={10} /><Text class={mutedClass}>Link</Text>
                </MenuButton>
              </>
            )}
            <Button accessibilityLabel={`Open subtask ${rowLabel(item.subtask)}`} onPress={() => openTask(id)}>
              <Text class={mutedClass}>Open subtask</Text>
            </Button>
            <View class="flex-1" />
            {editable() && <Button accessibilityLabel={`Archive subtask ${rowLabel(item.subtask)}`}
              onPress={() => void run((ws) => TaskHost.archive({
                workspaceId: ws,
                taskId: id,
                archived: true,
              }))}>
              <Text class={mutedClass}>Archive</Text>
            </Button>}
          </View>
        )}
      </View>
    );
  };

  let detailScroll: ScrollRef | undefined;
  const showToolbarTitle = signal(false);
  effect(() => {
    displayedTaskId();
    showToolbarTitle.set(false);
  });

  const addSubtask = () => {
    if (busy() || creating()) return;
    if (!inspectorDocked()) props.onInspectorOpen(false);
    mutationError.set("");
    creating.set("subtask");
  };

  const startTask = async (
    target: Pick<TaskSummaryDto, "taskId" | "taskNumber" | "title" | "status">,
    options?: { isSubtask?: boolean; parentTaskNumber?: number },
  ) => {
    if (busy() || startingTaskId()) return;
    startingTaskId.set(target.taskId);
    mutationError.set("");
    try {
      const prompt = taskImplementationPrompt(target.taskNumber, {
        ...options,
        inProgress: target.status === "in_progress",
      });
      const draftTask = tasks().find((entry) => entry.taskId === target.taskId);
      const error = await props.onStartTask(target, prompt, draftTask);
      if (!disposed && error) mutationError.set(error);
    } finally {
      if (!disposed) startingTaskId.set(null);
    }
  };

  effect(() => registerPane({
    id: "center",
    focusTarget: () => taskPane,
    move: (delta) => {
      taskDetailScrollY = Math.max(0, taskDetailScrollY + delta * 72);
      detailScroll?.scrollTo({ y: taskDetailScrollY, animated: false });
    },
    halfPage: (dir) => {
      taskDetailScrollY = Math.max(0, taskDetailScrollY + dir * 260);
      detailScroll?.scrollTo({ y: taskDetailScrollY, animated: false });
    },
    top: () => {
      taskDetailScrollY = 0;
      detailScroll?.scrollTo({ y: 0, animated: false });
    },
    bottom: () => {
      detailScroll?.scrollToEnd({ animated: false });
    },
    primaryInput: () => {
      if (!taskCommentInput) return false;
      taskCommentInput.focus();
      return true;
    },
    itemShortcutLabels: { n: "New task", s: "New subtask" },
    canItemAction: { n: () => !busy() && !creating(), s: () => editable() && !creating() },
    itemActions: { n: newTask, s: () => { if (editable() && !creating()) addSubtask(); } },
  }));

  const centerHeaderSlot: CenterHeaderSlot = {
    sidebarToggleLabel: () => ({ hide: "Hide task list", show: "Show task list" }),
    primary: () => <NewTaskButton />,
    create: newTask,
    scrolledTitle: () => showToolbarTitle() && current() ? rowLabel(current()!.summary) : undefined,
    scrollToTop: () => detailScroll?.scrollTo({ y: 0, animated: true }),
  };

  const unlinkedArtifacts = () => artifacts().filter((artifact) => !current()!.artifacts.some((link) => link.artifactId === artifact.artifactId));
  const unlinkedPrs = () => pullRequests().filter((pr) => !current()!.pullRequests.some((link) => link.pullRequestId === pr.pullRequestId));
  const unlinkedSessions = () => props.workspace.sessions
    .filter((session) => session.cleanupPhase === "active" && !current()!.sessions.some(({ sessionId }) => sessionId === session.sessionId));

  const LinkSessions = (propsLink: { full?: boolean }) => (
    <View class="flex-row items-center gap-1">
      <MenuButton accessibilityLabel="Link session to task" class={toolbarButtonClass} disabled={!unlinkedSessions().length}
        items={unlinkedSessions().map(({ sessionId, title }) => ({ id: sessionId, label: title }))}
        onSelect={({ id }) => void run((ws, taskId) => TaskHost.linkSession({
          workspaceId: ws,
          sessionId: id,
          taskId,
        }))}>
        <Text class={mutedClass}>{propsLink.full ? "Session" : "Link"}</Text>
      </MenuButton>
      {!propsLink.full && <Button accessibilityLabel="New linked session" class={toolbarButtonClass} onPress={() => props.onNewSession(current()!)}>
        <Text class={mutedClass}>+ New</Text>
      </Button>}
    </View>
  );
  const LinkPullRequests = (propsLink: { full?: boolean }) => (
    <MenuButton accessibilityLabel="Link pull request" class={toolbarButtonClass} disabled={!unlinkedPrs().length}
      items={unlinkedPrs().map((pr) => ({ id: pr.pullRequestId, label: `${pr.repoName} #${pr.prNumber} ${pr.title}` }))}
      onSelect={({ id }) => void run((ws, taskId) => TaskHost.linkPullRequest({
        workspaceId: ws,
        taskId,
        pullRequestId: id,
      }))}>
      <Text class={mutedClass}>{propsLink.full ? "Pull request" : "+ Link"}</Text>
    </MenuButton>
  );
  const LinkArtifacts = (propsLink: { full?: boolean }) => (
    <MenuButton accessibilityLabel="Link artifact" class={toolbarButtonClass} disabled={!unlinkedArtifacts().length}
      items={unlinkedArtifacts().map((artifact) => ({ id: artifact.artifactId, label: artifact.title }))}
      onSelect={({ id }) => void run((ws, taskId) => TaskHost.linkArtifact({
        workspaceId: ws,
        taskId,
        artifactId: id,
      }))}>
      <Text class={mutedClass}>{propsLink.full ? "Artifact" : "+ Link"}</Text>
    </MenuButton>
  );

  let taskInspectorRef: ViewRef | undefined;
  let taskInspectorScroll: ScrollRef | undefined;
  let taskInspectorScrollY = 0;
  const taskInspectorCursor = signal<string>("");
  const taskInspectorRowRefs = new Map<string, ViewRef>();
  const taskInspectorItems = computed(() => {
    const task = current();
    if (!task) return [] as { key: string; activate: () => void }[];
    return [
      ...task.sessions.map((session) => ({
        key: `session:${session.sessionId}`,
        activate: () => props.onOpenSession(session.sessionId),
      })),
      ...task.pullRequests.map((pr) => ({
        key: `pr:${pr.pullRequestId}`,
        activate: () => props.onOpenPullRequest(pr.pullRequestId),
      })),
      ...task.artifacts.map((artifact) => ({
        key: `artifact:${artifact.artifactId}`,
        activate: () => props.onOpenArtifact(artifact.artifactId, artifact.latestRev),
      })),
    ];
  });
  const effectiveTaskInspectorCursor = computed(() => {
    const items = taskInspectorItems();
    const cur = taskInspectorCursor();
    if (cur && items.some((item) => item.key === cur)) return cur;
    return items[0]?.key ?? "";
  });

  effect(() => {
    if (!displayedTaskId() || !inspectorOpen()) return;
    return registerPane({
      id: "inspector",
      isVisible: () => !!displayedTaskId() && inspectorOpen(),
      focusTarget: () => taskInspectorRef,
      move: (delta) => {
        const items = taskInspectorItems();
        if (!items.length) {
          taskInspectorScrollY = Math.max(0, taskInspectorScrollY + delta * 72);
          taskInspectorScroll?.scrollTo({ y: taskInspectorScrollY, animated: false });
          return;
        }
        const idx = Math.max(0, items.findIndex((item) => item.key === effectiveTaskInspectorCursor()));
        const next = items[Math.max(0, Math.min(items.length - 1, idx + delta))];
        if (next) {
          taskInspectorCursor.set(next.key);
          taskInspectorRowRefs.get(next.key)?.reveal({ vertical: "nearest", animated: false });
        }
      },
      halfPage: (dir) => {
        taskInspectorScrollY = Math.max(0, taskInspectorScrollY + dir * 220);
        taskInspectorScroll?.scrollTo({ y: taskInspectorScrollY, animated: false });
      },
      top: () => {
        const first = taskInspectorItems()[0];
        if (first) taskInspectorCursor.set(first.key);
        taskInspectorScrollY = 0;
        taskInspectorScroll?.scrollTo({ y: 0, animated: false });
      },
      bottom: () => {
        const items = taskInspectorItems();
        const last = items[items.length - 1];
        if (last) taskInspectorCursor.set(last.key);
        taskInspectorScroll?.scrollToEnd({ animated: false });
      },
      activate: () => {
        taskInspectorItems().find((item) => item.key === effectiveTaskInspectorCursor())?.activate();
      },
    });
  });

  const rightPaneSlot: RightPaneSlot = {
    available: () => !!displayedTaskId(),
    label: () => "Task inspector",
    header: () => <Text class="text-[13px] font-semibold text-dev-foreground">Task</Text>,
    render: () => () => {
      const task = () => current()!;
      if (!current()) return null;
      return (
        <View
          ref={(node) => { taskInspectorRef = node; }}
          focusable
          onFocusIn={() => setActivePane("inspector")}
          class="relative min-h-0 flex-1"
        >
          <PaneFocusRing pane="inspector" />
          {!inspectorDocked() && (
            <View class="shrink-0 flex-row justify-end px-2 py-1">
              <IconButton label="Close task inspector" icon="close" onPress={() => props.onInspectorOpen(false)} />
            </View>
          )}
          <Scroll ref={(node) => { taskInspectorScroll = node; }} onScroll={({ offset }) => { taskInspectorScrollY = offset.y; }} class="min-h-0 flex-1" contentClass={inspectorBodyClass} scrollbar={false}>
            <TaskSection title="Sessions" count={task().sessions.length} action={editable() ? <LinkSessions /> : undefined}>
              {task().sessions.map((session) => {
                const info = props.workspace.sessions.find((entry) => entry.sessionId === session.sessionId);
                const approvals = session.pendingApprovalCount;
                const attention = approvals > 0 || session.blockerCount > 0;
                const state = approvals ? `${approvals} approval${approvals === 1 ? "" : "s"}` : session.blockerCount ? "Blocked"
                  : session.runningThreadCount ? "Running" : session.cleanupPhase === "archived" ? "Archived" : "";
                const count = info?.checkoutReadyCount;
                const repos = count ? `${count} repo${count === 1 ? "" : "s"}` : info ? "read-only" : "";
                const meta = [state, repos, formatRelativeTime(info?.updatedAtMs ?? 0)].filter(Boolean).join(" · ");
                const rowKey = `session:${session.sessionId}`;
                const rowCursor = () => isPaneFocused("inspector") && effectiveTaskInspectorCursor() === rowKey;
                return (
                  <View
                    ref={(node) => { if (node) taskInspectorRowRefs.set(rowKey, node); else taskInspectorRowRefs.delete(rowKey); }}
                    class={`${cardClass} border pr-2 ${rowCursor() ? "border-[#4b679e] bg-[#192030]" : "border-transparent"}`}
                  >
                    <Button class="min-w-0 flex-1 flex-row items-center gap-2 px-2 py-1" onPress={() => props.onOpenSession(session.sessionId)}>
                      <StatusDot color={attention ? "#eab854" : state === "Running" ? "#79a9ff" : "#838393"} />
                      <View class="min-w-0 flex-1 gap-0.5">
                        <Text class={`${labelClass} line-clamp-1`}>{session.title}</Text>
                        <Text class={rowMeta} style={attention ? { color: "#eab854" } : undefined}>{meta || "Idle"}</Text>
                      </View>
                    </Button>
                    {editable() && <IconButton label={`Unlink session ${session.title}`} icon="close" size={12} class={unlinkClass}
                      onPress={() => void run((ws, taskId) => TaskHost.unlinkSession({
                        workspaceId: ws,
                        sessionId: session.sessionId,
                        taskId,
                      }))} />}
                  </View>
                );
              })}
            </TaskSection>
            <TaskSection title="Pull Requests" count={task().pullRequests.length} action={editable() ? <LinkPullRequests /> : undefined}>
              {task().pullRequests.map((pr) => {
                const info = pullRequests().find((entry) => entry.pullRequestId === pr.pullRequestId);
                const state = info?.isDraft ? "Draft" : pr.state.charAt(0).toUpperCase() + pr.state.slice(1).toLowerCase();
                const rowKey = `pr:${pr.pullRequestId}`;
                const rowCursor = () => isPaneFocused("inspector") && effectiveTaskInspectorCursor() === rowKey;
                return (
                  <View
                    ref={(node) => { if (node) taskInspectorRowRefs.set(rowKey, node); else taskInspectorRowRefs.delete(rowKey); }}
                    class={`${cardClass} border pr-2 ${rowCursor() ? "border-[#4b679e] bg-[#192030]" : "border-transparent"}`}
                  >
                    <Button class="min-w-0 flex-1 flex-row items-center gap-2 px-2 py-1" onPress={() => props.onOpenPullRequest(pr.pullRequestId)}>
                      <Icon name="branch" size={13} color={state === "Open" ? "#63cd9c" : "#838393"} />
                      <View class="min-w-0 flex-1">
                        <Text class={`${labelClass} line-clamp-1`}>#{pr.prNumber} {pr.title}</Text>
                        <View class="flex-row items-center gap-1">
                          <Text class={`${rowMeta} min-w-0 flex-1`}>{pr.repoName} · {state}</Text>
                          {!!info?.unresolvedThreads && <><Icon name="bubble" size={10} /><Text class={rowMeta}>{info.unresolvedThreads}</Text></>}
                        </View>
                      </View>
                    </Button>
                    {editable() && <IconButton label={`Unlink PR #${pr.prNumber}`} icon="close" size={12} class={unlinkClass}
                      onPress={() => void run((ws, taskId) => TaskHost.unlinkPullRequest({
                        workspaceId: ws,
                        taskId,
                        pullRequestId: pr.pullRequestId,
                      }))} />}
                  </View>
                );
              })}
            </TaskSection>
            <TaskSection title="Artifacts" count={task().artifacts.length} action={editable() ? <LinkArtifacts /> : undefined}>
              {task().artifacts.map((artifact) => {
                const rowKey = `artifact:${artifact.artifactId}`;
                const rowCursor = () => isPaneFocused("inspector") && effectiveTaskInspectorCursor() === rowKey;
                return (
                <View
                  ref={(node) => { if (node) taskInspectorRowRefs.set(rowKey, node); else taskInspectorRowRefs.delete(rowKey); }}
                  class={`${cardClass} border pr-2 ${rowCursor() ? "border-[#4b679e] bg-[#192030]" : "border-transparent"}`}
                >
                  <Button class="min-w-0 flex-1 flex-row items-center gap-2 px-2 py-1" onPress={() => props.onOpenArtifact(artifact.artifactId, artifact.latestRev)}>
                    <Icon name={artifact.mimeType.includes("html") ? "code" : "layers"} size={13} color="#858594" />
                    <Text class={`${labelClass} min-w-0 flex-1 line-clamp-1`}>{artifact.title}</Text>
                    <Text class={rowMeta}>v{artifact.latestRev}</Text>
                  </Button>
                  {editable() && <IconButton label={`Unlink artifact ${artifact.title}`} icon="close" size={12} class={unlinkClass}
                    onPress={() => void run((ws, taskId) => TaskHost.unlinkArtifact({
                      workspaceId: ws,
                      taskId,
                      artifactId: artifact.artifactId,
                      relation: artifact.relation,
                    }))} />}
                </View>
                );
              })}
            </TaskSection>
          </Scroll>
        </View>
      );
    },
  };

  const TaskDetail = (pane: { task: TaskDetailDto }) => {
    const task = () => pane.task;
    const summary = () => task().summary;
    let scrollY = 0;
    let headingHeight = Infinity;
    // Keep each native editor mounted while its draft changes, including mid-line edits.
    const editingTitle = computed(() => titleDraft() !== null);
    const editingDescription = computed(() => descriptionDraft() !== null);
    const pending = signal(false);
    const archivedSubtasks = () => tasks().filter((item) => item.parentTaskId === summary().taskId && item.archivedAtMs);
    const isOpen = (item: SubtaskDto) => expansion()[item.taskId] ?? (item.status !== "done");
    const anyOpen = () => task().subtasks.some(isOpen);
    const toggleAll = () => {
      const open = !anyOpen();
      expansion.set(Object.fromEntries(task().subtasks.map((item) => [item.taskId, open])));
    };
    return (
      <Scroll accessibilityLabel="Task detail" ref={(node) => { detailScroll = node; }}
        onScroll={({ offset }) => {
          scrollY = offset.y;
          taskDetailScrollY = offset.y;
          showToolbarTitle.set(scrollY >= headingHeight);
        }}
        class="min-h-0 min-w-0 flex-1" contentClass="items-center px-5 pb-8">
              <View class="w-full max-w-[668px] gap-3">
                <View class="gap-2.5 pt-3.5" onLayout={({ bounds }) => {
                  headingHeight = bounds.size.height;
                  showToolbarTitle.set(scrollY >= headingHeight);
                }}>
                  {!editingTitle() ? (
                    <Button class="flex-row items-center gap-2 self-start max-w-full rounded-lg hover:bg-[#17171e]"
                      accessibilityLabel="Edit task title" disabled={!editable()} onPress={() => titleDraft.set(summary().title)}>
                      <Text class="min-w-0 shrink text-[21px] font-semibold text-[#f1f1f6]">{summary().title}</Text>
                    </Button>
                  ) : (
                    <View class="flex-row items-center gap-2">
                      <Input class={`${fieldClass} h-9 flex-1`} autoFocus accessibilityLabel="Task title" defaultValue={untracked(titleDraft) ?? ""}
                        onChange={({ value }) => titleDraft.set(value)} readonly={busy()}
                        onSubmit={() => { if (titleDraft()?.trim()) void update(summary().taskId, { title: titleDraft()!.trim() }, () => titleDraft.set(null)); }} />
                      <Button class={toolbarButtonClass} disabled={busy() || !titleDraft()?.trim()}
                        onPress={() => void update(summary().taskId, { title: titleDraft()!.trim() }, () => titleDraft.set(null))}>
                        <Text class={labelClass}>Save title</Text>
                      </Button>
                      <IconButton icon="close" label="Cancel title edit" size={12} onPress={() => titleDraft.set(null)} />
                    </View>
                  )}
                </View>
                {!!mutationError() && <Text role="alert" class="text-[12px] text-dev-error-label">{mutationError()}</Text>}
                <View class="flex-row items-center gap-2">
                  {!!summary().parentTaskId && <IconButton label="Back to parent task" icon="arrowLeft" onPress={() => openTask(summary().parentTaskId)} />}
                  <Text class="font-mono text-[11px] text-dev-caption">#{summary().taskNumber}</Text>
                  <MenuButton accessibilityLabel="Task status" disabled={!editable()} class="h-6 flex-row items-center gap-1.5 rounded-md px-1 hover:bg-[#ffffff0e]"
                    items={statuses.map((entry) => ({ ...entry, checked: summary().status === entry.id }))}
                    onSelect={({ id }) => void update(summary().taskId, { status: id })}>
                    <StatusDot color={taskStatusColors[taskStateToLabel(summary().status)]} />
                    <Text class={labelClass}>{taskStateToLabel(summary().status)}</Text>
                    <Icon name="chevron" size={10} />
                  </MenuButton>
                  {!!summary().archivedAtMs && <Text class={mutedClass}>Archived</Text>}
                  <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#727281]">Updated {formatRelativeTime(summary().updatedAtMs)}</Text>
                  {editable() && summary().status !== "done" && (() => {
                    const activeSession = activeImplementationSession(summary().taskId);
                    if (activeSession) {
                      return (
                        <UIButton
                          accessibilityLabel={`Open session for task #${summary().taskNumber}`}
                          variant="secondary"
                          size="xs"
                          onPress={() => props.onOpenSession(activeSession.sessionId)}
                        >
                          <Icon name="bubble" size={10} />
                          <Text class="text-[11px] font-medium text-foreground">Open session</Text>
                        </UIButton>
                      );
                    }
                    return (
                      <UIButton
                        accessibilityLabel={`Start task #${summary().taskNumber}`}
                        variant="primary"
                        size="xs"
                        disabled={busy() || !!startingTaskId()}
                        onPress={() => {
                          const parentTaskId = summary().parentTaskId;
                          const parent = parentTaskId ? tasks().find((entry) => entry.taskId === parentTaskId) : undefined;
                          void startTask(summary(), {
                            isSubtask: !!parentTaskId,
                            parentTaskNumber: parent?.taskNumber,
                          });
                        }}
                      >
                        <Icon name="play" size={10} color={token("primary-foreground")} />
                        <Text class="text-[11px] font-medium text-primary-foreground">Start</Text>
                      </UIButton>
                    );
                  })()}
                  {editable() && !editingDescription() && (
                    <Button accessibilityLabel="Edit description" class="h-5 flex-row items-center gap-1 rounded hover:bg-[#19191e]" onPress={() => descriptionDraft.set(task().description)}>
                      <Icon name="edit" size={11} /><Text class={mutedClass}>Edit</Text>
                    </Button>
                  )}
                  <MenuButton accessibilityLabel="Task actions" class="h-6 w-6 items-center justify-center rounded hover:bg-[#ffffff0e]" disabled={busy()}
                    items={[...(editable() ? [{ id: "link", label: "Link…" }, { id: "new-session", label: "New session" }] : []),
                      { id: "archive", label: summary().archivedAtMs ? "Restore task" : "Archive task" }, { id: "delete", label: "Delete task" }]}
                    onSelect={({ id }) => {
                      if (id === "link") linking.set(true);
                      else if (id === "new-session") props.onNewSession(task());
                      else if (id === "archive") archiveTask();
                      else if (id === "delete") confirmDelete.set(true);
                    }}>
                    <Icon name="more" size={15} />
                  </MenuButton>
                </View>
                {linking() && editable() && (
                  <View class="flex-row flex-wrap items-center gap-2 rounded-lg border border-dev-divider p-2">
                    <LinkSessions full />
                    <LinkPullRequests full />
                    <LinkArtifacts full />
                    <IconButton label="Close link options" icon="close" size={12} onPress={() => linking.set(false)} />
                  </View>
                )}
                {!!linkOptionsError() && <Text class="text-[11px] text-dev-error-label">{linkOptionsError()}</Text>}
                {editingDescription() ? (
                  <View class="gap-2">
                    <TaskDescriptionEditor workspaceId={workspaceId()} label="Task description" autoFocus
                      markdown={descriptionDraft() ?? ""} busy={busy()} onChange={descriptionDraft.set} onPending={pending.set} />
                    <View class="flex-row gap-2">
                      <Button class={toolbarButtonClass} disabled={busy() || pending()}
                        onPress={() => void update(summary().taskId, { description: descriptionDraft() ?? "" }, () => descriptionDraft.set(null))}>
                        <Text class={labelClass}>Save description</Text>
                      </Button>
                      <Button class={toolbarButtonClass} onPress={() => descriptionDraft.set(null)}><Text class={labelClass}>Cancel</Text></Button>
                    </View>
                  </View>
                ) : task().description ? (
                  <Description taskId={summary().taskId} body={task().description} />
                ) : <Text class={mutedClass}>No description.</Text>}
                <View class="mt-3 flex-row items-center gap-2 border-t border-[#1d1d21] pt-4">
                  <Text class="text-[13px] font-medium text-[#b7b7c3]">Subtasks</Text>
                  <Text class="font-mono text-[11px] text-[#737381]">{subtaskCount(task())}</Text>
                  <View class="h-[3px] w-[52px] overflow-hidden rounded-full bg-[#ffffff14]">
                    <View class="h-full rounded-full bg-[#60a5fa]" style={{ width: `${100 * task().subtasks.filter((item) => item.status === "done").length / Math.max(1, task().subtasks.length)}%` }} />
                  </View>
                  <View class="flex-1" />
                  {!!task().subtasks.length && (
                    <Button class="p-1" onPress={toggleAll}>
                      <Text class={mutedClass}>{anyOpen() ? "Collapse all" : "Expand all"}</Text>
                    </Button>
                  )}
                  {editable() && <Button accessibilityLabel="Add subtask" class="p-1" onPress={addSubtask}><Text class={mutedClass}>+ Add subtask</Text></Button>}
                </View>
                {task().subtasks.map((subtask, index) => {
                  const id = subtask.taskId;
                  const open = () => isOpen(subtask);
                  const done = subtask.status === "done";
                  const coordinator = task().sessions.find((s) => s.cleanupPhase === "active" && s.implementation)
                    ?? task().sessions.find((s) => s.cleanupPhase === "active")
                    ?? linkedSessions(id).find((s) => s.cleanupPhase === "active");
                  return (
                    <View class="relative">
                      {index > 0 && <View class="absolute -top-3 left-[18px] h-3 w-px bg-dev-divider" />}
                      <View class="overflow-hidden rounded-[10px] border border-[#24242a] bg-[#0d0d11]">
                        <View class={`min-h-9 flex-row items-center gap-2 px-3 ${open() ? "bg-dev-panel" : ""}`}>
                          <SubtaskCheck subtask={subtask} />
                          <Button accessibilityLabel={`Toggle subtask ${rowLabel(subtask)}`} accessibilityState={{ expanded: open() }}
                            class="min-h-9 min-w-0 flex-1 flex-row items-center gap-2" onPress={() => expansion.update((prev) => ({ ...prev, [id]: !open() }))}>
                            <Text class="font-mono text-[11px] text-[#72727f]">#{index + 1}</Text>
                            <Text class="min-w-0 flex-1 line-clamp-1 text-[13px] text-[#e4e4eb]"
                              style={done ? { color: "#81818f", textDecorationLine: "line-through" } : undefined}>{subtask.title}</Text>
                            <Text class={`font-mono text-[10px] ${done ? "text-[#60c999]" : "text-dev-caption"}`}>{criteria(id)}{done ? " Done" : ""}</Text>
                            {!open() && linkedPrs(id).length > 0 && <Text class={mutedClass}>PR #{linkedPrs(id)[0].prNumber}</Text>}
                            <Icon name={open() ? "chevron" : "right"} size={11} color="#808090" />
                          </Button>
                          {editable() && !done && coordinator && (
                            <UIButton accessibilityLabel={`Run subtask #${subtask.taskNumber} in Child`} variant="secondary" size="xs"
                              disabled={busy()} onPress={() => void run(() => props.onRunSubtask(coordinator.sessionId, task(), subtask))}>
                              <Text class="text-[11px] font-medium text-foreground">Run in Child</Text>
                            </UIButton>
                          )}
                          {editable() && !done && (() => {
                            const activeSession = activeImplementationSession(id);
                            if (activeSession) {
                              return (
                                <UIButton
                                  accessibilityLabel={`Open session for subtask #${subtask.taskNumber}`}
                                  variant="secondary"
                                  size="xs"
                                  onPress={() => props.onOpenSession(activeSession.sessionId)}
                                >
                                  <Icon name="bubble" size={9} />
                                  <Text class="text-[11px] font-medium text-foreground">Open session</Text>
                                </UIButton>
                              );
                            }
                            return (
                              <UIButton
                                accessibilityLabel={`Start subtask #${subtask.taskNumber}`}
                                variant="secondary"
                                size="xs"
                                disabled={busy() || !!startingTaskId()}
                                onPress={() => void startTask(subtask, { isSubtask: true, parentTaskNumber: summary().taskNumber })}
                              >
                                <Icon name="play" size={9} />
                                <Text class="text-[11px] font-medium text-foreground">Start</Text>
                              </UIButton>
                            );
                          })()}
                        </View>
                        {open() && <SubtaskBody subtask={subtask} />}
                      </View>
                    </View>
                  );
                })}
                {archivedSubtasks().map((subtask) => (
                  <Button accessibilityLabel={`View archived subtask ${rowLabel(subtask)}`}
                    class="min-w-0 flex-row items-center gap-1.5 rounded-md py-1.5 hover:bg-[#1a1a21]"
                    onPress={() => openTask(subtask.taskId)}>
                    <Icon name="archive" size={12} color="#777785" />
                    <Text class="min-w-0 flex-1 line-clamp-1 text-[12px] text-dev-caption">{subtask.title}</Text>
                    <Text class={mutedClass}>Archived</Text>
                  </Button>
                ))}
                <View class="mt-3 gap-4 border-t border-[#1d1d21] pt-5">
                  <View class="flex-row items-center gap-1.5">
                    <Text class="text-[13px] font-medium text-[#b7b7c3]">Activity</Text>
                    <Text class="font-mono text-[11px] text-[#737381]">{task().comments.length}</Text>
                  </View>
                  {task().comments.map((entry) => {
                    const author = entry.authorLabel || (entry.authorKind === "agent" ? "Agent" : entry.authorKind === "system" ? "System" : "You");
                    return (
                      <View class="gap-1.5">
                        <View class="flex-row items-center gap-2">
                          <View class="h-4 w-4 items-center justify-center rounded-full bg-[#222228]">
                            <Text class="text-[10px] font-semibold text-[#cbcbdb]">{author.slice(0, 1).toUpperCase()}</Text>
                          </View>
                          <Text class="min-w-0 shrink line-clamp-1 text-[12px] font-medium text-[#e3e3ea]">{author}</Text>
                          <Text class="font-mono text-[10px] text-[#71717f]">{formatRelativeTime(entry.createdAtMs)}</Text>
                          {!!entry.sessionId && (
                            <Button class="ml-auto rounded px-1 hover:bg-[#252533]" onPress={() => props.onOpenSession(entry.sessionId, entry.conversationId)}>
                              <Text class="text-[11px] text-[#72a8ff]">Open session →</Text>
                            </Button>
                          )}
                        </View>
                        <View class="pl-7">
                          <TextView selectable class="text-[#dadae7]" classes={taskMarkdown} markdown={entry.body} options={{ html: false, math: false }} />
                        </View>
                      </View>
                    );
                  })}
                  {!summary().archivedAtMs && (
                    <View class="gap-2 rounded-[10px] border border-[#222229] bg-[#0e0e13] p-2.5">
                      <Input ref={(node) => { taskCommentInput = node; }} accessibilityLabel="Task comment" placeholder="Leave a note…" class="min-h-[38px] text-[13px] text-[#e0e0e8] placeholder:text-[#656574]"
                        multiline value={comment()} readonly={busy()} onChange={({ value }) => comment.set(value)}
                        onFocus={() => commentFocused.set(true)} onBlur={() => commentFocused.set(false)} />
                      <View class="flex-row items-center justify-between">
                        <Text class="font-mono text-[10px] text-dev-placeholder">{keymap.label("mod+enter")} to comment</Text>
                        <Button accessibilityLabel="Add comment" class="h-5 justify-center rounded border border-[#303039] bg-[#19191f] px-2 disabled:opacity-40"
                          disabled={busy() || !comment().trim()} onPress={submitComment}>
                          <Text class={labelClass}>Comment</Text>
                        </Button>
                      </View>
                    </View>
                  )}
                </View>
              </View>
      </Scroll>
    );
  };

  return { sidebar: sidebarSlot, header: centerHeaderSlot, inspector: rightPaneSlot, render: () => (
    <View accessibilityLabel="Tasks view" class="relative min-h-0 min-w-0 flex-1"
      ref={(node) => { taskPane = node; }} focusable onFocusIn={() => setActivePane("center")}>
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
        <Dialog accessibilityLabel="Delete task confirmation" animation="fade" backdropClass="bg-[#000000ba]"
          class="absolute inset-0 items-center justify-center" closeOnBackdropPress={false}
          onOpenChange={({ open }) => { if (!open && !busy()) confirmDelete.set(false); }}>
          <View class="w-[360px] gap-3 rounded-xl border border-[#363640] bg-[#17171d] p-4">
            <Text class="text-[15px] font-semibold text-[#f0f0f6]">Delete task #{current()!.summary.taskNumber}?</Text>
            <Text class={mutedClass}>This permanently deletes the task and all its subtasks, including their comments and links.</Text>
            {!!mutationError() && <Text role="alert" class="text-[12px] text-dev-error-label">{mutationError()}</Text>}
            <View class="flex-row justify-end gap-2">
              <Button class={toolbarButtonClass} disabled={busy()} onPress={() => confirmDelete.set(false)}><Text class={labelClass}>Cancel</Text></Button>
              <Button class="h-8 justify-center rounded-lg bg-[#b83d55] px-3" disabled={busy()} onPress={deleteTask}>
                <Text class="text-[12px] font-semibold text-white">Delete task</Text>
              </Button>
            </View>
          </View>
        </Dialog>
      )}
    </View>
  ) };
}
