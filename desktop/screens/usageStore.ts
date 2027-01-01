import { batch, computed, effect, lifecycle, signal } from "nsh";
import { HostBridge, type ProfileDto, type ProviderUsageEntryDto } from "devcroft/native";
import type { ThreadModelSelection } from "./workspaceModels";

const POLL_INTERVAL_MS = 60_000;

export type ProfileUsage = { entries: ProviderUsageEntryDto[]; error?: string };
export type UsageStore = ReturnType<typeof createUsageStore>;

export function createUsageStore(
  getProfiles: () => ProfileDto[],
  getActiveProfileId: () => string | undefined,
  selection: () => ThreadModelSelection | undefined,
) {
  const activeProfile = computed(() => {
    const profiles = getProfiles();
    const id = getActiveProfileId();
    return id ? profiles.find((profile) => profile.profileId === id) : profiles[0];
  });
  const activeId = computed(() => activeProfile()?.profileId);
  const activeInstance = computed(() => {
    const id = selection()?.providerInstanceId;
    return activeProfile()?.providerInstances.find((instance) => instance.providerInstanceId === id);
  });
  const refreshSeq = signal(0);
  const loading = signal(false);
  const lastFetchedMs = signal(0);
  const nowMs = signal(Date.now());
  const summaries = signal<Record<string, ProfileUsage>>({});
  const refreshUsage = () => {
    if (!loading()) refreshSeq.update((v) => v + 1);
  };

  // The sidebar, overflow menu and settings window share one store.
  const viewers = signal(0);
  const observe = () => {
    viewers.update(n => n + 1);
    return () => viewers.update(n => n - 1);
  };
  const detailsVisible = computed(() => viewers() > 0);
  let nextFullPollAt = 0;
  effect(() => {
    const watching = detailsVisible();
    // Closing the details view can reuse its last reading until the next poll.
    const delay = watching ? 0 : nextFullPollAt - Date.now();
    nextFullPollAt = 0;
    refreshSeq();
    if (lifecycle() !== "active") {
      loading.set(false);
      return;
    }
    const profiles = getProfiles();
    if (!profiles.length) {
      batch(() => {
        summaries.set({});
        loading.set(false);
        lastFetchedMs.set(0);
      });
      return;
    }
    // An empty provider ID requests all accounts in a single profile call.
    // Only the details popover and settings need other profiles as well.
    const targets = watching ? profiles : profiles.filter(profile => profile.profileId === activeId());
    if (!targets.length) {
      loading.set(false);
      return;
    }
    let active = true;
    let timer: ReturnType<typeof setTimeout> | undefined;

    const fetchUsage = async () => {
      loading.set(true);
      try {
        const results = await Promise.all(
          targets.map(async ({ profileId }) => {
            try {
              const entries = await HostBridge.getUsageSummary({ profileId, providerInstanceId: "", refreshCodex: true });
              return [profileId, { entries }] as const;
            } catch (error) {
              return [profileId, { entries: [], error: String(error) }] as const;
            }
          }),
        );
        if (!active) return;
        batch(() => {
          summaries.set(Object.fromEntries(results));
          const now = Date.now();
          if (watching) nextFullPollAt = now + POLL_INTERVAL_MS;
          lastFetchedMs.set(now);
          nowMs.set(now);
          loading.set(false);
        });
      } finally {
        if (active) {
          timer = setTimeout(() => void fetchUsage(), POLL_INTERVAL_MS);
        }
      }
    };

    if (delay > 0) {
      loading.set(false);
      timer = setTimeout(() => void fetchUsage(), delay);
    } else {
      void fetchUsage();
    }
    return () => {
      active = false;
      if (timer !== undefined) clearTimeout(timer);
    };
  });

  return { activeProfile, activeId, activeInstance, selection, observe, loading, summaries, lastFetchedMs, nowMs, refreshUsage };
}
