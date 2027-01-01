import { token, Scroll, View, computed, effect, type ScrollRef, type ViewRef } from "nsh";
import { AppearanceSettings } from "./AppearanceSettings";
import { DataDirectorySettings } from "./DataDirectorySettings";
import { paneBorderStyle, registerPane } from "./navigation/paneRegistry";
import { setActivePane } from "./navigation/navigationStore";
import { Text } from "./fontScale";
import { ProviderLoginDialog } from "./ProviderLoginDialog";
import { PrWatchRulesSettings } from "./PrWatchRulesSettings";
import { WorkspaceStorageSettings } from "./WorkspaceStorageSettings";
import { KeybindingsSettings } from "./navigation/KeybindingsSettings";
import { type SettingsSectionId, type SettingsViewProps, settingsSectionMeta, workspaceSettingsSectionMeta } from "./settings/settingsMeta";
import { createProfileSettings } from "./settings/ProfileSettings";
import { Icon, Tab, Tabs } from "../ui";
import { WorkspaceMark } from "./workspaceUI";
import { workspaceAccentColor, workspaceInitials } from "./hostUtils";
import { WorkspaceGeneralSettings } from "./WorkspaceGeneralSettings";
import { WorkspaceRepositories } from "./WorkspaceRepositories";
export { globalSettingsSectionMeta, workspaceSettingsSectionMeta, settingsSectionMeta, settingsSections, type SettingsSectionId } from "./settings/settingsMeta";

export function SettingsView(props: SettingsViewProps) {
  const { providerLogin, githubStatusVersion, ProfileSettings } = createProfileSettings(props);

  const currentMeta = () => settingsSectionMeta.find(({ id }) => id === props.section) ?? settingsSectionMeta[0];
  const workspaceId = computed(() => props.workspace?.summary.workspaceId);
  const workspaceSection = () => workspaceSettingsSectionMeta.some(({ id }) => id === props.section);
  const sectionDirty = (section: SettingsSectionId) => {
    const draft = props.draftFor(workspaceId()!);
    if (section === "General") return !!draft.general();
    if (section === "Repositories") return !!draft.url();
    if (section === "Storage & Cleanup") return !!draft.policy();
    return draft.ruleDirty();
  };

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

  effect(() => {
    void props.section;
    void workspaceId();
    settingsScrollY = 0;
    settingsScroll?.scrollTo({ y: 0, animated: false });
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
        class="min-h-0 flex-1 border border-transparent bg-background"
        style={{ ...paneBorderStyle("settings-body"), borderTopRightRadius: 11, borderBottomRightRadius: 11 }}
      >
      <Scroll
        ref={(node) => { settingsScroll = node; }}
        onScroll={({ offset }) => {
          settingsScrollY = offset.y;
        }}
        class="min-h-0 flex-1"
        contentClass="items-center p-6"
      >
      <View class="w-full max-w-[840px] gap-4">
        {workspaceSection() && props.workspace ? (
          <View class="gap-4">
            <View class="flex-row items-center gap-3 pr-8">
              <WorkspaceMark size="large" initials={workspaceInitials(props.workspace.summary.name)}
                color={props.workspace.summary.accentColor || workspaceAccentColor(props.workspace.summary.workspaceId)} />
              <View class="min-w-0 flex-1 gap-1">
                <Text class="line-clamp-1 text-xl font-semibold text-foreground">{props.workspace.summary.name}</Text>
                <Text class="line-clamp-1 text-xs text-muted-foreground">
                  {workspaceId() === props.activeWorkspace?.workspaceId ? "Active workspace"
                    : props.activeWorkspace ? `Editing settings only · ${props.activeWorkspace.name} stays active` : "Workspace settings"}
                </Text>
              </View>
            </View>
            <Tabs accessibilityLabel="Workspace settings tabs" class="flex-wrap self-start gap-1 rounded-xl p-1">
              {workspaceSettingsSectionMeta.map(({ id }) => (
                <Tab accessibilityLabel={id} selected={props.section === id} onPress={() => props.onSectionChange(id)}
                  class="min-h-7 flex-row gap-1 rounded-lg px-2">
                  <Text class={`text-xs font-medium ${props.section === id ? "text-dev-link" : "text-muted-foreground"}`}>{id}</Text>
                  {id === "Repositories" && <Text class="text-xs text-muted-foreground">{props.workspace?.repos.filter((r) => !r.removedAtMs).length}</Text>}
                  {sectionDirty(id) && <View accessibilityLabel={`Unsaved ${id} changes`} class="size-1.5 rounded-full bg-warning" />}
                </Tab>
              ))}
            </Tabs>
          </View>
        ) : (
          <View class="flex-row items-center gap-3 pb-2 pr-8">
            <View class="size-11 shrink-0 items-center justify-center rounded-xl corner-squircle bg-dev-link/10">
              <Icon name={currentMeta().icon} size={24} color={token("dev-link")} />
            </View>
            <View class="min-w-0 flex-1 gap-1">
              <Text class="text-(length:--text-page) font-semibold text-foreground">{currentMeta().id}</Text>
              <Text class="text-xs text-muted-foreground">{currentMeta().subtitle}</Text>
            </View>
          </View>
        )}

        {() => props.section === "Data Directory" ? (
          <DataDirectorySettings dataDir={props.dataDir} onDataDirChanged={props.onDataDirChanged} />
        ) : props.section === "Appearance" ? (
          <AppearanceSettings />
        ) : props.section === "Keybindings" ? (
          <KeybindingsSettings />
        ) : props.section === "Profiles & Providers" ? (
          <ProfileSettings />
        ) : (() => {
          // Key the mounted page by workspace ID. A tab switch or workspace
          // change disposes its requests, while edits stay with their owner.
          const id = workspaceId();
          if (!id) return <Text class="text-xs text-muted-foreground">Select or create a workspace to manage its settings.</Text>;
          const draft = props.draftFor(id);
          if (props.section === "Storage & Cleanup") return (
            <WorkspaceStorageSettings workspace={props.workspace!} draft={draft} onWorkspaceChanged={props.onWorkspaceChanged} />
          );
          if (props.section === "PR Watch Rules") return (
            <PrWatchRulesSettings workspace={props.workspace!} draft={draft} onAddPullRequest={props.onAddPullRequest} />
          );
          if (props.section === "Repositories") return (
            <WorkspaceRepositories workspace={props.workspace!} draft={draft} onWorkspaceChanged={props.onWorkspaceChanged} />
          );
          return (
            <WorkspaceGeneralSettings workspace={props.workspace!} draft={draft} profiles={props.profiles}
              onWorkspaceChanged={props.onWorkspaceChanged} onProfilesChanged={props.onProfilesChanged}
              onWorkspaceDeleted={props.onWorkspaceDeleted} />
          );
        })()}
      </View>
      </Scroll>
      </View>
    </>
  );
}
