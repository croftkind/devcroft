import { Scroll, Text, View, batch, cleanup, computed, keymap, signal, windowSize } from "nsh";
import { Button, Dialog, Input } from "nsh/base";
import { modelIds, models, providerIds, providers, selectModel, type ModelId, type ModelSelection, type ProviderId } from "./workspaceModels";
import { defaultReviewFocus, snapshotShaFor, type Conversation, type InspectorItem, type PreviewWorkspace } from "./workspacePreview";
import { Icon, IconButton, StatusDot } from "./workspaceUI";

export function StartReviewDialog(props: {
  workspace: PreviewWorkspace;
  task?: Conversation;
  repositories: InspectorItem[];
  onClose: () => void;
  onSubmit: (values: { prompt: string; modelSelection: ModelSelection }) => void;
}) {
  const prompt = signal(defaultReviewFocus);
  const search = signal("");
  const activeProvider = signal<ProviderId>("codex");
  const selection = signal<ModelSelection>({ model: "codex", effort: "High" });

  const selectedModel = () => models[selection().model];
  const selectedProvider = () => selectedModel().provider;

  const query = () => search().trim().toLowerCase();
  const providerMatches = (providerId: ProviderId) => {
    const q = query();
    const provider = providers[providerId];
    const providerModels = modelIds.filter((id) => models[id].provider.id === providerId);
    if (!q) return providerModels;
    if (provider.label.toLowerCase().includes(q) || provider.name.toLowerCase().includes(q)) return providerModels;
    return providerModels.filter((id) => {
      const m = models[id];
      return m.label.toLowerCase().includes(q) || m.slug.toLowerCase().includes(q);
    });
  };

  const visibleProvider = computed(() => {
    const current = activeProvider();
    if (providerMatches(current).length > 0) return current;
    return providerIds.find((id) => providerMatches(id).length > 0) ?? current;
  });

  const visibleModels = computed(() => providerMatches(visibleProvider()));

  const chooseProvider = (providerId: ProviderId) => batch(() => {
    activeProvider.set(providerId);
    const matches = providerMatches(providerId);
    if (matches.length > 0 && !matches.includes(selection().model)) {
      selection.set(selectModel(matches[0], selection().effort));
    }
  });

  const chooseModel = (id: ModelId) => batch(() => {
    activeProvider.set(models[id].provider.id);
    selection.set(selectModel(id, selection().effort));
  });

  const launch = () => {
    props.onSubmit({ prompt: prompt().trim() || defaultReviewFocus, modelSelection: selection() });
  };

  cleanup(keymap.bind("mod+enter", () => launch(), { when: "always", overFocused: true }));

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

          <View class="gap-2">
            <View class="flex-row items-center justify-between gap-2">
              <View class="flex-row items-center gap-1.5">
                <Text class="text-[12px] font-medium text-[#d2d2dc]">Agent &amp; Model</Text>
                <Text class="text-[11px] text-[#5b5b67]">·</Text>
                <Text class="text-[11px] text-[#7c7c8a]">Fixed per thread</Text>
              </View>
              <View class="flex-row items-center gap-1.5">
                <StatusDot color={selectedProvider().color} />
                <Text class="font-mono text-[11px] text-[#d6d6e0]">{selectedProvider().name}</Text>
                <Text class="text-[11px] text-[#5b5b67]">·</Text>
                <Text class="font-mono text-[11px] text-[#d6d6e0]">{selectedModel().label}</Text>
              </View>
            </View>

            <View class="overflow-hidden rounded-xl border border-[#2c2c35] bg-[#0c0c0f]">
              <View class="h-9 flex-row items-center gap-2 border-b border-[#22222b] px-3">
                <Icon name="search" size={13} color="#6f6f7d" />
                <Input
                  accessibilityLabel="Search providers or models"
                  class="h-full min-w-0 flex-1 text-[12px] text-[#ededf2] placeholder:text-[#6f6f7d]"
                  placeholder="Search providers or models..."
                  autoCorrect={false}
                  value={search()}
                  onChange={({ value }) => search.set(value)}
                />
                {search().length > 0 && (
                  <IconButton label="Clear model search" icon="close" size={11} class="h-5 w-5" onPress={() => search.set("")} />
                )}
              </View>

              <View class="h-[192px] flex-row border-b border-[#22222b]">
                <View class="w-[200px] shrink-0 border-r border-[#22222b]">
                  <View class="h-7 flex-row items-center justify-between border-b border-[#1c1c23] px-3">
                    <Text class="text-[10.5px] font-medium text-[#7c7c8a]">Providers</Text>
                    <Text class="font-mono text-[10.5px] text-[#6d6d7b]">{providerIds.length}</Text>
                  </View>
                  <Scroll class="min-h-0 flex-1" scrollbar={false} contentClass="gap-1 p-2">
                    {() => providerIds.map((id) => {
                      const provider = providers[id];
                      const count = providerMatches(id).length;
                      const selected = () => visibleProvider() === id;
                      return (
                        <Button
                          accessibilityLabel={provider.label}
                          selected={selected()}
                          disabled={count === 0}
                          onPress={() => chooseProvider(id)}
                          class="h-8 flex-row items-center gap-2 rounded-lg border border-transparent px-2.5 hover:bg-[#16161d] selected:border-[#32323d] selected:bg-[#18181f] focus-visible:border-[#729ce3] disabled:opacity-40"
                        >
                          <StatusDot color={provider.color} />
                          <Text class={`min-w-0 flex-1 line-clamp-1 text-[12px] ${selected() ? "font-medium text-[#f0f0f5]" : "text-[#a6a6b4]"}`}>
                            {provider.label}
                          </Text>
                          <Text class="font-mono text-[11px] text-[#757584]">{count}</Text>
                        </Button>
                      );
                    })}
                  </Scroll>
                </View>

                <View class="min-w-0 flex-1">
                  <View class="h-7 flex-row items-center justify-between border-b border-[#1c1c23] px-3">
                    <Text class="text-[10.5px] font-medium text-[#7c7c8a]">{providers[visibleProvider()].label}</Text>
                    <Text class="font-mono text-[10.5px] text-[#6d6d7b]">
                      {visibleModels().length} {visibleModels().length === 1 ? "model" : "models"}
                    </Text>
                  </View>
                  <Scroll class="min-h-0 flex-1" scrollbar={false} contentClass="gap-1 p-2">
                    {() => visibleModels().length > 0 ? visibleModels().map((id) => {
                      const candidate = models[id];
                      const selected = () => selection().model === id;
                      return (
                        <Button
                          accessibilityLabel={candidate.label}
                          selected={selected()}
                          onPress={() => chooseModel(id)}
                          class="flex-row items-center gap-2 rounded-lg border border-transparent px-3 py-2 hover:bg-[#16161d] selected:border-[#343440] selected:bg-[#17171e] focus-visible:border-[#729ce3]"
                        >
                          <View class="min-w-0 flex-1 gap-0.5">
                            <Text class={`text-[12.5px] ${selected() ? "font-semibold text-[#f2f2f6]" : "font-medium text-[#d2d2dc]"}`}>
                              {candidate.label}
                            </Text>
                            <Text class="font-mono text-[10.5px] text-[#727280]">{candidate.slug}</Text>
                          </View>
                          {selected() && <Icon name="check" size={14} color="#4ec493" />}
                        </Button>
                      );
                    }) : (
                      <Text class="px-3 py-3 text-[12px] text-[#7c7c8a]">No matching models.</Text>
                    )}
                  </Scroll>
                </View>
              </View>

              <View class="h-11 flex-row items-center justify-between gap-2 bg-[#0e0e12] px-3">
                <Text class="text-[12px] text-[#8d8d9b]">Reasoning Effort</Text>
                <View class="flex-row items-center gap-0.5 rounded-lg border border-[#282832] bg-[#0a0a0d] p-0.5">
                  {() => selectedModel().efforts.map((effort) => {
                    const active = () => selection().effort === effort;
                    return (
                      <Button
                        accessibilityLabel={`Review effort: ${effort}`}
                        selected={active()}
                        onPress={() => selection.set({ ...selection(), effort })}
                        class="h-6 items-center justify-center rounded-md border border-transparent px-2.5 hover:bg-[#181820] selected:border-[#3c3c48] selected:bg-[#21212a] focus-visible:border-[#729ce3]"
                      >
                        <Text class={`text-[11.5px] ${active() ? "font-medium text-[#f0f0f5]" : "text-[#838391]"}`}>
                          {effort}
                        </Text>
                      </Button>
                    );
                  })}
                </View>
              </View>
            </View>
          </View>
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
