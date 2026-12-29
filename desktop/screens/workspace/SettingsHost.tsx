import { createWorkspaceSettingsDrafts } from "../workspaceSettingsDrafts";
import { workspaceAccentColor, workspaceInitials } from "../hostUtils";
import { token, Scroll, View, cleanup, effect, keymap, platform, untracked, windowSize } from "nsh";
import { Text } from "../fontScale";
import { TitleBar } from "nsh/base";
import { Button, Dialog } from "../../ui";
import { Window as DesktopWindow, isAvailable as desktopAvailable } from "nsh/desktop";
import { SettingsView, globalSettingsSectionMeta } from "../SettingsView";
import { PaneFocusRing } from "../navigation/PaneFocusRing";
import {
  isRecordingShortcut,
  jumpAlternate,
  jumpBack,
  jumpForward,
  navigationMode,
  navigationPreset,
  setActivePane,
} from "../navigation/navigationStore";
import {
  Icon,
  IconButton,
  chromePaneSurfaceClass,
  rootWindowSurfaceClass,
  paneMacosProps,
  WorkspaceMark,
} from "../workspaceUI";
import type { WorkspaceController } from "./workspaceController";

export function createSettingsHost(controller: WorkspaceController) {
  const {
    settingsPage, restoreJumpLocation, workspaces, settingsWorkspace,
    selectSettingsWorkspace, settingsLoadError, bindMapRef, settingsNavRowRefs, settingsSection,
    chooseSettingsSection, usage, dataDir, profiles, reloadProfilesAndWorkspaces, activeWorkspace,
    settingsTarget, resetSettingsTarget, navigate, addPrWorkspace,
  } = controller;

  const SettingsPanelContent = (panelProps: { inWindow?: boolean }) => {
    const draftFor = createWorkspaceSettingsDrafts();
    const selectedWorkspace = (id: string) => settingsPage() === "workspace-settings"
      && settingsWorkspace()?.summary.workspaceId === id;
    if (panelProps.inWindow) {
      cleanup(
        keymap.bind(
          {
            escape: () => {
              if (navigationPreset() === "neovim" && navigationMode() === "normal" && !isRecordingShortcut()) {
                settingsPage.set(undefined);
              }
            },
            "ctrl+o": () => {
              if (navigationPreset() === "neovim" && navigationMode() === "normal" && !isRecordingShortcut()) {
                void restoreJumpLocation(jumpBack());
              }
            },
            "ctrl+6": () => {
              if (navigationPreset() === "neovim" && navigationMode() === "normal" && !isRecordingShortcut()) {
                void restoreJumpLocation(jumpAlternate());
              }
            },
            "mod+[": () => {
              if (!isRecordingShortcut()) {
                void restoreJumpLocation(jumpBack());
              }
            },
            "mod+]": () => {
              if (!isRecordingShortcut()) {
                void restoreJumpLocation(jumpForward());
              }
            },
          },
          { when: "notEditing" },
        ),
      );
    }
    return (
    <View class="min-h-0 min-w-0 flex-1 flex-row">
      <View
        ref={(node) => { controller.settingsNavigationRef = node; }}
        focusable
        onFocusIn={() => setActivePane("settings-nav")}
        macos={panelProps.inWindow ? paneMacosProps : undefined}
        style={{ width: panelProps.inWindow ? 214 : windowSize().width >= 900 ? 228 : 172 }}
        class={`relative min-h-0 shrink-0 border-r border-dev-divider ${panelProps.inWindow ? chromePaneSurfaceClass() : "bg-dev-sidebar"}`}
      >
        <PaneFocusRing pane="settings-nav" style={panelProps.inWindow ? undefined : { borderTopLeftRadius: 11, borderBottomLeftRadius: 11 }} />
        {panelProps.inWindow ? (
          <TitleBar class="h-11 shrink-0 items-center justify-between pr-3" style={{ paddingLeft: platform.os === "macos" ? 84 : 12 }}>
            <Text class="text-[13px] font-semibold text-dev-foreground">
              Settings
            </Text>
          </TitleBar>
        ) : (
          <View class="h-11 shrink-0 flex-row items-center justify-between px-3">
            <Text class="text-[13px] font-semibold text-dev-foreground">
              Settings
            </Text>
            {settingsPage() === "settings" && (
              <Text class="rounded border border-dev-outline bg-dev-card px-1 py-0.5 font-mono text-[10px] text-dev-caption">
                {keymap.label("mod+,")}
              </Text>
            )}
          </View>
        )}
        <Scroll class="min-h-0 flex-1" scrollbar={false} contentClass="gap-0.5 px-2 pb-2">
          <Text class="px-2 py-2 text-xs font-semibold text-dev-caption">App Settings</Text>
          {globalSettingsSectionMeta.map(({ id, icon }) => (
            <Button variant="ghost" ref={bindMapRef(settingsNavRowRefs, id)}
              accessibilityLabel={id} selected={settingsSection() === id}
              class="min-h-9 justify-start gap-2 rounded-lg px-2 selected:bg-dev-cursor-fill"
              onPress={() => chooseSettingsSection(id)}>
              <Icon name={icon} size={14} color={settingsSection() === id ? token("dev-foreground") : token("dev-caption")} />
              <Text class="min-w-0 flex-1 line-clamp-1 text-xs text-foreground">{id}</Text>
            </Button>
          ))}
          <View class="mt-3 border-t border-dev-divider">
            <Text class="px-2 py-2 text-xs font-semibold text-dev-caption">Workspaces</Text>
          </View>
          {workspaces().map((ws) => (
            <Button variant="ghost" ref={bindMapRef(settingsNavRowRefs, ws.workspaceId)}
              accessibilityLabel={`Settings for ${ws.name}`} selected={selectedWorkspace(ws.workspaceId)}
              class="min-h-9 justify-start gap-2 rounded-lg px-2 selected:bg-dev-cursor-fill"
              onPress={() => void selectSettingsWorkspace(ws.workspaceId)}>
              <WorkspaceMark initials={workspaceInitials(ws.name)} color={ws.accentColor || workspaceAccentColor(ws.workspaceId)} />
              <Text class={`min-w-0 flex-1 line-clamp-1 text-xs ${selectedWorkspace(ws.workspaceId) ? "font-semibold text-dev-link" : "text-foreground"}`}>{ws.name}</Text>
              {draftFor(ws.workspaceId).dirty() && <View accessibilityLabel="Unsaved changes" class="size-1.5 rounded-full bg-warning" />}
              {activeWorkspace()?.summary.workspaceId === ws.workspaceId && (
                <Text class="shrink-0 text-[11px] font-medium text-success">Active</Text>
              )}
            </Button>
          ))}
          {!workspaces().length && <Text class="px-2 text-xs text-muted-foreground">No workspaces yet</Text>}
          {!!settingsLoadError() && <Text role="alert" class="px-2 text-xs text-dev-error-label">{settingsLoadError()}</Text>}
        </Scroll>
      </View>
      <SettingsView
        section={settingsSection()}
        draftFor={draftFor}
        activeWorkspace={activeWorkspace()?.summary}
        onSectionChange={chooseSettingsSection}
        usage={usage}
        dataDir={dataDir()}
        profiles={profiles()}
        workspace={settingsWorkspace()}
        onDataDirChanged={(info) => dataDir.set(info)}
        onProfilesChanged={reloadProfilesAndWorkspaces}
        onWorkspaceChanged={(ws) => {
          const id = ws.summary.workspaceId;
          if (id === activeWorkspace()?.summary.workspaceId) activeWorkspace.set(ws);
          if (id === settingsTarget()?.summary.workspaceId) settingsTarget.set(ws);
          workspaces.update((items) => items.map((item) => item.workspaceId === id ? ws.summary : item));
        }}
        onWorkspaceDeleted={async (id) => {
          const wasActive = id === activeWorkspace()?.summary.workspaceId;
          resetSettingsTarget();
          await reloadProfilesAndWorkspaces();
          if (wasActive) navigate("sessions");
        }}
        onAddPullRequest={() => {
          addPrWorkspace.set(settingsWorkspace());
          settingsPage.set(undefined);
        }}
      />
      {!panelProps.inWindow && (
        <View class="absolute right-3 top-3">
          <IconButton label="Close settings" icon="close" iconSize={13} class="h-6 w-6 rounded-full bg-dev-card" onPress={() => settingsPage.set(undefined)} />
        </View>
      )}
    </View>
    );
  };

  if (desktopAvailable) {
    effect(() => {
      const current = settingsPage();
      const closeOnEscape = navigationPreset() !== "neovim";
      const existing = untracked(() => DesktopWindow.get("settings"));
      if (!current) {
        if (existing) {
          existing.close();
          untracked(() => DesktopWindow.get("main"))?.focus();
        }
        return;
      }
      const title = "Settings";
      if (existing) {
        existing.set({ title, closeOnEscape });
        existing.focus();
        return;
      }
      const win = DesktopWindow.open(
        () => (
          <View
            accessibilityLabel="Settings window"
            class={`min-h-0 flex-1 antialiased ${rootWindowSurfaceClass()}`}
          >
            <SettingsPanelContent inWindow />
          </View>
        ),
        {
          id: "settings",
          parent: "main",
          title,
          defaultSize: { width: 1000, height: 680 },
          minSize: { width: 640, height: 480 },
          defaultPosition: "parentCenter",
          backdrop: platform.os === "macos" ? "sidebar" : "none",
          titleBar: {
            style: "hidden",
            height: 44,
            controlsOffset: platform.os === "macos" ? { x: 15, y: 15 } : undefined,
          },
          closeOnEscape,
        },
      );
      win.on("close", () => {
        if (untracked(settingsPage)) settingsPage.set(undefined);
        untracked(() => DesktopWindow.get("main"))?.focus();
      });
    });
    cleanup(() => {
      untracked(() => DesktopWindow.get("settings"))?.close();
    });
  }

  const SettingsDialog = () => (
    <Dialog
      accessibilityLabel="Settings dialog"
      backdropClass="bg-dev-scrim"
      class="absolute inset-x-0 top-0 items-center justify-center"
      style={{ bottom: navigationPreset() === "neovim" ? 24 : 0 }}
      closeOnEscape={navigationPreset() !== "neovim"}
      onOpenChange={({ open }) => { if (!open) settingsPage.set(undefined); }}
    >
      <View class="overflow-hidden rounded-xl corner-squircle border border-dev-outline bg-dev-field shadow-2xl"
        style={{ width: Math.min(980, windowSize().width - 32), height: Math.min(680, windowSize().height - 32) }}>
        <SettingsPanelContent />
      </View>
    </Dialog>
  );

  return {
    SettingsDialog,
  };
}
