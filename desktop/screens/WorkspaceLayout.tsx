import { Scroll, Text, View, batch, cleanup, computed, effect, keymap, signal, windowSize, type InputRef } from "nsh";
import { Button, Input, Menu, MenuButton, MenuItem } from "nsh/base";
import { titleBar } from "nsh/desktop";
import { CreateWorkspaceDialog } from "./CreateWorkspaceDialog";
import { WorkspaceActionDialog, models, type WorkspaceAction, type WorkspaceActionValues } from "./WorkspaceActionDialog";
import { AgentsPopover, ToolbarButton, toolbarButtonClass } from "./WorkspaceActivity";
import { WorkspaceConversation } from "./WorkspaceConversation";
import { WorkspaceInspector } from "./WorkspaceInspector";
import { WorkspaceSwitcher } from "./WorkspaceSwitcher";
import { DemoTerminal, WorkspaceDetail, WorkspaceSettings, settingsSections, taskTools, type TaskTool } from "./WorkspaceViews";
import { Icon, IconButton, StatusDot, WorkspaceMark, workspaceSurfaceClass } from "./workspaceUI";
import {
  devcroftConversations, generalConversations, previewAgents, previewArtifacts, previewConversations, previewPullRequests, previewRepositories, previewWorkspaces,
  workspacePath, type AgentStatus, type Conversation, type InspectorItem, type InspectorSection, type PreviewWorkspace, type Status,
} from "./workspacePreview";

