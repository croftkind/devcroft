import { compactConversation, toggleCompactConversation } from "./conversationAppearance";
import { Scroll, View, batch, computed, effect, signal, type ScrollRef, type Signal, type ViewRef } from "nsh";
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
import {
  HostBridge,
  WorkspaceHost,
  type AgentRoleBindingDto,
  type AgentRoleDto,
  type DataDirectoryInfoDto,
  type ProfileDto,
  type ProviderInstanceInputDto,
  type WorkspaceDto,
} from "devcroft-next/native";
import { nextCommandId, shortSha } from "./hostUtils";
import { ProviderLoginDialog, type ProviderLoginTarget } from "./ProviderLoginDialog";
import {
  DEFAULT_AGENT_ROLES,
  DEFAULT_ROUTING_RULES_MD,
  approvalPolicyOptionsForProvider,
  availabilityBadge,
  defaultNetworkAccessForProvider,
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
  resetModelCatalogCache,
  serializeProviderConfigJson,
  type ApprovalPolicyId,
  type ProviderKindId,
} from "./workspaceModels";
import { Icon, IconButton, Spinner, StatusDot, WorkspaceBadge, workspaceSurfaceClass } from "./workspaceUI";
import { EditorIcon, ProviderIcon } from "./BrandIcons";

import { PrWatchRulesSettings } from "./PrWatchRulesSettings";
import { ProviderUsageSettings } from "./ProviderUsageSettings";
import { KeybindingsSettings } from "./navigation/KeybindingsSettings";

export const globalSettingsSectionMeta = [
  { id: "Profiles & Usage", subtitle: "Profile identities and usage limits", icon: "barChart" },
  { id: "Profiles & Providers", subtitle: "Accounts and model defaults", icon: "agents" },
  { id: "Provider Usage", subtitle: "Plans, subscription limits, and token usage by account", icon: "chip" },
  { id: "Appearance", subtitle: "Font size & conversation spacing", icon: "sliders" },
  { id: "Keybindings", subtitle: "Default & Neovim presets, terminal escape & shortcuts", icon: "command" },
  { id: "Data Directory", subtitle: "Workspaces, repos, checkouts & local DBs", icon: "folder" },
] as const;

export const workspaceSettingsSectionMeta = [
  { id: "Workspace & Repos", subtitle: "Attached repos, index & workspace deletion", icon: "grid" },
  { id: "PR Watch Rules", subtitle: "Auto-add & watch rules across repos", icon: "eye" },
] as const;

export const settingsSectionMeta = [
  ...globalSettingsSectionMeta,
  ...workspaceSettingsSectionMeta,
] as const;

export type SettingsSectionId = (typeof settingsSectionMeta)[number]["id"];
export const settingsSections = settingsSectionMeta.map(({ id }) => id);

const cardClass = "gap-4 rounded-xl border border-[#24242b] bg-[#111115] p-4";
const inputClass = "h-9 rounded-lg border border-dev-outline bg-dev-field px-3 text-[12.5px] text-dev-foreground placeholder:text-dev-placeholder focus:border-dev-focus";
const monoInputClass = "h-9 rounded-lg border border-dev-outline bg-dev-field px-3 font-mono text-[12px] text-dev-body placeholder:text-dev-placeholder focus:border-dev-focus";
const labelClass = "text-[11.5px] font-medium text-[#b5b5c2]";
const secondaryBtnClass = "h-8 shrink-0 flex-row items-center justify-center gap-1.5 rounded-lg border border-dev-field-outline bg-[#17171d] px-3 hover:bg-[#22222c] disabled:opacity-45";
const primaryBtnClass = "h-8 shrink-0 flex-row items-center justify-center gap-1.5 rounded-lg bg-dev-foreground px-3.5 hover:bg-white disabled:opacity-45";
const dangerBtnClass = "h-8 shrink-0 flex-row items-center justify-center gap-1.5 rounded-lg border border-[#612d31] bg-[#2a1518] px-3 hover:bg-[#3a1c20] disabled:opacity-45";

type RoleBindingValue = {
  model: string;
  effort: string;
};

type EditableAgentRole = {
  id: string;
  name: Signal<string>;
  description: Signal<string>;
};

let nextEditableRoleSeq = 1;
function makeEditableRole(name = "", description = ""): EditableAgentRole {
  return {
    id: `role-${nextEditableRoleSeq++}`,
    name: signal(name),
    description: signal(description),
  };
}

type EditableMcpServer = {
  id: string;
  name: Signal<string>;
  enabled: Signal<boolean>;
  transport: Signal<"stdio" | "http">;
  command: Signal<string>;
  argsText: Signal<string>;
  url: Signal<string>;
  envText: Signal<string>;
};

let nextEditableMcpSeq = 1;
function makeEditableMcpServer(partial?: {
  name?: string;
  enabled?: boolean;
  transport?: "stdio" | "http";
  command?: string;
  argsText?: string;
  url?: string;
  envText?: string;
}): EditableMcpServer {
  return {
    id: `mcp-${nextEditableMcpSeq++}`,
    name: signal(partial?.name ?? ""),
    enabled: signal(partial?.enabled ?? true),
    transport: signal(partial?.transport ?? "stdio"),
    command: signal(partial?.command ?? ""),
    argsText: signal(partial?.argsText ?? ""),
    url: signal(partial?.url ?? ""),
    envText: signal(partial?.envText ?? ""),
  };
}

function parseMcpServersJson(raw?: string): EditableMcpServer[] {
  if (!raw || !raw.trim()) return [];
  try {
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter((item): item is Record<string, unknown> => Boolean(item && typeof item === "object"))
      .map((item) => {
        const isHttp = typeof item.url === "string" && item.url.trim().length > 0;
        const kvObj = (isHttp ? item.http_headers : item.env) as Record<string, unknown> | undefined;
        const envText = kvObj && typeof kvObj === "object"
          ? Object.entries(kvObj)
              .map(([k, v]) => `${k}=${String(v ?? "")}`)
              .join("\n")
          : "";
        return makeEditableMcpServer({
          name: typeof item.name === "string" ? item.name : "",
          enabled: item.enabled !== false,
          transport: isHttp ? "http" : "stdio",
          command: typeof item.command === "string" ? item.command : "",
          argsText: Array.isArray(item.args) ? formatMcpArgsText(item.args.map(String)) : "",
          url: typeof item.url === "string" ? item.url : "",
          envText,
        });
      });
  } catch {
    return [];
  }
}

function serializeMcpServersJson(servers: EditableMcpServer[]): string {
  const payload = servers
    .filter((s) => s.name().trim().length > 0 || s.command().trim().length > 0 || s.url().trim().length > 0)
    .map((s) => {
      const kv: Record<string, string> = {};
      for (const line of s.envText().split(/\r?\n/)) {
        const trimmed = line.trim();
        if (!trimmed) continue;
        const eq = trimmed.indexOf("=");
        if (eq > 0) {
          kv[trimmed.slice(0, eq).trim()] = trimmed.slice(eq + 1).trim();
        }
      }
      if (s.transport() === "http") {
        return {
          name: s.name().trim(),
          enabled: s.enabled(),
          url: s.url().trim(),
          http_headers: kv,
        };
      }
      const args = parseMcpArgsText(s.argsText());
      return {
        name: s.name().trim(),
        enabled: s.enabled(),
        command: s.command().trim(),
        args,
        env: kv,
      };
    });
  return JSON.stringify(payload);
}

