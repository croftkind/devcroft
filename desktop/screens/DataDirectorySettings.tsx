import { token, View, effect, signal } from "nsh";
import { Input, Text } from "./fontScale";
import { Button } from "../ui";
import { Application } from "nsh/desktop";
import { HostBridge, type DataDirectoryInfoDto } from "devcroft/native";
import { pickFolder } from "./fileDialogs";
import { Icon } from "./workspaceUI";

const cardClass = "gap-4 rounded-xl border border-dev-outline bg-dev-panel p-4";
const monoInputClass = "h-9 rounded-lg border border-dev-outline bg-dev-field px-3 font-mono text-xs text-dev-body placeholder:text-dev-placeholder focus:border-dev-focus";
const secondaryBtnClass = "h-8 shrink-0 flex-row items-center justify-center gap-1.5 rounded-lg border border-dev-field-outline bg-dev-card px-3 hover:bg-dev-hover disabled:opacity-45";
const primaryBtnClass = "h-8 shrink-0 flex-row items-center justify-center gap-1.5 rounded-lg bg-dev-foreground px-3.5 hover:bg-dev-action-hover disabled:opacity-45";
export function DataDirectorySettings(props: { dataDir: DataDirectoryInfoDto | null; onDataDirChanged: (info: DataDirectoryInfoDto) => void }) {
  // --- Data directory state ---
  const dataDirInput = signal(props.dataDir?.savedDir || props.dataDir?.activeDir || "");
  const dataDirPending = signal(false);
  const dataDirMessage = signal("");
  const dataDirError = signal("");

  effect(() => {
    const info = props.dataDir;
    if (info) {
      dataDirInput.set(info.savedDir || info.activeDir);
    }
  });

  const saveDataDir = async (nextDir: string) => {
    if (dataDirPending()) return;
    dataDirPending.set(true);
    dataDirError.set("");
    dataDirMessage.set("");
    try {
      const updated = await HostBridge.setDataDirectory(nextDir.trim());
      props.onDataDirChanged(updated);
      dataDirInput.set(updated.savedDir || updated.activeDir);
      dataDirMessage.set(
        updated.restartRequired
          ? "Saved. Restart the host and app to switch to the new folder."
          : "Storage folder saved.",
      );
    } catch (err) {
      dataDirError.set(err instanceof Error ? err.message : String(err));
    } finally {
      dataDirPending.set(false);
    }
  };

  const browseDataDir = async () => {
    if (dataDirPending()) return;
    dataDirError.set("");
    dataDirMessage.set("");
    try {
      const initial = dataDirInput().trim() || props.dataDir?.activeDir || props.dataDir?.defaultDir || "";
      const picked = await pickFolder("Choose Devcroft Data Directory", initial);
      if (!picked) return;
      dataDirInput.set(picked);
      await saveDataDir(picked);
    } catch (err) {
      dataDirError.set(err instanceof Error ? err.message : String(err));
    }
  };

  const restartHostAndApp = async () => {
    dataDirPending.set(true);
    dataDirError.set("");
    try {
      await HostBridge.stopHost();
      Application.restart();
    } catch (err) {
      dataDirError.set(err instanceof Error ? err.message : String(err));
      dataDirPending.set(false);
    }
  };

  return (
          <View class="gap-4">
            {props.dataDir?.overriddenByEnv && (
              <View class="flex-row items-start gap-2.5 rounded-xl border border-dev-caution/35 bg-dev-caution/10 px-3.5 py-2.5">
                <View class="pt-0.5"><Icon name="alert" size={14} color={token("dev-caution")} /></View>
                <View class="min-w-0 flex-1 gap-0.5">
                  <Text class="text-xs font-medium text-dev-caution">
                    Overridden by DEVCROFT_DATA_DIR
                  </Text>
                  <Text class="text-xs leading-[17px] text-pretty text-dev-caution" style={{ textOverflow: "ellipsis-middle" }}>
                    The running host is currently using {props.dataDir.activeDir}. Any folder you choose below is saved for when that environment variable is unset.
                  </Text>
                </View>
              </View>
            )}

            <View class={cardClass}>
              <View class="gap-1">
                <Text class="text-(length:--text-ui) font-semibold text-dev-foreground">Storage Folder</Text>
                <Text class="text-xs leading-[18px] text-dev-muted">
                  Where Devcroft stores your local SQLite databases, cloned workspace repositories, isolated session checkouts, and host logs. Changing this folder switches storage after restart without moving existing files.
                </Text>
              </View>

              <View class="gap-1.5">
                <View class="flex-row items-center gap-2">
                  <Input
                    accessibilityLabel="Data directory path"
                    value={dataDirInput()}
                    onChange={({ value }) => dataDirInput.set(value)}
                    placeholder={props.dataDir?.defaultDir || "/Users/you/Documents/Devcroft"}
                    autoCorrect={false}
                    autoCapitalize="none"
                    class={`${monoInputClass} min-w-0 flex-1`}
                  />
                  <Button embedded
                    accessibilityLabel="Choose data directory"
                    disabled={dataDirPending()}
                    onPress={() => void browseDataDir()}
                    class={secondaryBtnClass}
                  >
                    <Icon name="folder" size={13} color={token("dev-link")} />
                    <Text class="text-xs font-medium text-dev-foreground">Browse…</Text>
                  </Button>
                </View>
                <Text class="font-mono text-(length:--text-meta) text-dev-caption">
                  Default: {props.dataDir?.defaultDir || "platform default"}
                </Text>
                {props.dataDir?.activeDir ? (
                  <Text class="font-mono text-(length:--text-meta) text-dev-caption">
                    Host log: {props.dataDir.activeDir}/logs/host.log
                  </Text>
                ) : null}
              </View>

              {props.dataDir?.restartRequired && !props.dataDir?.overriddenByEnv && (
                <View class="gap-1 rounded-lg border border-dev-positive/35 bg-dev-positive/10 px-3 py-2.5">
                  <Text class="text-xs font-medium text-dev-positive">Restart required to apply new folder</Text>
                  <Text class="font-mono text-(length:--text-meta) text-dev-positive">
                    Currently running in: {props.dataDir.activeDir}
                  </Text>
                  <Text class="font-mono text-(length:--text-meta) text-dev-foreground">
                    After restart: {props.dataDir.savedDir || props.dataDir.defaultDir}
                  </Text>
                </View>
              )}

              {dataDirError() ? (
                <Text role="alert" class="text-xs text-dev-error">{dataDirError()}</Text>
              ) : null}
              {dataDirMessage() ? (
                <Text class="text-xs text-dev-positive">{dataDirMessage()}</Text>
              ) : null}

              <View class="flex-row flex-wrap items-center gap-2">
                <Button embedded
                  accessibilityLabel="Save data directory"
                  disabled={
                    dataDirPending() ||
                    !dataDirInput().trim() ||
                    dataDirInput().trim() === (props.dataDir?.savedDir || props.dataDir?.activeDir || "")
                  }
                  onPress={() => void saveDataDir(dataDirInput())}
                  class={primaryBtnClass}
                >
                  <Text class="text-xs font-semibold text-dev-on-primary">
                    {dataDirPending() ? "Saving…" : "Save Path"}
                  </Text>
                </Button>
                <Button embedded
                  accessibilityLabel="Reset data directory to default"
                  disabled={dataDirPending() || !props.dataDir?.savedDir}
                  onPress={() => void saveDataDir("")}
                  class={secondaryBtnClass}
                >
                  <Text class="text-xs font-medium text-dev-body">Reset to Default</Text>
                </Button>
                {props.dataDir?.restartRequired && (
                  <Button embedded
                    accessibilityLabel="Restart host and app"
                    disabled={dataDirPending()}
                    onPress={() => void restartHostAndApp()}
                    class="h-8 shrink-0 flex-row items-center justify-center gap-1.5 rounded-lg border border-dev-positive/35 bg-dev-positive/10 px-3 hover:bg-dev-positive/20"
                  >
                    <Icon name="refresh" size={12} color={token("dev-positive")} />
                    <Text class="text-xs font-medium text-dev-positive">Restart Host &amp; App</Text>
                  </Button>
                )}
              </View>
            </View>
          </View>
  );
}
