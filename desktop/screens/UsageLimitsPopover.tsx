import { Scroll, View, computed, effect, keymap, signal, windowSize, type ViewRef } from "nsh";
import { Button, Popover, Spinner, Tooltip } from "../ui";
import type { ProfileDto, ProviderUsageEntryDto } from "devcroft/native";
import { Text, scaleFont } from "./fontScale";
import { formatRelativeTime } from "./hostUtils";
import { registerShortcutScope, type StatusBarShortcut } from "./navigation/navigationStore";
import {
  bankedResetLabels,
  formatWindowCountdown,
  formatWindowResetWeekday,
  parseUsage,
  subscriptionQuota,
} from "./providerUsage";
import { providerMeta } from "./workspaceModels";
import { Icon } from "./workspaceUI";
import { ProviderIcon } from "./BrandIcons";
import type { UsageStore } from "./usageStore";

const LOW_CAPACITY_THRESHOLD = 20;
const CRITICAL_CAPACITY_THRESHOLD = 10;
const MAX_DOCK_BADGES = 3;

function usageTextClass(percent: number | null) {
  if (percent == null) return "text-dev-muted";
  if (percent <= CRITICAL_CAPACITY_THRESHOLD) return "text-dev-negative";
  if (percent <= LOW_CAPACITY_THRESHOLD) return "text-warning";
  return "text-dev-foreground";
}

function usageWindows(provider: string | undefined, entry: ProviderUsageEntryDto | undefined, now: number) {
  const usage = entry?.status === "observed" ? parseUsage(entry.summaryJson) : null;
  const quota = subscriptionQuota(provider, usage);
  const windows = quota.windows.filter((win) =>
    (win.durationMinutes === 300 || win.durationMinutes === 10080)
    && win.usedPercent != null && Number.isFinite(win.usedPercent)
    && (win.resetsAtMs == null || win.resetsAtMs > now));
  return { usage, windows, badgeDurationMinutes: quota.badgeDurationMinutes };
}

function badgeWindow({ windows, badgeDurationMinutes }: ReturnType<typeof usageWindows>, model: string) {
  const candidates = windows.filter((win) => win.durationMinutes === badgeDurationMinutes);
  const family = model.toLowerCase().match(/\b(gemini|claude|gpt)\b/)?.[1];
  const matching = family && candidates.find((win) => win.group?.toLowerCase().includes(family));
  return matching || candidates.find((win) => !win.group);
}

