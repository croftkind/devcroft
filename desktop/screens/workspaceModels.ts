export const effortDescriptions = {
  Low: "Fast, light reasoning",
  Medium: "Balanced speed & depth",
  High: "Thorough multi-step reasoning",
  XHigh: "Extra-high reasoning depth",
  Max: "Most extensive reasoning",
  Fixed: "",
};

export type ReasoningEffort = keyof typeof effortDescriptions;

export const providers = {
  claude: { id: "claude", name: "Claude", label: "Anthropic Claude", color: "#e17c46" },
  codex: { id: "codex", name: "Codex", label: "OpenAI Codex", color: "#44c797" },
  antigravity: { id: "antigravity", name: "Antigravity", label: "Google Antigravity", color: "#5c8ef7" },
} as const;

export type ProviderId = keyof typeof providers;
export const providerIds = Object.keys(providers) as ProviderId[];

export const models = {
  opus: { label: "Claude Opus 4.6", slug: "claude-opus-4-6", provider: providers.claude, efforts: ["Low", "Medium", "High", "XHigh", "Max"] },
  sonnet: { label: "Claude Sonnet 4.6", slug: "claude-sonnet-4-6", provider: providers.claude, efforts: ["Low", "Medium", "High"] },
  haiku: { label: "Claude Haiku 4.5", slug: "claude-haiku-4-5", provider: providers.claude, efforts: ["Fixed"] },
  codex: { label: "GPT-5.4 Codex", slug: "gpt-5-4-codex", provider: providers.codex, efforts: ["Low", "Medium", "High", "XHigh"] },
  codex53: { label: "GPT-5.3 Codex", slug: "gpt-5-3-codex", provider: providers.codex, efforts: ["Low", "Medium", "High", "XHigh"] },
  o3pro: { label: "o3-pro", slug: "o3-pro", provider: providers.codex, efforts: ["Low", "Medium", "High", "XHigh"] },
  gemini: { label: "Gemini 2.5 Pro", slug: "gemini-2-5-pro", provider: providers.antigravity, efforts: ["Low", "Medium", "High"] },
  geminiFlash: { label: "Gemini 2.5 Flash", slug: "gemini-2-5-flash", provider: providers.antigravity, efforts: ["Low", "Medium", "High"] },
} satisfies Record<string, { label: string; slug: string; provider: (typeof providers)[ProviderId]; efforts: ReasoningEffort[] }>;

export type ModelId = keyof typeof models;
export type ModelSelection = { model: ModelId; effort: ReasoningEffort };

export const modelIds = Object.keys(models) as ModelId[];
export const defaultModelSelection: ModelSelection = { model: "opus", effort: "High" };

export function selectModel(model: ModelId, effort: ReasoningEffort): ModelSelection {
  const efforts: ReasoningEffort[] = models[model].efforts;
  return { model, effort: efforts.includes(effort) ? effort : efforts.includes("High") ? "High" : efforts[0] };
}
