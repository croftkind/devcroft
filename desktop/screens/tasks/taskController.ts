import { rowLabel, statuses, createTaskTabState } from "./taskPresentation";
import { batch, cleanup, computed, effect, signal, untracked, type ViewRef } from "nsh";
import {
  ContentHost,
  TaskHost,
  type ArtifactSummaryDto,
  type PullRequestDto,
  type TaskDetailDto,
  type SubtaskDto,
  type TaskSummaryDto,
  type TaskUpdateDto,
  type WorkspaceDto,
} from "devcroft/native";

export type TasksViewProps = {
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
  ) => void;
  onOpenSession: (sessionId: string, conversationId?: string) => void;
  onOpenArtifact: (artifactId: string, rev: number) => void;
  onOpenPullRequest: (pullRequestId: string) => void;
};

export type TaskController = ReturnType<typeof createTaskController>;

export function createTaskController(props: TasksViewProps) {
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
  let taskPane: ViewRef | undefined;

  return {
    taskGroups, collapsed, props, busy, newTask, search, filtersOpen, status, loading, listError,
    visibleTasks, openTask, runningTasks, comment, editable, run, confirmDelete, current, deleteTask,
    workspaceId, update, pullRequests, tasks, drafts, displayedTaskId, creating, inspectorDocked,
    mutationError, titleDraft, descriptionDraft, expansion, linking, archiveTask, linkOptionsError,
    artifacts, inspectorOpen, createTask, detailError,
    get taskPane() { return taskPane; },
    set taskPane(value: ViewRef | undefined) { taskPane = value; },
  };
}
