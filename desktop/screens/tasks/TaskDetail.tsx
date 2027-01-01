import { TaskDescriptionEditor, TaskImage } from "../TaskDescription";
import { registerPane } from "../navigation/paneRegistry";
import { registerShortcutScope } from "../navigation/navigationStore";
import { keymap, reduceMotion, Scroll, View, computed, effect, signal, token, untracked, type InputRef, type ScrollRef } from "nsh";
import { Choice, MenuButton, Button, Checkbox } from "../../ui";
import { Button as UIButton } from "../../ui/Button";
import { TaskHost, type TaskDetailDto, type SubtaskDto, type TaskSummaryDto } from "devcroft/native";
import { Input, Text, TextView } from "../fontScale";
import { formatRelativeTime, taskStateToLabel, taskStatusColors } from "../hostUtils";
import { Icon, IconButton, StatusDot, toolbarButtonClass, type CenterHeaderSlot } from "../workspaceUI";
import {
  taskMarkdown,
  rowLabel,
  fieldClass,
  labelClass,
  mutedClass,
  taskImplementationPrompt,
  statuses,
  subtaskCount,
} from "./taskPresentation";
import type { TaskController } from "./taskController";
import type { createTaskSidebar } from "./TaskSidebar";
import type { createTaskInspector } from "./TaskInspector";

