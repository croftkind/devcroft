import { Text, View, signal, windowSize } from "nsh";
import { Button, Input, Menu, MenuItem, Popover } from "nsh/base";
import type { ProviderInstanceDto } from "devcroft-next/native";
import { Icon, StatusDot } from "./workspaceUI";
import {
  effortDescriptions,
  findModelOption,
  modelsForProviderKind,
  normalizeEffort,
  providerMeta,
  type ThreadModelSelection,
} from "./workspaceModels";

const triggerClass = "h-7 min-w-0 flex-row items-center gap-1 rounded-lg border border-transparent px-1.5 hover:bg-[#202026] focus-visible:border-[#729ce3]";
const popupClass = "rounded-xl border border-[#303037] bg-[#141418] shadow-xl";
const rowClass = "relative min-w-0 flex-row items-center gap-2 rounded-lg border border-transparent px-2 hover:bg-[#202026]";

export function WorkspaceModelPicker(props: {
  instances: ProviderInstanceDto[];
  value: ThreadModelSelection;
  fixedProviderInstanceId?: string;
  compact?: boolean;
  onChange: (selection: ThreadModelSelection) => void;
}) {
  const open = signal(false);
  const search = signal("");

  const isLockedProvider = () => !!props.fixedProviderInstanceId;
  const activeInstance = () =>
    props.instances.find((inst) => inst.providerInstanceId === (props.fixedProviderInstanceId || props.value.providerInstanceId))
    ?? props.instances[0];

  const activeProvider = () => providerMeta(activeInstance()?.provider ?? "codex");
  const activeModel = () => findModelOption(props.value.model, activeInstance()?.provider);
  const query = () => search().trim().toLowerCase();

  const visibleInstances = () => {
    const fixed = props.fixedProviderInstanceId;
    const base = fixed
      ? props.instances.filter((inst) => inst.providerInstanceId === fixed)
      : props.instances;
    const q = query();
    return base.map((inst) => {
      const meta = providerMeta(inst.provider);
      const candidates = modelsForProviderKind(inst.provider);
      const customDefault =
        inst.defaultModel && !candidates.some((c) => c.slug === inst.defaultModel)
          ? [findModelOption(inst.defaultModel, inst.provider), ...candidates]
          : candidates;
      const filtered = q
        ? customDefault.filter(
            (m) =>
              m.label.toLowerCase().includes(q)
              || m.slug.toLowerCase().includes(q)
              || inst.displayName.toLowerCase().includes(q)
              || meta.label.toLowerCase().includes(q),
          )
        : customDefault;
      return { inst, meta, models: filtered };
    }).filter((group) => group.models.length > 0);
  };

  if (props.instances.length === 0) {
    return (
      <View class="h-7 flex-row items-center gap-1 rounded-lg border border-[#4e3b1c] bg-[#241b0d] px-2">
        <Icon name="alert" size={11} color="#f0b649" />
        <Text class="text-[10.5px] text-[#f0cf88]">No provider configured</Text>
      </View>
    );
  }

  return (
    <>
      {isLockedProvider() && !props.compact && (
        <View
          accessibilityLabel={`Fixed thread provider: ${activeInstance()?.displayName ?? activeProvider().name}`}
          class="h-7 shrink-0 flex-row items-center gap-1 rounded-lg border border-[#2b2b34] bg-[#16161c] px-2"
        >
          <StatusDot color={activeProvider().color} />
          <Text class="text-[10.5px] font-medium text-[#c8c8d4]">
            {activeInstance()?.displayName || activeProvider().name}
          </Text>
          <Icon name="lock" size={9} color="#7c7c8a" />
        </View>
      )}
      <Popover
        open={open()}
        onOpenChange={({ open: next }) => { if (next) search.set(""); open.set(next); }}
        placement="top"
        align="end"
        offset={6}
        popupClass={popupClass}
        popupStyle={{ width: Math.min(324, windowSize().width - 20) }}
        trigger={
          <Button
            accessibilityLabel="Model"
            accessibilityHint={activeModel().label}
            selected={open()}
            class={`${triggerClass} shrink selected:bg-[#202026]`}
          >
            {(!isLockedProvider() || props.compact) && <StatusDot color={activeProvider().color} />}
            {!props.compact && !isLockedProvider() && (
              <Text class="shrink-0 text-[11px] text-[#8f8f9b]">
                {activeInstance()?.displayName || activeProvider().name} ·
              </Text>
            )}
            <Text class="min-w-0 shrink line-clamp-1 text-[11px] text-[#dedee6]">{activeModel().label}</Text>
            <Icon name="chevron" size={11} />
          </Button>
        }
      >
        <View>
          <View class="border-b border-[#29292f] p-1.5">
            <View class="h-7 flex-row items-center gap-1.5 rounded-[9px] border border-[#38383e] bg-[#101013] px-2">
              <Icon name="search" size={12} />
              <Input
                accessibilityLabel="Search models"
                autoFocus
                class="min-w-0 flex-1 text-[12px] text-[#ededf1] placeholder:text-[#858591]"
                placeholder={isLockedProvider() ? `Search ${activeProvider().name} models...` : "Search providers or models..."}
                value={search()}
                onChange={({ value }) => search.set(value)}
              />
            </View>
          </View>
          <View class="gap-1 p-1.5">
            {() => visibleInstances().length > 0 ? visibleInstances().map(({ inst, meta, models }) => (
              <View class="gap-0.5">
                <View class="flex-row items-center gap-1 px-2 py-1">
                  <StatusDot color={meta.color} />
                  <Text class="flex-1 text-[10px] uppercase text-[#9696a3]">
                    {inst.displayName || meta.label}
                  </Text>
                  {isLockedProvider() && (
                    <>
                      <Icon name="lock" size={9} />
                      <Text class="font-mono text-[9px] text-[#858591]">Fixed provider</Text>
                    </>
                  )}
                </View>
                {models.map((candidate) => {
                  const efforts = candidate.efforts;
                  const range = efforts.length === 1 ? "fixed" : `${efforts[0]}–${efforts[efforts.length - 1]}`;
                  const selected = () =>
                    inst.providerInstanceId === activeInstance()?.providerInstanceId
                    && candidate.slug === activeModel().slug;
                  return (
                    <Button
                      accessibilityLabel={candidate.label}
                      accessibilityHint={`Reasoning effort ${range}`}
                      selected={selected()}
                      class={`${rowClass} h-8 selected:border-[#39393f] selected:bg-[#242428] focus-visible:border-[#729ce3]`}
                      onPress={() => {
                        open.set(false);
                        props.onChange({
                          providerInstanceId: inst.providerInstanceId,
                          model: candidate.slug,
                          effort: normalizeEffort(props.value.effort, candidate.efforts),
                        });
                      }}
                    >
                      <Text class={`flex-1 text-[12px] ${selected() ? "text-[#ededf1]" : "text-[#b0b0bc]"}`}>
                        {candidate.label}
                      </Text>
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

      {activeModel().efforts.length === 1 ? (
        <Button disabled accessibilityLabel="Reasoning effort: Fixed" class={`${triggerClass} shrink-0`}>
          <Text class="text-[11px] text-[#858591]">Fixed</Text>
        </Button>
      ) : (
        <Menu
          placement="top"
          align="end"
          offset={6}
          popupClass={popupClass}
          popupStyle={{ width: Math.min(236, windowSize().width - 20) }}
          trigger={
            <View role="button" accessibilityLabel={`Reasoning effort: ${props.value.effort}`} class={`${triggerClass} shrink-0`}>
              <Text class="text-[11px] text-[#b0b0bc]">{props.value.effort}</Text>
              <Icon name="chevron" size={11} />
            </View>
          }
        >
          <View class="flex-row items-center justify-between gap-1 border-b border-[#29292f] px-2.5 py-2">
            <Text class="text-[11px] text-[#d2d2db]">Reasoning Effort</Text>
            <Text class="font-mono text-[9px] text-[#858591]">{activeModel().label}</Text>
          </View>
          {activeModel().efforts.map((effort) => (
            <MenuItem
              accessibilityLabel={effort}
              accessibilityDescription={effortDescriptions[effort]}
              role="menuitemradio"
              checked={effort === props.value.effort}
              class={`${rowClass} mx-1.5 my-0.5 gap-0 py-1.5 pr-6 checked:border-[#39393f] checked:bg-[#242428] focus:bg-[#202026]`}
              indicatorClass="absolute right-2"
              indicator={<View>{effort === props.value.effort && <Icon name="check" size={11} color="#60c497" />}</View>}
              onSelect={() => props.onChange({
                providerInstanceId: activeInstance()?.providerInstanceId ?? props.value.providerInstanceId,
                model: activeModel().slug,
                effort,
              })}
            >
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
