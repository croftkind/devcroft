import { token, View, batch, computed, effect, resource, signal } from "nsh";
import { Button, Select } from "../../ui";
import {
  type EditableMcpServer,
  makeEditableMcpServer,
  parseMcpServersJson,
  serializeMcpServersJson,
  type EditableInstance,
  type GitHubConfigMode,
  githubConfigOptions,
  githubConfigMode,
  makeInstance,
} from "../profileSetup";
import { Input, Text } from "../fontScale";
import { HostBridge, type ProviderInstanceInputDto } from "devcroft/native";
import { pickFolder } from "../fileDialogs";
import type { ProviderLoginTarget } from "../ProviderLoginDialog";
import {
  approvalPolicyOptionsForProvider,
  availabilityBadge,
  defaultNetworkAccessForProvider,
  ensureModelsLoadedForConfig,
  findModelOption,
  formatEffortLabel,
  getCachedModelsForConfig,
  modelsForConfig,
  modelsForProviderKind,
  parseProviderConfigJson,
  providerKindIds,
  providerMeta,
  providerRequiresNetworkAccess,
  providers,
  serializeProviderConfigJson,
  type ProviderKindId,
} from "../workspaceModels";
import { Icon, IconButton, StatusDot, toolbarButtonClass, workspaceSurfaceClass } from "../workspaceUI";
import { ProviderIcon } from "../BrandIcons";
import { ProviderUsageSettings } from "../ProviderUsageSettings";
import {
  type SettingsViewProps,
  cardClass,
  labelClass,
  inputClass,
  secondaryBtnClass,
  monoInputClass,
  dangerBtnClass,
  primaryBtnClass,
} from "./settingsMeta";

