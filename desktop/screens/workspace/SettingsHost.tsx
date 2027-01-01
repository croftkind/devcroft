import { createWorkspaceSettingsDrafts } from "../workspaceSettingsDrafts";
import { workspaceAccentColor, workspaceInitials } from "../hostUtils";
import { token, Scroll, View, cleanup, effect, keymap, platform, untracked, windowSize } from "nsh";
import { Input, Text } from "../fontScale";
import { TitleBar } from "nsh/base";
import { Button, Dialog } from "../../ui";
import { Window as DesktopWindow, isAvailable as desktopAvailable } from "nsh/desktop";
import { refreshSystemMaterials } from "../appearancePreference";
import { SettingsView } from "../SettingsView";
import { PaneFocusRing } from "../navigation/PaneFocusRing";
import {
  canJumpBack, canJumpForward, activeBlockingShortcutScope,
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
  legacyBackdrop, materialStyle,
  WorkspaceMark,
} from "../workspaceUI";
import type { WorkspaceController } from "./workspaceController";

export function createSettingsHost(controller: WorkspaceController) {
  const {
    settingsPage, restoreJumpLocation, workspaces, settingsWorkspace, settingsSearch, settingsCategories, settingsWorkspaces,
    selectSettingsWorkspace, settingsLoadError, bindMapRef, settingsNavRowRefs, settingsSection,
    chooseSettingsSection, usage, dataDir, profiles, reloadProfilesAndWorkspaces, activeWorkspace,
    settingsTarget, resetSettingsTarget, navigate, addPrWorkspace,
  } = controller;

  const SettingsPanelContent = (panelProps: { inWindow?: boolean }) => {
    const draftFor = createWorkspaceSettingsDrafts();
    cleanup(() => settingsSearch.set(""));
    const selectedWorkspace = (id: string) => settingsPage() === "workspace-settings"
      && settingsWorkspace()?.summary.workspaceId === id;
    if (panelProps.inWindow) {
      cleanup(
        keymap.bind(
          {
            escape: () => {
              if (!isRecordingShortcut() && !activeBlockingShortcutScope()
                && (navigationPreset() !== "neovim" || navigationMode() === "normal")) {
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
          macos={panelProps.inWindow ? legacyBackdrop("sidebar") : undefined}
          style={{ width: panelProps.inWindow ? 214 : windowSize().width >= 900 ? 228 : 172 }}
          class={`relative min-h-0 shrink-0 border-r border-dev-divider ${panelProps.inWindow ? chromePaneSurfaceClass() : "bg-dev-sidebar"}`}
        >
          <PaneFocusRing pane="settings-nav" style={panelProps.inWindow ? undefined : { borderTopLeftRadius: 11, borderBottomLeftRadius: 11 }} />
          {panelProps.inWindow ? (
            <TitleBar class="h-11 shrink-0 items-center justify-between px-3">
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
          <View class="mx-2 mb-1 h-8 flex-row items-center gap-1.5 rounded-full bg-dev-glass-hover px-2.5">
            <Icon name="search" size={13} />
            <Input accessibilityLabel="Search Settings" placeholder="Search" value={settingsSearch()}
              onChange={({ value }) => settingsSearch.set(value)}
              onSubmit={() => controller.settingsNavigationRows()[0]?.select()}
              class="min-w-0 flex-1 text-xs text-foreground" />
            {!!settingsSearch() && <IconButton label="Clear Settings search" icon="close" size="xs" onPress={() => settingsSearch.set("")} />}
          </View>
          <Scroll class="min-h-0 flex-1" scrollbar={false} contentClass="gap-0.5 px-2 pb-2">
            {!controller.settingsNavigationRows().length && <Text class="p-2 text-xs text-dev-muted">No matching settings</Text>}
            {!!settingsCategories().length && <Text class="px-2 py-2 text-xs font-semibold text-dev-caption">App Settings</Text>}
            {settingsCategories().map(({ id, icon }) => (
              <Button variant="ghost" ref={bindMapRef(settingsNavRowRefs, id)}
                accessibilityLabel={id} selected={settingsSection() === id}
                class="min-h-9 justify-start gap-2 rounded-lg px-2 hover:bg-dev-glass-hover selected:bg-dev-glass-selected"
                onPress={() => chooseSettingsSection(id)}>
                <View class="size-5 items-center justify-center rounded-md corner-squircle bg-dev-link/10">
                  <Icon name={icon} size={13} color={token("dev-link")} />
                </View>
                <Text class="min-w-0 flex-1 line-clamp-1 text-xs text-foreground">{id}</Text>
              </Button>
            ))}
            {!!settingsWorkspaces().length && <View class="mt-3 border-t border-dev-divider">
              <Text class="px-2 py-2 text-xs font-semibold text-dev-caption">Workspaces</Text>
            </View>}
            {settingsWorkspaces().map((ws) => (
              <Button variant="ghost" ref={bindMapRef(settingsNavRowRefs, ws.workspaceId)}
                accessibilityLabel={`Settings for ${ws.name}`} selected={selectedWorkspace(ws.workspaceId)}
                class="min-h-9 justify-start gap-2 rounded-lg px-2 hover:bg-dev-glass-hover selected:bg-dev-glass-selected"
                onPress={() => void selectSettingsWorkspace(ws.workspaceId)}>
                <WorkspaceMark initials={workspaceInitials(ws.name)} color={ws.accentColor || workspaceAccentColor(ws.workspaceId)} />
                <Text class={`min-w-0 flex-1 line-clamp-1 text-xs ${selectedWorkspace(ws.workspaceId) ? "font-semibold text-dev-link" : "text-foreground"}`}>{ws.name}</Text>
                {draftFor(ws.workspaceId).dirty() && <View accessibilityLabel="Unsaved changes" class="size-1.5 rounded-full bg-warning" />}
                {activeWorkspace()?.summary.workspaceId === ws.workspaceId && (
                  <Text class="shrink-0 text-[11px] font-medium text-success">Active</Text>
                )}
              </Button>
            ))}
            {!settingsSearch() && !workspaces().length && <Text class="px-2 text-xs text-muted-foreground">No workspaces yet</Text>}
            {!!settingsLoadError() && <Text role="alert" class="px-2 text-xs text-dev-error-label">{settingsLoadError()}</Text>}
          </Scroll>
        </View>
        <View class="min-w-0 flex-1 bg-background">
          {panelProps.inWindow && <TitleBar class="h-11 shrink-0 items-center px-3">
            <View class="flex-row items-center rounded-full p-0.5" style={materialStyle("group")}>
              <IconButton label="Back" icon="arrowLeft" size="sm" disabled={!canJumpBack()} onPress={() => void restoreJumpLocation(jumpBack())} />
              <IconButton label="Forward" icon="arrowLeft" size="sm" style={{ transform: [{ rotate: "180deg" }] }}
                disabled={!canJumpForward()} onPress={() => void restoreJumpLocation(jumpForward())} />
            </View>
          </TitleBar>}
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
        </View>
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
      const parent = untracked(() => DesktopWindow.get("main")?.state());
      const visible = parent?.display?.visibleBounds;
      const width = Math.min(1000, visible?.size.width ?? 1000);
      const height = Math.min(680, visible?.size.height ?? 680);
      const position = parent && visible ? {
        x: Math.max(visible.origin.x, Math.min(visible.origin.x + visible.size.width - width,
          parent.bounds.origin.x + (parent.bounds.size.width - width) / 2)),
        y: Math.max(visible.origin.y, Math.min(visible.origin.y + visible.size.height - height,
          parent.bounds.origin.y + (parent.bounds.size.height - height) / 2)),
      } : "parentCenter";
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
          defaultSize: { width, height },
          minSize: { width: 640, height: 480 },
          defaultPosition: position,
          smoothWheel: true,
          backdrop: platform.os === "macos" ? "sidebar" : "none",
          titleBar: {
            style: "hidden",
            height: 44,
            controlsOffset: platform.os === "macos" ? { x: 15, y: 15 } : undefined,
          },
          closeOnEscape,
        },
      );
      win.on("focusChange", ({ focused }) => { if (focused) refreshSystemMaterials(); });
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