type Page = "threads" | "general" | "artifacts" | "pull-requests" | "repositories" | "settings" | "tools" | "wiki";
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
  const model = signal("opus");
  const effort = signal("High");
  const terminalOpen = signal(false);
  const sidebarDocked = computed(() => windowSize().width >= 800);
  const inspectorDocked = computed(() => windowSize().width >= 1140);
  const sidebarOverride = signal<boolean>();
  const inspectorOverride = signal<boolean>();
  const sidebarOpen = computed(() => sidebarOverride() ?? sidebarDocked());
  const inspectorOpen = computed(() => inspectorOverride() ?? inspectorDocked());
  const selectedItem = signal<InspectorItem>();
  const tool = signal<TaskTool>();
  const inspection = signal<InspectorItem>();
  const settingsSection = signal(settingsSections[0]);
  const filters = ["All", "Open", "Draft", "Watched"] as const;
  const prFilter = signal<(typeof filters)[number]>("All");
  const synced = signal(false);
  const agentStatuses = signal<Record<string, AgentStatus>>({});
  const extraAgents = signal<InspectorItem[]>([]);
  const agents = computed(() => [...previewAgents, ...extraAgents()].map((agent) => {
    const status = agentStatuses()[agent.id];
    return status ? { ...agent, status, meta: undefined } : agent;
  }));
  const resolvedComments = signal<string[]>([]);
  const itemWithReviewStatus = (item: InspectorItem) => item.unresolved === undefined ? item : {
    ...item, unresolved: item.unresolved - resolvedComments().filter((comment) => comment.startsWith(`${item.id}/`)).length,
  };
  const resolveComment = (id: string) => resolvedComments.update((comments) => comments.includes(id) ? comments : [...comments, id]);
  const taskItems = computed(() => (conversation()?.items ?? []).map((item) => itemWithReviewStatus(agents().find(({ id }) => id === item.id) ?? item)));
  const task = () => page() === "threads" && conversation()?.kind === "task";
  const browsing = () => page() === "threads" || page() === "general";
  const inDetail = () => !!inspection() || !!tool();
  const inbox = signal(previewPullRequests.slice(0, 2));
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
    page() !== "pull-requests" || prFilter() === "All" || (prFilter() === "Watched" ? item.id === "pr-74" : item.meta === prFilter())));
  const resource = computed(() => {
    const item = selectedItem() ?? filteredResources()[0];
    return item && itemWithReviewStatus(item);
  });
  const currentInspection = computed(() => {
    const item = inspection();
    if (!item) return undefined;
    return item.section === "pull-requests" ? taskItems().find(({ id }) => id === item.id) ?? item : item;
  });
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

  const saveWorkspace = (next: PreviewWorkspace) => batch(() => {
    workspaces.update((entries) => entries.some(({ id }) => id === next.id) ? entries.map((item) => item.id === next.id ? next : item) : [...entries, next]);
    workspace.set(next);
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
  const newConversation = (kind: Conversation["kind"], values: WorkspaceActionValues) => batch(() => {
    if (!browsing() || (page() === "general" && kind === "task")) navigate("threads");
    const id = `local-${++nextLocalId}`;
    const title = values.title || values.prompt.split("\n")[0].slice(0, 72) || "New chat";
    setConversations([{
      id, kind, title, time: "Now", description: values.prompt ? "1 message" : "Draft",
      status: kind === "task" ? "To Do" : undefined,
      messages: values.prompt ? [{ id: "initial", author: "user", time: "Just now", text: values.prompt }] : [],
    }, ...conversations()]);
    model.set(values.model);
    effort.set(values.effort);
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
  cleanup(keymap.bind("mod+k", () => { if (!createWorkspaceOpen() && !action()) focusSearch(); }, { when: "always" }));
  cleanup(keymap.bind("mod+n", () => { if (!createWorkspaceOpen() && !action()) action.set("chat"); }, { when: "always" }));

  const openAction = (mode: WorkspaceAction) => batch(() => {
    newMenuOpen.set(false);
    action.set(mode);
  });
  effect(() => {
    if (!newMenuOpen()) return;
    const chat = keymap.bind("c", () => openAction("chat"));
    const task = page() === "general" ? undefined : keymap.bind("t", () => openAction("task"));
    return () => { chat(); task?.(); };
  });

  const openItem = (item: InspectorItem, nextTool?: TaskTool) => batch(() => {
    inspection.set(item);
    tool.set(nextTool);
    if (!sidebarDocked()) sidebarOverride.set(undefined);
  });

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

  const submitAction = (values: WorkspaceActionValues) => batch(() => {
    const mode = action();
    action.set(undefined);
    if (mode === "review") {
      const active = conversation();
      if (!active) return;
      const item: InspectorItem = {
        id: `review-${++nextLocalId}`, section: "threads", title: "Independent review", status: "Running",
        subtitle: `${models.find(({ id }) => id === values.model)?.label} · ${values.effort} · a1b2c3d`,
        detail: values.prompt || "Review the task changes in a disposable snapshot.",
      };
      extraAgents.update((agents) => [...agents, item]);
      replaceConversation({ ...active, items: [...(active.items ?? []), item] });
      openItem(item);
    } else if (mode) newConversation(mode, values);
  });

  const selectTool = (id: TaskTool) => batch(() => {
    if (id === "review") {
      action.set("review");
      return;
    }
    if (id === "terminal") {
      terminalOpen.update((open) => !open);
      return;
    }
    const wasSelected = tool() === id && !inspection();
    closeDetail();
    if (!wasSelected) tool.set(id);
  });

  return (
    <View class="min-h-0 flex-1 bg-[#0a0a0b]">
      <View
        class="relative shrink-0 flex-row items-center border-b border-[#303035] bg-[#1d1d21]"
        desktop={{ windowDrag: true }}
        style={{ height: titleBar().height || 34, paddingLeft: titleBar().left + 8, paddingRight: titleBar().right + 8 }}
      >
        <IconButton label={sidebarOpen() ? "Hide conversations" : "Show conversations"} icon="panelLeft" size={14} class="h-6 w-6" onPress={() => sidebarOverride.set(!sidebarOpen())} />
        {windowSize().width >= 720 && <View class="pointer-events-none absolute inset-0 items-center justify-center"><Text class="text-[12px] font-semibold text-[#aaaab4]">Devcroft Next</Text></View>}
        <View class="flex-1" />
        <View desktop={{ windowDrag: false }} class="shrink-0 flex-row items-center gap-1.5">
          <AgentsPopover agents={agents()} onOpen={jumpToAgent} onStop={(agent) => updateAgent(agent, "Completed")} />
          <MenuButton
            accessibilityLabel="Inbox" class={toolbarButtonClass}
            items={inbox().length ? inbox().map(({ id, title, subtitle }) => ({ id, label: `${title} · ${subtitle}` })) : [{ id: "empty", label: "Inbox is empty", disabled: true }]}
            onSelect={({ id }) => {
              const item = inbox().find((entry) => entry.id === id);
              if (!item) return;
              batch(() => {
                switchWorkspace(workspaces().find((entry) => entry.id === initialWorkspace.id) ?? initialWorkspace);
                navigate("pull-requests");
                selectedItem.set(item);
                inbox.update((items) => items.filter((entry) => entry.id !== id));
              });
            }}
          >
            <Icon name="inbox" size={13} />
            <Text class="text-[11px] text-[#b5b5c0]">Inbox</Text>
            <Text class="rounded bg-[#303036] px-1 text-[10px] font-semibold text-[#dddde5]">{inbox().length}</Text>
          </MenuButton>
        </View>
      </View>

      <View class="relative min-h-0 flex-1 flex-row">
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
              <View class="flex-row gap-1 px-2 pt-2">
                {filters.map((filter) => (
                  <Button class={`${toolbarButtonClass} flex-1 px-1`} selected={prFilter() === filter} onPress={() => batch(() => { prFilter.set(filter); selectedItem.set(undefined); })}>
                    <Text class="text-[10px] text-[#c6c6d0]">{filter}</Text>
                  </Button>
                ))}
              </View>
            )}
            {page() === "repositories" && resources().length > 0 && (
              <View class="flex-row items-center justify-between px-3 pt-2">
                <Text class="text-[10px] font-semibold uppercase text-[#9696a1]">Repositories · {resources().length}</Text>
                <ToolbarButton label={synced() ? "Synced" : "Sync all"} icon="refresh" onPress={() => synced.set(true)} />
              </View>
            )}
            <Scroll class="min-h-0 flex-1" scrollbar={false} contentClass="gap-1 px-2 py-2">
              {() => {
                if (browsing()) {
                  const items = conversations().filter((item) => filterText(`${item.title} ${item.description} #${item.number ?? ""}`));
                  return items.length ? items.map((item) => <ConversationRow item={item} selected={selected() === item.id} onPress={() => choose(item.id)} />)
                    : <Text class="px-2 py-2 text-xs text-[#9696a1]">{query() ? "No matching conversations." : "No conversations yet."}</Text>;
                }
                if (page() === "settings") return settingsSections.filter(filterText).map((section) => (
                  <Button class={sidebarRow} selected={settingsSection() === section} onPress={() => { settingsSection.set(section); if (!sidebarDocked()) sidebarOverride.set(false); }}>
                    <Text class="text-[12px] font-semibold text-[#dddde5]">{section}</Text>
                  </Button>
                ));
                return filteredResources().filter((item) => filterText(`${item.title} ${item.subtitle ?? ""}`)).map((item) => (
                  <Button accessibilityLabel={item.title} class={sidebarRow} selected={resource()?.id === item.id} onPress={() => { selectedItem.set(item); if (!sidebarDocked()) sidebarOverride.set(false); }}>
                    <View class="flex-row items-center gap-2">
                      <Icon name={page() === "artifacts" ? "layers" : page() === "repositories" ? "folder" : "branch"} size={14} color="#a78bfa" />
                      <Text class="min-w-0 flex-1 text-[12px] font-semibold text-[#dddde5]">{item.title}</Text>
                      {item.meta && <Text class="text-[10px] text-[#9f9fb0]">{item.meta}</Text>}
                    </View>
                    {item.subtitle && <Text class="ml-5 text-[11px] text-[#9292a0]">{item.subtitle}</Text>}
                  </Button>
                ));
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
                <MenuItem accessibilityLabel="New Workspace Chat" class="flex-row items-center gap-2 rounded-lg p-2 focus:bg-[#27272e] hover:bg-[#27272e]" onSelect={() => openAction("chat")}>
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
            <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
              {page() !== "general" && <WorkspaceMark initials={workspace().initials} color={workspace().color} />}
              {browsing() && windowSize().width >= 1050 && conversation() && <Text class="text-[12px] text-[#a1a1ad]">{page() === "general" ? "General Chat" : workspace().name} /</Text>}
              <Text class="min-w-0 shrink line-clamp-1 text-[12px] font-semibold text-[#e9e9ee]">{browsing() ? conversation()?.title ?? pages[page()] : pages[page()]}</Text>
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
            {task() && (
              <View class="shrink-0 flex-row items-center gap-1">
                {taskTools.map(({ id, title, icon }) => windowSize().width >= 1000
                  ? <ToolbarButton label={title} icon={icon} color={id === "review" ? "#a78bfa" : undefined} selected={id === "terminal" ? terminalOpen() : tool() === id} onPress={() => selectTool(id)} />
                  : <IconButton label={title} icon={icon} size={13} class="h-6 w-6" selected={id === "terminal" ? terminalOpen() : tool() === id} onPress={() => selectTool(id)} />)}
                <IconButton label="Toggle task inspector" icon="panelRight" class="h-7 w-7" size={15} selected={inspectorOpen()} onPress={() => inspectorOverride.set(!inspectorOpen())} />
              </View>
            )}
          </View>

          <View class="relative min-h-0 flex-1 flex-row">
            {() => browsing() ? (
              <>
                <View class="min-h-0 min-w-0 flex-1">
                  {inDetail() ? (
                    <WorkspaceDetail item={currentInspection()} tool={tool()} workspace={workspace()} onBack={closeDetail} onApprove={(item) => updateAgent(item, "Running")} resolvedComments={resolvedComments()} onResolve={resolveComment} />
                  ) : conversation() ? (
                    <WorkspaceConversation conversation={conversation()!} items={taskItems()} draft={drafts()[selected()!] ?? ""} compact={compact()} composerOpen model={model()} effort={effort()}
                      onDraft={updateDraft} onSubmit={send} onCompact={() => compact.update((enabled) => !enabled)} onModel={(id) => model.set(id)} onOpen={openItem} />
                  ) : (
                    <View class="min-w-0 flex-1 items-center justify-center gap-3">
                      <Text class="text-sm text-[#a1a1ad]">Start a conversation in {page() === "general" ? "General Chat" : workspace().name}.</Text>
                      <ToolbarButton label="New chat" icon="plus" onPress={() => action.set("chat")} />
                    </View>
                  )}
                  {terminalOpen() && task() && <View class="h-[180px] shrink-0 border-t border-[#29292f]"><DemoTerminal cwd={`${workspacePath(workspace())}/repos`} onClose={() => terminalOpen.set(false)} /></View>}
                </View>
                {task() && inspectorOpen() && <WorkspaceInspector items={taskItems()} overlay={!inspectorDocked()} onSelect={openItem} onClose={() => inspectorOverride.set(false)} />}
              </>
            ) : page() === "settings" ? (
              <WorkspaceSettings workspace={workspace()} section={settingsSection()} onSave={saveWorkspace} />
            ) : resource() ? (
              <WorkspaceDetail item={resource()} tool={page() === "repositories" ? "editor" : undefined} workspace={workspace()} onApprove={(item) => updateAgent(item, "Running")} resolvedComments={resolvedComments()} onResolve={resolveComment} />
            ) : (
              <View class="min-w-0 flex-1 gap-4 p-5">
                <Text class="text-[20px] font-semibold text-[#eeeeF2]">{pages[page()]}</Text>
                {page() === "tools" ? <DemoTerminal cwd={`${workspacePath(workspace())}/repos`} />
                  : <Text class="text-sm text-[#a1a1ad]">{page() === "wiki" ? "Dashboard token migration · Runbook" : `No ${pages[page()].toLowerCase()} in this workspace.`}</Text>}
              </View>
            )}
          </View>
        </View>
      </View>
      {() => action() && <WorkspaceActionDialog action={action()!} workspace={workspace()} initialModel={model()}
        repositories={workspace().id === initialWorkspace.id ? previewRepositories : []} onClose={() => action.set(undefined)} onSubmit={submitAction} />}
      {() => createWorkspaceOpen() && <CreateWorkspaceDialog workspaces={workspaces()} onClose={() => createWorkspaceOpen.set(false)} onCreate={(next) => batch(() => { saveWorkspace(next); switchWorkspace(next); createWorkspaceOpen.set(false); })} />}
    </View>
  );
}
