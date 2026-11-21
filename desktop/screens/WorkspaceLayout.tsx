import { Scroll, Text, View, batch, cleanup, computed, keymap, signal, windowSize, type InputRef } from "nsh";
import { Button, Input, MenuButton } from "nsh/base";
import { CreateWorkspaceDialog } from "./CreateWorkspaceDialog";
import { HostTools, type HostToolScreen } from "./HostTools";
import { WorkspaceConversation } from "./WorkspaceConversation";
import { WorkspaceInspector } from "./WorkspaceInspector";
import { WorkspaceSwitcher } from "./WorkspaceSwitcher";
import { Icon, IconButton, StatusDot, WorkspaceMark } from "./workspaceUI";
import {
  previewConversations,
  previewWorkspaces,
  type Conversation,
  type InspectorItem,
  type InspectorSection,
  type PreviewWorkspace,
  type Status,
} from "./workspacePreview";

const statusColors: Record<Status, string> = {
  "To Do": "#a4a4b1",
  "In Progress": "#7ea9f4",
  Done: "#6ac999",
};

const headerClass = "h-11 shrink-0 flex-row items-center border-b border-[#24242a]";
const pillClass = "shrink-0 flex-row items-center gap-1 rounded-full px-1.5 py-0.5";
const shortcutClass = "rounded border border-[#303037] bg-[#202026] px-1 py-0.5 text-[10px] text-[#9595a1]";

function ConversationRow(props: {
  conversation: Conversation;
  selected: boolean;
  onPress: () => void;
}) {
  const item = props.conversation;
  return (
    <Button
      accessibilityLabel={item.title}
      class="min-w-0 gap-1 rounded-[10px] border border-transparent px-2.5 py-2 hover:bg-[#18181f] selected:border-[#3a3a44] selected:bg-[#1b1b22] focus-visible:border-[#729ce3]"
      selected={props.selected}
      onPress={props.onPress}
    >
      <View class="flex-row items-center gap-1.5">
        <View class={`${pillClass} ${item.kind === "task" ? "bg-[#1c332b]" : "bg-[#192b43]"}`}>
          {item.kind === "task" ? <StatusDot color="#6ac999" /> : <Icon name="chat" size={10} color="#7ea9f4" />}
          <Text class={`text-[10px] font-semibold ${item.kind === "task" ? "text-[#7cd5aa]" : "text-[#8ab4fb]"}`}>
            {item.kind === "chat" ? "Chat" : item.number ? `Task #${item.number}` : "Task"}
          </Text>
        </View>
        <Text class="flex-1 text-right text-[11px] text-[#858591]">{item.time}</Text>
      </View>
      <Text class="line-clamp-1 text-[13px] font-semibold text-[#dedee6]">{item.title}</Text>
      <Text class="line-clamp-1 font-mono text-[11px] text-[#858591]">{item.description}</Text>
    </Button>
  );
}