type EditableInstance = {
  providerInstanceId: string;
  provider: ProviderKindId;
  displayName: string;
  defaultModel: string;
  defaultEffort: string;
  approvalPolicy: ApprovalPolicyId;
  networkAccess: boolean;
  extraConfig: Record<string, unknown>;
  roleBindings: Record<string, RoleBindingValue>;
};

type GitHubConfigMode = "default" | "managed" | "custom";
const githubConfigOptions = [
  { value: "default", title: "Use existing GitHub CLI sign-in" },
  { value: "managed", title: "Use a separate sign-in" },
  { value: "custom", title: "Use a custom config folder" },
];

function githubConfigMode(profile: ProfileDto): GitHubConfigMode {
  return profile.useManagedGithubConfig ? "managed" : profile.ghConfigDir ? "custom" : "default";
}

function makeInstance(kind: ProviderKindId): EditableInstance {
  const firstModel = modelsForProviderKind(kind)[0];
  const defaultEffort = firstModel.defaultEffort
    || firstModel.efforts.find((eff) => eff.value === "high")?.value
    || firstModel.efforts[0]?.value
    || "";
  return {
    providerInstanceId: "",
    provider: kind,
    displayName: providers[kind].name,
    defaultModel: firstModel.slug,
    defaultEffort,
    approvalPolicy: "on-request",
    networkAccess: defaultNetworkAccessForProvider(kind),
    extraConfig: {},
    roleBindings: {},
  };
}

function roleBindingsToMap(
  roles: EditableAgentRole[],
  bindings?: AgentRoleBindingDto[],
): Record<string, RoleBindingValue> {
  const map: Record<string, RoleBindingValue> = {};
  const roleIdByName = new Map<string, string>();
  for (const r of roles) {
    const key = r.name().trim().toLowerCase();
    if (key) roleIdByName.set(key, r.id);
  }
  for (const b of bindings ?? []) {
    const roleId = roleIdByName.get(b.role.trim().toLowerCase());
    if (!roleId) continue;
    map[roleId] = { model: b.model ?? "", effort: b.effort ?? "" };
  }
  return map;
}

