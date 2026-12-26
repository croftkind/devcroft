import { computed, signal } from "nsh";
import { type GeneralChatTarget } from "./GeneralChatsView";
import { type SettingsSectionId } from "./SettingsView";
import { type PullRequestTarget } from "./PullRequestView";
import { type WikiPageDraft, type WikiTarget } from "./WikiView";

export const globalDestinations = [
  { id: "sessions", label: "Workspaces", icon: "grid" },
  { id: "general-chats", label: "General Chats", icon: "chat", menuLabel: "General Chat", description: "Scratch chats across profiles" },
  { id: "wiki", label: "Wiki", icon: "book", menuLabel: "Knowledge Wiki", description: "Local markdown vault" },
  { id: "settings", label: "Settings", icon: "settings" },
] as const;

export type Page = (typeof globalDestinations)[number]["id"] | "tasks" | "editor" | "artifacts" | "pull-requests" | "workspace-settings";

export function createWorkspaceNavigation() {
  // --- Navigation & selection ---
  const page = signal<Page>("sessions");
  const settingsPage = signal<"settings" | "workspace-settings">();
  const generalChatTarget = signal<GeneralChatTarget>();

  const prTarget = signal<PullRequestTarget>();

  const activePrId = signal("");
  const wikiTarget = signal<WikiTarget>();
  const activeWikiSlug = signal("");
  const wikiPending = signal(false);
  const wikiMounted = computed(() => page() === "wiki" || wikiPending());
  const wikiDrafts = new Map<string, WikiPageDraft>();
  const settingsSection = signal<SettingsSectionId>("Profiles & Providers");
  const selectedEntryId = signal<string>("");
  return { page, settingsPage, generalChatTarget, prTarget, activePrId, wikiTarget, activeWikiSlug, wikiPending, wikiMounted, wikiDrafts, settingsSection, selectedEntryId };
}
