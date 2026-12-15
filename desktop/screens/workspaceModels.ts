import { signal } from "nsh";
import {
  HostBridge,
  type AgentRoleBindingDto,
  type AgentRoleDto,
  type ProfileDto,
  type ProviderInstanceDto,
  type ProviderModelInfoDto,
  type ProviderModelsResultDto,
} from "devcroft-next/native";

export const DEFAULT_AGENT_ROLES: AgentRoleDto[] = [
  { name: "worker", description: "Normal day-to-day implementation" },
  { name: "expert-worker", description: "Complex or security-sensitive implementation" },
  { name: "reviewer", description: "Normal day-to-day code review" },
  { name: "expert-reviewer", description: "Complex, security-sensitive, or architectural review" },
];

export const DEFAULT_ROUTING_RULES_MD = `When delegating child threads (\`delegate_child\`) or starting code reviews (\`start_review\`), pass \`role\` to select the right preset:
- For normal day-to-day implementation, use \`role: "worker"\`.
- For complex or security-sensitive implementation, use \`role: "expert-worker"\`.
- For normal day-to-day review, use \`role: "reviewer"\`.
- For complex, security-sensitive, or architectural review, use \`role: "expert-reviewer"\`.
- If no role binding exists for the target provider, omit \`model\` and \`effort\` so Devcroft inherits this main thread's model and effort (on the same provider) or uses the target provider's default (cross-provider).
- Stay on the current provider by default (omit \`provider\` and \`provider_instance_id\`). Only delegate or review cross-provider when the user explicitly asks for another provider.
- If the user explicitly asks for a particular role, provider, model, or effort for certain work, follow their request.`;

export const effortDescriptions: Record<string, string> = {
  Low: "Fast, light reasoning",
  Medium: "Balanced speed & depth",
  High: "Thorough multi-step reasoning",
  XHigh: "Extra-high reasoning depth",
  Max: "Maximum reasoning depth",
  Ultra: "Maximum reasoning with automatic task delegation",
  Fixed: "Fixed reasoning level",
};

export type ReasoningEffort = string;

export type EffortOption = {
  value: string;
  label: string;
  description: string;
};

export const providers = {
  codex: { id: "codex", name: "Codex", label: "OpenAI Codex", color: "#44c797" },
  claude: { id: "claude", name: "Claude", label: "Anthropic Claude", color: "#e17c46" },
  antigravity: { id: "antigravity", name: "Antigravity", label: "Google Antigravity", color: "#5c8ef7" },
  scripted: { id: "scripted", name: "Scripted", label: "Scripted Test Provider", color: "#a78bfa" },
} as const;

export type ProviderKindId = keyof typeof providers;
export const providerKindIds = Object.keys(providers) as ProviderKindId[];

export type ModelOption = {
  slug: string;
  label: string;
  provider: ProviderKindId;
  description?: string;
  isDefault?: boolean;
  defaultEffort?: string;
  efforts: EffortOption[];
};

export type ThreadModelSelection = {
  providerInstanceId: string;
  model: string;
  effort: ReasoningEffort;
};

export type ProviderAvailabilityId =
  | "authenticated"
  | "signed_out"
  | "missing_binary"
  | "unsupported_mode"
  | "unavailable"
  | "unspecified";

export type ProviderModelsCacheEntry = {
  status: "loading" | "ready" | "error";
  models: ModelOption[];
  live: boolean;
  note: string;
  availability?: ProviderAvailabilityId;
  availabilityDetail?: string;
};

export function availabilityBadge(entry: ProviderModelsCacheEntry | undefined): {
  label: string;
  tone: "green" | "amber" | "red" | "neutral";
  detail: string;
} | null {
  const avail = entry?.availability;
  if (!avail || avail === "unspecified") return null;
  const detail = entry?.availabilityDetail || "";
  switch (avail) {
    case "authenticated":
      return { label: "Authenticated", tone: "green", detail };
    case "signed_out":
      return { label: "Signed out", tone: "amber", detail };
    case "missing_binary":
      return { label: "Missing binary", tone: "red", detail };
    case "unsupported_mode":
      return { label: "Unsupported mode", tone: "red", detail };
    default:
      return { label: "Unavailable", tone: "neutral", detail };
  }
}

export type InlineProviderConfig = {
  provider: ProviderKindId;
  providerInstanceId?: string;
};

const FIXED_EFFORT: EffortOption = {
  value: "",
  label: "Fixed",
  description: effortDescriptions.Fixed,
};

