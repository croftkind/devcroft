import { Scroll, Text, View, batch, cleanup, computed, keymap, signal, windowSize, type InputRef } from "nsh";
import { Button, Dialog, Input, MenuButton, Select } from "nsh/base";
import { defaultModelSelection, modelIds, models, selectModel, type ModelId, type ModelSelection } from "./workspaceModels";
import { workspaceBasePath, type PreviewWorkspace } from "./workspacePreview";
import { Icon, IconButton, StatusDot, WorkspaceMark, workspaceSurfaceClass } from "./workspaceUI";

const profiles = [
  { value: "Work", title: "Work", detail: "Company Claude, Codex & Antigravity", color: "#5c8ef7" },
  { value: "Personal", title: "Personal", detail: "Personal Claude Pro, Codex Plus & GitHub", color: "#a78bfa" },
] satisfies { value: PreviewWorkspace["category"]; title: string; detail: string; color: string }[];

const accentColors = ["#059669", "#2563eb", "#6d28d9", "#b45309", "#be185d", "#0e7490"];

function folderName(name: string) {
  return name.normalize("NFKC").toLowerCase().replace(/[^\p{L}\p{N}_-]+/gu, "-").replace(/^-+|-+$/g, "");
}

function isRepositoryLocation(value: string) {
  if (value.startsWith("/")) return /^\/[^\r\n]+$/.test(value);
  if (!value.includes("://")) return /^(?:[^@\s/]+@)?[\w.-]+:\S+$/.test(value);
  if (/\s/.test(value)) return false;
  try {
    const url = new URL(value);
    const hasRepository = url.pathname.length > 1;
    if (url.protocol === "file:") return hasRepository;
    return ["http:", "https:", "ssh:", "git:"].includes(url.protocol) && !!url.hostname && hasRepository;
  } catch {
    return false;
  }
}

