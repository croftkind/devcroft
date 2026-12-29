import { Tab, Tabs } from "../ui";
import type { WorkspaceSettingsDraft } from "./workspaceSettingsDrafts";
import { WorkspaceGeneralSettings } from "./WorkspaceGeneralSettings";
import { WorkspaceRepositories } from "./WorkspaceRepositories";
import { type EditableMcpServer, makeEditableMcpServer, parseMcpServersJson, serializeMcpServersJson, type EditableInstance, type GitHubConfigMode, githubConfigOptions, githubConfigMode, makeInstance } from "./profileSetup";
import { AppearanceSettings } from "./AppearanceSettings";
import { DataDirectorySettings } from "./DataDirectorySettings";
import { compactConversation, toggleCompactConversation } from "./conversationAppearance";
import { Scroll, View, batch, computed, effect, resource, signal, type ScrollRef, type Signal, type ViewRef } from "nsh";
import { paneBorderStyle, registerPane } from "./navigation/paneRegistry";
import { setActivePane } from "./navigation/navigationStore";
import {
  FONT_SCALE_PRESETS,
  Input,
  Text,
  appFontPreset,
  appFontSize,
  canDecreaseFontScale,
  canIncreaseFontScale,
  resetAppFontScale,
  setAppFontPreset,
  stepAppFontScale,
} from "./fontScale";
import {
  EXTERNAL_EDITOR_PRESETS,
  externalEditorCustomTarget,
  externalEditorPreset,
  setExternalEditorCustomTarget,
  setExternalEditorPreset,
} from "./editorPreference";
import { Button, Select } from "nsh/base";
import { Application } from "nsh/desktop";
import { HostBridge, type DataDirectoryInfoDto, type ProfileDto, type ProviderInstanceInputDto, type WorkspaceDto } from "devcroft/native";
import { pickFolder } from "./fileDialogs";
import { workspaceAccentColor, workspaceInitials } from "./hostUtils";
import { ProviderLoginDialog, type ProviderLoginTarget } from "./ProviderLoginDialog";
import {
  approvalPolicyOptionsForProvider,
  availabilityBadge,
  defaultNetworkAccessForProvider,
  defaultProviderConfig,
  ensureModelsLoadedForConfig,
  findModelOption,
  formatEffortLabel,
  formatMcpArgsText,
  getCachedModelsForConfig,
  modelsForConfig,
  modelsForProviderKind,
  parseMcpArgsText,
  parseProviderConfigJson,
  providerKindIds,
  providerMeta,
  providerRequiresNetworkAccess,
  providers,
  serializeProviderConfigJson,
  type ApprovalPolicyId,
  type ProviderKindId,
} from "./workspaceModels";
import { Icon, IconButton, StatusDot, WorkspaceMark, toolbarButtonClass, workspaceSurfaceClass } from "./workspaceUI";
import { EditorIcon, ProviderIcon } from "./BrandIcons";

import { PrWatchRulesSettings } from "./PrWatchRulesSettings";
import { ProviderUsageSettings } from "./ProviderUsageSettings";
import { WorkspaceStorageSettings } from "./WorkspaceStorageSettings";
import { KeybindingsSettings } from "./navigation/KeybindingsSettings";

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

const cardClass = "gap-4 rounded-xl corner-squircle border border-border bg-card p-4";
const inputClass = "min-h-9 rounded-(--radius) corner-squircle border border-input bg-dev-field px-3 text-[12.5px] text-foreground placeholder:text-muted-foreground focus:border-ring";
const monoInputClass = "min-h-9 rounded-(--radius) corner-squircle border border-input bg-dev-field px-3 font-mono text-xs text-foreground placeholder:text-muted-foreground focus:border-ring";
const labelClass = "text-[11.5px] font-medium text-secondary-foreground";
const secondaryBtnClass = "min-h-8 shrink-0 flex-row items-center justify-center gap-1.5 rounded-(--radius) corner-squircle border border-input bg-secondary px-3 text-secondary-foreground hover:bg-accent disabled:opacity-45";
const primaryBtnClass = "min-h-8 shrink-0 flex-row items-center justify-center gap-1.5 rounded-(--radius) corner-squircle bg-primary px-3.5 text-primary-foreground hover:bg-primary/90 disabled:opacity-45";
const dangerBtnClass = "min-h-8 shrink-0 flex-row items-center justify-center gap-1.5 rounded-(--radius) corner-squircle border border-destructive/50 bg-destructive/15 px-3 text-destructive hover:bg-destructive/25 disabled:opacity-45";

