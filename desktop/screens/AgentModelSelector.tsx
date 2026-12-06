import { Scroll, View, batch, computed, signal } from "nsh";
import { Text, Input } from "./fontScale";
import { Button } from "nsh/base";
import { modelIds, models, providerIds, providers, selectModel, type ModelId, type ModelSelection, type ProviderId } from "./workspaceModels";
import { Icon, IconButton, StatusDot } from "./workspaceUI";

export function AgentModelSelector(props: {
  value: ModelSelection;
  effortLabelPrefix: string;
  onChange: (next: ModelSelection) => void;
}) {
  const search = signal("");
  const activeProvider = signal<ProviderId>(models[props.value.model].provider.id);

  const selectedModel = () => models[props.value.model];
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
    if (matches.length > 0 && !matches.includes(props.value.model)) {
      props.onChange(selectModel(matches[0], props.value.effort));
    }
  });

  const chooseModel = (id: ModelId) => batch(() => {
    activeProvider.set(models[id].provider.id);
    props.onChange(selectModel(id, props.value.effort));
  });

  return (
    <View class="gap-2">
      <View class="flex-row items-center justify-between gap-2">
        <View class="flex-row items-center gap-1.5">
          <Text class="text-[12px] font-medium text-[#d2d2dc]">Agent &amp; Model</Text>
          <Text class="text-[11px] text-[#5b5b67]">·</Text>
          <Text class="text-[11px] text-[#7c7c8a]">Switchable mid-thread</Text>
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
                const selected = () => props.value.model === id;
                const fixedEffort = candidate.efforts.length === 1;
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
                    {fixedEffort && <Text class="shrink-0 text-[11px] text-[#757584]">Fixed effort</Text>}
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
              const active = () => props.value.effort === effort;
              const onlyOption = selectedModel().efforts.length === 1;
              return (
                <Button
                  accessibilityLabel={`${props.effortLabelPrefix}: ${effort}`}
                  selected={active()}
                  disabled={onlyOption}
                  onPress={() => props.onChange({ ...props.value, effort })}
                  class="h-6 items-center justify-center rounded-md border border-transparent px-2.5 hover:bg-[#181820] selected:border-[#3c3c48] selected:bg-[#21212a] focus-visible:border-[#729ce3] disabled:opacity-75"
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
  );
}