export function CreateWorkspaceDialog(props: {
  workspaces: PreviewWorkspace[];
  onClose: () => void;
  onCreate: (workspace: PreviewWorkspace) => void;
}) {
  const name = signal("");
  const accent = signal(accentColors[0]);
  const profile = signal<PreviewWorkspace["category"]>("Work");
  const defaultModel = signal<ModelSelection>(defaultModelSelection);
  const repositoryInput = signal("");
  const repositories = signal<string[]>([]);
  const generateIndex = signal(true);
  const indexingModel = signal<ModelSelection>(defaultModelSelection);
  const repositoryError = signal("");
  let repositoryField: InputRef | undefined;

  const slug = computed(() => folderName(name()));
  const initials = computed(() => {
    const words = name().trim().split(/[^\p{L}\p{N}]+/u).filter(Boolean);
    return (words.length > 1
      ? words.slice(0, 2).map((word) => [...word][0]).join("")
      : [...(words[0] ?? "WS")].slice(0, 2).join("")).toUpperCase();
  });
  const nameError = computed(() => {
    if (name().trim() && !slug()) return "Enter a name that can be used for the workspace folder.";
    if (props.workspaces.some((workspace) => workspace.id === slug())) return "A workspace with this name already exists.";
    return "";
  });

  const activeProfile = () => profiles.find((option) => option.value === profile()) ?? profiles[0];
  const activeDefaultModel = () => models[defaultModel().model];
  const activeIndexModel = () => models[indexingModel().model];

  const appendRepository = (input: string) => {
    const url = input.trim();
    if (!url) return true;
    if (!isRepositoryLocation(url)) {
      repositoryError.set("Enter a Git URL or absolute repository path.");
      return false;
    }
    if (repositories().includes(url)) {
      repositoryError.set("This repository is already added.");
      return false;
    }
    repositories.update((entries) => [...entries, url]);
    repositoryInput.set("");
    repositoryError.set("");
    return true;
  };

  const canCreate = () => !!slug() && !nameError();

  const create = () => {
    if (!canCreate() || !appendRepository(repositoryInput())) return;
    props.onCreate({
      id: slug(),
      name: name().trim(),
      initials: initials(),
      category: profile(),
      color: accent(),
      repositoryCount: repositories().length,
      configuration: {
        repositoryURLs: repositories(),
        defaultModel: defaultModel(),
        generateIndex: generateIndex(),
        indexingModel: generateIndex() ? indexingModel() : undefined,
      },
    });
  };

  cleanup(keymap.bind({
    "mod+enter": () => create(),
    escape: () => props.onClose(),
  }, { when: "always", overFocused: true }));

  return (
    <Dialog
      accessibilityLabel="Create New Workspace"
      animation="fade"
      backdropClass="bg-[#00000099]"
      closeOnBackdropPress={false}
      onOpenChange={({ open }) => { if (!open) props.onClose(); }}
      class="absolute inset-0 items-center justify-center"
    >
      <View
        class="overflow-hidden rounded-2xl border border-[#2c2c35] bg-[#141418] shadow-2xl"
        style={{ width: Math.min(520, windowSize().width - 20), maxHeight: windowSize().height - 24 }}
      >
        <View class="h-[52px] shrink-0 flex-row items-center gap-2.5 border-b border-[#25252d] px-4">
          <View
            class="h-6 w-6 shrink-0 items-center justify-center rounded-lg border"
            style={{ backgroundColor: `${accent()}24`, borderColor: `${accent()}66` }}
          >
            <Icon name="grid" color={accent()} size={13} />
          </View>
          <Text role="header" class="flex-1 text-[14px] font-semibold text-[#f1f1f5]">Create Workspace</Text>
          <IconButton label="Close workspace dialog" icon="close" size={13} onPress={props.onClose} />
        </View>

        <Scroll class="min-h-0 shrink" contentClass="gap-4 p-4">
          <View class="gap-2">
            <View class="flex-row items-center justify-between gap-2">
              <Text class="text-[12px] font-medium text-[#b8b8c4]">Workspace Name</Text>
              <View class="flex-row items-center gap-1.5">
                {accentColors.map((swatch) => {
                  const selected = () => accent() === swatch;
                  return (
                    <Button
                      accessibilityLabel={`Accent ${swatch}`}
                      selected={selected()}
                      onPress={() => accent.set(swatch)}
                      class="h-[18px] w-[18px] items-center justify-center rounded-full border-2"
                      style={{ backgroundColor: swatch, borderColor: selected() ? "#f4f4f6" : "transparent" }}
                    />
                  );
                })}
              </View>
            </View>
            <View class="flex-row items-center gap-2.5">
              <WorkspaceMark initials={initials()} color={accent()} size="large" />
              <Input
                accessibilityLabel="Workspace Name"
                autoFocus
                placeholder="e.g. billing-platform"
                autoCorrect={false}
                autoCapitalize="none"
                maxLength={64}
                class="h-10 min-w-0 flex-1 rounded-xl border border-[#2c2c35] bg-[#0c0c0f] px-3 text-[13.5px] text-[#f0f0f5] placeholder:text-[#666674] focus:border-[#729ce3]"
                value={name()}
                onChange={({ value }) => name.set(value)}
                submitBehavior="submit"
                onSubmit={() => repositoryField?.focus()}
              />
            </View>
            <View class="min-w-0 flex-row items-center gap-1.5 pl-[50px]">
              <Icon name="folder" size={11} color="#6b6b78" />
              <Text class="min-w-0 shrink line-clamp-1 font-mono text-[11px] text-[#858594]">
                {workspaceBasePath}/{slug() || "untitled-workspace"}
              </Text>
            </View>
            {nameError() ? <Text role="alert" class="pl-[50px] text-[11px] text-[#f0a3a6]">{nameError()}</Text> : null}
          </View>

          <View class="gap-2">
            <View class="flex-row items-center justify-between gap-2">
              <Text class="text-[12px] font-medium text-[#b8b8c4]">Agent Profile</Text>
              <Text class="text-[11px] text-[#6f6f7d]">Subscription isolation</Text>
            </View>
            <Select
              accessibilityLabel="Profile"
              items={profiles.map(({ value, title }) => ({ value, title }))}
              value={profile()}
              onChange={({ value }) => {
                const selected = profiles.find((option) => option.value === value);
                if (selected) profile.set(selected.value);
              }}
              cover={false}
              offset={4}
              popupClass={`${workspaceSurfaceClass} rounded-xl p-1.5 shadow-xl`}
              itemClass="rounded-lg px-2.5 py-2 text-[12px] text-[#e8e8ed] selected:bg-[#202026] focus:bg-[#27272e] hover:bg-[#27272e]"
              trigger={(
                <View class="h-10 flex-row items-center gap-2 rounded-xl border border-[#2c2c35] bg-[#0c0c0f] px-3 hover:bg-[#14141a] focus-visible:border-[#729ce3]">
                  <StatusDot color={activeProfile().color} />
                  <Text class="shrink-0 text-[12.5px] font-semibold text-[#f0f0f5]">{activeProfile().title}</Text>
                  <Text class="shrink-0 text-[11px] text-[#555562]">·</Text>
                  <Text class="min-w-0 flex-1 line-clamp-1 text-[12px] text-[#7c7c8a]">{activeProfile().detail}</Text>
                  <Icon name="chevron" size={12} color="#7c7c8a" />
                </View>
              )}
            />
          </View>

          <View class="gap-2">
            <View class="flex-row items-center justify-between gap-2">
              <Text class="text-[12px] font-medium text-[#b8b8c4]">Default Model</Text>
              <Text class="text-[11px] text-[#6f6f7d]">Inherited by new chats &amp; tasks</Text>
            </View>
            <View class="flex-row items-center gap-2">
              <MenuButton
                accessibilityLabel="Default model"
                class="h-10 min-w-0 flex-1 flex-row items-center gap-2 rounded-xl border border-[#2c2c35] bg-[#0c0c0f] px-3 hover:bg-[#14141a] focus-visible:border-[#729ce3]"
                items={modelIds.map((id) => ({ id, label: models[id].label, checked: id === defaultModel().model }))}
                onSelect={({ id }) => {
                  const next = modelIds.find((candidate) => candidate === id);
                  if (next) defaultModel.set(selectModel(next as ModelId, defaultModel().effort));
                }}
              >
                <StatusDot color={activeDefaultModel().provider.color} />
                <Text class="shrink-0 text-[12.5px] text-[#8d8d9b]">{activeDefaultModel().provider.name}</Text>
                <Text class="shrink-0 text-[11px] text-[#555562]">·</Text>
                <Text class="min-w-0 flex-1 line-clamp-1 text-[12.5px] font-medium text-[#f0f0f5]">{activeDefaultModel().label}</Text>
                <Icon name="chevron" size={12} color="#7c7c8a" />
              </MenuButton>
              <MenuButton
                accessibilityLabel="Default reasoning effort"
                disabled={activeDefaultModel().efforts.length === 1}
                class="h-10 shrink-0 flex-row items-center gap-1.5 rounded-xl border border-[#2c2c35] bg-[#0c0c0f] px-3 hover:bg-[#14141a] focus-visible:border-[#729ce3] disabled:opacity-50"
                items={activeDefaultModel().efforts.map((effort) => ({ id: effort, label: effort, checked: effort === defaultModel().effort }))}
                onSelect={({ id }) => {
                  const effort = activeDefaultModel().efforts.find((option) => option === id);
                  if (effort) defaultModel.set({ ...defaultModel(), effort });
                }}
              >
                <Text class="text-[12.5px] text-[#d8d8e2]">{defaultModel().effort}</Text>
                {activeDefaultModel().efforts.length > 1 && <Icon name="chevron" size={11} color="#7c7c8a" />}
              </MenuButton>
            </View>
          </View>

          <View class="gap-2">
            <View class="flex-row items-center justify-between gap-2">
              <Text class="text-[12px] font-medium text-[#b8b8c4]">Repositories</Text>
              <Text class="font-mono text-[10.5px] text-[#6f6f7d]">
                {repositories().length > 0 ? `${repositories().length} added · Git SSH or HTTPS` : "Git SSH or HTTPS"}
              </Text>
            </View>
            <View class="h-10 flex-row items-center gap-2 rounded-xl border border-[#2c2c35] bg-[#0c0c0f] pl-3 pr-1.5">
              <Icon name="link" size={13} color="#6f6f7d" />
              <Input
                ref={(node) => { repositoryField = node; }}
                accessibilityLabel="Repository Git URL"
                placeholder="git@github.com:org/repo.git or https://..."
                class="h-full min-w-0 flex-1 font-mono text-[12px] text-[#ededf2] placeholder:text-[#666674]"
                autoCorrect={false}
                autoCapitalize="none"
                value={repositoryInput()}
                onChange={({ value }) => { repositoryInput.set(value); repositoryError.set(""); }}
                submitBehavior="submit"
                onSubmit={({ text }) => appendRepository(text)}
              />
              <Button
                disabled={!repositoryInput().trim()}
                class="h-7 shrink-0 items-center justify-center rounded-lg bg-[#1d1d24] px-3 hover:bg-[#272732] focus-visible:border-[#729ce3] disabled:opacity-45"
                onPress={() => { appendRepository(repositoryInput()); repositoryField?.focus(); }}
              >
                <Text class="text-[11.5px] font-medium text-[#d8d8e2]">Add</Text>
              </Button>
            </View>
            {repositoryError() ? <Text role="alert" class="text-[11px] text-[#f0a3a6]">{repositoryError()}</Text> : null}
            {() => repositories().length > 0 ? (
              <View class="gap-1.5">
                {repositories().map((url) => (
                  <View class="min-h-[34px] flex-row items-center gap-2 rounded-xl border border-[#262630] bg-[#0e0e13] pl-2.5 pr-1">
                    <Icon name="branch" size={12} color="#7aa2f7" />
                    <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#dedee6]">{url}</Text>
                    <IconButton
                      label={`Remove ${url}`}
                      icon="trash"
                      size={12}
                      class="h-6 w-6"
                      onPress={() => {
                        repositories.update((entries) => entries.filter((entry) => entry !== url));
                        repositoryError.set("");
                      }}
                    />
                  </View>
                ))}
              </View>
            ) : (
              <View class="flex-row items-center justify-between gap-2 rounded-xl border border-dashed border-[#282832] bg-[#0c0c10] px-3.5 py-3">
                <Text class="text-[11.5px] text-[#6d6d7b]">Paste a Git URL above and press Enter to link repositories.</Text>
                <Text class="font-mono text-[11px] text-[#5e5e6c]">↵</Text>
              </View>
            )}
          </View>

          <View class="overflow-hidden rounded-xl border border-[#262630] bg-[#101014]">
            <View class="flex-row items-center gap-3 p-3.5">
              <View
                class={`h-8 w-8 shrink-0 items-center justify-center rounded-lg border ${generateIndex()
                  ? "border-[#225742] bg-[#112a20]"
                  : "border-[#2a2a34] bg-[#16161c]"}`}
              >
                <Icon name="spark" size={14} color={generateIndex() ? "#58b78f" : "#7c7c8a"} />
              </View>
              <View class="min-w-0 flex-1 gap-0.5">
                <Text class="text-[12.5px] font-semibold text-[#efeff4]">Generate repository index &amp; AGENTS.md</Text>
                <Text class="text-[11px] text-[#7c7c8a]">Map cross-repo dependencies automatically upon clone.</Text>
              </View>
              <Button
                accessibilityLabel="Generate initial workspace repository index and AGENTS.md"
                selected={generateIndex()}
                onPress={() => generateIndex.update((v) => !v)}
                class={`h-6 w-11 shrink-0 flex-row items-center rounded-full p-0.5 ${generateIndex()
                  ? "justify-end bg-[#10b981]"
                  : "justify-start bg-[#272730]"}`}
              >
                <View class="h-5 w-5 rounded-full bg-white shadow" />
              </Button>
            </View>

            {() => generateIndex() && (
              <View class="flex-row items-center justify-between gap-2 border-t border-[#22222b] bg-[#0d0d11] px-3.5 py-2.5">
                <Text class="text-[11.5px] text-[#858594]">Indexing Model</Text>
                <View class="flex-row items-center gap-1.5">
                  <MenuButton
                    accessibilityLabel="Indexing model"
                    class="h-7 flex-row items-center gap-1.5 rounded-lg border border-[#2c2c35] bg-[#141418] px-2.5 hover:bg-[#1e1e26]"
                    items={modelIds.map((id) => ({ id, label: models[id].label, checked: id === indexingModel().model }))}
                    onSelect={({ id }) => {
                      const next = modelIds.find((candidate) => candidate === id);
                      if (next) indexingModel.set(selectModel(next as ModelId, indexingModel().effort));
                    }}
                  >
                    <StatusDot color={activeIndexModel().provider.color} />
                    <Text class="text-[11px] text-[#8d8d9b]">{activeIndexModel().provider.name} ·</Text>
                    <Text class="text-[11px] font-medium text-[#efeff4]">{activeIndexModel().label}</Text>
                    <Icon name="chevron" size={10} color="#7c7c8a" />
                  </MenuButton>
                  <MenuButton
                    accessibilityLabel="Indexing reasoning effort"
                    disabled={activeIndexModel().efforts.length === 1}
                    class="h-7 flex-row items-center gap-1 rounded-lg border border-[#2c2c35] bg-[#141418] px-2.5 hover:bg-[#1e1e26] disabled:opacity-50"
                    items={activeIndexModel().efforts.map((effort) => ({ id: effort, label: effort, checked: effort === indexingModel().effort }))}
                    onSelect={({ id }) => {
                      const effort = activeIndexModel().efforts.find((option) => option === id);
                      if (effort) indexingModel.set({ ...indexingModel(), effort });
                    }}
                  >
                    <Text class="text-[11px] text-[#d8d8e2]">{indexingModel().effort}</Text>
                    {activeIndexModel().efforts.length > 1 && <Icon name="chevron" size={10} color="#7c7c8a" />}
                  </MenuButton>
                </View>
              </View>
            )}
          </View>
        </Scroll>

        <View class="h-[54px] shrink-0 flex-row items-center justify-between border-t border-[#25252d] bg-[#121216] px-4">
          <Text class="font-mono text-[11px] text-[#727280]">⌘↵ to create</Text>
          <View class="flex-row items-center gap-2.5">
            <Button
              accessibilityLabel="Cancel"
              class="h-8 items-center justify-center rounded-lg px-3 hover:bg-[#202026] focus-visible:border-[#729ce3]"
              onPress={props.onClose}
            >
              <Text class="text-[12.5px] font-medium text-[#b4b4c0]">Cancel</Text>
            </Button>
            <Button
              accessibilityLabel="Create Workspace"
              disabled={!canCreate()}
              class="h-9 items-center justify-center rounded-lg bg-[#ededf2] px-4 hover:bg-white focus-visible:border-[#729ce3] disabled:opacity-45"
              onPress={create}
            >
              <Text class="text-[12.5px] font-semibold text-[#141419]">Create Workspace</Text>
            </Button>
          </View>
        </View>
      </View>
    </Dialog>
  );
}
