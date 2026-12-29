import { View, computed, signal } from "nsh";
import { WorkspaceHost, type ProfileDto, type WorkspaceDto } from "devcroft/native";
import { Button, Icon, Select, Separator, Surface, Switch } from "../ui";
import { Input, Text } from "./fontScale";
import { autoRollover, toggleAutoRollover } from "./coldWake";
import type { WorkspaceSettingsDraft } from "./workspaceSettingsDrafts";

const field = "min-h-9 rounded-(--radius) corner-squircle border border-input bg-dev-field px-3 text-xs text-foreground focus:border-ring";

export function WorkspaceGeneralSettings(props: {
  workspace: WorkspaceDto;
  draft: WorkspaceSettingsDraft;
  profiles: ProfileDto[];
  onWorkspaceChanged: (ws: WorkspaceDto) => void;
  onProfilesChanged: () => Promise<void>;
  onWorkspaceDeleted: (id: string) => Promise<void>;
}) {
  const id = props.workspace.summary.workspaceId;
  const draft = props.draft.general;
  const saved = computed(() => {
    const { name, profileId, idleCompaction, warmCompactionTokens } = props.workspace.summary;
    return { name, profileId, idleCompaction, warmTokens: String(warmCompactionTokens || 80_000) };
  });
  const form = () => draft() ?? saved();
  const pending = signal(false);
  const message = signal("");
  const error = signal("");
  const deleting = signal(false);

  const edit = (patch: Partial<ReturnType<typeof form>>) => {
    const next = { ...form(), ...patch };
    const base = saved();
    draft.set(next.name === base.name && next.profileId === base.profileId &&
      next.idleCompaction === base.idleCompaction && next.warmTokens === base.warmTokens ? null : next);
    message.set("");
    error.set("");
  };

  const save = async () => {
    const current = form();
    if (pending() || !current.name.trim()) return;
    const warmCompactionTokens = Number(current.warmTokens);
    if (!Number.isInteger(warmCompactionTokens) || warmCompactionTokens < 60_000 || warmCompactionTokens > 2_147_483_647) {
      error.set("Enter a whole number of tokens between 60,000 and 2,147,483,647.");
      return;
    }
    pending.set(true);
    error.set("");
    message.set("");
    try {
      const updated = await WorkspaceHost.update({
        workspaceId: id, name: current.name.trim(), profileId: current.profileId,
        accentColor: props.workspace.summary.accentColor, idleCompaction: current.idleCompaction, warmCompactionTokens,
      });
      props.onWorkspaceChanged(updated);
      if (draft() === current) draft.set(null);
      await props.onProfilesChanged();
      message.set("Workspace settings saved.");
    } catch (err) {
      error.set(err instanceof Error ? err.message : String(err));
    } finally {
      pending.set(false);
    }
  };

  const deleteWorkspace = async () => {
    if (pending()) return;
    pending.set(true);
    error.set("");
    try {
      await WorkspaceHost.delete({ workspaceId: id });
      await props.onWorkspaceDeleted(id);
    } catch (err) {
      error.set(err instanceof Error ? err.message : String(err));
    } finally {
      pending.set(false);
    }
  };

  return (
    <View class="gap-4">
      <Surface>
        <View class="flex-row flex-wrap gap-3">
          <View class="min-w-44 flex-1 gap-1">
            <Text class="text-xs font-medium text-foreground">Workspace name</Text>
            <Input accessibilityLabel="Workspace name" value={form().name}
              onChange={({ value }) => edit({ name: value })} class={field} />
          </View>
          <View class="min-w-44 flex-1 gap-1">
            <Text class="text-xs font-medium text-foreground">Profile</Text>
            <Select accessibilityLabel="Workspace bound profile"
              items={props.profiles.map((p) => ({ value: p.profileId, title: p.name }))}
              value={form().profileId} onChange={({ value }) => { if (value) edit({ profileId: value }); }}
              trigger={(
                <View class={`${field} flex-row items-center gap-2`}>
                  <Text class="min-w-0 flex-1 line-clamp-1 text-xs text-foreground">
                    {props.profiles.find((p) => p.profileId === form().profileId)?.name ?? "Select a profile"}
                  </Text>
                  <Icon name="chevron" size={10} />
                </View>
              )} />
          </View>
        </View>
        <Text class="font-mono text-[11px] text-muted-foreground">ID: {id}</Text>
      </Surface>
      <Text class="text-sm font-semibold text-foreground">Session context</Text>
      <Surface>
        <View class="flex-row items-center gap-3">
          <View class="min-w-0 flex-1 gap-1">
            <Text class="text-xs font-medium text-foreground">Automatic context rollover</Text>
            <Text class="text-xs text-muted-foreground">Start fresh with a handoff on send after an hour idle and 50,000 tokens. Applies immediately.</Text>
          </View>
          <Switch accessibilityLabel="Automatic context rollover" checked={autoRollover(id)} onChange={() => toggleAutoRollover(id)} />
        </View>
        <Separator />
        <View class="flex-row items-center gap-3">
          <View class="min-w-0 flex-1 gap-1">
            <Text class="text-xs font-medium text-foreground">Warm compaction threshold</Text>
            <Text class="text-xs text-muted-foreground">Suggest compaction in the main session thread. Minimum 60,000 tokens.</Text>
          </View>
          <Input accessibilityLabel="Warm compaction token threshold" value={form().warmTokens}
            onChange={({ value }) => edit({ warmTokens: value })} class={`${field} w-24`} />
        </View>
        <Separator />
        <View class="flex-row items-center gap-3">
          <View class="min-w-0 flex-1 gap-1">
            <Text class="text-xs font-medium text-foreground">Compact idle sessions automatically</Text>
            <Text class="text-xs text-muted-foreground">After 3½ minutes idle, compact above the threshold with a minimum of 80,000 tokens. Uses provider quota.</Text>
          </View>
          <Switch accessibilityLabel="Compact idle sessions automatically" checked={form().idleCompaction}
            onChange={() => edit({ idleCompaction: !form().idleCompaction })} />
        </View>
      </Surface>
      {!!error() && <Text role="alert" class="text-xs text-destructive">{error()}</Text>}
      {!!message() && <Text class="text-xs text-success">{message()}</Text>}
      {!!draft() && (
        <View class="flex-row items-center justify-end gap-2">
          <Button accessibilityLabel="Discard workspace changes" disabled={pending()} onPress={() => { draft.set(null); error.set(""); }}>
            <Text class="text-xs text-foreground">Discard</Text>
          </Button>
          <Button accessibilityLabel="Save workspace settings" variant="primary" disabled={pending() || !form().name.trim()} onPress={() => void save()}>
            <Text class="text-xs font-semibold text-primary-foreground">{pending() ? "Saving…" : "Save changes"}</Text>
          </Button>
        </View>
      )}
      <Surface class="border-destructive/40">
        <Text class="text-sm font-semibold text-destructive">Delete workspace</Text>
        <Text class="text-xs text-muted-foreground">Deleting this workspace removes its cloned repositories, session checkouts, and local workspace database.</Text>
        <View class="flex-row flex-wrap gap-2">
          {deleting() ? (
            <>
              <Button accessibilityLabel="Cancel delete workspace" disabled={pending()} onPress={() => deleting.set(false)}>
                <Text class="text-xs text-foreground">Cancel</Text>
              </Button>
              <Button accessibilityLabel="Confirm delete workspace" variant="danger" disabled={pending()} onPress={() => void deleteWorkspace()}>
                <Text class="text-xs text-destructive-foreground">Delete “{props.workspace.summary.name}”</Text>
              </Button>
            </>
          ) : (
            <Button accessibilityLabel="Delete Workspace" variant="outline" disabled={pending()} onPress={() => deleting.set(true)}>
              <Text class="text-xs text-destructive">Delete workspace…</Text>
            </Button>
          )}
        </View>
      </Surface>
    </View>
  );
}
