import { cleanup, mount, platform, signal } from "nsh";
import { Application, Window, isAvailable as desktopAvailable, type WindowRef } from "nsh/desktop";
import { HostBridge } from "devcroft/native";
import { systemOpaqueSurfaces } from "./ui/glass";
import { refreshSystemMaterials } from "./screens/appearancePreference";
import { createInboxStore } from "./screens/inboxStore";
import { createNotificationCenter } from "./screens/notificationCenter";
import { WorkspaceLayout } from "./screens/WorkspaceLayout";

function App() {
  const windowOpen = signal(true);
  const devMode = signal(false);
  const workspaceNames = signal<Record<string, string>>({});
  const pendingNotificationItemId = signal<string | null>(null);
  let windowRef: WindowRef | null = null;

  const reopenMainWindow = () => {
    windowOpen.set(true);
    windowRef?.focus();
  };

  if (desktopAvailable) {
    if (platform.os === "macos") {
      const observer = HostBridge.observeDisplayOptions(value => systemOpaqueSurfaces.set(value));
      cleanup(() => observer.close());
      refreshSystemMaterials();
    }
    Application.setQuitMode("platform");
    cleanup(Application.on("reopen", reopenMainWindow));
  }

  const notifications = createNotificationCenter({
    workspaceName: (workspaceId) => workspaceNames()[workspaceId],
    onPressItem: (inboxItemId) => {
      reopenMainWindow();
      pendingNotificationItemId.set(inboxItemId);
    },
  });

  const inbox = createInboxStore(true, {
    onSnapshot: (highWaterSeq, items) => notifications.recordSnapshot(true, highWaterSeq, items),
    onLiveItem: (event, item) => notifications.handleLiveItem(true, event, item),
    onItemRead: (inboxItemId) => notifications.closeItem(inboxItemId),
  });

  const agentActivity = createInboxStore(false, {
    onSnapshot: (highWaterSeq, items) => notifications.recordSnapshot(false, highWaterSeq, items),
    onLiveItem: (event, item) => notifications.handleLiveItem(false, event, item),
    onItemRead: (inboxItemId) => notifications.closeItem(inboxItemId),
  });

  const renderLayout = () => (
    <WorkspaceLayout
      inbox={inbox}
      agentActivity={agentActivity}
      notifications={notifications}
      pendingNotificationItemId={pendingNotificationItemId}
      clearPendingNotificationItemId={() => pendingNotificationItemId.set(null)}
      onDevModeChange={(isDev) => devMode.set(isDev)}
      onWorkspacesLoaded={(list) => {
        const next: Record<string, string> = {};
        for (const ws of list) next[ws.workspaceId] = ws.name;
        workspaceNames.set(next);
      }}
    />
  );

  if (!desktopAvailable) return renderLayout();

  return (
    <Window
      id="main"
      title={devMode() ? "Devcroft [DEV]" : "Devcroft"}
      titleBar={{
        style: "hidden", height: 52,
        controlsOffset: platform.os === "macos" ? { x: 19, y: 19 } : undefined,
      }}
      backdrop={platform.os === "macos" ? "sidebar" : "none"}
      defaultSize={{ width: 1440, height: 900 }}
      minSize={{ width: 540, height: 420 }}
      smoothWheel
      restoreBounds
      open={windowOpen()}
      onFocusChange={({ focused }) => { if (focused) refreshSystemMaterials(); }}
      onOpenChange={({ open }) => {
        windowOpen.set(open);
        if (!open) windowRef = null;
      }}
      ref={(node) => { windowRef = node; }}
    >
      {() => windowOpen() ? renderLayout() : null}
    </Window>
  );
}

mount(App);
