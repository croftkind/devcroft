import type { WorkspaceSettingsDraft } from "../workspaceSettingsDrafts";
import type { DataDirectoryInfoDto, ProfileDto, WorkspaceDto } from "devcroft/native";
import type { UsageStore } from "../usageStore";

export const globalSettingsSectionMeta = [
  { id: "Profiles & Providers", subtitle: "Profiles and provider accounts are shared across workspaces.", icon: "agents" },
  { id: "Appearance", subtitle: "Font size & conversation spacing", icon: "sliders" },
  { id: "Keybindings", subtitle: "Default & Neovim presets, terminal escape & shortcuts", icon: "command" },
  { id: "Data Directory", subtitle: "Workspaces, repos, checkouts & local DBs", icon: "folder" },
] as const;

export const workspaceSettingsSectionMeta = [
  { id: "General", subtitle: "Workspace details and session context", icon: "grid" },
  { id: "Repositories", subtitle: "Attached repositories and index", icon: "folder" },
  { id: "Storage & Cleanup", subtitle: "Checkout disk usage, bulk cleanup & auto-archive", icon: "archive" },
  { id: "PR Watch Rules", subtitle: "Auto-add & watch rules across repos", icon: "eye" },
] as const;

export const settingsSectionMeta = [
  ...globalSettingsSectionMeta,
  ...workspaceSettingsSectionMeta,
] as const;

export type SettingsSectionId = (typeof settingsSectionMeta)[number]["id"];

export const settingsSections = settingsSectionMeta.map(({ id }) => id);

export const cardClass = "gap-4 rounded-xl corner-squircle border border-border bg-card p-4";

export const inputClass = "min-h-9 rounded-(--radius) corner-squircle border border-input bg-dev-field px-3 text-(length:--text-ui) text-foreground placeholder:text-muted-foreground focus:border-ring";

export const monoInputClass = "min-h-9 rounded-(--radius) corner-squircle border border-input bg-dev-field px-3 font-mono text-xs text-foreground placeholder:text-muted-foreground focus:border-ring";

export const labelClass = "text-xs font-medium text-secondary-foreground";

export const secondaryBtnClass = "min-h-8 shrink-0 flex-row items-center justify-center gap-1.5 rounded-(--radius) corner-squircle border border-input bg-secondary px-3 text-secondary-foreground hover:bg-accent disabled:opacity-45";

export const primaryBtnClass = "min-h-8 shrink-0 flex-row items-center justify-center gap-1.5 rounded-(--radius) corner-squircle bg-primary px-3.5 text-primary-foreground hover:bg-primary/90 disabled:opacity-45";

export const dangerBtnClass = "min-h-8 shrink-0 flex-row items-center justify-center gap-1.5 rounded-(--radius) corner-squircle border border-destructive/50 bg-destructive/15 px-3 text-dev-negative hover:bg-destructive/25 disabled:opacity-45";

export type SettingsViewProps = {
  section: SettingsSectionId;
  draftFor: (id: string) => WorkspaceSettingsDraft;
  activeWorkspace?: WorkspaceDto["summary"];
  onSectionChange: (id: SettingsSectionId) => void;
  usage: UsageStore;
  dataDir: DataDirectoryInfoDto | null;
  profiles: ProfileDto[];
  workspace: WorkspaceDto | null;
  onDataDirChanged: (info: DataDirectoryInfoDto) => void;
  onProfilesChanged: () => Promise<void>;
  onWorkspaceChanged: (ws: WorkspaceDto) => void;
  onWorkspaceDeleted: (workspaceId: string) => Promise<void>;
  onAddPullRequest?: () => void;
};
