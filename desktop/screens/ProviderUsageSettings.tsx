import { View, effect, signal } from "nsh";
import { Text } from "./fontScale";
import { Button } from "nsh/base";
import { HostBridge, type ProfileDto, type ProviderUsageEntryDto } from "devcroft-next/native";
import { toolbarButtonClass } from "./workspaceUI";

type Usage = {
  plan?: string | null;
  windows?: { durationMinutes: number; usedPercent: number | null; resetsAtMs: number | null }[] | null;
  turn?: { inputTokens: number | null; outputTokens: number | null; totalTokens: number | null; costUsd: number | null } | null;
  context?: { usedTokens: number | null; capacityTokens: number } | null;
};

type ProfileUsage = { entries: ProviderUsageEntryDto[]; error?: string };

const detailClass = "text-[12px] text-[#b4b4bf]";
const subtleClass = "text-[11px] text-[#9292a0]";
const providerNames: Record<string, string> = {
  codex: "Codex", claude: "Claude", antigravity: "Antigravity", scripted: "Scripted",
};

function UsageDetails(props: { entry: ProviderUsageEntryDto }) {
  const usage: Usage = JSON.parse(props.entry.summaryJson);
  return (
    <>
      <Text class={detailClass}>{usage.plan ? `Plan · ${usage.plan}` : "Plan unavailable"}</Text>
      {usage.windows?.length ? usage.windows.map((window) => {
        const reset = window.resetsAtMs ? new Date(window.resetsAtMs) : undefined;
        const expired = !!reset && reset.getTime() <= Date.now();
        const label = window.durationMinutes === 300 ? "5-hour limit" : "7-day limit";
        const percent = window.usedPercent?.toLocaleString(undefined, { maximumFractionDigits: 1 });
        return (
          <View class="gap-1">
            <View class="flex-row flex-wrap items-center justify-between gap-x-3">
              <Text class={detailClass}>{label}</Text>
              <Text class={detailClass}>
                {expired ? "Awaiting an updated reading" : percent === undefined ? "Usage unavailable" : `${percent}% used`}
              </Text>
            </View>
            {!expired && window.usedPercent !== null && (
              <View class="h-1.5 overflow-hidden rounded bg-[#2a2a33]">
                <View class="h-full rounded bg-[#7fa8ed]" style={{ width: `${Math.min(100, Math.max(0, window.usedPercent))}%` }} />
              </View>
            )}
            {reset && <Text class={subtleClass}>{expired ? "Reported reset" : "Resets"} {reset.toLocaleString()}</Text>}
          </View>
        );
      }) : <Text class={subtleClass}>Subscription quota unavailable.</Text>}
      {usage.turn && (
        <View class="gap-1">
          <Text class={detailClass}>Last reported turn</Text>
          <View class="flex-row flex-wrap gap-x-3 gap-y-1">
            {usage.turn.inputTokens !== null && <Text class={subtleClass}>{usage.turn.inputTokens.toLocaleString()} input tokens</Text>}
            {usage.turn.outputTokens !== null && <Text class={subtleClass}>{usage.turn.outputTokens.toLocaleString()} output tokens</Text>}
            {usage.turn.totalTokens !== null && <Text class={subtleClass}>{usage.turn.totalTokens.toLocaleString()} total tokens</Text>}
            {usage.turn.costUsd !== null && <Text class={subtleClass}>${usage.turn.costUsd.toFixed(4)} reported cost (USD)</Text>}
          </View>
        </View>
      )}
      {usage.context && (
        <Text class={detailClass}>
          {usage.context.usedTokens === null
            ? `Context capacity · ${usage.context.capacityTokens.toLocaleString()} tokens`
            : `Context · ${usage.context.usedTokens.toLocaleString()} / ${usage.context.capacityTokens.toLocaleString()} tokens`}
        </Text>
      )}
      <Text class={subtleClass}>Last observed {new Date(props.entry.updatedAtMs).toLocaleString()}</Text>
    </>
  );
}

export function ProviderUsageSettings(props: { profiles: ProfileDto[] }) {
  const refresh = signal(0);
  const summaries = signal<Record<string, ProfileUsage>>({});
  const loading = signal(true);

  effect(() => {
    refresh();
    const profiles = props.profiles;
    let current = true;
    loading.set(true);
    void Promise.all(profiles.map(async ({ profileId }) => {
      try {
        return [profileId, { entries: await HostBridge.getUsageSummary(profileId) }] as const;
      } catch (error) {
        return [profileId, { entries: [], error: String(error) }] as const;
      }
    })).then((results) => {
      if (!current) return;
      summaries.set(Object.fromEntries(results));
      loading.set(false);
    });
    return () => { current = false; };
  });

  return (
    <View class="gap-4">
      <View class="flex-row items-center justify-end">
        <Button accessibilityLabel="Refresh provider usage" class={`${toolbarButtonClass} disabled:opacity-40`}
          disabled={loading()} onPress={() => refresh.update((value) => value + 1)}>
          <Text class="text-[11px] text-[#dedee7]">Refresh</Text>
        </Button>
      </View>
      {!props.profiles.length && <Text class={detailClass}>Add a profile to see provider usage.</Text>}
      {props.profiles.map((profile) => {
        const summary = () => summaries()[profile.profileId];
        return (
          <View class="gap-2.5">
            <Text class="text-[13px] font-semibold text-[#ececf2]">{profile.name}</Text>
            {summary()?.error && <Text role="alert" class="text-[12px] text-[#f1a6ad]">Could not load usage. {summary()?.error}</Text>}
            {!profile.providerInstances.length && <Text class={subtleClass}>No provider instances.</Text>}
            {profile.providerInstances.map((instance) => {
              const entry = () => summary()?.entries.find((item) => item.providerInstanceId === instance.providerInstanceId);
              return (
                <View class="gap-2.5 rounded-xl border border-[#292931] bg-[#111115] p-3.5">
                  <View class="flex-row flex-wrap items-center justify-between gap-x-3">
                    <Text class="text-[13px] font-semibold text-[#ececf2]">{instance.displayName}</Text>
                    <Text class={subtleClass}>{providerNames[instance.provider] ?? instance.provider}</Text>
                  </View>
                  {() => {
                    const usage = entry();
                    if (usage?.status === "observed") return <UsageDetails entry={usage} />;
                    const message = usage?.status === "unavailable"
                      ? "Usage reporting unavailable."
                      : !summary() && loading() ? "Loading usage…"
                      : summary()?.error ? "Usage unavailable." : "No usage observed yet.";
                    return <Text class={subtleClass}>{message}</Text>;
                  }}
                </View>
              );
            })}
          </View>
        );
      })}
    </View>
  );
}