const FALLBACK_CODEX_EFFORTS: EffortOption[] = [
  { value: "low", label: "Low", description: effortDescriptions.Low },
  { value: "medium", label: "Medium", description: effortDescriptions.Medium },
  { value: "high", label: "High", description: effortDescriptions.High },
  { value: "xhigh", label: "XHigh", description: effortDescriptions.XHigh },
  { value: "max", label: "Max", description: effortDescriptions.Max },
  { value: "ultra", label: "Ultra", description: effortDescriptions.Ultra },
];

const FALLBACK_GENERAL_EFFORTS: EffortOption[] = [
  { value: "low", label: "Low", description: effortDescriptions.Low },
  { value: "medium", label: "Medium", description: effortDescriptions.Medium },
  { value: "high", label: "High", description: effortDescriptions.High },
];

export function formatEffortLabel(raw: string): string {
  const lowered = raw.trim().toLowerCase();
  if (!lowered || lowered === "fixed") return "Fixed";
  switch (lowered) {
    case "low":
      return "Low";
    case "medium":
      return "Medium";
    case "high":
      return "High";
    case "xhigh":
      return "XHigh";
    case "max":
      return "Max";
    case "ultra":
      return "Ultra";
    default:
      return lowered.charAt(0).toUpperCase() + lowered.slice(1);
  }
}

export function fallbackModelsForProviderKind(kind: string): ModelOption[] {
  switch (kind) {
    case "scripted":
      return [
        {
          slug: "scripted-v1",
          label: "Scripted Pro",
          provider: "scripted",
          description: "Balanced local mock model (200k context)",
          isDefault: true,
          defaultEffort: "medium",
          efforts: FALLBACK_GENERAL_EFFORTS,
        },
        {
          slug: "scripted-fast",
          label: "Scripted Fast",
          provider: "scripted",
          description: "Low-latency local mock model (128k context)",
          isDefault: false,
          defaultEffort: "low",
          efforts: FALLBACK_GENERAL_EFFORTS.slice(0, 3),
        },
        {
          slug: "scripted-reasoning",
          label: "Scripted Deep Think",
          provider: "scripted",
          description: "Large-context local mock reasoning model (1M context)",
          isDefault: false,
          defaultEffort: "high",
          efforts: FALLBACK_GENERAL_EFFORTS.slice(1),
        },
      ];
    case "codex":
      return [
        {
          slug: "",
          label: "Codex default",
          provider: "codex",
          description: "Uses the active default model configured in Codex",
          isDefault: true,
          defaultEffort: "low",
          efforts: FALLBACK_CODEX_EFFORTS,
        },
      ];
    case "claude":
      return [
        {
          slug: "",
          label: "Claude default",
          provider: "claude",
          description: "Uses the active default model configured in Claude",
          isDefault: true,
          defaultEffort: "high",
          efforts: FALLBACK_GENERAL_EFFORTS,
        },
      ];
    case "antigravity":
      return [
        {
          slug: "",
          label: "Antigravity default",
          provider: "antigravity",
          description: "Uses the active default model configured in Antigravity",
          isDefault: true,
          efforts: [FIXED_EFFORT],
        },
      ];
    default:
      return fallbackModelsForProviderKind("codex");
  }
}

const modelCache = signal<Record<string, ProviderModelsCacheEntry>>({});
const cacheSnapshot = new Map<string, ProviderModelsCacheEntry>();
const inFlightRequests = new Map<string, Promise<ProviderModelsCacheEntry>>();
const providerConfigs = new Map<string, string>();
const latestRequestSeq = new Map<string, number>();

export function resetModelCatalogCache() {
  providerConfigs.clear();
  inFlightRequests.clear();
  latestRequestSeq.clear();
  cacheSnapshot.clear();
  modelCache.set({});
}

function setCacheEntry(key: string, entry: ProviderModelsCacheEntry) {
  cacheSnapshot.set(key, entry);
  modelCache.update((prev) => ({ ...prev, [key]: entry }));
}

export function instanceModelCacheKey(inst: Pick<ProviderInstanceDto, "providerInstanceId" | "provider">): string {
  return inlineModelCacheKey({
    provider: (inst.provider in providers ? inst.provider : "codex") as ProviderKindId,
    providerInstanceId: inst.providerInstanceId,
  });
}

