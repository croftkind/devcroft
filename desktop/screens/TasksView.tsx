import { registerPane } from "./navigation/paneRegistry";
import { registerShortcutScope, setActivePane } from "./navigation/navigationStore";
import { PaneFocusRing } from "./navigation/PaneFocusRing";
import { CreateTaskDialog } from "./CreateTaskDialog";
import { Canvas, keymap, Scroll, View, batch, cleanup, computed, effect, signal, untracked, type InputRef, type ScrollRef, type ViewRef } from "nsh";
import { Button, Checkbox, Collapsible, Dialog, MenuButton } from "nsh/base";
import type { JSX } from "nsh/jsx-runtime";
import {
  ContentHost, TaskHost, type ArtifactSummaryDto, type PullRequestDto, type TaskDetailDto, type SubtaskDto,
  type TaskSummaryDto, type TaskUpdateDto, type WorkspaceDto,
} from "devcroft-next/native";
import { Input, Text, TextView } from "./fontScale";
import { artifactFormat } from "./ArtifactView";
import { formatRelativeTime, nextCommandId, taskStateToLabel, taskStatusColors } from "./hostUtils";
import { messageMarkdownClasses } from "./RichMessage";
import { pullRequestCheckSummary } from "./SessionPullRequests";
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
const taskMarkdown = {
  ...messageMarkdownClasses,
  root: "gap-3 text-[14px]",
  paragraph: "m-0 text-[14px] leading-[23px] text-[#d0d0da]",
  code: "rounded border border-[#242429] bg-[#151518] font-mono text-[12px] text-[#e1e1e8]",
};
const pill = `${headerPillButtonClass} disabled:opacity-45`;
const cardClass = "min-w-0 flex-row items-center gap-1 rounded-md hover:bg-[#1a1a21]";
const rowLabel = (task: Pick<TaskSummaryDto, "taskNumber" | "title">) => `#${task.taskNumber} ${task.title}`;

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

function TaskSection(props: { title: string; count: string | number; action?: JSX.Element; children?: JSX.Element }) {
  const populated = computed(() => props.count !== 0);
  const open = signal(populated());
  effect(() => open.set(populated()));
  return (
    <Collapsible open={open()} class={`${inspectorCardClass} ${populated() ? "" : "bg-[#0c0d11a6]"}`}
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
    expanded: signal(new Set<string>()),
    activeSection: signal(""),
    drafts: signal<Record<string, { title: string; description: string }>>({}),
  };
}

