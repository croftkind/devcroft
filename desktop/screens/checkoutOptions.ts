import { computed, effect, signal, untracked } from "nsh";
import { WorkspaceHost, type SessionDto, type WorkspaceDto } from "devcroft-next/native";

export function checkoutOptions(workspace: () => WorkspaceDto | null, enabled: () => boolean) {
  const sessions = signal<SessionDto[]>([]);
  const fetching = signal(false);
  const failed = signal(false);
  effect(() => {
    if (!enabled()) {
      sessions.set([]);
      return;
    }

    const ws = workspace();
    if (!ws) return;
    let current = true;
    fetching.set(true);
    failed.set(false);
    const ready = ws.sessions.filter((s) => s.checkoutReadyCount && s.cleanupPhase === "active");
    // getSession also runs Git checks. Reuse unchanged sessions while the picker is open.
    const cached = new Map(untracked(() => sessions()).map((s) => [s.summary.sessionId, s]));
    void Promise.all(ready.map(async (s) => {
      const previous = cached.get(s.sessionId);
      if (previous?.summary.workspaceId === ws.summary.workspaceId && previous.summary.updatedAtMs === s.updatedAtMs) {
        return previous;
      }
      try {
        return await WorkspaceHost.getSession({ workspaceId: ws.summary.workspaceId, sessionId: s.sessionId });
      } catch {
        if (current) failed.set(true);
      }
    })).then((results) => {
      if (!current) return;
      sessions.set(results.filter((s): s is SessionDto => !!s));
      fetching.set(false);
    });
    return () => { current = false; };
  });
  const checkouts = computed(() => sessions().flatMap((session) =>
    session.summary.workspaceId === workspace()?.summary.workspaceId
      ? session.repos.filter((r) => r.checkoutPhase === "ready").map((r) => ({ ...r, session }))
      : []));
  return { checkouts, fetching, failed };
}
