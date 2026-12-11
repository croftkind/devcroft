import { Scroll, View, batch, cleanup, computed, effect, signal, untracked } from "nsh";
import { Button, Checkbox, Dialog, MenuButton } from "nsh/base";
import type { JSX } from "nsh/jsx-runtime";
import {
  ContentHost, TaskHost, type ArtifactSummaryDto, type PullRequestDto, type TaskDetailDto,
  type TaskSummaryDto, type TaskUpdateDto, type WorkspaceDto,
} from "devcroft-next/native";
import { Input, Text, TextView } from "./fontScale";
import { artifactFormat } from "./ArtifactView";
import { formatRelativeTime, nextCommandId, taskStateToLabel, taskStatusColors } from "./hostUtils";
import { messageMarkdownClasses } from "./RichMessage";
import { pullRequestCheckSummary } from "./SessionPullRequests";
import { Icon, IconButton, Spinner, StatusDot, sidebarIconColor, sidebarTabClass, sidebarTabsClass, toolbarButtonClass } from "./workspaceUI";

const statuses = [
  { id: "todo", label: "To Do" },
  { id: "in_progress", label: "In Progress" },
  { id: "done", label: "Done" },
];
const statusFilters = [{ id: "all", label: "All" }, ...statuses, { id: "archived", label: "Archived" }];
const labelClass = "text-[12px] font-medium text-[#d6d6e2]";
const mutedClass = "text-[11px] text-[#90909f]";
const fieldClass = "min-w-0 rounded-lg border border-[#363641] bg-[#101015] px-2.5 text-[12px] text-[#e9e9f0] placeholder:text-[#757585]";
const primaryClass = "h-8 shrink-0 items-center justify-center rounded-lg bg-[#dce6ff] px-3 hover:bg-white disabled:opacity-45";
const cardClass = "min-w-0 flex-row items-center gap-2 rounded-lg border border-[#282830] bg-[#15151a]";
const rowLabel = (task: TaskSummaryDto) => `#${task.taskNumber} ${task.title}`;

function taskProgress(task: TaskSummaryDto) {
  const { subtaskDone, subtaskTotal, checklistDone, checklistTotal } = task.progress;
  const total = subtaskTotal + checklistTotal;
  return total ? `${subtaskDone + checklistDone}/${total}` : "";
}

function TaskSection(props: { title: string; action?: JSX.Element; children?: JSX.Element }) {
  return (
    <View class="gap-2.5 border-t border-[#26262e] pt-4">
      <View class="min-h-7 flex-row items-center justify-between gap-2">
        <Text class="text-[13px] font-semibold text-[#e0e0e9]">{props.title}</Text>
        {props.action}
      </View>
      {props.children}
    </View>
  );
}

