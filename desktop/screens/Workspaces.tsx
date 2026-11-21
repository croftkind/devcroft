import { Scroll, Text, View, cleanup, signal } from "nsh";
import { Button, Checkbox, Input } from "nsh/base";
import {
  WorkspaceHost,
  type TaskDto,
  type WorkspaceDto,
  type WorkspaceSummaryDto,
} from "devcroft-next/native";

const secondaryButton =
  "self-start rounded-md border border-[#3b4558] px-3 py-2 hover:bg-[#293247] disabled:opacity-50 focus-visible:border-[#a6bfff]";
const primaryButton =
  "self-start rounded-md border border-[#7696f4] bg-[#3a5aac] px-3 py-2 hover:bg-[#4569c5] disabled:opacity-50";
const fieldClass =
  "rounded-md border border-[#414c61] bg-[#171c26] px-3 py-2 text-sm text-[#f3f5fb] focus:border-[#9bb4fb]";

type Page = "workspace" | "new-workspace" | "new-task" | "task";

function phaseLabel(phase: string) {
  switch (phase) {
    case "ready":
      return "Ready";
    case "failed":
      return "Failed";
    case "preparing":
      return "Preparing";
    default:
      return "Pending";
  }
}

function phaseClass(phase: string) {
  if (phase === "ready") return "text-sm text-[#91d7ba]";
  if (phase === "failed") return "text-sm text-[#f3a7ac]";
  return "text-sm text-[#e4c081]";
}

function commandFor(previous: { key: string; id: string } | undefined, key: string) {
  return previous?.key === key
    ? previous
    : { key, id: `workspace-command-${Date.now()}-${Math.random().toString(16).slice(2)}` };
}