export function inlineModelCacheKey(cfg: InlineProviderConfig): string {
  return cfg.providerInstanceId ? `pi:${cfg.providerInstanceId}:${cfg.provider}` : `inline:${cfg.provider}`;
}

function dtoToModelOption(provider: ProviderKindId, dto: ProviderModelInfoDto): ModelOption {
  const efforts: EffortOption[] =
    dto.supportedEfforts.length > 0
      ? dto.supportedEfforts.map((eff) => {
          const label = formatEffortLabel(eff.value);
          return {
            value: eff.value.trim().toLowerCase(),
            label,
            description: eff.description || effortDescriptions[label] || "",
          };
        })
      : [FIXED_EFFORT];

  return {
    slug: dto.slug,
    label: dto.displayName || dto.slug,
    provider,
    description: dto.description || undefined,
    isDefault: dto.isDefault,
    defaultEffort: dto.defaultEffort || undefined,
    efforts,
  };
}

function entryFromResult(provider: ProviderKindId, result: ProviderModelsResultDto): ProviderModelsCacheEntry {
  const models = result.models.map((dto) => dtoToModelOption(provider, dto));
  const rawAvail = (result as Partial<ProviderModelsResultDto>).availability;
  const availability: ProviderAvailabilityId =
    rawAvail === "authenticated" || rawAvail === "signed_out" || rawAvail === "missing_binary"
      || rawAvail === "unsupported_mode" || rawAvail === "unavailable"
      ? rawAvail
      : "unspecified";
  return {
    status: "ready",
    models,
    live: result.live,
    note: result.note || "",
    availability,
    availabilityDetail: (result as Partial<ProviderModelsResultDto>).availabilityDetail || "",
  };
}

function fetchModelsIntoCache(
  key: string,
  provider: ProviderKindId,
  request: () => Promise<ProviderModelsResultDto>,
  forceRefresh: boolean,
): Promise<ProviderModelsCacheEntry> {
  const existing = cacheSnapshot.get(key);
  if (!forceRefresh && existing && existing.status !== "loading") {
    return Promise.resolve(existing);
  }
  const active = inFlightRequests.get(key);
  if (!forceRefresh && active) {
    return active;
  }

  const seq = (latestRequestSeq.get(key) ?? 0) + 1;
  latestRequestSeq.set(key, seq);

  setCacheEntry(key, {
    status: "loading",
    models: existing?.models ?? [],
    live: existing?.live ?? false,
    note: "",
  });

  const promise = request()
    .then((result) => {
      const entry = entryFromResult(provider, result);
      if (latestRequestSeq.get(key) !== seq) {
        return cacheSnapshot.get(key) ?? entry;
      }
      setCacheEntry(key, entry);
      return entry;
    })
    .catch((err) => {
      const entry: ProviderModelsCacheEntry = {
        status: "error",
        models: existing?.models ?? [],
        live: false,
        note: err instanceof Error ? err.message : String(err),
      };
      if (latestRequestSeq.get(key) !== seq) {
        return cacheSnapshot.get(key) ?? entry;
      }
      setCacheEntry(key, entry);
      return entry;
    })
    .finally(() => {
      if (inFlightRequests.get(key) === promise) {
        inFlightRequests.delete(key);
      }
    });

  inFlightRequests.set(key, promise);
  return promise;
}

export function ensureModelsLoadedForInstance(
  inst: ProviderInstanceDto,
  forceRefresh = false,
): Promise<ProviderModelsCacheEntry> {
  const provider = (inst.provider in providers ? inst.provider : "codex") as ProviderKindId;
  const key = instanceModelCacheKey(inst);
  return fetchModelsIntoCache(
    key,
    provider,
    () =>
      HostBridge.listProviderModels(
        inst.providerInstanceId,
        provider,
        forceRefresh,
      ),
    forceRefresh,
  );
}

export function ensureModelsLoadedForConfig(
  cfg: InlineProviderConfig,
  forceRefresh = false,
  fetcher?: (
    providerInstanceId: string,
    provider: string,
    forceRefresh: boolean,
  ) => Promise<ProviderModelsResultDto>,
): Promise<ProviderModelsCacheEntry> {
  const key = inlineModelCacheKey(cfg);
  const runFetch = fetcher ?? HostBridge.listProviderModels;
  return fetchModelsIntoCache(
    key,
    cfg.provider,
    () =>
      runFetch(
        cfg.providerInstanceId ?? "",
        cfg.provider,
        forceRefresh,
      ),
    forceRefresh,
  );
}

