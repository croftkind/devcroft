export const effortDescriptions = {
  Low: "Fast, light reasoning",
  Medium: "Balanced speed & depth",
  High: "Thorough multi-step reasoning",
  Max: "Most extensive reasoning",
  Fixed: "",
};

export type ReasoningEffort = keyof typeof effortDescriptions;

const claude = { name: "Claude", label: "Anthropic Claude", color: "#e17c46" };
const codex = { name: "Codex", label: "OpenAI Codex", color: "#75cda7" };
const gemini = { name: "Gemini", label: "Google Gemini", color: "#81aaf8" };

export const models = {
  opus: { label: "Claude Opus 4.6", provider: claude, efforts: ["Low", "Medium", "High", "Max"] },
  sonnet: { label: "Claude Sonnet 4.6", provider: claude, efforts: ["Low", "Medium", "High"] },
  haiku: { label: "Claude Haiku 4.5", provider: claude, efforts: ["Fixed"] },
  codex: { label: "GPT-5.4 Codex", provider: codex, efforts: ["Low", "Medium", "High"] },
  gemini: { label: "Gemini", provider: gemini, efforts: ["Low", "Medium", "High"] },
} satisfies Record<string, { label: string; provider: typeof claude; efforts: ReasoningEffort[] }>;

type ModelId = keyof typeof models;
export type ModelSelection = { model: ModelId; effort: ReasoningEffort };

export const modelIds = Object.keys(models) as ModelId[];
export const defaultModelSelection: ModelSelection = { model: "opus", effort: "High" };

export function selectModel(model: ModelId, effort: ReasoningEffort): ModelSelection {
  const efforts: ReasoningEffort[] = models[model].efforts;
  return { model, effort: efforts.includes(effort) ? effort : efforts.includes("High") ? "High" : efforts[0] };
}
