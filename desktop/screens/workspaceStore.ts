import { signal } from "nsh";
import { type ConnectionDto, type DataDirectoryInfoDto, type ProfileDto, type WorkspaceDto, type WorkspaceSummaryDto } from "devcroft-next/native";
import { createUsageStore } from "./usageStore";
import { type ProviderLoginTarget } from "./ProviderLoginDialog";

export function createWorkspaceStore() {
  // --- Host connection & global metadata ---
  const connection = signal<ConnectionDto | null>(null);
  const hostReady = signal(false);
  const connectionError = signal("");
  const connecting = signal(true);
  const hostUpdateDismissed = signal(false);
  const hostRestartPending = signal(false);
  const dataDir = signal<DataDirectoryInfoDto | null>(null);
  const profiles = signal<ProfileDto[]>([]);
  const usage = createUsageStore(profiles);
  const workspaces = signal<WorkspaceSummaryDto[]>([]);
  const providerLogin = signal<ProviderLoginTarget | null>(null);
  const activeWorkspace = signal<WorkspaceDto | null>(null);

  return { connection, hostReady, connectionError, connecting, hostUpdateDismissed, hostRestartPending, dataDir, profiles, usage, workspaces, providerLogin, activeWorkspace };
}
