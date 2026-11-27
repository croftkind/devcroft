import type { ProviderInstanceDto } from "devcroft-next/native";

export const effortDescriptions = {
  Low: "Fast, light reasoning",
  Medium: "Balanced speed & depth",
  High: "Thorough multi-step reasoning",
  XHigh: "Extra-high reasoning depth",
  Max: "Most extensive reasoning",
  Fixed: "Fixed reasoning level",
} as const;

export type ReasoningEffort = keyof typeof effortDescriptions;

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
  efforts: ReasoningEffort[];
};

export const modelCatalog: readonly ModelOption[] = [
  { slug: "gpt-5.4-codex", label: "GPT-5.4 Codex", provider: "codex", efforts: ["Low", "Medium", "High", "XHigh"] },
  { slug: "gpt-5.3-codex", label: "GPT-5.3 Codex", provider: "codex", efforts: ["Low", "Medium", "High", "XHigh"] },
  { slug: "o3-pro", label: "o3-pro", provider: "codex", efforts: ["Low", "Medium", "High", "XHigh"] },
  { slug: "claude-opus-4-6", label: "Claude Opus 4.6", provider: "claude", efforts: ["Low", "Medium", "High", "XHigh", "Max"] },
  { slug: "claude-sonnet-4-6", label: "Claude Sonnet 4.6", provider: "claude", efforts: ["Low", "Medium", "High"] },
  { slug: "claude-haiku-4-5", label: "Claude Haiku 4.5", provider: "claude", efforts: ["Fixed"] },
  { slug: "gemini-2.5-pro", label: "Gemini 2.5 Pro", provider: "antigravity", efforts: ["Low", "Medium", "High"] },
  { slug: "gemini-2.5-flash", label: "Gemini 2.5 Flash", provider: "antigravity", efforts: ["Low", "Medium", "High"] },
  { slug: "scripted-v1", label: "Scripted v1", provider: "scripted", efforts: ["Fixed"] },
];

export type ThreadModelSelection = {
  providerInstanceId: string;
  model: string;
  effort: ReasoningEffort;
};

export function providerMeta(kind: string) {
  return providers[(kind in providers ? kind : "codex") as ProviderKindId];
}

export function modelsForProviderKind(kind: string): ModelOption[] {
  const matches = modelCatalog.filter((entry) => entry.provider === kind);
  return matches.length > 0 ? matches : [modelCatalog[0]];
}

export function findModelOption(slug: string, providerKind?: string): ModelOption {
  const exact = modelCatalog.find((entry) => entry.slug === slug);
  if (exact) return exact;
  if (slug.trim()) {
    const kind = (providerKind && providerKind in providers ? providerKind : "codex") as ProviderKindId;
    return {
      slug: slug.trim(),
      label: slug.trim(),
      provider: kind,
      efforts: kind === "scripted" ? ["Fixed"] : ["Low", "Medium", "High"],
    };
  }
  return modelsForProviderKind(providerKind ?? "codex")[0];
}

export function normalizeEffort(raw: string, efforts: readonly ReasoningEffort[]): ReasoningEffort {
  const lowered = raw.trim().toLowerCase();
  const matched = efforts.find((effort) => effort.toLowerCase() === lowered);
  if (matched) return matched;
  if (efforts.includes("High")) return "High";
  return efforts[0] ?? "Fixed";
}

export function effortToWire(effort: ReasoningEffort): string {
  return effort === "Fixed" ? "" : effort.toLowerCase();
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
    return {
      providerInstanceId: "",
      model: preferred?.model || "gpt-5.4-codex",
      effort: normalizeEffort(preferred?.effort || "High", ["Low", "Medium", "High", "XHigh"]),
    };
  }

  const fallbackModel = matched.defaultModel || modelsForProviderKind(matched.provider)[0].slug;
  const modelOpt = findModelOption(preferred?.model || fallbackModel, matched.provider);
  const effort = normalizeEffort(preferred?.effort || matched.defaultEffort || "High", modelOpt.efforts);

  return {
    providerInstanceId: matched.providerInstanceId,
    model: modelOpt.slug,
    effort,
  };
}
