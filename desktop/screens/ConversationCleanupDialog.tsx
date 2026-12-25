import { Scroll, View, cleanup, keymap, resource, signal, windowSize } from "nsh";
import { Text } from "./fontScale";
import { Button, Checkbox, Dialog } from "nsh/base";
import { WorkspaceHost, type CleanupArtifactDto, type CleanupDirtyRepoWarningDto } from "devcroft-next/native";
import { Icon, IconButton } from "./workspaceUI";
import { registerShortcutScope } from "./navigation/navigationStore";

export type CleanupTarget = { mode: "archive" | "delete"; id: string; title: string };

type CleanupPreview = {
  warnings: CleanupDirtyRepoWarningDto[];
  artifacts: CleanupArtifactDto[];
};

export function ConversationCleanupDialog(props: {
  target: CleanupTarget;
  workspaceId: string;
  onClose: () => void;
  onCompleted: () => void;
}) {
  const archive = () => props.target.mode === "archive";
  const label = () => (archive() ? "Archive Session" : "Delete Session");
  const description = () =>
    archive()
      ? `Archive “${props.target.title}”? Local checkouts will be removed and the conversation will stay readable.`
      : `Permanently delete “${props.target.title}”, its threads, and its local checkouts? Linked tasks and pull requests will be kept.`;

  const confirming = signal(false);
  const deleteArtifacts = signal(false);
  const actionError = signal("");
  const previewResource = resource(
    () => ({ workspaceId: props.workspaceId, sessionId: props.target.id }),
    ({ workspaceId, sessionId }): Promise<CleanupPreview> =>
      WorkspaceHost.inspectSessionCleanup({ workspaceId, sessionId }),
  );
  const preview = () => previewResource() ?? null;
  const loading = () => previewResource.loading();
  const error = () => {
    if (actionError()) return actionError();
    const err = previewResource.error();
    if (!err) return "";
    const message = (err instanceof Error ? err.message : String(err)).trim();
    return message || "Couldn’t check the session’s local work.";
  };
  const busy = confirming;
  const canConfirm = () => !loading() && !busy() && !!preview();

  const cancelAndClose = () => { if (!busy()) props.onClose(); };

  const confirmCleanup = async () => {
    if (!canConfirm()) return;
    confirming.set(true);
    actionError.set("");
    const isArchive = archive();
    const workspaceId = props.workspaceId;
    const sessionId = props.target.id;
    try {
      if (isArchive) await WorkspaceHost.archiveSession({ workspaceId, sessionId, deleteArtifacts: deleteArtifacts() });
      else await WorkspaceHost.deleteSession({ workspaceId, sessionId, deleteArtifacts: deleteArtifacts() });
      props.onCompleted();
    } catch (err) {
      const message = (err instanceof Error ? err.message : String(err)).trim();
      actionError.set(message || `Couldn’t ${isArchive ? "archive" : "delete"} this session. Try again.`);
      confirming.set(false);
    }
  };

  const uncommittedCount = () => preview()?.warnings.reduce((sum, repo) => sum + repo.uncommittedFileCount, 0) ?? 0;
  const localCommitCount = () => preview()?.warnings.reduce((sum, repo) => sum + repo.localOnlyCommitCount, 0) ?? 0;
  const artifacts = () => preview()?.artifacts ?? [];
  const confirmLabel = () => (archive() ? "Confirm Archive Session" : "Delete Permanently");
  cleanup(keymap.bind({
    "mod+enter": () => { void confirmCleanup(); },
    escape: () => { void cancelAndClose(); },
  }, { when: "always", overFocused: true }));
  cleanup(registerShortcutScope({
    id: "conversation-cleanup-dialog",
    shortcuts: () => ({
      left: preview() && !confirming() && !loading()
        ? [{ key: keymap.label("mod+enter"), label: archive() ? "Archive" : "Delete" }]
        : [],
      right: [{ key: "esc", label: "Cancel" }],
    }),
  }));

  return (
    <Dialog
      accessibilityLabel={label()}
      animation="fade"
      backdropClass="bg-[#000000ba]"
      closeOnBackdropPress={false}
      class="absolute inset-0 items-center justify-center"
      onOpenChange={({ open }) => { if (!open) void cancelAndClose(); }}
    >
      <View
        class="overflow-hidden rounded-2xl corner-squircle border border-border bg-card shadow-2xl"
        style={{ width: Math.min(478, windowSize().width - 24), maxHeight: windowSize().height - 32 }}
      >
        <View class="min-h-[44px] shrink-0 flex-row items-center gap-2 border-b border-border bg-muted px-4 py-2">
          <Icon name={archive() ? "archive" : "trash"} size={15} color={archive() ? "#a0a0ac" : "#ee526a"} />
          <Text class="flex-1 text-sm font-semibold text-foreground">{label()}</Text>
          <IconButton label="Close cleanup dialog" icon="close" size={13} disabled={busy()} onPress={() => void cancelAndClose()} />
        </View>

        <Scroll class="min-h-0 shrink">
          <View class="gap-3 p-4">
            <Text class="text-[13px] leading-[20px] text-pretty text-secondary-foreground">{description()}</Text>

            {loading() ? (
              <Text class="text-xs text-muted-foreground">
                Checking session checkouts for uncommitted files and local commits…
              </Text>
            ) : preview()?.warnings.length ? (
              <View class="flex-row items-start gap-2 rounded-xl corner-squircle border border-warning/40 bg-warning/10 p-3">
                <Icon name="alert" size={15} color="#f1aa43" />
                <View class="min-w-0 flex-1 gap-1">
                  <Text class="text-xs font-semibold text-warning">
                    {archive() ? "Local work will be discarded:" : "Unpushed work detected in session checkouts"}
                  </Text>
                  <Text class="font-mono text-[11px] tabular-nums text-warning">
                    {`${uncommittedCount()} uncommitted ${uncommittedCount() === 1 ? "file" : "files"} · ${localCommitCount()} local ${localCommitCount() === 1 ? "commit" : "commits"}`}
                  </Text>
                  <Text class="text-[11px] text-muted-foreground">
                    {preview()?.warnings.map((repo) => repo.repoName).join(", ")}
                  </Text>
                </View>
              </View>
            ) : preview() && (
              <Text class="text-xs text-success">All session checkouts are clean with no local-only commits.</Text>
            )}

            {artifacts().length > 0 && (
              <View class="gap-1.5">
                <Text class="text-[11px] font-medium uppercase text-muted-foreground">Also clean up</Text>
                <Checkbox
                  accessibilityLabel="Delete generated artifacts"
                  checked={deleteArtifacts()}
                  disabled={busy()}
                  onChange={({ checked }) => deleteArtifacts.set(checked)}
                  class="flex-row items-start gap-2.5 rounded-xl corner-squircle border border-border bg-dev-field p-2.5 hover:bg-accent"
                  indicatorClass="mt-0.5 h-[14px] w-[14px] items-center justify-center rounded border border-input bg-card checked:border-destructive checked:bg-destructive"
                  indicator={deleteArtifacts() ? <Icon name="check" color="#ffffff" size={11} /> : undefined}
                >
                  <View class="min-w-0 flex-1 gap-1">
                    <View class="flex-row items-center justify-between gap-3">
                      <Text class="text-[13px] font-medium text-foreground">Delete generated artifacts</Text>
                      <Text class="font-mono text-[11px] tabular-nums text-muted-foreground">{artifacts().length}</Text>
                    </View>
                    <Text class="line-clamp-2 text-[11px] text-muted-foreground">{artifacts().map((artifact) => artifact.title).join(", ")}</Text>
                  </View>
                </Checkbox>
              </View>
            )}

            {!archive() && (
              <Text class="text-[11px] text-muted-foreground">Local branches inside the isolated checkouts will be removed with them.</Text>
            )}
            {error() && <Text role="alert" class="text-xs text-destructive">{error()}</Text>}
          </View>
        </Scroll>

        <View class="shrink-0 flex-row items-center justify-end gap-2 border-t border-border bg-muted px-4 py-2.5">
          <Button
            accessibilityLabel="Cancel cleanup"
            disabled={busy()}
            onPress={() => void cancelAndClose()}
            class="min-h-8 items-center justify-center rounded-(--radius) corner-squircle px-3 hover:bg-accent disabled:opacity-45"
          >
            <Text class="text-xs font-medium text-muted-foreground">Cancel</Text>
          </Button>
          <Button
            accessibilityLabel={confirmLabel()}
            disabled={!canConfirm()}
            onPress={() => void confirmCleanup()}
            class={`min-h-8 items-center justify-center rounded-(--radius) corner-squircle px-3.5 disabled:opacity-45 ${archive() ? "bg-secondary hover:bg-accent" : "bg-destructive hover:bg-destructive/90"}`}
          >
            <Text class={`text-xs font-semibold ${archive() ? "text-secondary-foreground" : "text-destructive-foreground"}`}>
              {confirming() ? (archive() ? "Archiving…" : "Deleting…") : confirmLabel()}
            </Text>
          </Button>
        </View>
      </View>
    </Dialog>
  );
}
