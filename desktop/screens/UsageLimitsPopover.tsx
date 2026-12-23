import { Scroll, View, computed, effect, keymap, signal, windowSize, type ViewRef } from "nsh";
import { Button, Popover } from "nsh/base";
import { HostBridge, type ProfileDto, type ProviderUsageEntryDto } from "devcroft-next/native";
import { Text } from "./fontScale";
import { formatRelativeTime } from "./hostUtils";
import { registerShortcutScope, type StatusBarShortcut } from "./navigation/navigationStore";
import {
  bankedResetLabels,
  formatWindowCountdown,
  formatWindowResetClock,
  formatWindowResetWeekday,
  parseUsage,
} from "./providerUsage";
import { providerMeta } from "./workspaceModels";
import { Icon, WorkspaceBadge, glassPopupClass, glassStyle } from "./workspaceUI";
import { ProviderIcon } from "./BrandIcons";

type ProfileUsage = { entries: ProviderUsageEntryDto[]; error?: string };

const REFRESH_INTERVAL_MS = 60_000;
const LOW_CAPACITY_THRESHOLD = 20;

export function UsageLimitsPopover(props: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  providerInstanceId?: string;
  profiles: ProfileDto[];
  activeProfileId?: string;
  onManageProfiles: () => void;
}) {
  const open = () => props.open;
  const refreshSeq = signal(0);
  const loading = signal(false);
  const lastFetchedMs = signal(0);
  const nowMs = signal(Date.now());
  const summaries = signal<Record<string, ProfileUsage>>({});
  const collapsedProfiles = signal<Record<string, boolean>>({});
  const selectedProfileId = signal("");
  const profileRowRefs = new Map<string, ViewRef>();

  const effectiveProfileId = computed(() => {
    const cur = selectedProfileId();
    if (cur && props.profiles.some((p) => p.profileId === cur)) return cur;
    return props.activeProfileId && props.profiles.some((p) => p.profileId === props.activeProfileId)
      ? props.activeProfileId
      : (props.profiles[0]?.profileId ?? "");
  });

  const refreshUsage = () => {
    if (!loading()) refreshSeq.update((v) => v + 1);
  };

  const toggleProfile = (profileId: string) => {
    collapsedProfiles.update((prev) => ({ ...prev, [profileId]: !prev[profileId] }));
  };

  effect(() => {
    if (!open()) return;
    const moveProfile = (delta: number) => {
      const list = props.profiles;
      if (!list.length) return;
      const idx = Math.max(0, list.findIndex((p) => p.profileId === effectiveProfileId()));
      const next = list[Math.max(0, Math.min(list.length - 1, idx + delta))];
      if (next) {
        selectedProfileId.set(next.profileId);
        const node = profileRowRefs.get(next.profileId);
        node?.focus();
        node?.reveal({ vertical: "nearest", animated: false });
      }
    };
    const toggleSelected = () => {
      const id = effectiveProfileId();
      if (id) toggleProfile(id);
    };
    const unbindKeys = keymap.bind(
      {
        r: refreshUsage,
        j: () => moveProfile(1),
        down: () => moveProfile(1),
        k: () => moveProfile(-1),
        up: () => moveProfile(-1),
        o: toggleSelected,
        h: () => {
          const id = effectiveProfileId();
          if (id && !collapsedProfiles()[id]) toggleProfile(id);
        },
        l: () => {
          const id = effectiveProfileId();
          if (id && collapsedProfiles()[id]) toggleProfile(id);
        },
        p: () => {
          props.onOpenChange(false);
          props.onManageProfiles();
        },
      },
      { when: "notEditing", overFocused: true, repeat: true },
    );
    const unregScope = registerShortcutScope({
      id: "usage-popover",
      shortcuts: () => {
        const left: StatusBarShortcut[] = [];
        if (!loading()) left.push({ key: "r", label: "Refresh" });
        if (props.profiles.length > 1) left.push({ key: "j/k", label: "Move" });
        if (props.profiles.length > 0) left.push({ key: "o", label: "Fold" });
        left.push({ key: "p", label: "Profiles" });
        return { left, right: [{ key: "esc", label: "Close" }] };
      },
    });
    return () => {
      unbindKeys();
      unregScope();
    };
  });

  effect(() => {
    refreshSeq();
    const isOpen = open();
    const profiles = props.profiles;
    if (!profiles.length) return;
    let active = true;
    let timer: ReturnType<typeof setTimeout> | undefined;

    const fetchAll = async () => {
      loading.set(true);
      try {
        const results = await Promise.all(
          profiles.map(async ({ profileId }) => {
            try {
              return [profileId, { entries: await HostBridge.getUsageSummary(profileId, isOpen) }] as const;
            } catch (error) {
              return [profileId, { entries: [], error: String(error) }] as const;
            }
          }),
        );
        if (!active) return;
        summaries.set(Object.fromEntries(results));
        const now = Date.now();
        lastFetchedMs.set(now);
        nowMs.set(now);
      } finally {
        if (active) {
          loading.set(false);
          if (isOpen) {
            timer = setTimeout(() => void fetchAll(), REFRESH_INTERVAL_MS);
          }
        }
      }
    };

    void fetchAll();
    return () => {
      active = false;
      if (timer !== undefined) clearTimeout(timer);
    };
  });

  const provider = computed(() => {
    const profile = props.profiles.find((p) => p.profileId === props.activeProfileId) ?? props.profiles[0];
    const instance = profile?.providerInstances.find((i) => i.providerInstanceId === props.providerInstanceId)
      ?? profile?.providerInstances[0];
    const entry = profile && summaries()[profile.profileId]?.entries.find((e) => e.providerInstanceId === instance?.providerInstanceId);
    const windows = entry?.status === "observed" ? parseUsage(entry.summaryJson).windows ?? [] : [];
    const remaining = windows.flatMap((win) => win.usedPercent == null || !Number.isFinite(win.usedPercent)
      || (win.resetsAtMs != null && win.resetsAtMs <= nowMs()) ? [] : [100 - win.usedPercent]);
    return { instance, percent: remaining.length ? Math.round(Math.max(0, Math.min(100, ...remaining))) : null };
  });

  const lastUpdatedLabel = computed(() => {
    const ts = lastFetchedMs();
    if (!ts) return loading() ? "Updating…" : "—";
    const diff = Math.max(0, nowMs() - ts);
    if (diff < 45_000) return "Just now";
    return formatRelativeTime(ts) || "Just now";
  });

  return (
    <Popover
      open={open()}
      onOpenChange={({ open: next }) => {
        props.onOpenChange(next);
        if (next) nowMs.set(Date.now());
      }}
      placement="bottom" align="end"
      offset={10}
      popupClass={glassPopupClass}
      popupStyle={{ ...glassStyle, width: Math.min(372, windowSize().width - 16) }}
      trigger={
        <Button accessibilityLabel="Usage & Limits" selected={open()}
          class="h-6 flex-row items-center gap-1 rounded-full px-2 hover:bg-[#ffffff10] selected:bg-[#ffffff18]">
          {provider().instance ? <ProviderIcon provider={provider().instance!.provider} size={13} /> : <Icon name="barChart" size={13} />}
          {() => {
            const n = provider().percent;
            return n == null ? null : (
              <Text class={`font-mono text-[11px] ${n <= 10 ? "text-[#fda4af]" : n <= 25 ? "text-[#fbbf24]" : "text-dev-foreground"}`}>{n}%</Text>
            );
          }}
        </Button>
      }
    >
      <View testID="usage-limits-popover">
        {/* Header */}
        <View class="flex-row items-center justify-between h-9 border-b border-[#2b2b32] bg-[#1a1a21] px-3">
          <View class="flex-row items-center gap-2">
            <Icon name="barChart" size={12} color="#a0a0ae" />
            <Text class="text-[12.5px] font-medium text-dev-foreground">Usage & Limits</Text>
          </View>
          <View class="flex-row items-center gap-1.5">
            <Text class="font-mono text-[10px] text-[#717180]">{lastUpdatedLabel()}</Text>
            <Button
              accessibilityLabel="Refresh usage and limits"
              disabled={loading()}
              onPress={refreshUsage}
              class="h-6 w-6 items-center justify-center rounded-md hover:bg-dev-hover disabled:opacity-45"
            >
              <Icon name="refresh" size={12} color="#8a8a98" />
            </Button>
          </View>
        </View>

        {/* Profiles */}
        <Scroll
          accessibilityLabel="Provider usage and limits"
          class="min-h-0 shrink"
          contentClass="gap-2 p-2"
          style={{ maxHeight: Math.min(492, windowSize().height - 150) }}
        >
          {() => {
            if (!props.profiles.length) {
              return (
                <Text class="px-2 py-3 text-[12px] text-[#8a8a98]">
                  Add a profile to monitor provider usage and rolling limits.
                </Text>
              );
            }
            const now = nowMs();
            return props.profiles.map((profile) => {
              const summary = summaries()[profile.profileId];
              const collapsed = !!collapsedProfiles()[profile.profileId];
              const isActive = profile.profileId === props.activeProfileId;
              const providerCount = profile.providerInstances.length;

              return (
                <View class="overflow-hidden rounded-[10px] border border-[#202025] bg-[#0c0c10]">
                  <Button
                    ref={(node) => {
                      if (node) profileRowRefs.set(profile.profileId, node);
                      else profileRowRefs.delete(profile.profileId);
                    }}
                    accessibilityLabel={`Toggle ${profile.name} profile usage`}
                    onPress={() => {
                      selectedProfileId.set(profile.profileId);
                      toggleProfile(profile.profileId);
                    }}
                    class="flex-row items-center justify-between h-8 px-2.5 hover:bg-[#18181e] focus:bg-[#ffffff14]"
                  >
                    <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
                      <Icon name={collapsed ? "right" : "chevron"} size={10} color="#696978" />
                      <WorkspaceBadge label={profile.name} />
                      {isActive && (
                        <Text class="font-mono text-[10px] text-[#828291]">Active</Text>
                      )}
                    </View>
                    <Text class="font-mono text-[10px] text-[#6e6e7c]">
                      {providerCount} {providerCount === 1 ? "provider" : "providers"}
                    </Text>
                  </Button>

                  {!collapsed && (
                    <View class="border-t border-[#1a1a20] px-2.5">
                      {summary?.error && (
                        <Text role="alert" class="px-3 py-2 text-[11px] text-[#f1a6ad]">
                          Could not load usage: {summary.error}
                        </Text>
                      )}
                      {!profile.providerInstances.length && (
                        <Text class="px-3 py-2.5 text-[11.5px] text-dev-subtle">
                          No provider instances configured.
                        </Text>
                      )}
                      {profile.providerInstances.map((instance) => {
                        const meta = providerMeta(instance.provider);
                        const entry = summary?.entries.find(
                          (item) => item.providerInstanceId === instance.providerInstanceId,
                        );
                        const usage = entry?.status === "observed" ? parseUsage(entry.summaryJson) : null;
                        const resets = bankedResetLabels(usage, now);
                        const activeWindows = (usage?.windows ?? []).filter((window) => {
                          if (window.durationMinutes !== 300 && window.durationMinutes !== 10080) return false;
                          if (window.usedPercent == null || !Number.isFinite(window.usedPercent)) return false;
                          return window.resetsAtMs == null || window.resetsAtMs > now;
                        });
                        const w5h = activeWindows.find((w) => !w.group && w.durationMinutes === 300);
                        const fiveHourResetClock =
                          w5h?.resetsAtMs && w5h.resetsAtMs > now
                            ? formatWindowResetClock(w5h.resetsAtMs)
                            : null;

                        return (
                          <View class="gap-1.5 border-b border-[#1a1a20] py-2">
                            <View class="flex-row items-center justify-between gap-2">
                              <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
                                <ProviderIcon provider={instance.provider} size={13} />
                                <Text class="min-w-0 flex-1 line-clamp-1 text-[12px] font-medium text-[#e3e3eb]">
                                  {instance.displayName || meta.label}
                                </Text>
                              </View>
                              <Text class="max-w-[46%] line-clamp-1 font-mono text-[10px] text-[#81818f]">
                                {usage?.plan || ""}
                              </Text>
                            </View>

                            {activeWindows.length > 0 ? (
                              <View class="gap-1.5">
                                {activeWindows.map((window, index) => {
                                  const isShort = window.durationMinutes === 300;
                                  const label = isShort ? "5h" : "7d";
                                  const showGroup = window.group && activeWindows[index - 1]?.group !== window.group;
                                  const remaining = Math.min(100, Math.max(0, 100 - (window.usedPercent ?? 0)));
                                  const isLow = remaining <= LOW_CAPACITY_THRESHOLD;
                                  const pctLabel = `${Math.round(remaining)}% left`;
                                  const resetText = isShort
                                    ? formatWindowCountdown(window.resetsAtMs, now)
                                    : formatWindowResetWeekday(window.resetsAtMs);
                                  return (
                                    <>
                                      {showGroup && (
                                        <Text class="text-[10.5px] text-[#a1a1ad]">{window.group}</Text>
                                      )}
                                      <View class="flex-row items-center gap-1.5">
                                        <Text class="w-[26px] shrink-0 font-mono text-[10.5px] text-dev-subtle">{label}</Text>
                                        <View class="h-[5px] min-w-0 flex-1 overflow-hidden rounded-full bg-[#1e1e23]">
                                          <View
                                            class={`h-full rounded-full ${isLow ? "bg-[#eba33a]" : "bg-[#68cfa2]"}`}
                                            style={{ width: `${remaining}%` }}
                                          />
                                        </View>
                                        <Text
                                          class={`shrink-0 font-mono text-[11px] ${
                                            isLow ? "font-medium text-[#ffc339]" : "text-[#e2e2ea]"
                                          }`}
                                        >
                                          {pctLabel}
                                        </Text>
                                        <View class="shrink-0 flex-row items-center justify-end gap-1">
                                          {isShort && resetText && (
                                            <Icon name="clock" size={9} color="#686877" />
                                          )}
                                          <Text class="font-mono text-[10px] text-[#717180]">
                                            {resetText ?? ""}
                                          </Text>
                                        </View>
                                      </View>
                                    </>
                                  );
                                })}
                              </View>
                            ) : resets ? null : (
                              <Text class="text-[10.5px] text-[#717180]">
                                {entry?.status === "unavailable"
                                  ? "Usage reporting unavailable."
                                  : !summary && loading()
                                    ? "Loading usage…"
                                    : "No usage observed yet."}
                              </Text>
                            )}

                            {resets && (
                              <View class="gap-1 pt-0.5">
                                <Text class="text-[11px] font-medium text-[#e3e3eb]">{resets.title}</Text>
                                {resets.details.map((detail) => (
                                  <Text class="text-[10.5px] text-[#a1a1ad]">{detail}</Text>
                                ))}
                              </View>
                            )}

                            {(activeWindows.length > 0 || resets) && (fiveHourResetClock || entry?.updatedAtMs) && (
                              <View class="flex-row items-center justify-between gap-2 pt-0.5">
                                <Text class="text-[10.5px] text-[#717180]">
                                  {entry?.updatedAtMs
                                    ? `Observed ${formatRelativeTime(entry.updatedAtMs) || "just now"}`
                                    : ""}
                                </Text>
                                {fiveHourResetClock && (
                                  <Text class="font-mono text-[10px] text-[#6e6e7c]">
                                    5h resets {fiveHourResetClock}
                                  </Text>
                                )}
                              </View>
                            )}
                          </View>
                        );
                      })}
                    </View>
                  )}
                </View>
              );
            });
          }}
        </Scroll>

        {/* Footer */}
        <View class="flex-row items-center justify-between h-[30px] border-t border-[#202025] bg-[#0d0d11] px-3">
          <Text class="min-w-0 line-clamp-1 text-[10.5px] text-[#717180]">Remaining capacity per rolling window</Text>
          <Button
            accessibilityLabel="Manage profiles"
            onPress={() => {
              props.onOpenChange(false);
              props.onManageProfiles();
            }}
            class="rounded px-1 py-0.5 hover:bg-[#1a253a]"
          >
            <Text class="text-[11px] font-medium text-[#69a5ff]">Manage profiles</Text>
          </Button>
        </View>
      </View>
    </Popover>
  );
}