export function Workspaces() {
  const workspaces = signal<WorkspaceSummaryDto[]>([]);
  const workspace = signal<WorkspaceDto | null>(null);
  const task = signal<TaskDto | null>(null);
  const page = signal<Page>("workspace");
  const pending = signal("");
  const error = signal("");
  const workspaceName = signal("");
  const urls = signal("");
  const taskTitle = signal("");
  const description = signal("");
  const selected = signal<string[]>([]);
  let workspaceCommand: { key: string; id: string } | undefined;
  let taskCommand: { key: string; id: string } | undefined;
  let disposed = false;
  cleanup(() => { disposed = true; });

  const run = async (label: string, action: () => Promise<void>) => {
    if (pending()) return;
    pending.set(label);
    error.set("");
    try {
      await action();
    } catch (problem) {
      if (!disposed) error.set(String(problem));
    } finally {
      if (!disposed) pending.set("");
    }
  };

  const loadWorkspaces = () => run("Loading workspaces…", async () => {
    const items = await WorkspaceHost.list();
    if (!disposed) workspaces.set(items);
  });

  const openWorkspace = (id: string) => run("Loading workspace…", async () => {
    const data = await WorkspaceHost.get(id);
    if (disposed) return;
    workspace.set(data);
    page.set("workspace");
  });

  const createWorkspace = () => run("Cloning workspace repositories…", async () => {
    const name = workspaceName().trim();
    const cloneUrls = urls().split(/\r?\n/).map((url) => url.trim()).filter(Boolean);
    workspaceCommand = commandFor(workspaceCommand, JSON.stringify([name, cloneUrls]));
    const data = await WorkspaceHost.create(workspaceCommand.id, name, cloneUrls);
    if (disposed) return;
    workspaces.update((items) => [
      data.summary,
      ...items.filter((item) => item.workspaceId !== data.summary.workspaceId),
    ]);
    workspace.set(data);
    workspaceCommand = undefined;
    page.set("workspace");
  });

  const showTask = (data: TaskDto) => {
    if (disposed) return;
    task.set(data);
    workspace.update((current) => current && {
      ...current,
      tasks: current.tasks.some((item) => item.taskId === data.summary.taskId)
        ? current.tasks.map((item) => item.taskId === data.summary.taskId ? data.summary : item)
        : [data.summary, ...current.tasks],
    });
    page.set("task");
  };

  const createTask = (id: string) => run("Preparing task checkouts…", async () => {
    const title = taskTitle().trim();
    const repoIds = [...selected()].sort();
    taskCommand = commandFor(taskCommand, JSON.stringify([id, title, description(), repoIds]));
    const data = await WorkspaceHost.createTask(taskCommand.id, id, title, description(), repoIds);
    if (disposed) return;
    taskCommand = undefined;
    showTask(data);
  });

  const beginTask = (data: WorkspaceDto) => {
    taskTitle.set("");
    description.set("");
    selected.set(data.repositories.length <= 3 ? data.repositories.map((repo) => repo.repositoryId) : []);
    taskCommand = undefined;
    error.set("");
    page.set("new-task");
  };

  const startWorkspace = () => {
    workspaceName.set("");
    urls.set("");
    workspaceCommand = undefined;
    error.set("");
    page.set("new-workspace");
  };

  const backToWorkspace = () => {
    error.set("");
    const current = workspace();
    if (current) {
      void openWorkspace(current.summary.workspaceId);
    } else {
      page.set("workspace");
    }
  };

  void loadWorkspaces();

  return (
    <View class="flex-1 min-h-0 flex-row bg-[#171c26]">
      <Scroll class="w-[218px] shrink-0 border-r border-[#30394a] bg-[#1b2230]" contentClass="p-4 gap-3">
        <Text class="text-base font-semibold text-[#f3f5fb]">Workspaces</Text>
        <Button class={primaryButton} disabled={!!pending()} onPress={startWorkspace}>
          <Text class="text-sm font-semibold text-white">New workspace</Text>
        </Button>
        {() => workspaces().map((item) => (
          <Button
            class="rounded-md px-3 py-2 hover:bg-[#2a3448] selected:bg-[#303d59] disabled:opacity-50"
            disabled={!!pending()}
            selected={item.workspaceId === workspace()?.summary.workspaceId && page() !== "new-workspace"}
            onPress={() => void openWorkspace(item.workspaceId)}
          >
            <Text class="text-sm text-[#e1e8f6]">{item.name}</Text>
          </Button>
        ))}
        <Button class={secondaryButton} disabled={!!pending()} onPress={() => void loadWorkspaces()}>
          <Text class="text-sm text-[#ced8eb]">Refresh workspaces</Text>
        </Button>
      </Scroll>
      <Scroll class="flex-1 min-w-0" contentClass="p-6 gap-4">
        {() => pending() ? <Text class="text-sm text-[#b4c6f4]">{pending()}</Text> : null}
        {() => error() ? <Text class="text-sm text-[#f3a7ac]">{error()}</Text> : null}
        {() => {
          const currentPage = page();
          const current = workspace();
          const currentTask = task();
          if (currentPage === "new-workspace") {
            return (
              <View class="w-full max-w-[650px] gap-3">
                <Text class="text-xl font-semibold text-[#f3f5fb]">Create a workspace</Text>
                <Text class="text-sm text-[#ced8eb]">Workspace name</Text>
                <Input
                  class={fieldClass}
                  accessibilityLabel="Workspace name"
                  value={workspaceName()}
                  readonly={!!pending()}
                  onChange={({ value }) => workspaceName.set(value)}
                />
                <Text class="text-sm text-[#ced8eb]">Repository URLs</Text>
                <Text class="text-sm text-[#a8b5cc]">Enter 3 to 10 Git URLs or absolute paths, one per line.</Text>
                <Input
                  class={`${fieldClass} h-[132px]`}
                  accessibilityLabel="Repository URLs"
                  autoCorrect={false}
                  autoCapitalize="none"
                  multiline
                  value={urls()}
                  readonly={!!pending()}
                  onChange={({ value }) => urls.set(value)}
                />
                <View class="flex-row gap-2">
                  <Button class={primaryButton} disabled={!!pending() || !workspaceName().trim() || !urls().trim()} onPress={() => void createWorkspace()}>
                    <Text class="text-sm font-semibold text-white">Create workspace</Text>
                  </Button>
                  <Button class={secondaryButton} disabled={!!pending()} onPress={backToWorkspace}>
                    <Text class="text-sm text-[#ced8eb]">Cancel</Text>
                  </Button>
                </View>
              </View>
            );
          }
          if (currentPage === "new-task" && current) {
            return (
              <View class="w-full max-w-[650px] gap-3">
                <Text class="text-xl font-semibold text-[#f3f5fb]">Create a task</Text>
                <Text class="text-sm text-[#ced8eb]">Task title</Text>
                <Input class={fieldClass} accessibilityLabel="Task title" value={taskTitle()} readonly={!!pending()}
                  onChange={({ value }) => taskTitle.set(value)} />
                <Text class="text-sm text-[#ced8eb]">Description (optional)</Text>
                <Input class={`${fieldClass} h-[72px]`} accessibilityLabel="Task description" multiline value={description()} readonly={!!pending()}
                  onChange={({ value }) => description.set(value)} />
                <Text class="mt-2 text-sm font-semibold text-[#ced8eb]">Repositories to check out</Text>
                {current.repositories.map((repo) => (
                  <Checkbox
                    class="flex-row items-center gap-3 rounded-md border border-[#30394a] bg-[#202838] p-3 focus-visible:border-[#a6bfff]"
                    indicatorClass="h-4 w-4 rounded-sm border border-[#899abb] items-center justify-center checked:bg-[#86a5ff]"
                    indicator={<Text class="text-xs font-bold text-[#152340]">✓</Text>}
                    checked={selected().includes(repo.repositoryId)}
                    disabled={!!pending()}
                    onChange={({ checked }) => selected.update((ids) => checked
                      ? [...ids, repo.repositoryId]
                      : ids.filter((id) => id !== repo.repositoryId))}
                  >
                    <Text class="text-sm text-[#e1e8f6]">{repo.name}</Text>
                  </Checkbox>
                ))}
                <View class="flex-row gap-2">
                  <Button class={primaryButton} disabled={!!pending() || !taskTitle().trim() || selected().length === 0}
                    onPress={() => void createTask(current.summary.workspaceId)}>
                    <Text class="text-sm font-semibold text-white">Create task</Text>
                  </Button>
                  <Button class={secondaryButton} disabled={!!pending()} onPress={backToWorkspace}>
                    <Text class="text-sm text-[#ced8eb]">Cancel</Text>
                  </Button>
                </View>
              </View>
            );
          }
          if (currentPage === "task" && currentTask) {
            const summary = currentTask.summary;
            return (
              <View class="w-full max-w-[700px] gap-3">
                <Button class={secondaryButton} disabled={!!pending()} onPress={backToWorkspace}>
                  <Text class="text-sm text-[#ced8eb]">Back to workspace</Text>
                </Button>
                <Text class="text-xl font-semibold text-[#f3f5fb]">{summary.title}</Text>
                {currentTask.description ? <Text class="text-sm text-[#ced8eb]">{currentTask.description}</Text> : null}
                <Text class={phaseClass(summary.preparationPhase)}>{`Checkouts ${phaseLabel(summary.preparationPhase).toLowerCase()}`}</Text>
                {currentTask.checkouts.map((checkout) => (
                  <View class="gap-1 rounded-md border border-[#30394a] bg-[#202838] p-3">
                    <View class="flex-row items-center justify-between gap-3">
                      <Text class="text-sm font-semibold text-[#e1e8f6]">{checkout.name}</Text>
                      <Text class={phaseClass(checkout.phase)}>{phaseLabel(checkout.phase)}</Text>
                    </View>
                    {checkout.baseCommit ? (
                      <Text class="font-mono text-xs text-[#a8b5cc]">{`Base ${checkout.baseCommit.slice(0, 12)}`}</Text>
                    ) : null}
                    {checkout.error ? <Text class="text-sm text-[#f3a7ac]">{checkout.error}</Text> : null}
                  </View>
                ))}
                {summary.preparationPhase !== "ready" ? (
                  <Button class={primaryButton} disabled={!!pending()}
                    onPress={() => void run("Preparing task checkouts…", async () => {
                      showTask(await WorkspaceHost.retryTaskCheckouts(currentTask.workspaceId, summary.taskId));
                    })}>
                    <Text class="text-sm font-semibold text-white">Retry checkouts</Text>
                  </Button>
                ) : null}
              </View>
            );
          }
          if (!current) {
            return pending() ? null : (
              <View class="gap-2">
                <Text class="text-xl font-semibold text-[#f3f5fb]">
                  {workspaces().length ? "Choose a workspace" : "Create your first workspace"}
                </Text>
                {!workspaces().length ? <Text class="text-sm text-[#a8b5cc]">Group related repositories so you can select them for a task.</Text> : null}
              </View>
            );
          }
          return (
            <View class="w-full max-w-[700px] gap-3">
              <Text class="text-xl font-semibold text-[#f3f5fb]">{current.summary.name}</Text>
              <Text class="mt-2 text-sm font-semibold text-[#ced8eb]">Repositories</Text>
              {current.repositories.map((repo) => (
                <View class="flex-row justify-between gap-3 rounded-md border border-[#30394a] bg-[#202838] px-3 py-2">
                  <Text class="text-sm text-[#e1e8f6]">{repo.name}</Text>
                  <Text class="text-sm text-[#a8b5cc]">{repo.defaultBranch}</Text>
                </View>
              ))}
              <View class="mt-4 flex-row items-center justify-between gap-3">
                <Text class="text-sm font-semibold text-[#ced8eb]">Tasks</Text>
                <Button class={primaryButton} disabled={!!pending()} onPress={() => beginTask(current)}>
                  <Text class="text-sm font-semibold text-white">New task</Text>
                </Button>
              </View>
              {current.tasks.map((item) => (
                <Button class="flex-row justify-between gap-3 rounded-md border border-[#30394a] bg-[#202838] px-3 py-2 hover:bg-[#2a3448]"
                  disabled={!!pending()}
                  onPress={() => void run("Loading task…", async () => {
                    showTask(await WorkspaceHost.getTask(current.summary.workspaceId, item.taskId));
                  })}>
                  <Text class="text-sm text-[#e1e8f6]">{item.title}</Text>
                  <Text class={phaseClass(item.preparationPhase)}>{phaseLabel(item.preparationPhase)}</Text>
                </Button>
              ))}
              {!current.tasks.length ? <Text class="text-sm text-[#a8b5cc]">No tasks yet.</Text> : null}
            </View>
          );
        }}
      </Scroll>
    </View>
  );
}