export function createTaskDetail(controller: TaskController, { NewTaskButton }: ReturnType<typeof createTaskSidebar>, { LinkSessions, LinkPullRequests, LinkArtifacts }: ReturnType<typeof createTaskInspector>) {
  const {
    comment, editable, run, confirmDelete, current, deleteTask, busy, workspaceId, update, props,
    pullRequests, tasks, drafts, openTask, displayedTaskId, creating, inspectorDocked, mutationError,
    newTask, titleDraft, descriptionDraft, expansion, linking, archiveTask, linkOptionsError,
  } = controller;

  let taskCommentInput: InputRef | undefined;
  let taskDetailScrollY = 0;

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
    <TextView selectable class="text-dev-body" classes={taskMarkdown}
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
      class="shrink-0 rounded-full hover:bg-dev-hover"
      indicatorClass={`h-3.5 w-3.5 items-center justify-center rounded-full border border-dev-outline checked:border-dev-positive/35 checked:bg-dev-positive/10`}
      indicatorColor={token("dev-positive")}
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
      <View class="gap-3 border-t border-dev-outline p-3.5">
        {editing() ? (
          <View class="gap-2">
            <Input accessibilityLabel="Subtask name" class={`${fieldClass} h-8`} defaultValue={untracked(() => draft().title)}
              readonly={busy()} onChange={({ value }) => edit({ title: value })} />
            <TaskDescriptionEditor workspaceId={workspaceId()} label="Subtask description" markdown={draft().description}
              busy={busy()} onChange={(description) => edit({ description })} onPending={pending.set} />
            <View class="flex-row gap-2">
              <Button accessibilityLabel="Save subtask" embedded class={toolbarButtonClass} disabled={!editable() || pending() || !draft().title.trim()}
                onPress={() => void update(id, { title: draft().title.trim(), description: draft().description }, cancel)}>
                <Text class={labelClass}>Save subtask</Text>
              </Button>
              <Button accessibilityLabel="Cancel" embedded class={toolbarButtonClass} disabled={busy()} onPress={cancel}><Text class={mutedClass}>Cancel</Text></Button>
            </View>
          </View>
        ) : item.subtask.description ? (
          <Description taskId={id} body={item.subtask.description} />
        ) : <Text class={mutedClass}>No description.</Text>}
        {linkedSessions(id).map((session) => (
          <View class="min-w-0 flex-row items-center gap-1 self-start rounded-md border border-dev-outline bg-dev-panel px-2">
            <Button accessibilityLabel={session.title} embedded class="h-6 min-w-0 shrink flex-row items-center gap-1" onPress={() => props.onOpenSession(session.sessionId)}>
              <Icon name="bubble" size={11} /><Text class="min-w-0 shrink line-clamp-1 text-xs text-dev-body">{session.title}</Text>
            </Button>
            {editable() && <IconButton label={`Unlink session ${session.title} from ${rowLabel(item.subtask)}`} icon="close" iconSize={10} class="h-5 w-5"
              onPress={() => void run((ws) => TaskHost.unlinkSession({
                workspaceId: ws,
                sessionId: session.sessionId,
                taskId: id,
              }))} />}
          </View>
        ))}
        {linkedPrs(id).map((pr) => (
          <View class="min-w-0 flex-row items-center gap-1 self-start rounded-md border border-dev-outline bg-dev-panel px-2">
            <Button accessibilityLabel={`Open PR #${pr.prNumber}`} embedded class="h-6 min-w-0 shrink flex-row items-center gap-1" onPress={() => props.onOpenPullRequest(pr.pullRequestId)}>
              <Icon name="branch" size={11} /><Text class="min-w-0 shrink line-clamp-1 text-xs text-dev-body">#{pr.prNumber} {pr.title}</Text>
            </Button>
            {editable() && <IconButton label={`Unlink PR #${pr.prNumber} from ${rowLabel(item.subtask)}`} icon="close" iconSize={10} class="h-5 w-5"
              onPress={() => void run((ws) => TaskHost.unlinkPullRequest({
                workspaceId: ws,
                taskId: id,
                pullRequestId: pr.pullRequestId,
              }))} />}
          </View>
        ))}
        {!editing() && (
          <View class="flex-row flex-wrap items-center gap-2 border-t border-dev-divider pt-2">
            {editable() && (
              <>
                <Button embedded accessibilityLabel={`Edit subtask ${rowLabel(item.subtask)}`} onPress={() => edit({})}>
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
            <Button embedded accessibilityLabel={`Open subtask ${rowLabel(item.subtask)}`} onPress={() => openTask(id)}>
              <Text class={mutedClass}>Open subtask</Text>
            </Button>
            <View class="flex-1" />
            {editable() && <Button embedded accessibilityLabel={`Archive subtask ${rowLabel(item.subtask)}`}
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

  const startTask = (
    target: Pick<TaskSummaryDto, "taskId" | "taskNumber" | "title" | "status">,
    options?: { isSubtask?: boolean; parentTaskNumber?: number },
  ) => {
    if (busy()) return;
    mutationError.set("");
    const prompt = taskImplementationPrompt(target.taskNumber, {
      ...options,
      inProgress: target.status === "in_progress",
    });
    props.onStartTask(target, prompt);
  };

  effect(() => registerPane({
    id: "center",
    focusTarget: () => controller.taskPane,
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
    scrollToTop: () => detailScroll?.scrollTo({ y: 0, animated: !reduceMotion() }),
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
                    <Button embedded class="flex-row items-center gap-2 self-start max-w-full rounded-lg hover:bg-dev-hover"
                      accessibilityLabel="Edit task title" disabled={!editable()} onPress={() => titleDraft.set(summary().title)}>
                      <Text class="min-w-0 shrink text-(length:--text-page) font-semibold text-dev-foreground">{summary().title}</Text>
                    </Button>
                  ) : (
                    <View class="flex-row items-center gap-2">
                      <Input class={`${fieldClass} h-9 flex-1`} autoFocus accessibilityLabel="Task title" defaultValue={untracked(titleDraft) ?? ""}
                        onChange={({ value }) => titleDraft.set(value)} readonly={busy()}
                        onSubmit={() => { if (titleDraft()?.trim()) void update(summary().taskId, { title: titleDraft()!.trim() }, () => titleDraft.set(null)); }} />
                      <Button accessibilityLabel="Save title" embedded class={toolbarButtonClass} disabled={busy() || !titleDraft()?.trim()}
                        onPress={() => void update(summary().taskId, { title: titleDraft()!.trim() }, () => titleDraft.set(null))}>
                        <Text class={labelClass}>Save title</Text>
                      </Button>
                      <IconButton icon="close" label="Cancel title edit" iconSize={12} onPress={() => titleDraft.set(null)} />
                    </View>
                  )}
                </View>
                {!!mutationError() && <Text role="alert" class="text-xs text-dev-error-label">{mutationError()}</Text>}
                <View class="flex-row items-center gap-2">
                  {!!summary().parentTaskId && <IconButton label="Back to parent task" icon="arrowLeft" onPress={() => openTask(summary().parentTaskId)} />}
                  <Text class="font-mono text-(length:--text-meta) text-dev-caption">#{summary().taskNumber}</Text>
                  <Choice label="Task status" disabled={!editable()} value={summary().status} items={statuses}
                    onChange={status => void update(summary().taskId, { status })}>
                    <StatusDot color={taskStatusColors[taskStateToLabel(summary().status)]} />
                    <Text class={labelClass}>{taskStateToLabel(summary().status)}</Text>
                    <Icon name="chevron" size={10} />
                  </Choice>
                  {!!summary().archivedAtMs && <Text class={mutedClass}>Archived</Text>}
                  <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-(length:--text-meta) text-dev-caption">Updated {formatRelativeTime(summary().updatedAtMs)}</Text>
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
                          <Text class="text-xs font-medium text-foreground">Open session</Text>
                        </UIButton>
                      );
                    }
                    return (
                      <UIButton
                        accessibilityLabel={`Start task #${summary().taskNumber}`}
                        variant="primary"
                        size="xs"
                        disabled={busy()}
                        onPress={() => {
                          const parentTaskId = summary().parentTaskId;
                          const parent = parentTaskId ? tasks().find((entry) => entry.taskId === parentTaskId) : undefined;
                          startTask(summary(), {
                            isSubtask: !!parentTaskId,
                            parentTaskNumber: parent?.taskNumber,
                          });
                        }}
                      >
                        <Icon name="play" size={10} color={token("primary-foreground")} />
                        <Text class="text-xs font-medium text-primary-foreground">Start</Text>
                      </UIButton>
                    );
                  })()}
                  {editable() && !editingDescription() && (
                    <Button embedded accessibilityLabel="Edit description" class="h-5 flex-row items-center gap-1 rounded hover:bg-dev-hover" onPress={() => descriptionDraft.set(task().description)}>
                      <Icon name="edit" size={11} /><Text class={mutedClass}>Edit</Text>
                    </Button>
                  )}
                  <MenuButton accessibilityLabel="Task actions" class="h-6 w-6 items-center justify-center rounded hover:bg-dev-row-hover" disabled={busy()}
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
                    <IconButton label="Close link options" icon="close" iconSize={12} onPress={() => linking.set(false)} />
                  </View>
                )}
                {!!linkOptionsError() && <Text class="text-xs text-dev-error-label">{linkOptionsError()}</Text>}
                {editingDescription() ? (
                  <View class="gap-2">
                    <TaskDescriptionEditor workspaceId={workspaceId()} label="Task description" autoFocus
                      markdown={descriptionDraft() ?? ""} busy={busy()} onChange={descriptionDraft.set} onPending={pending.set} />
                    <View class="flex-row gap-2">
                      <Button accessibilityLabel="Save description" embedded class={toolbarButtonClass} disabled={busy() || pending()}
                        onPress={() => void update(summary().taskId, { description: descriptionDraft() ?? "" }, () => descriptionDraft.set(null))}>
                        <Text class={labelClass}>Save description</Text>
                      </Button>
                      <Button accessibilityLabel="Cancel" embedded class={toolbarButtonClass} onPress={() => descriptionDraft.set(null)}><Text class={labelClass}>Cancel</Text></Button>
                    </View>
                  </View>
                ) : task().description ? (
                  <Description taskId={summary().taskId} body={task().description} />
                ) : <Text class={mutedClass}>No description.</Text>}
                <View class="mt-3 flex-row items-center gap-2 border-t border-dev-divider pt-4">
                  <Text class="text-(length:--text-ui) font-medium text-dev-secondary">Subtasks</Text>
                  <Text class="font-mono text-(length:--text-meta) text-dev-caption">{subtaskCount(task())}</Text>
                  <View class="h-[3px] w-[52px] overflow-hidden rounded-full bg-dev-row-hover">
                    <View class="h-full rounded-full bg-dev-link" style={{ width: `${100 * task().subtasks.filter((item) => item.status === "done").length / Math.max(1, task().subtasks.length)}%` }} />
                  </View>
                  <View class="flex-1" />
                  {!!task().subtasks.length && (
                    <Button accessibilityLabel={anyOpen() ? "Collapse all" : "Expand all"} embedded class="p-1" onPress={toggleAll}>
                      <Text class={mutedClass}>{anyOpen() ? "Collapse all" : "Expand all"}</Text>
                    </Button>
                  )}
                  {editable() && <Button embedded accessibilityLabel="Add subtask" class="p-1" onPress={addSubtask}><Text class={mutedClass}>+ Add subtask</Text></Button>}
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
                      <View class="overflow-hidden rounded-(--radius-row) border border-dev-outline bg-dev-canvas">
                        <View class={`min-h-9 flex-row items-center gap-2 px-3 ${open() ? "bg-dev-panel" : ""}`}>
                          <SubtaskCheck subtask={subtask} />
                          <Button embedded accessibilityLabel={`Toggle subtask ${rowLabel(subtask)}`} accessibilityState={{ expanded: open() }}
                            class="min-h-9 min-w-0 flex-1 flex-row items-center gap-2" onPress={() => expansion.update((prev) => ({ ...prev, [id]: !open() }))}>
                            <Text class="font-mono text-(length:--text-meta) text-dev-caption">#{index + 1}</Text>
                            <Text class="min-w-0 flex-1 line-clamp-1 text-(length:--text-ui) text-dev-foreground"
                              style={done ? { color: token("dev-muted"), textDecorationLine: "line-through" } : undefined}>{subtask.title}</Text>
                            <Text class={`font-mono text-(length:--text-meta) ${done ? "text-dev-positive" : "text-dev-caption"}`}>{criteria(id)}{done ? " Done" : ""}</Text>
                            {!open() && linkedPrs(id).length > 0 && <Text class={mutedClass}>PR #{linkedPrs(id)[0].prNumber}</Text>}
                            <Icon name={open() ? "chevron" : "right"} size={11} color={token("dev-muted")} />
                          </Button>
                          {editable() && !done && coordinator && (
                            <UIButton accessibilityLabel={`Run subtask #${subtask.taskNumber} in Child`} variant="secondary" size="xs"
                              disabled={busy()} onPress={() => void run(() => props.onRunSubtask(coordinator.sessionId, task(), subtask))}>
                              <Text class="text-xs font-medium text-foreground">Run in Child</Text>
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
                                  <Text class="text-xs font-medium text-foreground">Open session</Text>
                                </UIButton>
                              );
                            }
                            return (
                              <UIButton
                                accessibilityLabel={`Start subtask #${subtask.taskNumber}`}
                                variant="secondary"
                                size="xs"
                                disabled={busy()}
                                onPress={() => startTask(subtask, { isSubtask: true, parentTaskNumber: summary().taskNumber })}
                              >
                                <Icon name="play" size={9} />
                                <Text class="text-xs font-medium text-foreground">Start</Text>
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
                  <Button embedded accessibilityLabel={`View archived subtask ${rowLabel(subtask)}`}
                    class="min-w-0 flex-row items-center gap-1.5 rounded-md py-1.5 hover:bg-dev-hover"
                    onPress={() => openTask(subtask.taskId)}>
                    <Icon name="archive" size={12} color={token("dev-caption")} />
                    <Text class="min-w-0 flex-1 line-clamp-1 text-xs text-dev-caption">{subtask.title}</Text>
                    <Text class={mutedClass}>Archived</Text>
                  </Button>
                ))}
                <View class="mt-3 gap-4 border-t border-dev-divider pt-5">
                  <View class="flex-row items-center gap-1.5">
                    <Text class="text-(length:--text-ui) font-medium text-dev-secondary">Activity</Text>
                    <Text class="font-mono text-(length:--text-meta) text-dev-caption">{task().comments.length}</Text>
                  </View>
                  {task().comments.map((entry) => {
                    const author = entry.authorLabel || (entry.authorKind === "agent" ? "Agent" : entry.authorKind === "system" ? "System" : "You");
                    return (
                      <View class="gap-1.5">
                        <View class="flex-row items-center gap-2">
                          <View class="h-4 w-4 items-center justify-center rounded-full bg-dev-hover">
                            <Text class="text-(length:--text-meta) font-semibold text-dev-body">{author.slice(0, 1).toUpperCase()}</Text>
                          </View>
                          <Text class="min-w-0 shrink line-clamp-1 text-xs font-medium text-dev-foreground">{author}</Text>
                          <Text class="font-mono text-(length:--text-meta) text-dev-caption">{formatRelativeTime(entry.createdAtMs)}</Text>
                          {!!entry.sessionId && (
                            <Button accessibilityLabel="Open comment session" embedded class="ml-auto rounded px-1 hover:bg-dev-link/20" onPress={() => props.onOpenSession(entry.sessionId, entry.conversationId)}>
                              <Text class="text-xs text-dev-link">Open session →</Text>
                            </Button>
                          )}
                        </View>
                        <View class="pl-7">
                          <TextView selectable class="text-dev-body" classes={taskMarkdown} markdown={entry.body} options={{ html: false, math: false }} />
                        </View>
                      </View>
                    );
                  })}
                  {!summary().archivedAtMs && (
                    <View class="gap-2 rounded-(--radius-row) border border-dev-outline bg-dev-canvas p-2.5">
                      <Input ref={(node) => { taskCommentInput = node; }} accessibilityLabel="Task comment" placeholder="Leave a note…" class="min-h-[38px] text-(length:--text-ui) text-dev-body placeholder:text-dev-caption"
                        multiline value={comment()} readonly={busy()} onChange={({ value }) => comment.set(value)}
                        onFocus={() => commentFocused.set(true)} onBlur={() => commentFocused.set(false)} />
                      <View class="flex-row items-center justify-between">
                        <Text class="font-mono text-(length:--text-meta) text-dev-placeholder">{keymap.label("mod+enter")} to comment</Text>
                        <Button embedded accessibilityLabel="Add comment" class="h-5 justify-center rounded border border-dev-outline bg-dev-card px-2 disabled:opacity-40"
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

  return {
    centerHeaderSlot, TaskDetail,
  };
}