export function createProfileSettings(props: SettingsViewProps) {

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

  // --- Workspace & repos state ---
  const ProfileSettings = () => (
    <View class="gap-4">
      <View class="flex-row flex-wrap items-center gap-2">
        {props.profiles.map((prof) => {
          const active = () => selectedProfileId() === prof.profileId;
          return (
            <Button embedded
              accessibilityLabel={`Select profile ${prof.name}`}
              selected={active()}
              onPress={() => loadProfileForm(prof.profileId)}
              class="h-8 flex-row items-center gap-1.5 rounded-lg border border-dev-outline bg-dev-panel px-3 hover:bg-dev-hover selected:border-dev-cursor selected:bg-dev-link/10"
            >
              <Text class="text-[12px] font-medium text-dev-foreground">{prof.name}</Text>
              <Text class="font-mono text-[10px] text-dev-muted">{prof.providerInstances.length}</Text>
            </Button>
          );
        })}
        <Button embedded
          accessibilityLabel="New Profile"
          selected={selectedProfileId() === "__new__"}
          onPress={() => { loadProfileForm("__new__"); profileGroup.set("Accounts & models"); }}
          class="h-8 flex-row items-center gap-1.5 rounded-lg border border-dashed border-dev-outline bg-dev-panel px-3 hover:bg-dev-card selected:border-dev-positive/35"
        >
          <Icon name="plus" size={12} color={token("dev-positive")} />
          <Text class="text-[12px] font-medium text-dev-body">New Profile</Text>
        </Button>
      </View>

      <View class="flex-row flex-wrap gap-1">
        {profileGroups.map((group) => (
          <Button embedded accessibilityLabel={`Profile ${group}`} selected={profileGroup() === group}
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

        <View class="gap-3 rounded-lg border border-dev-outline bg-dev-canvas p-3">
          <View class="flex-row items-center justify-between gap-3">
            <Text class="text-[12.5px] font-semibold text-dev-foreground">Git &amp; GitHub</Text>
            <Button embedded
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
                itemClass="rounded-lg px-2.5 py-1.5 text-[12px] text-dev-foreground hover:bg-dev-hover"
                trigger={(
                  <View class="h-8 flex-row items-center gap-2 rounded-md border border-dev-outline bg-dev-panel px-2.5">
                    <Text class="text-[11.5px] font-medium text-dev-foreground">
                      {githubConfigOptions.find(({ value }) => value === githubMode())?.title}
                    </Text>
                    <Icon name="chevron" size={10} color={token("dev-caption")} />
                  </View>
                )}
              />
              {githubMode() === "managed" && savedGitHubConfig() && (
                <Button embedded
                  accessibilityLabel="Sign in to GitHub"
                  class={secondaryBtnClass}
                  onPress={() => providerLogin.set({ profileId: selectedProfileId(), github: true })}
                >
                  <Text class="text-[11.5px] text-dev-body">Sign in</Text>
                </Button>
              )}
            </View>
            {githubStatus() && <Text class="text-[11.5px] text-dev-secondary">{githubStatus()}</Text>}
            {githubMode() === "managed" && (
              <Text class="text-[11.5px] text-dev-secondary">
                {savedGitHubConfig()
                  ? "GitHub CLI stores this sign-in in the profile’s private folder."
                  : "Save the profile to sign in separately."}
              </Text>
            )}
            {githubMode() === "default" && githubStatus() === "Sign-in required" && (
              <Text class="text-[11.5px] text-dev-secondary">Run gh auth login in your terminal.</Text>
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
                <Button embedded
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
        <View class="gap-2.5 border-t border-dev-outline pt-3">
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <Text class="text-[12.5px] font-semibold text-dev-foreground">Provider accounts and models</Text>
            <View class="flex-row flex-wrap gap-1.5">
              {providerKindIds.map((kind) => (
                <Button embedded
                  accessibilityLabel={`Add ${providers[kind].name} provider`}
                  onPress={() => instances.update((list) => [...list, makeInstance(kind)])}
                  class="h-6 flex-row items-center gap-1 rounded-md border border-dev-field-outline bg-dev-card px-2 hover:bg-dev-hover"
                >
                  <ProviderIcon provider={kind} size={12} />
                  <Text class="text-[10.5px] text-dev-body">+ {providers[kind].name}</Text>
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
            <View class="gap-2.5 rounded-lg border border-dev-outline bg-dev-canvas p-3">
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
                  itemClass="rounded-lg px-2.5 py-1.5 text-[12px] text-dev-foreground hover:bg-dev-hover"
                  trigger={(
                    <View class="h-7 flex-row items-center gap-1.5 rounded-md border border-dev-outline bg-dev-panel px-2.5">
                      <Text class="text-[11.5px] font-medium text-dev-foreground">{providerMeta(inst.provider).label}</Text>
                      <Icon name="chevron" size={10} color={token("dev-caption")} />
                    </View>
                  )}
                />
                <Input
                  accessibilityLabel={`Provider display name ${index + 1}`}
                  value={inst.displayName}
                  onChange={({ value }) => updateInstance(index, { displayName: value })}
                  placeholder="Display name"
                  class="h-7 min-w-0 flex-1 rounded-md border border-dev-outline bg-dev-panel px-2 text-[11.5px] text-dev-foreground"
                />
                {availBadge && (
                  <Text
                    class={`shrink-0 rounded-md border px-1.5 py-0.5 text-[10px] font-medium ${
                      availBadge.tone === "green"
                        ? "border-dev-positive/35 bg-dev-positive/10 text-dev-positive"
                        : availBadge.tone === "amber"
                          ? "border-dev-caution/35 bg-dev-caution/10 text-dev-caution"
                          : availBadge.tone === "red"
                            ? "border-dev-negative/35 bg-dev-negative/10 text-dev-error"
                            : "border-dev-outline bg-dev-card text-dev-muted"
                    }`}
                  >
                    {availBadge.label}
                  </Text>
                )}
                <IconButton
                  label={`Remove provider ${inst.displayName}`}
                  icon="trash"
                  iconSize={12}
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
                      <Button embedded
                        accessibilityLabel={`Refresh models for provider ${index + 1}`}
                        disabled={!savedInstance || modelCacheEntry?.status === "loading"}
                        onPress={() => void ensureModelsLoadedForConfig(modelCfg, true)}
                        class="h-5 flex-row items-center gap-1 rounded px-1 hover:bg-dev-hover disabled:opacity-50"
                      >
                        <Icon name="refresh" size={9} color={token("dev-link")} />
                        <Text class="font-mono text-[9.5px] text-dev-link">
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
                        itemClass="rounded-lg px-2.5 py-1.5 text-[11.5px] text-dev-foreground hover:bg-dev-hover"
                        trigger={(
                          <View class="h-8 flex-row items-center gap-1.5 rounded-md border border-dev-outline bg-dev-panel px-2.5">
                            <Text class="text-[11px] font-medium text-dev-foreground">
                              {matchedModel?.label ?? (inst.defaultModel ? "Custom" : "Provider default")}
                            </Text>
                            <Icon name="chevron" size={10} color={token("dev-caption")} />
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
                      class="h-8 min-w-0 flex-1 rounded-md border border-dev-outline bg-dev-panel px-2 font-mono text-[11px] text-dev-body"
                    />
                  </View>
                  {modelCacheEntry?.note && supportsModelDiscovery ? (
                    <Text class="text-[10px] text-dev-caution">{modelCacheEntry.note}</Text>
                  ) : null}
                </View>
                <View class="w-[136px] shrink-0 gap-1">
                  <View class="h-5 flex-row items-center">
                    <Text class="text-[10.5px] text-dev-caption">Default Effort</Text>
                  </View>
                  {effortOptions.length <= 1 ? (
                    <View
                      accessibilityLabel={`Provider default effort ${index + 1}`}
                      class="h-8 flex-row items-center rounded-md border border-dev-outline bg-dev-panel px-2.5 opacity-60"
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
                      itemClass="rounded-lg px-2.5 py-1.5 text-[11.5px] text-dev-foreground hover:bg-dev-hover"
                      trigger={(
                        <View class="h-8 flex-row items-center justify-between gap-1.5 rounded-md border border-dev-outline bg-dev-panel px-2.5">
                          <Text class="text-[11px] font-medium text-dev-foreground">
                            {selectedEffort?.label ?? formatEffortLabel(inst.defaultEffort)}
                          </Text>
                          <Icon name="chevron" size={10} color={token("dev-caption")} />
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
                    itemClass="rounded-lg px-2.5 py-1.5 text-[11.5px] text-dev-foreground hover:bg-dev-hover"
                    trigger={(
                      <View class="h-8 flex-row items-center justify-between gap-1.5 rounded-md border border-dev-outline bg-dev-panel px-2.5">
                        <Text class="text-[11px] font-medium text-dev-foreground">
                          {approvalPolicyOptionsForProvider(inst.provider).find((o) => o.value === inst.approvalPolicy)?.title ?? "On request"}
                        </Text>
                        <Icon name="chevron" size={10} color={token("dev-caption")} />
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
                        class="h-8 flex-row items-center gap-1.5 rounded-md border border-dev-positive/35 bg-dev-positive/10 px-2.5 opacity-80"
                      >
                        <StatusDot color={token("dev-positive")} />
                        <Text class="text-[11px] font-medium text-dev-positive">Network: Always On</Text>
                      </View>
                    ) : (
                      <Button embedded
                        accessibilityLabel={`Provider network access ${index + 1}`}
                        selected={inst.networkAccess}
                        onPress={() => updateInstance(index, { networkAccess: !inst.networkAccess })}
                        class={`h-8 flex-row items-center gap-1.5 rounded-md border px-2.5 ${
                          inst.networkAccess
                            ? "border-dev-positive/35 bg-dev-positive/10 hover:bg-dev-positive/20"
                            : "border-dev-caution/35 bg-dev-caution/10 hover:bg-dev-caution/20"
                        }`}
                      >
                        <StatusDot color={inst.networkAccess ? token("dev-positive") : token("dev-caution")} />
                        <Text
                          class={`text-[11px] font-medium ${
                            inst.networkAccess ? "text-dev-positive" : "text-dev-caution"
                          }`}
                        >
                          {inst.networkAccess ? "Network: On" : "Network: Off"}
                        </Text>
                      </Button>
                    )}
                    {providerRequiresNetworkAccess(inst.provider) && (
                      <Text class="min-w-0 flex-1 text-[10px] text-dev-muted">
                        Claude requires network access for provider inference.
                      </Text>
                    )}
                    {!inst.networkAccess && inst.provider === "codex" && (
                      <Text class="min-w-0 flex-1 text-[10px] text-dev-muted">
                        Enable network access for commands that download packages or contact remote services.
                      </Text>
                    )}
                  </View>
                </View>
              </View>

              {supportsModelDiscovery && (savedInstance ? (
                <Button embedded
                  accessibilityLabel={`Sign in to ${inst.displayName}`}
                  onPress={() => providerLogin.set({ profileId, instance: savedInstance })}
                  class="h-8 self-start items-center justify-center rounded-md border border-dev-outline bg-dev-hover px-3 hover:bg-dev-hover"
                >
                  <Text class="text-[11px] font-medium text-dev-foreground">Sign in</Text>
                </Button>
              ) : (
                <Text class="text-[11px] text-dev-secondary">Save the profile to sign in.</Text>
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
        <View class="gap-2.5 border-t border-dev-outline pt-3">
          <View class="flex-row items-start justify-between gap-3">
            <View class="min-w-0 flex-1 gap-0.5">
              <Text class="text-[12.5px] font-semibold text-dev-foreground">Custom MCP Servers</Text>
              <Text class="text-[11px] leading-[16px] text-dev-caption">
                Optional external MCP servers injected alongside Devcroft&apos;s built-in MCP server. Quote arguments containing spaces. Antigravity supports stdio servers only (HTTP servers apply to Codex/Claude).
              </Text>
            </View>
            <Button embedded
              accessibilityLabel="Add MCP server"
              onPress={() => mcpServers.update((list) => [...list, makeEditableMcpServer()])}
              class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-dev-field-outline bg-dev-card px-2 hover:bg-dev-hover"
            >
              <Icon name="plus" size={10} color={token("dev-body")} />
              <Text class="text-[10.5px] text-dev-body">Add MCP</Text>
            </Button>
          </View>

          {mcpServers().length === 0 ? (
            <Text class="text-[11px] text-dev-caption">No custom MCP servers configured.</Text>
          ) : (
            <View class="gap-2">
              {mcpServers().map((server, idx) => (
                <View class="gap-2 rounded-lg border border-dev-outline bg-dev-canvas p-2.5">
                  <View class="flex-row items-center gap-2">
                    <Input
                      accessibilityLabel={`MCP server name ${idx + 1}`}
                      value={server.name()}
                      onChange={({ value }) => server.name.set(value)}
                      placeholder="server-name"
                      autoCorrect={false}
                      autoCapitalize="none"
                      class="h-7 min-w-0 flex-1 rounded-md border border-dev-outline bg-dev-panel px-2 font-mono text-[11.5px] text-dev-foreground"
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
                      itemClass="rounded-lg px-2.5 py-1.5 text-[11.5px] text-dev-foreground hover:bg-dev-hover"
                      trigger={(
                        <View class="h-7 flex-row items-center gap-1 rounded-md border border-dev-outline bg-dev-panel px-2">
                          <Text class="font-mono text-[11px] text-dev-body">{server.transport()}</Text>
                          <Icon name="chevron" size={9} color={token("dev-caption")} />
                        </View>
                      )}
                    />
                    <Button embedded
                      accessibilityLabel={`Toggle MCP server ${idx + 1}`}
                      selected={server.enabled()}
                      onPress={() => server.enabled.set(!server.enabled())}
                      class={`h-7 rounded-md border px-2 ${
                        server.enabled()
                          ? "border-dev-positive/35 bg-dev-positive/10"
                          : "border-dev-outline bg-dev-card"
                      }`}
                    >
                      <Text class={`text-[10.5px] ${server.enabled() ? "text-dev-positive" : "text-dev-muted"}`}>
                        {server.enabled() ? "Enabled" : "Disabled"}
                      </Text>
                    </Button>
                    <IconButton
                      label={`Remove MCP server ${idx + 1}`}
                      icon="trash"
                      iconSize={12}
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
                        class="h-7 w-[140px] shrink-0 rounded-md border border-dev-outline bg-dev-panel px-2 font-mono text-[11px] text-dev-body"
                      />
                      <Input
                        accessibilityLabel={`MCP server args ${idx + 1}`}
                        value={server.argsText()}
                        onChange={({ value }) => server.argsText.set(value)}
                        placeholder="-y @modelcontextprotocol/server-filesystem /path"
                        autoCorrect={false}
                        autoCapitalize="none"
                        class="h-7 min-w-0 flex-1 rounded-md border border-dev-outline bg-dev-panel px-2 font-mono text-[11px] text-dev-body"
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
                      class="h-7 rounded-md border border-dev-outline bg-dev-panel px-2 font-mono text-[11px] text-dev-body"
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
                    class="h-12 rounded-md border border-dev-outline bg-dev-panel p-2 font-mono text-[10.5px] text-dev-body"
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
          <Text class="text-[12px] text-dev-positive">{profileSuccess()}</Text>
        ) : null}

        <View class="flex-row items-center justify-between gap-2 pt-1">
          {selectedProfileId() !== "__new__" ? (
            <Button embedded
              accessibilityLabel="Delete Profile"
              disabled={profilePending()}
              onPress={() => void deleteSelectedProfile()}
              class={dangerBtnClass}
            >
              <Icon name="trash" size={12} color={token("dev-negative")} />
              <Text class="text-[12px] font-medium text-dev-error-label">Delete Profile</Text>
            </Button>
          ) : <View />}
          <Button embedded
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
  );

  return {
    providerLogin, githubStatusVersion, ProfileSettings,
  };
}
