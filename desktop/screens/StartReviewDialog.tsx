import { Scroll, View, cleanup, computed, keymap, signal, windowSize } from "nsh";
import { Text, Input } from "./fontScale";
import { Button, Dialog } from "nsh/base";
import {
  ThreadHost,
  type ProfileDto,
  type StartReviewResultDto,
  type SessionDto,
} from "devcroft-next/native";
import { nextCommandId, shortSha } from "./hostUtils";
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

const DEFAULT_REVIEW_FOCUS =
  "Review the current session changes for correctness, edge cases, regressions, and test coverage.";

export function StartReviewDialog(props: {
  workspaceId: string;
  session: SessionDto;
  profile: ProfileDto | null;
  initialSelection?: Partial<ThreadModelSelection>;
  initialTargetRepos?: string[];
  onClose: () => void;
  onStarted: (result: StartReviewResultDto) => void;
}) {
  const instances = computed(() => props.profile?.providerInstances ?? []);
  const agentRoles = computed(() => props.profile?.agentRoles ?? []);
  const prompt = signal(DEFAULT_REVIEW_FOCUS);
  const selectedRepos = signal<string[]>(props.initialTargetRepos ? [...props.initialTargetRepos] : []);
  const selectedRole = signal("");
  const selection = signal<ThreadModelSelection>(
    defaultSelectionForInstances(instances(), props.initialSelection),
  );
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
  let pendingCmd: { key: string; id: string } | undefined;

  const readyRepos = computed(() => props.session.repos.filter((repo) => repo.checkoutPhase === "ready"));
  const modifiedRepos = computed(() => readyRepos().filter((repo) => repo.modified));
  const previewRepos = computed(() => {
    const chosen = selectedRepos();
    if (chosen.length > 0) {
      return readyRepos().filter((repo) => chosen.includes(repo.repoName));
    }
    return modifiedRepos().length > 0 ? modifiedRepos() : readyRepos();
  });

  const valid = () => !submitting() && !!effectiveSelection().providerInstanceId;

  const toggleRepo = (repoName: string) => {
    selectedRepos.update((prev) =>
      prev.includes(repoName) ? prev.filter((name) => name !== repoName) : [...prev, repoName],
    );
  };

  const launch = async () => {
    if (!valid()) return;
    const sel = effectiveSelection();
    const reviewPrompt = prompt().trim() || DEFAULT_REVIEW_FOCUS;
    const targetRepos = selectedRepos();
    const key = JSON.stringify([
      props.workspaceId,
      props.session.summary.sessionId,
      reviewPrompt,
      sel.providerInstanceId,
      sel.model,
      effortToWire(sel.effort),
      targetRepos,
    ]);
    if (pendingCmd?.key !== key) {
      pendingCmd = { key, id: nextCommandId("start-review") };
    }

    submitting.set(true);
    error.set("");
    try {
      const result = await ThreadHost.startReview(
        pendingCmd.id,
        props.workspaceId,
        props.session.summary.sessionId,
        reviewPrompt,
        sel.providerInstanceId,
        sel.model,
        effortToWire(sel.effort),
        targetRepos,
      );
      pendingCmd = undefined;
      props.onStarted(result);
    } catch (err) {
      error.set(err instanceof Error ? err.message : String(err));
    } finally {
      submitting.set(false);
    }
  };

  cleanup(keymap.bind({
    "mod+enter": () => {
      if (activeBlockingShortcutScope()?.id !== "start-review-dialog") return;
      void launch();
    },
    escape: () => {
      if (activeBlockingShortcutScope()?.id !== "start-review-dialog") return;
      if (!submitting()) props.onClose();
    },
  }, { when: "always", overFocused: true }));
  cleanup(registerShortcutScope({
    id: "start-review-dialog",
    shortcuts: () => ({
      left: valid() ? [{ key: keymap.label("mod+enter"), label: "Start review" }] : [],
      right: submitting() ? [] : [{ key: "esc", label: "Cancel" }],
    }),
  }));

  return (
    <Dialog
      accessibilityLabel="Start Independent Review"
      animation="fade"
      backdropClass="bg-[#000000a6]"
      closeOnBackdropPress={false}
      class="absolute inset-0 items-center justify-center"
      onOpenChange={({ open }) => { if (!open && !submitting()) props.onClose(); }}
    >
      <View
        class="overflow-hidden rounded-2xl border border-[#2f2f38] bg-dev-panel shadow-2xl"
        style={{ width: Math.min(624, windowSize().width - 24), maxHeight: windowSize().height - 24 }}
      >
        <View class="h-[52px] shrink-0 flex-row items-center gap-2.5 border-b border-[#26262e] px-4">
          <View class="h-6 w-6 shrink-0 items-center justify-center rounded-lg border border-[#423763] bg-[#211c33]">
            <Icon name="shield" size={13} color="#a78bfa" />
          </View>
          <Text class="shrink-0 text-[14px] font-semibold text-[#f1f1f5]">Start Independent Review</Text>
          <Text class="shrink-0 text-[12px] text-[#5c5c6a]">·</Text>
          <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11.5px] text-[#838391]">
            {props.session.summary.title}
          </Text>
          <IconButton label="Close dialog" icon="close" size={13} disabled={submitting()} onPress={props.onClose} />
        </View>

        <Scroll class="min-h-0 shrink" contentClass="gap-4 p-4">
          <View class="gap-2.5 rounded-xl border border-[#3d3458] bg-[#191624] p-3.5">
            <View class="flex-row items-center gap-1.5">
              <Icon name="shield" size={13} color="#a78bfa" />
              <Text class="text-[12px] font-semibold text-[#bca8f7]">
                Fresh Context · Disposable Snapshot (no implementation history)
              </Text>
            </View>
            <Text class="text-[12px] leading-[18px] text-[#9b99ab]">
              Materializes a full-layout disposable snapshot pinned to the latest checkpoints or manual edits without Main/Child chat history, so builds and tests run freely without locking session checkouts.
            </Text>
            <View class="flex-row flex-wrap items-center gap-1.5 pt-0.5">
              {previewRepos().map((repo) => {
                const sha = shortSha(repo.latestCheckpointOid || repo.baseOid) || "HEAD";
                return (
                  <View class="flex-row items-center gap-1 rounded-md border border-[#2a2736] bg-[#100f15] px-2 py-0.5">
                    <Text class="font-mono text-[10.5px] text-[#d2d2de]">{repo.repoName}</Text>
                    <Text class="font-mono text-[10.5px] text-[#7a788b]">@</Text>
                    <Text class="font-mono text-[10.5px] text-[#a78bfa]">{sha}</Text>
                    {repo.writeLockAttemptId ? (
                      <Text class="font-mono text-[9.5px] text-[#e9bd52]">(checkpoint)</Text>
                    ) : null}
                  </View>
                );
              })}
            </View>
          </View>

          {readyRepos().length > 1 && (
            <View class="gap-1.5">
              <View class="flex-row items-center justify-between gap-2">
                <Text class="text-[12px] font-medium text-dev-secondary">Focus Repositories (optional)</Text>
                <Text class="text-[10.5px] text-dev-subtle">
                  {selectedRepos().length > 0
                    ? `${selectedRepos().length} focused (all siblings mounted)`
                    : "Auto-focuses modified repositories"}
                </Text>
              </View>
              <View class="flex-row flex-wrap gap-1.5">
                {readyRepos().map((repo) => {
                  const chosen = () => selectedRepos().includes(repo.repoName);
                  return (
                    <Button
                      accessibilityLabel={`Focus review repo: ${repo.repoName}`}
                      selected={chosen()}
                      disabled={submitting()}
                      onPress={() => toggleRepo(repo.repoName)}
                      class="h-7 flex-row items-center gap-1.5 rounded-lg border border-[#2b2b35] bg-[#14141a] px-2.5 hover:bg-[#1c1c24] selected:border-[#5f4d8c] selected:bg-[#221b36]"
                    >
                      <StatusDot color={chosen() ? "#a78bfa" : repo.modified ? "#58b78f" : "#5e5e6d"} />
                      <Text class={`font-mono text-[11px] ${chosen() ? "font-semibold text-[#e6dcff]" : "text-dev-secondary"}`}>
                        {repo.repoName}
                      </Text>
                      {repo.modified && (
                        <Text class="font-mono text-[9.5px] text-[#58b78f]">+{repo.linesAdded}</Text>
                      )}
                    </Button>
                  );
                })}
              </View>
            </View>
          )}

          <View class="gap-1.5">
            <Text class="text-[12px] font-medium text-dev-secondary">Review Focus</Text>
            <Input
              accessibilityLabel="Review Focus"
              autoFocus
              multiline
              readonly={submitting()}
              class="h-[88px] rounded-xl border border-dev-field-outline bg-[#0c0c0f] p-3 text-[13px] leading-[20px] text-dev-foreground placeholder:text-[#6e6e7c] focus:border-[#7c66c4]"
              placeholder="What should the independent reviewer focus on?"
              value={prompt()}
              onChange={({ value }) => prompt.set(value)}
            />
          </View>

          <View class="gap-2.5 rounded-xl border border-[#262630] bg-[#0f0f13] px-3 py-2.5">
            <View class="flex-row items-center justify-between gap-2">
              <View class="min-w-0 flex-1 gap-0.5">
                <Text class="text-[12px] text-dev-secondary">Reviewer Provider &amp; Model</Text>
                <Text class="text-[10.5px] text-dev-subtle">Independent model / effort for review</Text>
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
                      accessibilityLabel={`Apply review role preset: ${role.name}`}
                      selected={chosen()}
                      disabled={submitting()}
                      onPress={() => selectRolePreset(role.name)}
                      class="h-6 flex-row items-center gap-1 rounded-md border border-[#2b2b35] bg-[#14141a] px-2 hover:bg-[#1c1c24] selected:border-[#5f4d8c] selected:bg-[#221b36]"
                    >
                      <StatusDot color={chosen() ? "#a78bfa" : bound() ? "#58b78f" : "#5e5e6d"} />
                      <Text class={`font-mono text-[10.5px] ${chosen() ? "font-semibold text-[#e6dcff]" : "text-dev-secondary"}`}>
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
            {submitting() ? "Preparing disposable snapshot…" : "⌘↵ to launch review"}
          </Text>
          <View class="flex-row items-center gap-3">
            <Button
              accessibilityLabel="Cancel"
              disabled={submitting()}
              onPress={props.onClose}
              class="h-8 items-center justify-center rounded-lg px-3 hover:bg-dev-hover focus-visible:border-dev-focus"
            >
              <Text class="text-[12.5px] font-medium text-[#b8b8c4]">Cancel</Text>
            </Button>
            <Button
              accessibilityLabel="Start Review"
              disabled={!valid()}
              onPress={() => void launch()}
              class="h-9 flex-row items-center justify-center gap-1.5 rounded-lg bg-dev-foreground px-4 hover:bg-white focus-visible:border-dev-focus disabled:opacity-45"
            >
              <Icon name="shield" size={13} color="#16161c" />
              <Text class="text-[12.5px] font-semibold text-dev-on-primary">
                {submitting() ? "Starting…" : "Start Review"}
              </Text>
            </Button>
          </View>
        </View>
      </View>
    </Dialog>
  );
}
