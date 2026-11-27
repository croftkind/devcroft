import { Scroll, Storage, Text, View, batch, cleanup, computed, effect, keymap, signal, windowSize, type InputRef } from "nsh";
import { Button, Input, Menu, MenuButton, MenuItem, ResizablePanel, ResizablePanelGroup } from "nsh/base";
import { titleBar } from "nsh/desktop";
import { ArtifactView } from "./ArtifactView";
import { CreateTaskDialog } from "./CreateTaskDialog";
import { CreateWorkspaceDialog } from "./CreateWorkspaceDialog";
import { PullRequestView } from "./PullRequestView";
import { RepositoryView } from "./RepositoryView";
import { StartReviewDialog } from "./StartReviewDialog";
import { TaskDiff } from "./TaskDiff";
import { TaskEditor } from "./TaskEditor";
import { TaskReviewThread } from "./TaskReviewThread";
import { WorkspaceActionDialog, type WorkspaceAction, type WorkspaceActionValues } from "./WorkspaceActionDialog";
import { agentColors, AgentsPopover, ToolbarButton, toolbarButtonClass } from "./WorkspaceActivity";
import { WorkspaceConversation } from "./WorkspaceConversation";
import { WorkspaceInbox } from "./WorkspaceInbox";
import { defaultModelSelection, models, type ModelSelection } from "./workspaceModels";
import { WorkspaceInspector } from "./WorkspaceInspector";
import { quickSwitcherShortcut, WorkspaceQuickSwitcher, type SwitcherGroup } from "./WorkspaceQuickSwitcher";
import { WorkspaceSwitcher } from "./WorkspaceSwitcher";
import { TaskTerminal, terminalShortcut, WorkspaceTerminal } from "./WorkspaceTerminal";
import { WorkspaceDetail, WorkspaceSettings, settingsSectionMeta, settingsSections, taskTools, type TaskTool } from "./WorkspaceViews";
import { Icon, IconButton, StatusDot, WorkspaceMark, workspaceSurfaceClass } from "./workspaceUI";
import {
  defaultReviewFocus, devcroftConversations, generalConversations, previewAgents, previewArtifacts, previewConversations, previewPullRequests, previewRepositories, previewWorkspaces, snapshotShaFor,
  type AgentStatus, type Conversation, type InspectorItem, type InspectorSection, type PreviewWorkspace, type ReviewThreadData, type Status,
} from "./workspacePreview";

type Page = "threads" | "general" | "artifacts" | "pull-requests" | "repositories" | "settings" | "tools" | "wiki";
type HeaderDialog = "terminal" | "switcher";
const pages = {
  threads: "Workspace conversations", general: "General Chat", artifacts: "Artifacts", "pull-requests": "Pull Requests",
  repositories: "Repositories", settings: "Workspace Settings", tools: "Tools", wiki: "Knowledge Wiki",
} satisfies Record<Page, string>;

const statusColors: Record<Status, string> = { "To Do": "#a4a4b1", "In Progress": "#7ea9f4", Done: "#6ac999" };
const shortcutClass = "rounded border border-[#303037] bg-[#202026] px-1 py-0.5 font-mono text-[10px] text-[#9595a1]";
const sidebarRow = "min-w-0 gap-1 rounded-[10px] border border-transparent px-2.5 py-2.5 hover:bg-[#17171c] selected:border-[#36363f] selected:bg-[#19191f] focus-visible:border-[#729ce3]";

