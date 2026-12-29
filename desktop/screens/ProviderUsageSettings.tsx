import { View } from "nsh";
import { Text } from "./fontScale";
import { Button } from "nsh/base";
import { type ProfileDto, type ProviderUsageEntryDto } from "devcroft/native";
import { bankedResetLabels, parseUsage, subscriptionQuota, turnUsageLabels } from "./providerUsage";
import { toolbarButtonClass } from "./workspaceUI";
import { ProviderIcon } from "./BrandIcons";

import type { UsageStore } from "./usageStore";

const detailClass = "text-[12px] text-[#b4b4bf]";
const subtleClass = "text-[11px] text-[#9292a0]";
const providerNames: Record<string, string> = {
  codex: "Codex", claude: "Claude", antigravity: "Antigravity", opencode: "OpenCode", scripted: "Scripted",
};

function UsageDetails(props: { provider: string; entry: ProviderUsageEntryDto }) {
  const usage = parseUsage(props.entry.summaryJson);
  const { windows } = subscriptionQuota(props.provider, usage);
  const resets = bankedResetLabels(usage, Date.now());
  return (
    <>
      <Text class={detailClass}>{usage.plan ? `Plan · ${usage.plan}` : "Plan unavailable"}</Text>
      {resets && (
        <View class="gap-1">
          <Text class={detailClass}>{resets.title}</Text>
          {resets.details.map((detail) => <Text class={subtleClass}>{detail}</Text>)}
        </View>
      )}
      {windows.length ? windows.map((window) => {
        const reset = window.resetsAtMs ? new Date(window.resetsAtMs) : undefined;
        const expired = !!reset && reset.getTime() <= Date.now();
        const label = window.durationMinutes === 300 ? "5-hour limit" : "7-day limit";
        const percent = window.usedPercent?.toLocaleString(undefined, { maximumFractionDigits: 1 });
        return (
          <View class="gap-1">
            <View class="flex-row flex-wrap items-center justify-between gap-x-3">
              <Text class={detailClass}>{window.group ? `${window.group} · ${label}` : label}</Text>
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
            {turnUsageLabels(usage.turn).map((label) => <Text class={subtleClass}>{label}</Text>)}
          </View>
        </View>
      )}
      {usage.context && (
        <Text class={detailClass}>
          {usage.context.usedTokens == null
            ? `Context capacity · ${usage.context.capacityTokens.toLocaleString()} tokens`
            : `Context · ${usage.context.usedTokens.toLocaleString()} / ${usage.context.capacityTokens.toLocaleString()} tokens`}
        </Text>
      )}
      <Text class={subtleClass}>Last observed {new Date(props.entry.updatedAtMs).toLocaleString()}</Text>
    </>
  );
}

export function ProviderUsageSettings(props: { profiles: ProfileDto[]; usage: UsageStore }) {
  const { summaries, loading, refreshUsage } = props.usage;
  return (
    <View class="gap-4">
      <View class="flex-row items-center justify-between">
        <Text class="text-sm font-semibold text-dev-body">Usage and limits</Text>
        <Button accessibilityLabel="Refresh provider usage" class={`${toolbarButtonClass} disabled:opacity-40`}
          disabled={loading()} onPress={refreshUsage}>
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
                    <View class="flex-row items-center gap-2">
                      <ProviderIcon provider={instance.provider} size={15} />
                      <Text class="text-[13px] font-semibold text-[#ececf2]">{instance.displayName}</Text>
                    </View>
                    <Text class={subtleClass}>{providerNames[instance.provider] ?? instance.provider}</Text>
                  </View>
                  {() => {
                    const usage = entry();
                    if (usage?.status === "observed") return <UsageDetails provider={instance.provider} entry={usage} />;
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