// Bypass only the desktop snapshot. The host has already committed the catalog.
export function reloadModelCatalog(inst: ProviderInstanceDto) {
  const key = instanceModelCacheKey(inst);
  const provider = inst.provider as ProviderKindId;
  return fetchModelsIntoCache(key, provider,
    () => HostBridge.listProviderModels(inst.providerInstanceId, provider, false), true);
}

export function prefetchModelsForProfiles(profiles: ProfileDto[], reconnect = false) {
  const keys = new Set<string>();
  for (const profile of profiles) {
    for (const inst of profile.providerInstances) {
      const key = instanceModelCacheKey(inst);
      keys.add(key);
      const changed = providerConfigs.has(key) && providerConfigs.get(key) !== inst.configJson;
      providerConfigs.set(key, inst.configJson);
      if (changed || reconnect) void reloadModelCatalog(inst);
      else void ensureModelsLoadedForInstance(inst);
    }
  }
  for (const key of providerConfigs.keys()) {
    if (keys.has(key)) continue;
    providerConfigs.delete(key);
    inFlightRequests.delete(key);
    latestRequestSeq.delete(key);
    cacheSnapshot.delete(key);
    modelCache.update((prev) => {
      const next = { ...prev };
      delete next[key];
      return next;
    });
  }
}

export function getCachedModelsForInstance(inst: ProviderInstanceDto): ProviderModelsCacheEntry | undefined {
  return modelCache()[instanceModelCacheKey(inst)];
}

export function getCachedModelsForConfig(cfg: InlineProviderConfig): ProviderModelsCacheEntry | undefined {
  return modelCache()[inlineModelCacheKey(cfg)];
}

export function providerMeta(kind: string) {
  return providers[(kind in providers ? kind : "codex") as ProviderKindId];
}

export function modelsForInstance(inst: ProviderInstanceDto): ModelOption[] {
  const cached = getCachedModelsForInstance(inst);
  if (cached && cached.models.length > 0) {
    return cached.models;
  }
  return fallbackModelsForProviderKind(inst.provider);
}

export function modelsForConfig(cfg: InlineProviderConfig): ModelOption[] {
  const cached = getCachedModelsForConfig(cfg);
  if (cached && cached.models.length > 0) {
    return cached.models;
  }
  return fallbackModelsForProviderKind(cfg.provider);
}

export function modelsForProviderKind(kind: string): ModelOption[] {
  return fallbackModelsForProviderKind(kind);
}

export function findModelOption(
  slug: string,
  providerKind?: string,
  candidates?: readonly ModelOption[],
): ModelOption {
  const kind = (providerKind && providerKind in providers ? providerKind : "codex") as ProviderKindId;
  const list = candidates && candidates.length > 0 ? candidates : fallbackModelsForProviderKind(kind);
  const trimmed = slug.trim();
  if (trimmed) {
    const exact = list.find((entry) => entry.slug === trimmed);
    if (exact) return exact;
    return {
      slug: trimmed,
      label: trimmed,
      provider: kind,
      efforts:
        kind === "scripted" || kind === "antigravity"
          ? [FIXED_EFFORT]
          : kind === "codex"
            ? FALLBACK_CODEX_EFFORTS
            : FALLBACK_GENERAL_EFFORTS,
    };
  }
  return list.find((entry) => entry.isDefault) ?? list[0];
}

export function normalizeEffort(raw: string, efforts: readonly EffortOption[]): ReasoningEffort {
  const lowered = raw.trim().toLowerCase();
  const matched = efforts.find(
    (effort) => effort.value.toLowerCase() === lowered || effort.label.toLowerCase() === lowered,
  );
  if (matched) return matched.label;
  const high = efforts.find((effort) => effort.value === "high");
  if (high) return high.label;
  return efforts[0]?.label ?? "Fixed";
}

export function effortToWire(effort: ReasoningEffort): string {
  const lowered = effort.trim().toLowerCase();
  return !lowered || lowered === "fixed" ? "" : lowered;
}

