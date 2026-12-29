import { token, Scroll, View, cleanup, computed, effect, host, signal } from "nsh";
import {
  workspacePalette,
  nextCommandId,
  subscribeWorkspaceCloneProgress,
  workspaceInitials,
  workspaceSlug,
  type RepoClonePhase,
} from "./hostUtils";
import { Text, Input } from "./fontScale";
import { Button, Select } from "../ui";
import { Application } from "nsh/desktop";
import { pickFolder } from "./fileDialogs";
import {
  HostBridge,
  WorkspaceHost,
  type DataDirectoryInfoDto,
  type EnvironmentInfoDto,
  type ProfileDto,
  type ProviderInstanceInputDto,
  type WorkspaceDto,
} from "devcroft/native";
import {
  availabilityBadge,
  ensureModelsLoadedForConfig,
  getCachedModelsForConfig,
  modelsForConfig,
  defaultProviderConfig,
  providers,
  type ProviderKindId,
} from "./workspaceModels";
import { Icon, IconButton, Spinner, WorkspaceMark, workspaceSurfaceClass } from "./workspaceUI";
import { AppLogo, ProviderIcon } from "./BrandIcons";

type OnboardingStep = "profile" | "workspace";

type SelectedProviderConfig = {
  kind: ProviderKindId;
  displayName: string;
  defaultModel: string;
  defaultEffort: string;
};

const presetProfiles = ["Personal", "Work", "Open Source"] as const;
const providerCards: { kind: ProviderKindId; tagline: string }[] = [
  { kind: "codex", tagline: "OpenAI Codex CLI & App Server" },
  { kind: "claude", tagline: "Anthropic Claude Code CLI" },
  { kind: "antigravity", tagline: "Google Antigravity ACP agent" },
  { kind: "opencode", tagline: "OpenCode ACP coding agent" },
  { kind: "scripted", tagline: "Local scripted provider for testing" },
];

const cardClass = "gap-4 rounded-2xl border border-dev-outline bg-dev-panel p-5";
const inputClass =
  "h-9 rounded-lg border border-dev-outline bg-dev-field px-3 text-[12.5px] text-dev-foreground placeholder:text-dev-placeholder focus:border-dev-focus";
const monoInputClass =
  "h-9 rounded-lg border border-dev-outline bg-dev-field px-3 font-mono text-[12px] text-dev-body placeholder:text-dev-placeholder focus:border-dev-focus";
const secondaryBtnClass =
  "h-9 shrink-0 flex-row items-center justify-center gap-1.5 rounded-lg border border-dev-field-outline bg-dev-card px-3 hover:bg-dev-hover disabled:opacity-45";
const primaryBtnClass =
  "h-9 shrink-0 flex-row items-center justify-center gap-1.5 rounded-lg bg-dev-foreground px-4 hover:bg-dev-action-hover disabled:opacity-45";

function isRepositoryLocation(value: string) {
  return (
    value.startsWith("https://") ||
    value.startsWith("http://") ||
    value.startsWith("ssh://") ||
    value.startsWith("git@") ||
    value.startsWith("/") ||
    value.startsWith("file://")
  );
}

function repoLabelFromLocation(value: string) {
  const cleaned = value.replace(/\/+$/, "");
  const last = cleaned.split(/[/:]/).pop() ?? cleaned;
  return last.replace(/\.git$/i, "") || value;
}