export function TasksView(props: {
  tab: ReturnType<typeof createTaskTabState>;
  workspace: WorkspaceDto;
  taskId: string;
  revision: number;
  width: number;
  sidebarOpen: boolean;
  onSidebar?: (slot: SidebarSlot | null, owner?: SidebarSlot) => void;
  onCenterHeader?: (slot: CenterHeaderSlot | null, owner?: CenterHeaderSlot) => void;
  onRightPane?: (slot: RightPaneSlot | null, owner?: RightPaneSlot) => void;
  onSidebarOpen: (open: boolean) => void;
  onSelect: (taskId: string) => void;
  onNewSession: (task: TaskSummaryDto) => void;
  onOpenSession: (sessionId: string, conversationId?: string) => void;
  onOpenArtifact: (artifactId: string, rev: number) => void;
  onOpenPullRequest: (pullRequestId: string) => void;
}) {
  const { tasks, detail, loading, search, filtersOpen, collapsed, status, comment } = props.tab;
  const creating = signal<"task" | "subtask" | null>(null);
  const { titleDraft, descriptionDraft, expanded, activeSection, drafts } = props.tab;
  const artifacts = signal<ArtifactSummaryDto[]>([]);
  const pullRequests = signal<PullRequestDto[]>([]);
  const inspectorOverride = signal<boolean | undefined>();
  const inspectorDocked = () => props.width >= 1024;
  const inspectorOpen = () => inspectorOverride() ?? inspectorDocked();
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
          props.onSelect(list.find((task) => !task.parentTaskId && !task.archivedAtMs)?.taskId ?? "");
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
    if (props.tab.draftTaskId === props.taskId) return;
    props.tab.draftTaskId = props.taskId;
    comment.set("");
    expanded.set(new Set());
    activeSection.set("");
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

  const update = (taskId: string, changes: TaskUpdateDto, onDone?: () => void) =>
    run((ws) => TaskHost.update(nextCommandId("update-task"), ws, taskId, changes), onDone);

  const createTask = (title: string, description: string) => {
    const asSubtask = creating() === "subtask";
    void run(async (ws, taskId) => {
      const created = await TaskHost.create(nextCommandId("create-task"), ws, title, description, [], asSubtask ? taskId : undefined);
      if (disposed || workspaceId() !== ws) return;
      if (asSubtask) {
        if (props.taskId === taskId) {
          creating.set(null);
          expanded.update((ids) => new Set(ids).add(created.taskId));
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
    void run((ws) => TaskHost.archive(nextCommandId("archive-task"), ws, task.taskId, !task.archivedAtMs), () => {
      if (!task.parentTaskId) status.set(task.archivedAtMs ? "all" : "archived");
    });
  };
  const deleteTask = () => void run(async (ws, taskId) => {
    if (!await TaskHost.delete(nextCommandId("delete-task"), ws, taskId)) throw new Error("Task no longer exists.");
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
          <Text class="font-mono text-[10px] text-dev-placeholder">⌘K</Text>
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
      <Scroll class="min-h-0 flex-1" contentClass="gap-2 px-1.5 pt-1.5 pb-14">
        {loading() && <Spinner />}
        {!!listError() && <Text role="alert" class="px-2 py-2 text-[12px] text-dev-error-label">{listError()}</Text>}
        {!loading() && !listError() && !visibleTasks().length && (
          <Text class="px-2 py-2 text-[12px] text-[#9393a3]">{status() === "all" && !search() ? "No tasks yet." : "No matching tasks."}</Text>
        )}
        {taskGroups().map(({ id, label, rows }) => (
          <View class="gap-0.5">
            <Button accessibilityLabel={`Toggle ${label} tasks`} class="h-7 flex-row items-center gap-1.5 rounded px-1 hover:bg-[#19191f]"
              onPress={() => collapsed.update((prev) => {
                const next = new Set(prev);
                if (next.has(id)) next.delete(id);
                else next.add(id);
                return next;
              })}>
              <Icon name={collapsed().has(id) ? "right" : "chevron"} size={10} color="#70707c" />
              <Icon name={id === "done" ? "checkCircle" : "circle"} size={12} color={taskStatusColors[taskStateToLabel(id)]} />
              <Text class="text-[10px] font-semibold uppercase tracking-[0.8px] text-dev-subtle">{label}</Text>
              <Text class="font-mono text-[10px] text-[#676775]">{rows.length}</Text>
            </Button>
            {!collapsed().has(id) && rows.map((task) => (
              <Button accessibilityLabel={`Open task ${rowLabel(task)}`} selected={props.taskId === task.taskId}
                class="min-h-8 min-w-0 flex-row items-start gap-2 rounded-[10px] px-2 py-1.5 hover:bg-[#ffffff0e] selected:bg-[#ffffff1c]"
                onPress={() => openTask(task.taskId)}>
                <TaskProgress task={task} />
                <Text class="min-w-0 flex-1 line-clamp-2 text-[12.5px] leading-[17px] font-medium text-[#dbdbe2]"
                  style={task.status === "done" ? { textDecorationLine: "line-through", color: "#858594" } : undefined}>{task.title}</Text>
                {runningTasks().has(task.taskId) && <View accessibilityLabel="Agent running"><StatusDot color="#79a9ff" /></View>}
              </Button>
            ))}
          </View>
        ))}
      </Scroll>
    </View>
  );

  effect(() => registerPane({
    id: "sidebar",
    isVisible: () => props.sidebarOpen,
    focusFilter: () => {
      taskSearch?.focus();
      return true;
    },
  }));
  const sidebarSlot: SidebarSlot = {
    pane: () => "sidebar",
    render: () => <TaskListBody />,
  };
  props.onSidebar?.(sidebarSlot);
  cleanup(() => props.onSidebar?.(null, sidebarSlot));

  const submitComment = () => {
    const body = comment().trim();
    if (!body || !editable()) return;
    void run((ws, taskId) => TaskHost.addComment(nextCommandId("comment-task"), ws, taskId, body), () => comment.set(""));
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
      markdown={item.body} options={{ html: false, math: false }}
      onTaskPress={editable() ? ({ index, checked }) => {
        const description = TaskHost.setChecklistItem(item.body, index, checked);
        if (description !== item.body) void update(item.taskId, { description });
      } : undefined} />
  );

  const linkedPrs = (id: string) => pullRequests().filter((pr) => pr.taskIds.includes(id));
  const criteria = (id: string) => {
    const progress = tasks().find((item) => item.taskId === id)?.progress;
    return progress?.checklistTotal ? `${progress.checklistDone}/${progress.checklistTotal}` : "";
  };

  const SubtaskCheck = (item: { subtask: SubtaskDto; main?: boolean }) => (
    <Checkbox accessibilityLabel={`${item.main ? "Card: " : ""}Mark ${rowLabel(item.subtask)} ${item.subtask.status === "done" ? "to do" : "done"}`}
      disabled={!editable()} checked={item.subtask.status === "done"}
      class="shrink-0 rounded-full hover:bg-[#23232b]"
      indicatorClass={`${item.main ? "h-3.5 w-3.5" : "h-3 w-3"} items-center justify-center rounded-full border border-[#4a4a53] checked:border-[#489c75] checked:bg-[#19382e]`}
      indicator={item.subtask.status === "done" ? <Icon name="check" size={9} color="#61c797" /> : undefined}
      onChange={({ checked }) => void update(item.subtask.taskId, { status: checked ? "done" : "todo" })} />
  );

  const SubtaskBody = (item: { subtask: SubtaskDto }) => {
    const id = item.subtask.taskId;
    const draft = () => drafts()[id];
    const editing = computed(() => !!draft());
    const edit = (change: Partial<{ title: string; description: string }>) => drafts.update((prev) => ({
      ...prev, [id]: { ...(prev[id] ?? { title: item.subtask.title, description: item.subtask.description }), ...change },
    }));
    const cancel = () => drafts.update(({ [id]: removed, ...rest }) => rest);
    const available = () => pullRequests().filter((pr) => !pr.taskIds.includes(id));
    return (
      <View class="gap-3 border-t border-[#222228] p-3.5">
        {editing() ? (
          <View class="gap-2">
            <Input accessibilityLabel="Subtask name" class={`${fieldClass} h-8`} value={draft().title}
              readonly={busy()} onChange={({ value }) => edit({ title: value })} />
            <Input accessibilityLabel="Subtask description" placeholder="Markdown details and acceptance criteria…"
              multiline class={`${fieldClass} min-h-[100px] py-2`} value={draft().description}
              readonly={busy()} onChange={({ value }) => edit({ description: value })} />
            <View class="flex-row gap-2">
              <Button class={toolbarButtonClass} disabled={!editable() || !draft().title.trim()}
                onPress={() => void update(id, { title: draft().title.trim(), description: draft().description }, cancel)}>
                <Text class={labelClass}>Save subtask</Text>
              </Button>
              <Button class={toolbarButtonClass} disabled={busy()} onPress={cancel}><Text class={mutedClass}>Cancel</Text></Button>
            </View>
          </View>
        ) : item.subtask.description ? (
          <Description taskId={id} body={item.subtask.description} />
        ) : <Text class={mutedClass}>No description.</Text>}
        {linkedPrs(id).map((pr) => (
          <View class="min-w-0 flex-row items-center gap-1 self-start rounded-md border border-[#29292e] bg-[#151519] px-2">
            <Button class="h-6 min-w-0 shrink flex-row items-center gap-1" onPress={() => props.onOpenPullRequest(pr.pullRequestId)}>
              <Icon name="branch" size={11} /><Text class="min-w-0 shrink line-clamp-1 text-[11px] text-[#ccccd8]">#{pr.prNumber} {pr.title}</Text>
            </Button>
            {editable() && <IconButton label={`Unlink PR #${pr.prNumber} from ${rowLabel(item.subtask)}`} icon="close" size={10} class="h-5 w-5"
              onPress={() => void run((ws) => TaskHost.unlinkPullRequest(nextCommandId("unlink-pr"), ws, id, pr.pullRequestId))} />}
          </View>
        ))}
        {!editing() && (
          <View class="flex-row flex-wrap items-center gap-2 border-t border-[#1d1d22] pt-2">
            {editable() && (
              <>
                <Button accessibilityLabel={`Edit subtask ${rowLabel(item.subtask)}`} onPress={() => edit({})}>
                  <Text class={mutedClass}>Edit details</Text>
                </Button>
                <MenuButton accessibilityLabel={`Link PR to ${rowLabel(item.subtask)}`} disabled={!available().length}
                  class="flex-row items-center gap-1 disabled:opacity-45"
                  items={available().map((pr) => ({ id: pr.pullRequestId, label: `${pr.repoName} #${pr.prNumber} ${pr.title}` }))}
                  onSelect={({ id: prId }) => void run((ws) => TaskHost.linkPullRequest(nextCommandId("link-pr"), ws, id, prId))}>
                  <Icon name="link" size={10} /><Text class={mutedClass}>Link</Text>
                </MenuButton>
              </>
            )}
            <Button accessibilityLabel={`Open subtask ${rowLabel(item.subtask)}`} onPress={() => openTask(id)}>
              <Text class={mutedClass}>Open subtask</Text>
            </Button>
            <View class="flex-1" />
            {editable() && <Button accessibilityLabel={`Archive subtask ${rowLabel(item.subtask)}`}
              onPress={() => void run((ws) => TaskHost.archive(nextCommandId("archive-task"), ws, id, true))}>
              <Text class={mutedClass}>Archive</Text>
            </Button>}
          </View>
        )}
      </View>
    );
  };

  let detailScroll: ScrollRef | undefined;
  const detailTargets = new Map<string, ViewRef>();
  const detailPositions = new Map<string, number>();
  const showToolbarTitle = signal(false);
  effect(() => {
    displayedTaskId();
    showToolbarTitle.set(false);
    detailTargets.clear();
    detailPositions.clear();
  });

  const jumpToSection = (id: string) => {
    if (!inspectorDocked()) inspectorOverride.set(false);
    activeSection.set(id);
    if (!id) {
      detailScroll?.scrollTo({ y: 0, animated: false });
      return;
    }
    expanded.update((prev) => new Set(prev).add(id));
    detailTargets.get(id)?.reveal({ vertical: "start", animated: false });
  };
  const addSubtask = () => {
    if (!inspectorDocked()) inspectorOverride.set(false);
    mutationError.set("");
    creating.set("subtask");
  };

  effect(() => registerPane({
    id: "center",
    focusTarget: () => taskPane,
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
  props.onCenterHeader?.(centerHeaderSlot);
  cleanup(() => props.onCenterHeader?.(null, centerHeaderSlot));

  const rightPaneSlot: RightPaneSlot = {
    available: () => !!displayedTaskId(),
    toggle: () => inspectorOverride.set(!inspectorOpen()),
    open: () => rightPaneSlot.available() && inspectorOpen(),
    docked: inspectorDocked,
    label: () => "Task inspector",
    width: () => 320,
    header: () => <Text class="text-[13px] font-semibold text-dev-foreground">Task</Text>,
    render: () => () => {
      const task = () => current()!;
      if (!current()) return null;
      const summary = () => task().summary;
      const completed = () => task().subtasks.filter((subtask) => subtask.status === "done").length;
      const percent = () => Math.round(100 * completed() / Math.max(1, task().subtasks.length));
      const archivedSubtasks = () => tasks().filter((item) => item.parentTaskId === summary().taskId && item.archivedAtMs);
      const unlinkedArtifacts = () => artifacts().filter((artifact) => !task().artifacts.some((link) => link.artifactId === artifact.artifactId));
      const unlinkedPrs = () => pullRequests().filter((pr) => !task().pullRequests.some((link) => link.pullRequestId === pr.pullRequestId));
      const unlinkedSessions = () => props.workspace.sessions
        .filter((session) => session.cleanupPhase === "active" && !task().sessions.some(({ sessionId }) => sessionId === session.sessionId));
      return (
        <>
          {!inspectorDocked() && (
            <View class="shrink-0 flex-row justify-end px-2 py-1">
              <IconButton label="Close task inspector" icon="close" onPress={() => inspectorOverride.set(false)} />
            </View>
          )}
          <Scroll class="min-h-0 flex-1" contentClass={inspectorBodyClass} scrollbar={false}>
            <TaskSection title="Sessions" count={task().sessions.length} action={editable() ? (
              <View class="flex-row items-center gap-1">
                <MenuButton accessibilityLabel="Link session to task" class={toolbarButtonClass} disabled={!unlinkedSessions().length}
                  items={unlinkedSessions().map(({ sessionId, title }) => ({ id: sessionId, label: title }))}
                  onSelect={({ id }) => void run((ws, taskId) => TaskHost.linkSession(nextCommandId("link-session"), ws, id, taskId))}>
                  <Text class={mutedClass}>Link</Text>
                </MenuButton>
                <Button accessibilityLabel="New linked session" class={toolbarButtonClass} onPress={() => props.onNewSession(summary())}>
                  <Text class={mutedClass}>+ New</Text>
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
            <TaskSection title="Pull Requests" count={task().pullRequests.length} action={editable() ? (
              <MenuButton accessibilityLabel="Link pull request" class={toolbarButtonClass} disabled={!unlinkedPrs().length}
                items={unlinkedPrs().map((pr) => ({ id: pr.pullRequestId, label: `${pr.repoName} #${pr.prNumber} ${pr.title}` }))}
                onSelect={({ id }) => void run((ws, taskId) => TaskHost.linkPullRequest(nextCommandId("link-pr"), ws, taskId, id))}>
                <Text class={mutedClass}>+ Link</Text>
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
              {!!linkOptionsError() && <Text class="text-[11px] text-dev-error-label">{linkOptionsError()}</Text>}
            </TaskSection>
            <TaskSection title="Artifacts" count={task().artifacts.length} action={editable() ? (
              <MenuButton accessibilityLabel="Link artifact" class={toolbarButtonClass} disabled={!unlinkedArtifacts().length}
                items={unlinkedArtifacts().map((artifact) => ({ id: artifact.artifactId, label: artifact.title }))}
                onSelect={({ id }) => void run((ws, taskId) => TaskHost.linkArtifact(nextCommandId("link-artifact"), ws, taskId, id))}>
                <Text class={mutedClass}>+ Link</Text>
              </MenuButton>
            ) : undefined}>
              {task().artifacts.map((artifact) => (
                <View class={`${cardClass} pr-2`}>
                  <Button class="min-w-0 flex-1 flex-row items-center gap-2 px-2.5 py-2" onPress={() => props.onOpenArtifact(artifact.artifactId, artifact.latestRev)}>
                    <Icon name="layers" size={13} color="#9baee0" />
                    <View class="min-w-0 flex-1">
                      <Text class={labelClass}>{artifact.title}</Text>
                      <Text class={mutedClass}>{artifactFormat(artifact.mimeType)} · v{artifact.latestRev}</Text>
                    </View>
                  </Button>
                  {editable() && <IconButton label={`Unlink artifact ${artifact.title}`} icon="close" size={12}
                    onPress={() => void run((ws, taskId) => TaskHost.unlinkArtifact(nextCommandId("unlink-artifact"), ws, taskId, artifact.artifactId, artifact.relation))} />}
                </View>
              ))}
              {!task().artifacts.length && <Text class={mutedClass}>No linked artifacts.</Text>}
            </TaskSection>
            <TaskSection title="Subtasks" count={subtaskCount(task())} action={editable() ? (
              <Button accessibilityLabel="Add subtask" class={toolbarButtonClass} onPress={addSubtask}><Text class={mutedClass}>+ Add</Text></Button>
            ) : undefined}>
              <View class="flex-row items-center gap-2 pb-1">
                <View class="h-[3px] flex-1 overflow-hidden rounded-full bg-[#25252d]">
                  <View class="h-full rounded-full bg-[#74a4fc]" style={{ width: `${percent()}%` }} />
                </View>
                <Text class="font-mono text-[10px] text-[#82828f]">{percent()}%</Text>
              </View>
              <Button selected={!activeSection()} class="h-7 flex-row items-center gap-2 rounded-md px-1.5 selected:bg-[#24242c] hover:bg-[#1c1c23]" onPress={() => jumpToSection("")}>
                <Icon name="checkCircle" size={12} /><Text class={labelClass}>Overview</Text>
              </Button>
              {task().subtasks.map((subtask) => (
                <View class={`min-w-0 flex-row items-start gap-1.5 rounded-md px-1.5 py-1.5 hover:bg-[#1a1a21] ${activeSection() === subtask.taskId ? "bg-[#24242c]" : ""}`}>
                  <View class="pt-0.5"><SubtaskCheck subtask={subtask} /></View>
                  <Button accessibilityLabel={`View subtask ${rowLabel(subtask)}`} selected={activeSection() === subtask.taskId}
                    class="min-w-0 flex-1 gap-1" onPress={() => jumpToSection(subtask.taskId)}>
                    <Text class="text-[12px] leading-[17px] text-[#dfdfe5]" style={subtask.status === "done" ? { color: "#717180", textDecorationLine: "line-through" } : undefined}>{subtask.title}</Text>
                    <View class="flex-row flex-wrap gap-2">
                      {!!criteria(subtask.taskId) && <Text class={`font-mono text-[10px] ${subtask.status === "done" ? "text-[#60c999]" : "text-[#82828f]"}`}>{criteria(subtask.taskId)} criteria</Text>}
                      {linkedPrs(subtask.taskId).map((pr) => <Text class="font-mono text-[10px] text-[#82828f]">PR #{pr.prNumber}</Text>)}
                    </View>
                  </Button>
                </View>
              ))}
              {archivedSubtasks().map((subtask) => (
                <Button accessibilityLabel={`View archived subtask ${rowLabel(subtask)}`}
                  class="min-w-0 flex-row items-center gap-1.5 rounded-md py-1.5 hover:bg-[#1a1a21]"
                  onPress={() => openTask(subtask.taskId)}>
                  <Icon name="archive" size={12} color="#777785" />
                  <Text class="min-w-0 flex-1 line-clamp-1 text-[12px] text-dev-caption">{subtask.title}</Text>
                  <Text class={mutedClass}>Archived</Text>
                </Button>
              ))}
              {!task().subtasks.length && !archivedSubtasks().length && <Text class={mutedClass}>No subtasks.</Text>}
            </TaskSection>
          </Scroll>
        </>
      );
    },
  };
  props.onRightPane?.(rightPaneSlot);
  cleanup(() => props.onRightPane?.(null, rightPaneSlot));

  const TaskDetail = (pane: { task: TaskDetailDto }) => {
    const task = () => pane.task;
    const summary = () => task().summary;
    let scrollY = 0;
    let headingHeight = Infinity;
    const targets = detailTargets;
    const positions = detailPositions;
    const toggleCard = (id: string) => {
      expanded.update((prev) => {
        const next = new Set(prev);
        if (next.has(id)) next.delete(id);
        else next.add(id);
        return next;
      });
      activeSection.set(expanded().has(id) ? id : "");
    };
    return (
      <Scroll accessibilityLabel="Task detail" ref={(node) => { detailScroll = node; }}
        onScroll={({ offset, size, contentSize }) => {
          scrollY = offset.y;
          showToolbarTitle.set(scrollY >= headingHeight);
          if (offset.y <= 1) activeSection.set("");
          else if (offset.y + size.height < contentSize.height - 1) {
            const card = task().subtasks.findLast((item) => (positions.get(item.taskId) ?? Infinity) <= offset.y + 32);
            activeSection.set(card?.taskId ?? "");
          }
        }}
        class="min-h-0 min-w-0 flex-1" contentClass="items-center px-5 pb-8">
              <View class="w-full max-w-[668px] gap-3">
                <View class="gap-2.5 pt-3.5" onLayout={({ bounds }) => {
                  headingHeight = bounds.size.height;
                  showToolbarTitle.set(scrollY >= headingHeight);
                }}>
                  {titleDraft() === null ? (
                    <Button class="flex-row items-center gap-2 self-start max-w-full rounded-lg hover:bg-[#17171e]"
                      accessibilityLabel="Edit task title" disabled={!editable()} onPress={() => titleDraft.set(summary().title)}>
                      <Text class="min-w-0 shrink text-[21px] font-semibold text-[#f1f1f6]">{summary().title}</Text>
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
                {!!mutationError() && <Text role="alert" class="text-[12px] text-dev-error-label">{mutationError()}</Text>}
                <View class="flex-row items-center justify-between">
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
                  {summary().progress.checklistTotal > 0 && (
                    <View class="mx-2 shrink-0 flex-row items-center gap-1.5">
                      <Text class="font-mono text-[10.5px] text-dev-caption">{summary().progress.checklistDone}/{summary().progress.checklistTotal} criteria</Text>
                      <View class="h-[3px] w-10 overflow-hidden rounded-full bg-[#ffffff18]">
                        <View class="h-full rounded-full bg-[#60a5fa]" style={{ width: 40 * summary().progress.checklistDone / summary().progress.checklistTotal }} />
                      </View>
                    </View>
                  )}
                  <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#727281]">Updated {formatRelativeTime(summary().updatedAtMs)}</Text>
                  {editable() && descriptionDraft() === null && (
                    <Button accessibilityLabel="Edit description" class="h-5 flex-row items-center gap-1 rounded hover:bg-[#19191e]" onPress={() => descriptionDraft.set(task().description)}>
                      <Icon name="edit" size={11} /><Text class={mutedClass}>Edit</Text>
                    </Button>
                  )}
                  <MenuButton accessibilityLabel="Task actions" class="h-6 w-6 items-center justify-center rounded hover:bg-[#ffffff0e]" disabled={busy()}
                    items={[{ id: "archive", label: summary().archivedAtMs ? "Restore task" : "Archive task" }, { id: "delete", label: "Delete task" }]}
                    onSelect={({ id }) => id === "archive" ? archiveTask() : confirmDelete.set(true)}>
                    <Icon name="more" size={15} />
                  </MenuButton>
                </View>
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
                    <Button class="p-1" onPress={() => expanded.set(expanded().size ? new Set() : new Set(task().subtasks.map((item) => item.taskId)))}>
                      <Text class={mutedClass}>{expanded().size ? "Collapse all" : "Expand all"}</Text>
                    </Button>
                  )}
                  {editable() && <Button class="p-1" onPress={addSubtask}><Text class={mutedClass}>+ Add subtask</Text></Button>}
                </View>
                {task().subtasks.map((subtask, index) => {
                  const id = subtask.taskId;
                  const open = () => expanded().has(id);
                  const done = subtask.status === "done";
                  return (
                    <View ref={(node) => { if (node) targets.set(id, node); else targets.delete(id); }}
                      onLayout={({ bounds }) => positions.set(id, bounds.origin.y)}
                      class="overflow-hidden rounded-[10px] border border-[#24242a] bg-[#0d0d11]">
                      <View class={`min-h-9 flex-row items-center gap-2 px-3 ${open() ? "bg-dev-panel" : ""}`}>
                        <SubtaskCheck subtask={subtask} main />
                        <Button accessibilityLabel={`Toggle subtask ${rowLabel(subtask)}`} accessibilityState={{ expanded: open() }}
                          class="min-h-9 min-w-0 flex-1 flex-row items-center gap-2" onPress={() => toggleCard(id)}>
                          <Text class="font-mono text-[11px] text-[#72727f]">#{index + 1}</Text>
                          <Text class="min-w-0 flex-1 line-clamp-1 text-[13px] text-[#e4e4eb]"
                            style={done ? { color: "#81818f", textDecorationLine: "line-through" } : undefined}>{subtask.title}</Text>
                          <Text class={`font-mono text-[10px] ${done ? "text-[#60c999]" : "text-dev-caption"}`}>{criteria(id)}{done ? " Done" : ""}</Text>
                          {!open() && linkedPrs(id).length > 0 && <Text class={mutedClass}>PR #{linkedPrs(id)[0].prNumber}</Text>}
                          <Icon name={open() ? "chevron" : "right"} size={11} color="#808090" />
                        </Button>
                      </View>
                      {open() && <SubtaskBody subtask={subtask} />}
                    </View>
                  );
                })}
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
                      <Input accessibilityLabel="Task comment" placeholder="Leave a note…" class="min-h-[38px] text-[13px] text-[#e0e0e8] placeholder:text-[#656574]"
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

  return (
    <View accessibilityLabel="Tasks view" class="relative min-h-0 min-w-0 flex-1"
      ref={(node) => { taskPane = node; }} focusable onFocusIn={() => setActivePane("center")}>
      <PaneFocusRing pane="center" />
      {!!detailError() && <Text role="alert" class="p-4 text-[12px] text-dev-error-label">{detailError()}</Text>}
      {displayedTaskId() ? <TaskDetail task={current()!} /> : (
        <View class="flex-1 items-center justify-center gap-2 p-4">
          <NewTaskButton />
          {props.taskId && !detailError() ? <Spinner /> : <Text class={mutedClass}>Select a task or create one.</Text>}
        </View>
      )}
      {creating() && <CreateTaskDialog subtask={creating() === "subtask"} busy={busy()} error={mutationError()}
        onCancel={() => creating.set(null)} onCreate={createTask} />}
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
  );
}
