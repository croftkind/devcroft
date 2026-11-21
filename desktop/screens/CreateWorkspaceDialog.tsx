import { Scroll, Text, View, computed, signal, windowSize, type InputRef } from "nsh";
import { Button, Checkbox, Dialog, Input, Select } from "nsh/base";
import { workspaceBasePath, type PreviewWorkspace } from "./workspacePreview";
import { Icon, IconButton, WorkspaceBadge, WorkspaceMark, workspaceSurfaceClass } from "./workspaceUI";

const profiles = [
  { value: "Work", title: "Work" },
  { value: "Personal", title: "Personal" },
] satisfies { value: PreviewWorkspace["category"]; title: string }[];

const labelClass = "text-[12px] font-medium text-[#b4b4be]";
const controlClass = "rounded-[10px] border border-[#37373f] px-3";
const fieldClass = `${controlClass} min-w-0 bg-[#101014] text-[#ededf1] placeholder:text-[#858591] focus:border-[#729ce3]`;
const buttonClass = "shrink-0 items-center justify-center rounded-[10px] border border-transparent focus-visible:border-[#729ce3]";
const workspaceColor = "#388461";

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
  const profile = signal<PreviewWorkspace["category"]>("Work");
  const repositoryInput = signal("");
  const repositories = signal<string[]>([]);
  const generateIndex = signal(true);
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

  const create = () => {
    if (!slug() || nameError() || !appendRepository(repositoryInput()) || repositories().length === 0) return;
    props.onCreate({
      id: slug(),
      name: name().trim(),
      initials: initials(),
      category: profile(),
      color: workspaceColor,
      repositoryCount: repositories().length,
      configuration: { repositoryURLs: repositories(), generateIndex: generateIndex() },
    });
  };

  return (
    <Dialog
      accessibilityLabel="Create New Workspace"
      animation="fade"
      backdropClass="bg-[#00000080]"
      closeOnBackdropPress={false}
      onOpenChange={({ open }) => { if (!open) props.onClose(); }}
      class="absolute inset-0 items-center justify-center"
    >
      <View
        class={`${workspaceSurfaceClass} overflow-hidden rounded-2xl shadow-xl`}
        style={{ width: Math.min(520, windowSize().width - 20), maxHeight: windowSize().height - 24 }}
      >
        <View class="h-[60px] shrink-0 flex-row items-center gap-2.5 border-b border-[#29292f] pl-6 pr-5">
          <View class="h-6 w-6 shrink-0 items-center justify-center rounded-md bg-[#2c253a]">
            <Icon name="grid" color="#ab8df3" size={13} />
          </View>
          <Text role="header" class="flex-1 text-[15px] font-semibold text-[#e7e7ed]">Create New Workspace</Text>
          <IconButton label="Close workspace dialog" icon="close" size={13} onPress={props.onClose} />
        </View>

        <Scroll class="min-h-0 shrink" contentClass="gap-5 px-6 py-6">
          <View class="gap-2">
            <Text class={labelClass}>Workspace Name</Text>
            <View class="flex-row items-center gap-2.5">
              <WorkspaceMark initials={initials()} color={workspaceColor} size="large" />
              <Input
                accessibilityLabel="Workspace Name"
                placeholder="e.g. billing-platform"
                autoCorrect={false}
                autoCapitalize="none"
                maxLength={64}
                class={`${fieldClass} h-10 flex-1 text-[13px]`}
                value={name()}
                onChange={({ value }) => name.set(value)}
                submitBehavior="submit"
                onSubmit={() => repositoryField?.focus()}
              />
            </View>
            <View class="min-w-0 flex-row items-center gap-1.5 pl-[50px]">
              <Icon name="folder" size={10} color="#777786" />
              <Text class="min-w-0 shrink line-clamp-1 font-mono text-[10px] text-[#858591]">
                {workspaceBasePath}/{slug() || "workspace"}
              </Text>
            </View>
            {nameError() ? <Text role="alert" class="pl-[50px] text-[11px] text-[#f0a3a6]">{nameError()}</Text> : null}
          </View>

          <View class="flex-row items-center justify-between gap-3">
            <View class="min-w-0 flex-1 gap-1">
              <Text class={labelClass}>Profile</Text>
              <Text class="text-[11px] text-[#858591]">Subscription &amp; skill isolation</Text>
            </View>
            <Select
              accessibilityLabel="Profile"
              items={profiles}
              value={profile()}
              onChange={({ value }) => {
                const selected = profiles.find((option) => option.value === value);
                if (selected) profile.set(selected.value);
              }}
              cover={false}
              offset={4}
              popupClass={`${workspaceSurfaceClass} rounded-xl p-1.5 shadow-lg`}
              itemClass="rounded-lg px-2 py-1.5 text-[12px] text-[#e8e8ed] selected:bg-[#202025] focus:bg-[#27272e] hover:bg-[#27272e]"
              trigger={(
                <View class={`${controlClass} h-9 w-[166px] flex-row items-center justify-between gap-2 bg-[#101014] hover:bg-[#1a1a21] focus-visible:border-[#729ce3]`}>
                  <WorkspaceBadge category={profile()} />
                  <Icon name="chevron" size={12} />
                </View>
              )}
            />
          </View>

          <View class="gap-2">
            <View class="flex-row items-center justify-between gap-2">
              <Text class={labelClass}>Repository Git URLs</Text>
              <Text class="font-mono text-[10px] text-[#858591]">{repositories().length} added</Text>
            </View>
            <View class="flex-row items-center gap-2">
              <Input
                ref={(node) => { repositoryField = node; }}
                accessibilityLabel="Repository Git URL"
                placeholder="https://github.com/org/repo.git"
                class={`${fieldClass} h-9 flex-1 font-mono text-[12px]`}
                autoCorrect={false}
                autoCapitalize="none"
                value={repositoryInput()}
                onChange={({ value }) => { repositoryInput.set(value); repositoryError.set(""); }}
                submitBehavior="submit"
                onSubmit={({ text }) => appendRepository(text)}
              />
              <Button
                disabled={!repositoryInput().trim()}
                class={`${controlClass} h-9 shrink-0 items-center justify-center bg-[#1a1a21] hover:bg-[#27272e] focus-visible:border-[#729ce3] disabled:opacity-50`}
                onPress={() => { appendRepository(repositoryInput()); repositoryField?.focus(); }}
              >
                <Text class="text-[12px] text-[#ebebf0]">Add</Text>
              </Button>
            </View>
            {repositoryError() ? <Text role="alert" class="text-[11px] text-[#f0a3a6]">{repositoryError()}</Text> : null}
            {() => repositories().map((url) => (
              <View class="min-h-[36px] flex-row items-center gap-2 rounded-[10px] border border-[#29292f] bg-[#101014] pl-2.5 pr-1">
                <Icon name="branch" size={13} color="#c0c0cb" />
                <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#e2e2e9]">{url}</Text>
                <IconButton
                  label={`Remove ${url}`}
                  icon="trash"
                  size={13}
                  class="h-7 w-7"
                  onPress={() => {
                    repositories.update((entries) => entries.filter((entry) => entry !== url));
                    repositoryError.set("");
                  }}
                />
              </View>
            ))}
          </View>

          <Checkbox
            accessibilityLabel="Generate initial workspace repository index and AGENTS.md"
            checked={generateIndex()}
            onChange={({ checked }) => generateIndex.set(checked)}
            class="flex-row flex-wrap items-center gap-2 self-start rounded focus-visible:bg-[#222229]"
            indicatorClass="h-3.5 w-3.5 shrink-0 items-center justify-center rounded-[4px] border border-[#5b5b68] checked:border-[#729ce3] checked:bg-[#365bdc]"
            indicator={generateIndex() ? <Icon name="check" size={10} color="#fff" /> : null}
          >
            <Text class="text-[12px] text-[#c8c8d1]">Generate initial workspace repository index &amp; <Text class="font-mono text-[#dfac72]">AGENTS.md</Text></Text>
          </Checkbox>
        </Scroll>

        <View class="min-h-[60px] shrink-0 flex-row items-center justify-end gap-2 border-t border-[#29292f] px-6 py-3">
          <Button class={`${buttonClass} h-9 px-3 hover:bg-[#202025]`} onPress={props.onClose}>
            <Text class="text-[12px] text-[#b4b4be]">Cancel</Text>
          </Button>
          <Button
            disabled={!slug() || !!nameError() || (!repositories().length && !repositoryInput().trim())}
            class={`${buttonClass} h-9 bg-[#ededf1] px-4 hover:bg-white disabled:opacity-50`}
            onPress={create}
          >
            <Text class="text-[12px] font-semibold text-[#111116]">Create Workspace</Text>
          </Button>
        </View>
      </View>
    </Dialog>
  );
}
