import { batch, token, Scroll, View, computed, effect, keymap, signal, windowSize, type ViewRef } from "nsh";
import { Text, Input, appFontScale } from "./fontScale";
import { ModelProviderTabs } from "./ModelProviderTabs";
import { modelHistory, modelKey, recentModelLimit } from "./recentModels";
import { ModelPickerRow, effortWidth, type PickerModel } from "./ModelPickerRow";
import { Tooltip } from "../ui/Overlay";
import { ProviderIcon } from "./BrandIcons";
import { Button, Popover } from "nsh/base";
import type { ProviderInstanceDto } from "devcroft/native";
import { registerShortcutScope, type StatusBarShortcut } from "./navigation/navigationStore";
import { Icon, IconButton, glassPopupClass, glassStyle, popoverMacosProps } from "./workspaceUI";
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

  const popupWidth = () => Math.min(576 * Math.max(1, appFontScale()), windowSize().width - 24);
  const stacked = () => popupWidth() < effortWidth() + 208 * appFontScale();
  const search = signal("");
  const highlight = signal("");
  const preview = signal<{ key: string; effort: string } | undefined>(undefined);
  const rows = new Map<string, ViewRef>();
  const selectedKey = computed(() => modelKey(effectiveValue().providerInstanceId, activeModel().slug));
  const history = computed(() => modelHistory(activeInstance()?.profileId ?? ""));
  // Immediate switches, including effort-only changes, work before the next send.
  const previous = signal<ThreadModelSelection | null>(null);
  const picks = signal<Record<string, string>>({});
  const catalog = computed(() => {
    const saved = new Map(history().map((s) => [modelKey(s.providerInstanceId, s.model), s.effort]));
    return instances().map((inst) => {
      const name = inst.displayName || providerMeta(inst.provider).label;
      const models = options(inst).map((model) => {
        const key = modelKey(inst.providerInstanceId, model.slug);
        const remembered = picks()[key] ?? saved.get(key);
        const effort = key === selectedKey() ? activeEffortLabel()
          : model.efforts.find((e) => e.label === remembered)?.label
            ?? normalizeEffort(inst.defaultEffort || model.defaultEffort || "", model.efforts);
        return { key, inst, name, model, effort };
      });
      return { inst, name, models };
    });
  });
  const byKey = computed(() => new Map(catalog().flatMap((g) => g.models.map((row) => [row.key, row] as const))));
  const switchTarget = computed(() => {
    if (!isComposer()) return;
    for (const selection of [previous(), ...history()]) {
      if (!selection) continue;
      const row = byKey().get(modelKey(selection.providerInstanceId, selection.model));
      if (!row || !row.model.efforts.some((e) => e.label === selection.effort)) continue;
      if (row.key !== selectedKey() || selection.effort !== activeEffortLabel()) {
        return { row, effort: selection.effort };
      }
    }
  });
  const groups = computed(() => {
    const terms = search().trim().toLowerCase().split(/\s+/).filter(Boolean);
    const result: { name: string; inst?: ProviderInstanceDto; models: PickerModel[] }[] = [];
    const promoted = new Set<string>();
    if (!filter() && !terms.length && !isLockedProvider()) {
      const recent: PickerModel[] = [];
      for (const selection of history()) {
        const row = byKey().get(modelKey(selection.providerInstanceId, selection.model));
        if (!row || promoted.has(row.key)) continue;
        recent.push(row);
        promoted.add(row.key);
        if (recent.length === recentModelLimit) break;
      }
      const current = byKey().get(selectedKey());
      if (current && !promoted.has(current.key)) {
        result.push({ name: "Current", models: [current] });
        promoted.add(current.key);
      }
      if (recent.length) result.push({ name: "Recent", models: recent });
    }
    for (const { inst, name, models } of catalog()) {
      if (filter() && filter() !== inst.provider) continue;
      const matches = models.filter(({ key, model }) => {
        if (promoted.has(key)) return false;
        if (!terms.length) return true;
        const text = [providerMeta(inst.provider).label, name, model.slug, model.label].join(" ").toLowerCase();
        return terms.every((term) => text.includes(term));
      });
      if (matches.length) result.push({ inst, name, models: matches });
    }
    return result;
  });
  const visibleModels = computed(() => groups().flatMap((group) => group.models));
  const highlighted = computed(() => {
    const models = visibleModels();
    const key = highlight() || selectedKey();
    return models.find((row) => row.key === key) ?? models[0];
  });
  const previewEffort = (row: PickerModel) => {
    const draft = preview();
    return draft?.key === row.key && row.model.efforts.some((e) => e.label === draft.effort)
      ? draft.effort : undefined;
  };
  const moveTo = (key: string) => {
    highlight.set(key);
    preview.set(undefined);
  };
  const setFilter = (provider: string) => {
    filter.set(provider);
    moveTo(visibleModels()[0]?.key ?? "");
  };
  const setOpen = (next: boolean) => batch(() => {
    open.set(next);
    if (!next) {
      search.set("");
      filter.set("");
      moveTo("");
    }
  });
  const selectModel = (row: PickerModel, effort: string) => {
    const current = effectiveValue();
    batch(() => {
      setOpen(false);
      if (row.key === selectedKey() && effort === current.effort) return;
      previous.set(current);
      picks.update((all) => ({ ...all, [selectedKey()]: current.effort, [row.key]: effort }));
      props.onChange({ providerInstanceId: row.inst.providerInstanceId, model: row.model.slug, effort });
    });
  };
  const submit = () => {
    const row = highlighted();
    if (row) selectModel(row, previewEffort(row) ?? row.effort);
  };

  const stepEffort = (delta: 1 | -1) => {
    const row = highlighted();
    if (!row || row.model.efforts.length <= 1) return;
    const efforts = row.model.efforts;
    const idx = efforts.findIndex((e) => e.label === (previewEffort(row) ?? row.effort));
    preview.set({ key: row.key, effort: efforts[(idx + delta + efforts.length) % efforts.length].label });
  };

  effect(() => {
    if (!open()) return;
    const stepModel = (delta: 1 | -1) => {
      const models = visibleModels();
      if (!models.length) return;
      const idx = models.findIndex((m) => m.key === highlighted()?.key);
      const next = models[(idx + delta + models.length) % models.length];
      moveTo(next.key);
      rows.get(next.key)?.reveal({ vertical: "nearest", animated: false });
    };
    const cycleProvider = () => {
      if (providers().length <= 1) return;
      const choices = ["", ...providers()];
      setFilter(choices[(choices.indexOf(filter()) + 1) % choices.length]);
    };
    const unbindArrows = keymap.bind(
      {
        down: () => stepModel(1),
        up: () => stepModel(-1),
        left: () => stepEffort(-1),
        right: () => stepEffort(1),
      },
      { when: "always", overFocused: true, repeat: true },
    );
    const unbindKeys = keymap.bind(
      {
        j: () => stepModel(1),
        k: () => stepModel(-1),
        l: () => stepEffort(1),
        h: () => stepEffort(-1),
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
        if ((highlighted()?.model.efforts.length ?? 0) > 1) left.push({ key: "←/→", label: "Effort" });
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
    <>
    {() => {
      const target = switchTarget();
      if (!target) return null;
      const { row, effort } = target;
      const label = `Switch to ${row.model.label} · ${effort} (${row.name})`;
      return (
        <IconButton
          label={label}
          tooltip={<Tooltip><Text class="text-xs text-foreground">{label}</Text></Tooltip>}
          icon="swap" size={14} color={token("dev-muted")} class="h-6 w-6"
          disabled={props.disabled}
          onPress={() => selectModel(row, effort)}
        />
      );
    }}
    <Popover
      open={open()}
      onOpenChange={({ open: next }) => setOpen(next)}
      placement="top"
      align={props.align ?? (isComposer() ? "end" : "start")}
      offset={8}
      popupClass={glassPopupClass}
      popupStyle={{ ...glassStyle(), width: popupWidth() }}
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
              moveTo(visibleModels()[0]?.key ?? "");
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
          <ModelProviderTabs providers={providers()} filter={filter()}
            active={activeInstance()?.provider ?? ""} onFilter={setFilter} />
        )}
        <Scroll
          accessibilityLabel="Available models"
          class="min-h-0 shrink bg-dev-panel"
          contentClass="px-1.5 pb-1.5"
          style={{ maxHeight: Math.min(stacked() ? 432 : 352, windowSize().height - 144) }}
        >
          {() => groups().map(({ inst, name, models }, index) => {
            const cache = inst && getCachedModelsForInstance(inst);
            return (
              <View class={index ? "mt-1.5 border-t border-dev-divider" : ""}>
                <View class="h-[27px] flex-row items-center gap-1.5 px-2">
                  {inst ? <ProviderIcon provider={inst.provider} size={12} /> : <Icon name={name === "Current" ? "check" : "clock"} size={11} color={token("dev-caption")} />}
                  <Text class="min-w-0 flex-1 line-clamp-1 text-[10.5px] font-medium text-dev-subtle">{name}</Text>
                  {!inst && !index && !stacked() && (
                    <Text class="text-[10.5px] text-dev-subtle" style={{ width: effortWidth() }}>Effort</Text>
                  )}
                  {cache?.status === "loading" && <Text class="text-[10px] text-dev-subtle">Loading…</Text>}
                  {inst && canRefreshModels(inst) && (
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
                {models.map((row) => (
                  <ModelPickerRow
                    row={row}
                    recent={!inst && name === "Recent"}
                    current={row.key === selectedKey()}
                    highlighted={row.key === highlighted()?.key}
                    preview={previewEffort(row)}
                    stacked={stacked()}
                    rowRef={(node) => { if (node) rows.set(row.key, node); else rows.delete(row.key); }}
                    onSelect={(effort) => selectModel(row, effort)}
                  />
                ))}
              </View>
            );
          })}
          {!visibleModels().length && <Text class="p-3 text-[12px] text-dev-subtle">No matching models</Text>}
        </Scroll>
        <View class="flex-row flex-wrap items-center gap-x-4 gap-y-1 border-t border-dev-divider bg-dev-card px-3 py-2">
          <Text class="text-[11px] text-dev-muted">↑ ↓  Model</Text>
          <Text class="text-[11px] text-dev-muted">← →  Effort</Text>
          <Text class="text-[11px] text-dev-muted">↵  Apply</Text>
          <Text class="text-[11px] text-dev-muted">esc  Cancel</Text>
        </View>
      </View>
    </Popover>
    </>
  );
}