export function OnboardingView(props: {
  dataDir: DataDirectoryInfoDto | null;
  profiles: ProfileDto[];
  onDataDirChanged: (info: DataDirectoryInfoDto) => void;
  onProfileCreated: (profile: ProfileDto) => Promise<void>;
  onWorkspaceCreated: (workspace: WorkspaceDto) => void;
  onSkip?: () => void;
}) {
  const step = signal<OnboardingStep>(props.profiles.length > 0 ? "workspace" : "profile");
  const envInfo = signal<EnvironmentInfoDto | null>(null);
  const activeProfile = signal<ProfileDto | null>(props.profiles[0] ?? null);

  // --- Step 1: Profile + Providers + Storage ---
  const profileName = signal("Personal");
  const selectedProviders = signal<SelectedProviderConfig[]>([defaultProviderConfig("codex")]);
  const showAdvanced = signal(false);
  const gitAuthorName = signal("");
  const gitAuthorEmail = signal("");
  const ghConfigDir = signal("");
  const sshCommand = signal("");
  const instructionsMd = signal("");

  const storagePath = signal(props.dataDir?.savedDir || props.dataDir?.activeDir || props.dataDir?.defaultDir || "");
  const storageBusy = signal(false);
  const storageMessage = signal("");
  const storageError = signal("");

  const profileBusy = signal(false);
  const profileError = signal("");

  // --- Step 2: First Workspace ---
  const wsName = signal("");
  const wsAccent = signal<string>(workspacePalette[0]);
  const repoInput = signal("");
  const repos = signal<string[]>([]);
  const cloneStatusByUrl = signal<Record<string, RepoClonePhase>>({});
  const repoError = signal("");
  const wsBusy = signal(false);
  const wsError = signal("");
  let pendingCreateWs: { key: string; id: string } | undefined;

  let stopHostCloneEvents: (() => void) | undefined;
  try {
    stopHostCloneEvents = host.on("devcroft:event", (payload: unknown) => {
      if (!payload || typeof payload !== "object") return;
      const env = payload as { kind?: string; payloadJson?: string };
      if (env.kind !== "workspace_repo_clone_progress" || !env.payloadJson) return;
      try {
        const parsed = JSON.parse(env.payloadJson) as {
          command_id?: string;
          clone_url?: string;
          phase?: RepoClonePhase;
        };
        if (parsed.command_id && pendingCreateWs && parsed.command_id !== pendingCreateWs.id) return;
        if (parsed.clone_url && parsed.phase) {
          cloneStatusByUrl.update((prev) => ({ ...prev, [parsed.clone_url!]: parsed.phase! }));
        }
      } catch {
        // Ignore malformed progress payload.
      }
    });
  } catch {
    // Standalone runtime without embedding host.
  }
  cleanup(() => stopHostCloneEvents?.());

  let envApplied = false;
  void HostBridge.detectEnvironment()
    .then((info) => {
      envInfo.set(info);
      if (envApplied) return;
      envApplied = true;
      if (info.gitUserName && !gitAuthorName()) gitAuthorName.set(info.gitUserName);
      if (info.gitUserEmail && !gitAuthorEmail()) gitAuthorEmail.set(info.gitUserEmail);
      const detected: SelectedProviderConfig[] = [];
      if (info.codexAvailable) detected.push(defaultProviderConfig("codex"));
      if (info.claudeAvailable) detected.push(defaultProviderConfig("claude"));
      if (info.antigravityAvailable) detected.push(defaultProviderConfig("antigravity"));
      if (info.opencodeAvailable) detected.push(defaultProviderConfig("opencode"));
      if (detected.length > 0) {
        selectedProviders.set(detected);
      }
    })
    .catch(() => {});

  effect(() => {
    const info = props.dataDir;
    if (info && !storagePath()) {
      storagePath.set(info.savedDir || info.activeDir || info.defaultDir);
    }
  });

  effect(() => {
    if (!activeProfile() && props.profiles.length > 0) {
      activeProfile.set(props.profiles[0]);
      if (step() === "profile") step.set("workspace");
    }
  });

  effect(() => {
    for (const inst of selectedProviders()) {
      if (inst.kind !== "codex") continue;
      void ensureModelsLoadedForConfig({
        provider: inst.kind,
      }).then((entry) => {
        if (entry.models.length === 0) return;
        const liveDefault = entry.models.find((m) => m.isDefault) ?? entry.models[0];
        const currentList = selectedProviders();
        const needsUpdate = currentList.some(
          (row) =>
            row.kind === "codex"
            && (!row.defaultModel || !entry.models.some((m) => m.slug === row.defaultModel)),
        );
        if (!needsUpdate) return;
        selectedProviders.update((list) =>
          list.map((row) => {
            if (row.kind !== "codex") return row;
            if (row.defaultModel && entry.models.some((m) => m.slug === row.defaultModel)) {
              return row;
            }
            return {
              ...row,
              defaultModel: liveDefault.slug,
              defaultEffort:
                liveDefault.defaultEffort
                || liveDefault.efforts[0]?.value
                || row.defaultEffort,
            };
          }),
        );
      });
    }
  });

  const providerDetectionStatus = (kind: ProviderKindId): { label: string; tone: "green" | "blue" | "muted" } => {
    if (kind === "scripted") return { label: "Built-in", tone: "blue" };
    const env = envInfo();
    if (!env) return { label: "Checking…", tone: "muted" };
    const found =
      kind === "codex"
        ? env.codexAvailable
        : kind === "claude"
          ? env.claudeAvailable
          : kind === "opencode"
            ? env.opencodeAvailable
            : env.antigravityAvailable;
    return found ? { label: "CLI detected", tone: "green" } : { label: "Not detected", tone: "muted" };
  };

  const isProviderSelected = (kind: ProviderKindId) =>
    selectedProviders().some((entry) => entry.kind === kind);

  const toggleProvider = (kind: ProviderKindId) => {
    selectedProviders.update((list) => {
      if (list.some((entry) => entry.kind === kind)) {
        return list.filter((entry) => entry.kind !== kind);
      }
      return [...list, defaultProviderConfig(kind)];
    });
    profileError.set("");
  };

  const updateSelectedProvider = (kind: ProviderKindId, patch: Partial<SelectedProviderConfig>) => {
    selectedProviders.update((list) =>
      list.map((entry) => (entry.kind === kind ? { ...entry, ...patch } : entry)),
    );
  };

  const applyStorageDir = async (nextDir: string) => {
    if (storageBusy()) return;
    storageBusy.set(true);
    storageError.set("");
    storageMessage.set("");
    try {
      const updated = await HostBridge.setDataDirectory(nextDir.trim());
      props.onDataDirChanged(updated);
      storagePath.set(updated.savedDir || updated.activeDir || updated.defaultDir);
      storageMessage.set(
        updated.restartRequired
          ? "Saved. Restart to initialize your profile in this new folder."
          : "Storage folder saved.",
      );
    } catch (err) {
      storageError.set(err instanceof Error ? err.message : String(err));
    } finally {
      storageBusy.set(false);
    }
  };

  const browseStorageDir = async () => {
    if (storageBusy()) return;
    storageError.set("");
    storageMessage.set("");
    try {
      const initial = storagePath().trim() || props.dataDir?.activeDir || props.dataDir?.defaultDir || "";
      const picked = await pickFolder("Choose Devcroft Storage Folder", initial);
      if (!picked) return;
      storagePath.set(picked);
      await applyStorageDir(picked);
    } catch (err) {
      storageError.set(err instanceof Error ? err.message : String(err));
    }
  };

  const browseFieldDir = async (title: string, current: string, onPicked: (dir: string) => void) => {
    try {
      const picked = await pickFolder(title, current);
      if (picked) onPicked(picked);
    } catch (err) {
      profileError.set(err instanceof Error ? err.message : String(err));
    }
  };

  const restartForNewStorage = async () => {
    storageBusy.set(true);
    storageError.set("");
    try {
      await HostBridge.stopHost();
      Application.restart();
    } catch (err) {
      storageError.set(err instanceof Error ? err.message : String(err));
      storageBusy.set(false);
    }
  };

  const canSaveProfile = computed(
    () => !profileBusy() && profileName().trim().length > 0 && selectedProviders().length > 0,
  );

  const submitProfileStep = async () => {
    if (!canSaveProfile()) {
      if (selectedProviders().length === 0) {
        profileError.set("Select at least one AI provider to continue.");
      }
      return;
    }

    const trimmedStorage = storagePath().trim();
    const currentConfigured = props.dataDir?.savedDir || props.dataDir?.activeDir || "";
    if (trimmedStorage && trimmedStorage !== currentConfigured) {
      await applyStorageDir(trimmedStorage);
      if (storageError()) return;
    }

    profileBusy.set(true);
    profileError.set("");
    try {
      const payloadInstances: ProviderInstanceInputDto[] = selectedProviders().map((inst) => ({
        providerInstanceId: "",
        provider: inst.kind,
        displayName: inst.displayName.trim() || providers[inst.kind].name,
        defaultModel: inst.defaultModel.trim(),
        defaultEffort: inst.defaultEffort.trim(),
        configJson: "{}",
      }));
      const saved = await HostBridge.upsertProfile({
        profileId: activeProfile()?.profileId ?? "",
        name: profileName().trim(),
        ghConfigDir: ghConfigDir().trim(),
        gitAuthorName: gitAuthorName().trim(),
        gitAuthorEmail: gitAuthorEmail().trim(),
        sshCommand: sshCommand().trim(),
        instructionsMd: instructionsMd(),
        skillsDir: "",
        providerInstances: payloadInstances,
        useManagedGithubConfig: false,
        githubHost: "",
        gitSigningFormat: "",
        gitSigningKey: "",
        mcpServersJson: "[]",
      }
      );
      activeProfile.set(saved);
      await props.onProfileCreated(saved);
      step.set("workspace");
    } catch (err) {
      profileError.set(err instanceof Error ? err.message : String(err));
    } finally {
      profileBusy.set(false);
    }
  };

  const appendRepo = (raw: string) => {
    const value = raw.trim();
    if (!value) return true;
    if (!isRepositoryLocation(value)) {
      repoError.set("Enter a Git URL (https://, git@…) or choose a local repository folder.");
      return false;
    }
    if (repos().includes(value)) {
      repoError.set("This repository is already added.");
      return false;
    }
    repos.update((list) => [...list, value]);
    if (!wsName().trim()) {
      wsName.set(repoLabelFromLocation(value));
    }
    repoInput.set("");
    repoError.set("");
    return true;
  };

  const browseLocalRepo = async () => {
    if (wsBusy()) return;
    repoError.set("");
    try {
      const picked = await pickFolder("Choose Local Git Repository");
      if (picked) appendRepo(picked);
    } catch (err) {
      repoError.set(err instanceof Error ? err.message : String(err));
    }
  };

  const canCreateWorkspace = computed(
    () =>
      !wsBusy() &&
      !!activeProfile() &&
      wsName().trim().length > 0 &&
      (repos().length > 0 || repoInput().trim().length > 0),
  );

  const submitWorkspaceStep = async () => {
    const prof = activeProfile();
    if (wsBusy() || !prof) return;
    if (!appendRepo(repoInput())) return;
    const trimmedName = wsName().trim();
    const urls = repos();
    if (!trimmedName) {
      wsError.set("Enter a workspace name.");
      return;
    }
    if (urls.length === 0) {
      repoError.set("Add at least one repository URL or local folder.");
      return;
    }

    const key = JSON.stringify([prof.profileId, trimmedName, urls]);
    if (pendingCreateWs?.key !== key) {
      pendingCreateWs = { key, id: nextCommandId("onboard-ws") };
    }

    wsBusy.set(true);
    wsError.set("");
    const initialStatus: Record<string, RepoClonePhase> = {};
    urls.forEach((url, idx) => {
      initialStatus[url] = idx === 0 ? "cloning" : "queued";
    });
    cloneStatusByUrl.set(initialStatus);

    const stopProgress = await subscribeWorkspaceCloneProgress(pendingCreateWs.id, (evt) => {
      if (!evt.clone_url || !evt.phase) return;
      cloneStatusByUrl.update((prev) => ({ ...prev, [evt.clone_url!]: evt.phase! }));
    });
    try {
      const created = await WorkspaceHost.create({
        commandId: pendingCreateWs.id,
        profileId: prof.profileId,
        name: trimmedName,
        cloneUrls: urls,
        accentColor: wsAccent(),
      }
      );
      const doneStatus: Record<string, RepoClonePhase> = {};
      for (const url of urls) doneStatus[url] = "completed";
      cloneStatusByUrl.set(doneStatus);
      pendingCreateWs = undefined;
      props.onWorkspaceCreated(created);
    } catch (err) {
      wsError.set(err instanceof Error ? err.message : String(err));
    } finally {
      stopProgress();
      wsBusy.set(false);
    }
  };

  return (
    <Scroll
      accessibilityLabel="Onboarding"
      class="min-h-0 flex-1 bg-dev-field"
      contentClass="items-center px-6 py-8"
    >
      <View class="w-full max-w-[700px] gap-6">
        <View class="gap-2">
          <View class="flex-row items-center gap-3">
            <AppLogo size={36} />
            <View class="min-w-0 flex-1">
              <Text class="text-[20px] font-semibold text-dev-foreground">Welcome to Devcroft</Text>
              <Text class="text-[12.5px] text-dev-muted">
                Set up your profile, storage folder, and first workspace to get started.
              </Text>
            </View>
          </View>

          <View class="flex-row items-center gap-2 pt-2">
            <Button embedded
              accessibilityLabel="Onboarding step 1: Profile & Storage"
              onPress={() => step.set("profile")}
              class={`h-8 flex-row items-center gap-2 rounded-full border px-3 ${
                step() === "profile"
                  ? "border-dev-link/35 bg-dev-link/10"
                  : "border-dev-outline bg-dev-panel hover:bg-dev-hover"
              }`}
            >
              <View
                class={`h-4 w-4 items-center justify-center rounded-full ${
                  activeProfile() ? "bg-dev-positive/10" : step() === "profile" ? "bg-dev-link" : "bg-dev-selected"
                }`}
              >
                {activeProfile() ? (
                  <Icon name="check" size={10} color={token("dev-positive")} />
                ) : (
                  <Text class="font-mono text-[10px] font-semibold text-dev-foreground">1</Text>
                )}
              </View>
              <Text class={`text-[11.5px] font-medium ${step() === "profile" ? "text-dev-foreground" : "text-dev-secondary"}`}>
                Profile &amp; Storage
              </Text>
            </Button>

            <View class="h-px w-5 bg-dev-selected" />

            <Button embedded
              accessibilityLabel="Onboarding step 2: First Workspace"
              disabled={!activeProfile()}
              onPress={() => { if (activeProfile()) step.set("workspace"); }}
              class={`h-8 flex-row items-center gap-2 rounded-full border px-3 disabled:opacity-45 ${
                step() === "workspace"
                  ? "border-dev-link/35 bg-dev-link/10"
                  : "border-dev-outline bg-dev-panel hover:bg-dev-hover"
              }`}
            >
              <View
                class={`h-4 w-4 items-center justify-center rounded-full ${
                  step() === "workspace" ? "bg-dev-link" : "bg-dev-selected"
                }`}
              >
                <Text class="font-mono text-[10px] font-semibold text-dev-foreground">2</Text>
              </View>
              <Text class={`text-[11.5px] font-medium ${step() === "workspace" ? "text-dev-foreground" : "text-dev-secondary"}`}>
                First Workspace
              </Text>
            </Button>
          </View>
        </View>

        {() => step() === "profile" ? (
          <View class="gap-4">
            <View class={cardClass}>
              <View class="gap-1.5">
                <View class="flex-row items-center justify-between gap-2">
                  <Text class="text-[13px] font-semibold text-dev-foreground">Profile Name</Text>
                  <View class="flex-row items-center gap-1.5">
                    {presetProfiles.map((preset) => (
                      <Button embedded
                        accessibilityLabel={`Use profile preset ${preset}`}
                        selected={profileName() === preset}
                        onPress={() => profileName.set(preset)}
                        class="h-6 items-center justify-center rounded-full border border-dev-outline bg-dev-card px-2.5 hover:bg-dev-hover selected:border-dev-link/35 selected:bg-dev-link/10"
                      >
                        <Text class="text-[10.5px] text-dev-body">{preset}</Text>
                      </Button>
                    ))}
                  </View>
                </View>
                <Input
                  accessibilityLabel="Onboarding profile name"
                  value={profileName()}
                  onChange={({ value }) => profileName.set(value)}
                  placeholder="Personal"
                  class={inputClass}
                />
                <Text class="text-[11.5px] text-dev-subtle">
                  Profiles group your AI provider accounts and Git identity (e.g. separate Work and Personal profiles).
                </Text>
              </View>

              <View class="gap-2.5 border-t border-dev-outline pt-4">
                <View class="gap-0.5">
                  <Text class="text-[13px] font-semibold text-dev-foreground">AI Providers</Text>
                  <Text class="text-[11.5px] text-dev-subtle">
                    Choose agents for this profile. After saving, sign in from Profiles & Providers or type /login in a workspace thread.
                  </Text>
                </View>

                <View class="flex-row flex-wrap gap-2">
                  {providerCards.map(({ kind, tagline }) => {
                    const active = () => isProviderSelected(kind);
                    const status = () => providerDetectionStatus(kind);
                    return (
                      <Button embedded
                        accessibilityLabel={`Toggle provider ${providers[kind].name}`}
                        selected={active()}
                        onPress={() => toggleProvider(kind)}
                        class="min-w-[280px] flex-1 gap-1.5 rounded-xl border border-dev-outline bg-dev-canvas p-3 hover:bg-dev-hover selected:border-dev-link/35 selected:bg-dev-link/10"
                      >
                        <View class="flex-row items-center justify-between gap-2">
                          <View class="flex-row items-center gap-2">
                            <View
                              class={`h-4 w-4 items-center justify-center rounded border ${
                                active()
                                  ? "border-dev-link/35 bg-dev-link"
                                  : "border-dev-outline bg-dev-panel"
                              }`}
                            >
                              {active() && <Icon name="check" size={10} color={token("dev-foreground")} />}
                            </View>
                            <ProviderIcon provider={kind} size={15} />
                            <Text class="text-[12.5px] font-semibold text-dev-foreground">
                              {providers[kind].name}
                            </Text>
                          </View>
                          <Text
                            class={`rounded-full px-2 py-0.5 font-mono text-[9.5px] ${
                              status().tone === "green"
                                ? "bg-dev-positive/10 text-dev-positive"
                                : status().tone === "blue"
                                  ? "bg-dev-link/10 text-dev-link"
                                  : "bg-dev-card text-dev-muted"
                            }`}
                          >
                            {status().label}
                          </Text>
                        </View>
                        <Text class="pl-6 text-[11px] text-dev-muted">{tagline}</Text>
                      </Button>
                    );
                  })}
                </View>

                {selectedProviders().length > 0 && (
                  <View class="gap-2 pt-1">
                    {selectedProviders().map((inst) => {
                      const cfg = {
                        provider: inst.kind,
                      };
                      const cacheEntry = getCachedModelsForConfig(cfg);
                      const availBadge = availabilityBadge(cacheEntry);
                      const modelList = modelsForConfig(cfg);
                      const chosenModel =
                        modelList.find((m) => m.slug === inst.defaultModel) ?? modelList[0];
                      const chosenEffort =
                        chosenModel.efforts.find((eff) => eff.value === inst.defaultEffort)
                        ?? chosenModel.efforts[0];
                      return (
                        <View class="flex-row flex-wrap items-center gap-2 rounded-xl border border-dev-outline bg-dev-canvas px-3 py-2">
                          <Text class="min-w-[120px] flex-1 text-[11.5px] font-medium text-dev-body">
                            {providers[inst.kind].name} defaults
                            {cacheEntry?.status === "loading" ? " (loading…)" : ""}
                          </Text>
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
                          <Select
                            accessibilityLabel={`Default model for ${providers[inst.kind].name}`}
                            items={modelList.map((m) => ({
                              value: m.slug || "__default__",
                              title: m.label,
                            }))}
                            value={chosenModel.slug || "__default__"}
                            onChange={({ value }) => {
                              if (!value) return;
                              const nextSlug = value === "__default__" ? "" : value;
                              const nextModel = modelList.find((m) => m.slug === nextSlug) ?? modelList[0];
                              updateSelectedProvider(inst.kind, {
                                defaultModel: nextSlug,
                                defaultEffort:
                                  nextModel.efforts.some((e) => e.value === inst.defaultEffort)
                                    ? inst.defaultEffort
                                    : (nextModel.defaultEffort || nextModel.efforts[0]?.value || ""),
                              });
                            }}
                            cover={false}
                            offset={4}
                            popupClass={`${workspaceSurfaceClass} min-w-[200px] rounded-xl p-1.5 shadow-xl`}
                            itemClass="rounded-lg px-2.5 py-1.5 text-[11.5px] text-dev-foreground hover:bg-dev-hover"
                            trigger={(
                              <View class="h-7 flex-row items-center gap-1.5 rounded-md border border-dev-outline bg-dev-panel px-2.5">
                                <Text class="text-[11px] font-medium text-dev-foreground">{chosenModel.label}</Text>
                                <Icon name="chevron" size={10} color={token("dev-caption")} />
                              </View>
                            )}
                          />
                          {chosenModel.efforts.length > 1 && (
                            <Select
                              accessibilityLabel={`Default effort for ${providers[inst.kind].name}`}
                              items={chosenModel.efforts.map((eff) => ({ value: eff.value, title: eff.label }))}
                              value={chosenEffort?.value ?? ""}
                              onChange={({ value }) => { if (value) updateSelectedProvider(inst.kind, { defaultEffort: value }); }}
                              cover={false}
                              offset={4}
                              popupClass={`${workspaceSurfaceClass} min-w-[120px] rounded-xl p-1.5 shadow-xl`}
                              itemClass="rounded-lg px-2.5 py-1.5 text-[11.5px] text-dev-foreground hover:bg-dev-hover"
                              trigger={(
                                <View class="h-7 flex-row items-center gap-1.5 rounded-md border border-dev-outline bg-dev-panel px-2.5">
                                  <Text class="text-[11px] font-medium text-dev-foreground">
                                    {chosenEffort?.label ?? "Default"}
                                  </Text>
                                  <Icon name="chevron" size={10} color={token("dev-caption")} />
                                </View>
                              )}
                            />
                          )}

                        </View>
                      );
                    })}
                  </View>
                )}
              </View>

              <View class="gap-2 border-t border-dev-outline pt-4">
                <View class="gap-0.5">
                  <Text class="text-[13px] font-semibold text-dev-foreground">Storage Folder</Text>
                  <Text class="text-[11.5px] text-dev-subtle">
                    Stores your workspaces, cloned repositories, isolated session checkouts, provider accounts, and local databases.
                  </Text>
                </View>

                <View class="flex-row items-center gap-2">
                  <Input
                    accessibilityLabel="Onboarding storage folder"
                    value={storagePath()}
                    onChange={({ value }) => storagePath.set(value)}
                    placeholder={props.dataDir?.defaultDir || "$HOME/devcroft"}
                    autoCorrect={false}
                    autoCapitalize="none"
                    class={`${monoInputClass} min-w-0 flex-1`}
                  />
                  <Button embedded
                    accessibilityLabel="Browse onboarding storage folder"
                    disabled={storageBusy()}
                    onPress={() => void browseStorageDir()}
                    class={secondaryBtnClass}
                  >
                    <Icon name="folder" size={13} color={token("dev-link")} />
                    <Text class="text-[12px] font-medium text-dev-foreground">Browse…</Text>
                  </Button>
                </View>

                {props.dataDir?.overriddenByEnv ? (
                  <Text class="text-[11px] text-dev-caution">
                    DEVCROFT_DATA_DIR is currently set in your environment ({props.dataDir.activeDir}).
                  </Text>
                ) : props.dataDir?.restartRequired ? (
                  <View class="flex-row flex-wrap items-center justify-between gap-2 rounded-lg border border-dev-positive/35 bg-dev-positive/10 px-3 py-2">
                    <Text class="min-w-0 flex-1 text-[11.5px] text-dev-positive">
                      Restart Devcroft to initialize your profile in {props.dataDir.savedDir}.
                    </Text>
                    <Button embedded
                      accessibilityLabel="Restart for new storage folder"
                      disabled={storageBusy()}
                      onPress={() => void restartForNewStorage()}
                      class="h-7 shrink-0 flex-row items-center gap-1 rounded-md border border-dev-positive/35 bg-dev-positive/10 px-2.5 hover:bg-dev-positive/20"
                    >
                      <Icon name="refresh" size={11} color={token("dev-positive")} />
                      <Text class="text-[11px] font-medium text-dev-positive">Restart &amp; Continue</Text>
                    </Button>
                  </View>
                ) : (
                  <Text class="font-mono text-[10.5px] text-dev-caption">
                    Default: {props.dataDir?.defaultDir || "$HOME/devcroft"}
                  </Text>
                )}

                {storageError() ? <Text role="alert" class="text-[11.5px] text-dev-error">{storageError()}</Text> : null}
                {storageMessage() && !props.dataDir?.restartRequired ? (
                  <Text class="text-[11.5px] text-dev-positive">{storageMessage()}</Text>
                ) : null}
              </View>

              <View class="gap-2 border-t border-dev-outline pt-3">
                <Button embedded
                  accessibilityLabel="Toggle advanced profile options"
                  onPress={() => showAdvanced.update((v) => !v)}
                  class="flex-row items-center gap-1.5 self-start py-1"
                >
                  <Icon name={showAdvanced() ? "chevron" : "right"} size={11} color={token("dev-muted")} />
                  <Text class="text-[11.5px] font-medium text-dev-secondary">
                    Advanced (Git identity, GitHub config &amp; separate accounts)
                  </Text>
                </Button>

                {showAdvanced() && (
                  <View class="gap-3 rounded-xl border border-dev-outline bg-dev-canvas p-3.5">
                    <View class="flex-row flex-wrap gap-3">
                      <View class="min-w-[200px] flex-1 gap-1">
                        <Text class="text-[11px] text-dev-muted">Git Author Name</Text>
                        <Input
                          accessibilityLabel="Onboarding git author name"
                          value={gitAuthorName()}
                          onChange={({ value }) => gitAuthorName.set(value)}
                          placeholder="Jane Doe"
                          class={inputClass}
                        />
                      </View>
                      <View class="min-w-[200px] flex-1 gap-1">
                        <Text class="text-[11px] text-dev-muted">Git Author Email</Text>
                        <Input
                          accessibilityLabel="Onboarding git author email"
                          value={gitAuthorEmail()}
                          onChange={({ value }) => gitAuthorEmail.set(value)}
                          placeholder="jane@example.com"
                          autoCorrect={false}
                          autoCapitalize="none"
                          class={monoInputClass}
                        />
                      </View>
                    </View>

                    <View class="gap-1">
                      <Text class="text-[11px] text-dev-muted">Custom GitHub CLI config folder</Text>
                      <View class="flex-row items-center gap-2">
                        <Input
                          accessibilityLabel="Onboarding GH_CONFIG_DIR"
                          value={ghConfigDir()}
                          onChange={({ value }) => ghConfigDir.set(value)}
                          placeholder="Use existing GitHub CLI sign-in"
                          autoCorrect={false}
                          autoCapitalize="none"
                          class={`${monoInputClass} min-w-0 flex-1`}
                        />
                        <Button embedded
                          accessibilityLabel="Browse GH_CONFIG_DIR"
                          onPress={() => void browseFieldDir("Choose GH_CONFIG_DIR", ghConfigDir(), (dir) => ghConfigDir.set(dir))}
                          class={secondaryBtnClass}
                        >
                          <Text class="text-[11.5px] text-dev-body">Browse…</Text>
                        </Button>
                      </View>
                    </View>

                    <View class="gap-1">
                      <Text class="text-[11px] text-dev-muted">GIT_SSH_COMMAND (optional)</Text>
                      <Input
                        accessibilityLabel="Onboarding GIT_SSH_COMMAND"
                        value={sshCommand()}
                        onChange={({ value }) => sshCommand.set(value)}
                        placeholder="ssh -i ~/.ssh/id_ed25519_work -o IdentitiesOnly=yes"
                        autoCorrect={false}
                        autoCapitalize="none"
                        class={monoInputClass}
                      />
                    </View>

                    <View class="gap-1">
                      <Text class="text-[11px] text-dev-muted">Profile Instructions (AGENTS.md, optional)</Text>
                      <Input
                        accessibilityLabel="Onboarding profile instructions"
                        multiline
                        value={instructionsMd()}
                        onChange={({ value }) => instructionsMd.set(value)}
                        placeholder="Shared coding standards or conventions for this profile…"
                        class="h-20 rounded-lg border border-dev-outline bg-dev-field p-2.5 text-[12px] text-dev-foreground placeholder:text-dev-placeholder"
                      />
                    </View>
                  </View>
                )}
              </View>

              {profileError() ? <Text role="alert" class="text-[12px] text-dev-error">{profileError()}</Text> : null}

              <View class="flex-row items-center justify-between gap-2 pt-1">
                {props.onSkip ? (
                  <Button accessibilityLabel="Skip for now" embedded onPress={props.onSkip} class="h-8 items-center justify-center rounded-lg px-2.5 hover:bg-dev-card">
                    <Text class="text-[12px] text-dev-muted">Skip for now</Text>
                  </Button>
                ) : (
                  <View />
                )}
                <Button embedded
                  accessibilityLabel="Save profile and continue"
                  disabled={!canSaveProfile()}
                  onPress={() => void submitProfileStep()}
                  class={primaryBtnClass}
                >
                  <Text class="text-[12.5px] font-semibold text-dev-on-primary">
                    {profileBusy() ? "Saving Profile…" : "Continue to Workspace"}
                  </Text>
                </Button>
              </View>
            </View>
          </View>
        ) : (
          <View class="gap-4">
            <View class={cardClass}>
              {activeProfile() && (
                <View class="flex-row items-center justify-between gap-2 rounded-xl border border-dev-positive/35 bg-dev-positive/10 px-3 py-2">
                  <View class="min-w-0 flex-1 flex-row items-center gap-2">
                    <Icon name="checkCircle" size={13} color={token("dev-positive")} />
                    <Text class="min-w-0 flex-1 line-clamp-1 text-[12px] text-dev-positive">
                      Profile ready: <Text class="font-semibold text-dev-foreground">{activeProfile()!.name}</Text>
                      {" · "}
                      {activeProfile()!.providerInstances.map((p) => p.displayName).join(", ") || "No providers"}
                    </Text>
                  </View>
                  <Button embedded
                    accessibilityLabel="Back to profile step"
                    onPress={() => step.set("profile")}
                    class="h-6 items-center justify-center rounded-md px-2 hover:bg-dev-positive/20"
                  >
                    <Text class="text-[11px] font-medium text-dev-positive">Edit</Text>
                  </Button>
                </View>
              )}

              <View class="gap-2">
                <Text class="text-[13px] font-semibold text-dev-foreground">Workspace Name</Text>
                <View class="flex-row items-center gap-2.5">
                  <WorkspaceMark
                    initials={workspaceInitials(wsName().trim() || "WS")}
                    color={wsAccent()}
                    size="large"
                  />
                  <Input
                    accessibilityLabel="Onboarding workspace name"
                    value={wsName()}
                    onChange={({ value }) => wsName.set(value)}
                    placeholder="e.g. my-project or platform"
                    readonly={wsBusy()}
                    class={`${inputClass} min-w-0 flex-1`}
                  />
                </View>
                {props.dataDir?.activeDir ? (
                  <View class="min-w-0 flex-row items-center gap-1.5 pl-[46px]">
                    <Icon name="folder" size={11} color={token("dev-caption")} />
                    <Text class="min-w-0 shrink line-clamp-1 font-mono text-[11px] text-dev-caption">
                      {props.dataDir.activeDir}/workspaces/{workspaceSlug(wsName())}
                    </Text>
                  </View>
                ) : null}
                <View class="flex-row items-center gap-1.5 pt-0.5">
                  {workspacePalette.map((color) => (
                    <Button embedded
                      accessibilityLabel={`Select workspace accent ${color}`}
                      selected={wsAccent() === color}
                      onPress={() => wsAccent.set(color)}
                      class="h-5 w-5 items-center justify-center rounded-full border border-transparent selected:border-dev-foreground"
                      style={{ backgroundColor: color }}
                    >
                      <View />
                    </Button>
                  ))}
                </View>
              </View>

              <View class="gap-2 border-t border-dev-outline pt-4">
                <View class="flex-row items-center justify-between gap-2">
                  <Text class="text-[13px] font-semibold text-dev-foreground">Repositories</Text>
                  <Text class="font-mono text-[10.5px] text-dev-subtle">
                    {() => {
                      const statuses = Object.values(cloneStatusByUrl());
                      if (wsBusy() && repos().length > 0) {
                        const done = statuses.filter((s) => s === "completed").length;
                        return `${done} / ${repos().length} cloned`;
                      }
                      return repos().length > 0 ? `${repos().length} added` : "Add 1 or more repos";
                    }}
                  </Text>
                </View>
                <Text class="text-[11.5px] text-dev-subtle">
                  Paste a Git clone URL or browse for a local Git repository folder on your machine.
                </Text>

                <View class="flex-row items-center gap-2">
                  <View class="h-9 min-w-0 flex-1 flex-row items-center gap-2 rounded-lg border border-dev-outline bg-dev-field pl-3 pr-1">
                    <Icon name="link" size={12} color={token("dev-caption")} />
                    <Input
                      accessibilityLabel="Onboarding repository URL"
                      value={repoInput()}
                      onChange={({ value }) => { repoInput.set(value); repoError.set(""); }}
                      submitBehavior="submit"
                      onSubmit={({ text }) => appendRepo(text)}
                      placeholder="git@github.com:org/repo.git or /path/to/repo"
                      autoCorrect={false}
                      autoCapitalize="none"
                      readonly={wsBusy()}
                      class="h-full min-w-0 flex-1 font-mono text-[12px] text-dev-foreground placeholder:text-dev-placeholder"
                    />
                    <Button embedded
                      accessibilityLabel="Add onboarding repository"
                      disabled={wsBusy() || !repoInput().trim()}
                      onPress={() => appendRepo(repoInput())}
                      class="h-7 shrink-0 items-center justify-center rounded-md bg-dev-hover px-2.5 hover:bg-dev-hover disabled:opacity-45"
                    >
                      <Text class="text-[11.5px] font-medium text-dev-body">Add</Text>
                    </Button>
                  </View>
                  <Button embedded
                    accessibilityLabel="Browse local repository"
                    disabled={wsBusy()}
                    onPress={() => void browseLocalRepo()}
                    class={secondaryBtnClass}
                  >
                    <Icon name="folder" size={13} color={token("dev-link")} />
                    <Text class="text-[12px] font-medium text-dev-foreground">Browse…</Text>
                  </Button>
                </View>

                {repoError() ? <Text role="alert" class="text-[11.5px] text-dev-error">{repoError()}</Text> : null}

                {repos().length > 0 ? (
                  <View class="gap-1.5 pt-1">
                    {repos().map((url) => {
                      const label = repoLabelFromLocation(url);
                      const phase = () => cloneStatusByUrl()[url];
                      return (
                        <View
                          class={`min-h-[36px] flex-row items-center gap-2 rounded-lg border pl-2.5 pr-2 ${
                            phase() === "cloning"
                              ? "border-dev-link/35 bg-dev-link/10"
                              : phase() === "completed"
                                ? "border-dev-positive/35 bg-dev-positive/10"
                                : phase() === "failed"
                                  ? "border-dev-negative/35 bg-dev-negative/10"
                                  : "border-dev-outline bg-dev-canvas"
                          }`}
                        >
                          <Icon name="branch" size={12} color={token("dev-link")} />
                          <Text class="shrink-0 font-mono text-[11.5px] font-medium text-dev-foreground">
                            {label}
                          </Text>
                          <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-dev-subtle">{url}</Text>
                          {() => {
                            const current = phase();
                            if (current === "cloning") {
                              return (
                                <View class="h-6 w-6 shrink-0 items-center justify-center">
                                  <Spinner size={14} color={token("dev-link")} label={`Cloning: ${label}`} />
                                </View>
                              );
                            }
                            if (current === "completed") {
                              return (
                                <View
                                  accessibilityLabel={`Cloned: ${label}`}
                                  class="h-6 w-6 shrink-0 items-center justify-center"
                                >
                                  <Icon name="checkCircle" size={14} color={token("dev-positive")} />
                                </View>
                              );
                            }
                            if (current === "failed") {
                              return (
                                <View
                                  accessibilityLabel={`Failed: ${label}`}
                                  class="h-6 w-6 shrink-0 items-center justify-center"
                                >
                                  <Icon name="alert" size={14} color={token("dev-negative")} />
                                </View>
                              );
                            }
                            if (current === "queued") {
                              return (
                                <View
                                  accessibilityLabel={`Queued: ${label}`}
                                  class="h-6 w-6 shrink-0 items-center justify-center"
                                >
                                  <Icon name="clock" size={13} color={token("dev-caption")} />
                                </View>
                              );
                            }
                            return (
                              <IconButton
                                label={`Remove onboarding repository ${url}`}
                                icon="trash"
                                iconSize={12}
                                class="h-6 w-6"
                                disabled={wsBusy()}
                                onPress={() => {
                                  repos.update((list) => list.filter((item) => item !== url));
                                  cloneStatusByUrl.update((prev) => {
                                    const next = { ...prev };
                                    delete next[url];
                                    return next;
                                  });
                                }}
                              />
                            );
                          }}
                        </View>
                      );
                    })}
                  </View>
                ) : (
                  <View class="rounded-lg border border-dashed border-dev-outline bg-dev-canvas px-3 py-2.5">
                    <Text class="text-[11.5px] text-dev-caption">
                      Start with a single repo or group multiple related repositories together in one workspace.
                    </Text>
                  </View>
                )}
              </View>

              {wsError() ? <Text role="alert" class="text-[12px] text-dev-error">{wsError()}</Text> : null}

              <View class="flex-row items-center justify-between gap-2 pt-1">
                {props.onSkip ? (
                  <Button embedded
                    accessibilityLabel="Skip workspace setup"
                    disabled={wsBusy()}
                    onPress={props.onSkip}
                    class="h-8 items-center justify-center rounded-lg px-2.5 hover:bg-dev-card"
                  >
                    <Text class="text-[12px] text-dev-muted">Skip for now</Text>
                  </Button>
                ) : (
                  <View />
                )}
                <Button embedded
                  accessibilityLabel="Create first workspace"
                  disabled={!canCreateWorkspace()}
                  onPress={() => void submitWorkspaceStep()}
                  class={primaryBtnClass}
                >
                  {wsBusy() ? (
                    <Spinner size={13} color={token("primary-foreground")} label="Cloning repositories" />
                  ) : (
                    <Icon name="check" size={13} color={token("primary-foreground")} />
                  )}
                  <Text class="text-[12.5px] font-semibold text-dev-on-primary">
                    {wsBusy() ? "Cloning Repositories…" : "Create Workspace"}
                  </Text>
                </Button>
              </View>
            </View>
          </View>
        )}
      </View>
    </Scroll>
  );
}