export function defaultSelectionForInstances(
  instances: ProviderInstanceDto[],
  preferred?: Partial<ThreadModelSelection>,
): ThreadModelSelection {
  const matched =
    (preferred?.providerInstanceId &&
      instances.find((inst) => inst.providerInstanceId === preferred.providerInstanceId)) ||
    instances.find((inst) => inst.provider === "codex") ||
    instances[0];

  if (!matched) {
    const fallback = fallbackModelsForProviderKind("codex")[0];
    return {
      providerInstanceId: "",
      model: preferred?.model ?? "",
      effort: normalizeEffort(preferred?.effort || fallback.defaultEffort || "High", fallback.efforts),
    };
  }

  const candidates = modelsForInstance(matched);
  const defaultCandidate = candidates.find((entry) => entry.isDefault) ?? candidates[0];
  const fallbackModel = matched.defaultModel || defaultCandidate.slug;
  const targetSlug = preferred?.model || fallbackModel;
  const modelOpt = findModelOption(targetSlug, matched.provider, candidates);
  const effort = normalizeEffort(
    preferred?.effort || matched.defaultEffort || modelOpt.defaultEffort || "High",
    modelOpt.efforts,
  );

  return {
    providerInstanceId: matched.providerInstanceId,
    model: modelOpt.slug,
    effort,
  };
}

export function reconcileSelectionForInstances(
  instances: ProviderInstanceDto[],
  selection: ThreadModelSelection,
  fixedProviderInstanceId?: string,
): ThreadModelSelection {
  const targetId = fixedProviderInstanceId || selection.providerInstanceId;
  const matched =
    (targetId && instances.find((inst) => inst.providerInstanceId === targetId))
    || instances.find((inst) => inst.provider === "codex")
    || instances[0];

  if (!matched) {
    return defaultSelectionForInstances(instances, selection);
  }

  const candidates = modelsForInstance(matched);
  const modelOpt = findModelOption(selection.model || matched.defaultModel, matched.provider, candidates);
  const effortMatches = (raw: string) => {
    const lowered = raw.trim().toLowerCase();
    return lowered.length > 0 && modelOpt.efforts.some(
      (e) => e.value.toLowerCase() === lowered || e.label.toLowerCase() === lowered,
    );
  };
  const preferredEffort = effortMatches(selection.effort)
    ? selection.effort
    : (modelOpt.defaultEffort || matched.defaultEffort || "");
  const effort = normalizeEffort(preferredEffort, modelOpt.efforts);

  return {
    providerInstanceId: matched.providerInstanceId,
    model: modelOpt.slug,
    effort,
  };
}

export function findRoleBinding(
  instance: ProviderInstanceDto | undefined,
  roleName: string,
): AgentRoleBindingDto | undefined {
  const key = roleName.trim().toLowerCase();
  if (!instance || !key) return undefined;
  return (instance.roleBindings ?? []).find(
    (b) => b.role.trim().toLowerCase() === key && (b.model.trim().length > 0 || b.effort.trim().length > 0),
  );
}

export function applyRolePresetToSelection(
  instances: ProviderInstanceDto[],
  current: ThreadModelSelection,
  roleName: string,
  fallbackSelection?: Partial<ThreadModelSelection>,
): ThreadModelSelection {
  const active = instances.find((inst) => inst.providerInstanceId === current.providerInstanceId) ?? instances[0];
  if (!active) return current;
  const binding = findRoleBinding(active, roleName);
  const candidates = modelsForInstance(active);
  if (binding) {
    const modelOpt = findModelOption(binding.model || active.defaultModel, active.provider, candidates);
    const effort = normalizeEffort(
      binding.effort || modelOpt.defaultEffort || active.defaultEffort || "High",
      modelOpt.efforts,
    );
    return {
      providerInstanceId: active.providerInstanceId,
      model: modelOpt.slug,
      effort,
    };
  }
  const sameAsFallback = fallbackSelection?.providerInstanceId === active.providerInstanceId;
  const fallbackModel = (sameAsFallback ? fallbackSelection?.model : undefined) || active.defaultModel;
  const modelOpt = findModelOption(fallbackModel, active.provider, candidates);
  const fallbackEffort =
    (sameAsFallback ? fallbackSelection?.effort : undefined) ||
    active.defaultEffort ||
    modelOpt.defaultEffort ||
    "High";
  return {
    providerInstanceId: active.providerInstanceId,
    model: modelOpt.slug,
    effort: normalizeEffort(fallbackEffort, modelOpt.efforts),
  };
}

export type ApprovalPolicyId = "on-request" | "untrusted" | "never";

export const approvalPolicyOptions: { value: ApprovalPolicyId; title: string; shortLabel: string }[] = [
  { value: "on-request", title: "On request", shortLabel: "On request" },
  { value: "untrusted", title: "Untrusted only", shortLabel: "Untrusted" },
  { value: "never", title: "Never (auto-approve)", shortLabel: "Auto" },
];

