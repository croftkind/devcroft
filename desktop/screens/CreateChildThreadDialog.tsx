import { Scroll, View, cleanup, computed, keymap, signal, windowSize } from "nsh";
import { Text, Input } from "./fontScale";
import { Button, Dialog } from "nsh/base";
import {
  ThreadHost,
  type ConversationSnapshotDto,
  type ProfileDto,
  type SessionDto,
  type WorkspaceRepoDto,
} from "devcroft-next/native";
import { nextCommandId } from "./hostUtils";
import { WorkspaceModelPicker } from "./WorkspaceModelPicker";
import {
  applyRolePresetToSelection,
  defaultSelectionForInstances,
  effortToWire,
  findRoleBinding,
  reconcileSelectionForInstances,
  type ThreadModelSelection,
} from "./workspaceModels";
import { Icon, IconButton, StatusDot } from "./workspaceUI";
import { activeBlockingShortcutScope, registerShortcutScope } from "./navigation/navigationStore";

export function CreateChildThreadDialog(props: {
  workspaceId: string;
  session: SessionDto;
  workspaceRepos: readonly WorkspaceRepoDto[];
  profile: ProfileDto | null;
  initialSelection?: Partial<ThreadModelSelection>;
  preferAlternateProviderId?: string;
  onClose: () => void;
  onCreated: (snapshot: ConversationSnapshotDto) => void;
}) {
  const instances = computed(() => props.profile?.providerInstances ?? []);
  const agentRoles = computed(() => props.profile?.agentRoles ?? []);
  const pickInitialSelection = (): ThreadModelSelection => {
    const all = instances();
    if (props.preferAlternateProviderId) {
      const alternate = all.find((inst) => inst.providerInstanceId !== props.preferAlternateProviderId);
      if (alternate) {
        return defaultSelectionForInstances(all, {
          providerInstanceId: alternate.providerInstanceId,
        });
      }
    }
    return defaultSelectionForInstances(all, props.initialSelection);
  };

  const title = signal("");
  const prompt = signal("");
  const selectedRepos = signal<string[]>([]);
  const selectedRole = signal("");
  const selection = signal<ThreadModelSelection>(pickInitialSelection());
  const effectiveSelection = computed(() =>
    reconcileSelectionForInstances(instances(), selection()),
  );
  const activeInstance = computed(() =>
    instances().find((inst) => inst.providerInstanceId === effectiveSelection().providerInstanceId)
    ?? instances()[0],
  );
  const selectRolePreset = (roleName: string) => {
    if (selectedRole() === roleName) {
      selectedRole.set("");
      return;
    }
    selectedRole.set(roleName);
    selection.set(
      applyRolePresetToSelection(instances(), effectiveSelection(), roleName, props.initialSelection),
    );
  };
  const submitting = signal(false);
  const error = signal("");
  let pendingDelegateCmd: { key: string; id: string } | undefined;

  const targetRepos = computed(() => props.workspaceRepos.map((repo) => ({
    repoName: repo.repoName,
    locked: !!props.session.repos.find((entry) => entry.workspaceRepoId === repo.workspaceRepoId)?.writeLockAttemptId,
  })));
  const valid = () =>
    !submitting()
    && !!effectiveSelection().providerInstanceId
    && prompt().trim().length > 0;

  const toggleRepo = (repoName: string) => {
    selectedRepos.update((prev) =>
      prev.includes(repoName) ? prev.filter((name) => name !== repoName) : [...prev, repoName],
    );
  };

  const dismiss = () => {
    if (!submitting()) props.onClose();
  };

  const launch = async () => {
    if (!valid()) return;
    const sel = effectiveSelection();
    const trimmedPrompt = prompt().trim();
    const derivedTitle =
      title().trim()
      || (selectedRepos().length > 0
        ? `Child: ${selectedRepos().join(", ")}`
        : trimmedPrompt.slice(0, 48));
    const repos = selectedRepos();

    const delegateKey = JSON.stringify([
      props.workspaceId,
      props.session.summary.sessionId,
      derivedTitle,
      trimmedPrompt,
      sel.providerInstanceId,
      sel.model,
      effortToWire(sel.effort),
      repos,
    ]);
    if (pendingDelegateCmd?.key !== delegateKey) {
      pendingDelegateCmd = { key: delegateKey, id: nextCommandId("delegate-child") };
    }

    submitting.set(true);
    error.set("");
    try {
      const res = await ThreadHost.delegateChild(
        pendingDelegateCmd.id,
        props.workspaceId,
        props.session.summary.sessionId,
        derivedTitle,
        trimmedPrompt,
        sel.providerInstanceId,
        sel.model,
        effortToWire(sel.effort),
        "{}",
        repos,
      );
      pendingDelegateCmd = undefined;
      if (!res.conversation) {
        throw new Error("Host did not return the created child conversation.");
      }
      props.onCreated(res.conversation);
    } catch (err) {
      error.set(err instanceof Error ? err.message : String(err));
    } finally {
      submitting.set(false);
    }
  };

  cleanup(keymap.bind({
    "mod+enter": () => {
      if (activeBlockingShortcutScope()?.id !== "create-child-dialog") return;
      void launch();
    },
    escape: () => {
      if (activeBlockingShortcutScope()?.id !== "create-child-dialog") return;
      dismiss();
    },
  }, { when: "always", overFocused: true }));
  cleanup(registerShortcutScope({
    id: "create-child-dialog",
    shortcuts: () => ({
      left: [{ key: keymap.label("mod+enter"), label: "Create thread" }],
      right: [{ key: "esc", label: "Cancel" }],
    }),
  }));

  return (
    <Dialog
      accessibilityLabel="New Child Thread"
      animation="fade"
      backdropClass="bg-[#000000a6]"
      closeOnBackdropPress={false}
      class="absolute inset-0 items-center justify-center"
      onOpenChange={({ open }) => { if (!open) dismiss(); }}
    >
      <View
        class="overflow-hidden rounded-2xl border border-[#2f2f38] bg-dev-panel shadow-2xl"
        style={{ width: Math.min(624, windowSize().width - 24), maxHeight: windowSize().height - 24 }}
      >
        <View class="h-[52px] shrink-0 flex-row items-center gap-2 border-b border-[#26262e] px-4">
          <View class="h-6 w-6 shrink-0 items-center justify-center rounded-lg border border-[#2b426b] bg-[#142038]">
            <Icon name="chip" size={13} color="#7ea9f4" />
          </View>
          <Text class="shrink-0 text-[14px] font-semibold text-[#f1f1f5]">New Child Thread</Text>
          <Text class="shrink-0 text-[12px] text-[#5c5c6a]">·</Text>
          <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11.5px] text-[#838391]">
            {props.session.summary.title}
          </Text>
          <IconButton label="Close dialog" icon="close" size={13} disabled={submitting()} onPress={dismiss} />
        </View>

        <Scroll class="min-h-0 shrink" contentClass="gap-4 p-4">
          <View class="gap-1.5">
            <Text class="text-[12px] font-medium text-dev-secondary">Thread Title (optional)</Text>
            <Input
              accessibilityLabel="Child thread title"
              autoFocus
              readonly={submitting()}
              placeholder="e.g. api · token bucket middleware"
              class="h-10 rounded-xl border border-dev-field-outline bg-[#0c0c0f] px-3 text-[13px] text-dev-foreground placeholder:text-dev-placeholder focus:border-[#6a6a78]"
              value={title()}
              onChange={({ value }) => title.set(value)}
            />
          </View>

          <View class="gap-1.5">
            <View class="flex-row items-center justify-between gap-2">
              <Text class="text-[12px] font-medium text-dev-secondary">Focused Instruction</Text>
              <Text class="text-[11px] text-[#6f6f7d]">Reports results &amp; blockers back to Main</Text>
            </View>
            <Input
              accessibilityLabel="Child thread prompt"
              multiline
              readonly={submitting()}
              placeholder="Describe the scoped work for this child thread..."
              class="h-[96px] rounded-xl border border-dev-field-outline bg-[#0c0c0f] p-3 text-[13px] leading-[20px] text-dev-foreground placeholder:text-dev-placeholder focus:border-[#6a6a78]"
              value={prompt()}
              onChange={({ value }) => prompt.set(value)}
            />
          </View>

          <View class="gap-2 rounded-xl border border-[#262630] bg-[#0f0f13] p-3">
            <View class="flex-row items-center justify-between gap-2">
              <Text class="text-[12px] font-medium text-dev-secondary">Write-Lock Target Repositories (optional)</Text>
              <Text class="text-[10.5px] text-dev-subtle">
                {selectedRepos().length > 0
                  ? `${selectedRepos().length} locked for writes`
                  : "None selected (read-only or on-demand)"}
              </Text>
            </View>
            <Text class="text-[11px] leading-[16px] text-[#838391]">
              Sibling repositories remain readable. If a selected repository is currently locked by another thread, this child queues automatically until the lock releases.
            </Text>
            <View class="flex-row flex-wrap gap-1.5 pt-0.5">
              {targetRepos().map((repo) => {
                const chosen = () => selectedRepos().includes(repo.repoName);
                const busy = () => repo.locked;
                return (
                  <Button
                    accessibilityLabel={`Target repo: ${repo.repoName}`}
                    selected={chosen()}
                    disabled={submitting()}
                    onPress={() => toggleRepo(repo.repoName)}
                    class="h-7 flex-row items-center gap-1.5 rounded-lg border border-[#2b2b35] bg-[#14141a] px-2.5 hover:bg-[#1c1c24] selected:border-[#3f629c] selected:bg-[#182640]"
                  >
                    <StatusDot color={chosen() ? "#7ea9f4" : busy() ? "#eba736" : "#5e5e6d"} />
                    <Text class={`font-mono text-[11px] ${chosen() ? "font-semibold text-[#e6efff]" : "text-dev-secondary"}`}>
                      {repo.repoName}
                    </Text>
                    {busy() && (
                      <Text class="font-mono text-[9.5px] text-[#e9bd52]">locked</Text>
                    )}
                  </Button>
                );
              })}
            </View>
          </View>

          <View class="gap-2.5 rounded-xl border border-[#262630] bg-[#0f0f13] px-3 py-2.5">
            <View class="flex-row items-center justify-between gap-2">
              <View class="min-w-0 flex-1 gap-0.5">
                <Text class="text-[12px] text-dev-secondary">Provider &amp; Model</Text>
                <Text class="text-[10.5px] text-dev-subtle">Pick any profile provider · switchable mid-thread</Text>
              </View>
              <View class="shrink-0 flex-row items-center gap-1">
                <WorkspaceModelPicker
                  instances={instances()}
                  value={effectiveSelection()}
                  onChange={(next) => {
                    const prevProvider = effectiveSelection().providerInstanceId;
                    const role = selectedRole();
                    if (role && next.providerInstanceId !== prevProvider) {
                      selection.set(
                        applyRolePresetToSelection(instances(), next, role, props.initialSelection),
                      );
                    } else {
                      selectedRole.set("");
                      selection.set(next);
                    }
                  }}
                />
              </View>
            </View>
            {agentRoles().length > 0 && (
              <View class="flex-row flex-wrap items-center gap-1.5 border-t border-dev-hover pt-2">
                <Text class="text-[10.5px] text-dev-subtle">Role preset:</Text>
                {agentRoles().map((role) => {
                  const chosen = () => selectedRole() === role.name;
                  const bound = () => !!findRoleBinding(activeInstance(), role.name);
                  return (
                    <Button
                      accessibilityLabel={`Apply role preset: ${role.name}`}
                      selected={chosen()}
                      disabled={submitting()}
                      onPress={() => selectRolePreset(role.name)}
                      class="h-6 flex-row items-center gap-1 rounded-md border border-[#2b2b35] bg-[#14141a] px-2 hover:bg-[#1c1c24] selected:border-[#3f629c] selected:bg-[#182640]"
                    >
                      <StatusDot color={chosen() ? "#7ea9f4" : bound() ? "#58b78f" : "#5e5e6d"} />
                      <Text class={`font-mono text-[10.5px] ${chosen() ? "font-semibold text-[#e6efff]" : "text-dev-secondary"}`}>
                        {role.name}
                      </Text>
                    </Button>
                  );
                })}
              </View>
            )}
          </View>

          {error() ? <Text role="alert" class="text-[12px] text-dev-error">{error()}</Text> : null}
        </Scroll>

        <View class="h-[54px] shrink-0 flex-row items-center justify-between border-t border-[#26262e] bg-[#121216] px-4">
          <Text class="font-mono text-[11px] text-[#727280]">
            {submitting() ? "Launching child thread…" : "⌘↵ to start child thread"}
          </Text>
          <View class="flex-row items-center gap-3">
            <Button
              accessibilityLabel="Cancel"
              disabled={submitting()}
              onPress={dismiss}
              class="h-8 items-center justify-center rounded-lg px-3 hover:bg-dev-hover"
            >
              <Text class="text-[12.5px] font-medium text-[#b8b8c4]">Cancel</Text>
            </Button>
            <Button
              accessibilityLabel="Create Child Thread"
              disabled={!valid()}
              onPress={() => void launch()}
              class="h-9 flex-row items-center justify-center gap-1.5 rounded-lg bg-dev-foreground px-4 hover:bg-white disabled:opacity-45"
            >
              <Icon name="chip" size={13} color="#16161c" />
              <Text class="text-[12.5px] font-semibold text-dev-on-primary">
                {submitting() ? "Starting…" : "Start Child Thread"}
              </Text>
            </Button>
          </View>
        </View>
      </View>
    </Dialog>
  );
}