export function TasksView(props: {
  workspace: WorkspaceDto;
  taskId: string;
  revision: number;
  width: number;
  sidebarOpen: boolean;
  sidebarHeader: JSX.Element;
  sidebarFooter: JSX.Element;
  onSidebarOpen: (open: boolean) => void;
  onSelect: (taskId: string) => void;
  onNewSession: (task: TaskSummaryDto) => void;
  onOpenSession: (sessionId: string, conversationId?: string) => void;
  onOpenArtifact: (artifactId: string, rev: number) => void;
  onOpenPullRequest: (pullRequestId: string) => void;
}) {
  const tasks = signal<TaskSummaryDto[]>([]);
  const detail = signal<TaskDetailDto | null>(null);
  const artifacts = signal<ArtifactSummaryDto[]>([]);
  const pullRequests = signal<PullRequestDto[]>([]);
  const search = signal("");
  const status = signal("all");
  const inspectorTab = signal<"subtasks" | "sessions" | "prs" | "artifacts">("subtasks");
  const inspectorOverride = signal<boolean | undefined>();
  const inspectorDocked = () => props.width >= 1140;
  const inspectorOpen = () => inspectorOverride() ?? inspectorDocked();
  const tree = signal(true);
  const loading = signal(true);
  const listError = signal("");
  const detailError = signal("");
  const linkOptionsError = signal("");
  const mutationError = signal("");
  const busy = signal(false);
  const refresh = signal(0);
  const newTaskTitle = signal<string | null>(null);
  const newSubtaskTitle = signal<string | null>(null);
  const titleDraft = signal<string | null>(null);
  const descriptionDraft = signal<string | null>(null);
  const comment = signal("");
  const confirmDelete = signal(false);
  const workspaceId = () => props.workspace.summary.workspaceId;
  const wide = () => props.width >= 1040;
  const current = computed(() => detail()?.summary.taskId === props.taskId ? detail() : null);
  const editable = () => !!current() && !current()?.summary.archivedAtMs && !busy();
  let disposed = false;
  cleanup(() => { disposed = true; });
  let latestDetailRead = 0;
  let appliedDetailRead = 0;

  const loadDetail = async (ws: string, taskId: string) => {
    const read = ++latestDetailRead;
    const canApply = () => !disposed && workspaceId() === ws && props.taskId === taskId && read > appliedDetailRead;
    try {
      const task = await TaskHost.get(ws, taskId);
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

  effect(() => {
    const ws = workspaceId();
    const selectedAtStart = untracked(() => props.taskId);
    props.revision;
    refresh();
    let active = true;
    listError.set("");
    void TaskHost.list(ws, true).then((list) => {
      if (!active) return;
      batch(() => {
        tasks.set(list);
        loading.set(false);
        if (selectedAtStart === props.taskId && !list.some((task) => task.taskId === selectedAtStart)) {
          props.onSelect(list.find((task) => !task.archivedAtMs)?.taskId ?? "");
        }
      });
    }, (error) => {
      if (!active) return;
      listError.set(String(error));
      loading.set(false);
    });
    return () => { active = false; };
  });

  effect(() => {
    const ws = workspaceId();
    const taskId = props.taskId;
    props.revision;
    detailError.set("");
    if (taskId) void loadDetail(ws, taskId);
  });

  effect(() => {
    const ws = workspaceId();
    props.revision;
    refresh();
    let active = true;
    linkOptionsError.set("");
    void Promise.allSettled([
      ContentHost.listArtifacts(ws), ContentHost.listPullRequests(ws, "", false, "", "", false, ""),
    ]).then(([artifactResult, prResult]) => {
      if (!active) return;
      if (artifactResult.status === "fulfilled") artifacts.set(artifactResult.value.filter((artifact) => !artifact.archived));
      if (prResult.status === "fulfilled") pullRequests.set(prResult.value);
      if (artifactResult.status === "rejected" || prResult.status === "rejected") {
        linkOptionsError.set("Could not load artifacts or pull requests.");
      }
    });
    return () => { active = false; };
  });

  effect(() => {
    props.taskId;
    newSubtaskTitle.set(null);
    titleDraft.set(null);
    descriptionDraft.set(null);
    comment.set("");
    mutationError.set("");
    confirmDelete.set(false);
  });

  const visibleTasks = computed(() => {
    const needle = search().trim().toLowerCase();
    const filter = status();
    const list = tasks().filter((task) => {
      if (filter === "archived" ? !task.archivedAtMs : task.archivedAtMs) return false;
      return (filter === "all" || filter === "archived" || task.status === filter)
        && (!needle || rowLabel(task).toLowerCase().includes(needle));
    });
    if (!tree()) return list.map((task) => ({ task, depth: 0, group: task.status }));
    const ids = new Set(list.map((task) => task.taskId));
    const children = new Map<string, TaskSummaryDto[]>();
    for (const task of list) {
      const parent = ids.has(task.parentTaskId) ? task.parentTaskId : "";
      const siblings = children.get(parent) ?? [];
      siblings.push(task);
      children.set(parent, siblings);
    }
    const rows: { task: TaskSummaryDto; depth: number; group: string }[] = [];
    const append = (parent: string, depth: number, group?: string) => {
      for (const task of children.get(parent) ?? []) {
        rows.push({ task, depth, group: group ?? task.status });
        append(task.taskId, depth + 1, group ?? task.status);
      }
    };
    append("", 0);
    return rows;
  });

  const taskGroups = computed(() => {
    const rows = visibleTasks();
    if (status() === "archived") return [{ id: "archived", label: "Archived", rows }];
    return statuses.map((group) => ({ ...group, rows: rows.filter((row) => row.group === group.id) }))
      .filter((group) => group.rows.length);
  });

  const prsByTask = computed(() => {
    const grouped = new Map<string, PullRequestDto[]>();
    for (const pr of pullRequests()) {
      for (const taskId of pr.taskIds) {
        const list = grouped.get(taskId) ?? [];
        list.push(pr);
        grouped.set(taskId, list);
      }
    }
    return grouped;
  });
  const runningTasks = computed(() => new Set(props.workspace.sessions
    .filter((session) => session.runningThreadCount > 0)
    .flatMap((session) => session.linkedTasks.map((task) => task.taskId))));

  const openTask = (taskId: string) => {
    props.onSelect(taskId);
    if (!wide()) props.onSidebarOpen(false);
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

  const update = (taskId: string, changes: TaskUpdateDto, onDone?: () => void) =>
    run((ws) => TaskHost.update(nextCommandId("update-task"), ws, taskId, changes), onDone);

  const createTask = (title: string | null, asSubtask: boolean) => {
    const trimmed = title?.trim();
    if (!trimmed) return;
    void run(async (ws, taskId) => {
      const created = await TaskHost.create(nextCommandId("create-task"), ws, trimmed, [], asSubtask ? taskId : undefined);
      if (disposed || workspaceId() !== ws) return;
      if (asSubtask) {
        if (props.taskId === taskId) newSubtaskTitle.set(null);
      } else {
        newTaskTitle.set(null);
        search.set("");
        status.set("all");
        openTask(created.taskId);
      }
    });
  };

  const archiveTask = () => {
    const task = current()?.summary;
    if (!task) return;
    void run((ws) => TaskHost.archive(nextCommandId("archive-task"), ws, task.taskId, !task.archivedAtMs), () =>
      status.set(task.archivedAtMs ? "all" : "archived"));
  };
  const deleteTask = () => void run(async (ws, taskId) => {
    if (!await TaskHost.delete(nextCommandId("delete-task"), ws, taskId)) throw new Error("Task no longer exists.");
  }, () => {
    confirmDelete.set(false);
    detail.set(null);
    props.onSelect("");
    props.onSidebarOpen(true);
  });

  const TaskForm = (form: { subtask: boolean }) => {
    const value = form.subtask ? newSubtaskTitle : newTaskTitle;
    const label = form.subtask ? "Subtask title" : "New task title";
    return (
      <View class="flex-row items-center gap-1.5">
        <Input autoFocus accessibilityLabel={label} placeholder={label} class={`${fieldClass} h-8 flex-1`}
          value={value() ?? ""} onChange={({ value: next }) => value.set(next)}
          onSubmit={() => createTask(value(), form.subtask)} readonly={busy()} />
        <Button class={toolbarButtonClass} disabled={busy() || !value()?.trim()}
          accessibilityLabel={form.subtask ? "Create subtask" : "Create task"} onPress={() => createTask(value(), form.subtask)}>
          <Text class={labelClass}>Add</Text>
        </Button>
        <IconButton icon="close" label={`Cancel ${form.subtask ? "subtask" : "new task"}`} size={12} onPress={() => value.set(null)} />
      </View>
    );
  };

  const TaskList = () => (
    <View accessibilityLabel="Task list" class={`min-h-0 shrink-0 border-r border-[#26262e] bg-[#101014] ${wide() ? "w-[310px]" : "flex-1"}`}>
      {props.sidebarHeader}
      <View class="gap-2 border-b border-[#25252c] px-3 pb-2.5 pt-1.5">
        <View class="flex-row items-center justify-between">
          <Text class="text-[14px] font-semibold text-[#efeff4]">Tasks</Text>
          <IconButton icon="plus" size={14} label="New Task" onPress={() => newTaskTitle.set("")} />
        </View>
        {newTaskTitle() !== null && <TaskForm subtask={false} />}
        <Input accessibilityLabel="Search tasks" placeholder="Search tasks…" value={search()}
          onChange={({ value }) => search.set(value)} class={`${fieldClass} h-8`} />
        <View class="flex-row items-center gap-2">
          <MenuButton accessibilityLabel="Filter task status" class={toolbarButtonClass}
            items={statusFilters.map((entry) => ({ ...entry, checked: status() === entry.id }))}
            onSelect={({ id }) => status.set(id)}>
            <Text class={labelClass}>{statusFilters.find((entry) => entry.id === status())?.label}</Text>
            <Icon name="chevron" size={10} />
          </MenuButton>
          <Button selected={tree()} accessibilityLabel="Toggle task hierarchy" class={toolbarButtonClass} onPress={() => tree.update((value) => !value)}>
            <Icon name="layers" size={12} />
            <Text class={labelClass}>{tree() ? "Hierarchy" : "Flat list"}</Text>
          </Button>
        </View>
      </View>
      <Scroll class="min-h-0 flex-1" contentClass="gap-1 p-2">
        {loading() && <Spinner />}
        {!!listError() && <Text role="alert" class="px-2 py-2 text-[12px] text-[#f2a8ac]">{listError()}</Text>}
        {!loading() && !listError() && !visibleTasks().length && (
          <Text class="px-2 py-2 text-[12px] text-[#9393a3]">{status() === "all" && !search() ? "No tasks yet." : "No matching tasks."}</Text>
        )}
        {taskGroups().map(({ label, rows }) => (
          <View class="gap-1">
            <Text class="px-2 pb-0.5 pt-1 text-[11px] font-semibold text-[#a1a1a7]">{label}</Text>
            {rows.map(({ task, depth }) => (
              <Button accessibilityLabel={`Open task ${rowLabel(task)}`} selected={props.taskId === task.taskId}
                class="min-w-0 flex-row items-start gap-2 rounded-lg px-2 py-2 hover:bg-[#1b1b22] selected:bg-[#222d44]"
                style={{ marginLeft: Math.min(depth, 6) * 11 }} onPress={() => openTask(task.taskId)}>
                <View class="pt-1"><StatusDot color={taskStatusColors[taskStateToLabel(task.status)]} /></View>
                <View class="min-w-0 flex-1 gap-1">
                  <View class="flex-row items-start gap-1.5">
                    <Text class="shrink-0 font-mono text-[11px] text-[#95acd6]">#{task.taskNumber}</Text>
                    <Text class="min-w-0 flex-1 line-clamp-2 text-[12px] font-medium text-[#e7e7ef]">{task.title}</Text>
                    {runningTasks().has(task.taskId) && <View accessibilityLabel="Agent running" class="pt-1"><StatusDot color="#79a9ff" /></View>}
                  </View>
                  {(taskProgress(task) || (prsByTask().get(task.taskId)?.length ?? 0) > 0) ? (
                    <View class="flex-row flex-wrap gap-x-2 gap-y-1">
                      {!!taskProgress(task) && <Text accessibilityLabel={`Progress ${taskProgress(task)}`} class={mutedClass}>{taskProgress(task)}</Text>}
                      {(prsByTask().get(task.taskId) ?? []).map((pr) => (
                        <Text class="rounded bg-[#1c2536] px-1 font-mono text-[10px] text-[#abc2ee]">PR #{pr.prNumber}</Text>
                      ))}
                    </View>
                  ) : null}
                </View>
              </Button>
            ))}
          </View>
        ))}
      </Scroll>
      {props.width >= 800 && props.sidebarFooter}
    </View>
  );

  const TaskDetail = (pane: { task: TaskDetailDto }) => {
    const task = () => pane.task;
    const summary = () => task().summary;
    const unlinkedArtifacts = () => artifacts().filter((artifact) => !task().artifacts.some((link) => link.artifactId === artifact.artifactId));
    const unlinkedPrs = () => pullRequests().filter((pr) => !task().pullRequests.some((link) => link.pullRequestId === pr.pullRequestId));
    const unlinkedSessions = () => props.workspace.sessions
      .filter((session) => session.cleanupPhase === "active" && !task().sessions.some(({ sessionId }) => sessionId === session.sessionId));
    const tabs = [
      { id: "subtasks", label: "Subtasks", icon: "checkCircle", count: () => `${task().subtasks.filter(({ status }) => status === "done").length}/${task().subtasks.length}` },
      { id: "sessions", label: "Sessions", icon: "bubble", count: () => task().sessions.length },
      { id: "prs", label: "Pull Requests", icon: "branch", count: () => task().pullRequests.length },
      { id: "artifacts", label: "Artifacts", icon: "layers", count: () => task().artifacts.length },
    ] as const;
    return (
      <>
        <View class="h-10 shrink-0 flex-row items-center gap-1 border-b border-[#303032] px-3">
          <IconButton icon="panelLeft" size={14} label={props.sidebarOpen ? "Hide task list" : "Show task list"}
            onPress={() => props.onSidebarOpen(!props.sidebarOpen)} />
          <Text class={labelClass}>Tasks</Text>
          <View class="flex-1" />
          <MenuButton accessibilityLabel="Task status" disabled={!editable()} class={toolbarButtonClass}
            items={statuses.map((entry) => ({ ...entry, checked: summary().status === entry.id }))}
            onSelect={({ id }) => void update(summary().taskId, { status: id })}>
            <StatusDot color={taskStatusColors[taskStateToLabel(summary().status)]} />
            <Text class={labelClass}>{taskStateToLabel(summary().status)}</Text>
          </MenuButton>
          {!!summary().archivedAtMs && <Text class={mutedClass}>Archived</Text>}
          {!summary().archivedAtMs && (
            <Button accessibilityLabel="New session from task" disabled={busy()} class={primaryClass}
              onPress={() => props.onNewSession(summary())}>
              <Text class="text-[12px] font-semibold text-[#151d2c]">+ New Session</Text>
            </Button>
          )}
          <MenuButton accessibilityLabel="Task actions" class={toolbarButtonClass} disabled={busy()}
            items={[{ id: "archive", label: summary().archivedAtMs ? "Restore task" : "Archive task" }, { id: "delete", label: "Delete task" }]}
            onSelect={({ id }) => id === "archive" ? archiveTask() : confirmDelete.set(true)}>
            <Icon name="more" size={15} />
          </MenuButton>
          <IconButton label="Toggle task inspector" icon="panelRight" size={15} selected={inspectorOpen()}
            onPress={() => inspectorOverride.set(!inspectorOpen())} />
        </View>
        <View class="relative min-h-0 min-w-0 flex-1 flex-row">
          <Scroll accessibilityLabel="Task detail" class="min-h-0 min-w-0 flex-1" contentClass="items-center px-5 py-4">
            <View class="w-full max-w-[760px] gap-5">
              <View class="gap-2.5">
                <Text class="font-mono text-[12px] text-[#8fa8d7]">#{summary().taskNumber}</Text>
                {titleDraft() === null ? (
                  <Button class="flex-row items-center gap-2 self-start rounded-lg px-1 hover:bg-[#17171e]"
                    accessibilityLabel="Edit task title" disabled={!editable()} onPress={() => titleDraft.set(summary().title)}>
                    <Text class="min-w-0 shrink text-[24px] font-semibold text-[#f1f1f6]">{summary().title}</Text>
                    {editable() && <Icon name="edit" size={13} color="#8a8a9e" />}
                  </Button>
                ) : (
                  <View class="flex-row items-center gap-2">
                    <Input class={`${fieldClass} h-9 flex-1`} autoFocus accessibilityLabel="Task title" value={titleDraft() ?? ""}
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
              {!!mutationError() && <Text role="alert" class="text-[12px] text-[#f2a8ac]">{mutationError()}</Text>}
              <TaskSection title="Description" action={editable() && descriptionDraft() === null ? (
                <Button class={toolbarButtonClass} onPress={() => descriptionDraft.set(task().description)}><Text class={labelClass}>Edit description</Text></Button>
              ) : undefined}>
                {descriptionDraft() !== null ? (
                  <View class="gap-2">
                    <Input accessibilityLabel="Task description" class={`${fieldClass} min-h-[90px] py-2`} multiline autoFocus
                      value={descriptionDraft() ?? ""} readonly={busy()} onChange={({ value }) => descriptionDraft.set(value)} />
                    <View class="flex-row gap-2">
                      <Button class={toolbarButtonClass} disabled={busy()}
                        onPress={() => void update(summary().taskId, { description: descriptionDraft() ?? "" }, () => descriptionDraft.set(null))}>
                        <Text class={labelClass}>Save description</Text>
                      </Button>
                      <Button class={toolbarButtonClass} onPress={() => descriptionDraft.set(null)}><Text class={labelClass}>Cancel</Text></Button>
                    </View>
                  </View>
                ) : task().description ? (
                  <TextView selectable class="text-[#dadae7]" classes={messageMarkdownClasses}
                    markdown={task().description} options={{ html: false, math: false }}
                    onTaskPress={editable() ? ({ index, checked }) => {
                      const description = TaskHost.setChecklistItem(task().description, index, checked);
                      if (description !== task().description) void update(summary().taskId, { description });
                    } : undefined} />
                ) : <Text class={mutedClass}>No description.</Text>}
              </TaskSection>
              <TaskSection title="Comments & activity">
                {task().comments.map((entry) => (
                  <View class="gap-1.5 rounded-lg border border-[#282830] bg-[#15151a] px-3 py-2.5">
                    <View class="flex-row flex-wrap items-center gap-2">
                      <Text class={labelClass}>{entry.authorLabel || (entry.authorKind === "agent" ? "Agent" : entry.authorKind === "system" ? "System" : "You")}</Text>
                      <Text class={mutedClass}>{formatRelativeTime(entry.createdAtMs)}</Text>
                      {!!entry.sessionId && (
                        <Button class="rounded px-1 hover:bg-[#252533]" onPress={() => props.onOpenSession(entry.sessionId, entry.conversationId)}>
                          <Text class="text-[11px] text-[#a4baf0]">Open source session</Text>
                        </Button>
                      )}
                    </View>
                    <TextView selectable class="text-[#dadae7]" classes={messageMarkdownClasses} markdown={entry.body} options={{ html: false, math: false }} />
                  </View>
                ))}
                {!task().comments.length && <Text class={mutedClass}>No comments yet.</Text>}
                {!summary().archivedAtMs && (
                  <View class="gap-2">
                    <Input accessibilityLabel="Task comment" placeholder="Write a comment…" class={`${fieldClass} min-h-[62px] py-2`}
                      multiline value={comment()} readonly={busy()} onChange={({ value }) => comment.set(value)} />
                    <Button class={`${toolbarButtonClass} self-end`} disabled={busy() || !comment().trim()}
                      onPress={() => void run((ws, taskId) => TaskHost.addComment(nextCommandId("comment-task"), ws, taskId, comment().trim()), () => comment.set(""))}>
                      <Text class={labelClass}>Add comment</Text>
                    </Button>
                  </View>
                )}
              </TaskSection>
            </View>
          </Scroll>
          {inspectorOpen() && (
            <View accessibilityLabel="Task inspector"
              class={`min-h-0 w-[322px] max-w-full shrink-0 border-l border-[#303032] bg-[#1c1c1e] ${inspectorDocked() ? "" : "absolute bottom-0 right-0 top-0 z-10 shadow-xl"}`}>
              <View role="toolbar" accessibilityLabel="Task inspector tabs"
                class={`${sidebarTabsClass} mx-2 my-2`}>
                {tabs.map(({ id, label, icon, count }) => (
                  <Button accessibilityLabel={`${label} task tab`} class={sidebarTabClass}
                    selected={inspectorTab() === id} onPress={() => inspectorTab.set(id)}>
                    <Icon name={icon} size={13} color={inspectorTab() === id ? "#d9d9e0" : sidebarIconColor} />
                    <Text class={`text-[10px] ${inspectorTab() === id ? "text-[#d9d9e0]" : "text-[#858591]"}`}>{count()}</Text>
                  </Button>
                ))}
              </View>
              <Scroll class="min-h-0 flex-1" contentClass="gap-2 px-3 py-2" scrollbar={false}>
                {inspectorTab() === "subtasks" && (
                  <TaskSection title="Subtasks" action={editable() ? (
                    <Button class={toolbarButtonClass} onPress={() => newSubtaskTitle.set("")}><Text class={labelClass}>+ Add subtask</Text></Button>
                  ) : undefined}>
                    {newSubtaskTitle() !== null && <TaskForm subtask />}
                    {task().subtasks.map((subtask) => (
                      <View class={`${cardClass} px-2.5 py-1`}>
                        <Checkbox accessibilityLabel={`Mark ${rowLabel(subtask)} ${subtask.status === "done" ? "to do" : "done"}`}
                          disabled={!editable()} checked={subtask.status === "done"}
                          class="shrink-0 rounded p-1.5 hover:bg-[#23232b]"
                          indicatorClass="h-4 w-4 items-center justify-center rounded border border-[#656575] checked:border-[#6384bc] checked:bg-[#33507c]"
                          indicator={subtask.status === "done" ? <Icon name="check" size={11} color="#ffffff" /> : undefined}
                          onChange={({ checked }) => void update(subtask.taskId, { status: checked ? "done" : "todo" })} />
                        <Button class="min-w-0 flex-1 justify-center py-1.5" onPress={() => openTask(subtask.taskId)}>
                          <Text class={labelClass}>{rowLabel(subtask)}</Text>
                        </Button>
                      </View>
                    ))}
                    {!task().subtasks.length && newSubtaskTitle() === null && <Text class={mutedClass}>No subtasks.</Text>}
                  </TaskSection>
                )}
                {inspectorTab() === "artifacts" && (
                  <TaskSection title="Artifacts" action={editable() ? (
                    <MenuButton accessibilityLabel="Link artifact" class={toolbarButtonClass} disabled={!unlinkedArtifacts().length}
                      items={unlinkedArtifacts().map((artifact) => ({ id: artifact.artifactId, label: artifact.title }))}
                      onSelect={({ id }) => void run((ws, taskId) => TaskHost.linkArtifact(nextCommandId("link-artifact"), ws, taskId, id))}>
                      <Text class={labelClass}>+ Link artifact</Text>
                    </MenuButton>
                  ) : undefined}>
                    {task().artifacts.map((artifact) => (
                      <View class={`${cardClass} pr-2`}>
                        <Button class="min-w-0 flex-1 flex-row items-center gap-2 px-2.5 py-2" onPress={() => props.onOpenArtifact(artifact.artifactId, artifact.latestRev)}>
                          <Icon name="layers" size={13} color="#9baee0" />
                          <View class="min-w-0 flex-1">
                            <Text class={labelClass}>{artifact.title}</Text>
                            <Text class={mutedClass}>{artifactFormat(artifact.mimeType)} · Revision {artifact.latestRev}</Text>
                          </View>
                        </Button>
                        {editable() && <IconButton label={`Unlink artifact ${artifact.title}`} icon="close" size={12}
                          onPress={() => void run((ws, taskId) => TaskHost.unlinkArtifact(nextCommandId("unlink-artifact"), ws, taskId, artifact.artifactId, artifact.relation))} />}
                      </View>
                    ))}
                    {!task().artifacts.length && <Text class={mutedClass}>No linked artifacts.</Text>}
                  </TaskSection>
                )}
                {inspectorTab() === "prs" && (
                  <TaskSection title="Pull requests" action={editable() ? (
                    <MenuButton accessibilityLabel="Link pull request" class={toolbarButtonClass} disabled={!unlinkedPrs().length}
                      items={unlinkedPrs().map((pr) => ({ id: pr.pullRequestId, label: `${pr.repoName} #${pr.prNumber} ${pr.title}` }))}
                      onSelect={({ id }) => void run((ws, taskId) => TaskHost.linkPullRequest(nextCommandId("link-pr"), ws, taskId, id))}>
                      <Text class={labelClass}>+ Link PR</Text>
                    </MenuButton>
                  ) : undefined}>
                    {task().pullRequests.map((pr) => (
                      <View class={`${cardClass} pr-2`}>
                        <Button class="min-w-0 flex-1 flex-row items-center gap-2 px-2.5 py-2" onPress={() => props.onOpenPullRequest(pr.pullRequestId)}>
                          <Icon name="branch" size={13} color="#8ccab5" />
                          <View class="min-w-0 flex-1">
                            <Text class={labelClass}>#{pr.prNumber} {pr.title}</Text>
                            <Text class={mutedClass}>{pr.repoName} · {pr.state} · {pullRequestCheckSummary(pr.checksJson)}</Text>
                          </View>
                        </Button>
                        {editable() && <IconButton label={`Unlink PR #${pr.prNumber}`} icon="close" size={12}
                          onPress={() => void run((ws, taskId) => TaskHost.unlinkPullRequest(nextCommandId("unlink-pr"), ws, taskId, pr.pullRequestId))} />}
                      </View>
                    ))}
                    {!task().pullRequests.length && <Text class={mutedClass}>No linked pull requests.</Text>}
                    {!!linkOptionsError() && <Text class="text-[11px] text-[#f2a8ac]">{linkOptionsError()}</Text>}
                  </TaskSection>
                )}
                {inspectorTab() === "sessions" && (
                  <TaskSection title="Sessions" action={editable() ? (
                    <View class="flex-row items-center gap-1">
                      <MenuButton accessibilityLabel="Link session to task" class={toolbarButtonClass} disabled={!unlinkedSessions().length}
                        items={unlinkedSessions().map(({ sessionId, title }) => ({ id: sessionId, label: title }))}
                        onSelect={({ id }) => void run((ws, taskId) => TaskHost.linkSession(nextCommandId("link-session"), ws, id, taskId))}>
                        <Text class={labelClass}>Link</Text>
                      </MenuButton>
                      <Button accessibilityLabel="New linked session" class={toolbarButtonClass} onPress={() => props.onNewSession(summary())}>
                        <Text class={labelClass}>New</Text>
                      </Button>
                    </View>
                  ) : undefined}>
                    {task().sessions.map((session) => {
                      const state = session.pendingApprovalCount > 0 ? "Waiting for approval" : session.blockerCount > 0 ? "Blocked"
                        : session.runningThreadCount > 0 ? "Running" : session.cleanupPhase === "archived" ? "Archived" : "Idle";
                      return (
                        <View class={`${cardClass} pr-2`}>
                          <Button class="min-w-0 flex-1 flex-row items-center gap-2 px-2.5 py-2" onPress={() => props.onOpenSession(session.sessionId)}>
                            <StatusDot color={state === "Running" ? "#79a9ff" : state === "Waiting for approval" || state === "Blocked" ? "#eab854" : "#838393"} />
                            <Text class={`${labelClass} min-w-0 flex-1`}>{session.title}</Text>
                            <Text class={mutedClass}>{state}</Text>
                          </Button>
                          {editable() && <IconButton label={`Unlink session ${session.title}`} icon="close" size={12}
                            onPress={() => void run((ws, taskId) => TaskHost.unlinkSession(nextCommandId("unlink-session"), ws, session.sessionId, taskId))} />}
                        </View>
                      );
                    })}
                    {!task().sessions.length && <Text class={mutedClass}>No linked sessions.</Text>}
                  </TaskSection>
                )}
              </Scroll>
            </View>
          )}
        </View>
      </>
    );
  };

  return (
    <View accessibilityLabel="Tasks view" class="min-h-0 min-w-0 flex-1 flex-row">
      {(props.sidebarOpen || (!wide() && !props.taskId)) && <TaskList />}
      {(wide() || (!props.sidebarOpen && !!props.taskId)) && (
        <View class="min-h-0 min-w-0 flex-1 bg-[#0e0e12]">
          {!!detailError() && <Text role="alert" class="p-4 text-[12px] text-[#f2a8ac]">{detailError()}</Text>}
          {current() ? <TaskDetail task={current()!} /> : (
            <View class="flex-1 items-center justify-center gap-2 p-4">
              {!props.sidebarOpen && <Button class={toolbarButtonClass} onPress={() => props.onSidebarOpen(true)}>
                <Text class={labelClass}>Show task list</Text>
              </Button>}
              {props.taskId && !detailError() ? <Spinner /> : <Text class={mutedClass}>Select a task or create one.</Text>}
            </View>
          )}
        </View>
      )}
      {confirmDelete() && current() && (
        <Dialog accessibilityLabel="Delete task confirmation" animation="fade" backdropClass="bg-[#000000ba]"
          class="absolute inset-0 items-center justify-center" closeOnBackdropPress={false}
          onOpenChange={({ open }) => { if (!open && !busy()) confirmDelete.set(false); }}>
          <View class="w-[360px] gap-3 rounded-xl border border-[#363640] bg-[#17171d] p-4">
            <Text class="text-[15px] font-semibold text-[#f0f0f6]">Delete task #{current()!.summary.taskNumber}?</Text>
            <Text class={mutedClass}>This permanently deletes the task and all its subtasks, including their comments and links.</Text>
            {!!mutationError() && <Text role="alert" class="text-[12px] text-[#f2a8ac]">{mutationError()}</Text>}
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
  );
}