export function approvalPolicyOptionsForProvider(
  _provider?: string,
): { value: ApprovalPolicyId; title: string; shortLabel: string }[] {
  return approvalPolicyOptions;
}

export function providerRequiresNetworkAccess(provider?: string): boolean {
  return (provider ?? "").trim().toLowerCase() === "claude";
}

export function formatMcpArgsText(args: string[]): string {
  return args
    .map((arg) => {
      if (arg.length === 0) return '""';
      if (/[\s"'\\]/.test(arg)) {
        return `"${arg.replace(/\\/g, "\\\\").replace(/"/g, '\\"')}"`;
      }
      return arg;
    })
    .join(" ");
}

export function parseMcpArgsText(raw: string): string[] {
  const args: string[] = [];
  let current = "";
  let inToken = false;
  let quote: "'" | '"' | null = null;
  for (let i = 0; i < raw.length; i++) {
    const ch = raw[i];
    if (quote === "'") {
      if (ch === "'") {
        quote = null;
      } else {
        current += ch;
      }
      continue;
    }
    if (quote === '"') {
      if (ch === "\\" && i + 1 < raw.length) {
        current += raw[++i];
      } else if (ch === '"') {
        quote = null;
      } else {
        current += ch;
      }
      continue;
    }
    if (/\s/.test(ch)) {
      if (inToken) {
        args.push(current);
        current = "";
        inToken = false;
      }
      continue;
    }
    inToken = true;
    if (ch === "'" || ch === '"') {
      quote = ch;
    } else if (ch === "\\" && i + 1 < raw.length) {
      current += raw[++i];
    } else {
      current += ch;
    }
  }
  if (inToken) {
    args.push(current);
  }
  return args;
}

export type TurnExecutionOptions = {
  approvalPolicy: ApprovalPolicyId;
  networkAccess: boolean;
};

export function defaultNetworkAccessForProvider(provider: string): boolean {
  const normalized = provider.trim().toLowerCase();
  return normalized === "claude" || normalized === "antigravity";
}

export function normalizeApprovalPolicy(raw: unknown): ApprovalPolicyId {
  if (typeof raw !== "string") return "on-request";
  const normalized = raw.trim().toLowerCase();
  if (normalized === "never") return "never";
  if (normalized === "untrusted") return "untrusted";
  return "on-request";
}

export function parseProviderConfigJson(
  provider: string,
  configJson?: string,
): {
  approvalPolicy: ApprovalPolicyId;
  networkAccess: boolean;
  extraConfig: Record<string, unknown>;
} {
  let obj: Record<string, unknown> = {};
  if (configJson && configJson.trim()) {
    try {
      const parsed = JSON.parse(configJson);
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
        obj = { ...(parsed as Record<string, unknown>) };
      }
    } catch {
      // Ignore malformed JSON and fall back to defaults.
    }
  }
  const approvalPolicy = normalizeApprovalPolicy(obj.approval_policy);
  const networkAccess = providerRequiresNetworkAccess(provider)
    ? true
    : typeof obj.network_access === "boolean"
      ? obj.network_access
      : defaultNetworkAccessForProvider(provider);
  const extraConfig = { ...obj };
  delete extraConfig.approval_policy;
  delete extraConfig.network_access;
  return { approvalPolicy, networkAccess, extraConfig };
}

export function serializeProviderConfigJson(
  approvalPolicy: ApprovalPolicyId,
  networkAccess: boolean,
  extraConfig?: Record<string, unknown>,
): string {
  return JSON.stringify({
    ...(extraConfig ?? {}),
    approval_policy: approvalPolicy,
    network_access: networkAccess,
  });
}

export function defaultExecutionOptionsForInstance(
  inst?: ProviderInstanceDto,
): TurnExecutionOptions {
  if (!inst) {
    return { approvalPolicy: "on-request", networkAccess: false };
  }
  const parsed = parseProviderConfigJson(inst.provider, inst.configJson);
  return {
    approvalPolicy: parsed.approvalPolicy,
    networkAccess: parsed.networkAccess,
  };
}

export function serializeTurnExecutionOptions(opts: TurnExecutionOptions): string {
  return JSON.stringify({
    approval_policy: opts.approvalPolicy,
    network_access: opts.networkAccess,
  });
}
