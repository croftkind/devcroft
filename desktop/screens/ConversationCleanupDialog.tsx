import { Scroll, View, cleanup, keymap, signal, windowSize } from "nsh";
import { Text } from "./fontScale";
import { Button, Checkbox, Dialog } from "nsh/base";
import { WorkspaceHost, type CleanupArtifactDto, type CleanupDirtyRepoWarningDto } from "devcroft-next/native";
import { nextCommandId } from "./hostUtils";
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
  const target = props.target;
  const workspaceId = props.workspaceId;
  const archive = target.mode === "archive";
  const label = archive ? "Archive Session" : "Delete Session";
  const description = archive
    ? `Archive “${target.title}”? Local checkouts will be removed and the conversation will stay readable.`
    : `Permanently delete “${target.title}”, its threads, and its local checkouts? Linked tasks and pull requests will be kept.`;

  const preview = signal<CleanupPreview | null>(null);
  const loading = signal(true);
  const confirming = signal(false);
  const cancelling = signal(false);
  const attempted = signal(false);
  const deleteArtifacts = signal(false);
  const error = signal("");
  const commandId = nextCommandId("cleanup-confirm");
  const busy = () => confirming() || cancelling();
  const canConfirm = () => !loading() && !busy() && !!preview();

  const request = async (command: string, confirm: boolean, removeArtifacts: boolean): Promise<CleanupPreview> => {
    return target.mode === "archive"
      ? WorkspaceHost.archiveSession(command, workspaceId, target.id, confirm, removeArtifacts)
      : WorkspaceHost.deleteSession(command, workspaceId, target.id, confirm, removeArtifacts);
  };

  const previewRequest = request(nextCommandId("cleanup-preview"), false, false).then(
    (result) => preview.set(result),
    (err) => {
      const message = (err instanceof Error ? err.message : String(err)).trim();
      error.set(message || "Couldn’t check the session’s local work.");
    },
  ).finally(() => loading.set(false));

  const cancelAndClose = async () => {
    if (busy()) return;
    cancelling.set(true);
    // The cleanup preview can change the session phase.
    await previewRequest;
    try {
      await WorkspaceHost.cancelSessionCleanup(workspaceId, target.id);
    } catch (err) {
      if (attempted()) {
        error.set(err instanceof Error ? err.message : String(err));
        cancelling.set(false);
        return;
      }
    }
    props.onClose();
  };

  const confirmCleanup = async () => {
    if (!canConfirm()) return;
    attempted.set(true);
    confirming.set(true);
    error.set("");
    try {
      await request(commandId, true, !!preview() && deleteArtifacts());
      props.onCompleted();
    } catch (err) {
      const message = (err instanceof Error ? err.message : String(err)).trim();
      error.set(message || `Couldn’t ${archive ? "archive" : "delete"} this session. Try again.`);
      confirming.set(false);
    }
  };

  const uncommittedCount = () => preview()?.warnings.reduce((sum, repo) => sum + repo.uncommittedFileCount, 0) ?? 0;
  const localCommitCount = () => preview()?.warnings.reduce((sum, repo) => sum + repo.localOnlyCommitCount, 0) ?? 0;
  const artifacts = () => preview()?.artifacts ?? [];
  const confirmLabel = archive ? "Confirm Archive Session" : "Delete Permanently";
  cleanup(keymap.bind({
    "mod+enter": () => { void confirmCleanup(); },
    escape: () => { void cancelAndClose(); },
  }, { when: "always", overFocused: true }));
  cleanup(registerShortcutScope({
    id: "conversation-cleanup-dialog",
    shortcuts: () => ({
      left: preview() && !confirming() && !loading()
        ? [{ key: keymap.label("mod+enter"), label: archive ? "Archive" : "Delete" }]
        : [],
      right: [{ key: "esc", label: "Cancel" }],
    }),
  }));

  return (
    <Dialog
      accessibilityLabel={label}
      animation="fade"
      backdropClass="bg-[#000000ba]"
      closeOnBackdropPress={false}
      class="absolute inset-0 items-center justify-center"
      onOpenChange={({ open }) => { if (!open) void cancelAndClose(); }}
    >
      <View
        class="overflow-hidden rounded-2xl border border-[#37373e] bg-dev-panel shadow-2xl"
        style={{ width: Math.min(478, windowSize().width - 24), maxHeight: windowSize().height - 32 }}
      >
        <View class="h-[44px] shrink-0 flex-row items-center gap-2 border-b border-[#26262b] bg-[#111115] px-4">
          <Icon name={archive ? "archive" : "trash"} size={15} color={archive ? "#a0a0ac" : "#ee526a"} />
          <Text class="flex-1 text-[14px] font-semibold text-[#f1f1f5]">{label}</Text>
          <IconButton label="Close cleanup dialog" icon="close" size={13} disabled={busy()} onPress={() => void cancelAndClose()} />
        </View>

        <Scroll class="min-h-0 shrink">
          <View class="gap-3 p-4">
            <Text class="text-[13px] leading-[20px] text-[#d3d3dd]">{description}</Text>

            {loading() ? (
              <Text class="text-[12px] text-[#9494a2]">
                Checking session checkouts for uncommitted files and local commits…
              </Text>
            ) : preview()?.warnings.length ? (
              <View class="flex-row items-start gap-2 rounded-xl border border-[#694b24] bg-[#2b2117] p-3">
                <Icon name="alert" size={15} color="#f1aa43" />
                <View class="min-w-0 flex-1 gap-1">
                  <Text class="text-[12px] font-semibold text-[#f1aa43]">
                    {archive ? "Local work will be discarded:" : "Unpushed work detected in session checkouts"}
                  </Text>
                  <Text class="font-mono text-[11px] text-[#efae57]">
                    {`${uncommittedCount()} uncommitted ${uncommittedCount() === 1 ? "file" : "files"} · ${localCommitCount()} local ${localCommitCount() === 1 ? "commit" : "commits"}`}
                  </Text>
                  <Text class="text-[11px] text-[#dbb37f]">
                    {preview()?.warnings.map((repo) => repo.repoName).join(", ")}
                  </Text>
                </View>
              </View>
            ) : preview() && (
              <Text class="text-[12px] text-[#8baa9b]">All session checkouts are clean with no local-only commits.</Text>
            )}

            {artifacts().length > 0 && (
              <View class="gap-1.5">
                <Text class="text-[11px] font-medium uppercase text-[#90909e]">Also clean up</Text>
                <Checkbox
                  accessibilityLabel="Delete generated artifacts"
                  checked={deleteArtifacts()}
                  disabled={attempted() || busy()}
                  onChange={({ checked }) => deleteArtifacts.set(checked)}
                  class="flex-row items-start gap-2.5 rounded-xl border border-[#242429] bg-[#0e0e12] p-2.5 hover:bg-[#19191e]"
                  indicatorClass="mt-0.5 h-[14px] w-[14px] items-center justify-center rounded border border-[#494951] bg-[#16161a] checked:border-[#d95b70] checked:bg-[#ad3349]"
                  indicator={deleteArtifacts() ? <Icon name="check" color="#ffffff" size={11} /> : undefined}
                >
                  <View class="min-w-0 flex-1 gap-1">
                    <View class="flex-row items-center justify-between gap-3">
                      <Text class="text-[13px] font-medium text-[#e4e4ea]">Delete generated artifacts</Text>
                      <Text class="font-mono text-[11px] text-[#9393a1]">{artifacts().length}</Text>
                    </View>
                    <Text class="line-clamp-2 text-[11px] text-[#9696a3]">{artifacts().map((artifact) => artifact.title).join(", ")}</Text>
                  </View>
                </Checkbox>
              </View>
            )}

            {!archive && (
              <Text class="text-[11px] text-[#a3a3b0]">Local branches inside the isolated checkouts will be removed with them.</Text>
            )}
            {error() && <Text role="alert" class="text-[12px] text-dev-error">{error()}</Text>}
          </View>
        </Scroll>

        <View class="shrink-0 flex-row items-center justify-end gap-2 border-t border-[#26262b] bg-[#111115] px-4 py-2.5">
          <Button
            accessibilityLabel="Cancel cleanup"
            disabled={busy()}
            onPress={() => void cancelAndClose()}
            class="h-8 items-center justify-center rounded-lg px-3 hover:bg-dev-hover"
          >
            <Text class="text-[12px] font-medium text-[#a9a9b9]">{cancelling() ? "Cancelling…" : "Cancel"}</Text>
          </Button>
          <Button
            accessibilityLabel={confirmLabel}
            disabled={!canConfirm()}
            onPress={() => void confirmCleanup()}
            class={`h-8 items-center justify-center rounded-lg px-3.5 disabled:opacity-45 ${archive ? "bg-[#38383f] hover:bg-[#464650]" : "bg-[#dd4961] hover:bg-[#ed5c73]"}`}
          >
            <Text class="text-[12px] font-semibold text-white">
              {confirming() ? (archive ? "Archiving…" : "Deleting…") : confirmLabel}
            </Text>
          </Button>
        </View>
      </View>
    </Dialog>
  );
}
