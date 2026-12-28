import { signal } from "nsh";
import { type GeneralChatTarget } from "./GeneralChatsView";
import { type SettingsSectionId } from "./SettingsView";
import { type PullRequestTarget } from "./PullRequestView";
import { type WikiPageDraft, type WikiTarget } from "./WikiView";

export const globalDestinations = [
  { id: "sessions", label: "Workspaces", icon: "grid" },
  { id: "general-chats", label: "General Chats", icon: "chat", description: "Profile conversations with host access" },
  { id: "wiki", label: "Wiki", icon: "book", description: "Shared Markdown knowledge base" },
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
  const wikiMounted = signal(false);
  const chatMounted = signal(false);
  const wikiDrafts = new Map<string, WikiPageDraft>();
  const settingsSection = signal<SettingsSectionId>("Profiles & Providers");
  const selectedEntryId = signal<string>("");
  return { page, settingsPage, generalChatTarget, prTarget, activePrId, wikiTarget, activeWikiSlug, chatMounted, wikiMounted, wikiDrafts, settingsSection, selectedEntryId };
}