export function UsageLimitsPopover(props: {
  paneWidth: number;
  usage: UsageStore;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  profiles: ProfileDto[];
  onManageProfiles: () => void;
}) {
  const open = () => props.open;
  const { loading, summaries, lastFetchedMs, nowMs, refreshUsage, activeProfile, activeId, activeInstance, selection } = props.usage;
  const collapsedProfiles = signal<Record<string, boolean>>({});
  const selectedProfileId = signal("");
  const profileRowRefs = new Map<string, ViewRef>();

  const effectiveProfileId = computed(() => {
    const cur = selectedProfileId();
    if (cur && props.profiles.some((p) => p.profileId === cur)) return cur;
    return activeId() ?? "";
  });

  const isCollapsed = (id: string) => collapsedProfiles()[id] ?? (id !== activeId());
  const toggleProfile = (id: string) => {
    const collapsed = isCollapsed(id);
    collapsedProfiles.update((prev) => ({ ...prev, [id]: !collapsed }));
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
          if (id && !isCollapsed(id)) toggleProfile(id);
        },
        l: () => {
          const id = effectiveProfileId();
          if (id && isCollapsed(id)) toggleProfile(id);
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

  effect(() => open() ? props.usage.observe() : undefined);

  const badges = computed(() => {
    const profile = activeProfile();
    if (!profile) return [];
    const entries = summaries()[profile.profileId]?.entries ?? [];
    const current = selection();
    return profile.providerInstances.map(instance => {
      const entry = entries.find(item => item.providerInstanceId === instance.providerInstanceId);
      const model = current?.providerInstanceId === instance.providerInstanceId ? current.model : instance.defaultModel;
      const limits = usageWindows(instance.provider, entry, nowMs());
      const window = badgeWindow(limits, instance.provider === "antigravity" ? model : "");
      const percent = window ? Math.round(Math.max(0, Math.min(100, 100 - window.usedPercent!))) : null;
      const label = instance.displayName || providerMeta(instance.provider).label;
      const duration = window?.durationMinutes === 10080 ? "weekly" : "5 hours";
      const detail = percent == null ? "Quota unavailable" : `${percent}% remaining · ${duration}`;
      const hint = [label, window?.group, detail].filter(Boolean).join(" · ");
      return { instance, percent, hint, expires: window?.resetsAtMs };
    });
  });

  const minimal = () => props.paneWidth < scaleFont(280);
  const dockBadges = computed(() => {
    const all = badges();
    // Leave half the dock for navigation and keep the row stable as percentages change.
    const available = props.paneWidth / 2 - scaleFont(84); // "Remaining" and padding
    const badgeWidth = scaleFont(72); // icon, 100% and spacing
    if (all.length <= MAX_DOCK_BADGES && all.length * badgeWidth <= available) return all;
    const slots = Math.floor((available - scaleFont(32)) / badgeWidth);
    const limit = Math.min(MAX_DOCK_BADGES, Math.max(1, slots));
    const visible = all.slice(0, limit);
    const currentId = activeInstance()?.providerInstanceId;
    const active = all.find(badge => badge.instance.providerInstanceId === currentId);
    if (active && !visible.includes(active)) visible[limit - 1] = active;
    return visible;
  });

  // Each account's window can expire at a different time between polls.
  effect(() => {
    const next = Math.min(...badges().map(badge => badge.expires ?? Infinity));
    if (!Number.isFinite(next)) return;
    const timer = setTimeout(() => nowMs.set(Date.now()), Math.max(0, next - Date.now()));
    return () => clearTimeout(timer);
  });

  const lastUpdatedLabel = computed(() => {
    if (loading()) return "Updating…";
    const ts = lastFetchedMs();
    if (!ts) return "";
    return nowMs() - ts < 60_000 ? "Updated just now" : `Updated ${formatRelativeTime(ts)} ago`;
  });

  return (
    <Popover
      open={open()}
      onOpenChange={({ open: next }) => {
        props.onOpenChange(next);
        if (next) nowMs.set(Date.now());
      }}
      placement="top" align="end"
      offset={10}
      popupWidth={Math.min(380, windowSize().width - 16)}
      trigger={
        <Button variant="ghost" size="xs" accessibilityLabel="Usage & Limits" selected={open()}
          accessibilityHint={badges().map(badge => badge.hint).join(", ")}
          class="min-h-7 gap-2 rounded-lg px-1 py-0 hover:bg-dev-glass-hover selected:bg-dev-glass-selected active:bg-dev-glass-pressed">
          {!badges().length ? (
            minimal() ? <Icon name="barChart" size={14} /> : <Text class="text-xs text-dev-secondary">Usage &amp; Limits</Text>
          ) : (
            <>
              {!minimal() && (
                <Text class="shrink-0 text-xs text-dev-secondary"
                  tooltip={<Tooltip><Text class="text-xs text-foreground">Usage &amp; Limits {keymap.label("mod+shift+u")}</Text></Tooltip>}>Remaining</Text>
              )}
              <View class="flex-row items-center gap-3">
                {dockBadges().map(({ instance, percent, hint }) => (
                  <View testID={`usage-badge-${instance.providerInstanceId}`}
                    class="min-h-6 shrink-0 flex-row items-center gap-1"
                    tooltip={<Tooltip><Text class="text-xs text-foreground">{hint}</Text></Tooltip>}>
                    <ProviderIcon provider={instance.provider} size={16} />
                    <Text class={`tabular-nums text-(length:--text-ui) font-semibold ${usageTextClass(percent)}`}>
                      {percent == null ? "—" : `${percent}%`}
                    </Text>
                  </View>
                ))}
                {!minimal() && dockBadges().length < badges().length && (
                  <Text class="text-xs font-medium text-dev-secondary">+{badges().length - dockBadges().length}</Text>
                )}
              </View>
            </>
          )}
        </Button>
      }
    >
      <View testID="usage-limits-popover">
        <View class="min-h-9 flex-row items-center gap-2 px-2">
          <Text class="flex-1 text-(length:--text-ui) font-semibold text-foreground">Usage & Limits</Text>
          <Text class="text-xs text-muted-foreground">Remaining</Text>
          <Button variant="ghost" size="xs" class="w-6 px-0"
            accessibilityLabel="Refresh usage and limits"
            tooltip={<Tooltip><Text class="text-xs text-foreground">Refresh usage</Text></Tooltip>}
            disabled={loading()} onPress={refreshUsage}>
            {loading() ? <Spinner size={13} label="Refreshing usage and limits" /> : <Icon name="refresh" size={13} />}
          </Button>
        </View>

        <Scroll
          accessibilityLabel="Provider usage and limits"
          class="min-h-0 shrink"
          contentClass="gap-1"
          style={{ maxHeight: Math.min(560, windowSize().height - 150) }}
        >
          {() => {
            if (!props.profiles.length) {
              return (
                <Text class="px-2 py-3 text-xs text-muted-foreground">
                  Add a profile to monitor provider usage and rolling limits.
                </Text>
              );
            }
            const now = nowMs();
            return props.profiles.map((profile) => {
              const summary = summaries()[profile.profileId];
              const collapsed = isCollapsed(profile.profileId);
              const isActive = profile.profileId === activeId();
              const currentId = isActive ? activeInstance()?.providerInstanceId : undefined;
              const instances = [...profile.providerInstances].sort((a, b) =>
                Number(b.providerInstanceId === currentId) - Number(a.providerInstanceId === currentId));

              return (
                <View>
                  <Button variant="ghost" size="xs"
                    ref={(node) => {
                      if (node) profileRowRefs.set(profile.profileId, node);
                      else profileRowRefs.delete(profile.profileId);
                    }}
                    accessibilityLabel={`Toggle ${profile.name} profile usage`}
                    onPress={() => {
                      selectedProfileId.set(profile.profileId);
                      toggleProfile(profile.profileId);
                    }}
                    class="min-h-8 justify-between rounded-lg hover:bg-dev-glass-hover focus-visible:bg-dev-glass-focus"
                  >
                    <View class="min-w-0 flex-1 flex-row items-center gap-2">
                      <Icon name={collapsed ? "right" : "chevron"} size={10} />
                      <Text class="shrink line-clamp-1 text-xs font-semibold text-foreground">{profile.name}</Text>
                    </View>
                    <Text class="text-xs text-muted-foreground">
                      {isActive ? "Active" : `${instances.length} ${instances.length === 1 ? "provider" : "providers"}`}
                    </Text>
                  </Button>

                  {!collapsed && (
                    <View class="pl-6 pr-2">
                      {summary?.error && (
                        <Text role="alert" class="px-3 py-2 text-xs text-dev-negative">
                          Could not load usage: {summary.error}
                        </Text>
                      )}
                      {!profile.providerInstances.length && (
                        <Text class="px-3 py-2.5 text-xs text-dev-subtle">
                          No provider instances configured.
                        </Text>
                      )}
                      {instances.map((instance, index) => {
                        const meta = providerMeta(instance.provider);
                        const entry = summary?.entries.find(
                          (item) => item.providerInstanceId === instance.providerInstanceId,
                        );
                        const current = instance.providerInstanceId === currentId;
                        const { usage, windows: activeWindows } = usageWindows(instance.provider, entry, now);
                        const resets = bankedResetLabels(usage, now);
                        const status = entry?.status === "unavailable" ? "Usage unavailable"
                          : !entry && loading() ? "Loading…" : "No usage yet";

                        return (
                          <View class={`gap-2 py-2 ${index ? "border-t border-dev-divider" : ""}`}>
                            <View class="flex-row items-center justify-between gap-2">
                              <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
                                <ProviderIcon provider={instance.provider} size={13} />
                                <Text class="min-w-0 shrink line-clamp-1 text-xs font-semibold text-foreground">
                                  {instance.displayName || meta.label}
                                </Text>
                                {current && <Text class="shrink-0 text-(length:--text-meta) text-muted-foreground">Current</Text>}
                              </View>
                              <Text class="max-w-[46%] line-clamp-1 text-xs text-muted-foreground">
                                {activeWindows.length || resets ? usage?.plan : status}
                              </Text>
                            </View>

                            {activeWindows.length > 0 ? (
                              <View class="gap-1.5">
                                {activeWindows.map((window, index) => {
                                  const isShort = window.durationMinutes === 300;
                                  const label = isShort ? "5 hours" : "Weekly";
                                  const showGroup = window.group && activeWindows[index - 1]?.group !== window.group;
                                  const remaining = Math.min(100, Math.max(0, 100 - (window.usedPercent ?? 0)));
                                  const isLow = remaining <= LOW_CAPACITY_THRESHOLD;
                                  const critical = remaining <= CRITICAL_CAPACITY_THRESHOLD;
                                  const resetText = isShort
                                    ? formatWindowCountdown(window.resetsAtMs, now)
                                    : formatWindowResetWeekday(window.resetsAtMs);
                                  return (
                                    <>
                                      {showGroup && (
                                        <Text class="text-xs font-medium text-muted-foreground">{window.group}</Text>
                                      )}
                                      <View class="flex-row items-center gap-2"
                                        tooltip={resetText && window.resetsAtMs ? (
                                          <Tooltip><Text class="text-xs text-foreground">Resets {new Date(window.resetsAtMs).toLocaleString()}</Text></Tooltip>
                                        ) : undefined}>
                                        <Text class="shrink-0 text-xs text-muted-foreground" style={{ width: scaleFont(44) }}>{label}</Text>
                                        <View class="h-[5px] min-w-0 flex-1 overflow-hidden rounded-full bg-dev-divider">
                                          <View class={`h-full rounded-full ${critical ? "bg-destructive" : isLow ? "bg-warning" : "bg-ring"}`}
                                            style={{ width: `${remaining}%` }} />
                                        </View>
                                        <Text style={{ width: scaleFont(36) }}
                                          class={`shrink-0 text-right tabular-nums text-(length:--text-meta) font-medium ${critical ? "text-dev-negative" : isLow ? "text-warning" : "text-foreground"}`}>
                                          {Math.round(remaining)}%
                                        </Text>
                                        <Text class="shrink-0 text-right tabular-nums text-(length:--text-meta) text-muted-foreground" style={{ width: scaleFont(68) }}>
                                          {resetText ?? "—"}
                                        </Text>
                                      </View>
                                    </>
                                  );
                                })}
                              </View>
                            ) : null}

                            {resets && (
                              <View class="flex-row items-center gap-1.5">
                                <Icon name="refresh" size={10} />
                                <Text class="text-xs font-medium text-foreground">{resets.title}</Text>
                                <View class="min-w-0 flex-1 items-end gap-1">
                                  {resets.details.map((detail) => (
                                    <Text class="tabular-nums text-(length:--text-meta) text-muted-foreground">{detail}</Text>
                                  ))}
                                </View>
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

        <View class="flex-row items-center justify-between min-h-9 border-t border-dev-divider pl-2 pt-1">
          <Text class="min-w-0 shrink line-clamp-1 text-xs text-muted-foreground">{lastUpdatedLabel()}</Text>
          <Button variant="ghost" size="xs"
            accessibilityLabel="Manage profiles"
            onPress={() => {
              props.onOpenChange(false);
              props.onManageProfiles();
            }}
          >
            <Text class="text-xs font-medium text-ring">Manage Profiles…</Text>
          </Button>
        </View>
      </View>
    </Popover>
  );
}
