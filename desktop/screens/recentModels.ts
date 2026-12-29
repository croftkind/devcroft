import { Storage, signal } from "nsh";
import type { ProviderInstanceDto } from "devcroft/native";
import { findModelOption, modelsForInstance, normalizeEffort, type ThreadModelSelection } from "./workspaceModels";

const storageKey = "devcroft.modelPicker.recentByProfile";
export const recentModelLimit = 5;

// Keep the last effort even after a model drops out of the five visible shortcuts.
const history = signal<Record<string, ThreadModelSelection[]>>({});

export function modelKey(instanceId: string, slug: string) {
  return JSON.stringify([instanceId, slug]);
}

export function modelHistory(profileId: string): readonly ThreadModelSelection[] {
  return history()[profileId] ?? [];
}

// Serialize updates behind the initial read so an early send can't lose saved history.
let pending = Storage.getItem(storageKey).then((raw) => {
  if (!raw) return;
  const profiles: Record<string, ThreadModelSelection[]> = {};
  for (const [id, entries] of Object.entries(JSON.parse(raw))) {
    if (!Array.isArray(entries)) continue;
    profiles[id] = entries.filter((entry) => typeof entry?.providerInstanceId === "string"
      && typeof entry.model === "string" && typeof entry.effort === "string");
  }
  history.set(profiles);
}).catch(() => {});

export function recordModelUse(inst: ProviderInstanceDto | undefined, selection: ThreadModelSelection) {
  if (!inst) return;
  const { profileId, providerInstanceId } = inst;
  const model = findModelOption(selection.model || inst.defaultModel, inst.provider, modelsForInstance(inst));
  const effort = normalizeEffort(selection.effort || inst.defaultEffort || model.defaultEffort || "", model.efforts);
  const entry = { providerInstanceId, model: model.slug, effort };
  pending = pending.then(async () => {
    const previous = modelHistory(profileId);
    const matches = (item: ThreadModelSelection) =>
      item.providerInstanceId === providerInstanceId && item.model === entry.model;
    if (previous[0] && matches(previous[0]) && previous[0].effort === effort) return;
    history.update((all) => ({ ...all, [profileId]: [entry, ...previous.filter((item) => !matches(item))] }));
    await Storage.setItem(storageKey, JSON.stringify(history()));
  }).catch(() => {});
}
