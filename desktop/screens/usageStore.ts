import { effect, signal } from "nsh";
import { HostBridge, type ProfileDto, type ProviderUsageEntryDto } from "devcroft-next/native";

export type ProfileUsage = { entries: ProviderUsageEntryDto[]; error?: string };
export type UsageStore = ReturnType<typeof createUsageStore>;

export function createUsageStore(getProfiles: () => ProfileDto[]) {
  const refreshSeq = signal(0);
  const loading = signal(false);
  const lastFetchedMs = signal(0);
  const nowMs = signal(Date.now());
  const summaries = signal<Record<string, ProfileUsage>>({});
  const refreshUsage = () => {
    if (!loading()) refreshSeq.update((v) => v + 1);
  };

  let hadProfiles = false;
  effect(() => {
    refreshSeq();
    const profiles = getProfiles();
    if (!profiles.length) {
      if (!hadProfiles) return;
      hadProfiles = false;
      summaries.set({});
      loading.set(false);
      lastFetchedMs.set(0);
      return;
    }
    hadProfiles = true;
    let active = true;
    let timer: ReturnType<typeof setTimeout> | undefined;

    const fetchAll = async () => {
      loading.set(true);
      try {
        const results = await Promise.all(
          profiles.map(async ({ profileId }) => {
            try {
              return [profileId, { entries: await HostBridge.getUsageSummary({ profileId, refreshCodex: true }) }] as const;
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
          timer = setTimeout(() => void fetchAll(), 60_000);
        }
      }
    };

    void fetchAll();
    return () => {
      active = false;
      if (timer !== undefined) clearTimeout(timer);
    };
  });

  return { loading, summaries, lastFetchedMs, nowMs, refreshUsage };
}
