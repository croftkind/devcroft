import { token, Scroll, View, computed, effect, keymap, signal, windowSize, type ViewRef } from "nsh";
import { Text, Input } from "./fontScale";
import { ProviderIcon } from "./BrandIcons";
import { Button, Popover } from "nsh/base";
import type { ProviderInstanceDto } from "devcroft/native";
import { registerShortcutScope, type StatusBarShortcut } from "./navigation/navigationStore";
import { Icon, glassPopupClass, glassStyle, popoverMacosProps } from "./workspaceUI";
import { popupMotionProps } from "../ui/motion";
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

function modelKey(instanceId: string, slug: string) {
  return JSON.stringify([instanceId, slug]);
}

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
  const filter = signal("");
  const instances = computed(() => props.instances.filter((inst) =>
    !props.fixedProviderInstanceId || inst.providerInstanceId === props.fixedProviderInstanceId));
  const providers = computed(() => [...new Set(instances().map((inst) => inst.provider))]);

  const isLockedProvider = () => !!props.fixedProviderInstanceId;
  const effectiveValue = computed(() =>
    reconcileSelectionForInstances(props.instances, props.value, props.fixedProviderInstanceId));
  const activeInstance = computed(() =>
    props.instances.find((inst) => inst.providerInstanceId === effectiveValue().providerInstanceId)
    ?? props.instances[0]);

  effect(() => {
    for (const inst of instances()) {
      void ensureModelsLoadedForInstance(inst);
    }
  });

  const activeProvider = () => providerMeta(activeInstance()?.provider ?? "codex");
  const options = (inst: ProviderInstanceDto) => {
    const candidates = modelsForInstance(inst);
    return inst.defaultModel && !candidates.some((c) => c.slug === inst.defaultModel)
      ? [findModelOption(inst.defaultModel, inst.provider, candidates), ...candidates]
      : candidates;
  };
  const activeModel = computed(() => {
    const inst = activeInstance();
    return findModelOption(effectiveValue().model, inst?.provider, inst && options(inst));
  });
  const activeEffortLabel = () => effectiveValue().effort;
  const activeEffortOption = () =>
    activeModel().efforts.find((e) => e.label === activeEffortLabel()) ?? activeModel().efforts[0];
  const isComposer = () => props.variant === "composer";

  const canRefreshModels = (inst = activeInstance()) => {
    if (!inst) return false;
    const supported =
      inst.provider === "codex"
      || inst.provider === "claude"
      || inst.provider === "antigravity"
      || inst.provider === "opencode";
    return supported && getCachedModelsForInstance(inst)?.status !== "loading";
  };

  const search = signal("");
  const highlight = signal("");
  const rows = new Map<string, ViewRef>();
  const groups = computed(() => {
    const terms = search().trim().toLowerCase().split(/\s+/);
    return instances().filter((inst) => !filter() || filter() === inst.provider).map((inst) => {
      const meta = providerMeta(inst.provider);
      const name = inst.displayName || meta.label;
      const models = options(inst).filter((model) => {
        const text = [meta.label, name, model.slug, model.label].join(" ").toLowerCase();
        return terms.every((term) => text.includes(term));
      }).map((model) => ({ key: modelKey(inst.providerInstanceId, model.slug), inst, model }));
      return { inst, name, models };
    }).filter((group) => group.models.length);
  });
  const visibleModels = computed(() => groups().flatMap((group) => group.models));
  const selectedKey = computed(() => modelKey(effectiveValue().providerInstanceId, activeModel().slug));
  const highlighted = computed(() => {
    const models = visibleModels();
    const key = highlight() || selectedKey();
    return models.find((row) => row.key === key) ?? models[0];
  });
  const setFilter = (provider: string) => {
    filter.set(provider);
    highlight.set(visibleModels()[0]?.key ?? "");
  };
  const selectModel = (candidate = highlighted()) => {
    if (!candidate) return;
    const { inst, model } = candidate;
    const effort = inst.providerInstanceId === activeInstance()?.providerInstanceId
      ? effectiveValue().effort
      : inst.defaultEffort || model.defaultEffort || "";
    highlight.set(candidate.key);
    props.onChange({
      providerInstanceId: inst.providerInstanceId,
      model: model.slug,
      effort: normalizeEffort(effort, model.efforts),
    });
  };
  const setOpen = (next: boolean) => {
    open.set(next);
    if (!next) {
      search.set("");
      filter.set("");
      highlight.set("");
    }
  };
  const submit = () => {
    if (!highlighted()) return;
    selectModel();
    setOpen(false);
  };

  effect(() => {
    if (!open()) return;
    const stepModel = (delta: 1 | -1) => {
      const models = visibleModels();
      if (!models.length) return;
      const idx = models.findIndex((m) => m.key === highlighted()?.key);
      const next = models[(idx + delta + models.length) % models.length];
      highlight.set(next.key);
      rows.get(next.key)?.reveal({ vertical: "nearest", animated: false });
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
      if (providers().length <= 1) return;
      const choices = ["", ...providers()];
      setFilter(choices[(choices.indexOf(filter()) + 1) % choices.length]);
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
        if (providers().length > 1) left.push({ key: "p", label: "Provider" });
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
      <View class="h-7 flex-row items-center gap-1.5 rounded-lg border border-dev-caution/35 bg-dev-caution/10 px-2.5">
        <Icon name="alert" size={11} color={token("dev-caution")} />
        <Text class="text-[11px] text-dev-caution">No provider configured</Text>
      </View>
    );
  }

  const providerTriggerClass = () =>
    isComposer()
      ? "h-6 min-w-0 max-w-[340px] flex-row items-center gap-1.5 rounded-lg border border-transparent bg-transparent px-2 hover:bg-dev-hover selected:border-dev-outline selected:bg-dev-selected focus-visible:border-dev-focus disabled:opacity-45"
      : "h-8 min-w-0 max-w-[340px] flex-row items-center gap-1.5 rounded-lg border border-dev-field-outline bg-dev-panel px-2.5 hover:bg-dev-hover selected:border-dev-outline selected:bg-dev-selected focus-visible:border-dev-focus disabled:opacity-45";

  return (
    <Popover
      open={open()}
      onOpenChange={({ open: next }) => setOpen(next)}
      placement="top"
      align={props.align ?? (isComposer() ? "end" : "start")}
      offset={8}
      popupClass={glassPopupClass}
      popupStyle={{ ...glassStyle(), width: Math.min(348, windowSize().width - 24) }}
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
          <ProviderIcon provider={activeInstance()?.provider ?? "codex"} size={12} />
          {!isComposer() && !props.compact && (
            <>
              <Text class="shrink-0 text-[12px] text-dev-muted">
                {activeInstance()?.displayName || activeProvider().name}
              </Text>
              <Text class="text-[11px] text-dev-caption">·</Text>
            </>
          )}
          <Text class="min-w-0 shrink line-clamp-1 text-[12px] font-medium text-dev-foreground">
            {activeModel().label}
          </Text>
          <Text class="text-[11px] text-dev-caption">·</Text>
          <Text class="shrink-0 text-[12px] text-dev-muted">{activeEffortLabel()}</Text>
          <Icon name={open() ? "chevronUp" : "chevron"} size={11} color={token("dev-caption")} />
        </Button>
      }
    >
      <View>
        <View class="h-[30px] flex-row items-center gap-1.5 border-b border-dev-divider bg-dev-card px-3">
          <Icon name="search" size={11} color={token("dev-caption")} />
          <Input
            accessibilityLabel="Search models"
            autoFocus
            class="h-7 min-w-0 flex-1 text-[12px] text-dev-foreground"
            placeholder="Filter models or providers..."
            value={search()}
            onChange={({ value }) => {
              search.set(value);
              highlight.set(visibleModels()[0]?.key ?? "");
            }}
            submitBehavior="submit"
            onSubmit={submit}
          />
        </View>
        {isLockedProvider() ? (
          <View class="h-[30px] flex-row items-center gap-1.5 border-b border-dev-divider px-3">
            <Icon name="lock" size={10} color={token("dev-caption")} />
            <Text class="flex-1 text-[11px] text-dev-subtle">Locked to thread</Text>
            {props.onNewChildThread && (
              <Button accessibilityLabel="New Child Thread" onPress={() => {
                setOpen(false);
                props.onNewChildThread?.();
              }}>
                <Text class="text-[11px] text-dev-link">New Child</Text>
              </Button>
            )}
          </View>
        ) : (
          <View class="flex-row flex-wrap items-center gap-0.5 border-b border-dev-divider bg-dev-card px-2 py-[5px]">
            {() => ["", ...providers()].map((provider) => {
              const name = provider ? providerMeta(provider).name : "All";
              return (
                <Button
                  accessibilityLabel={`Filter models: ${name}`}
                  selected={filter() === provider}
                  onPress={() => setFilter(provider)}
                  class="h-5 flex-row items-center gap-1 rounded-md px-2 hover:bg-dev-hover selected:bg-dev-selected"
                >
                  {!!provider && <ProviderIcon provider={provider} size={12} />}
                  <Text class={`text-[11px] ${filter() === provider ? "text-dev-foreground" : "text-dev-muted"}`}>{name}</Text>
                </Button>
              );
            })}
          </View>
        )}
        <Scroll
          accessibilityLabel="Available models"
          class="min-h-0 shrink bg-dev-panel"
          contentClass="px-1.5 pb-1.5"
          style={{ maxHeight: 264 }}
        >
          {() => groups().map(({ inst, name, models }, index) => {
            const cache = getCachedModelsForInstance(inst);
            return (
              <View class={index ? "mt-1.5 border-t border-dev-divider" : ""}>
                <View class="h-[27px] flex-row items-center gap-1.5 px-2">
                  <ProviderIcon provider={inst.provider} size={12} />
                  <Text class="min-w-0 flex-1 line-clamp-1 text-[10.5px] font-medium text-dev-subtle">{name}</Text>
                  {cache?.status === "loading" && <Text class="text-[10px] text-dev-subtle">Loading…</Text>}
                  {canRefreshModels(inst) && (
                    <Button
                      accessibilityLabel={`Refresh ${name} models`}
                      onPress={() => void ensureModelsLoadedForInstance(inst, true)}
                      class="h-5 w-5 items-center justify-center rounded hover:bg-dev-hover"
                    >
                      <Icon name="refresh" size={10} color={token("dev-caption")} />
                    </Button>
                  )}
                </View>
                {!!cache?.note && <Text class="px-2 pb-1 text-[10.5px] text-dev-caution">{cache.note}</Text>}
                {models.map((row) => {
                  const context = row.model.description?.match(/\b(\d+(?:\.\d+)?[km])(?:[- ]tokens?)? context\b/i)?.[1];
                  return (
                    <Button
                      accessibilityLabel={row.model.label}
                      accessibilityHint={name}
                      selected={row.key === highlighted()?.key}
                      ref={(node) => { if (node) rows.set(row.key, node); else rows.delete(row.key); }}
                      onPress={() => selectModel(row)}
                      class="h-8 flex-row items-center gap-1.5 rounded-lg border border-transparent px-2 hover:bg-dev-hover selected:border-dev-outline selected:bg-dev-selected focus-visible:border-dev-focus"
                    >
                      <Text class={`min-w-0 flex-1 line-clamp-1 text-[12.5px] ${row.key === highlighted()?.key ? "font-medium text-dev-foreground" : "text-dev-secondary"}`}>
                        {row.model.label}
                      </Text>
                      {!!context && <Text class="font-mono text-[10px] text-dev-subtle">{context}</Text>}
                      <View class="w-3">{row.key === selectedKey() && <Icon name="check" size={11} color={token("dev-positive")} />}</View>
                    </Button>
                  );
                })}
              </View>
            );
          })}
          {!visibleModels().length && <Text class="p-3 text-[12px] text-dev-subtle">No matching models</Text>}
        </Scroll>

        <View class="gap-1.5 border-t border-dev-outline bg-dev-card px-2.5 py-2">
          <View class="flex-row items-center justify-between gap-2">
            <Text class="text-[10px] font-semibold uppercase tracking-wider text-dev-subtle">Effort</Text>
            <Text class="min-w-0 shrink line-clamp-1 text-[11px] text-dev-caption">
              {activeEffortOption()?.description ?? ""}
            </Text>
          </View>
          <View class="flex-row items-center gap-0.5 rounded-lg border border-dev-divider bg-dev-field p-0.5">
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
                  class="h-6 flex-1 items-center justify-center rounded-md border border-transparent px-1.5 hover:bg-dev-hover selected:border-dev-outline selected:bg-dev-selected focus-visible:border-dev-focus disabled:opacity-75"
                >
                  <Text class={`text-[11px] ${active ? "font-semibold text-dev-foreground" : "text-dev-muted"}`}>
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
