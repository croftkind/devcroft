import { Scroll, Text, View, cleanup, computed, keymap, signal, windowSize } from "nsh";
import { Button, Dialog, Input } from "nsh/base";
import { AgentModelSelector } from "./AgentModelSelector";
import { selectModel, type ModelSelection } from "./workspaceModels";
import type { InspectorItem, PreviewWorkspace } from "./workspacePreview";
import { Icon, IconButton, WorkspaceBadge, WorkspaceMark } from "./workspaceUI";

function taskBranchSlug(title: string) {
  return title
    .normalize("NFKC")
    .toLowerCase()
    .replace(/[^\p{L}\p{N}_-]+/gu, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 48);
}

function repoNameFromUrl(url: string) {
  const cleaned = url.trim().replace(/\/+$/, "").replace(/\.git$/i, "");
  const segment = cleaned.split(/[/:]/).filter(Boolean).pop();
  return segment || cleaned;
}

export function CreateTaskDialog(props: {
  workspace: PreviewWorkspace;
  repositories: InspectorItem[];
  initialSelection: ModelSelection;
  onClose: () => void;
  onSubmit: (values: { title: string; prompt: string; modelSelection: ModelSelection }) => void;
}) {
  const title = signal("");
  const prompt = signal("");
  const selection = signal<ModelSelection>(selectModel(props.initialSelection.model, props.initialSelection.effort));

  const branchSlug = computed(() => taskBranchSlug(title()) || "new-task");
  const valid = () => title().trim().length > 0;

  const worktreeRepos = computed(() => {
    if (props.repositories.length > 0) return props.repositories.map((repo) => repo.title);
    const urls = props.workspace.configuration?.repositoryURLs ?? [];
    if (urls.length > 0) return urls.map(repoNameFromUrl);
    return [props.workspace.name];
  });

  const create = () => {
    if (!valid()) return;
    props.onSubmit({
      title: title().trim(),
      prompt: prompt().trim(),
      modelSelection: selection(),
    });
  };

  cleanup(keymap.bind({
    "mod+enter": () => create(),
    escape: () => props.onClose(),
  }, { when: "always", overFocused: true }));

  return (
    <Dialog
      accessibilityLabel="New Task"
      animation="fade"
      backdropClass="bg-[#000000a6]"
      class="absolute inset-0 items-center justify-center"
      onOpenChange={({ open }) => { if (!open) props.onClose(); }}
    >
      <View
        class="overflow-hidden rounded-2xl border border-[#2f2f38] bg-[#141418] shadow-2xl"
        style={{ width: Math.min(624, windowSize().width - 24), maxHeight: windowSize().height - 24 }}
      >
        <View class="h-[52px] shrink-0 flex-row items-center gap-2 border-b border-[#26262e] px-4">
          <View class="h-6 w-6 shrink-0 items-center justify-center rounded-lg border border-[#225742] bg-[#112a20]">
            <Icon name="checkCircle" size={13} color="#44c797" />
          </View>
          <Text class="shrink-0 text-[14px] font-semibold text-[#f1f1f5]">New Task</Text>
          <Text class="shrink-0 text-[12px] text-[#5c5c6a]">·</Text>
          <WorkspaceMark initials={props.workspace.initials} color={props.workspace.color} />
          <Text class="min-w-0 shrink line-clamp-1 font-mono text-[12px] text-[#9b9ba8]">{props.workspace.name}</Text>
          <WorkspaceBadge category={props.workspace.category} />
          <View class="flex-1" />
          <IconButton label="Close dialog" icon="close" size={13} onPress={props.onClose} />
        </View>

        <Scroll class="min-h-0 shrink" contentClass="gap-4 p-4">
          <View class="gap-1.5">
            <View class="flex-row items-center justify-between gap-2">
              <Text class="text-[12px] font-medium text-[#c4c4d0]">Task Name</Text>
              <View class="min-w-0 shrink flex-row items-center gap-1">
                <Icon name="branch" size={11} color="#727280" />
                <Text class="min-w-0 shrink line-clamp-1 font-mono text-[11px] text-[#7c7c8a]">
                  devcroft/{branchSlug()}
                </Text>
              </View>
            </View>
            <Input
              accessibilityLabel="Task Name"
              autoFocus
              placeholder="e.g. Add rate limiting to ephemeral token endpoint"
              class="h-10 rounded-xl border border-[#2d2d36] bg-[#0c0c0f] px-3 text-[13px] text-[#ededf2] placeholder:text-[#666674] focus:border-[#6a6a78]"
              value={title()}
              onChange={({ value }) => title.set(value)}
            />
          </View>

          <View class="gap-1.5">
            <View class="flex-row items-center justify-between gap-2">
              <Text class="text-[12px] font-medium text-[#c4c4d0]">Initial Prompt</Text>
              <Text class="text-[11px] text-[#6f6f7d]">Starts the Main thread</Text>
            </View>
            <Input
              accessibilityLabel="Initial Prompt"
              multiline
              placeholder="Describe expected behavior, affected repositories, edge cases, or acceptance criteria..."
              class="h-[112px] rounded-xl border border-[#2d2d36] bg-[#0c0c0f] p-3 text-[13px] leading-[20px] text-[#ededf2] placeholder:text-[#666674] focus:border-[#6a6a78]"
              value={prompt()}
              onChange={({ value }) => prompt.set(value)}
            />
            <View class="flex-row items-center gap-1.5 pt-0.5">
              <Icon name="folder" size={11} color="#6f6f7d" />
              <Text class="text-[11px] text-[#7c7c8a]">Isolated worktrees:</Text>
              <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#b4b4c2]">
                {worktreeRepos().join(", ")}
              </Text>
            </View>
          </View>

          <AgentModelSelector
            value={selection()}
            effortLabelPrefix="Task effort"
            onChange={(next) => selection.set(next)}
          />
        </Scroll>

        <View class="h-[54px] shrink-0 flex-row items-center justify-between border-t border-[#26262e] bg-[#121216] px-4">
          <Text class="font-mono text-[11px] text-[#727280]">⌘↵ to create task</Text>
          <View class="flex-row items-center gap-3">
            <Button
              accessibilityLabel="Cancel"
              onPress={props.onClose}
              class="h-8 items-center justify-center rounded-lg px-3 hover:bg-[#1e1e26] focus-visible:border-[#729ce3]"
            >
              <Text class="text-[12.5px] font-medium text-[#b8b8c4]">Cancel</Text>
            </Button>
            <Button
              accessibilityLabel="Create Task"
              disabled={!valid()}
              onPress={create}
              class="h-9 flex-row items-center justify-center gap-1.5 rounded-lg bg-[#ededf2] px-4 hover:bg-white focus-visible:border-[#729ce3] disabled:opacity-45"
            >
              <Icon name="check" size={13} color="#16161c" />
              <Text class="text-[12.5px] font-semibold text-[#141419]">Create Task</Text>
            </Button>
          </View>
        </View>
      </View>
    </Dialog>
  );
}
