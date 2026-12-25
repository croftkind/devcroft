import { Scroll, View, effect, keymap, signal, windowSize, type ViewRef } from "nsh";
import { Text, Input } from "./fontScale";
import { Button, Popover } from "nsh/base";
import type { ProviderInstanceDto } from "devcroft-next/native";
import { registerShortcutScope, type StatusBarShortcut } from "./navigation/navigationStore";
import { Icon, glassPopupClass, glassStyle, popoverMacosProps } from "./workspaceUI";
import { popupMotionProps } from "../ui/motion";
import { ProviderIcon } from "./BrandIcons";
import {
  ensureModelsLoadedForInstance,
  findModelOption,
  getCachedModelsForInstance,
  modelsForInstance,
  normalizeEffort,
  providerMeta,
  reconcileSelectionForInstances,
  type ThreadModelSelection,
} from "./workspaceModels";

export function WorkspaceModelPicker(props: {
  openState?: ReturnType<typeof signal<boolean>>;
  instances: ProviderInstanceDto[];
  value: ThreadModelSelection;
  fixedProviderInstanceId?: string;
  disabled?: boolean;
  compact?: boolean;
  align?: "start" | "end";
  variant?: "dialog" | "composer";
  accessibilityLabel?: string;
  onNewChildThread?: () => void;
  onChange: (selection: ThreadModelSelection) => void;
}) {
  const open = props.openState ?? signal(false);
  const providerListOpen = signal(false);

  const isLockedProvider = () => !!props.fixedProviderInstanceId;
  const effectiveValue = () =>
    reconcileSelectionForInstances(props.instances, props.value, props.fixedProviderInstanceId);
  const activeInstance = () =>
    props.instances.find((inst) => inst.providerInstanceId === effectiveValue().providerInstanceId)
    ?? props.instances[0];

  effect(() => {
    const fixed = props.fixedProviderInstanceId;
    const base = fixed
      ? props.instances.filter((inst) => inst.providerInstanceId === fixed)
      : props.instances;
    for (const inst of base) {
      void ensureModelsLoadedForInstance(inst);
    }
  });

  const activeProvider = () => providerMeta(activeInstance()?.provider ?? "codex");
  const activeModels = () => {
    const inst = activeInstance();
    if (!inst) return [];
    const candidates = modelsForInstance(inst);
    return inst.defaultModel && !candidates.some((c) => c.slug === inst.defaultModel)
      ? [findModelOption(inst.defaultModel, inst.provider, candidates), ...candidates]
      : candidates;
  };
  const activeModel = () => findModelOption(effectiveValue().model, activeInstance()?.provider, activeModels());
  const activeEffortLabel = () => effectiveValue().effort;
  const activeEffortOption = () =>
    activeModel().efforts.find((e) => e.label === activeEffortLabel()) ?? activeModel().efforts[0];
  const isComposer = () => props.variant === "composer";

  const canRefreshModels = () => {
    const inst = activeInstance();
    if (!inst) return false;
    const supported = inst.provider === "codex" || inst.provider === "claude" || inst.provider === "antigravity";
    return supported && getCachedModelsForInstance(inst)?.status !== "loading";
  };

  const search = signal("");
  const highlight = signal("");
  const rows = new Map<string, ViewRef>();
  const visibleModels = () => {
    const query = search().trim().toLowerCase();
    return activeModels().filter((model) => !query || (model.slug + " " + model.label).toLowerCase().includes(query));
  };
  const highlighted = () => {
    const models = visibleModels();
    return models.find((m) => m.slug === (highlight() || activeModel().slug)) ?? models[0];
  };
  const selectModel = (candidate = highlighted()) => {
    const inst = activeInstance();
    if (!candidate || !inst) return;
    highlight.set("");
    props.onChange({
      providerInstanceId: inst.providerInstanceId,
      model: candidate.slug,
      effort: normalizeEffort(effectiveValue().effort || candidate.defaultEffort || "", candidate.efforts),
    });
  };
  const submit = () => {
    if (!highlighted()) return;
    selectModel();
    open.set(false);
  };

  effect(() => {
    if (!open()) {
      search.set("");
      highlight.set("");
      return;
    }
    const stepModel = (delta: 1 | -1) => {
      const models = visibleModels();
      if (!models.length) return;
      const idx = models.findIndex((m) => m.slug === highlighted()?.slug);
      const next = models[(idx + delta + models.length) % models.length];
      highlight.set(next.slug);
      rows.get(next.slug)?.reveal({ vertical: "nearest", animated: false });
    };
    const stepEffort = (delta: 1 | -1) => {
      const inst = activeInstance();
      const efforts = activeModel().efforts;
      if (!inst || efforts.length <= 1) return;
      const idx = Math.max(0, efforts.findIndex((e) => e.label === activeEffortLabel()));
      const next = efforts[(idx + delta + efforts.length) % efforts.length];
      if (!next) return;
      props.onChange({
        providerInstanceId: inst.providerInstanceId,
        model: activeModel().slug,
        effort: next.label,
      });
    };
    const cycleProvider = () => {
      if (isLockedProvider() || props.instances.length <= 1) return;
      const curIdx = Math.max(0, props.instances.findIndex((i) => i.providerInstanceId === activeInstance()?.providerInstanceId));
      const nextInst = props.instances[(curIdx + 1) % props.instances.length];
      if (!nextInst) return;
      const instModels = modelsForInstance(nextInst);
      const preferred =
        instModels.find((m) => m.slug === nextInst.defaultModel)
        ?? instModels.find((m) => m.isDefault)
        ?? instModels[0];
      if (preferred) {
        props.onChange({
          providerInstanceId: nextInst.providerInstanceId,
          model: preferred.slug,
          effort: normalizeEffort(
            nextInst.defaultEffort || preferred.defaultEffort || effectiveValue().effort,
            preferred.efforts,
          ),
        });
      }
    };
    const unbindArrows = keymap.bind(
      { down: () => stepModel(1), up: () => stepModel(-1) },
      { when: "always", overFocused: true, repeat: true },
    );
    const unbindKeys = keymap.bind(
      {
        j: () => stepModel(1),
        k: () => stepModel(-1),
        l: () => stepEffort(1),
        right: () => stepEffort(1),
        h: () => stepEffort(-1),
        left: () => stepEffort(-1),
        p: cycleProvider,
        r: () => {
          const inst = activeInstance();
          if (inst && canRefreshModels()) void ensureModelsLoadedForInstance(inst, true);
        },
        enter: submit,
      },
      { when: "notEditing", overFocused: true, repeat: true },
    );
    const unregScope = registerShortcutScope({
      id: "workspace-model-picker",
      shortcuts: () => {
        const left: StatusBarShortcut[] = [];
        if (visibleModels().length > 1) left.push({ key: "↑/↓", label: "Move" });
        if (visibleModels().length) left.push({ key: "↵", label: "Select" });
        if (activeModel().efforts.length > 1) left.push({ key: "h/l", label: "Effort" });
        if (!isLockedProvider() && props.instances.length > 1) left.push({ key: "p", label: "Provider" });
        if (canRefreshModels()) left.push({ key: "r", label: "Refresh" });
        return { left, right: [{ key: "esc", label: "Close" }] };
      },
    });
    return () => {
      unbindArrows();
      unbindKeys();
      unregScope();
    };
  });

  if (props.instances.length === 0) {
    return (
      <View class="h-7 flex-row items-center gap-1.5 rounded-lg border border-[#4e3b1c] bg-[#241b0d] px-2.5">
        <Icon name="alert" size={11} color="#f0b649" />
        <Text class="text-[11px] text-[#f0cf88]">No provider configured</Text>
      </View>
    );
  }

  const providerTriggerClass = () =>
    isComposer()
      ? "h-6 min-w-0 max-w-[340px] flex-row items-center gap-1.5 rounded-lg border border-transparent bg-transparent px-2 hover:bg-dev-hover selected:border-[#343440] selected:bg-[#1b1b22] focus-visible:border-dev-focus disabled:opacity-45"
      : "h-8 min-w-0 max-w-[340px] flex-row items-center gap-1.5 rounded-lg border border-dev-field-outline bg-dev-panel px-2.5 hover:bg-[#1c1c23] selected:border-[#40404d] selected:bg-[#1c1c23] focus-visible:border-dev-focus disabled:opacity-45";

  return (
    <Popover
      open={open()}
      onOpenChange={({ open: next }) => {
        open.set(next);
        if (!next) providerListOpen.set(false);
      }}
      placement="top"
      align={props.align ?? (isComposer() ? "end" : "start")}
      offset={8}
      popupClass={glassPopupClass}
      popupStyle={{ ...glassStyle, width: Math.min(340, windowSize().width - 24) }}
      popupMacos={popoverMacosProps}
      {...popupMotionProps("top")}
      trigger={
        <Button
          accessibilityLabel={props.accessibilityLabel ?? "Model"}
          accessibilityHint={`${activeProvider().name} · ${activeModel().label} · ${activeEffortLabel()}`}
          disabled={props.disabled}
          selected={open()}
          class={providerTriggerClass()}
        >
          <ProviderIcon provider={activeInstance()?.provider ?? "codex"} size={13} />
          {!isComposer() && !props.compact && (
            <>
              <Text class="shrink-0 text-[12px] text-[#8d8d9b]">
                {activeInstance()?.displayName || activeProvider().name}
              </Text>
              <Text class="text-[11px] text-[#555563]">·</Text>
            </>
          )}
          <Text class="min-w-0 shrink line-clamp-1 text-[12px] font-medium text-[#f0f0f5]">
            {activeModel().label}
          </Text>
          <Text class="text-[11px] text-[#555563]">·</Text>
          <Text class="shrink-0 text-[12px] text-[#9b9ba8]">{activeEffortLabel()}</Text>
          <Icon name={open() ? "chevronUp" : "chevron"} size={11} color="#7c7c8a" />
        </Button>
      }
    >
      <View>
        {/* PROVIDER */}
        <View class="gap-2 border-b border-[#24242d] p-3">
          <View class="flex-row items-center justify-between gap-2">
            <Text class="text-[10px] font-semibold uppercase tracking-wider text-dev-subtle">Provider</Text>
            {isLockedProvider() ? (
              <View class="flex-row items-center gap-1.5">
                <Icon name="lock" size={10} color="#7c7c8a" />
                <Text class="font-mono text-[10.5px] text-dev-subtle">Locked to thread</Text>
                {props.onNewChildThread && (
                  <>
                    <Text class="text-[10px] text-[#4e4e5c]">·</Text>
                    <Button
                      accessibilityLabel="New Child Thread"
                      onPress={() => {
                        open.set(false);
                        props.onNewChildThread?.();
                      }}
                      class="rounded px-0.5 hover:bg-[#1d2840]"
                    >
                      <Text class="text-[11px] font-medium text-[#7aa2f7]">New Child</Text>
                    </Button>
                  </>
                )}
              </View>
            ) : (
              <Text class="font-mono text-[10.5px] text-[#6d6d7b]">
                {props.instances.length} configured
              </Text>
            )}
          </View>
          <Button
            accessibilityLabel="Choose provider"
            disabled={isLockedProvider() || props.instances.length <= 1}
            onPress={() => providerListOpen.update((v) => !v)}
            class="h-8 flex-row items-center gap-2 rounded-lg border border-dev-field-outline bg-[#18181f] px-2.5 hover:bg-[#1f1f28] disabled:opacity-95"
          >
            <ProviderIcon provider={activeInstance()?.provider ?? "codex"} size={13} />
            <Text class="min-w-0 flex-1 line-clamp-1 text-[12px] font-medium text-dev-foreground">
              {activeInstance()?.displayName || activeProvider().label}
            </Text>
            <Text class="font-mono text-[10.5px] text-dev-caption">
              {activeModels().length} {activeModels().length === 1 ? "model" : "models"}
            </Text>
            {isLockedProvider() ? (
              <Icon name="lock" size={11} color="#757584" />
            ) : props.instances.length > 1 ? (
              <Icon name={providerListOpen() ? "chevronUp" : "chevron"} size={11} color="#858594" />
            ) : null}
          </Button>
          {!isLockedProvider() && providerListOpen() && props.instances.length > 1 && (
            <View class="gap-0.5 rounded-lg border border-[#262630] bg-[#101014] p-1">
              {props.instances.map((inst) => {
                const meta = providerMeta(inst.provider);
                const instModels = modelsForInstance(inst);
                const selected = inst.providerInstanceId === activeInstance()?.providerInstanceId;
                return (
                  <Button
                    accessibilityLabel={inst.displayName || meta.label}
                    selected={selected}
                    onPress={() => {
                      providerListOpen.set(false);
                      const preferred =
                        instModels.find((m) => m.slug === inst.defaultModel)
                        ?? instModels.find((m) => m.isDefault)
                        ?? instModels[0];
                      if (preferred) {
                        props.onChange({
                          providerInstanceId: inst.providerInstanceId,
                          model: preferred.slug,
                          effort: normalizeEffort(
                            inst.defaultEffort || preferred.defaultEffort || effectiveValue().effort,
                            preferred.efforts,
                          ),
                        });
                      }
                    }}
                    class="h-7 flex-row items-center gap-2 rounded-md border border-transparent px-2 hover:bg-[#1c1c24] selected:border-[#343440] selected:bg-[#22222b]"
                  >
                    <ProviderIcon provider={inst.provider} size={12} />
                    <Text class={`min-w-0 flex-1 line-clamp-1 text-[11.5px] ${selected ? "font-medium text-[#f0f0f5]" : "text-[#b0b0bc]"}`}>
                      {inst.displayName || meta.label}
                    </Text>
                    <Text class="font-mono text-[10px] text-[#757584]">{instModels.length}</Text>
                    {selected && <Icon name="check" size={11} color="#44c797" />}
                  </Button>
                );
              })}
            </View>
          )}
        </View>

        {/* MODEL */}
        <View class="gap-1.5 border-b border-[#24242d] p-3">
          <View class="flex-row items-center justify-between gap-2">
            <Text class="text-[10px] font-semibold uppercase tracking-wider text-dev-subtle">Model</Text>
            <View class="flex-row items-center gap-2">
              <Text class="font-mono text-[10.5px] text-[#6d6d7b]">
                {getCachedModelsForInstance(activeInstance()!)?.status === "loading"
                  ? "Loading…"
                  : `${activeModels().length} available`}
              </Text>
              {activeInstance() && (
                activeInstance()!.provider === "codex"
                || activeInstance()!.provider === "claude"
                || activeInstance()!.provider === "antigravity"
              ) && getCachedModelsForInstance(activeInstance()!)?.status !== "loading" && (
                <Button
                  accessibilityLabel={`Refresh ${activeInstance()!.displayName || activeProvider().label} models`}
                  onPress={() => void ensureModelsLoadedForInstance(activeInstance()!, true)}
                  class="h-5 w-5 items-center justify-center rounded hover:bg-[#22222c]"
                >
                  <Icon name="refresh" size={10} color="#7c7c8a" />
                </Button>
              )}
            </View>
          </View>
          {activeInstance() && getCachedModelsForInstance(activeInstance()!)?.note ? (
            <Text class="text-[10.5px] leading-[15px] text-[#d9b26f]">
              {getCachedModelsForInstance(activeInstance()!)?.note}
            </Text>
          ) : null}
          <Input
            accessibilityLabel="Search models"
            autoFocus={!isComposer()}
            class="h-7 rounded-lg border border-dev-field-outline px-2 text-[12px] text-[#ededf1]"
            placeholder="Search models..."
            value={search()}
            onChange={({ value }) => {
              search.set(value);
              highlight.set(visibleModels()[0]?.slug ?? "");
            }}
            submitBehavior="submit"
            onSubmit={submit}
          />
          <Scroll
            accessibilityLabel="Available models"
            class="min-h-0 shrink"
            contentClass="gap-1"
            style={{ maxHeight: 200 }}
          >
            {() => visibleModels().map((candidate) => {
              const efforts = candidate.efforts;
              const range = efforts.length <= 1
                ? (efforts[0]?.label ?? "Fixed")
                : `${efforts[0].label}-${efforts[efforts.length - 1].label}`;
              const selected = candidate.slug === highlighted()?.slug;
              return (
                <Button
                  accessibilityLabel={candidate.label}
                  selected={selected}
                  ref={(node) => { if (node) rows.set(candidate.slug, node); else rows.delete(candidate.slug); }}
                  onPress={() => selectModel(candidate)}
                  class="h-9 flex-row items-center gap-2 rounded-lg border border-transparent px-2.5 hover:bg-dev-hover selected:border-[#3a3a46] selected:bg-[#22222b] focus-visible:border-dev-focus"
                >
                  <Text class={`min-w-0 flex-1 line-clamp-1 text-[12.5px] ${selected ? "font-semibold text-[#f1f1f5]" : "text-[#c0c0cc]"}`}>
                    {candidate.label}
                  </Text>
                  <Text class="font-mono text-[11px] text-dev-subtle">{range}</Text>
                  {selected && <Icon name="check" size={12} color="#44c797" />}
                </Button>
              );
            })}
          </Scroll>
        </View>

        {/* EFFORT */}
        <View class="gap-2 p-3">
          <View class="flex-row items-center justify-between gap-2">
            <Text class="text-[10px] font-semibold uppercase tracking-wider text-dev-subtle">Effort</Text>
            <Text class="min-w-0 shrink line-clamp-1 text-[11px] text-dev-caption">
              {activeEffortOption()?.description ?? ""}
            </Text>
          </View>
          <View class="flex-row items-center gap-0.5 rounded-lg border border-[#282832] bg-[#0c0c10] p-0.5">
            {() => activeModel().efforts.map((effort) => {
              const active = effort.label === activeEffortLabel();
              const onlyOption = activeModel().efforts.length <= 1;
              const shortLabel = activeModel().efforts.length >= 4 && effort.label === "Medium"
                ? "Med"
                : effort.label;
              return (
                <Button
                  accessibilityLabel={`Reasoning effort: ${effort.label}`}
                  selected={active}
                  disabled={onlyOption}
                  onPress={() => props.onChange({
                    providerInstanceId: activeInstance()!.providerInstanceId,
                    model: activeModel().slug,
                    effort: effort.label,
                  })}
                  class="h-7 flex-1 items-center justify-center rounded-md border border-transparent px-1.5 hover:bg-[#181820] selected:border-[#3c3c48] selected:bg-[#24242f] focus-visible:border-dev-focus disabled:opacity-75"
                >
                  <Text class={`text-[11.5px] ${active ? "font-semibold text-[#f1f1f5]" : "text-[#8a8a98]"}`}>
                    {shortLabel}
                  </Text>
                </Button>
              );
            })}
          </View>
        </View>
      </View>
    </Popover>
  );
}
