import { Scroll, Text, View, cleanup, keymap, signal, windowSize } from "nsh";
import { Button, Dialog, Input } from "nsh/base";
import { AgentModelSelector } from "./AgentModelSelector";
import type { ModelSelection } from "./workspaceModels";
import { defaultReviewFocus, snapshotShaFor, type Conversation, type InspectorItem, type PreviewWorkspace } from "./workspacePreview";
import { Icon, IconButton } from "./workspaceUI";

export function StartReviewDialog(props: {
  workspace: PreviewWorkspace;
  task?: Conversation;
  repositories: InspectorItem[];
  onClose: () => void;
  onSubmit: (values: { prompt: string; modelSelection: ModelSelection }) => void;
}) {
  const prompt = signal(defaultReviewFocus);
  const selection = signal<ModelSelection>({ model: "codex", effort: "High" });

  const launch = () => {
    props.onSubmit({ prompt: prompt().trim() || defaultReviewFocus, modelSelection: selection() });
  };

  cleanup(keymap.bind({
    "mod+enter": () => launch(),
    escape: () => props.onClose(),
  }, { when: "always", overFocused: true }));

  const taskLabel = () => props.task
    ? props.task.number
      ? `#${props.task.number} ${props.task.title}`
      : props.task.title
    : props.workspace.name;

  return (
    <Dialog
      accessibilityLabel="Start Independent Review"
      animation="fade"
      backdropClass="bg-[#000000a6]"
      class="absolute inset-0 items-center justify-center"
      onOpenChange={({ open }) => { if (!open) props.onClose(); }}
    >
      <View
        class="overflow-hidden rounded-2xl border border-[#2f2f38] bg-[#141418] shadow-2xl"
        style={{ width: Math.min(624, windowSize().width - 24), maxHeight: windowSize().height - 24 }}
      >
        <View class="h-[52px] shrink-0 flex-row items-center gap-2.5 border-b border-[#26262e] px-4">
          <View class="h-6 w-6 shrink-0 items-center justify-center rounded-lg border border-[#423763] bg-[#211c33]">
            <Icon name="shield" size={13} color="#a78bfa" />
          </View>
          <Text class="shrink-0 text-[14px] font-semibold text-[#f1f1f5]">Start Independent Review</Text>
          <Text class="shrink-0 text-[12px] text-[#5c5c6a]">·</Text>
          <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11.5px] text-[#838391]">{taskLabel()}</Text>
          <IconButton label="Close dialog" icon="close" size={13} onPress={props.onClose} />
        </View>

        <Scroll class="min-h-0 shrink" contentClass="gap-4 p-4">
          <View class="gap-2.5 rounded-xl border border-[#3d3458] bg-[#191624] p-3.5">
            <View class="flex-row items-center gap-1.5">
              <Icon name="shield" size={13} color="#a78bfa" />
              <Text class="text-[12px] font-semibold text-[#bca8f7]">
                Fresh Context · Disposable Snapshot (no implementation history)
              </Text>
            </View>
            <Text class="text-[12px] leading-[18px] text-[#9b99ab]">
              Runs in a read-only disposable worktree snapshot without Main/Child chat history, so findings remain unbiased and never block active worktree edits.
            </Text>
            <View class="flex-row flex-wrap items-center gap-1.5 pt-0.5">
              {props.repositories.length > 0 ? props.repositories.map((repo) => (
                <View class="flex-row items-center gap-1 rounded-md border border-[#2a2736] bg-[#100f15] px-2 py-0.5">
                  <Text class="font-mono text-[10.5px] text-[#d2d2de]">{repo.title}</Text>
                  <Text class="font-mono text-[10.5px] text-[#7a788b]">@</Text>
                  <Text class="font-mono text-[10.5px] text-[#a78bfa]">{snapshotShaFor(repo.title)}</Text>
                </View>
              )) : (
                <View class="flex-row items-center gap-1 rounded-md border border-[#2a2736] bg-[#100f15] px-2 py-0.5">
                  <Text class="font-mono text-[10.5px] text-[#d2d2de]">{props.workspace.name}</Text>
                  <Text class="font-mono text-[10.5px] text-[#7a788b]">@</Text>
                  <Text class="font-mono text-[10.5px] text-[#a78bfa]">{snapshotShaFor(props.workspace.name)}</Text>
                </View>
              )}
            </View>
          </View>

          <View class="gap-1.5">
            <Text class="text-[12px] font-medium text-[#9e9eac]">Review Focus</Text>
            <Input
              accessibilityLabel="Review Focus"
              autoFocus
              multiline
              class="h-[84px] rounded-xl border border-[#2d2d36] bg-[#0c0c0f] p-3 text-[13px] leading-[20px] text-[#ededf2] placeholder:text-[#6e6e7c] focus:border-[#7c66c4]"
              placeholder="What should the independent reviewer focus on?"
              value={prompt()}
              onChange={({ value }) => prompt.set(value)}
            />
          </View>

          <AgentModelSelector
            value={selection()}
            effortLabelPrefix="Review effort"
            onChange={(next) => selection.set(next)}
          />
        </Scroll>

        <View class="h-[54px] shrink-0 flex-row items-center justify-between border-t border-[#26262e] bg-[#121216] px-4">
          <Text class="font-mono text-[11px] text-[#727280]">⌘↵ to launch review</Text>
          <View class="flex-row items-center gap-3">
            <Button
              accessibilityLabel="Cancel"
              onPress={props.onClose}
              class="h-8 items-center justify-center rounded-lg px-3 hover:bg-[#1e1e26] focus-visible:border-[#729ce3]"
            >
              <Text class="text-[12.5px] font-medium text-[#b8b8c4]">Cancel</Text>
            </Button>
            <Button
              accessibilityLabel="Start Review"
              onPress={launch}
              class="h-9 flex-row items-center justify-center gap-1.5 rounded-lg bg-[#ededf2] px-4 hover:bg-white focus-visible:border-[#729ce3]"
            >
              <Icon name="shield" size={13} color="#16161c" />
              <Text class="text-[12.5px] font-semibold text-[#141419]">Start Review</Text>
            </Button>
          </View>
        </View>
      </View>
    </Dialog>
  );
}
