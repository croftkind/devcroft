import { batch, computed, effect, lifecycle, signal } from "nsh";
import { HostBridge, type ProfileDto, type ProviderUsageEntryDto } from "devcroft/native";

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

  // Multiple toolbars can show the same store, as can the settings window.
  const viewers = signal(0);
  const observe = () => {
    viewers.update(n => n + 1);
    return () => viewers.update(n => n - 1);
  };
  const visible = computed(() => viewers() > 0);
  let lastProfiles: ProfileDto[] | undefined;
  effect(() => {
    const watching = visible();
    refreshSeq();
    if (lifecycle() !== "active") {
      loading.set(false);
      return;
    }
    const profiles = getProfiles();
    if (!profiles.length) {
      if (!lastProfiles) {
        loading.set(false);
        return;
      }
      lastProfiles = undefined;
      batch(() => {
        summaries.set({});
        loading.set(false);
        lastFetchedMs.set(0);
      });
      return;
    }
    // Fetch once for the toolbar badge. Only open usage views poll.
    if (!watching && profiles === lastProfiles) {
      loading.set(false);
      return;
    }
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
        lastProfiles = profiles;
        batch(() => {
          summaries.set(Object.fromEntries(results));
          const now = Date.now();
          lastFetchedMs.set(now);
          nowMs.set(now);
          loading.set(false);
        });
      } finally {
        if (active && watching) {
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

  return { observe, loading, summaries, lastFetchedMs, nowMs, refreshUsage };
}