export function SettingsView(props: {
  section: SettingsSectionId;
  onSectionChange: (section: SettingsSectionId) => void;
  dataDir: DataDirectoryInfoDto | null;
  profiles: ProfileDto[];
  workspace: WorkspaceDto | null;
  onDataDirChanged: (info: DataDirectoryInfoDto) => void;
  onProfilesChanged: () => Promise<void>;
  onWorkspaceChanged: (ws: WorkspaceDto) => void;
  onWorkspaceDeleted: (workspaceId: string) => Promise<void>;
  onAddPullRequest?: () => void;
}) {
  // --- Data directory state ---
  const dataDirInput = signal(props.dataDir?.savedDir || props.dataDir?.activeDir || "");
  const dataDirPending = signal(false);
  const dataDirMessage = signal("");
  const dataDirError = signal("");

  effect(() => {
    const info = props.dataDir;
    if (info) {
      dataDirInput.set(info.savedDir || info.activeDir);
    }
  });

  const saveDataDir = async (nextDir: string) => {
    if (dataDirPending()) return;
    dataDirPending.set(true);
    dataDirError.set("");
    dataDirMessage.set("");
    try {
      const updated = await HostBridge.setDataDirectory(nextDir.trim());
      props.onDataDirChanged(updated);
      dataDirInput.set(updated.savedDir || updated.activeDir);
      dataDirMessage.set(
        updated.restartRequired
          ? "Saved. Restart the host and app to switch to the new folder."
          : "Storage folder saved.",
      );
    } catch (err) {
      dataDirError.set(err instanceof Error ? err.message : String(err));
    } finally {
      dataDirPending.set(false);
    }
  };

  const browseDataDir = async () => {
    if (dataDirPending()) return;
    dataDirError.set("");
    dataDirMessage.set("");
    try {
      const initial = dataDirInput().trim() || props.dataDir?.activeDir || props.dataDir?.defaultDir || "";
      const picked = await HostBridge.pickDirectory("Choose Devcroft Next Data Directory", initial);
      if (!picked) return;
      dataDirInput.set(picked);
      await saveDataDir(picked);
    } catch (err) {
      dataDirError.set(err instanceof Error ? err.message : String(err));
    }
  };

  const restartHostAndApp = async () => {
    dataDirPending.set(true);
    dataDirError.set("");
    try {
      await HostBridge.stopHost();
      Application.restart();
    } catch (err) {
      dataDirError.set(err instanceof Error ? err.message : String(err));
      dataDirPending.set(false);
    }
  };

  // --- Profile editor state ---
  const selectedProfileId = signal<string | "__new__">(props.profiles[0]?.profileId ?? "__new__");
  const profileName = signal("");
  const ghConfigDir = signal("");
  const githubMode = signal<GitHubConfigMode>("default");
  const gitAdvanced = signal(false);
  const githubStatus = signal("");
  const githubStatusVersion = signal(0);
  const gitAuthorName = signal("");
  const gitAuthorEmail = signal("");
  const sshCommand = signal("");
  const githubHost = signal("");
  const gitSigningFormat = signal("");
  const gitSigningKey = signal("");
  const skillsDir = signal("");
  const instructionsMd = signal("");
  const agentRoles = signal<EditableAgentRole[]>(
    DEFAULT_AGENT_ROLES.map((r) => makeEditableRole(r.name, r.description)),
  );
  const routingRulesMd = signal("");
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
        agentRoles.set(DEFAULT_AGENT_ROLES.map((r) => makeEditableRole(r.name, r.description)));
        routingRulesMd.set("");
        mcpServers.set([]);
        instances.set([makeInstance("codex")]);
      });
      return;
    }
    const found = props.profiles.find((p) => p.profileId === id);
    if (!found) return;
    const loadedRoles = (found.agentRoles ?? []).map((r) => makeEditableRole(r.name, r.description));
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
      agentRoles.set(loadedRoles);
      routingRulesMd.set(found.routingRulesMd ?? "");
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
                roleBindings: roleBindingsToMap(loadedRoles, inst.roleBindings),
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

  effect(() => {
    githubStatusVersion();
    const profileId = selectedProfileId();
    if (props.section !== "Profiles & Providers" || !savedGitHubConfig()) {
      githubStatus.set("");
      return;
    }
    let active = true;
    githubStatus.set("Checking GitHub sign-in…");
    void HostBridge.getGitHubAccount(profileId).then(
      (login) => { if (active) githubStatus.set(login ? `Signed in as ${login}` : "Sign-in required"); },
      (error) => { if (active) githubStatus.set(String(error)); },
    );
    return () => { active = false; };
  });

  const updateInstance = (index: number, patch: Partial<EditableInstance>) => {
    instances.update((list) => list.map((item, i) => (i === index ? { ...item, ...patch } : item)));
  };

  const updateInstanceRoleBinding = (
    index: number,
    roleId: string,
    patch: Partial<RoleBindingValue>,
  ) => {
    if (!roleId) return;
    instances.update((list) =>
      list.map((item, i) => {
        if (i !== index) return item;
        const prev = item.roleBindings[roleId] ?? { model: "", effort: "" };
        const next = { ...prev, ...patch };
        const nextMap = { ...item.roleBindings };
        if (!next.model.trim() && !next.effort.trim()) {
          delete nextMap[roleId];
        } else {
          nextMap[roleId] = next;
        }
        return { ...item, roleBindings: nextMap };
      }),
    );
  };

  const removeAgentRole = (roleId: string) => {
    agentRoles.update((list) => list.filter((role) => role.id !== roleId));
    instances.update((list) =>
      list.map((inst) => {
        if (!(roleId in inst.roleBindings)) return inst;
        const nextBindings = { ...inst.roleBindings };
        delete nextBindings[roleId];
        return { ...inst, roleBindings: nextBindings };
      }),
    );
  };

  const browseProfileDir = async (title: string, current: string, onPicked: (dir: string) => void) => {
    try {
      const picked = await HostBridge.pickDirectory(title, current);
      if (picked) onPicked(picked);
    } catch (err) {
      profileError.set(err instanceof Error ? err.message : String(err));
    }
  };

  effect(() => {
    if (props.section !== "Profiles & Providers") return;
    for (const inst of instances()) {
      if (inst.provider !== "codex") continue;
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
      const currentRoles = agentRoles();
      const payloadRoles: AgentRoleDto[] = currentRoles
        .map((role) => ({ name: role.name().trim(), description: role.description().trim() }))
        .filter((role) => role.name.length > 0);
      const roleNameById = new Map<string, string>();
      for (const role of currentRoles) {
        const trimmed = role.name().trim();
        if (trimmed) roleNameById.set(role.id, trimmed);
      }
      const payloadInstances: ProviderInstanceInputDto[] = instances().map((inst) => {
        const roleBindings: AgentRoleBindingDto[] = [];
        for (const [roleId, binding] of Object.entries(inst.roleBindings)) {
          const roleName = roleNameById.get(roleId);
          if (!roleName) continue;
          if (!binding.model.trim() && !binding.effort.trim()) continue;
          roleBindings.push({
            role: roleName,
            model: binding.model.trim(),
            effort: binding.effort.trim(),
          });
        }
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
          roleBindings,
        };
      });
      const saved = await HostBridge.upsertProfile(
        nextCommandId("profile"),
        selectedProfileId() === "__new__" ? "" : selectedProfileId(),
        profileName().trim(),
        githubMode() === "custom" ? ghConfigDir().trim() : "",
        gitAuthorName().trim(),
        gitAuthorEmail().trim(),
        sshCommand().trim(),
        instructionsMd(),
        skillsDir().trim(),
        payloadInstances,
        githubMode() === "managed",
        payloadRoles,
        routingRulesMd(),
        githubHost().trim(),
        gitSigningFormat().trim(),
        gitSigningKey().trim(),
        serializeMcpServersJson(mcpServers()),
      );
      resetModelCatalogCache();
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
      await HostBridge.deleteProfile(nextCommandId("del-profile"), id);
      resetModelCatalogCache();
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
  type PendingRepoClone = {
    id: string;
    workspaceId: string;
    repoName: string;
    cloneUrl: string;
    status: "cloning" | "failed";
    error?: string;
  };
  const newRepoUrl = signal("");
  const pendingClones = signal<PendingRepoClone[]>([]);
  const wsPending = signal(false);
  const wsError = signal("");
  const wsMessage = signal("");
  const confirmDeleteWs = signal(false);
  const wsEditId = signal("");
  const wsEditName = signal("");
  const wsEditProfileId = signal("");
  const wsEditRoutingJson = signal("{}");

  effect(() => {
    const ws = props.workspace;
    if (!ws) return;
    if (wsEditId() !== ws.summary.workspaceId) {
      batch(() => {
        wsEditId.set(ws.summary.workspaceId);
        wsEditName.set(ws.summary.name);
        wsEditProfileId.set(ws.summary.profileId);
        wsEditRoutingJson.set(ws.routingRulesJson || "{}");
      });
    }
  });

  const saveWorkspaceSettings = async () => {
    const ws = props.workspace;
    if (!ws || wsPending()) return;
    const nextName = wsEditName().trim();
    if (!nextName) {
      wsError.set("Workspace name is required.");
      return;
    }
    const nextProfileId = wsEditProfileId() || ws.summary.profileId;
    const rawRouting = wsEditRoutingJson().trim() || "{}";
    try {
      const parsed = JSON.parse(rawRouting);
      if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
        wsError.set("Routing rules must be a JSON object.");
        return;
      }
    } catch (err) {
      wsError.set(`Invalid routing rules JSON: ${err instanceof Error ? err.message : String(err)}`);
      return;
    }
    wsPending.set(true);
    wsError.set("");
    wsMessage.set("");
    try {
      const updated = await WorkspaceHost.update(
        nextCommandId("update-ws"),
        ws.summary.workspaceId,
        nextName,
        nextProfileId,
        rawRouting,
      );
      props.onWorkspaceChanged(updated);
      await props.onProfilesChanged();
      wsMessage.set("Workspace settings saved.");
    } catch (err) {
      wsError.set(err instanceof Error ? err.message : String(err));
    } finally {
      wsPending.set(false);
    }
  };

  const inferRepoName = (rawUrl: string) => {
    const trimmed = rawUrl.trim().replace(/[\\/]+$/, "");
    const lastSegment = trimmed.split(/[/:\\]/).pop() ?? trimmed;
    return lastSegment.replace(/\.git$/i, "") || trimmed;
  };

  const startRepoClone = (wsId: string, url: string, existingId?: string) => {
    const repoName = inferRepoName(url);
    const cloneId = existingId ?? nextCommandId("clone");
    wsError.set("");
    wsMessage.set("");
    if (existingId) {
      pendingClones.update((list) =>
        list.map((item) => (item.id === existingId ? { ...item, status: "cloning", error: undefined } : item)),
      );
    } else {
      pendingClones.update((list) => [
        ...list,
        { id: cloneId, workspaceId: wsId, repoName, cloneUrl: url, status: "cloning" },
      ]);
    }

    void WorkspaceHost.addRepo(nextCommandId("add-repo"), wsId, url).then(
      (updated) => {
        pendingClones.update((list) => list.filter((item) => item.id !== cloneId));
        if (props.workspace?.summary.workspaceId === wsId) {
          props.onWorkspaceChanged(updated);
          wsMessage.set(`Repository "${repoName}" cloned and attached.`);
        }
      },
      (err) => {
        const message = err instanceof Error ? err.message : String(err);
        pendingClones.update((list) =>
          list.map((item) => (item.id === cloneId ? { ...item, status: "failed", error: message } : item)),
        );
      },
    );
  };

  const addRepo = () => {
    const ws = props.workspace;
    const url = newRepoUrl().trim();
    if (!ws || !url) return;
    const wsId = ws.summary.workspaceId;
    const repoName = inferRepoName(url);
    const alreadyCloning = pendingClones().some(
      (item) =>
        item.workspaceId === wsId
        && item.status === "cloning"
        && (item.cloneUrl === url || item.repoName.toLowerCase() === repoName.toLowerCase()),
    );
    if (alreadyCloning) {
      wsError.set(`"${repoName}" is already being cloned.`);
      return;
    }
    newRepoUrl.set("");
    startRepoClone(wsId, url);
  };

  const dismissPendingClone = (id: string) => {
    pendingClones.update((list) => list.filter((item) => item.id !== id));
  };

  const removeRepo = async (repoId: string, repoName: string) => {
    const ws = props.workspace;
    if (!ws || wsPending()) return;
    wsPending.set(true);
    wsError.set("");
    wsMessage.set("");
    try {
      const updated = await WorkspaceHost.removeRepo(nextCommandId("rm-repo"), ws.summary.workspaceId, repoId);
      props.onWorkspaceChanged(updated);
      wsMessage.set(`Removed repository "${repoName}".`);
    } catch (err) {
      wsError.set(String(err));
    } finally {
      wsPending.set(false);
    }
  };

  const refreshRepoIndex = async () => {
    const ws = props.workspace;
    if (!ws || wsPending()) return;
    wsPending.set(true);
    wsError.set("");
    wsMessage.set("");
    try {
      const updated = await WorkspaceHost.refreshRepoIndex(nextCommandId("refresh-index"), ws.summary.workspaceId);
      props.onWorkspaceChanged(updated);
      wsMessage.set("Repository index refreshed.");
    } catch (err) {
      wsError.set(String(err));
    } finally {
      wsPending.set(false);
    }
  };

  const deleteWorkspace = async () => {
    const ws = props.workspace;
    if (!ws || wsPending()) return;
    wsPending.set(true);
    wsError.set("");
    try {
      await WorkspaceHost.delete(nextCommandId("del-ws"), ws.summary.workspaceId);
      confirmDeleteWs.set(false);
      await props.onWorkspaceDeleted(ws.summary.workspaceId);
    } catch (err) {
      wsError.set(String(err));
    } finally {
      wsPending.set(false);
    }
  };

  const currentMeta = () => settingsSectionMeta.find(({ id }) => id === props.section) ?? settingsSectionMeta[0];
  const hasWorkspace = computed(() => !!props.workspace);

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
        class="min-h-0 flex-1 border border-transparent bg-[#0a0a0c]"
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
      <View class="w-full max-w-[780px] gap-3.5">
        {props.section !== "PR Watch Rules" && (
          <View class="gap-1 pr-8">
            <Text class="text-[16px] font-semibold text-[#f1f1f5]">{currentMeta().id}</Text>
            <Text class="text-[12px] text-dev-subtle">{props.section === "Profiles & Usage" && props.profiles.length ? props.profiles.map((profile) => profile.name).join(" & ") + " identities" : currentMeta().subtitle}</Text>
          </View>
        )}

        {() => props.section === "Data Directory" ? (
          <View class="gap-4">
            {props.dataDir?.overriddenByEnv && (
              <View class="flex-row items-start gap-2.5 rounded-xl border border-[#5f471c] bg-[#241b0d] px-3.5 py-2.5">
                <View class="pt-0.5"><Icon name="alert" size={14} color="#f0b649" /></View>
                <View class="min-w-0 flex-1 gap-0.5">
                  <Text class="text-[12px] font-medium text-[#f5d28c]">
                    Overridden by DEVCROFT_NEXT_DATA_DIR
                  </Text>
                  <Text class="text-[11.5px] leading-[17px] text-[#dfc28a]">
                    The running host is currently using {props.dataDir.activeDir}. Any folder you choose below is saved for when that environment variable is unset.
                  </Text>
                </View>
              </View>
            )}

            <View class={cardClass}>
              <View class="gap-1">
                <Text class="text-[13px] font-semibold text-dev-foreground">Storage Folder</Text>
                <Text class="text-[12px] leading-[18px] text-dev-muted">
                  Where Devcroft Next stores your local SQLite databases, cloned workspace repositories, isolated session checkouts, and host logs. Changing this folder switches storage after restart without moving existing files.
                </Text>
              </View>

              <View class="gap-1.5">
                <View class="flex-row items-center gap-2">
                  <Input
                    accessibilityLabel="Data directory path"
                    value={dataDirInput()}
                    onChange={({ value }) => dataDirInput.set(value)}
                    placeholder={props.dataDir?.defaultDir || "/Users/you/Documents/DevcroftNext"}
                    autoCorrect={false}
                    autoCapitalize="none"
                    class={`${monoInputClass} min-w-0 flex-1`}
                  />
                  <Button
                    accessibilityLabel="Choose data directory"
                    disabled={dataDirPending()}
                    onPress={() => void browseDataDir()}
                    class={secondaryBtnClass}
                  >
                    <Icon name="folder" size={13} color="#8ab4fb" />
                    <Text class="text-[12px] font-medium text-[#e4e4ec]">Browse…</Text>
                  </Button>
                </View>
                <Text class="font-mono text-[10.5px] text-[#6d6d7b]">
                  Default: {props.dataDir?.defaultDir || "platform default"} · Must stay separate from stable Devcroft's data folder.
                </Text>
                {props.dataDir?.activeDir ? (
                  <Text class="font-mono text-[10.5px] text-[#6d6d7b]">
                    Host log: {props.dataDir.activeDir}/logs/host.log
                  </Text>
                ) : null}
              </View>

              {props.dataDir?.restartRequired && !props.dataDir?.overriddenByEnv && (
                <View class="gap-1 rounded-lg border border-[#2d4a3c] bg-[#102019] px-3 py-2.5">
                  <Text class="text-[11.5px] font-medium text-[#82dfb0]">Restart required to apply new folder</Text>
                  <Text class="font-mono text-[11px] text-[#9dc4b0]">
                    Currently running in: {props.dataDir.activeDir}
                  </Text>
                  <Text class="font-mono text-[11px] text-[#c7edd9]">
                    After restart: {props.dataDir.savedDir || props.dataDir.defaultDir}
                  </Text>
                </View>
              )}

              {dataDirError() ? (
                <Text role="alert" class="text-[12px] text-dev-error">{dataDirError()}</Text>
              ) : null}
              {dataDirMessage() ? (
                <Text class="text-[12px] text-[#6cd09d]">{dataDirMessage()}</Text>
              ) : null}

              <View class="flex-row flex-wrap items-center gap-2">
                <Button
                  accessibilityLabel="Save data directory"
                  disabled={
                    dataDirPending() ||
                    !dataDirInput().trim() ||
                    dataDirInput().trim() === (props.dataDir?.savedDir || props.dataDir?.activeDir || "")
                  }
                  onPress={() => void saveDataDir(dataDirInput())}
                  class={primaryBtnClass}
                >
                  <Text class="text-[12px] font-semibold text-dev-on-primary">
                    {dataDirPending() ? "Saving…" : "Save Path"}
                  </Text>
                </Button>
                <Button
                  accessibilityLabel="Reset data directory to default"
                  disabled={dataDirPending() || !props.dataDir?.savedDir}
                  onPress={() => void saveDataDir("")}
                  class={secondaryBtnClass}
                >
                  <Text class="text-[12px] font-medium text-[#d4d4de]">Reset to Default</Text>
                </Button>
                {props.dataDir?.restartRequired && (
                  <Button
                    accessibilityLabel="Restart host and app"
                    disabled={dataDirPending()}
                    onPress={() => void restartHostAndApp()}
                    class="h-8 shrink-0 flex-row items-center justify-center gap-1.5 rounded-lg border border-[#325b47] bg-[#142a1f] px-3 hover:bg-[#1a3829]"
                  >
                    <Icon name="refresh" size={12} color="#6cd09d" />
                    <Text class="text-[12px] font-medium text-[#82dfb0]">Restart Host &amp; App</Text>
                  </Button>
                )}
              </View>
            </View>
          </View>
        ) : props.section === "Appearance" ? (
          <View class="gap-4">
            <View class={cardClass}>
              <View class="flex-row items-center justify-between gap-3">
                <View class="min-w-0 flex-1 gap-1">
                  <Text class="text-[13px] font-semibold text-dev-foreground">Compact conversation view</Text>
                  <Text class="text-[12px] text-dev-muted">Reduce spacing between messages in all conversations.</Text>
                </View>
                <Button
                  accessibilityLabel="Compact conversation view"
                  selected={compactConversation()}
                  onPress={toggleCompactConversation}
                  class="h-8 justify-center rounded-lg border border-dev-field-outline bg-dev-panel px-3"
                >
                  <Text class="text-[12px] text-dev-foreground">{compactConversation() ? "On" : "Off"}</Text>
                </Button>
              </View>
            </View>
            <View class={cardClass}>
              <View class="flex-row items-start justify-between gap-3">
                <View class="min-w-0 flex-1 gap-1">
                  <Text class="text-[13px] font-semibold text-dev-foreground">App Font Size</Text>
                  <Text class="text-[12px] leading-[18px] text-dev-muted">
                    Scale text across the interface, chats, code editors, diffs, and terminals. You can also use ⌘+, ⌘-, and ⌘0 anytime.
                  </Text>
                </View>
                <View class="flex-row items-center gap-1.5">
                  <Button
                    accessibilityLabel="Decrease font size"
                    disabled={!canDecreaseFontScale()}
                    onPress={() => stepAppFontScale(-1)}
                    class="h-8 w-8 items-center justify-center rounded-lg border border-dev-field-outline bg-[#17171d] hover:bg-[#22222c] disabled:opacity-40"
                  >
                    <Text class="font-mono text-[13px] font-semibold text-[#e4e4ec]">−</Text>
                  </Button>
                  <View class="h-8 min-w-[58px] items-center justify-center rounded-lg border border-[#262630] bg-[#0d0d11] px-2">
                    <Text class="font-mono text-[12px] font-semibold text-dev-foreground">
                      {appFontSize()}px
                    </Text>
                  </View>
                  <Button
                    accessibilityLabel="Increase font size"
                    disabled={!canIncreaseFontScale()}
                    onPress={() => stepAppFontScale(1)}
                    class="h-8 w-8 items-center justify-center rounded-lg border border-dev-field-outline bg-[#17171d] hover:bg-[#22222c] disabled:opacity-40"
                  >
                    <Text class="font-mono text-[13px] font-semibold text-[#e4e4ec]">+</Text>
                  </Button>
                  <Button
                    accessibilityLabel="Reset font size"
                    disabled={appFontPreset().id === "default"}
                    onPress={() => resetAppFontScale()}
                    class={secondaryBtnClass}
                  >
                    <Text class="text-[12px] font-medium text-[#d4d4de]">Reset</Text>
                  </Button>
                </View>
              </View>

              <View class="flex-row flex-wrap gap-2">
                {FONT_SCALE_PRESETS.map((preset) => {
                  const active = () => appFontPreset().id === preset.id;
                  return (
                    <Button
                      accessibilityLabel={`Font size preset: ${preset.label}`}
                      selected={active()}
                      onPress={() => setAppFontPreset(preset.id)}
                      class="min-w-[100px] flex-1 gap-0.5 rounded-lg border border-[#262630] bg-[#0e0e12] px-3 py-2 hover:bg-[#16161d] selected:border-dev-cursor selected:bg-[#142038]"
                    >
                      <Text class={`text-[12px] font-semibold ${active() ? "text-[#f2f5ff]" : "text-[#d4d4de]"}`}>
                        {preset.label}
                      </Text>
                      <Text class={`font-mono text-[11px] ${active() ? "text-[#8cb4ff]" : "text-dev-subtle"}`}>
                        {preset.baseSize}px
                      </Text>
                    </Button>
                  );
                })}
              </View>

              <View class="gap-2 rounded-lg border border-[#23232c] bg-dev-field p-3">
                <Text class="text-[11px] font-semibold uppercase tracking-wide text-dev-subtle">Preview</Text>
                <Text class="text-[13px] font-semibold text-dev-foreground">
                  Migrate CreateEphemeralDashboardToken RPC to cluster-service
                </Text>
                <Text class="text-[12px] leading-[18px] text-[#b4b4c2]">
                  Reviewing pull requests, reading agent transcripts, and editing files will use this text scale across all workspaces.
                </Text>
                <Text class="font-mono text-[12px] text-[#7ea9f4]">
                  fn seal_cookie(cluster_id: &amp;str, ttl: Duration) -&gt; Result&lt;String&gt;
                </Text>
              </View>
            </View>

            <View class={cardClass}>
              <View class="gap-1">
                <Text class="text-[13px] font-semibold text-dev-foreground">Preferred External Editor</Text>
                <Text class="text-[12px] leading-[18px] text-dev-muted">
                  Used by "Open in Editor" buttons in Session Editor, Session Diff, and Session Inspector.
                </Text>
              </View>

              <View class="flex-row flex-wrap gap-2">
                {EXTERNAL_EDITOR_PRESETS.map((preset) => {
                  const active = () => externalEditorPreset() === preset;
                  return (
                    <Button
                      accessibilityLabel={`External editor preset: ${preset}`}
                      selected={active()}
                      onPress={() => setExternalEditorPreset(preset)}
                      class="min-w-[110px] flex-1 flex-row items-center justify-center gap-1.5 rounded-lg border border-[#262630] bg-[#0e0e12] px-3 py-2 hover:bg-[#16161d] selected:border-dev-cursor selected:bg-[#142038]"
                    >
                      <EditorIcon editor={preset === "Custom" ? externalEditorCustomTarget() : preset} size={15} />
                      <Text class={`text-[12px] font-semibold ${active() ? "text-[#f2f5ff]" : "text-[#d4d4de]"}`}>
                        {preset}
                      </Text>
                    </Button>
                  );
                })}
              </View>

              {externalEditorPreset() === "Custom" && (
                <View class="gap-1.5">
                  <Text class="text-[11px] font-medium text-[#b8b8c6]">Custom App Name or CLI Binary</Text>
                  <Input
                    accessibilityLabel="Custom external editor target"
                    value={externalEditorCustomTarget()}
                    onChange={({ value }) => setExternalEditorCustomTarget(value)}
                    placeholder="e.g. Windsurf, Sublime Text, /usr/local/bin/nvim"
                    autoCorrect={false}
                    autoCapitalize="none"
                    class={monoInputClass}
                  />
                </View>
              )}
            </View>
          </View>
        ) : props.section === "Keybindings" ? (
          <KeybindingsSettings />
        ) : props.section === "Profiles & Usage" ? (
          <ProviderUsageSettings profiles={props.profiles} onEditProfile={(id) => {
            loadProfileForm(id);
            props.onSectionChange("Profiles & Providers");
          }} />
        ) : props.section === "Provider Usage" ? (
          <ProviderUsageSettings profiles={props.profiles} />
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
                onPress={() => loadProfileForm("__new__")}
                class="h-8 flex-row items-center gap-1.5 rounded-lg border border-dashed border-[#363642] bg-[#111116] px-3 hover:bg-dev-card selected:border-[#60b990]"
              >
                <Icon name="plus" size={12} color="#6cd09d" />
                <Text class="text-[12px] font-medium text-[#d8d8e2]">New Profile</Text>
              </Button>
            </View>

            <View class={cardClass}>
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
                <View class="min-w-0 flex-1 gap-1.5">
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

              <View class="gap-2.5 border-t border-[#22222a] pt-3">
                <View class="flex-row items-start justify-between gap-3">
                  <View class="min-w-0 flex-1 gap-0.5">
                    <Text class="text-[12.5px] font-semibold text-[#efeff4]">Agent Roles</Text>
                    <Text class="text-[11px] leading-[16px] text-dev-caption">
                      Named purposes bound to per-provider models &amp; effort below. Unbound roles inherit Main&apos;s model/effort.
                    </Text>
                  </View>
                  <View class="shrink-0 flex-row items-center gap-1.5">
                    <Button
                      accessibilityLabel="Reset default agent roles"
                      onPress={() => agentRoles.set(DEFAULT_AGENT_ROLES.map((r) => makeEditableRole(r.name, r.description)))}
                      class="h-6 flex-row items-center gap-1 rounded-md border border-dev-field-outline bg-[#16161c] px-2 hover:bg-[#21212a]"
                    >
                      <Text class="text-[10.5px] text-[#b8b8c6]">Defaults</Text>
                    </Button>
                    <Button
                      accessibilityLabel="Add agent role"
                      onPress={() => agentRoles.update((list) => [...list, makeEditableRole()])}
                      class="h-6 flex-row items-center gap-1 rounded-md border border-dev-field-outline bg-[#16161c] px-2 hover:bg-[#21212a]"
                    >
                      <Icon name="plus" size={10} color="#6cd09d" />
                      <Text class="text-[10.5px] text-[#d4d4de]">Add Role</Text>
                    </Button>
                  </View>
                </View>

                {agentRoles().length === 0 ? (
                  <Text class="text-[11px] text-dev-subtle">
                    No roles defined. Click Defaults or Add Role to configure presets like worker or expert-reviewer.
                  </Text>
                ) : (
                  <View class="gap-1.5">
                    {agentRoles().map((role, roleIdx) => (
                      <View class="flex-row items-center gap-2">
                        <Input
                          accessibilityLabel={`Agent role name ${roleIdx + 1}`}
                          value={role.name()}
                          onChange={({ value }) => role.name.set(value)}
                          placeholder="e.g. worker"
                          autoCorrect={false}
                          autoCapitalize="none"
                          class="h-8 w-[156px] shrink-0 rounded-md border border-[#282832] bg-[#121217] px-2 font-mono text-[11px] text-dev-foreground placeholder:text-dev-placeholder focus:border-dev-focus"
                        />
                        <Input
                          accessibilityLabel={`Agent role description ${roleIdx + 1}`}
                          value={role.description()}
                          onChange={({ value }) => role.description.set(value)}
                          placeholder="When the main agent should pick this role..."
                          class="h-8 min-w-0 flex-1 rounded-md border border-[#282832] bg-[#121217] px-2.5 text-[11.5px] text-[#d6d6e0] placeholder:text-dev-placeholder focus:border-dev-focus"
                        />
                        <IconButton
                          label={`Remove agent role ${roleIdx + 1}`}
                          icon="trash"
                          size={12}
                          class="h-7 w-7"
                          onPress={() => removeAgentRole(role.id)}
                        />
                      </View>
                    ))}
                  </View>
                )}
              </View>

              <View class="gap-2.5 border-t border-[#22222a] pt-3">
                <View class="flex-row flex-wrap items-center justify-between gap-2">
                  <Text class="text-[12.5px] font-semibold text-[#efeff4]">Provider Instances</Text>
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
                    inst.provider === "codex" || inst.provider === "claude" || inst.provider === "antigravity";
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
                              roleBindings: {},
                            });
                        }}
                        cover={false}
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
                              Codex defaults to offline sandbox; enable for cargo/npm/git/gh.
                            </Text>
                          )}
                        </View>
                      </View>
                    </View>

                    {agentRoles().length > 0 && (
                      <View class="gap-1.5 border-t border-dev-hover pt-2.5">
                        <Text class="text-[10.5px] font-medium text-[#9a9aa8]">
                          Role Model &amp; Effort Presets (optional · blank inherits Main / default)
                        </Text>
                        {agentRoles().map((role) => {
                            const roleLabel = () => role.name().trim() || "unnamed";
                            const binding = inst.roleBindings[role.id] ?? { model: "", effort: "" };
                            const boundModel = availableModels.find((m) => m.slug === binding.model);
                            const roleModelForEfforts = findModelOption(
                              binding.model || inst.defaultModel,
                              inst.provider,
                              availableModels,
                            );
                            const roleEfforts = roleModelForEfforts.efforts;
                            const roleEffortLower = binding.effort.trim().toLowerCase();
                            const selectedRoleEffort = roleEfforts.find((e) => e.value === roleEffortLower);
                            const modelItems = [
                              { value: "__inherit__", title: "Inherit / default" },
                              ...availableModels.map((m) => ({
                                value: m.slug,
                                title: m.isDefault ? `${m.label} (default)` : m.label,
                              })),
                              ...(binding.model && !boundModel
                                ? [{ value: binding.model, title: binding.model }]
                                : []),
                            ];
                            return (
                              <View class="flex-row items-center gap-2">
                                <Text class="w-[126px] shrink-0 line-clamp-1 font-mono text-[11px] text-[#c8c8d6]">
                                  {roleLabel()}
                                </Text>
                                <View class="min-w-0 flex-1">
                                  <Select
                                    accessibilityLabel={`${inst.displayName} ${roleLabel()} model`}
                                    items={modelItems}
                                    value={binding.model || "__inherit__"}
                                    onChange={({ value }) => {
                                      if (!value) return;
                                      if (value === "__inherit__") {
                                        updateInstanceRoleBinding(index, role.id, { model: "", effort: "" });
                                        return;
                                      }
                                      const picked = availableModels.find((m) => m.slug === value);
                                      const keepEffort =
                                        picked && binding.effort
                                          ? picked.efforts.some((e) => e.value === binding.effort.toLowerCase())
                                          : false;
                                      updateInstanceRoleBinding(index, role.id, {
                                        model: value,
                                        effort: keepEffort
                                          ? binding.effort
                                          : (picked?.defaultEffort || picked?.efforts[0]?.value || ""),
                                      });
                                    }}
                                    cover={false}
                                    offset={4}
                                    popupClass={`${workspaceSurfaceClass} min-w-[210px] rounded-xl p-1.5 shadow-xl`}
                                    itemClass="rounded-lg px-2.5 py-1.5 text-[11.5px] text-[#e8e8ed] hover:bg-[#27272e]"
                                    trigger={(
                                      <View class="h-7 flex-row items-center justify-between gap-1.5 rounded-md border border-[#262630] bg-[#131318] px-2">
                                        <Text class={`min-w-0 flex-1 line-clamp-1 text-[11px] ${binding.model ? "font-medium text-[#e5e5ef]" : "text-[#7a7a88]"}`}>
                                          {boundModel?.label ?? (binding.model || "Inherit / default")}
                                        </Text>
                                        <Icon name="chevron" size={9} color="#7c7c8a" />
                                      </View>
                                    )}
                                  />
                                </View>
                                <View class="w-[120px] shrink-0">
                                  {roleEfforts.length === 0 ? (
                                    <View class="h-7 flex-row items-center rounded-md border border-[#262630] bg-[#121217] px-2 opacity-55">
                                      <Text class="text-[10.5px] text-dev-caption">Fixed</Text>
                                    </View>
                                  ) : (
                                    <Select
                                      accessibilityLabel={`${inst.displayName} ${roleLabel()} effort`}
                                      items={[
                                        { value: "__inherit__", title: "Default" },
                                        ...roleEfforts.map((eff) => ({ value: eff.value, title: eff.label })),
                                      ]}
                                      value={selectedRoleEffort?.value ?? "__inherit__"}
                                      onChange={({ value }) => {
                                        if (value == null) return;
                                        updateInstanceRoleBinding(index, role.id, {
                                          effort: value === "__inherit__" ? "" : value,
                                        });
                                      }}
                                      cover={false}
                                      offset={4}
                                      popupClass={`${workspaceSurfaceClass} min-w-[130px] rounded-xl p-1.5 shadow-xl`}
                                      itemClass="rounded-lg px-2.5 py-1.5 text-[11.5px] text-[#e8e8ed] hover:bg-[#27272e]"
                                      trigger={(
                                        <View class="h-7 flex-row items-center justify-between gap-1.5 rounded-md border border-[#262630] bg-[#131318] px-2">
                                          <Text class={`text-[11px] ${selectedRoleEffort ? "font-medium text-[#e5e5ef]" : "text-[#7a7a88]"}`}>
                                            {selectedRoleEffort?.label ?? (binding.effort ? formatEffortLabel(binding.effort) : "Default")}
                                          </Text>
                                          <Icon name="chevron" size={9} color="#7c7c8a" />
                                        </View>
                                      )}
                                    />
                                  )}
                                </View>
                              </View>
                            );
                          })}
                      </View>
                    )}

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

              <View class="gap-1.5 border-t border-[#22222a] pt-3">
                <View class="flex-row items-start justify-between gap-3">
                  <View class="min-w-0 flex-1 gap-0.5">
                    <Text class={labelClass}>Delegation &amp; Routing Rules</Text>
                    <Text class="text-[11px] leading-[16px] text-dev-caption">
                      Guidance injected into Main threads on when to pick each role or go cross-provider. Leave blank to use the built-in defaults.
                    </Text>
                  </View>
                  {routingRulesMd().trim() ? (
                    <Button
                      accessibilityLabel="Reset routing rules to default"
                      onPress={() => routingRulesMd.set("")}
                      class="h-6 shrink-0 flex-row items-center rounded-md border border-dev-field-outline bg-[#16161c] px-2 hover:bg-[#21212a]"
                    >
                      <Text class="text-[10.5px] text-[#b8b8c6]">Reset to Default</Text>
                    </Button>
                  ) : (
                    <Button
                      accessibilityLabel="Customize default routing rules"
                      onPress={() => routingRulesMd.set(DEFAULT_ROUTING_RULES_MD)}
                      class="h-6 shrink-0 flex-row items-center rounded-md border border-dev-field-outline bg-[#16161c] px-2 hover:bg-[#21212a]"
                    >
                      <Text class="text-[10.5px] text-[#d4d4de]">Customize Default</Text>
                    </Button>
                  )}
                </View>
                <Input
                  accessibilityLabel="Delegation and Routing Rules"
                  multiline
                  value={routingRulesMd()}
                  onChange={({ value }) => routingRulesMd.set(value)}
                  placeholder={DEFAULT_ROUTING_RULES_MD}
                  class="h-32 rounded-lg border border-dev-outline bg-dev-field p-2.5 font-mono text-[11px] leading-[16px] text-dev-body placeholder:text-[#5d5d6b] focus:border-dev-focus"
                />
              </View>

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
          </View>
        ) : props.section === "PR Watch Rules" ? (
          hasWorkspace() ? (
            <PrWatchRulesSettings
              workspace={props.workspace!}
              onAddPullRequest={props.onAddPullRequest}
            />
          ) : (
            <View class={cardClass}>
              <Text class="text-[12.5px] text-dev-muted">Select or create a workspace to configure PR watch rules.</Text>
            </View>
          )
        ) : (
          <View class="gap-4">
            {hasWorkspace() ? (() => {
              const ws = props.workspace!;
              const boundProfile = props.profiles.find((p) => p.profileId === ws.summary.profileId);
              const activeRepos = ws.repos.filter((r) => !r.removedAtMs);
              const wsClones = pendingClones().filter((item) => item.workspaceId === ws.summary.workspaceId);
              const cloningCount = wsClones.filter((item) => item.status === "cloning").length;
              return (
                <>
                  <View class={cardClass}>
                    <View class="flex-row items-center justify-between gap-2">
                      <View class="gap-0.5">
                        <Text class="text-[14px] font-semibold text-[#f1f1f5]">{ws.summary.name}</Text>
                        <Text class="font-mono text-[11px] text-dev-subtle">ID: {ws.summary.workspaceId}</Text>
                      </View>
                      {boundProfile && <WorkspaceBadge label={boundProfile.name} />}
                    </View>

                    <View class="gap-3 border-t border-[#22222a] pt-3">
                      <Text class="text-[12px] font-semibold text-[#e6e6ee]">Workspace Details</Text>
                      <View class="flex-row flex-wrap gap-3">
                        <View class="min-w-[200px] flex-1 gap-1">
                          <Text class="text-[11px] font-medium text-[#b8b8c6]">Workspace Name</Text>
                          <Input
                            accessibilityLabel="Workspace name"
                            value={wsEditName()}
                            onChange={({ value }) => wsEditName.set(value)}
                            class={inputClass}
                          />
                        </View>
                        <View class="min-w-[200px] flex-1 gap-1">
                          <Text class="text-[11px] font-medium text-[#b8b8c6]">Bound Profile</Text>
                          <Select
                            accessibilityLabel="Workspace bound profile"
                            items={props.profiles.map((p) => ({ value: p.profileId, title: p.name }))}
                            value={wsEditProfileId()}
                            onChange={({ value }) => { if (value) wsEditProfileId.set(value); }}
                            cover={false}
                            offset={4}
                            popupClass={`${workspaceSurfaceClass} min-w-[200px] rounded-xl p-1.5 shadow-xl`}
                            itemClass="rounded-lg px-2.5 py-1.5 text-[12px] text-[#e8e8ed] hover:bg-[#27272e]"
                            class={inputClass}
                          />
                        </View>
                      </View>
                      <View class="gap-1">
                        <Text class="text-[11px] font-medium text-[#b8b8c6]">Routing Rules (JSON)</Text>
                        <Input
                          accessibilityLabel="Workspace routing rules JSON"
                          value={wsEditRoutingJson()}
                          onChange={({ value }) => wsEditRoutingJson.set(value)}
                          autoCorrect={false}
                          autoCapitalize="none"
                          class={monoInputClass}
                        />
                      </View>
                      <View class="flex-row justify-end">
                        <Button
                          accessibilityLabel="Save workspace settings"
                          disabled={wsPending() || !wsEditName().trim()}
                          onPress={() => void saveWorkspaceSettings()}
                          class={primaryBtnClass}
                        >
                          <Text class="text-[12px] font-semibold text-dev-on-primary">
                            {wsPending() ? "Saving…" : "Save Workspace"}
                          </Text>
                        </Button>
                      </View>
                    </View>

                    <View class="gap-2 border-t border-[#22222a] pt-3">
                      <View class="flex-row items-center justify-between">
                        <View class="flex-row items-center gap-2">
                          <Text class="text-[12px] font-semibold text-[#e6e6ee]">
                            Attached Repositories ({activeRepos.length})
                          </Text>
                          {cloningCount > 0 && (
                            <View class="flex-row items-center gap-1.5 rounded-md border border-[#273f66] bg-[#131f36] px-2 py-0.5">
                              <Spinner size={10} color="#7eaaf7" label="Cloning repositories" />
                              <Text class="text-[10.5px] font-medium text-[#7eaaf7]">
                                Cloning {cloningCount}…
                              </Text>
                            </View>
                          )}
                        </View>
                        <Button
                          accessibilityLabel="Refresh repository index"
                          disabled={wsPending()}
                          onPress={() => void refreshRepoIndex()}
                          class={secondaryBtnClass}
                        >
                          <Icon name="refresh" size={12} color="#7aa2f7" />
                          <Text class="text-[11.5px] font-medium text-[#cfe0ff]">Refresh Index</Text>
                        </Button>
                      </View>

                      <View class="flex-row items-center gap-2">
                        <Input
                          accessibilityLabel="Add repository URL"
                          value={newRepoUrl()}
                          onChange={({ value }) => newRepoUrl.set(value)}
                          placeholder="git@github.com:org/repo.git or /absolute/local/repo"
                          autoCorrect={false}
                          autoCapitalize="none"
                          submitBehavior="submit"
                          onSubmit={() => addRepo()}
                          class={`${monoInputClass} min-w-0 flex-1`}
                        />
                        <Button
                          accessibilityLabel="Attach Repository"
                          disabled={!newRepoUrl().trim()}
                          onPress={() => addRepo()}
                          class={primaryBtnClass}
                        >
                          <Text class="text-[12px] font-semibold text-dev-on-primary">Add Repo</Text>
                        </Button>
                      </View>

                      <View class="gap-1.5">
                        {wsClones.map((item) => (
                          <View
                            class={`flex-row items-center gap-2 rounded-lg border px-3 py-2 ${
                              item.status === "failed"
                                ? "border-[#54282e] bg-[#1b1113]"
                                : "border-[#273958] bg-[#10141f]"
                            }`}
                          >
                            {item.status === "cloning" ? (
                              <Spinner size={12} color="#7aa2f7" label={`Cloning ${item.repoName}`} />
                            ) : (
                              <Icon name="alert" size={12} color="#f09a9e" />
                            )}
                            <View class="min-w-0 flex-1 gap-0.5">
                              <View class="flex-row items-center gap-2">
                                <Text class="font-mono text-[12px] font-medium text-[#ececf2]">{item.repoName}</Text>
                                <Text
                                  class={`font-mono text-[10px] ${
                                    item.status === "failed" ? "text-dev-error" : "text-[#7eaaf7]"
                                  }`}
                                >
                                  {item.status === "failed" ? "Clone failed" : "Cloning…"}
                                </Text>
                              </View>
                              <Text class="line-clamp-1 font-mono text-[10.5px] text-[#6d6d7b]">{item.cloneUrl}</Text>
                              {item.error ? (
                                <Text role="alert" class="text-[11px] text-dev-error">{item.error}</Text>
                              ) : null}
                            </View>
                            {item.status === "failed" && (
                              <View class="flex-row items-center gap-1">
                                <Button
                                  accessibilityLabel={`Retry cloning ${item.repoName}`}
                                  onPress={() => startRepoClone(item.workspaceId, item.cloneUrl, item.id)}
                                  class="h-7 items-center justify-center rounded-md border border-[#343440] bg-dev-card px-2 hover:bg-[#24242f]"
                                >
                                  <Text class="text-[11px] font-medium text-dev-body">Retry</Text>
                                </Button>
                                <IconButton
                                  label={`Dismiss failed clone ${item.repoName}`}
                                  icon="close"
                                  size={11}
                                  class="h-7 w-7"
                                  onPress={() => dismissPendingClone(item.id)}
                                />
                              </View>
                            )}
                          </View>
                        ))}
                        {activeRepos.map((repo) => (
                          <View class="flex-row items-center gap-2 rounded-lg border border-[#24242d] bg-[#0d0d11] px-3 py-2">
                            <Icon name="folder" size={12} color="#7aa2f7" />
                            <View class="min-w-0 flex-1 gap-0.5">
                              <View class="flex-row items-center gap-2">
                                <Text class="font-mono text-[12px] font-medium text-[#ececf2]">{repo.repoName}</Text>
                                <Text class="font-mono text-[10px] text-dev-subtle">{repo.defaultBranch || "main"}</Text>
                                {repo.indexedCommitSha ? (
                                  <Text class="font-mono text-[10px] text-[#64be94]">idx {shortSha(repo.indexedCommitSha)}</Text>
                                ) : null}
                              </View>
                              <Text class="line-clamp-1 font-mono text-[10.5px] text-[#6d6d7b]">{repo.cloneUrl}</Text>
                            </View>
                            <IconButton
                              label={`Remove repository ${repo.repoName}`}
                              icon="trash"
                              size={12}
                              class="h-7 w-7"
                              disabled={wsPending()}
                              onPress={() => void removeRepo(repo.workspaceRepoId, repo.repoName)}
                            />
                          </View>
                        ))}
                      </View>
                    </View>

                    {ws.repoIndexMd ? (
                      <View class="gap-1.5 border-t border-[#22222a] pt-3">
                        <Text class="text-[11.5px] font-medium text-[#b5b5c2]">Repository Index Snapshot</Text>
                        <Text class="rounded-lg border border-[#23232c] bg-dev-field p-3 font-mono text-[11px] leading-[17px] text-[#b4b4c2]">
                          {ws.repoIndexMd}
                        </Text>
                      </View>
                    ) : null}

                    {wsError() ? <Text role="alert" class="text-[12px] text-dev-error">{wsError()}</Text> : null}
                    {wsMessage() ? <Text class="text-[12px] text-[#6cd09d]">{wsMessage()}</Text> : null}
                  </View>

                  <View class="gap-3 rounded-xl border border-[#4a262b] bg-[#191012] p-4">
                    <Text class="text-[13px] font-semibold text-[#f3b0b4]">Danger Zone</Text>
                    <Text class="text-[12px] text-[#c49a9e]">
                      Deleting this workspace removes its cloned repositories, session checkouts, and local workspace database.
                    </Text>
                    <View class="flex-row items-center gap-2">
                      {confirmDeleteWs() ? (
                        <>
                          <Button
                            accessibilityLabel="Confirm delete workspace"
                            disabled={wsPending()}
                            onPress={() => void deleteWorkspace()}
                            class={dangerBtnClass}
                          >
                            <Text class="text-[12px] font-semibold text-[#ffc2c5]">Confirm Delete "{ws.summary.name}"</Text>
                          </Button>
                          <Button
                            accessibilityLabel="Cancel delete workspace"
                            disabled={wsPending()}
                            onPress={() => confirmDeleteWs.set(false)}
                            class={secondaryBtnClass}
                          >
                            <Text class="text-[12px] text-[#d0d0da]">Cancel</Text>
                          </Button>
                        </>
                      ) : (
                        <Button
                          accessibilityLabel="Delete Workspace"
                          disabled={wsPending()}
                          onPress={() => confirmDeleteWs.set(true)}
                          class={dangerBtnClass}
                        >
                          <Icon name="trash" size={12} color="#f09a9e" />
                          <Text class="text-[12px] font-medium text-dev-error-label">Delete Workspace</Text>
                        </Button>
                      )}
                    </View>
                  </View>
                </>
              );
            })() : (
              <View class={cardClass}>
                <Text class="text-[12.5px] text-dev-muted">Select or create a workspace to manage its repositories.</Text>
              </View>
            )}
          </View>
        )}
      </View>
      </Scroll>
      </View>
    </>
  );
}
