import { Scroll, View, computed, effect, signal, windowSize } from "nsh";
import { Button, Popover } from "nsh/base";
import { HostBridge, type ProfileDto, type ProviderUsageEntryDto } from "devcroft-next/native";
import { Text } from "./fontScale";
import { formatRelativeTime } from "./hostUtils";
import {
  formatWindowCountdown,
  formatWindowResetClock,
  formatWindowResetWeekday,
  parseUsage,
} from "./providerUsage";
import { providerMeta } from "./workspaceModels";
import { Icon, IconButton, StatusDot, WorkspaceBadge, glassPopupClass, glassStyle, sidebarIconColor } from "./workspaceUI";

type ProfileUsage = { entries: ProviderUsageEntryDto[]; error?: string };

const REFRESH_INTERVAL_MS = 60_000;
const LOW_CAPACITY_THRESHOLD = 20;

export function UsageLimitsPopover(props: {
  aboveTrigger?: boolean;
  profiles: ProfileDto[];
  activeProfileId?: string;
  onManageProfiles: () => void;
}) {
  const open = signal(false);
  const refreshSeq = signal(0);
  const loading = signal(false);
  const lastFetchedMs = signal(0);
  const nowMs = signal(Date.now());
  const summaries = signal<Record<string, ProfileUsage>>({});
  const collapsedProfiles = signal<Record<string, boolean>>({});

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
              return [profileId, { entries: await HostBridge.getUsageSummary(profileId) }] as const;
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

  const hasLowCapacity = computed(() => {
    const now = nowMs();
    const all = summaries();
    for (const profile of props.profiles) {
      const entries = all[profile.profileId]?.entries ?? [];
      for (const entry of entries) {
        if (entry.status !== "observed") continue;
        const usage = parseUsage(entry.summaryJson);
        for (const win of usage.windows ?? []) {
          if (win.usedPercent == null || !Number.isFinite(win.usedPercent)) continue;
          if (win.resetsAtMs != null && win.resetsAtMs <= now) continue;
          const remaining = Math.min(100, Math.max(0, 100 - win.usedPercent));
          if (remaining <= LOW_CAPACITY_THRESHOLD) return true;
        }
      }
    }
    return false;
  });

  const lastUpdatedLabel = computed(() => {
    const ts = lastFetchedMs();
    if (!ts) return loading() ? "Updating…" : "—";
    const diff = Math.max(0, nowMs() - ts);
    if (diff < 45_000) return "Just now";
    return formatRelativeTime(ts) || "Just now";
  });

  const toggleProfile = (profileId: string) => {
    collapsedProfiles.update((prev) => ({ ...prev, [profileId]: !prev[profileId] }));
  };

  return (
    <Popover
      open={open()}
      onOpenChange={({ open: next }) => {
        open.set(next);
        if (next) nowMs.set(Date.now());
      }}
      placement={props.aboveTrigger ? "top" : "right"}
      align="end"
      offset={10}
      popupClass={glassPopupClass}
      popupStyle={{ ...glassStyle, width: Math.min(392, windowSize().width - 64) }}
      trigger={
        <IconButton
          label="Usage & Limits"
          icon="barChart"
          size={props.aboveTrigger ? 13 : 16}
          color={props.aboveTrigger ? sidebarIconColor : undefined}
          class={props.aboveTrigger ? "h-7 w-7" : undefined}
          selected={open()}
          badgeColor={hasLowCapacity() ? "#e59a38" : undefined}
        />
      }
    >
      <View testID="usage-limits-popover">
        {/* Header */}
        <View class="flex-row items-center justify-between gap-2 border-b border-[#24242d] px-3.5 py-2.5">
          <View class="flex-row items-center gap-2">
            <Icon name="barChart" size={14} color="#a0a0ae" />
            <Text class="text-[13px] font-semibold text-[#ededf2]">Usage & Limits</Text>
          </View>
          <View class="flex-row items-center gap-1.5">
            <Text class="font-mono text-[11px] text-[#7c7c8a]">{lastUpdatedLabel()}</Text>
            <Button
              accessibilityLabel="Refresh usage and limits"
              disabled={loading()}
              onPress={() => refreshSeq.update((v) => v + 1)}
              class="h-6 w-6 items-center justify-center rounded-md hover:bg-[#1e1e26] disabled:opacity-45"
            >
              <Icon name="refresh" size={12} color="#8a8a98" />
            </Button>
          </View>
        </View>

        {/* Profiles */}
        <Scroll
          accessibilityLabel="Provider usage and limits"
          class="min-h-0 shrink"
          contentClass="gap-2.5 p-2.5"
          style={{ maxHeight: Math.min(540, windowSize().height - 140) }}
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
                <View class="overflow-hidden rounded-xl border border-[#262630] bg-[#16161b]">
                  <Button
                    accessibilityLabel={`Toggle ${profile.name} profile usage`}
                    onPress={() => toggleProfile(profile.profileId)}
                    class="flex-row items-center justify-between gap-2 px-3 py-2 hover:bg-[#1c1c23]"
                  >
                    <View class="flex-row items-center gap-2">
                      <Icon name={collapsed ? "right" : "chevron"} size={11} color="#7c7c8a" />
                      <WorkspaceBadge label={profile.name} />
                      {isActive && (
                        <Text class="text-[11px] text-[#8a8a98]">Active</Text>
                      )}
                    </View>
                    <Text class="font-mono text-[11px] text-[#6e6e7c]">
                      {providerCount} {providerCount === 1 ? "provider" : "providers"}
                    </Text>
                  </Button>

                  {!collapsed && (
                    <View class="border-t border-[#22222b]">
                      {summary?.error && (
                        <Text role="alert" class="px-3 py-2 text-[11px] text-[#f1a6ad]">
                          Could not load usage: {summary.error}
                        </Text>
                      )}
                      {!profile.providerInstances.length && (
                        <Text class="px-3 py-2.5 text-[11.5px] text-[#7c7c8a]">
                          No provider instances configured.
                        </Text>
                      )}
                      {profile.providerInstances.map((instance, idx) => {
                        const meta = providerMeta(instance.provider);
                        const entry = summary?.entries.find(
                          (item) => item.providerInstanceId === instance.providerInstanceId,
                        );
                        const usage = entry?.status === "observed" ? parseUsage(entry.summaryJson) : null;
                        const w5h = usage?.windows?.find((w) => w.durationMinutes === 300);
                        const w7d = usage?.windows?.find((w) => w.durationMinutes === 10080);
                        const windows = [
                          w5h ? { key: "5h", label: "5h", window: w5h, isShort: true } : null,
                          w7d ? { key: "7d", label: "7d", window: w7d, isShort: false } : null,
                        ].filter((item): item is NonNullable<typeof item> => item !== null);
                        const activeWindows = windows.filter(({ window }) => {
                          if (window.usedPercent == null || !Number.isFinite(window.usedPercent)) return false;
                          if (window.resetsAtMs != null && window.resetsAtMs <= now) return false;
                          return true;
                        });
                        const fiveHourResetClock =
                          w5h?.resetsAtMs && w5h.resetsAtMs > now
                            ? formatWindowResetClock(w5h.resetsAtMs)
                            : null;

                        return (
                          <View class={`gap-2 px-3 py-2.5 ${idx > 0 ? "border-t border-[#22222b]" : ""}`}>
                            <View class="flex-row items-center justify-between gap-2">
                              <View class="min-w-0 flex-1 flex-row items-center gap-2">
                                <StatusDot color={meta.color} />
                                <Text class="min-w-0 flex-1 line-clamp-1 text-[12.5px] font-medium text-[#ececf2]">
                                  {instance.displayName || meta.label}
                                </Text>
                              </View>
                              <Text class="shrink-0 font-mono text-[11px] text-[#858594]">
                                {usage?.plan || meta.name}
                              </Text>
                            </View>

                            {activeWindows.length > 0 ? (
                              <View class="gap-1.5">
                                {activeWindows.map(({ label, window, isShort }) => {
                                  const remaining = Math.min(100, Math.max(0, 100 - (window.usedPercent ?? 0)));
                                  const isLow = remaining <= LOW_CAPACITY_THRESHOLD;
                                  const pctLabel = `${Math.round(remaining)}% left`;
                                  const resetText = isShort
                                    ? formatWindowCountdown(window.resetsAtMs, now)
                                    : formatWindowResetWeekday(window.resetsAtMs);
                                  return (
                                    <View class="flex-row items-center gap-2.5">
                                      <Text class="w-5 shrink-0 font-mono text-[11px] text-[#7c7c8a]">{label}</Text>
                                      <View class="h-1.5 min-w-0 flex-1 overflow-hidden rounded-full bg-[#24242e]">
                                        <View
                                          class={`h-full rounded-full ${isLow ? "bg-[#e59a38]" : "bg-[#44c797]"}`}
                                          style={{ width: `${remaining}%` }}
                                        />
                                      </View>
                                      <Text
                                        class={`w-[60px] shrink-0 text-right font-mono text-[11.5px] ${
                                          isLow ? "font-medium text-[#f0b649]" : "text-[#e2e2ea]"
                                        }`}
                                      >
                                        {pctLabel}
                                      </Text>
                                      <View class="w-[70px] shrink-0 flex-row items-center justify-end gap-1">
                                        {isShort && resetText && (
                                          <Icon name="clock" size={10} color="#7c7c8a" />
                                        )}
                                        <Text class="font-mono text-[11px] text-[#7c7c8a]">
                                          {resetText ?? ""}
                                        </Text>
                                      </View>
                                    </View>
                                  );
                                })}
                              </View>
                            ) : (
                              <Text class="text-[11px] text-[#6e6e7c]">
                                {entry?.status === "unavailable"
                                  ? "Usage reporting unavailable."
                                  : !summary && loading()
                                    ? "Loading usage…"
                                    : "No usage observed yet."}
                              </Text>
                            )}

                            {activeWindows.length > 0 && (fiveHourResetClock || entry?.updatedAtMs) && (
                              <View class="flex-row items-center justify-between gap-2 pt-0.5">
                                <Text class="text-[11px] text-[#6e6e7c]">
                                  {entry?.updatedAtMs
                                    ? `Observed ${formatRelativeTime(entry.updatedAtMs) || "just now"}`
                                    : ""}
                                </Text>
                                {fiveHourResetClock && (
                                  <Text class="font-mono text-[11px] text-[#6e6e7c]">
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
        <View class="flex-row items-center justify-between gap-2 border-t border-[#24242d] px-3.5 py-2.5">
          <Text class="text-[11px] text-[#7c7c8a]">Remaining capacity per rolling window</Text>
          <Button
            accessibilityLabel="Manage profiles"
            onPress={() => {
              open.set(false);
              props.onManageProfiles();
            }}
            class="rounded px-1 py-0.5 hover:bg-[#1a253a]"
          >
            <Text class="text-[11.5px] font-medium text-[#7aa2f7]">Manage profiles</Text>
          </Button>
        </View>
      </View>
    </Popover>
  );
}
