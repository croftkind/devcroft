import { Scroll, Text, View, cleanup, computed, keymap, signal, windowSize } from "nsh";
import { Button, Dialog, Input } from "nsh/base";
import {
  ThreadHost,
  WorkspaceHost,
  type ProfileDto,
  type RepoBasePinInputDto,
  type TaskDto,
  type WorkspaceDto,
} from "devcroft-next/native";
import { nextCommandId, workspaceAccentColor, workspaceInitials } from "./hostUtils";
import { WorkspaceModelPicker } from "./WorkspaceModelPicker";
import {
  defaultSelectionForInstances,
  effortToWire,
  reconcileSelectionForInstances,
  type ThreadModelSelection,
} from "./workspaceModels";
import { Icon, IconButton, WorkspaceBadge, WorkspaceMark } from "./workspaceUI";

export function CreateTaskDialog(props: {
  workspace: WorkspaceDto;
  profile: ProfileDto | null;
  sourceChatId?: string;
  sourceAttemptId?: string;
  initialPrompt?: string;
  initialSelection?: Partial<ThreadModelSelection>;
  onClose: () => void;
  onCreated: (task: TaskDto) => void;
}) {
  const instances = computed(() => props.profile?.providerInstances ?? []);
  const title = signal("");
  const prompt = signal(props.initialPrompt ?? "");
  const selection = signal<ThreadModelSelection>(
    defaultSelectionForInstances(instances(), props.initialSelection),
  );
  const effectiveSelection = computed(() =>
    reconcileSelectionForInstances(instances(), selection()),
  );
  const showBasePins = signal(false);
  const basePins = signal<Record<string, string>>({});
  const submitting = signal(false);
  const error = signal("");
  const createdTask = signal<TaskDto | null>(null);
  let pendingCreateCmd: { key: string; id: string } | undefined;
  let pendingEnqueueCmd: { key: string; id: string } | undefined;

  const activeRepos = computed(() => props.workspace.repos.filter((repo) => !repo.removedAtMs));
  const valid = () => !submitting() && title().trim().length > 0;

  const dismiss = () => {
    if (submitting()) return;
    const created = createdTask();
    if (created) {
      props.onCreated(created);
    } else {
      props.onClose();
    }
  };

  const create = async () => {
    if (!valid()) return;
    const trimmedTitle = title().trim();
    const trimmedPrompt = prompt().trim();
    const pins: RepoBasePinInputDto[] = Object.entries(basePins())
      .map(([workspaceRepoId, baseRef]) => ({ workspaceRepoId, baseRef: baseRef.trim() }))
      .filter((pin) => pin.baseRef.length > 0);

    const willEnqueue = trimmedPrompt.length > 0 && !!effectiveSelection().providerInstanceId;
    const seedPrompt = willEnqueue ? "" : trimmedPrompt;
    const key = JSON.stringify([
      props.workspace.summary.workspaceId,
      trimmedTitle,
      props.sourceChatId ?? "",
      props.sourceAttemptId ?? "",
      pins,
      seedPrompt,
    ]);
    if (pendingCreateCmd?.key !== key) {
      pendingCreateCmd = { key, id: nextCommandId("create-task") };
    }

    submitting.set(true);
    error.set("");
    try {
      let created = createdTask();
      if (!created) {
        created = await WorkspaceHost.createTask(
          pendingCreateCmd.id,
          props.workspace.summary.workspaceId,
          trimmedTitle,
          props.sourceChatId ?? "",
          props.sourceAttemptId ?? "",
          pins,
          [],
          seedPrompt,
        );
        createdTask.set(created);
        pendingCreateCmd = undefined;
      }

      if (willEnqueue && created.mainConversationId) {
        const sel = effectiveSelection();
        const enqueueKey = JSON.stringify([
          created.mainConversationId,
          sel.providerInstanceId,
          sel.model,
          effortToWire(sel.effort),
          trimmedPrompt,
        ]);
        if (pendingEnqueueCmd?.key !== enqueueKey) {
          pendingEnqueueCmd = { key: enqueueKey, id: nextCommandId("enqueue") };
        }
        await ThreadHost.enqueueWork(
          pendingEnqueueCmd.id,
          props.workspace.summary.workspaceId,
          "",
          created.mainConversationId,
          sel.providerInstanceId,
          sel.model,
          effortToWire(sel.effort),
          "{}",
          trimmedPrompt,
          [],
          "[]",
          0,
        );
        pendingEnqueueCmd = undefined;
      }
      props.onCreated(created);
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
      accessibilityLabel="New Task"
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
          <View class="h-6 w-6 shrink-0 items-center justify-center rounded-lg border border-[#225742] bg-[#112a20]">
            <Icon name="checkCircle" size={13} color="#44c797" />
          </View>
          <Text class="shrink-0 text-[14px] font-semibold text-[#f1f1f5]">New Task</Text>
          <Text class="shrink-0 text-[12px] text-[#5c5c6a]">·</Text>
          <WorkspaceMark
            initials={workspaceInitials(props.workspace.summary.name)}
            color={workspaceAccentColor(props.workspace.summary.workspaceId)}
          />
          <Text class="min-w-0 shrink line-clamp-1 font-mono text-[12px] text-[#9b9ba8]">
            {props.workspace.summary.name}
          </Text>
          {props.profile && <WorkspaceBadge label={props.profile.name} />}
          {props.sourceChatId ? (
            <Text class="shrink-0 rounded border border-[#2b3c61] bg-[#141e33] px-1.5 py-0.5 font-mono text-[10px] text-[#8ab4fb]">
              from chat
            </Text>
          ) : null}
          <View class="flex-1" />
          <IconButton label="Close dialog" icon="close" size={13} disabled={submitting()} onPress={dismiss} />
        </View>

        <Scroll class="min-h-0 shrink" contentClass="gap-4 p-4">
          <View class="gap-1.5">
            <Text class="text-[12px] font-medium text-[#c4c4d0]">Task Title</Text>
            <Input
              accessibilityLabel="Task Name"
              autoFocus
              readonly={submitting()}
              placeholder="e.g. Add rate limiting to ephemeral token endpoint"
              class="h-10 rounded-xl border border-[#2d2d36] bg-[#0c0c0f] px-3 text-[13px] text-[#ededf2] placeholder:text-[#666674] focus:border-[#6a6a78]"
              value={title()}
              onChange={({ value }) => title.set(value)}
            />
          </View>

          <View class="gap-1.5">
            <View class="flex-row items-center justify-between gap-2">
              <Text class="text-[12px] font-medium text-[#c4c4d0]">Initial Prompt (optional)</Text>
              <Text class="text-[11px] text-[#6f6f7d]">Starts the Main thread immediately</Text>
            </View>
            <Input
              accessibilityLabel="Initial Prompt"
              multiline
              readonly={submitting()}
              placeholder="Describe expected behavior, affected repositories, edge cases, or acceptance criteria..."
              class="h-[112px] rounded-xl border border-[#2d2d36] bg-[#0c0c0f] p-3 text-[13px] leading-[20px] text-[#ededf2] placeholder:text-[#666674] focus:border-[#6a6a78]"
              value={prompt()}
              onChange={({ value }) => prompt.set(value)}
            />
            <View class="flex-row items-center gap-1.5 pt-0.5">
              <Icon name="folder" size={11} color="#6f6f7d" />
              <Text class="text-[11px] text-[#7c7c8a]">Isolated task checkouts:</Text>
              <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#b4b4c2]">
                {activeRepos().map((r) => r.repoName).join(", ") || "None"}
              </Text>
            </View>
          </View>

          <View class="flex-row items-center justify-between gap-2 rounded-xl border border-[#262630] bg-[#0f0f13] px-3 py-2">
            <Text class="text-[12px] text-[#9b9ba9]">Main Thread Provider &amp; Model</Text>
            <View class="flex-row items-center gap-1">
              <WorkspaceModelPicker
                instances={instances()}
                value={effectiveSelection()}
                onChange={(next) => selection.set(next)}
              />
            </View>
          </View>

          <View class="gap-2 rounded-xl border border-[#24242c] bg-[#0f0f13] p-3">
            <Button
              accessibilityLabel="Toggle base ref overrides"
              onPress={() => showBasePins.update((v) => !v)}
              class="flex-row items-center justify-between"
            >
              <View class="flex-row items-center gap-1.5">
                <Icon name={showBasePins() ? "chevron" : "right"} size={11} color="#858594" />
                <Text class="text-[11.5px] font-medium text-[#b8b8c4]">Optional Base Ref Pins</Text>
              </View>
              <Text class="text-[10.5px] text-[#6f6f7d]">
                {props.sourceChatId ? "Defaults to discussed commits" : "Defaults to origin/default branch"}
              </Text>
            </Button>
            {showBasePins() && (
              <View class="gap-2 pt-1">
                {activeRepos().map((repo) => (
                  <View class="flex-row items-center gap-2">
                    <Text class="w-[140px] shrink-0 line-clamp-1 font-mono text-[11px] text-[#c8c8d4]">
                      {repo.repoName}
                    </Text>
                    <Input
                      accessibilityLabel={`Base ref for ${repo.repoName}`}
                      readonly={submitting()}
                      placeholder={`default (${repo.defaultBranch || "HEAD"})`}
                      autoCorrect={false}
                      autoCapitalize="none"
                      value={basePins()[repo.workspaceRepoId] ?? ""}
                      onChange={({ value }) => basePins.update((prev) => ({ ...prev, [repo.workspaceRepoId]: value }))}
                      class="h-8 min-w-0 flex-1 rounded-lg border border-[#2c2c35] bg-[#0b0b0e] px-2.5 font-mono text-[11.5px] text-[#ededf2] placeholder:text-[#5c5c6a]"
                    />
                  </View>
                ))}
              </View>
            )}
          </View>

          {error() ? <Text role="alert" class="text-[12px] text-[#f09a9e]">{error()}</Text> : null}
        </Scroll>

        <View class="h-[54px] shrink-0 flex-row items-center justify-between border-t border-[#26262e] bg-[#121216] px-4">
          <Text class="font-mono text-[11px] text-[#727280]">
            {submitting() ? "Materializing isolated checkouts…" : "⌘↵ to create task"}
          </Text>
          <View class="flex-row items-center gap-3">
            <Button
              accessibilityLabel="Cancel"
              disabled={submitting()}
              onPress={dismiss}
              class="h-8 items-center justify-center rounded-lg px-3 hover:bg-[#1e1e26]"
            >
              <Text class="text-[12.5px] font-medium text-[#b8b8c4]">
                {createdTask() ? "Open Task" : "Cancel"}
              </Text>
            </Button>
            <Button
              accessibilityLabel="Create Task"
              disabled={!valid()}
              onPress={() => void create()}
              class="h-9 flex-row items-center justify-center gap-1.5 rounded-lg bg-[#ededf2] px-4 hover:bg-white disabled:opacity-45"
            >
              <Icon name="check" size={13} color="#16161c" />
              <Text class="text-[12.5px] font-semibold text-[#141419]">
                {submitting()
                  ? createdTask() ? "Starting Thread…" : "Creating…"
                  : createdTask() ? "Retry Initial Prompt" : "Create Task"}
              </Text>
            </Button>
          </View>
        </View>
      </View>
    </Dialog>
  );
}
