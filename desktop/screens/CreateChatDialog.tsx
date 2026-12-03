import { View, cleanup, keymap, signal, windowSize } from "nsh";
import { Text, Input } from "./fontScale";
import { Button, Dialog } from "nsh/base";
import {
  ThreadHost,
  type ConversationSnapshotDto,
  type ProfileDto,
  type ProviderInstanceDto,
  type WorkspaceDto,
} from "devcroft-next/native";
import { nextCommandId, workspaceAccentColor, workspaceInitials } from "./hostUtils";
import { CompactModelSelector } from "./WorkspaceModelPicker";
import type { ThreadModelSelection } from "./workspaceModels";
import { Icon, IconButton, WorkspaceBadge, WorkspaceMark } from "./workspaceUI";

export function CreateChatDialog(props: {
  workspace: WorkspaceDto;
  profile: ProfileDto | null;
  instances: ProviderInstanceDto[];
  initialSelection: ThreadModelSelection;
  onClose: () => void;
  onCreated: (conversation: ConversationSnapshotDto, selection: ThreadModelSelection) => void;
}) {
  const title = signal("");
  const selection = signal<ThreadModelSelection>(props.initialSelection);
  const submitting = signal(false);
  const error = signal("");
  let pendingCreateCmd: { key: string; id: string } | undefined;

  const activeRepoCount = () => props.workspace.repos.filter((repo) => !repo.removedAtMs).length;

  const dismiss = () => {
    if (!submitting()) props.onClose();
  };

  const create = async () => {
    if (submitting()) return;
    const trimmedTitle = title().trim() || "Workspace Chat";
    const key = JSON.stringify([props.workspace.summary.workspaceId, trimmedTitle]);
    if (pendingCreateCmd?.key !== key) {
      pendingCreateCmd = { key, id: nextCommandId("new-chat") };
    }

    submitting.set(true);
    error.set("");
    try {
      const created = await ThreadHost.createConversation(
        pendingCreateCmd.id,
        props.workspace.summary.workspaceId,
        "",
        "",
        "",
        "",
        "workspace_chat",
        trimmedTitle,
        "",
      );
      props.onCreated(created, selection());
    } catch (err) {
      error.set(err instanceof Error ? err.message : String(err));
    } finally {
      submitting.set(false);
    }
  };

  cleanup(keymap.bind({
    "mod+enter": () => void create(),
    escape: dismiss,
  }, { when: "always", overFocused: true }));

  return (
    <Dialog
      accessibilityLabel="New Workspace Chat"
      animation="fade"
      backdropClass="bg-[#000000a6]"
      closeOnBackdropPress={false}
      class="absolute inset-0 items-center justify-center"
      onOpenChange={({ open }) => { if (!open) dismiss(); }}
    >
      <View
        class="overflow-hidden rounded-2xl border border-[#2f2f38] bg-[#141418] shadow-2xl"
        style={{ width: Math.min(624, windowSize().width - 24), maxHeight: windowSize().height - 24 }}
      >
        <View class="h-[52px] shrink-0 flex-row items-center gap-2 border-b border-[#26262e] px-4">
          <View class="h-6 w-6 shrink-0 items-center justify-center rounded-lg border border-[#264470] bg-[#121f35]">
            <Icon name="bubble" size={13} color="#7ea9f4" />
          </View>
          <Text class="shrink-0 text-[14px] font-semibold text-[#f1f1f5]">New Workspace Chat</Text>
          <Text class="shrink-0 text-[12px] text-[#5c5c6a]">·</Text>
          <WorkspaceMark
            initials={workspaceInitials(props.workspace.summary.name)}
            color={workspaceAccentColor(props.workspace.summary.workspaceId)}
          />
          <Text class="min-w-0 shrink line-clamp-1 font-mono text-[12px] text-[#9b9ba8]">
            {props.workspace.summary.name}
          </Text>
          {props.profile && <WorkspaceBadge label={props.profile.name} />}
          <View class="flex-1" />
          <IconButton label="Close dialog" icon="close" size={13} disabled={submitting()} onPress={dismiss} />
        </View>

        <View class="gap-3 p-4">
          <View class="gap-1.5">
            <View class="flex-row items-center justify-between gap-2">
              <Text class="text-[12px] font-medium text-[#c4c4d0]">Chat Title</Text>
              <Text class="text-[11px] text-[#7c7c8a]">Editable anytime</Text>
            </View>
            <Input
              accessibilityLabel="Chat Title"
              autoFocus
              readonly={submitting()}
              placeholder="e.g. Trace auth token signing flow"
              submitBehavior="submit"
              onSubmit={() => void create()}
              class="h-10 rounded-xl border border-[#2d2d36] bg-[#0c0c0f] px-3 text-[13px] text-[#ededf2] placeholder:text-[#666674] focus:border-[#6a6a78]"
              value={title()}
              onChange={({ value }) => title.set(value)}
            />
          </View>

          <View class="flex-row items-center gap-1.5">
            <Icon name="lock" size={11} color="#6395e8" />
            <Text class="min-w-0 flex-1 line-clamp-1 text-[11.5px] text-[#7c7c8a]">
              Read-only over {activeRepoCount() > 0 ? `${activeRepoCount()} workspace ${activeRepoCount() === 1 ? "repo" : "repos"}` : "workspace repos"} · promote to Task anytime
            </Text>
          </View>

          {error() ? <Text role="alert" class="text-[12px] text-[#f09a9e]">{error()}</Text> : null}
        </View>

        <View class="h-[54px] shrink-0 flex-row items-center justify-between gap-3 border-t border-[#26262e] bg-[#121216] px-4">
          <CompactModelSelector
            instances={props.instances}
            value={selection()}
            disabled={submitting()}
            onChange={(next) => selection.set(next)}
          />
          <View class="shrink-0 flex-row items-center gap-3">
            <Button
              accessibilityLabel="Cancel"
              disabled={submitting()}
              onPress={dismiss}
              class="h-8 items-center justify-center rounded-lg px-3 hover:bg-[#1e1e26]"
            >
              <Text class="text-[12.5px] font-medium text-[#b8b8c4]">Cancel</Text>
            </Button>
            <Button
              accessibilityLabel="Start Chat"
              disabled={submitting()}
              onPress={() => void create()}
              class="h-9 flex-row items-center justify-center gap-1.5 rounded-lg bg-[#ededf2] px-4 hover:bg-white disabled:opacity-45"
            >
              <Text class="text-[12.5px] font-semibold text-[#141419]">
                {submitting() ? "Starting…" : "Start Chat"}
              </Text>
              <Icon name="send" size={12} color="#16161c" />
            </Button>
          </View>
        </View>
      </View>
    </Dialog>
  );
}
