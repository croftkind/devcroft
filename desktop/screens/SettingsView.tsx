import { Scroll, View, computed, effect, type ScrollRef, type ViewRef } from "nsh";
import { AppearanceSettings } from "./AppearanceSettings";
import { DataDirectorySettings } from "./DataDirectorySettings";
import { paneBorderStyle, registerPane } from "./navigation/paneRegistry";
import { setActivePane } from "./navigation/navigationStore";
import { Text } from "./fontScale";
import { ProviderLoginDialog } from "./ProviderLoginDialog";
import { PrWatchRulesSettings } from "./PrWatchRulesSettings";
import { WorkspaceStorageSettings } from "./WorkspaceStorageSettings";
import { KeybindingsSettings } from "./navigation/KeybindingsSettings";
import { type SettingsViewProps, settingsSectionMeta, workspaceSettingsSectionMeta, cardClass } from "./settings/settingsMeta";
import { createProfileSettings } from "./settings/ProfileSettings";
import { createWorkspaceSettings } from "./settings/WorkspaceSettings";
export { globalSettingsSectionMeta, workspaceSettingsSectionMeta, settingsSectionMeta, settingsSections, type SettingsSectionId } from "./settings/settingsMeta";

export function SettingsView(props: SettingsViewProps) {
  const { providerLogin, githubStatusVersion, ProfileSettings } = createProfileSettings(props);
  const { WorkspaceSettings } = createWorkspaceSettings(props);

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

  effect(() => {
    void props.section;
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
        class="min-h-0 flex-1 border border-transparent bg-dev-field"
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
      <View class="w-full max-w-[600px] gap-3.5">
        {props.section !== "PR Watch Rules" && (
          <View class="gap-1 pr-8">
            <Text class="text-[16px] font-semibold text-dev-foreground">{currentMeta().id}</Text>
            <Text class="text-[12px] text-dev-subtle">{workspaceSettingsSectionMeta.some(({ id }) => id === props.section) && props.workspace
              ? `${props.workspace.summary.name} · ${currentMeta().subtitle}`
              : currentMeta().subtitle}</Text>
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
        ) : props.section === "Storage & Cleanup" ? (
          hasWorkspace() ? (
            <WorkspaceStorageSettings
              workspace={props.workspace!}
              onWorkspaceChanged={props.onWorkspaceChanged}
            />
          ) : (
            <View class={cardClass}>
              <Text class="text-[12.5px] text-dev-muted">Select or create a workspace to inspect checkout storage and cleanup policies.</Text>
            </View>
          )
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
          <WorkspaceSettings />
        )}
      </View>
      </Scroll>
      </View>
    </>
  );
}
