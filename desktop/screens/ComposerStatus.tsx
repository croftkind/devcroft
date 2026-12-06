import { View, computed, effect, signal } from "nsh";
import { HostBridge } from "devcroft-next/native";
import { Text } from "./fontScale";
import { formatCompactTokens, parseUsage, type ContextUsage, type ProviderUsage } from "./providerUsage";

const quotaWindows = [
  { durationMinutes: 300, label: "5h", name: "5-hour" },
  { durationMinutes: 10080, label: "7d", name: "Weekly" },
];
const refreshIntervalMs = 30_000;

export function ComposerStatus(props: {
  providerInstanceId: string;
  profileId: string;
  refreshKey: string;
  context?: ContextUsage | null;
}) {
  const reading = signal<{
    providerInstanceId: string;
    profileId: string;
    windows: ProviderUsage["windows"];
  } | null>(null);
  const currentTime = signal(Date.now());
  const limits = computed(() => {
    const snapshot = reading();
    if (!snapshot || snapshot.providerInstanceId !== props.providerInstanceId || snapshot.profileId !== props.profileId) return [];
    const now = currentTime();
    return quotaWindows.flatMap(({ durationMinutes, label, name }) => {
      const window = snapshot.windows?.find((item) => item.durationMinutes === durationMinutes);
      const usedPercent = window?.usedPercent;
      if (usedPercent == null || !Number.isFinite(usedPercent) ||
          (window?.resetsAtMs != null && window.resetsAtMs <= now)) return [];
      const remaining = Math.min(100, Math.max(0, 100 - usedPercent));
      const percent = remaining.toLocaleString(undefined, { maximumFractionDigits: 1 });
      return [{ label, name, remaining, percent }];
    });
  });

  effect(() => {
    const { profileId, providerInstanceId } = props;
    void props.refreshKey;
    if (!profileId || !providerInstanceId) return;
    let current = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const refresh = async () => {
      currentTime.set(Date.now());
      let delay = refreshIntervalMs;
      try {
        const entries = await HostBridge.getUsageSummary(profileId);
        if (!current) return;
        const entry = entries.find((item) => item.providerInstanceId === providerInstanceId);
        const usage = entry?.status === "observed" ? parseUsage(entry.summaryJson) : {};
        const now = Date.now();
        for (const { resetsAtMs } of usage.windows ?? []) {
          if (resetsAtMs != null && resetsAtMs > now) delay = Math.min(delay, resetsAtMs - now);
        }
        currentTime.set(now);
        reading.set({ profileId, providerInstanceId, windows: usage.windows });
      } catch {
        if (current) reading.set(null);
      } finally {
        if (current) timer = setTimeout(refresh, delay);
      }
    };
    void refresh();
    return () => {
      current = false;
      if (timer !== undefined) clearTimeout(timer);
    };
  });

  const contextStatus = computed(() => {
    const context = props.context;
    if (!context?.capacityTokens) return;
    const capacity = formatCompactTokens(context.capacityTokens);
    const exactCapacity = context.capacityTokens.toLocaleString();
    if (context.usedTokens == null) return {
      text: `Ctx: —/${capacity}`,
      label: `Context window ${exactCapacity} tokens`,
    };
    const used = formatCompactTokens(context.usedTokens);
    return {
      text: `Ctx: ${context.estimated ? "≈" : ""}${used}/${capacity}`,
      label: `Context ${context.estimated ? "approximately " : ""}${context.usedTokens.toLocaleString()} of ${exactCapacity} tokens`,
    };
  });

  return () => !!contextStatus() || limits().length > 0 ? (
    <View class="min-w-0 max-w-full flex-row flex-wrap items-center gap-x-2 gap-y-0.5">
      <If when={!!contextStatus()}>
        <Text accessibilityLabel={contextStatus()?.label} class="text-[10.5px] text-[#9292a0]">
          {contextStatus()?.text}
        </Text>
      </If>
      <If when={limits().length > 0}>
        <View testID="composer-quota" class="max-w-full flex-row flex-wrap gap-x-2 gap-y-0.5">
          <Each of={limits()} key={(limit) => limit.label}>
            {(limit) => (
              <Text
                accessibilityLabel={`${limit().name} limit, ${limit().percent}% left`}
                class={`text-[10.5px] ${limit().remaining === 0 ? "text-[#f0bd70]" : "text-[#9292a0]"}`}
              >
                {`${limit().label} ${limit().percent}%`}
              </Text>
            )}
          </Each>
        </View>
      </If>
    </View>
  ) : null;
}
