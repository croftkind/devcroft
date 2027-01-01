import { isPaneFocused, registerPane } from "../navigation/paneRegistry";
import { setActivePane } from "../navigation/navigationStore";
import { Scroll, View, computed, effect, signal, token, type InputRef, type ViewRef } from "nsh";
import { MenuButton, Button } from "../../ui";
import { Input, Text } from "../fontScale";
import { taskStateToLabel, taskStatusColors } from "../hostUtils";
import {
  Icon,
  IconButton,
  Spinner,
  StatusDot,
  glassControlStyle,
  sidebarIconButtonClass,
  toolbarButtonClass,
  sidebarFilterClass,
  type SidebarSlot,
} from "../workspaceUI";
import { pill, statusFilters, labelClass, rowLabel, TaskProgress } from "./taskPresentation";
import type { TaskController } from "./taskController";

export function createTaskSidebar(controller: TaskController) {
  const {
    taskGroups, collapsed, props, busy, newTask, search, filtersOpen, status, loading, listError,
    visibleTasks, openTask, runningTasks,
  } = controller;

  let taskSearch: InputRef | undefined;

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
    <Button embedded accessibilityLabel="New Task" disabled={busy()} class={pill} style={glassControlStyle()}
      onPress={newTask}>
      <Icon name="plus" size={12} color={token("dev-link")} />
      <Text class="text-[12px] font-medium text-dev-foreground">New Task</Text>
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
        <IconButton icon="sliders" label="Search tasks and filters" iconSize={13} selected={filtersOpen()}
          badgeColor={status() !== "all" ? token("dev-link") : undefined} class={sidebarIconButtonClass}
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
          <Text class="px-2 py-2 text-[12px] text-dev-muted">{status() === "all" && !search() ? "No tasks yet." : "No matching tasks."}</Text>
        )}
        {taskGroups().map(({ id, label, rows }) => {
          const groupKey = `group:${id}`;
          const groupCursor = () => isPaneFocused("sidebar") && effectiveTaskSidebarCursor() === groupKey;
          return (
          <View class="gap-0.5">
            <Button embedded
              ref={(node) => { if (node) taskSidebarRowRefs.set(groupKey, node); else taskSidebarRowRefs.delete(groupKey); }}
              accessibilityLabel={`Toggle ${label} tasks`}
              class={`h-6 flex-row items-center gap-1 rounded border px-1 hover:bg-dev-hover ${
                groupCursor() ? "border-dev-cursor bg-dev-link/10" : "border-transparent"
              }`}
              onPress={() => toggleTaskGroup(id)}>
              <Icon name={collapsed().has(id) ? "right" : "chevron"} size={10} color={token("dev-caption")} />
              <Icon name={id === "done" ? "checkCircle" : "circle"} size={12} color={taskStatusColors[taskStateToLabel(id)]} />
              <Text class="text-[10px] font-semibold uppercase tracking-[0.8px] text-dev-subtle">{label}</Text>
              <Text class="font-mono text-[10px] text-dev-caption">{rows.length}</Text>
            </Button>
            {!collapsed().has(id) && rows.map((task) => {
              const rowKey = `task:${task.taskId}`;
              const rowCursor = () => isPaneFocused("sidebar") && effectiveTaskSidebarCursor() === rowKey;
              return (
              <Button embedded
                ref={(node) => { if (node) taskSidebarRowRefs.set(rowKey, node); else taskSidebarRowRefs.delete(rowKey); }}
                accessibilityLabel={`Open task ${rowLabel(task)}`} selected={props.taskId === task.taskId}
                class={`min-h-8 min-w-0 flex-row items-start gap-1.5 rounded-[10px] border px-2 py-1.5 hover:bg-dev-row-hover selected:bg-dev-row-selected ${
                  rowCursor() && props.taskId !== task.taskId ? "border-dev-cursor bg-dev-link/10" : "border-transparent"
                }`}
                onPress={() => openTask(task.taskId)}>
                <TaskProgress task={task} />
                <Text class="min-w-0 flex-1 line-clamp-2 text-[12.5px] leading-[17px] font-medium text-dev-body"
                  style={task.status === "done" ? { textDecorationLine: "line-through", color: token("dev-muted") } : undefined}>{task.title}</Text>
                {runningTasks().has(task.taskId) && <View accessibilityLabel="Agent running"><StatusDot color={token("dev-link")} /></View>}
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

  return {
    NewTaskButton, sidebarSlot,
  };
}