export function WorkspaceLayout() {
  const initialWorkspace = previewWorkspaces[0];
  const workspaces = signal(previewWorkspaces);
  const workspace = signal(initialWorkspace);
  const createWorkspaceOpen = signal(false);
  const conversationsByWorkspace = signal(new Map([[initialWorkspace.id, previewConversations]]));
  const selections = signal(new Map<string, string>());
  const conversations = computed(() => conversationsByWorkspace().get(workspace().id) ?? []);
  const selected = computed(() => selections().get(workspace().id) ?? conversations()[0]?.id);
  const conversation = computed(() => conversations().find(({ id }) => id === selected()));
  const inbox = computed(() => workspace().id === initialWorkspace.id ? previewConversations : []);
  const drafts = signal<Record<string, string>>({});
  const query = signal("");
  const chatsOnly = signal(false);
  const hostTools = signal<HostToolScreen>();
  const compact = signal(false);
  const model = signal("opus");
  const composerOpen = signal(true);
  const sidebarDocked = computed(() => windowSize().width >= 800);
  const inspectorDocked = computed(() => windowSize().width >= 1140);
  const sidebarOverride = signal<boolean>();
  const inspectorOverride = signal<boolean>();
  const sidebarOpen = computed(() => sidebarOverride() ?? sidebarDocked());
  const inspectorOpen = computed(() => inspectorOverride() ?? inspectorDocked());
  const inspectorSection = signal<InspectorSection>();
  const inspectorItem = signal<InspectorItem>();
  let searchInput: InputRef | undefined;
  let focusSearchOnMount = false;
  let nextLocalId = 0;

  const clearInspector = () => {
    inspectorSection.set(undefined);
    inspectorItem.set(undefined);
  };

  const selectConversation = (id: string) => {
    selections.update((entries) => new Map(entries).set(workspace().id, id));
  };

  const switchWorkspace = (next: PreviewWorkspace) => batch(() => {
    if (next.id === workspace().id) return;
    workspace.set(next);
    query.set("");
    chatsOnly.set(false);
    clearInspector();
    if (!sidebarDocked()) sidebarOverride.set(undefined);
  });

  const createWorkspace = (next: PreviewWorkspace) => batch(() => {
    workspaces.update((entries) => [...entries, next]);
    switchWorkspace(next);
    createWorkspaceOpen.set(false);
  });

  const choose = (id: string) => batch(() => {
    selectConversation(id);
    hostTools.set(undefined);
    if (conversation()?.kind !== "chat") chatsOnly.set(false);
    clearInspector();
    if (!sidebarDocked()) sidebarOverride.set(undefined);
  });

  const showList = (onlyChats: boolean) => batch(() => {
    hostTools.set(undefined);
    chatsOnly.set(onlyChats);
    sidebarOverride.set(true);
    if (!sidebarDocked()) inspectorOverride.set(undefined);
    if (onlyChats && conversation()?.kind !== "chat") {
      const firstChat = conversations().find(({ kind }) => kind === "chat");
      if (firstChat) {
        selectConversation(firstChat.id);
        clearInspector();
      }
    }
  });

  const openInspector = (section?: InspectorSection, item?: InspectorItem) => batch(() => {
    hostTools.set(undefined);
    inspectorSection.set(section);
    inspectorItem.set(item);
    inspectorOverride.set(true);
    if (!sidebarDocked()) sidebarOverride.set(undefined);
  });

  const toggleInspector = () => batch(() => {
    if (inspectorOpen()) {
      inspectorOverride.set(false);
      clearInspector();
    } else {
      openInspector();
    }
  });

  const setConversations = (items: Conversation[]) => {
    conversationsByWorkspace.update((entries) => new Map(entries).set(workspace().id, items));
  };

  const replaceConversation = (updated: Conversation) => {
    setConversations(conversations().map((item) => item.id === updated.id ? updated : item));
  };

  const newConversation = (kind: Conversation["kind"]) => batch(() => {
    const id = `local-${++nextLocalId}`;
    setConversations([{
      id, kind, title: kind === "task" ? "New task" : "New chat", time: "Now", description: "Draft",
      status: kind === "task" ? "To Do" : undefined, messages: [],
    }, ...conversations()]);
    query.set("");
    chatsOnly.set(false);
    composerOpen.set(true);
    choose(id);
  });

  const updateDraft = (draft: string) => {
    const id = selected();
    if (id) drafts.update((entries) => ({ ...entries, [id]: draft }));
  };

  const send = (text: string) => batch(() => {
    const active = conversation();
    if (!active) return;
    const title = active.messages.length ? active.title : text.split("\n")[0].slice(0, 72);
    replaceConversation({
      ...active, title,
      description: active.description === "Draft" ? "1 message" : active.description,
      messages: [...active.messages, { id: `message-${++nextLocalId}`, author: "user", time: "Just now", text }],
    });
    updateDraft("");
  });

  const focusSearch = () => {
    const input = sidebarOpen() && !hostTools() ? searchInput : undefined;
    focusSearchOnMount = !input;
    showList(false);
    input?.focus();
  };
  cleanup(keymap.bind("mod+k", () => {
    if (!createWorkspaceOpen()) focusSearch();
  }, { when: "always" }));
  cleanup(keymap.bind("mod+n", () => {
    if (!createWorkspaceOpen()) newConversation("chat");
  }, { when: "always" }));

  const toggleHostTools = () => hostTools.update((screen) => screen ? undefined : "workspaces");

  const filteredConversations = computed(() => {
    const search = query().trim().toLowerCase();
    return conversations().filter((item) =>
      (!chatsOnly() || item.kind === "chat")
      && `${item.title} ${item.kind}${item.number ? ` #${item.number}` : ""}`.toLowerCase().includes(search));
  });

  return (
    <View class="relative min-h-0 flex-1 flex-row bg-[#0c0c0e]">
      <View class="z-20 w-[51px] shrink-0 items-center gap-2 border-r border-[#24242a] bg-[#0e0e11] pb-3 pt-1.5">
        <IconButton label="Workspace conversations" icon="grid" size={18} selected={!hostTools() && !chatsOnly()} onPress={() => showList(false)} />
        <IconButton label="Chats" icon="chat" size={18} selected={!hostTools() && chatsOnly()} onPress={() => showList(true)} />
        <View class="my-0.5 h-px w-5 bg-[#29292f]" />
        <IconButton label="Host tools" icon="tool" size={18} selected={!!hostTools()} onPress={toggleHostTools} />
        <IconButton label="Workspace artifacts" icon="book" size={18} onPress={() => openInspector("artifacts")} />
        <View class="flex-1" />
        <IconButton label="Settings and host connection" icon="settings" size={19} onPress={toggleHostTools} />
      </View>

      {() => sidebarOpen() && !hostTools() && (
        <View class={`w-[266px] shrink-0 border-r border-[#24242a] bg-[#111115] ${sidebarDocked() ? "" : "absolute bottom-0 left-[51px] top-11 z-10"}`}>
          <WorkspaceSwitcher
            workspace={workspace()}
            workspaces={workspaces()}
            onSelect={switchWorkspace}
            onNew={() => createWorkspaceOpen.set(true)}
          />
          <View class="border-b border-[#24242a] px-2.5 pb-2.5">
            <View class="h-[29px] flex-row items-center gap-1.5 rounded-lg border border-[#2b2b31] bg-[#0c0c0e] px-2">
              <Icon name="search" size={13} />
              <Input
                ref={(node) => {
                  searchInput = node;
                  if (focusSearchOnMount) {
                    focusSearchOnMount = false;
                    node.focus();
                  }
                }}
                class="h-full min-w-0 flex-1 text-[12px] text-[#e9e9ee] placeholder:text-[#858591]"
                accessibilityLabel="Search conversations"
                placeholder="Search..."
                autoCorrect={false}
                value={query()}
                onChange={({ value }) => query.set(value)}
              />
              {query() ? (
                <IconButton label="Clear search" icon="close" size={11} class="h-5 w-5" onPress={() => query.set("")} />
              ) : <Text class={shortcutClass}>⌘K</Text>}
            </View>
          </View>
          <Scroll class="min-h-0 flex-1" scrollbar={false}>
            <View class="gap-1 px-2 py-2">
              {() => filteredConversations().map((item) => (
                <ConversationRow conversation={item} selected={selected() === item.id} onPress={() => choose(item.id)} />
              ))}
              {() => filteredConversations().length === 0 && (
                <Text class="px-2 py-2 text-xs text-[#9696a1]">
                  {query().trim() || conversations().length > 0 ? "No matching conversations." : "No conversations yet."}
                </Text>
              )}
            </View>
          </Scroll>
          <View class="shrink-0 gap-2 border-t border-[#24242a] px-2 pb-2 pt-2">
            <MenuButton
              accessibilityLabel="New conversation"
              class="h-[33px] flex-row items-center gap-2 rounded-[10px] border border-[#37373f] bg-[#1a1a21] px-2.5"
              items={[{ id: "task", label: "New task" }, { id: "chat", label: "New chat" }]}
              onSelect={({ id }) => newConversation(id === "task" ? "task" : "chat")}
            >
              <View class="h-[17px] w-[17px] items-center justify-center rounded bg-[#303038]"><Icon name="plus" size={12} color="#dedee6" /></View>
              <Text class="flex-1 text-[12px] font-semibold text-[#e5e5eb]">New</Text>
              <Text class={shortcutClass}>⌘N</Text>
              <Icon name="chevron" size={11} />
            </MenuButton>
            <View class="flex-row items-center justify-between gap-1">
              <IconButton label="All conversations" icon="bubble" selected={!chatsOnly()} onPress={() => showList(false)} />
              <IconButton label="Artifacts" icon="layers" onPress={() => openInspector("artifacts")} />
              <IconButton label="Pull requests" icon="branch" onPress={() => openInspector("pull-requests")} />
              <IconButton label="Repositories" icon="folder" onPress={() => openInspector("repositories")} />
              <IconButton label="Terminal workbench" icon="terminal" onPress={() => hostTools.set("workbench")} />
            </View>
          </View>
        </View>
      )}

      <View class="min-h-0 min-w-0 flex-1">
        {() => hostTools() ? (
          <View class="min-h-0 flex-1">
            <View class={`${headerClass} gap-2 px-3`}>
              <IconButton label="Back to workspace" icon="panelLeft" onPress={() => hostTools.set(undefined)} />
              <Text class="text-[13px] font-semibold text-[#e7e7ed]">Host tools</Text>
            </View>
            <HostTools initialScreen={hostTools() ?? "workspaces"} />
          </View>
        ) : (
          <>
            <View class={`${headerClass} justify-between gap-2 px-3.5`}>
              <View class="min-w-0 flex-1 flex-row items-center gap-2">
                {(!sidebarDocked() || !sidebarOpen()) && (
                  <IconButton
                    label={sidebarOpen() ? "Hide conversations" : "Show conversations"}
                    icon="panelLeft"
                    selected={sidebarOpen()}
                    onPress={() => sidebarOpen() ? sidebarOverride.set(false) : showList(chatsOnly())}
                  />
                )}
                <WorkspaceMark initials={workspace().initials} color={workspace().color} />
                {windowSize().width >= 1030 && conversation() && (
                  <>
                    <Text class="text-[12px] text-[#a1a1ad]">{workspace().name}</Text>
                    <Text class="text-[13px] text-[#62626e]">/</Text>
                  </>
                )}
                <Text class="min-w-0 shrink line-clamp-1 text-[13px] font-semibold text-[#e2e2e9]">{conversation()?.title ?? workspace().name}</Text>
                {conversation()?.number && (
                  <Text class="shrink-0 rounded-full border border-[#294835] bg-[#182c23] px-1.5 py-0.5 font-mono text-[11px] font-semibold text-[#78cc9e]">#{conversation()?.number}</Text>
                )}
                {conversation()?.status && (
                  <MenuButton
                    accessibilityLabel="Task status"
                    class="h-6 shrink-0 flex-row items-center gap-1.5 rounded-full border border-[#36363e] bg-[#16161b] px-2"
                    items={Object.keys(statusColors).map((status) => ({ id: status, label: status, checked: status === conversation()?.status }))}
                    onSelect={({ id }) => {
                      const active = conversation();
                      if (active) replaceConversation({ ...active, status: id as Status });
                    }}
                  >
                    <StatusDot color={statusColors[conversation()?.status ?? "To Do"]} />
                    {windowSize().width >= 675 && <Text class="text-[11px] font-semibold text-[#d6d6de]">{conversation()?.status}</Text>}
                    <Icon name="chevron" size={11} />
                  </MenuButton>
                )}
              </View>
              <View class="shrink-0 flex-row items-center gap-1">
                <IconButton label="Toggle task inspector" icon="panelRight" class="h-7 w-7" selected={inspectorOpen()} onPress={toggleInspector} />
                <IconButton label="Toggle composer" icon="panelBottom" class="h-7 w-7" onPress={() => composerOpen.update((open) => !open)} />
                {windowSize().width >= 740 && (
                  <IconButton label="Threads and sub-agents" icon="chat" class="h-7 w-7" onPress={() => openInspector("threads")} />
                )}
                <View class="mx-1 h-4 w-px bg-[#29292f]" />
                <MenuButton
                  accessibilityLabel="Inbox"
                  class="h-7 shrink-0 flex-row items-center gap-1.5 rounded-lg border border-[#2c2c32] bg-[#141418] px-2"
                  disabled={inbox().length === 0}
                  items={inbox().map(({ id, title }) => ({ id, label: title }))}
                  onSelect={({ id }) => choose(id)}
                >
                  <Icon name="inbox" size={14} />
                  {windowSize().width >= 680 && <Text class="text-[12px] text-[#b5b5c0]">Inbox</Text>}
                  <Text class="rounded-full bg-[#20362c] px-1.5 text-[10px] font-semibold text-[#83d4a8]">{inbox().length}</Text>
                </MenuButton>
                {windowSize().width >= 740 && (
                  <IconButton
                    label="Toggle conversation sidebar"
                    icon="sliders"
                    class="h-7 w-7"
                    onPress={() => sidebarOverride.set(!sidebarOpen())}
                  />
                )}
              </View>
            </View>
            <View class="relative min-h-0 flex-1 flex-row">
              {conversation() ? (
                <WorkspaceConversation
                  conversation={conversation()!}
                  draft={drafts()[selected()!] ?? ""}
                  compact={compact()}
                  composerOpen={composerOpen()}
                  model={model()}
                  onDraft={updateDraft}
                  onSubmit={send}
                  onCompact={() => compact.update((enabled) => !enabled)}
                  onModel={(id) => model.set(id)}
                  onReply={(id) => openInspector("threads", conversation()?.items?.find((item) => item.id === id))}
                />
              ) : (
                <View class="min-w-0 flex-1 items-center justify-center gap-3">
                  <Text class="text-sm text-[#a1a1ad]">Start a conversation in {workspace().name}.</Text>
                  <Button class="rounded-lg border border-[#37373f] bg-[#1b1b22] px-3 py-1.5 hover:bg-[#24242b]" onPress={() => newConversation("chat")}>
                    <Text class="text-xs font-semibold text-[#e7e7ed]">New chat</Text>
                  </Button>
                </View>
              )}
              {inspectorOpen() && (
                <WorkspaceInspector
                  items={conversation()?.items ?? []}
                  section={inspectorSection()}
                  item={inspectorItem()}
                  overlay={!inspectorDocked()}
                  onSelect={(item) => inspectorItem.set(item)}
                  onBack={() => inspectorItem() ? inspectorItem.set(undefined) : inspectorSection.set(undefined)}
                  onClose={toggleInspector}
                />
              )}
            </View>
          </>
        )}
      </View>
      {createWorkspaceOpen() && (
        <CreateWorkspaceDialog
          workspaces={workspaces()}
          onClose={() => createWorkspaceOpen.set(false)}
          onCreate={createWorkspace}
        />
      )}
    </View>
  );
}
