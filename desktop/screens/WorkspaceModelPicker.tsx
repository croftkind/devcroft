import { Text, View, signal, windowSize } from "nsh";
import { Button, Input, Menu, MenuItem, Popover } from "nsh/base";
import { Icon, StatusDot } from "./workspaceUI";
import { effortDescriptions, modelIds, models, providerIds, providers, selectModel, type ModelSelection } from "./workspaceModels";

const triggerClass = "h-7 min-w-0 flex-row items-center gap-1 rounded-lg border border-transparent px-1.5 hover:bg-[#202026] focus-visible:border-[#729ce3]";
const popupClass = "rounded-xl border border-[#303037] bg-[#141418] shadow-xl";
const rowClass = "relative min-w-0 flex-row items-center gap-2 rounded-lg border border-transparent px-2 hover:bg-[#202026]";

export function WorkspaceModelPicker(props: {
  value: ModelSelection;
  onChange: (selection: ModelSelection) => void;
  compact?: boolean;
  allowAllProviders?: boolean;
}) {
  const open = signal(false);
  const search = signal("");
  const model = () => models[props.value.model];
  const provider = () => model().provider;
  const query = () => search().trim().toLowerCase();
  const visibleGroups = () => {
    const ids = props.allowAllProviders ? providerIds : [provider().id];
    return ids.map((providerId) => {
      const groupProvider = providers[providerId];
      const items = modelIds.filter((id) => {
        const candidate = models[id];
        if (candidate.provider.id !== providerId) return false;
        const q = query();
        if (!q) return true;
        return candidate.label.toLowerCase().includes(q)
          || candidate.slug.toLowerCase().includes(q)
          || groupProvider.label.toLowerCase().includes(q)
          || groupProvider.name.toLowerCase().includes(q);
      });
      return { provider: groupProvider, items };
    }).filter((group) => group.items.length > 0);
  };

  return (
    <>
      <Popover
        open={open()}
        onOpenChange={({ open: next }) => { if (next) search.set(""); open.set(next); }}
        placement="top" align="end" offset={6}
        popupClass={popupClass} popupStyle={{ width: Math.min(312, windowSize().width - 20) }}
        trigger={
          <Button accessibilityLabel="Model" accessibilityHint={model().label} selected={open()} class={`${triggerClass} shrink selected:bg-[#202026]`}>
            <StatusDot color={provider().color} />
            {!props.compact && <Text class="shrink-0 text-[11px] text-[#8f8f9b]">{provider().name} ·</Text>}
            <Text class="min-w-0 shrink line-clamp-1 text-[11px] text-[#dedee6]">{model().label}</Text>
            <Icon name="chevron" size={11} />
          </Button>
        }
      >
        <View>
          <View class="border-b border-[#29292f] p-1.5">
            <View class="h-7 flex-row items-center gap-1.5 rounded-[9px] border border-[#38383e] bg-[#101013] px-2">
              <Icon name="search" size={12} />
              <Input accessibilityLabel="Search models" autoFocus class="min-w-0 flex-1 text-[12px] text-[#ededf1] placeholder:text-[#858591]"
                placeholder={props.allowAllProviders ? "Search providers or models..." : `Search ${provider().name} models...`} value={search()} onChange={({ value }) => search.set(value)} />
            </View>
          </View>
          <View class="gap-1 p-1.5">
            {() => visibleGroups().length > 0 ? visibleGroups().map((group) => (
              <View class="gap-0.5">
                <View class="flex-row items-center gap-1 px-2 py-1">
                  <StatusDot color={group.provider.color} />
                  <Text class="flex-1 text-[10px] uppercase text-[#9696a3]">{group.provider.label}</Text>
                  {!props.allowAllProviders && (
                    <>
                      <Icon name="lock" size={9} />
                      <Text class="font-mono text-[9px] text-[#858591]">Thread provider</Text>
                    </>
                  )}
                </View>
                {group.items.map((id) => {
                  const candidate = models[id];
                  const efforts = candidate.efforts;
                  const range = efforts.length === 1 ? "fixed" : `${efforts[0]}–${efforts[efforts.length - 1]}`;
                  const selected = () => id === props.value.model;
                  return (
                    <Button accessibilityLabel={candidate.label} accessibilityHint={`Reasoning effort ${range}`} selected={selected()}
                      class={`${rowClass} h-8 selected:border-[#39393f] selected:bg-[#242428] focus-visible:border-[#729ce3]`}
                      onPress={() => { open.set(false); props.onChange(selectModel(id, props.value.effort)); }}>
                      <Text class={`flex-1 text-[12px] ${selected() ? "text-[#ededf1]" : "text-[#b0b0bc]"}`}>{candidate.label}</Text>
                      <Text class="font-mono text-[10px] text-[#858591]">{range}</Text>
                      {selected() && <Icon name="check" size={11} color="#60c497" />}
                    </Button>
                  );
                })}
              </View>
            )) : <Text class="px-2 py-1.5 text-[12px] text-[#a1a1ad]">No matching models</Text>}
          </View>
        </View>
      </Popover>
      {model().efforts.length === 1 ? (
        <Button disabled accessibilityLabel="Reasoning effort: Fixed" class={`${triggerClass} shrink-0`}>
          <Text class="text-[11px] text-[#858591]">Fixed</Text>
        </Button>
      ) : (
        <Menu
          placement="top" align="end" offset={6}
          popupClass={popupClass} popupStyle={{ width: Math.min(236, windowSize().width - 20) }}
          trigger={
            <View role="button" accessibilityLabel={`Reasoning effort: ${props.value.effort}`} class={`${triggerClass} shrink-0`}>
              <Text class="text-[11px] text-[#b0b0bc]">{props.value.effort}</Text>
              <Icon name="chevron" size={11} />
            </View>
          }
        >
          <View class="flex-row items-center justify-between gap-1 border-b border-[#29292f] px-2.5 py-2">
            <Text class="text-[11px] text-[#d2d2db]">Reasoning Effort</Text>
            <Text class="font-mono text-[9px] text-[#858591]">{model().label}</Text>
          </View>
          {model().efforts.map((effort) => (
            <MenuItem accessibilityLabel={effort} accessibilityDescription={effortDescriptions[effort]} role="menuitemradio" checked={effort === props.value.effort}
              class={`${rowClass} mx-1.5 my-0.5 gap-0 py-1.5 pr-6 checked:border-[#39393f] checked:bg-[#242428] focus:bg-[#202026]`}
              indicatorClass="absolute right-2"
              indicator={<View>{effort === props.value.effort && <Icon name="check" size={11} color="#60c497" />}</View>}
              onSelect={() => props.onChange({ model: props.value.model, effort })}>
              <View class="flex-1 gap-0.5">
                <Text class="text-[12px] text-[#d8d8e0]">{effort}</Text>
                <Text class="text-[10px] text-[#9696a3]">{effortDescriptions[effort]}</Text>
              </View>
            </MenuItem>
          ))}
        </Menu>
      )}
    </>
  );
}
