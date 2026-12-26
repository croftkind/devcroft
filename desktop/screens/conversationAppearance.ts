import { Storage, signal } from "nsh";

const key = "devcroft.ui.compactConversation";
export const compactConversation = signal(false);

void Storage.getItem(key)
  .then((value) => compactConversation.set(value === "true"))
  .catch(() => {});

export function toggleCompactConversation() {
  compactConversation.update((value) => !value);
  void Storage.setItem(key, String(compactConversation())).catch(() => {});
}
