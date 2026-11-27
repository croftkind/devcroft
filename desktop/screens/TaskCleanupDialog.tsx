import { Text, View, cleanup, keymap, signal, windowSize } from "nsh";
import { Button, Dialog } from "nsh/base";
import { WorkspaceHost, type CleanupTaskResultDto, type TaskSummaryDto } from "devcroft-next/native";
import { nextCommandId } from "./hostUtils";
import { Icon, IconButton } from "./workspaceUI";

export function TaskCleanupDialog(props: {
  mode: "archive" | "delete";
  workspaceId: string;
  task: TaskSummaryDto;
  onClose: () => void;
  onCompleted: (result: CleanupTaskResultDto) => void;
}) {
  const preview = signal<CleanupTaskResultDto | null>(null);
  const loading = signal(true);
  const confirming = signal(false);
  const cancelling = signal(false);
  const error = signal("");
  let closed = false;

  const isDelete = () => props.mode === "delete";
  const label = () => (isDelete() ? "Delete Task" : "Archive Task");
  const busy = () => confirming() || cancelling();

  const cancelAndClose = async () => {
    if (confirming() || cancelling() || closed) return;
    closed = true;
    cancelling.set(true);
    try {
      await WorkspaceHost.cancelTaskCleanup(props.workspaceId, props.task.taskId);
    } catch {
      // Best-effort cancellation; still close the dialog cleanly.
    } finally {
      cancelling.set(false);
      props.onClose();
    }
  };

  const runPreview = async () => {
    loading.set(true);
    error.set("");
    try {
      const cmd = nextCommandId(`cleanup-preview-${props.mode}`);
      const res = isDelete()
        ? await WorkspaceHost.deleteTask(cmd, props.workspaceId, props.task.taskId, false)
        : await WorkspaceHost.archiveTask(cmd, props.workspaceId, props.task.taskId, false);
      if (closed) {
        // User dismissed while preview RPC was in flight; immediately roll back confirming state.
        if (res.cleanupPhase === "confirming") {
          void WorkspaceHost.cancelTaskCleanup(props.workspaceId, props.task.taskId).catch(() => {});
        }
        return;
      }
      preview.set(res);
    } catch (err) {
      if (!closed) error.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (!closed) loading.set(false);
    }
  };

  void runPreview();

  const confirmCleanup = async () => {
    if (busy()) return;
    confirming.set(true);
    error.set("");
    try {
      const cmd = nextCommandId(`cleanup-confirm-${props.mode}`);
      const res = isDelete()
        ? await WorkspaceHost.deleteTask(cmd, props.workspaceId, props.task.taskId, true)
        : await WorkspaceHost.archiveTask(cmd, props.workspaceId, props.task.taskId, true);
      closed = true;
      props.onCompleted(res);
    } catch (err) {
      error.set(err instanceof Error ? err.message : String(err));
      confirming.set(false);
    }
  };

  cleanup(keymap.bind("escape", () => { if (!busy()) void cancelAndClose(); }, { when: "always", overFocused: true }));

  return (
    <Dialog
      accessibilityLabel={label()}
      animation="fade"
      backdropClass="bg-[#000000a6]"
      closeOnBackdropPress={false}
      class="absolute inset-0 items-center justify-center"
      onOpenChange={({ open }) => { if (!open && !busy()) void cancelAndClose(); }}
    >
      <View
        class="overflow-hidden rounded-2xl border border-[#3a2a2d] bg-[#141418] shadow-2xl"
        style={{ width: Math.min(500, windowSize().width - 24) }}
      >
        <View class="h-[50px] flex-row items-center gap-2 border-b border-[#26262e] px-4">
          <Icon name={isDelete() ? "trash" : "alert"} size={14} color={isDelete() ? "#f07178" : "#f0b649"} />
          <Text class="flex-1 text-[14px] font-semibold text-[#f1f1f5]">{label()}</Text>
          <IconButton label="Close cleanup dialog" icon="close" size={13} disabled={busy()} onPress={() => void cancelAndClose()} />
        </View>

        <View class="gap-3 p-4">
          <Text class="text-[13px] text-[#dcdce4]">
            {isDelete()
              ? `Permanently delete "${props.task.title}" and remove all local task checkouts and conversation history?`
              : `Archive "${props.task.title}"? Local task checkouts will be removed while keeping conversations readable.`}
          </Text>

          {loading() ? (
            <Text class="text-[12px] text-[#8d8d9c]">Checking task checkouts for uncommitted edits or local commits…</Text>
          ) : preview()?.warnings.length ? (
            <View class="gap-1.5 rounded-xl border border-[#6e4c1d] bg-[#241a0d] p-3">
              <Text class="text-[12px] font-semibold text-[#f5cb78]">Local work will be discarded:</Text>
              {preview()!.warnings.map((w) => (
                <Text class="font-mono text-[11px] text-[#e0c188]">
                  • {w.repoName}:
                  {w.hasUncommittedChanges ? " uncommitted changes" : ""}
                  {w.hasUncommittedChanges && w.localOnlyCommitCount > 0 ? " & " : ""}
                  {w.localOnlyCommitCount > 0 ? ` ${w.localOnlyCommitCount} local-only commit(s)` : ""}
                </Text>
              ))}
            </View>
          ) : !error() ? (
            <Text class="text-[12px] text-[#74c99e]">All task checkouts are clean with no local-only commits.</Text>
          ) : null}

          {error() ? <Text role="alert" class="text-[12px] text-[#f09a9e]">{error()}</Text> : null}
        </View>

        <View class="flex-row items-center justify-end gap-2 border-t border-[#26262e] bg-[#121216] px-4 py-3">
          <Button
            accessibilityLabel="Cancel cleanup"
            disabled={busy()}
            onPress={() => void cancelAndClose()}
            class="h-8 items-center justify-center rounded-lg px-3 hover:bg-[#1e1e26]"
          >
            <Text class="text-[12px] font-medium text-[#b8b8c4]">{cancelling() ? "Cancelling…" : "Cancel"}</Text>
          </Button>
          <Button
            accessibilityLabel={`Confirm ${label()}`}
            disabled={loading() || busy() || !!error()}
            onPress={() => void confirmCleanup()}
            class="h-8 items-center justify-center rounded-lg border border-[#6e3136] bg-[#36191d] px-3.5 hover:bg-[#492227] disabled:opacity-45"
          >
            <Text class="text-[12px] font-semibold text-[#ffd0d3]">
              {confirming() ? "Cleaning up…" : `Confirm ${label()}`}
            </Text>
          </Button>
        </View>
      </View>
    </Dialog>
  );
}