export function SettingsView(props: {
  section: SettingsSectionId;
  draftFor: (id: string) => WorkspaceSettingsDraft;
  activeWorkspace?: WorkspaceDto["summary"];
  onSectionChange: (id: SettingsSectionId) => void;
  usage: import("./usageStore").UsageStore;
  dataDir: DataDirectoryInfoDto | null;
  profiles: ProfileDto[];
  workspace: WorkspaceDto | null;
  onDataDirChanged: (info: DataDirectoryInfoDto) => void;
  onProfilesChanged: () => Promise<void>;
  onWorkspaceChanged: (ws: WorkspaceDto) => void;
  onWorkspaceDeleted: (workspaceId: string) => Promise<void>;
  onAddPullRequest?: () => void;
}) {
  // --- Profile editor state ---
  const profileGroups = ["Accounts & models", "Instructions", "MCP", "Usage"] as const;
  const profileGroup = signal<(typeof profileGroups)[number]>("Accounts & models");
  const selectedProfileId = signal<string | "__new__">(props.profiles[0]?.profileId ?? "__new__");
  const profileName = signal("");
  const ghConfigDir = signal("");
  const githubMode = signal<GitHubConfigMode>("default");
  const gitAdvanced = signal(false);
  const githubStatusVersion = signal(0);
  const gitAuthorName = signal("");
  const gitAuthorEmail = signal("");
  const sshCommand = signal("");
  const githubHost = signal("");
  const gitSigningFormat = signal("");
  const gitSigningKey = signal("");
  const skillsDir = signal("");
  const instructionsMd = signal("");
  const mcpServers = signal<EditableMcpServer[]>([]);
  const instances = signal<EditableInstance[]>([makeInstance("codex")]);
  const profilePending = signal(false);
  const providerLogin = signal<ProviderLoginTarget | { profileId: string; github: true } | null>(null);
  const profileError = signal("");
  const profileSuccess = signal("");

  const loadProfileForm = (id: string | "__new__") => {
    profileError.set("");
    profileSuccess.set("");
    if (id === "__new__") {
      batch(() => {
        selectedProfileId.set("__new__");
        profileName.set("");
        ghConfigDir.set("");
        githubMode.set("default");
        gitAdvanced.set(false);
        gitAuthorName.set("");
        gitAuthorEmail.set("");
        sshCommand.set("");
        githubHost.set("");
        gitSigningFormat.set("");
        gitSigningKey.set("");
        skillsDir.set("");
        instructionsMd.set("");
        mcpServers.set([]);
        instances.set([makeInstance("codex")]);
      });
      return;
    }
    const found = props.profiles.find((p) => p.profileId === id);
    if (!found) return;
    batch(() => {
      selectedProfileId.set(found.profileId);
      profileName.set(found.name);
      ghConfigDir.set(found.ghConfigDir);
      githubMode.set(githubConfigMode(found));
      gitAdvanced.set(false);
      gitAuthorName.set(found.gitAuthorName);
      gitAuthorEmail.set(found.gitAuthorEmail);
      sshCommand.set(found.sshCommand);
      githubHost.set(found.githubHost ?? "");
      gitSigningFormat.set(found.gitSigningFormat ?? "");
      gitSigningKey.set(found.gitSigningKey ?? "");
      skillsDir.set(found.skillsDir);
      instructionsMd.set(found.instructionsMd);
      mcpServers.set(parseMcpServersJson(found.mcpServersJson));
      instances.set(
        found.providerInstances.length > 0
          ? found.providerInstances.map((inst) => {
              const kind = (inst.provider in providers ? inst.provider : "codex") as ProviderKindId;
              const parsedCfg = parseProviderConfigJson(kind, inst.configJson);
              return {
                providerInstanceId: inst.providerInstanceId,
                provider: kind,
                displayName: inst.displayName,
                defaultModel: inst.defaultModel,
                defaultEffort: inst.defaultEffort,
                approvalPolicy: parsedCfg.approvalPolicy,
                networkAccess: parsedCfg.networkAccess,
                extraConfig: parsedCfg.extraConfig,
              };
            })
          : [makeInstance("codex")],
      );
    });
  };

  const profileCount = computed(() => props.profiles.map((p) => `${p.profileId}:${p.updatedAtMs}`).join(","));
  effect(() => {
    profileCount();
    const current = selectedProfileId();
    if (current !== "__new__") {
      const exists = props.profiles.some((p) => p.profileId === current);
      if (exists) loadProfileForm(current);
      else if (props.profiles[0]) loadProfileForm(props.profiles[0].profileId);
      else loadProfileForm("__new__");
    }
  });

  const savedGitHubConfig = computed(() => {
    const saved = props.profiles.find((profile) => profile.profileId === selectedProfileId());
    return saved && githubConfigMode(saved) === githubMode()
      && (githubMode() !== "custom" || ghConfigDir().trim() === saved.ghConfigDir);
  });

  const githubAccountResource = resource(
    () => {
      githubStatusVersion();
      const profileId = selectedProfileId();
      if (props.section !== "Profiles & Providers" || !savedGitHubConfig()) return false as const;
      return profileId;
    },
    (profileId) => HostBridge.getGitHubAccount(profileId),
  );
  const githubStatus = () => {
    if (props.section !== "Profiles & Providers" || !savedGitHubConfig()) return "";
    if (githubAccountResource.loading()) return "Checking GitHub sign-in…";
    const err = githubAccountResource.error();
    if (err) return String(err);
    const login = githubAccountResource();
    return login ? `Signed in as ${login}` : "Sign-in required";
  };

  const updateInstance = (index: number, patch: Partial<EditableInstance>) => {
    instances.update((list) => list.map((item, i) => (i === index ? { ...item, ...patch } : item)));
  };

  const browseProfileDir = async (title: string, current: string, onPicked: (dir: string) => void) => {
    try {
      const picked = await pickFolder(title, current);
      if (picked) onPicked(picked);
    } catch (err) {
      profileError.set(err instanceof Error ? err.message : String(err));
    }
  };

  effect(() => {
    if (props.section !== "Profiles & Providers") return;
    for (const inst of instances()) {
      if (!inst.providerInstanceId) continue;
      void ensureModelsLoadedForConfig({
        provider: inst.provider,
        providerInstanceId: inst.providerInstanceId,
      });
    }
  });

  const saveProfile = async () => {
    if (profilePending() || !profileName().trim()) return;
    if (githubMode() === "custom" && !ghConfigDir().trim().startsWith("/")) {
      profileError.set("Choose an absolute GitHub CLI config folder.");
      return;
    }
    profilePending.set(true);
    profileError.set("");
    profileSuccess.set("");
    try {
      const payloadInstances: ProviderInstanceInputDto[] = instances().map((inst) => {
        return {
          providerInstanceId: inst.providerInstanceId,
          provider: inst.provider,
          displayName: inst.displayName.trim() || providers[inst.provider].name,
          defaultModel: inst.defaultModel.trim(),
          defaultEffort: inst.defaultEffort.trim(),
          configJson: serializeProviderConfigJson(
            inst.approvalPolicy,
            inst.networkAccess,
            inst.extraConfig,
          ),
        };
      });
      const saved = await HostBridge.upsertProfile({
        profileId: selectedProfileId() === "__new__" ? "" : selectedProfileId(),
        name: profileName().trim(),
        ghConfigDir: githubMode() === "custom" ? ghConfigDir().trim() : "",
        gitAuthorName: gitAuthorName().trim(),
        gitAuthorEmail: gitAuthorEmail().trim(),
        sshCommand: sshCommand().trim(),
        instructionsMd: instructionsMd(),
        skillsDir: skillsDir().trim(),
        providerInstances: payloadInstances,
        useManagedGithubConfig: githubMode() === "managed",
        githubHost: githubHost().trim(),
        gitSigningFormat: gitSigningFormat().trim(),
        gitSigningKey: gitSigningKey().trim(),
        mcpServersJson: serializeMcpServersJson(mcpServers()),
      }
      );
      await props.onProfilesChanged();
      selectedProfileId.set(saved.profileId);
      profileSuccess.set(`Saved profile "${saved.name}".`);
    } catch (err) {
      profileError.set(err instanceof Error ? err.message : String(err));
    } finally {
      profilePending.set(false);
    }
  };

  const deleteSelectedProfile = async () => {
    const id = selectedProfileId();
    if (profilePending() || id === "__new__") return;
    profilePending.set(true);
    profileError.set("");
    profileSuccess.set("");
    try {
      await HostBridge.deleteProfile({ profileId: id });
      await props.onProfilesChanged();
      loadProfileForm(props.profiles.find((p) => p.profileId !== id)?.profileId ?? "__new__");
      profileSuccess.set("Profile deleted.");
    } catch (err) {
      profileError.set(err instanceof Error ? err.message : String(err));
    } finally {
      profilePending.set(false);
    }
  };

  const currentMeta = () => settingsSectionMeta.find(({ id }) => id === props.section) ?? settingsSectionMeta[0];
  const workspaceId = computed(() => props.workspace?.summary.workspaceId);
  const workspaceSection = () => workspaceSettingsSectionMeta.some(({ id }) => id === props.section);
  const sectionDirty = (section: SettingsSectionId) => {
    const draft = props.draftFor(workspaceId()!);
    if (section === "General") return !!draft.general();
    if (section === "Repositories") return !!draft.url();
    if (section === "Storage & Cleanup") return !!draft.policy();
    return draft.ruleDirty();
  };

  let settingsScroll: ScrollRef | undefined;
  let settingsContainerRef: ViewRef | undefined;
  let settingsScrollY = 0;

  effect(() => {
    return registerPane({
      id: "settings-body",
      focusTarget: () => settingsContainerRef,
      move: (delta) => {
        settingsScrollY = Math.max(0, settingsScrollY + delta * 72);
        settingsScroll?.scrollTo({ y: settingsScrollY, animated: false });
      },
      halfPage: (dir) => {
        settingsScrollY = Math.max(0, settingsScrollY + dir * 260);
        settingsScroll?.scrollTo({ y: settingsScrollY, animated: false });
      },
      top: () => {
        settingsScrollY = 0;
        settingsScroll?.scrollTo({ y: 0, animated: false });
      },
      bottom: () => {
        settingsScroll?.scrollToEnd({ animated: false });
      },
    });
  });

  effect(() => {
    void props.section;
    void workspaceId();
    settingsScrollY = 0;
    settingsScroll?.scrollTo({ y: 0, animated: false });
  });

  return (
    <>
      <ProviderLoginDialog
        target={providerLogin()}
        onClose={() => providerLogin.set(null)}
        onGitHubExit={() => githubStatusVersion.update((version) => version + 1)}
      />
      <View
        ref={(node) => { settingsContainerRef = node; }}
        focusable
        onFocusIn={() => setActivePane("settings-body")}
        class="min-h-0 flex-1 border border-transparent bg-background"
        style={{ ...paneBorderStyle("settings-body"), borderTopRightRadius: 11, borderBottomRightRadius: 11 }}
      >
      <Scroll
        ref={(node) => { settingsScroll = node; }}
        onScroll={({ offset }) => {
          settingsScrollY = offset.y;
        }}
        class="min-h-0 flex-1"
        contentClass="items-center p-5"
      >
      <View class="w-full max-w-[840px] gap-4">
        {workspaceSection() && props.workspace ? (
          <View class="gap-4">
            <View class="flex-row items-center gap-3 pr-8">
              <WorkspaceMark size="large" initials={workspaceInitials(props.workspace.summary.name)}
                color={props.workspace.summary.accentColor || workspaceAccentColor(props.workspace.summary.workspaceId)} />
              <View class="min-w-0 flex-1 gap-1">
                <Text class="line-clamp-1 text-xl font-semibold text-foreground">{props.workspace.summary.name}</Text>
                <Text class="line-clamp-1 text-xs text-muted-foreground">
                  {workspaceId() === props.activeWorkspace?.workspaceId ? "Active workspace"
                    : props.activeWorkspace ? `Editing settings only · ${props.activeWorkspace.name} stays active` : "Workspace settings"}
                </Text>
              </View>
            </View>
            <Tabs accessibilityLabel="Workspace settings tabs" class="flex-wrap gap-2 rounded-none border-b border-border bg-transparent p-0">
              {workspaceSettingsSectionMeta.map(({ id }) => (
                <Tab accessibilityLabel={id} selected={props.section === id} onPress={() => props.onSectionChange(id)}
                  class="min-h-8 flex-row gap-1 rounded-none border-b-2 border-transparent px-2 selected:border-dev-link selected:bg-transparent">
                  <Text class={`text-xs font-medium ${props.section === id ? "text-dev-link" : "text-muted-foreground"}`}>{id}</Text>
                  {id === "Repositories" && <Text class="text-[11px] text-muted-foreground">{props.workspace?.repos.filter((r) => !r.removedAtMs).length}</Text>}
                  {sectionDirty(id) && <View accessibilityLabel={`Unsaved ${id} changes`} class="size-1.5 rounded-full bg-warning" />}
                </Tab>
              ))}
            </Tabs>
          </View>
        ) : (
          <View class="gap-1 pr-8">
            <Text class="text-base font-semibold text-foreground">{currentMeta().id}</Text>
            <Text class="text-xs text-dev-subtle">{currentMeta().subtitle}</Text>
          </View>
        )}

        {() => props.section === "Data Directory" ? (
          <DataDirectorySettings dataDir={props.dataDir} onDataDirChanged={props.onDataDirChanged} />
        ) : props.section === "Appearance" ? (
          <AppearanceSettings />
        ) : props.section === "Keybindings" ? (
          <KeybindingsSettings />
        ) : props.section === "Profiles & Providers" ? (
          <View class="gap-4">
            <View class="flex-row flex-wrap items-center gap-2">
              {props.profiles.map((prof) => {
                const active = () => selectedProfileId() === prof.profileId;
                return (
                  <Button
                    accessibilityLabel={`Select profile ${prof.name}`}
                    selected={active()}
                    onPress={() => loadProfileForm(prof.profileId)}
                    class="h-8 flex-row items-center gap-1.5 rounded-lg border border-[#2a2a33] bg-[#131318] px-3 hover:bg-[#1b1b23] selected:border-[#4b679e] selected:bg-[#161e30]"
                  >
                    <Text class="text-[12px] font-medium text-dev-foreground">{prof.name}</Text>
                    <Text class="font-mono text-[10px] text-[#848494]">{prof.providerInstances.length}</Text>
                  </Button>
                );
              })}
              <Button
                accessibilityLabel="New Profile"
                selected={selectedProfileId() === "__new__"}
                onPress={() => { loadProfileForm("__new__"); profileGroup.set("Accounts & models"); }}
                class="h-8 flex-row items-center gap-1.5 rounded-lg border border-dashed border-[#363642] bg-[#111116] px-3 hover:bg-dev-card selected:border-[#60b990]"
              >
                <Icon name="plus" size={12} color="#6cd09d" />
                <Text class="text-[12px] font-medium text-[#d8d8e2]">New Profile</Text>
              </Button>
            </View>

            <View class="flex-row flex-wrap gap-1">
              {profileGroups.map((group) => (
                <Button accessibilityLabel={`Profile ${group}`} selected={profileGroup() === group}
                  class={`${toolbarButtonClass} selected:bg-dev-selected`} onPress={() => profileGroup.set(group)}>
                  <Text class="text-xs text-dev-body">{group}</Text>
                </Button>
              ))}
            </View>
            {profileGroup() === "Usage" ? (
              <ProviderUsageSettings profiles={props.profiles} usage={props.usage} />
            ) : (
            <View class={cardClass}>
              {profileGroup() === "Accounts & models" && <>
              <View class="flex-row gap-3">
                <View class="min-w-0 flex-1 gap-1.5">
                  <Text class={labelClass}>Profile Name</Text>
                  <Input
                    accessibilityLabel="Profile Name"
                    value={profileName()}
                    onChange={({ value }) => profileName.set(value)}
                    placeholder="e.g. Work or Personal"
                    class={inputClass}
                  />
                </View>
              </View>

              <View class="gap-3 rounded-lg border border-[#25252e] bg-[#0d0d11] p-3">
                <View class="flex-row items-center justify-between gap-3">
                  <Text class="text-[12.5px] font-semibold text-dev-foreground">Git &amp; GitHub</Text>
                  <Button
                    accessibilityLabel="Advanced Git settings"
                    class={secondaryBtnClass}
                    onPress={() => gitAdvanced.set(!gitAdvanced())}
                  >
                    <Text class="text-[11.5px] text-dev-body">{gitAdvanced() ? "Hide advanced" : "Advanced"}</Text>
                  </Button>
                </View>
                <View class="gap-1.5">
                  <Text class={labelClass}>GitHub account for pull requests</Text>
                  <View class="flex-row flex-wrap items-center gap-2">
                    <Select
                      accessibilityLabel="GitHub sign-in mode"
                      items={githubConfigOptions}
                      value={githubMode()}
                      onChange={({ value }) => { if (value) githubMode.set(value as GitHubConfigMode); }}
                      cover={false}
                      placement="bottom"
                      align="end"
                      offset={4}
                      popupClass={`${workspaceSurfaceClass} min-w-[240px] rounded-xl p-1.5 shadow-xl`}
                      itemClass="rounded-lg px-2.5 py-1.5 text-[12px] text-[#e8e8ed] hover:bg-[#27272e]"
                      trigger={(
                        <View class="h-8 flex-row items-center gap-2 rounded-md border border-[#282832] bg-dev-panel px-2.5">
                          <Text class="text-[11.5px] font-medium text-dev-foreground">
                            {githubConfigOptions.find(({ value }) => value === githubMode())?.title}
                          </Text>
                          <Icon name="chevron" size={10} color="#7c7c8a" />
                        </View>
                      )}
                    />
                    {githubMode() === "managed" && savedGitHubConfig() && (
                      <Button
                        accessibilityLabel="Sign in to GitHub"
                        class={secondaryBtnClass}
                        onPress={() => providerLogin.set({ profileId: selectedProfileId(), github: true })}
                      >
                        <Text class="text-[11.5px] text-dev-body">Sign in</Text>
                      </Button>
                    )}
                  </View>
                  {githubStatus() && <Text class="text-[11.5px] text-[#a3a3b1]">{githubStatus()}</Text>}
                  {githubMode() === "managed" && (
                    <Text class="text-[11.5px] text-[#a3a3b1]">
                      {savedGitHubConfig()
                        ? "GitHub CLI stores this sign-in in the profile’s private folder."
                        : "Save the profile to sign in separately."}
                    </Text>
                  )}
                  {githubMode() === "default" && githubStatus() === "Sign-in required" && (
                    <Text class="text-[11.5px] text-[#a3a3b1]">Run gh auth login in your terminal.</Text>
                  )}
                </View>
                {githubMode() === "custom" && (
                  <View class="gap-1.5">
                    <Text class={labelClass}>GitHub CLI config folder</Text>
                    <View class="flex-row items-center gap-2">
                      <Input
                        accessibilityLabel="GitHub Config Dir"
                        value={ghConfigDir()}
                        onChange={({ value }) => ghConfigDir.set(value)}
                        placeholder="Absolute path to a signed-in gh config"
                        autoCorrect={false}
                        autoCapitalize="none"
                        class={`${monoInputClass} min-w-0 flex-1`}
                      />
                      <Button
                        accessibilityLabel="Browse GitHub CLI config folder"
                        class={secondaryBtnClass}
                        onPress={() => void browseProfileDir("Choose GitHub CLI config folder", ghConfigDir(), (dir) => ghConfigDir.set(dir))}
                      >
                        <Text class="text-[11.5px] text-dev-body">Browse…</Text>
                      </Button>
                    </View>
                  </View>
                )}
                {gitAdvanced() && (
                  <View class="gap-3">
                    <View class="flex-row gap-3">
                      <View class="min-w-0 flex-1 gap-1.5">
                        <Text class={labelClass}>Git Author Name</Text>
                        <Input
                          accessibilityLabel="Git Author Name"
                          value={gitAuthorName()}
                          onChange={({ value }) => gitAuthorName.set(value)}
                          placeholder="Use Git default"
                          class={inputClass}
                        />
                      </View>
                      <View class="min-w-0 flex-1 gap-1.5">
                        <Text class={labelClass}>Git Author Email</Text>
                        <Input
                          accessibilityLabel="Git Author Email"
                          value={gitAuthorEmail()}
                          onChange={({ value }) => gitAuthorEmail.set(value)}
                          placeholder="Use Git default"
                          autoCorrect={false}
                          autoCapitalize="none"
                          class={monoInputClass}
                        />
                      </View>
                    </View>
                    <View class="gap-1.5">
                      <Text class={labelClass}>Git SSH Command</Text>
                      <Input
                        accessibilityLabel="Git SSH Command"
                        value={sshCommand()}
                        onChange={({ value }) => sshCommand.set(value)}
                        placeholder="ssh -i ~/.ssh/id_ed25519_work -o IdentitiesOnly=yes"
                        autoCorrect={false}
                        autoCapitalize="none"
                        class={monoInputClass}
                      />
                    </View>
                    <View class="gap-1.5">
                      <Text class={labelClass}>GitHub Host</Text>
                      <Input
                        accessibilityLabel="GitHub Host"
                        value={githubHost()}
                        onChange={({ value }) => githubHost.set(value)}
                        placeholder="github.com"
                        autoCorrect={false}
                        autoCapitalize="none"
                        class={monoInputClass}
                      />
                    </View>
                    <View class="flex-row gap-3">
                      <View class="min-w-0 flex-1 gap-1.5">
                        <Text class={labelClass}>Commit Signing Format</Text>
                        <Input
                          accessibilityLabel="Commit Signing Format"
                          value={gitSigningFormat()}
                          onChange={({ value }) => gitSigningFormat.set(value)}
                          placeholder="ssh, openpgp, or default"
                          autoCorrect={false}
                          autoCapitalize="none"
                          class={monoInputClass}
                        />
                      </View>
                      <View class="min-w-0 flex-1 gap-1.5">
                        <Text class={labelClass}>Commit Signing Key</Text>
                        <Input
                          accessibilityLabel="Commit Signing Key"
                          value={gitSigningKey()}
                          onChange={({ value }) => gitSigningKey.set(value)}
                          placeholder="~/.ssh/id_ed25519.pub or GPG key ID"
                          autoCorrect={false}
                          autoCapitalize="none"
                          class={monoInputClass}
                        />
                      </View>
                    </View>
                  </View>
                )}
              </View>
              <View class="gap-2.5 border-t border-[#22222a] pt-3">
                <View class="flex-row flex-wrap items-center justify-between gap-2">
                  <Text class="text-[12.5px] font-semibold text-[#efeff4]">Provider accounts and models</Text>
                  <View class="flex-row flex-wrap gap-1.5">
                    {providerKindIds.map((kind) => (
                      <Button
                        accessibilityLabel={`Add ${providers[kind].name} provider`}
                        onPress={() => instances.update((list) => [...list, makeInstance(kind)])}
                        class="h-6 flex-row items-center gap-1 rounded-md border border-dev-field-outline bg-[#16161c] px-2 hover:bg-[#21212a]"
                      >
                        <ProviderIcon provider={kind} size={12} />
                        <Text class="text-[10.5px] text-[#d4d4de]">+ {providers[kind].name}</Text>
                      </Button>
                    ))}
                  </View>
                </View>

                {instances().map((inst, index) => {
                  const profileId = selectedProfileId();
                  const savedAccount = props.profiles.find((profile) => profile.profileId === profileId)
                    ?.providerInstances.find((saved) => saved.providerInstanceId === inst.providerInstanceId);
                  const savedInstance = savedAccount?.provider === inst.provider ? savedAccount : undefined;
                  const modelCfg = { provider: inst.provider, providerInstanceId: savedInstance?.providerInstanceId };
                  const modelCacheEntry = getCachedModelsForConfig(modelCfg);
                  const availBadge = availabilityBadge(modelCacheEntry);
                  const supportsModelDiscovery =
                    inst.provider === "codex"
                    || inst.provider === "claude"
                    || inst.provider === "antigravity"
                    || inst.provider === "opencode";
                  const liveModels = modelCacheEntry?.models ?? [];
                  const availableModels = modelsForConfig(modelCfg);
                  const matchedModel = availableModels.find((m) => m.slug === inst.defaultModel);
                  const activeModelForEfforts = findModelOption(inst.defaultModel, inst.provider, availableModels);
                  const effortOptions = activeModelForEfforts.efforts;
                  const normalizedEffortVal = inst.defaultEffort.trim().toLowerCase();
                  const selectedEffort =
                    effortOptions.find((e) => e.value === normalizedEffortVal)
                    ?? effortOptions.find((e) => e.value === activeModelForEfforts.defaultEffort)
                    ?? effortOptions[0];
                  return (
                  <View class="gap-2.5 rounded-lg border border-[#25252e] bg-[#0d0d11] p-3">
                    <View class="flex-row items-center gap-2">
                      <ProviderIcon provider={inst.provider} size={14} />
                      <Select
                        accessibilityLabel={`Provider type ${index + 1}`}
                        items={providerKindIds.map((k) => ({ value: k, title: providers[k].label }))}
                        value={inst.provider}
                        onChange={({ value }) => {
                          const nextKind = value as ProviderKindId;
                          const firstModel = modelsForProviderKind(nextKind)[0];
                            updateInstance(index, {
                              provider: nextKind,
                              displayName: providers[nextKind].name,
                              defaultModel: firstModel.slug,
                              defaultEffort: firstModel.defaultEffort || firstModel.efforts[0]?.value || "",
                              networkAccess: defaultNetworkAccessForProvider(nextKind),
                            });
                        }}
                        cover={false}
                        placement="bottom"
                        align="end"
                        offset={4}
                        popupClass={`${workspaceSurfaceClass} min-w-[140px] rounded-xl p-1.5 shadow-xl`}
                        itemClass="rounded-lg px-2.5 py-1.5 text-[12px] text-[#e8e8ed] hover:bg-[#27272e]"
                        trigger={(
                          <View class="h-7 flex-row items-center gap-1.5 rounded-md border border-dev-outline bg-dev-panel px-2.5">
                            <Text class="text-[11.5px] font-medium text-dev-foreground">{providerMeta(inst.provider).label}</Text>
                            <Icon name="chevron" size={10} color="#7c7c8a" />
                          </View>
                        )}
                      />
                      <Input
                        accessibilityLabel={`Provider display name ${index + 1}`}
                        value={inst.displayName}
                        onChange={({ value }) => updateInstance(index, { displayName: value })}
                        placeholder="Display name"
                        class="h-7 min-w-0 flex-1 rounded-md border border-dev-outline bg-[#121217] px-2 text-[11.5px] text-dev-foreground"
                      />
                      {availBadge && (
                        <Text
                          class={`shrink-0 rounded-md border px-1.5 py-0.5 text-[10px] font-medium ${
                            availBadge.tone === "green"
                              ? "border-[#214a39] bg-[#11241c] text-[#5cc494]"
                              : availBadge.tone === "amber"
                                ? "border-[#5e4419] bg-[#261d0e] text-[#eab854]"
                                : availBadge.tone === "red"
                                  ? "border-[#5b232a] bg-[#271216] text-dev-error"
                                  : "border-dev-outline bg-[#17171e] text-[#9b9ba8]"
                          }`}
                        >
                          {availBadge.label}
                        </Text>
                      )}
                      <IconButton
                        label={`Remove provider ${inst.displayName}`}
                        icon="trash"
                        size={12}
                        class="h-7 w-7"
                        disabled={instances().length <= 1}
                        onPress={() => instances.update((list) => list.filter((_, i) => i !== index))}
                      />
                    </View>

                    <View class="flex-row items-start gap-2">
                      <View class="min-w-0 flex-1 gap-1">
                        <View class="h-5 flex-row items-center justify-between gap-2">
                          <Text class="text-[10.5px] text-dev-caption">Default Model</Text>
                          {supportsModelDiscovery && (
                            <Button
                              accessibilityLabel={`Refresh models for provider ${index + 1}`}
                              disabled={!savedInstance || modelCacheEntry?.status === "loading"}
                              onPress={() => void ensureModelsLoadedForConfig(modelCfg, true)}
                              class="h-5 flex-row items-center gap-1 rounded px-1 hover:bg-[#20202a] disabled:opacity-50"
                            >
                              <Icon name="refresh" size={9} color="#8ab4fb" />
                              <Text class="font-mono text-[9.5px] text-[#8ab4fb]">
                                {modelCacheEntry?.status === "loading"
                                  ? "Loading…"
                                  : liveModels.length > 0
                                    ? `${liveModels.length} live`
                                    : "Fetch live"}
                              </Text>
                            </Button>
                          )}
                        </View>
                        <View class="flex-row items-center gap-1.5">
                          {liveModels.length > 0 && (
                            <Select
                              accessibilityLabel={`Pick live model ${index + 1}`}
                              items={[
                                { value: "__default__", title: "Provider default" },
                                ...liveModels.map((m) => ({
                                  value: m.slug,
                                  title: m.isDefault ? `${m.label} (default)` : m.label,
                                })),
                              ]}
                              value={matchedModel?.slug || "__default__"}
                              onChange={({ value }) => {
                                if (!value) return;
                                const nextSlug = value === "__default__" ? "" : value;
                                const picked = liveModels.find((m) => m.slug === nextSlug);
                                updateInstance(index, {
                                  defaultModel: nextSlug,
                                  defaultEffort:
                                    picked && !picked.efforts.some((e) => e.value === inst.defaultEffort)
                                      ? (picked.defaultEffort || picked.efforts[0]?.value || "")
                                      : inst.defaultEffort,
                                });
                              }}
                              cover={false}
                              placement="bottom"
                              align="end"
                              offset={4}
                              popupClass={`${workspaceSurfaceClass} min-w-[210px] rounded-xl p-1.5 shadow-xl`}
                              itemClass="rounded-lg px-2.5 py-1.5 text-[11.5px] text-[#e8e8ed] hover:bg-[#27272e]"
                              trigger={(
                                <View class="h-8 flex-row items-center gap-1.5 rounded-md border border-[#282832] bg-dev-panel px-2.5">
                                  <Text class="text-[11px] font-medium text-[#e5e5ef]">
                                    {matchedModel?.label ?? (inst.defaultModel ? "Custom" : "Provider default")}
                                  </Text>
                                  <Icon name="chevron" size={10} color="#7c7c8a" />
                                </View>
                              )}
                            />
                          )}
                          <Input
                            accessibilityLabel={`Provider default model ${index + 1}`}
                            value={inst.defaultModel}
                            onChange={({ value }) => updateInstance(index, { defaultModel: value })}
                            placeholder="Leave blank for provider default"
                            autoCorrect={false}
                            autoCapitalize="none"
                            class="h-8 min-w-0 flex-1 rounded-md border border-[#282832] bg-[#121217] px-2 font-mono text-[11px] text-dev-body"
                          />
                        </View>
                        {modelCacheEntry?.note && supportsModelDiscovery ? (
                          <Text class="text-[10px] text-[#e8be6c]">{modelCacheEntry.note}</Text>
                        ) : null}
                      </View>
                      <View class="w-[136px] shrink-0 gap-1">
                        <View class="h-5 flex-row items-center">
                          <Text class="text-[10.5px] text-dev-caption">Default Effort</Text>
                        </View>
                        {effortOptions.length <= 1 ? (
                          <View
                            accessibilityLabel={`Provider default effort ${index + 1}`}
                            class="h-8 flex-row items-center rounded-md border border-[#282832] bg-[#121217] px-2.5 opacity-60"
                          >
                            <Text class="text-[11px] text-dev-caption">{effortOptions[0]?.label ?? "Fixed"}</Text>
                          </View>
                        ) : (
                          <Select
                            accessibilityLabel={`Provider default effort ${index + 1}`}
                            items={effortOptions.map((eff) => ({
                              value: eff.value,
                              title: eff.label,
                            }))}
                            value={selectedEffort?.value ?? effortOptions[0].value}
                            onChange={({ value }) => {
                              if (value != null) {
                                updateInstance(index, { defaultEffort: value });
                              }
                            }}
                            cover={false}
                            placement="bottom"
                            align="end"
                            offset={4}
                            popupClass={`${workspaceSurfaceClass} min-w-[140px] rounded-xl p-1.5 shadow-xl`}
                            itemClass="rounded-lg px-2.5 py-1.5 text-[11.5px] text-[#e8e8ed] hover:bg-[#27272e]"
                            trigger={(
                              <View class="h-8 flex-row items-center justify-between gap-1.5 rounded-md border border-[#282832] bg-dev-panel px-2.5">
                                <Text class="text-[11px] font-medium text-[#e5e5ef]">
                                  {selectedEffort?.label ?? formatEffortLabel(inst.defaultEffort)}
                                </Text>
                                <Icon name="chevron" size={10} color="#7c7c8a" />
                              </View>
                            )}
                          />
                        )}
                      </View>
                    </View>

                    <View class="flex-row flex-wrap items-end gap-2.5 border-t border-dev-hover pt-2.5">
                      <View class="w-[172px] shrink-0 gap-1">
                        <Text class="text-[10.5px] text-dev-caption">Approval Policy</Text>
                        <Select
                          accessibilityLabel={`Provider approval policy ${index + 1}`}
                          items={approvalPolicyOptionsForProvider(inst.provider).map((opt) => ({
                            value: opt.value,
                            title: opt.title,
                          }))}
                          value={inst.approvalPolicy}
                          onChange={({ value }) => {
                            if (value === "on-request" || value === "untrusted" || value === "never") {
                              updateInstance(index, { approvalPolicy: value });
                            }
                          }}
                          cover={false}
                          placement="bottom"
                          align="end"
                          offset={4}
                          popupClass={`${workspaceSurfaceClass} min-w-[172px] rounded-xl p-1.5 shadow-xl`}
                          itemClass="rounded-lg px-2.5 py-1.5 text-[11.5px] text-[#e8e8ed] hover:bg-[#27272e]"
                          trigger={(
                            <View class="h-8 flex-row items-center justify-between gap-1.5 rounded-md border border-[#282832] bg-dev-panel px-2.5">
                              <Text class="text-[11px] font-medium text-[#e5e5ef]">
                                {approvalPolicyOptionsForProvider(inst.provider).find((o) => o.value === inst.approvalPolicy)?.title ?? "On request"}
                              </Text>
                              <Icon name="chevron" size={10} color="#7c7c8a" />
                            </View>
                          )}
                        />
                      </View>
                      <View class="min-w-0 flex-1 gap-1">
                        <Text class="text-[10.5px] text-dev-caption">Network Access</Text>
                        <View class="flex-row items-center gap-2">
                          {providerRequiresNetworkAccess(inst.provider) ? (
                            <View
                              accessibilityLabel={`Provider network access ${index + 1}`}
                              class="h-8 flex-row items-center gap-1.5 rounded-md border border-[#214a39] bg-[#11241c] px-2.5 opacity-80"
                            >
                              <StatusDot color="#5cc494" />
                              <Text class="text-[11px] font-medium text-[#7ee0b1]">Network: Always On</Text>
                            </View>
                          ) : (
                            <Button
                              accessibilityLabel={`Provider network access ${index + 1}`}
                              selected={inst.networkAccess}
                              onPress={() => updateInstance(index, { networkAccess: !inst.networkAccess })}
                              class={`h-8 flex-row items-center gap-1.5 rounded-md border px-2.5 ${
                                inst.networkAccess
                                  ? "border-[#214a39] bg-[#11241c] hover:bg-[#173026]"
                                  : "border-[#5e4419] bg-[#261d0e] hover:bg-[#312512]"
                              }`}
                            >
                              <StatusDot color={inst.networkAccess ? "#5cc494" : "#eab854"} />
                              <Text
                                class={`text-[11px] font-medium ${
                                  inst.networkAccess ? "text-[#7ee0b1]" : "text-[#f0c770]"
                                }`}
                              >
                                {inst.networkAccess ? "Network: On" : "Network: Off"}
                              </Text>
                            </Button>
                          )}
                          {providerRequiresNetworkAccess(inst.provider) && (
                            <Text class="min-w-0 flex-1 text-[10px] text-[#9a9aa8]">
                              Claude requires network access for provider inference.
                            </Text>
                          )}
                          {!inst.networkAccess && inst.provider === "codex" && (
                            <Text class="min-w-0 flex-1 text-[10px] text-[#9a9aa8]">
                              Enable network access for commands that download packages or contact remote services.
                            </Text>
                          )}
                        </View>
                      </View>
                    </View>

                    {supportsModelDiscovery && (savedInstance ? (
                      <Button
                        accessibilityLabel={`Sign in to ${inst.displayName}`}
                        onPress={() => providerLogin.set({ profileId, instance: savedInstance })}
                        class="h-8 self-start items-center justify-center rounded-md border border-[#353540] bg-[#1c1c24] px-3 hover:bg-[#272733]"
                      >
                        <Text class="text-[11px] font-medium text-dev-foreground">Sign in</Text>
                      </Button>
                    ) : (
                      <Text class="text-[11px] text-[#a3a3b1]">Save the profile to sign in.</Text>
                    ))}
                  </View>
                  );
                })}
              </View>
              </>}
              {profileGroup() === "Instructions" && <>
                <View class="min-w-0 gap-1.5">
                  <Text class={labelClass}>Skills Directory</Text>
                  <Input
                    accessibilityLabel="Skills Directory"
                    value={skillsDir()}
                    onChange={({ value }) => skillsDir.set(value)}
                    placeholder="Optional absolute path to profile skills"
                    autoCorrect={false}
                    autoCapitalize="none"
                    class={monoInputClass}
                  />
                </View>
              <View class="gap-1.5">
                <Text class={labelClass}>Profile Instructions (AGENTS.md)</Text>
                <Input
                  accessibilityLabel="Profile Instructions"
                  multiline
                  value={instructionsMd()}
                  onChange={({ value }) => instructionsMd.set(value)}
                  placeholder="Optional instructions inherited by every workspace in this profile..."
                  class="h-20 rounded-lg border border-dev-outline bg-dev-field p-2.5 font-mono text-[11.5px] text-dev-body placeholder:text-dev-placeholder focus:border-dev-focus"
                />
              </View>
              </>}
              {profileGroup() === "MCP" && (
              <View class="gap-2.5 border-t border-[#22222a] pt-3">
                <View class="flex-row items-start justify-between gap-3">
                  <View class="min-w-0 flex-1 gap-0.5">
                    <Text class="text-[12.5px] font-semibold text-[#efeff4]">Custom MCP Servers</Text>
                    <Text class="text-[11px] leading-[16px] text-dev-caption">
                      Optional external MCP servers injected alongside Devcroft&apos;s built-in MCP server. Quote arguments containing spaces. Antigravity supports stdio servers only (HTTP servers apply to Codex/Claude).
                    </Text>
                  </View>
                  <Button
                    accessibilityLabel="Add MCP server"
                    onPress={() => mcpServers.update((list) => [...list, makeEditableMcpServer()])}
                    class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-dev-field-outline bg-[#16161c] px-2 hover:bg-[#21212a]"
                  >
                    <Icon name="plus" size={10} color="#c5c5d2" />
                    <Text class="text-[10.5px] text-[#d5d5e2]">Add MCP</Text>
                  </Button>
                </View>

                {mcpServers().length === 0 ? (
                  <Text class="text-[11px] text-[#787886]">No custom MCP servers configured.</Text>
                ) : (
                  <View class="gap-2">
                    {mcpServers().map((server, idx) => (
                      <View class="gap-2 rounded-lg border border-[#25252e] bg-[#0d0d11] p-2.5">
                        <View class="flex-row items-center gap-2">
                          <Input
                            accessibilityLabel={`MCP server name ${idx + 1}`}
                            value={server.name()}
                            onChange={({ value }) => server.name.set(value)}
                            placeholder="server-name"
                            autoCorrect={false}
                            autoCapitalize="none"
                            class="h-7 min-w-0 flex-1 rounded-md border border-dev-outline bg-[#121217] px-2 font-mono text-[11.5px] text-dev-foreground"
                          />
                          <Select
                            accessibilityLabel={`MCP server transport ${idx + 1}`}
                            items={[
                              { value: "stdio", title: "stdio" },
                              { value: "http", title: "http" },
                            ]}
                            value={server.transport()}
                            onChange={({ value }) => {
                              if (value === "stdio" || value === "http") {
                                server.transport.set(value);
                              }
                            }}
                            cover={false}
                            placement="bottom"
                            align="end"
                            offset={4}
                            popupClass={`${workspaceSurfaceClass} min-w-[110px] rounded-xl p-1.5 shadow-xl`}
                            itemClass="rounded-lg px-2.5 py-1.5 text-[11.5px] text-[#e8e8ed] hover:bg-[#27272e]"
                            trigger={(
                              <View class="h-7 flex-row items-center gap-1 rounded-md border border-dev-outline bg-dev-panel px-2">
                                <Text class="font-mono text-[11px] text-dev-body">{server.transport()}</Text>
                                <Icon name="chevron" size={9} color="#7c7c8a" />
                              </View>
                            )}
                          />
                          <Button
                            accessibilityLabel={`Toggle MCP server ${idx + 1}`}
                            selected={server.enabled()}
                            onPress={() => server.enabled.set(!server.enabled())}
                            class={`h-7 rounded-md border px-2 ${
                              server.enabled()
                                ? "border-[#214a39] bg-[#11241c]"
                                : "border-dev-outline bg-[#17171d]"
                            }`}
                          >
                            <Text class={`text-[10.5px] ${server.enabled() ? "text-[#7ee0b1]" : "text-[#8d8d9b]"}`}>
                              {server.enabled() ? "Enabled" : "Disabled"}
                            </Text>
                          </Button>
                          <IconButton
                            label={`Remove MCP server ${idx + 1}`}
                            icon="trash"
                            size={12}
                            class="h-7 w-7"
                            onPress={() => mcpServers.update((list) => list.filter((s) => s.id !== server.id))}
                          />
                        </View>

                        {server.transport() === "stdio" ? (
                          <View class="flex-row gap-2">
                            <Input
                              accessibilityLabel={`MCP server command ${idx + 1}`}
                              value={server.command()}
                              onChange={({ value }) => server.command.set(value)}
                              placeholder="npx"
                              autoCorrect={false}
                              autoCapitalize="none"
                              class="h-7 w-[140px] shrink-0 rounded-md border border-[#282832] bg-[#121217] px-2 font-mono text-[11px] text-dev-body"
                            />
                            <Input
                              accessibilityLabel={`MCP server args ${idx + 1}`}
                              value={server.argsText()}
                              onChange={({ value }) => server.argsText.set(value)}
                              placeholder="-y @modelcontextprotocol/server-filesystem /path"
                              autoCorrect={false}
                              autoCapitalize="none"
                              class="h-7 min-w-0 flex-1 rounded-md border border-[#282832] bg-[#121217] px-2 font-mono text-[11px] text-dev-body"
                            />
                          </View>
                        ) : (
                          <Input
                            accessibilityLabel={`MCP server url ${idx + 1}`}
                            value={server.url()}
                            onChange={({ value }) => server.url.set(value)}
                            placeholder="https://mcp.example.com/mcp"
                            autoCorrect={false}
                            autoCapitalize="none"
                            class="h-7 rounded-md border border-[#282832] bg-[#121217] px-2 font-mono text-[11px] text-dev-body"
                          />
                        )}

                        <Input
                          accessibilityLabel={`MCP server env ${idx + 1}`}
                          multiline
                          value={server.envText()}
                          onChange={({ value }) => server.envText.set(value)}
                          placeholder={server.transport() === "stdio" ? "Optional ENV_VAR=value (one per line)" : "Optional Header-Name=value (one per line)"}
                          autoCorrect={false}
                          autoCapitalize="none"
                          class="h-12 rounded-md border border-[#282832] bg-[#121217] p-2 font-mono text-[10.5px] text-dev-body"
                        />
                      </View>
                    ))}
                  </View>
                )}
              </View>
              )}

              {profileError() ? (
                <Text role="alert" class="text-[12px] text-dev-error">{profileError()}</Text>
              ) : null}
              {profileSuccess() ? (
                <Text class="text-[12px] text-[#6cd09d]">{profileSuccess()}</Text>
              ) : null}

              <View class="flex-row items-center justify-between gap-2 pt-1">
                {selectedProfileId() !== "__new__" ? (
                  <Button
                    accessibilityLabel="Delete Profile"
                    disabled={profilePending()}
                    onPress={() => void deleteSelectedProfile()}
                    class={dangerBtnClass}
                  >
                    <Icon name="trash" size={12} color="#f09a9e" />
                    <Text class="text-[12px] font-medium text-dev-error-label">Delete Profile</Text>
                  </Button>
                ) : <View />}
                <Button
                  accessibilityLabel="Save Profile"
                  disabled={profilePending() || !profileName().trim()}
                  onPress={() => void saveProfile()}
                  class={primaryBtnClass}
                >
                  <Text class="text-[12px] font-semibold text-dev-on-primary">
                    {profilePending() ? "Saving…" : selectedProfileId() === "__new__" ? "Create Profile" : "Save Profile"}
                  </Text>
                </Button>
              </View>
            </View>
            )}
          </View>
        ) : (() => {
          // Key the mounted page by workspace ID. A tab switch or workspace
          // change disposes its requests, while edits stay with their owner.
          const id = workspaceId();
          if (!id) return <Text class="text-xs text-muted-foreground">Select or create a workspace to manage its settings.</Text>;
          const draft = props.draftFor(id);
          if (props.section === "Storage & Cleanup") return (
            <WorkspaceStorageSettings workspace={props.workspace!} draft={draft} onWorkspaceChanged={props.onWorkspaceChanged} />
          );
          if (props.section === "PR Watch Rules") return (
            <PrWatchRulesSettings workspace={props.workspace!} draft={draft} onAddPullRequest={props.onAddPullRequest} />
          );
          if (props.section === "Repositories") return (
            <WorkspaceRepositories workspace={props.workspace!} draft={draft} onWorkspaceChanged={props.onWorkspaceChanged} />
          );
          return (
            <WorkspaceGeneralSettings workspace={props.workspace!} draft={draft} profiles={props.profiles}
              onWorkspaceChanged={props.onWorkspaceChanged} onProfilesChanged={props.onProfilesChanged}
              onWorkspaceDeleted={props.onWorkspaceDeleted} />
          );
        })()}
      </View>
      </Scroll>
      </View>
    </>
  );
}
