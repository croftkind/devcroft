import { View, effect, signal } from "nsh";
import { Text } from "./fontScale";
import { Button } from "nsh/base";
import { HostBridge, type ProfileDto, type ProviderUsageEntryDto } from "devcroft-next/native";
import { bankedResetLabels, parseUsage, turnUsageLabels } from "./providerUsage";
import { modelsForInstance, providerMeta } from "./workspaceModels";
import { Icon, WorkspaceBadge, toolbarButtonClass } from "./workspaceUI";
import { ProviderIcon } from "./BrandIcons";

type ProfileUsage = { entries: ProviderUsageEntryDto[]; error?: string };

const detailClass = "text-[12px] text-[#b4b4bf]";
const subtleClass = "text-[11px] text-[#9292a0]";
const providerNames: Record<string, string> = {
  codex: "Codex", claude: "Claude", antigravity: "Antigravity", scripted: "Scripted",
};

function UsageDetails(props: { entry: ProviderUsageEntryDto }) {
  const usage = parseUsage(props.entry.summaryJson);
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
      {usage.windows?.length ? usage.windows.map((window) => {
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

function ProfileCard(props: {
  profile: ProfileDto;
  summary?: ProfileUsage;
  onEdit: () => void;
}) {
  const profile = props.profile;
  const instances = profile.providerInstances;
  const identity = [profile.gitAuthorName, profile.gitAuthorEmail].filter(Boolean).join(" · ");
  const accent = profile.name.toLowerCase().includes("work") ? "#72a6f4" : "#a38af4";
  return (
    <View style={{ flexBasis: 295, flexGrow: 1, flexShrink: 1 }} class="min-w-0 gap-3 rounded-[10px] border border-dev-divider bg-[#131317] p-3.5">
      <Button accessibilityLabel={`Edit ${profile.name} profile`} onPress={props.onEdit}
        class="flex-row items-center justify-between gap-2 rounded hover:bg-[#202026]">
        <Text class="min-w-0 flex-1 line-clamp-1 text-[13px] font-semibold text-[#f2f2f5]">{profile.name} Profile</Text>
        <WorkspaceBadge label={profile.name} compact />
        <Icon name="right" size={11} color="#80808c" />
      </Button>
      <Text class="text-[12px] leading-[18px] text-[#9999a7]">
        {identity || instances.map((instance) => instance.displayName || providerMeta(instance.provider).label).join(", ") || "No accounts configured."}
      </Text>
      <View class="gap-1.5 border-t border-[#232327] pt-2">
        <View class="flex-row items-center justify-between">
          <Text class="text-[11px] font-medium text-[#b5b5c1]">Configured providers</Text>
          <Text class="font-mono text-[10px] text-[#858591]">{instances.length} {instances.length === 1 ? "account" : "accounts"}</Text>
        </View>
        <View class="gap-1">
          {instances.map((instance) => {
            const meta = providerMeta(instance.provider);
            const count = modelsForInstance(instance).length;
            return (
              <View class="h-8 flex-row items-center gap-1.5 rounded-md border border-[#202024] bg-[#0d0d11] px-2">
                <ProviderIcon provider={instance.provider} size={13} />
                <Text class="min-w-0 line-clamp-1 shrink text-[12px] text-[#e3e3ea]">{instance.displayName || meta.label}</Text>
                <Text class="font-mono text-[10px] text-[#777785]">{count} {count === 1 ? "model" : "models"}</Text>
                <View class="flex-1" />
                <Icon name="check" size={13} color="#61cd99" />
              </View>
            );
          })}
        </View>
      </View>
      {() => {
        const summary = props.summary;
        if (!instances.length) return null;
        if (!summary) return <Text class={subtleClass}>Loading usage…</Text>;
        if (summary.error) return <Text role="alert" class="text-[11px] text-[#f1a6ad]">{summary.error}</Text>;
        const now = Date.now();
        const meters = instances.flatMap((instance) => {
          const entry = summary.entries.find((item) => item.providerInstanceId === instance.providerInstanceId);
          if (entry?.status !== "observed") return [];
          const usage = parseUsage(entry.summaryJson);
          const windows = usage.windows?.filter((w) => Number.isFinite(w.usedPercent) && (w.resetsAtMs == null || w.resetsAtMs > now));
          const win = windows?.find((w) => w.durationMinutes === 300) ?? windows?.find((w) => w.durationMinutes === 10080);
          if (win?.usedPercent == null) return [];
          const percent = Math.min(100, Math.max(0, win.usedPercent));
          const name = instance.displayName || providerMeta(instance.provider).label;
          return [{ name: win.group ? `${name} · ${win.group}` : name, percent, duration: win.durationMinutes === 300 ? "5h" : "7d" }];
        });
        return (
          <View class="gap-2 border-t border-[#232327] pt-2.5">
            {!meters.length && <Text class={subtleClass}>No current usage readings.</Text>}
            {meters.map(({ name, percent, duration }, index) => (
              <View class="gap-1">
                <View class="flex-row items-center justify-between gap-2">
                  <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#9696a5]">{name} ({duration})</Text>
                  <Text class="font-mono text-[11px] text-[#efeff2]">{Math.round(percent)}% used</Text>
                </View>
                <View class="h-[5px] overflow-hidden rounded-full bg-dev-conversation">
                  <View class="h-full rounded-full" style={{ width: `${percent}%`, backgroundColor: index === 0 ? accent : "#69cf9e" }} />
                </View>
              </View>
            ))}
          </View>
        );
      }}
    </View>
  );
}

export function ProviderUsageSettings(props: { profiles: ProfileDto[]; onEditProfile?: (id: string) => void }) {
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
        return [profileId, { entries: await HostBridge.getUsageSummary(profileId, true) }] as const;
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

  const edit = props.onEditProfile;
  if (edit) return (
    <View class="gap-3.5">
      <Text class="text-[12px] leading-[18px] text-[#9696a5]">
        Profiles keep provider credentials separate. Workspaces inherit their profile’s AGENTS.md instructions and skills.
      </Text>
      <View class="flex-row flex-wrap gap-2.5">
        {props.profiles.map((profile) => (
          <ProfileCard profile={profile} summary={summaries()[profile.profileId]} onEdit={() => edit(profile.profileId)} />
        ))}
        {!props.profiles.length && (
          <Button class={toolbarButtonClass} onPress={() => edit("__new__")}>
            <Text class={detailClass}>New Profile</Text>
          </Button>
        )}
      </View>
    </View>
  );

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
                    <View class="flex-row items-center gap-2">
                      <ProviderIcon provider={instance.provider} size={15} />
                      <Text class="text-[13px] font-semibold text-[#ececf2]">{instance.displayName}</Text>
                    </View>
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