function ConversationRow(props: { item: Conversation; selected: boolean; onPress: () => void }) {
  return (
    <Button accessibilityLabel={props.item.title} class={sidebarRow} selected={props.selected} onPress={props.onPress}>
      <View class="flex-row items-center gap-2">
        <View class={`shrink-0 flex-row items-center gap-1 rounded-full px-1.5 py-0.5 ${props.item.kind === "task" ? "bg-[#153128]" : "bg-[#182a42]"}`}>
          {props.item.kind === "task" ? <StatusDot color="#42cca0" /> : <Icon name="chat" size={10} color="#7ea9f4" />}
          <Text class={`text-[10px] font-semibold ${props.item.kind === "task" ? "text-[#70d5b1]" : "text-[#8ab4fb]"}`}>{props.item.kind === "chat" ? "Chat" : props.item.number ? `Task #${props.item.number}` : "Task"}</Text>
        </View>
        <Text class="flex-1 text-right text-[11px] text-[#9595a1]">{props.item.time}</Text>
      </View>
      <Text class="line-clamp-1 text-[13px] font-semibold text-[#e7e7ed]">{props.item.title}</Text>
      <View class="flex-row items-center gap-1">
        <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[10px] text-[#9696a3]">{props.item.description}</Text>
        {props.item.badge && <Text class="shrink-0 rounded border border-[#775421] bg-[#352719] px-1 font-mono text-[10px] text-[#ffc264]">{props.item.badge}</Text>}
      </View>
    </Button>
  );
}

export function WorkspaceLayout() {
  const initialWorkspace = previewWorkspaces[0];
  const workspaces = signal(previewWorkspaces);
  const workspace = signal(initialWorkspace);
  const page = signal<Page>("threads");
  const createWorkspaceOpen = signal(false);
  const action = signal<WorkspaceAction>();
  const reviewRepository = signal<InspectorItem>();
  const newMenuOpen = signal(false);
  const generalScope = Symbol("general");
  const conversationsByWorkspace = signal(new Map<string | symbol, Conversation[]>([[initialWorkspace.id, previewConversations], ["devcroft", devcroftConversations], [generalScope, generalConversations]]));
  const selections = signal(new Map<string | symbol, string>());
  const scope = () => page() === "general" ? generalScope : workspace().id;
  const conversations = computed(() => conversationsByWorkspace().get(scope()) ?? []);
  const selected = computed(() => selections().get(scope()) ?? conversations()[0]?.id);
  const conversation = computed(() => conversations().find(({ id }) => id === selected()));
  const drafts = signal<Record<string, string>>({});
  const query = signal("");
  const compact = signal(false);
  const headerDialog = signal<HeaderDialog>();
  const taskTerminalOpen = signal(false);
  const taskTerminalHeight = signal<number>();
  const terminalHeightKey = "workspace.taskTerminalHeight";
  void Storage.getItem(terminalHeightKey).then((value) => {
    const height = Number(value);
    if (Number.isFinite(height) && height > 0 && taskTerminalHeight() === undefined) taskTerminalHeight.set(height);
  }).catch((error) => console.warn("Could not restore the task terminal height", error));
  const saveTaskTerminalHeight = ({ size }: { size: number }) => {
    const height = Math.round(size);
    taskTerminalHeight.set(height);
    void Storage.setItem(terminalHeightKey, String(height)).catch((error) => console.warn("Could not save the task terminal height", error));
  };
  const headerDialogBlur = () => headerDialog() ? "blur(3px)" : undefined;
  const sidebarDocked = computed(() => windowSize().width >= 800);
  const inspectorDocked = computed(() => windowSize().width >= 1140);
  const sideThreadDocked = computed(() => windowSize().width >= 1040);
  const sidebarOverride = signal<boolean>();
  const inspectorOverride = signal<boolean>();
  const sideThreadOverride = signal<boolean>();
  const collapsedInspectorSections = signal(new Set<InspectorSection>());
  const selectedItem = signal<InspectorItem>();
  const tool = signal<TaskTool>();
  const inspection = signal<InspectorItem>();
  const diffActiveRepo = signal<string>();
  const editorSavedFiles = signal<Record<string, string>>({});
  const editorDraftFiles = signal<Record<string, string>>({});
  const task = () => page() === "threads" && conversation()?.kind === "task";
  const taskEditor = computed(() => task() && tool() === "editor");
  const taskDiff = computed(() => task() && tool() === "diff");
  const taskSurface = computed(() => taskEditor() || taskDiff());
  const sidebarOpen = computed(() => sidebarOverride() ?? (sidebarDocked() && !taskSurface()));
  const inspectorOpen = computed(() => inspectorOverride() ?? inspectorDocked());
  const sideThreadOpen = computed(() => sideThreadOverride() ?? sideThreadDocked());
  const toggleInspectorSection = (section: InspectorSection) => collapsedInspectorSections.update((previous) => {
    const next = new Set(previous);
    if (!next.delete(section)) next.add(section);
    return next;
  });
  const settingsSection = signal(settingsSections[0]);
  const filters = ["All", "Open", "Draft", "Watched"] as const;
  const prFilter = signal<(typeof filters)[number]>("All");
  const artifactMode = signal<"preview" | "source">("preview");
  const artifactChatOpen = signal(true);
  const prChatOpen = signal(true);
  const watchedPrs = signal<Record<string, boolean>>({ "pr-74": true });
  const approvedPrs = signal<Record<string, boolean>>({});
  const repoDirty = signal(false);
  const repoVscodeOpened = signal(false);
  let saveRepoFile: (() => void) | undefined;
  const synced = signal(false);
  const agentStatuses = signal<Record<string, AgentStatus>>({});
  const reviewUpdates = signal<Record<string, ReviewThreadData>>({});
  const extraAgents = signal<InspectorItem[]>([]);
  const agents = computed(() => [...previewAgents, ...extraAgents()].map((agent) => {
    const status = agentStatuses()[agent.id];
    const review = reviewUpdates()[agent.id] ?? agent.review;
    return { ...agent, ...(status ? { status, meta: undefined } : {}), ...(review ? { review } : {}) };
  }));
  const resolvedComments = signal<string[]>([]);
  const itemWithReviewStatus = (item: InspectorItem) => item.unresolved === undefined ? item : {
    ...item, unresolved: item.unresolved - resolvedComments().filter((comment) => comment.startsWith(`${item.id}/`)).length,
  };
  const resolveComment = (id: string) => resolvedComments.update((comments) => comments.includes(id) ? comments : [...comments, id]);
  const taskItems = computed(() => (conversation()?.items ?? []).map((item) => itemWithReviewStatus(item.id === "main" ? item : (agents().find(({ id }) => id === item.id) ?? item))));
  const taskTerminalVisible = computed(() => task() && taskTerminalOpen());
  const browsing = () => page() === "threads" || page() === "general";
  const inDetail = () => !!inspection() || !!tool();
  let searchInput: InputRef | undefined;
  let focusSearchOnMount = false;
  let nextLocalId = 0;

  const resources = computed(() => {
    if (workspace().id !== initialWorkspace.id) return [];
    switch (page()) {
      case "artifacts": return previewArtifacts;
      case "pull-requests": return previewPullRequests;
      case "repositories": return previewRepositories;
      default: return [];
    }
  });
  const filteredResources = computed(() => resources().filter((item) =>
    page() !== "pull-requests" || prFilter() === "All" || (prFilter() === "Watched" ? !!watchedPrs()[item.id] : item.meta === prFilter())));
  const resource = computed(() => {
    const item = selectedItem() ?? filteredResources()[0];
    return item && itemWithReviewStatus(item);
  });
  const currentInspection = computed(() => {
    const item = inspection();
    if (!item) return undefined;
    return taskItems().find(({ id }) => id === item.id) ?? item;
  });
  const activeReview = computed(() => task() && !tool() && currentInspection()?.review ? currentInspection() : undefined);
  const filterText = (value: string) => value.toLowerCase().includes(query().trim().toLowerCase());

  const closeDetail = () => batch(() => {
    tool.set(undefined);
    inspection.set(undefined);
  });

  const navigate = (next: Page) => batch(() => {
    page.set(next);
    query.set("");
    selectedItem.set(undefined);
    prFilter.set("All");
    synced.set(false);
    closeDetail();
    sidebarOverride.set(true);
  });

  const switchWorkspace = (next: PreviewWorkspace) => batch(() => {
    workspace.set(next);
    navigate("threads");
    if (!sidebarDocked()) sidebarOverride.set(undefined);
  });

  const openInboxPullRequest = (id: string) => batch(() => {
    const item = previewPullRequests.find((entry) => entry.id === id);
    if (!item) return;
    switchWorkspace(workspaces().find((entry) => entry.id === initialWorkspace.id) ?? initialWorkspace);
    navigate("pull-requests");
    selectedItem.set(item);
  });

  const saveWorkspace = (next: PreviewWorkspace) => batch(() => {
    workspaces.update((entries) => entries.some(({ id }) => id === next.id) ? entries.map((item) => item.id === next.id ? next : item) : [...entries, next]);
    workspace.set(next);
  });

  const createWorkspace = (next: PreviewWorkspace) => batch(() => {
    saveWorkspace(next);
    if (next.configuration?.generateIndex) {
      const selection = next.configuration.indexingModel ?? defaultModelSelection;
      const model = models[selection.model];
      const count = next.repositoryCount;
      const repoLabel = `${count} ${count === 1 ? "repo" : "repos"}`;
      const linkedLabel = `${count} ${count === 1 ? "repository" : "repositories"} linked`;
      const setupChat: Conversation = {
        id: `setup-${next.id}`,
        kind: "chat",
        readOnly: true,
        title: "Workspace setup & repository index",
        time: "now",
        description: `${repoLabel} indexed · read-only`,
        modelSelection: selection,
        messages: [
          {
            id: `setup-msg-${next.id}`,
            author: "devcroft",
            time: "just now",
            model: `${model.slug} · ${selection.effort.toLowerCase()}`,
            markdown: `Workspace \`${next.name}\` created under the **${next.category}** profile (${linkedLabel}). Initial cross-repo index and \`AGENTS.md\` generated with **${model.label}**.`,
          },
        ],
        suggestions: ["Explore repository topology", "Inspect generated AGENTS.md"],
      };
      conversationsByWorkspace.update((entries) => new Map(entries).set(next.id, [setupChat]));
    }
    switchWorkspace(next);
    createWorkspaceOpen.set(false);
  });

  const choose = (id: string) => batch(() => {
    selections.update((entries) => new Map(entries).set(scope(), id));
    closeDetail();
    if (!sidebarDocked()) sidebarOverride.set(undefined);
  });

  const setConversations = (items: Conversation[]) => {
    conversationsByWorkspace.update((entries) => new Map(entries).set(scope(), items));
  };

  const replaceConversation = (updated: Conversation) => setConversations(conversations().map((item) => item.id === updated.id ? updated : item));
  const changeModel = (modelSelection: ModelSelection) => {
    const active = conversation();
    if (active) replaceConversation({ ...active, modelSelection });
  };
  const startNewChat = () => batch(() => {
    newMenuOpen.set(false);
    if (!browsing()) navigate("threads");
    const id = `local-${++nextLocalId}`;
    const inGeneral = page() === "general";
    const repoCount = workspace().repositoryCount;
    const repoLabel = `${repoCount} ${repoCount === 1 ? "repo" : "repos"}`;
    setConversations([{
      id,
      kind: "chat",
      readOnly: !inGeneral,
      title: "New chat",
      time: "now",
      description: inGeneral ? "Draft" : `Workspace Chat · ${repoLabel}`,
      modelSelection: inGeneral
        ? (conversation()?.modelSelection ?? defaultModelSelection)
        : (workspace().configuration?.defaultModel ?? conversation()?.modelSelection ?? defaultModelSelection),
      messages: [],
    }, ...conversations()]);
    query.set("");
    choose(id);
  });

  const createTask = (values: WorkspaceActionValues) => batch(() => {
    if (!browsing() || page() === "general") navigate("threads");
    const id = `local-${++nextLocalId}`;
    const title = values.title || values.prompt.split("\n")[0].slice(0, 72) || "New task";
    let maxTaskNumber = 74;
    for (const list of conversationsByWorkspace().values()) {
      for (const entry of list) {
        if (entry.number && entry.number > maxTaskNumber) maxTaskNumber = entry.number;
      }
    }
    const number = maxTaskNumber + 1;
    const slug = title.normalize("NFKC").toLowerCase().replace(/[^\p{L}\p{N}_-]+/gu, "-").replace(/^-+|-+$/g, "") || `task-${number}`;
    const branch = `devcroft-next/${slug}`;
    const repoCount = workspace().repositoryCount;
    const repoLabel = `${repoCount} ${repoCount === 1 ? "repo" : "repos"}`;
    const model = models[values.modelSelection.model];
    const effort = values.modelSelection.effort;
    const messages: Conversation["messages"] = [];
    if (values.prompt) {
      messages.push({ id: `initial-${id}`, author: "user", time: "just now", note: "started task", text: values.prompt });
    }
    messages.push({
      id: `ready-${id}`,
      author: "devcroft",
      authorName: `${model.provider.name} (${model.label})`,
      time: "just now",
      note: "Ready",
      model: `${model.slug} · ${effort.toLowerCase()}`,
      activity: "4 tool calls · isolated worktree ready",
      markdown: `Isolated git worktree provisioned on \`${branch}\` using **${model.label}**. Use the compact thread strip above to spawn parallel Child threads, launch an Independent Review, or inspect Diff/Editor.`,
    });
    setConversations([{
      id,
      kind: "task",
      number,
      title,
      time: "now",
      description: `${repoLabel} · ${branch}`,
      status: "In Progress",
      modelSelection: values.modelSelection,
      messages,
      suggestions: ["Delegate parallel Child thread", "Start Independent Review"],
      items: [
        {
          id: "main",
          section: "threads",
          title: "Main",
          subtitle: `${model.provider.name} · ${model.label}`,
          detail: values.prompt || "Main task thread.",
        },
      ],
    }, ...conversations()]);
    query.set("");
    choose(id);
  });

  const updateDraft = (draft: string) => {
    const id = selected();
    if (id) drafts.update((entries) => ({ ...entries, [id]: draft }));
  };

  const send = (text: string) => batch(() => {
    const active = conversation();
    if (!active) return;
    const title = active.title === "New chat" && !active.messages.length ? text.split("\n")[0].slice(0, 72) : active.title;
    replaceConversation({
      ...active, title,
      description: active.description === "Draft" ? "1 message" : active.description,
      messages: [...active.messages, { id: `message-${++nextLocalId}`, author: "user", time: "Just now", text }],
    });
    updateDraft("");
  });

  const focusSearch = () => {
    const input = sidebarOpen() ? searchInput : undefined;
    focusSearchOnMount = !input;
    sidebarOverride.set(true);
    input?.focus();
  };
  const workspaceDialogOpen = () => createWorkspaceOpen() || !!action();
  const toggleHeaderDialog = (next: HeaderDialog) => {
    if (!workspaceDialogOpen()) headerDialog.set(headerDialog() === next ? undefined : next);
  };
  const closeHeaderDialog = (dialog: HeaderDialog) => {
    if (headerDialog() === dialog) headerDialog.set(undefined);
  };
  cleanup(keymap.bind({
    "mod+k": () => { if (!workspaceDialogOpen() && !headerDialog()) focusSearch(); },
    "mod+n": () => { if (!workspaceDialogOpen() && !headerDialog()) startNewChat(); },
    [terminalShortcut]: () => toggleHeaderDialog("terminal"),
    [quickSwitcherShortcut]: () => toggleHeaderDialog("switcher"),
  }, { when: "always" }));
  effect(() => {
    const dialog = headerDialog();
    if (dialog) return keymap.bind("escape", () => closeHeaderDialog(dialog), { when: "always", overFocused: true });
  });

  const openAction = (mode: WorkspaceAction) => batch(() => {
    newMenuOpen.set(false);
    action.set(mode);
  });
  effect(() => {
    if (!newMenuOpen()) return;
    const chat = keymap.bind("c", () => startNewChat());
    const task = page() === "general" ? undefined : keymap.bind("t", () => openAction("task"));
    return () => { chat(); task?.(); };
  });

  const openItem = (item: InspectorItem | undefined, nextTool?: TaskTool) => batch(() => {
    inspection.set(item);
    tool.set(nextTool);
    if (nextTool === "editor" || nextTool === "diff" || !sidebarDocked()) sidebarOverride.set(undefined);
  });

  const startReview = (repository?: InspectorItem) => batch(() => {
    reviewRepository.set(repository);
    action.set("review");
  });
  const actionRepositories = () => {
    const repo = reviewRepository();
    if (action() === "review" && repo) return [repo];
    return workspace().id === initialWorkspace.id ? previewRepositories : [];
  };

  const openInspectorItem = (item: InspectorItem, nextTool?: TaskTool) => {
    if (item.id === "main") closeDetail();
    else if (nextTool === "review") startReview(item);
    else openItem(item, nextTool);
  };

  const jumpToAgent = (item: InspectorItem) => batch(() => {
    for (const candidate of workspaces()) {
      const origin = conversationsByWorkspace().get(candidate.id)?.find(({ items }) => items?.some(({ id }) => id === item.id));
      if (!origin) continue;
      switchWorkspace(candidate);
      choose(origin.id);
      break;
    }
    openItem(item);
  });

  const updateAgent = (item: InspectorItem, status: AgentStatus) => batch(() => {
    agentStatuses.update((statuses) => ({ ...statuses, [item.id]: status }));
    if (inspection()?.id === item.id) inspection.set({ ...item, status, meta: undefined });
    if (item.status === "Blocked") {
      conversationsByWorkspace.update((entries) => new Map([...entries].map(([id, items]) => [id, items.map((entry) =>
        entry.items?.some(({ id }) => id === item.id) ? { ...entry, badge: undefined } : entry)])));
    }
  });

  const updateReviewThread = (item: InspectorItem, updater: (review: ReviewThreadData) => ReviewThreadData) => {
    const current = item.review;
    if (!current) return;
    reviewUpdates.update((entries) => ({ ...entries, [item.id]: updater(entries[item.id] ?? current) }));
  };

  const sendReviewMessage = (item: InspectorItem, text: string) => batch(() => {
    updateReviewThread(item, (review) => ({
      ...review,
      messages: [...review.messages, { id: `review-msg-${++nextLocalId}`, author: "user", time: "just now", text }],
    }));
    drafts.update((entries) => ({ ...entries, [`review:${item.id}`]: "" }));
  });

  const startIndependentReview = (values: { prompt: string; modelSelection: ModelSelection }) => batch(() => {
    action.set(undefined);
    const active = conversation();
    if (!active) return;
    const scopedRepo = reviewRepository();
    reviewRepository.set(undefined);
    const taskRepos = taskItems().filter(({ section }) => section === "repositories");
    const targetRepos = scopedRepo ? [scopedRepo] : taskRepos.length > 0 ? taskRepos : actionRepositories();
    const snapshots = (targetRepos.length > 0 ? targetRepos : [{ title: workspace().name }]).map((repo) => ({
      repo: repo.title,
      sha: snapshotShaFor(repo.title),
    }));
    const primarySha = snapshots[0]?.sha ?? "f82c10e";
    const snapshotSummary = snapshots.map(({ repo, sha }) => `${repo}@${sha}`).join(", ");
    const model = models[values.modelSelection.model];
    const effort = values.modelSelection.effort;
    const isDefaultFocus = values.prompt === defaultReviewFocus;
    const title = isDefaultFocus ? "Security boundaries review" : "Independent review";
    const item: InspectorItem = {
      id: `review-${++nextLocalId}`,
      section: "threads",
      title,
      status: "Running",
      repository: scopedRepo?.title,
      checkpoint: primarySha,
      subtitle: [model.label, effort, scopedRepo?.title, primarySha].filter(Boolean).join(" · "),
      detail: values.prompt,
      review: {
        snapshots,
        modelSelection: values.modelSelection,
        messages: [
          {
            id: `review-focus-${nextLocalId}`,
            author: "user",
            time: "just now",
            note: `fresh context @ ${primarySha}`,
            text: values.prompt,
          },
          {
            id: `review-findings-${nextLocalId}`,
            author: "devcroft",
            authorName: `${model.provider.name} (${model.label}) · Independent Reviewer`,
            time: "just now",
            note: `Snapshot ${primarySha}`,
            model: `${model.slug} · ${effort.toLowerCase()}`,
            markdown: [
              `Audited fresh disposable snapshot across **${snapshotSummary}** (no implementation chat history):`,
              "",
              "1. **Medium** · Add a ±15s clock-skew tolerance in `ValidateEphemeralToken` for multi-node Traefik pods.",
              "2. **Low** · Ensure failed decryption logs structured error codes without leaking ciphertext prefixes.",
            ].join("\n"),
          },
        ],
      },
    };
    extraAgents.update((entries) => [...entries, item]);
    replaceConversation({ ...active, items: [...(active.items ?? []), item] });
    if (collapsedInspectorSections().has("threads")) toggleInspectorSection("threads");
    openItem(item);
  });

  const addressReviewInMain = (item: InspectorItem) => batch(() => {
    closeDetail();
    updateDraft(`Address the findings from ${item.title}.`);
  });

  const submitAction = (values: WorkspaceActionValues) => batch(() => {
    const mode = action();
    action.set(undefined);
    if (mode === "child") {
      const active = conversation();
      if (!active) return;
      const { model, effort } = values.modelSelection;
      const item: InspectorItem = {
        id: `${mode}-${++nextLocalId}`, section: "threads", title: values.title, status: "Running",
        subtitle: [models[model].label, effort].filter(Boolean).join(" · "),
        detail: values.prompt || "Child thread started from this task.",
      };
      extraAgents.update((agents) => [...agents, item]);
      replaceConversation({ ...active, items: [...(active.items ?? []), item] });
      if (collapsedInspectorSections().has("threads")) toggleInspectorSection("threads");
      openItem(item);
    } else if (mode === "task") createTask(values);
  });

  const selectTool = (id: TaskTool) => batch(() => {
    if (id === "review") {
      startReview();
      return;
    }
    if (id === "terminal") {
      taskTerminalOpen.update((open) => !open);
      return;
    }
    const wasSelected = tool() === id && !inspection();
    closeDetail();
    if (!wasSelected) {
      tool.set(id);
      if (id === "editor" || id === "diff") sidebarOverride.set(undefined);
    }
  });

  const switcherGroups = (): SwitcherGroup[] => {
    const active = browsing() ? conversation() : undefined;
    const items = active ? taskItems() : [];
    const context = active?.number ? `Current task #${active.number}` : "Current conversation";
    const threadEntries: SwitcherGroup["entries"] = [];
    if (active) {
      const model = (active.modelSelection ?? defaultModelSelection).model;
      threadEntries.push({ id: "main", title: "Main", detail: `${models[model].provider.name} · ${active.title}`, icon: "check", open: closeDetail });
    }
    for (const item of items.filter(({ id, section }) => id !== "main" && section === "threads")) {
      const status = item.status;
      threadEntries.push({
        id: item.id, title: item.title, detail: item.subtitle, icon: item.id === "audit" ? "shield" : "reply",
        status: status && status !== "Completed" ? { label: status === "Blocked" ? "Approval" : status, color: agentColors[status] } : undefined,
        open: () => openItem(item),
      });
    }
    const surfaceEntries: SwitcherGroup["entries"] = [];
    if (task()) {
      surfaceEntries.push(
        { id: "diff", title: "Open Task Diff View", detail: "Against base · Uncommitted · Turn checkpoints", icon: "branch", open: () => openItem(undefined, "diff") },
        { id: "editor", title: "Open Built-in Lock-Aware Editor", detail: "Edit task worktree files", icon: "file", open: () => openItem(undefined, "editor") },
      );
    }
    surfaceEntries.push(
      { id: "wiki", title: "Open Knowledge Wiki", detail: "Dashboard token migration · Runbook", icon: "book", open: () => navigate("wiki") },
      { id: "terminal", title: "Open Terminal", detail: "Workspace Root · Global (~)", icon: "terminal", open: () => headerDialog.set("terminal") },
    );
    const openResource = (item: InspectorItem) => batch(() => {
      if (items.some(({ id }) => id === item.id)) openItem(item);
      else if (item.section === "artifacts" || item.section === "pull-requests") {
        navigate(item.section);
        selectedItem.set(item);
      }
    });
    const hasDemoResources = workspace().id === initialWorkspace.id;
    const artifacts = hasDemoResources ? previewArtifacts : [];
    const pullRequests = hasDemoResources ? previewPullRequests : [];
    return [
      { title: `${context} · Threads`, entries: threadEntries },
      { title: task() ? `${context} · Surfaces` : "Surfaces", entries: surfaceEntries },
      { title: "Artifacts", entries: artifacts.map((item) => ({ id: item.id, title: item.title, detail: item.subtitle, icon: "layers", open: () => openResource(item) })) },
      { title: "Pull Requests", entries: pullRequests.map((item) => ({ id: item.id, title: `PR ${item.title}`, detail: item.subtitle, icon: "branch", open: () => openResource(item) })) },
      { title: page() === "general" ? "General Chat" : "Workspace Conversations", entries: conversations().filter(({ id }) => id !== active?.id).map((item) => ({
        id: item.id, title: item.title, detail: item.number ? `Task #${item.number} · ${item.description}` : item.description,
        icon: item.kind === "task" ? "chip" : "chat", open: () => batch(() => { if (!browsing()) navigate("threads"); choose(item.id); }),
      })) },
    ];
  };

  return (
    <View class="min-h-0 flex-1 bg-[#0a0a0b]">
      <View
        class="relative shrink-0 flex-row items-center border-b border-[#303035] bg-[#1d1d21]"
        desktop={{ windowDrag: true }}
        style={{ height: titleBar().height || 34, paddingLeft: titleBar().left + 8, paddingRight: titleBar().right + 8, filter: headerDialogBlur() }}
      >
        <IconButton label={sidebarOpen() ? "Hide conversations" : "Show conversations"} icon="panelLeft" size={14} class="h-6 w-6" onPress={() => sidebarOverride.set(!sidebarOpen())} />
        {windowSize().width >= 720 && <View class="pointer-events-none absolute inset-0 items-center justify-center"><Text class="text-[12px] font-semibold text-[#aaaab4]">Devcroft Next</Text></View>}
        <View class="flex-1" />
        <View desktop={{ windowDrag: false }} class="shrink-0 flex-row items-center gap-1.5">
          <Button accessibilityLabel="Open terminal" accessibilityHint={keymap.label(terminalShortcut)} class={`${toolbarButtonClass} w-6 px-0`}
            selected={headerDialog() === "terminal"} onPress={() => toggleHeaderDialog("terminal")}>
            <Icon name="terminal" size={13} />
          </Button>
          <ToolbarButton label={keymap.label(quickSwitcherShortcut)} accessibilityLabel="Quick Switcher" icon="command"
            selected={headerDialog() === "switcher"} onPress={() => toggleHeaderDialog("switcher")} />
          <AgentsPopover agents={agents()} onOpen={jumpToAgent} onStop={(agent) => updateAgent(agent, "Completed")} />
          <WorkspaceInbox onOpenPullRequest={openInboxPullRequest} />
        </View>
      </View>

      <View class="relative min-h-0 flex-1 flex-row" style={{ filter: headerDialogBlur() }}>
        <View class="z-20 w-[49px] shrink-0 items-center gap-1.5 border-r border-[#242428] bg-[#0e0e12] pb-2 pt-1.5">
          <IconButton label="Workspaces" icon="grid" size={16} selected={page() === "threads" || resources().length > 0} onPress={() => navigate("threads")} />
          <IconButton label="General Chat" icon="chat" size={16} selected={page() === "general"} onPress={() => navigate("general")} />
          <View class="my-0.5 h-px w-5 bg-[#29292f]" />
          <IconButton label="Tools" icon="tool" size={16} selected={page() === "tools"} onPress={() => navigate("tools")} />
          <IconButton label="Knowledge Wiki" icon="book" size={16} selected={page() === "wiki"} onPress={() => navigate("wiki")} />
          <View class="flex-1" />
          <IconButton label="Settings" icon="settings" size={16} selected={page() === "settings"} onPress={() => navigate("settings")} />
        </View>

        {() => sidebarOpen() && (
          <View class={`w-[258px] shrink-0 border-r border-[#242428] bg-[#101014] ${sidebarDocked() ? "" : "absolute bottom-0 left-[49px] top-10 z-10"}`}>
            {page() === "general" ? <Text class="px-3 py-3 text-[13px] font-semibold text-[#efeff2]">General Chat</Text> : (
              <WorkspaceSwitcher workspace={workspace()} workspaces={workspaces()} onSelect={switchWorkspace} onNew={() => createWorkspaceOpen.set(true)} />
            )}
            <View class="border-b border-[#242428] px-2.5 pb-2.5">
              <View class="h-[29px] flex-row items-center gap-1.5 rounded-lg border border-[#2b2b31] bg-[#0b0b0d] px-2">
                <Icon name="search" size={13} />
                <Input
                  ref={(node) => { searchInput = node; if (focusSearchOnMount) { focusSearchOnMount = false; node.focus(); } }}
                  class="h-full min-w-0 flex-1 text-[12px] text-[#e9e9ee] placeholder:text-[#858591]"
                  accessibilityLabel={browsing() ? "Search conversations" : `Search ${pages[page()]}`}
                  placeholder="Search…" autoCorrect={false} value={query()} onChange={({ value }) => query.set(value)}
                />
                {query() ? <IconButton label="Clear search" icon="close" size={11} class="h-5 w-5" onPress={() => query.set("")} /> : <Text class={shortcutClass}>⌘K</Text>}
              </View>
            </View>
            {page() === "pull-requests" && (
              <View class="flex-row gap-1 border-b border-[#222228] px-2 py-2">
                {filters.map((filter) => (
                  <Button
                    class="h-6 flex-1 items-center justify-center rounded-md border border-transparent px-1 hover:bg-[#1a1a22] selected:border-[#32323c] selected:bg-[#202028]"
                    selected={prFilter() === filter}
                    onPress={() => batch(() => { prFilter.set(filter); selectedItem.set(undefined); })}
                  >
                    <Text class={`text-[10.5px] ${prFilter() === filter ? "font-medium text-[#efeff5]" : "text-[#838391]"}`}>{filter}</Text>
                  </Button>
                ))}
              </View>
            )}
            {page() === "repositories" && resources().length > 0 && (
              <View class="flex-row items-center justify-between px-3 pt-2.5 pb-1">
                <Text class="text-[10px] font-semibold uppercase tracking-[0.5px] text-[#7c7c8a]">Repositories  {resources().length}</Text>
                <Button
                  accessibilityLabel={synced() ? "Synced" : "Sync all"}
                  onPress={() => synced.set(true)}
                  class="h-6 flex-row items-center gap-1 rounded-md border border-[#304068] bg-[#161c2c] px-2 hover:bg-[#1d253a]"
                >
                  <Icon name="refresh" size={11} color="#7aa2f7" />
                  <Text class="text-[10.5px] font-medium text-[#8ab4fb]">{synced() ? "Synced" : "Sync all"}</Text>
                </Button>
              </View>
            )}
            {page() === "settings" && (
              <View class="flex-row items-center justify-between px-3 pb-1 pt-2.5">
                <Text class="text-[10px] font-semibold uppercase tracking-[0.5px] text-[#7c7c8a]">Workspace Settings</Text>
                <Text class="font-mono text-[10px] text-[#6d6d7b]">{workspace().initials}</Text>
              </View>
            )}
            <Scroll class="min-h-0 flex-1" scrollbar={false} contentClass="gap-1.5 px-2 py-2">
              {() => {
                if (browsing()) {
                  const items = conversations().filter((item) => filterText(`${item.title} ${item.description} #${item.number ?? ""}`));
                  return items.length ? items.map((item) => <ConversationRow item={item} selected={selected() === item.id} onPress={() => choose(item.id)} />)
                    : <Text class="px-2 py-2 text-xs text-[#9696a1]">{query() ? "No matching conversations." : "No conversations yet."}</Text>;
                }
                if (page() === "settings") {
                  return settingsSectionMeta.filter(({ id, subtitle }) => filterText(`${id} ${subtitle}`)).map(({ id, subtitle, icon }) => {
                    const active = () => settingsSection() === id;
                    return (
                      <Button
                        accessibilityLabel={id}
                        class={`${sidebarRow} flex-row items-start gap-2`}
                        selected={active()}
                        onPress={() => { settingsSection.set(id); if (!sidebarDocked()) sidebarOverride.set(false); }}
                      >
                        <View class="pt-0.5"><Icon name={icon} size={13} color={active() ? "#7aa2f7" : "#7c7c8a"} /></View>
                        <View class="min-w-0 flex-1 gap-0.5">
                          <Text class={`text-[12px] font-semibold ${active() ? "text-[#f0f0f5]" : "text-[#c8c8d2]"}`}>{id}</Text>
                          <Text class="line-clamp-1 text-[10.5px] text-[#757584]">{subtitle}</Text>
                        </View>
                      </Button>
                    );
                  });
                }
                if (page() === "artifacts") {
                  return filteredResources().filter((item) => filterText(`${item.title} ${item.subtitle ?? ""} ${item.source ?? ""}`)).map((item) => {
                    const active = () => resource()?.id === item.id;
                    return (
                      <Button
                        accessibilityLabel={item.title}
                        class={`${sidebarRow} gap-1.5`}
                        selected={active()}
                        onPress={() => { selectedItem.set(item); artifactMode.set("preview"); if (!sidebarDocked()) sidebarOverride.set(false); }}
                      >
                        <View class="flex-row items-center justify-between gap-1.5">
                          <View class="flex-row items-center gap-1 rounded border border-[#3a2f56] bg-[#221c33] px-1.5 py-0.5">
                            <Icon name={item.id === "cookie-inspector" ? "code" : item.id === "share-flow" ? "file" : "layers"} size={10} color="#a78bfa" />
                            <Text class="text-[9.5px] font-medium text-[#bba7f7]">{item.subtitle ?? "Interactive HTML"}</Text>
                          </View>
                          <Text class="font-mono text-[10px] text-[#757584]">
                            {[item.meta, item.time].filter(Boolean).join(" · ")}
                          </Text>
                        </View>
                        <Text class="line-clamp-1 text-[12.5px] font-semibold text-[#ececf2]">{item.title}</Text>
                        {item.source && <Text class="line-clamp-1 font-mono text-[10px] text-[#787886]">{item.source}</Text>}
                      </Button>
                    );
                  });
                }
                if (page() === "pull-requests") {
                  return filteredResources().filter((item) => filterText(`${item.title} ${item.subtitle ?? ""}`)).map((raw) => {
                    const item = itemWithReviewStatus(raw);
                    const active = () => resource()?.id === item.id;
                    const number = item.title.split(" · ")[0];
                    const open = item.meta === "Open";
                    const merged = item.meta === "Merged";
                    const watched = !!watchedPrs()[item.id];
                    return (
                      <Button
                        accessibilityLabel={item.title}
                        class={`${sidebarRow} gap-1.5`}
                        selected={active()}
                        onPress={() => { selectedItem.set(raw); if (!sidebarDocked()) sidebarOverride.set(false); }}
                      >
                        <View class="flex-row items-center gap-1.5">
                          <View class={`flex-row items-center gap-1 rounded-md border px-1.5 py-0.5 ${open
                            ? "border-[#285139] bg-[#14281d]"
                            : merged
                              ? "border-[#423266] bg-[#211933]"
                              : "border-[#363640] bg-[#1e1e26]"}`}>
                            <Icon name="branch" size={10} color={open ? "#6cd095" : merged ? "#b49cf7" : "#9b9ba9"} />
                            <Text class={`font-mono text-[10px] font-medium ${open ? "text-[#6cd095]" : merged ? "text-[#b49cf7]" : "text-[#c4c4d0]"}`}>
                              {item.meta} {number}
                            </Text>
                          </View>
                          {watched && <Icon name="eye" size={11} color="#7aa2f7" />}
                          <Text class="flex-1 text-right font-mono text-[10px] text-[#757584]">{item.time}</Text>
                        </View>
                        <Text class="line-clamp-1 text-[12.5px] font-semibold text-[#ececf2]">{item.subtitle ?? item.title}</Text>
                        <View class="flex-row items-center gap-1.5">
                          <StatusDot color="#44c797" />
                          <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[10px] text-[#838391]">{item.repository ?? workspace().name}</Text>
                          {item.additions && <Text class="shrink-0 font-mono text-[10px] text-[#58b78f]">{item.additions}</Text>}
                          {item.deletions && <Text class="shrink-0 font-mono text-[10px] text-[#e16764]">{item.deletions.replace("−", "-")}</Text>}
                          {item.unresolved !== undefined && item.unresolved > 0 && (
                            <Text class="shrink-0 rounded border border-[#6e4e1e] bg-[#2e2212] px-1 py-0.5 font-mono text-[9.5px] text-[#f2be5c]">
                              {item.unresolved} unresolved
                            </Text>
                          )}
                        </View>
                      </Button>
                    );
                  });
                }
                return filteredResources().filter((item) => filterText(`${item.title} ${item.subtitle ?? ""}`)).map((item) => {
                  const active = () => resource()?.id === item.id;
                  const statusText = synced() ? "✓ synced" : item.syncStatus ?? "✓ synced";
                  const isSynced = statusText.startsWith("✓");
                  return (
                    <Button
                      accessibilityLabel={item.title}
                      class={`${sidebarRow} gap-1`}
                      selected={active()}
                      onPress={() => { selectedItem.set(item); repoVscodeOpened.set(false); if (!sidebarDocked()) sidebarOverride.set(false); }}
                    >
                      <View class="flex-row items-center gap-1.5">
                        <Icon name="folder" size={12} color={active() ? "#7aa2f7" : "#7c7c8a"} />
                        <Text class={`min-w-0 flex-1 line-clamp-1 font-mono text-[12px] font-semibold ${active() ? "text-[#f0f0f5]" : "text-[#d2d2dc]"}`}>{item.title}</Text>
                        {item.checkpoint && <Text class="shrink-0 font-mono text-[10px] text-[#6d6d7b]">{item.checkpoint}</Text>}
                      </View>
                      <View class="flex-row items-center gap-1 pl-4">
                        <Icon name="branch" size={10} color="#6d6d7b" />
                        <Text class="flex-1 font-mono text-[10px] text-[#7c7c8a]">{item.branch ?? "main"}</Text>
                        <Text class={`font-mono text-[10px] ${isSynced ? "text-[#58b78f]" : "text-[#e9a848]"}`}>{statusText}</Text>
                      </View>
                    </Button>
                  );
                });
              }}
            </Scroll>
            <View class="shrink-0 gap-1 border-t border-[#242428] bg-[#111115] p-2">
              <Menu
                placement="top"
                open={newMenuOpen()}
                onOpenChange={({ open }) => newMenuOpen.set(open)}
                offset={6}
                popupClass={`${workspaceSurfaceClass} w-[242px] gap-1 rounded-xl p-1.5 shadow-lg`}
                trigger={
                  <View role="button" accessibilityLabel="New conversation" class="h-[31px] flex-row items-center gap-2 rounded-[9px] border border-[#33333a] bg-[#19191f] px-2.5 hover:bg-[#222229]">
                    <View class="h-4 w-4 items-center justify-center rounded bg-[#303038]"><Icon name="plus" size={11} color="#dedee6" /></View>
                    <Text class="flex-1 text-[12px] font-semibold text-[#e5e5eb]">New</Text>
                    <Text class={shortcutClass}>⌘N</Text>
                    <Icon name="chevron" size={11} />
                  </View>
                }
              >
                <Text class="px-2 py-1 text-[10px] font-semibold uppercase text-[#9696a1]">{page() === "general" ? "General Chat" : `New in ${workspace().name}`}</Text>
                {page() !== "general" && (
                  <MenuItem accessibilityLabel="New Task" class="flex-row items-center gap-2 rounded-lg p-2 focus:bg-[#27272e] hover:bg-[#27272e]" onSelect={() => openAction("task")}>
                    <Icon name="plus" color="#6dc39e" size={15} />
                    <View class="flex-1 gap-0.5">
                      <Text class="text-xs font-semibold text-[#ededf1]">New Task</Text>
                      <Text class="text-[10px] text-[#9696a1]">Multi-repo isolated worktrees</Text>
                    </View>
                    <Text class={shortcutClass}>T</Text>
                  </MenuItem>
                )}
                <MenuItem accessibilityLabel="New Workspace Chat" class="flex-row items-center gap-2 rounded-lg p-2 focus:bg-[#27272e] hover:bg-[#27272e]" onSelect={startNewChat}>
                  <Icon name="bubble" color="#7ea9f4" size={15} />
                  <View class="flex-1 gap-0.5">
                    <Text class="text-xs font-semibold text-[#ededf1]">{page() === "general" ? "New Chat" : "New Workspace Chat"}</Text>
                    {page() !== "general" && <Text class="text-[10px] text-[#9696a1]">Read-only workspace Q&A</Text>}
                  </View>
                  <Text class={shortcutClass}>C</Text>
                </MenuItem>
              </Menu>
              <View class="flex-row items-center justify-between">
                <IconButton label="Threads" icon="bubble" size={14} selected={page() === "threads"} onPress={() => navigate("threads")} />
                <IconButton label="Artifacts" icon="layers" size={14} selected={page() === "artifacts"} onPress={() => navigate("artifacts")} />
                <IconButton label="Pull Requests" icon="branch" size={14} selected={page() === "pull-requests"} onPress={() => navigate("pull-requests")} />
                <IconButton label="Repositories" icon="folder" size={14} selected={page() === "repositories"} onPress={() => navigate("repositories")} />
                <IconButton label="Workspace Settings" icon="settings" size={14} selected={page() === "settings"} onPress={() => navigate("settings")} />
              </View>
            </View>
          </View>
        )}

        <View class="min-h-0 min-w-0 flex-1">
          <View class="h-10 shrink-0 flex-row items-center gap-2 border-b border-[#242428] px-3">
            {() => taskSurface() && conversation() ? (
              <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
                <WorkspaceMark initials={workspace().initials} color={workspace().color} />
                {windowSize().width >= 900 && (
                  <>
                    <Text class="shrink-0 text-[12px] text-[#8d8d9b]">{workspace().name}</Text>
                    <Text class="shrink-0 text-[12px] text-[#4e4e5a]">/</Text>
                  </>
                )}
                <Button accessibilityLabel="Back to task thread" onPress={closeDetail} class="min-w-0 shrink rounded px-0.5 hover:bg-[#191921] focus-visible:border-[#729ce3]">
                  <Text class="line-clamp-1 text-[12px] text-[#9b9ba8]">
                    {conversation()?.number ? `#${conversation()?.number} ` : ""}{conversation()?.title}
                  </Text>
                </Button>
                <Text class="shrink-0 text-[12px] text-[#4e4e5a]">/</Text>
                <Text class="shrink-0 text-[12px] font-semibold text-[#efeff4]">
                  {taskDiff() ? `Diff · ${diffActiveRepo() ?? workspace().name}` : "Editor"}
                </Text>
              </View>
            ) : activeReview() && conversation() ? (
              <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
                <WorkspaceMark initials={workspace().initials} color={workspace().color} />
                <Button accessibilityLabel="Back to task thread" onPress={closeDetail} class="min-w-0 shrink rounded px-0.5 hover:bg-[#191921] focus-visible:border-[#729ce3]">
                  <Text class="line-clamp-1 text-[12px] text-[#9b9ba8]">
                    {conversation()?.number ? `#${conversation()?.number} ` : ""}{conversation()?.title}
                  </Text>
                </Button>
                <Text class="shrink-0 text-[12px] text-[#4e4e5a]">/</Text>
                <Text class="shrink-0 text-[12px] font-semibold text-[#efeff4]">{activeReview()!.title}</Text>
                {conversation()?.status && (
                  <MenuButton
                    accessibilityLabel="Task status" class="h-6 shrink-0 flex-row items-center gap-1.5 rounded-full border border-[#35353d] bg-[#141418] px-2"
                    items={Object.keys(statusColors).map((status) => ({ id: status, label: status, checked: status === conversation()?.status }))}
                    onSelect={({ id }) => { const active = conversation(); if (active) replaceConversation({ ...active, status: id as Status }); }}
                  >
                    <StatusDot color={statusColors[conversation()?.status ?? "To Do"]} />
                    {windowSize().width >= 675 && <Text class="text-[10px] text-[#d6d6de]">{conversation()?.status}</Text>}
                    <Icon name="chevron" size={10} />
                  </MenuButton>
                )}
              </View>
            ) : page() === "artifacts" && resource() ? (
              <View class="min-w-0 flex-1 flex-row items-center gap-2">
                <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
                  <WorkspaceMark initials={workspace().initials} color={workspace().color} />
                  {windowSize().width >= 900 && (
                    <>
                      <Text class="shrink-0 text-[12px] text-[#8d8d9b]">{workspace().name}</Text>
                      <Text class="shrink-0 text-[12px] text-[#4e4e5a]">/</Text>
                    </>
                  )}
                  <Text class="min-w-0 shrink line-clamp-1 text-[12px] font-semibold text-[#efeff4]">{resource()!.title}</Text>
                  {resource()!.meta && (
                    <Text class="shrink-0 rounded border border-[#2d2d35] bg-[#16161c] px-1.5 py-0.5 font-mono text-[10px] text-[#a6a6b4]">
                      {resource()!.meta}
                    </Text>
                  )}
                  {resource()!.subtitle && windowSize().width >= 980 && (
                    <Text class="shrink-0 text-[11px] text-[#7c7c8a]">{resource()!.subtitle}</Text>
                  )}
                </View>
                <View class="shrink-0 flex-row items-center gap-1.5">
                  <View class="flex-row items-center rounded-lg border border-[#292931] bg-[#0c0c10] p-0.5">
                    {(["preview", "source"] as const).map((mode) => (
                      <Button
                        accessibilityLabel={mode === "preview" ? "Preview" : "Source"}
                        selected={artifactMode() === mode}
                        onPress={() => artifactMode.set(mode)}
                        class="h-[22px] items-center justify-center rounded-md px-2 hover:bg-[#191921] selected:bg-[#1f1f28]"
                      >
                        <Text class={`text-[11px] ${artifactMode() === mode ? "font-medium text-[#efeff5]" : "text-[#7d7d8c]"}`}>
                          {mode === "preview" ? "Preview" : "Source"}
                        </Text>
                      </Button>
                    ))}
                  </View>
                  {resource()!.source && (
                    <Button
                      accessibilityLabel={`Open ${resource()!.source!.split(" · ")[0]}`}
                      onPress={() => {
                        const targetTask = resource()!.source!.includes("#71") ? "share-links" : "rpc-migration";
                        batch(() => { navigate("threads"); choose(targetTask); });
                      }}
                      class="h-6 flex-row items-center gap-1 rounded-md border border-[#2b2b33] bg-[#141418] px-2 hover:bg-[#202028]"
                    >
                      <Icon name="check" size={11} color="#58b78f" />
                      <Text class="text-[11px] font-medium text-[#d2d2dc]">{resource()!.source!.split(" · ")[0]}</Text>
                    </Button>
                  )}
                  <IconButton
                    label="Toggle Artifact Chat"
                    icon="panelRight"
                    class="h-7 w-7"
                    size={15}
                    selected={artifactChatOpen()}
                    onPress={() => artifactChatOpen.update((v) => !v)}
                  />
                </View>
              </View>
            ) : page() === "pull-requests" && resource() ? (
              <View class="min-w-0 flex-1 flex-row items-center gap-2">
                {(() => {
                  const pr = resource()!;
                  const number = pr.title.split(" · ")[0];
                  const open = pr.meta === "Open";
                  const merged = pr.meta === "Merged";
                  const watched = !!watchedPrs()[pr.id];
                  const approved = !!approvedPrs()[pr.id];
                  return (
                    <>
                      <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
                        <WorkspaceMark initials={workspace().initials} color={workspace().color} />
                        <View class={`shrink-0 flex-row items-center gap-1 rounded-md border px-1.5 py-0.5 ${open
                          ? "border-[#285139] bg-[#14281d]"
                          : merged
                            ? "border-[#423266] bg-[#211933]"
                            : "border-[#363640] bg-[#1e1e26]"}`}>
                          <Icon name="branch" size={10} color={open ? "#6cd095" : merged ? "#b49cf7" : "#9b9ba9"} />
                          <Text class={`font-mono text-[10px] font-medium ${open ? "text-[#6cd095]" : merged ? "text-[#b49cf7]" : "text-[#c4c4d0]"}`}>
                            {pr.meta}
                          </Text>
                        </View>
                        <Text class="shrink-0 font-mono text-[12px] text-[#8d8d9c]">{number}</Text>
                        <Text class="min-w-0 shrink line-clamp-1 text-[12px] font-semibold text-[#efeff4]">
                          {pr.subtitle ?? pr.title}
                        </Text>
                        {pr.branch && windowSize().width >= 1120 && (
                          <View class="shrink-0 flex-row items-center gap-1 rounded border border-[#282830] bg-[#131318] px-1.5 py-0.5">
                            <Icon name="branch" size={10} color="#6d6d7b" />
                            <Text class="font-mono text-[10px] text-[#8d8d9c]">{pr.branch}</Text>
                          </View>
                        )}
                        {pr.additions && windowSize().width >= 1020 && (
                          <View class="shrink-0 flex-row items-center gap-1">
                            <Text class="font-mono text-[10.5px] text-[#58b78f]">{pr.additions}</Text>
                            {pr.deletions && <Text class="font-mono text-[10.5px] text-[#e16764]">{pr.deletions.replace("−", "-")}</Text>}
                          </View>
                        )}
                        {pr.checksDetail && windowSize().width >= 1200 && (
                          <View class={`shrink-0 flex-row items-center gap-1 rounded-md border px-2 py-0.5 ${pr.checks === "Passing"
                            ? "border-[#285139] bg-[#14281d]"
                            : "border-[#5d461d] bg-[#261d10]"}`}>
                            <Icon name="check" size={10} color={pr.checks === "Passing" ? "#6cd095" : "#e9b343"} />
                            <Text class={`font-mono text-[10px] ${pr.checks === "Passing" ? "text-[#6cd095]" : "text-[#e9b343]"}`}>{pr.checksDetail}</Text>
                            <Icon name="chevron" size={9} color={pr.checks === "Passing" ? "#6cd095" : "#e9b343"} />
                          </View>
                        )}
                      </View>
                      <View class="shrink-0 flex-row items-center gap-1.5">
                        {windowSize().width >= 960 && (
                          <Button
                            accessibilityLabel="Checkout PR"
                            onPress={() => batch(() => { navigate("repositories"); selectedItem.set(previewRepositories.find((r) => r.title === pr.repository) ?? previewRepositories[0]); })}
                            class="h-6 flex-row items-center gap-1 rounded-md border border-[#2b2b34] bg-[#15151b] px-2 hover:bg-[#21212a]"
                          >
                            <Icon name="folder" size={11} color="#9b9ba9" />
                            <Text class="text-[11px] font-medium text-[#d2d2dc]">Checkout</Text>
                          </Button>
                        )}
                        <Button
                          accessibilityLabel={watched ? "Watching PR" : "Watch PR"}
                          selected={watched}
                          onPress={() => watchedPrs.update((entries) => ({ ...entries, [pr.id]: !entries[pr.id] }))}
                          class="h-6 flex-row items-center gap-1 rounded-md border border-[#2b2b34] bg-[#15151b] px-2 hover:bg-[#21212a] selected:border-[#344975] selected:bg-[#152038]"
                        >
                          <Icon name="eye" size={11} color={watched ? "#8cb5ff" : "#9b9ba9"} />
                          <Text class={`text-[11px] font-medium ${watched ? "text-[#8cb5ff]" : "text-[#c8c8d4]"}`}>{watched ? "Watching" : "Watch"}</Text>
                        </Button>
                        <Button
                          accessibilityLabel={approved ? "PR Approved" : "Approve PR"}
                          onPress={() => approvedPrs.update((entries) => ({ ...entries, [pr.id]: true }))}
                          class={`h-6 flex-row items-center gap-1 rounded-md px-2.5 ${approved
                            ? "border border-[#2c5742] bg-[#162d22]"
                            : "bg-[#ededf2] hover:bg-white"}`}
                        >
                          <Icon name="check" size={11} color={approved ? "#6cd095" : "#16161c"} />
                          <Text class={`text-[11px] font-semibold ${approved ? "text-[#74d6af]" : "text-[#141419]"}`}>{approved ? "Approved" : "Approve PR"}</Text>
                        </Button>
                        <IconButton
                          label="Toggle PR Review Chat"
                          icon="panelRight"
                          class="h-7 w-7"
                          size={15}
                          selected={prChatOpen()}
                          onPress={() => prChatOpen.update((v) => !v)}
                        />
                      </View>
                    </>
                  );
                })()}
              </View>
            ) : page() === "repositories" && resource() ? (
              <View class="min-w-0 flex-1 flex-row items-center gap-2">
                <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
                  <WorkspaceMark initials={workspace().initials} color={workspace().color} />
                  <Text class="shrink-0 text-[12px] text-[#8d8d9b]">{workspace().name}</Text>
                  <Text class="shrink-0 text-[12px] text-[#4e4e5a]">/</Text>
                  <Text class="shrink-0 text-[12px] font-semibold text-[#efeff4]">{resource()!.title}</Text>
                  {windowSize().width >= 960 && (
                    <>
                      <Text class="shrink-0 text-[11px] text-[#4e4e5a]">·</Text>
                      <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#757584]">
                        ~/devcroft-next/workspaces/{workspace().id}/repos/{resource()!.title}
                      </Text>
                    </>
                  )}
                </View>
                <View class="shrink-0 flex-row items-center gap-1.5">
                  <Button
                    accessibilityLabel={repoDirty() ? "Save repository file" : "Saved"}
                    disabled={!repoDirty()}
                    onPress={() => saveRepoFile?.()}
                    class={`h-6 flex-row items-center gap-1 rounded-md border px-2 ${repoDirty()
                      ? "border-[#355c4c] bg-[#162922] hover:bg-[#1d362c]"
                      : "border-[#27272e] bg-[#151519] opacity-85"}`}
                  >
                    <Icon name="check" size={11} color={repoDirty() ? "#62c99d" : "#6c6c79"} />
                    <Text class={`text-[11px] font-medium ${repoDirty() ? "text-[#74d6af]" : "text-[#7a7a88]"}`}>{repoDirty() ? "Save" : "Saved"}</Text>
                  </Button>
                  <Button
                    accessibilityLabel="Open repository in VS Code"
                    onPress={() => repoVscodeOpened.set(true)}
                    class="h-6 flex-row items-center gap-1 rounded-md border border-[#2d3852] bg-[#161a24] px-2 hover:bg-[#1e2433]"
                  >
                    <Icon name="externalLink" size={11} color="#7aa2f7" />
                    <Text class="text-[11px] font-medium text-[#dce4f7]">{repoVscodeOpened() ? "Opened" : "VS Code"}</Text>
                  </Button>
                  <Button
                    accessibilityLabel="Open repository terminal"
                    onPress={() => headerDialog.set("terminal")}
                    class="h-6 flex-row items-center gap-1 rounded-md border border-[#2b2b34] bg-[#15151b] px-2 hover:bg-[#21212a]"
                  >
                    <Icon name="terminal" size={11} color="#9b9ba9" />
                    <Text class="text-[11px] font-medium text-[#d2d2dc]">Terminal</Text>
                  </Button>
                </View>
              </View>
            ) : page() === "settings" ? (
              <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
                <WorkspaceMark initials={workspace().initials} color={workspace().color} />
                <Text class="shrink-0 text-[12px] text-[#8d8d9b]">{workspace().name}</Text>
                <Text class="shrink-0 text-[12px] text-[#4e4e5a]">/</Text>
                <Text class="shrink-0 text-[12px] text-[#8d8d9b]">Settings</Text>
                <Text class="shrink-0 text-[12px] text-[#4e4e5a]">/</Text>
                <Text class="min-w-0 shrink line-clamp-1 text-[12px] font-semibold text-[#efeff4]">{settingsSection()}</Text>
              </View>
            ) : (
              <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
                {page() !== "general" && <WorkspaceMark initials={workspace().initials} color={workspace().color} />}
                {browsing() && windowSize().width >= 1050 && conversation() && <Text class="text-[12px] text-[#a1a1ad]">{page() === "general" ? "General Chat" : workspace().name} /</Text>}
                <Text class="min-w-0 shrink line-clamp-1 text-[12px] font-semibold text-[#e9e9ee]">{browsing() ? conversation()?.title ?? pages[page()] : pages[page()]}</Text>
                {browsing() && conversation()?.readOnly && (
                  <Text class="shrink-0 rounded-full border border-[#2b3c61] bg-[#141e33] px-2 py-0.5 font-mono text-[10px] text-[#8ab4fb]">read-only</Text>
                )}
                {task() && conversation()?.number && <Text class="shrink-0 rounded-full bg-[#153128] px-1.5 py-0.5 font-mono text-[10px] text-[#69d5a7]">#{conversation()?.number}</Text>}
                {task() && conversation()?.status && (
                  <MenuButton
                    accessibilityLabel="Task status" class="h-6 shrink-0 flex-row items-center gap-1.5 rounded-full border border-[#35353d] bg-[#141418] px-2"
                    items={Object.keys(statusColors).map((status) => ({ id: status, label: status, checked: status === conversation()?.status }))}
                    onSelect={({ id }) => { const active = conversation(); if (active) replaceConversation({ ...active, status: id as Status }); }}
                  >
                    <StatusDot color={statusColors[conversation()?.status ?? "To Do"]} />
                    {windowSize().width >= 675 && <Text class="text-[10px] text-[#d6d6de]">{conversation()?.status}</Text>}
                    <Icon name="chevron" size={10} />
                  </MenuButton>
                )}
              </View>
            )}
            {task() && (
              <View class="shrink-0 flex-row items-center gap-1">
                {taskSurface() && (
                  windowSize().width >= 1000
                    ? <ToolbarButton label="Thread" icon="arrowLeft" onPress={closeDetail} />
                    : <IconButton label="Thread" icon="arrowLeft" size={13} class="h-6 w-6" onPress={closeDetail} />
                )}
                {taskTools.map(({ id, title, icon }) => {
                  const terminalSelected = id === "terminal" && taskTerminalOpen();
                  const reviewSelected = id === "review" && !!activeReview();
                  const selected = id === "terminal" ? terminalSelected : id === "review" ? reviewSelected : tool() === id;
                  const blueSelected = (id === "editor" || id === "diff") && selected;
                  const activeClass = terminalSelected
                    ? "selected:border-[#365a4c] selected:bg-[#192520]"
                    : reviewSelected
                      ? "selected:border-[#423861] selected:bg-[#191625]"
                      : blueSelected
                        ? "selected:border-[#3c507a] selected:bg-[#171e2f]"
                        : "";
                  const iconColor = terminalSelected ? "#62c99d" : id === "review" ? "#a78bfa" : blueSelected ? "#8fb4ff" : undefined;
                  return windowSize().width >= 1000
                    ? <ToolbarButton label={title} icon={icon} color={iconColor}
                        class={activeClass} selected={selected} onPress={() => selectTool(id)} />
                    : <IconButton label={title} icon={icon} size={13} class={`h-6 w-6 ${activeClass}`} selected={selected} onPress={() => selectTool(id)} />;
                })}
                {taskSurface() && <View class="mx-0.5 h-3.5 w-px bg-[#26262c]" />}
                <IconButton
                  label={taskSurface() ? "Toggle task thread panel" : "Toggle task inspector"}
                  icon="panelRight"
                  class="h-7 w-7"
                  size={15}
                  selected={taskSurface() ? false : inspectorOpen()}
                  onPress={() => taskSurface() ? sideThreadOverride.set(!sideThreadOpen()) : inspectorOverride.set(!inspectorOpen())}
                />
              </View>
            )}
          </View>

          <ResizablePanelGroup axis="vertical" class="min-h-0 flex-1" handleAccessibilityLabel="Resize task terminal"
            handleClass="bg-[#28282e] group-hover:bg-[#50505c] group-active:bg-[#62a78b]"
            handleThumbClass="h-9 w-[3px] rounded-full bg-[#494953] group-hover:bg-[#848490] group-active:bg-[#79b79e]">
            <ResizablePanel minSize={160} class="relative min-h-0 flex-row">
              {() => browsing() ? (
                taskEditor() && conversation() ? (
                  <TaskEditor
                    workspace={workspace()}
                    conversation={conversation()!}
                    items={taskItems()}
                    initialRepository={inspection()?.section === "repositories" ? inspection() : undefined}
                    draft={drafts()[selected()!] ?? ""}
                    threadOpen={sideThreadOpen()}
                    savedFiles={editorSavedFiles()}
                    draftFiles={editorDraftFiles()}
                    onSaveFile={(key, content) => batch(() => {
                      editorSavedFiles.update((entries) => ({ ...entries, [key]: content }));
                      editorDraftFiles.update((entries) => {
                        const next = { ...entries };
                        delete next[key];
                        return next;
                      });
                    })}
                    onDraftFile={(key, content) => editorDraftFiles.update((entries) => ({ ...entries, [key]: content }))}
                    onDraftMessage={updateDraft}
                    onSubmitMessage={send}
                    onModel={changeModel}
                    onApprove={(item) => updateAgent(item, "Running")}
                    onOpenItem={(item) => openItem(item)}
                    onBack={closeDetail}
                    onOpenThreadPanel={() => sideThreadOverride.set(true)}
                  />
                ) : taskDiff() && conversation() ? (
                  <TaskDiff
                    workspace={workspace()}
                    conversation={conversation()!}
                    items={taskItems()}
                    initialRepository={inspection()?.section === "repositories" ? inspection() : undefined}
                    draft={drafts()[selected()!] ?? ""}
                    threadOpen={sideThreadOpen()}
                    onActiveRepositoryChange={(repoName) => diffActiveRepo.set(repoName)}
                    onDraftMessage={updateDraft}
                    onSubmitMessage={send}
                    onModel={changeModel}
                    onApprove={(item) => updateAgent(item, "Running")}
                    onOpenItem={(item) => openItem(item)}
                    onOpenEditor={(repo) => openItem(repo, "editor")}
                    onBack={closeDetail}
                    onOpenThreadPanel={() => sideThreadOverride.set(true)}
                  />
                ) : (
                  <>
                    <View class="min-h-0 min-w-0 flex-1">
                      {activeReview() && conversation() ? (
                        <TaskReviewThread
                          conversation={conversation()!}
                          item={activeReview()!}
                          items={taskItems()}
                          draft={drafts()[`review:${activeReview()!.id}`] ?? ""}
                          compact={compact()}
                          onDraft={(value) => drafts.update((entries) => ({ ...entries, [`review:${activeReview()!.id}`]: value }))}
                          onSubmit={(text) => sendReviewMessage(activeReview()!, text)}
                          onCompact={() => compact.update((enabled) => !enabled)}
                          onModel={(modelSelection) => updateReviewThread(activeReview()!, (review) => ({ ...review, modelSelection }))}
                          onOpen={openItem}
                          onBack={closeDetail}
                          onAddressInMain={() => addressReviewInMain(activeReview()!)}
                        />
                      ) : inDetail() ? (
                        <WorkspaceDetail item={currentInspection()} tool={tool()} workspace={workspace()} onBack={closeDetail} onApprove={(item) => updateAgent(item, "Running")} resolvedComments={resolvedComments()} onResolve={resolveComment} />
                      ) : conversation() ? (
                        <WorkspaceConversation conversation={conversation()!} items={taskItems()} draft={drafts()[selected()!] ?? ""} compact={compact()} composerOpen
                          placeholder={conversation()?.readOnly ? "Ask across workspace repos (read-only). @ files, [[wiki]]" : undefined}
                          onDraft={updateDraft} onSubmit={send} onCompact={() => compact.update((enabled) => !enabled)} onModel={changeModel} onOpen={openItem} />
                      ) : (
                        <View class="min-w-0 flex-1 items-center justify-center gap-3">
                          <Text class="text-sm text-[#a1a1ad]">Start a conversation in {page() === "general" ? "General Chat" : workspace().name}.</Text>
                          <ToolbarButton label="New chat" icon="plus" onPress={startNewChat} />
                        </View>
                      )}
                    </View>
                    {task() && inspectorOpen() && <WorkspaceInspector items={taskItems()} selectedId={inDetail() ? inspection()?.id : "main"}
                      collapsed={collapsedInspectorSections()} overlay={!inspectorDocked()} onToggleSection={toggleInspectorSection}
                      onSelect={openInspectorItem} onCreateChild={() => action.set("child")} onClose={() => inspectorOverride.set(false)} />}
                  </>
                )
              ) : page() === "settings" ? (
                <WorkspaceSettings workspace={workspace()} section={settingsSection()} onSave={saveWorkspace} />
              ) : page() === "artifacts" && resource() ? (
                <ArtifactView
                  item={resource()!}
                  mode={artifactMode()}
                  chatOpen={artifactChatOpen()}
                  onToggleChat={() => artifactChatOpen.update((v) => !v)}
                />
              ) : page() === "pull-requests" && resource() ? (
                <PullRequestView
                  item={resource()!}
                  resolvedComments={resolvedComments()}
                  chatOpen={prChatOpen()}
                  onResolve={resolveComment}
                  onApprovePr={() => approvedPrs.update((entries) => ({ ...entries, [resource()!.id]: true }))}
                  onToggleChat={() => prChatOpen.update((v) => !v)}
                />
              ) : page() === "repositories" && resource() ? (
                <RepositoryView
                  workspace={workspace()}
                  item={resource()!}
                  savedFiles={editorSavedFiles()}
                  draftFiles={editorDraftFiles()}
                  onSaveFile={(key, content) => batch(() => {
                    editorSavedFiles.update((entries) => ({ ...entries, [key]: content }));
                    editorDraftFiles.update((entries) => {
                      const next = { ...entries };
                      delete next[key];
                      return next;
                    });
                  })}
                  onDraftFile={(key, content) => editorDraftFiles.update((entries) => ({ ...entries, [key]: content }))}
                  onDirtyChange={(dirty, save) => { repoDirty.set(dirty); saveRepoFile = save; }}
                />
              ) : (
                <View class="min-w-0 flex-1 gap-4 p-5">
                  <Text class="text-[20px] font-semibold text-[#eeeeF2]">{pages[page()]}</Text>
                  {page() === "tools" ? <View class="self-start"><ToolbarButton label="Open workspace terminal" icon="terminal" onPress={() => toggleHeaderDialog("terminal")} /></View>
                    : <Text class="text-sm text-[#a1a1ad]">{page() === "wiki" ? "Dashboard token migration · Runbook" : `No ${pages[page()].toLowerCase()} in this workspace.`}</Text>}
                </View>
              )}
            </ResizablePanel>
            <ResizablePanel minSize={112} visible={taskTerminalVisible()}
              size={taskTerminalHeight() ?? Math.min(512, Math.round(windowSize().height * 0.42))} onResize={saveTaskTerminalHeight}>
              <TaskTerminal open={taskTerminalVisible()} workspace={workspace()} task={task() ? conversation() : undefined} items={taskItems()}
                onClose={() => taskTerminalOpen.set(false)} />
            </ResizablePanel>
          </ResizablePanelGroup>
        </View>
      </View>
      <WorkspaceTerminal open={headerDialog() === "terminal"} workspace={workspace()}
        repositories={workspace().id === initialWorkspace.id ? previewRepositories.map(({ title }) => title) : []} onClose={() => closeHeaderDialog("terminal")} />
      {() => headerDialog() === "switcher" && <WorkspaceQuickSwitcher groups={switcherGroups()} onClose={() => closeHeaderDialog("switcher")} />}
      {() => action() === "review" ? (
        <StartReviewDialog
          workspace={workspace()}
          task={task() ? conversation() : undefined}
          repositories={actionRepositories()}
          onClose={() => batch(() => { action.set(undefined); reviewRepository.set(undefined); })}
          onSubmit={startIndependentReview}
        />
      ) : action() === "task" ? (
        <CreateTaskDialog
          workspace={workspace()}
          repositories={actionRepositories()}
          initialSelection={workspace().configuration?.defaultModel ?? conversation()?.modelSelection ?? defaultModelSelection}
          onClose={() => action.set(undefined)}
          onSubmit={submitAction}
        />
      ) : action() === "child" ? (
        <WorkspaceActionDialog initialModel={(conversation()?.modelSelection ?? defaultModelSelection).model}
          onClose={() => action.set(undefined)} onSubmit={submitAction} />
      ) : null}
      {() => createWorkspaceOpen() && <CreateWorkspaceDialog workspaces={workspaces()} onClose={() => createWorkspaceOpen.set(false)} onCreate={createWorkspace} />}
    </View>
  );
}
