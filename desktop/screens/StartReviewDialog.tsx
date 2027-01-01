import { token, Scroll, View, cleanup, computed, keymap, signal, windowSize } from "nsh";
import { Text, Input } from "./fontScale";
import { Button, Dialog, DialogSurface } from "../ui";
import { ThreadHost, type ProfileDto, type StartReviewResultDto, type SessionDto } from "devcroft/native";
import { nextCommandId, shortSha } from "./hostUtils";
import { recordModelUse } from "./recentModels";
import { WorkspaceModelPicker } from "./WorkspaceModelPicker";
import {
  defaultSelectionForInstances,
  effortToWire,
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
  const prompt = signal(DEFAULT_REVIEW_FOCUS);
  const selectedRepos = signal<string[]>(props.initialTargetRepos ? [...props.initialTargetRepos] : []);
  const selection = signal<ThreadModelSelection>(
    defaultSelectionForInstances(instances(), props.initialSelection),
  );
  const effectiveSelection = computed(() =>
    reconcileSelectionForInstances(instances(), selection()),
  );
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
      const result = await ThreadHost.startReview({
        commandId: pendingCmd.id,
        workspaceId: props.workspaceId,
        sessionId: props.session.summary.sessionId,
        prompt: reviewPrompt,
        providerInstanceId: sel.providerInstanceId,
        model: sel.model,
        effort: effortToWire(sel.effort),
        targetRepos,
      }
      );
      pendingCmd = undefined;
      recordModelUse(instances().find((inst) => inst.providerInstanceId === sel.providerInstanceId), sel);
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
      backdropClass="bg-dev-scrim"
      closeOnBackdropPress={false}
      class="absolute inset-0 items-center justify-center"
      onOpenChange={({ open }) => { if (!open && !submitting()) props.onClose(); }}
    >
      <DialogSurface
        style={{ width: Math.min(624, windowSize().width - 24), maxHeight: windowSize().height - 24 }}
      >
        <View class="h-[52px] shrink-0 flex-row items-center gap-2.5 border-b border-dev-outline px-4">
          <View class="h-6 w-6 shrink-0 items-center justify-center rounded-lg border border-dev-violet/35 bg-dev-violet/10">
            <Icon name="shield" size={13} color={token("dev-violet")} />
          </View>
          <Text class="shrink-0 text-sm font-semibold text-dev-foreground">Start Independent Review</Text>
          <Text class="shrink-0 text-xs text-dev-subtle">·</Text>
          <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-(length:--text-meta) text-dev-muted">
            {props.session.summary.title}
          </Text>
          <IconButton label="Close dialog" icon="close" iconSize={13} disabled={submitting()} onPress={props.onClose} />
        </View>

        <Scroll class="min-h-0 shrink" contentClass="gap-4 p-4">
          <View class="gap-2.5 rounded-xl border border-dev-violet/35 bg-dev-violet/10 p-3.5">
            <View class="flex-row items-center gap-1.5">
              <Icon name="shield" size={13} color={token("dev-violet")} />
              <Text class="text-xs font-semibold text-dev-violet">
                Fresh Context · Disposable Snapshot (no implementation history)
              </Text>
            </View>
            <Text class="text-xs leading-[18px] text-dev-muted">
              Materializes a full-layout disposable snapshot pinned to the latest checkpoints or manual edits without Main/Child chat history, so builds and tests run freely without locking session checkouts.
            </Text>
            <View class="flex-row flex-wrap items-center gap-1.5 pt-0.5">
              {previewRepos().map((repo) => {
                const sha = shortSha(repo.latestCheckpointOid || repo.baseOid) || "HEAD";
                return (
                  <View class="flex-row items-center gap-1 rounded-md border border-dev-violet/35 bg-dev-panel px-2 py-0.5">
                    <Text class="font-mono text-(length:--text-meta) text-dev-body">{repo.repoName}</Text>
                    <Text class="font-mono text-(length:--text-meta) text-dev-caption">@</Text>
                    <Text class="font-mono text-(length:--text-meta) text-dev-violet">{sha}</Text>
                    {repo.writeLockAttemptId ? (
                      <Text class="font-mono text-(length:--text-meta) text-dev-caution">(checkpoint)</Text>
                    ) : null}
                  </View>
                );
              })}
            </View>
          </View>

          {readyRepos().length > 1 && (
            <View class="gap-1.5">
              <View class="flex-row items-center justify-between gap-2">
                <Text class="text-xs font-medium text-dev-secondary">Focus Repositories (optional)</Text>
                <Text class="text-(length:--text-meta) text-dev-subtle">
                  {selectedRepos().length > 0
                    ? `${selectedRepos().length} focused (all siblings mounted)`
                    : "Auto-focuses modified repositories"}
                </Text>
              </View>
              <View class="flex-row flex-wrap gap-1.5">
                {readyRepos().map((repo) => {
                  const chosen = () => selectedRepos().includes(repo.repoName);
                  return (
                    <Button embedded
                      accessibilityLabel={`Focus review repo: ${repo.repoName}`}
                      selected={chosen()}
                      disabled={submitting()}
                      onPress={() => toggleRepo(repo.repoName)}
                      class="h-7 flex-row items-center gap-1.5 rounded-lg border border-dev-outline bg-dev-panel px-2.5 hover:bg-dev-hover selected:border-dev-violet/35 selected:bg-dev-violet/10"
                    >
                      <StatusDot color={chosen() ? token("dev-violet") : repo.modified ? token("dev-positive") : token("dev-subtle")} />
                      <Text class={`font-mono text-(length:--text-meta) ${chosen() ? "font-semibold text-dev-foreground" : "text-dev-secondary"}`}>
                        {repo.repoName}
                      </Text>
                      {repo.modified && (
                        <Text class="font-mono text-(length:--text-meta) text-dev-positive">+{repo.linesAdded}</Text>
                      )}
                    </Button>
                  );
                })}
              </View>
            </View>
          )}

          <View class="gap-1.5">
            <Text class="text-xs font-medium text-dev-secondary">Review Focus</Text>
            <Input
              accessibilityLabel="Review Focus"
              autoFocus
              multiline
              readonly={submitting()}
              class="h-[88px] rounded-xl border border-dev-field-outline bg-dev-field p-3 text-(length:--text-ui) leading-[20px] text-dev-foreground placeholder:text-dev-caption focus:border-dev-violet/35"
              placeholder="What should the independent reviewer focus on?"
              value={prompt()}
              onChange={({ value }) => prompt.set(value)}
            />
          </View>

          <View class="gap-2.5 rounded-xl border border-dev-outline bg-dev-canvas px-3 py-2.5">
            <View class="flex-row items-center justify-between gap-2">
              <View class="min-w-0 flex-1 gap-0.5">
                <Text class="text-xs text-dev-secondary">Reviewer Provider &amp; Model</Text>
                <Text class="text-(length:--text-meta) text-dev-subtle">Independent model / effort for review</Text>
              </View>
              <View class="shrink-0 flex-row items-center gap-1">
                <WorkspaceModelPicker
                  instances={instances()}
                  value={effectiveSelection()}
                  onChange={(next) => selection.set(next)}
                />
              </View>
            </View>
          </View>

          {error() ? <Text role="alert" class="text-xs text-dev-error">{error()}</Text> : null}
        </Scroll>

        <View class="h-[54px] shrink-0 flex-row items-center justify-between border-t border-dev-divider bg-dev-glass-hover px-4">
          <Text class="font-mono text-(length:--text-meta) text-dev-caption">
            {submitting() ? "Preparing disposable snapshot…" : "⌘↵ to launch review"}
          </Text>
          <View class="flex-row items-center gap-3">
            <Button embedded
              accessibilityLabel="Cancel"
              disabled={submitting()}
              onPress={props.onClose}
              class="h-8 items-center justify-center rounded-lg px-3 hover:bg-dev-hover focus-visible:border-dev-focus"
            >
              <Text class="text-(length:--text-ui) font-medium text-dev-secondary">Cancel</Text>
            </Button>
            <Button embedded
              accessibilityLabel="Start Review"
              disabled={!valid()}
              onPress={() => void launch()}
              class="h-9 flex-row items-center justify-center gap-1.5 rounded-lg bg-dev-foreground px-4 hover:bg-dev-action-hover focus-visible:border-dev-focus disabled:opacity-45"
            >
              <Icon name="shield" size={13} color={token("primary-foreground")} />
              <Text class="text-(length:--text-ui) font-semibold text-dev-on-primary">
                {submitting() ? "Starting…" : "Start Review"}
              </Text>
            </Button>
          </View>
        </View>
      </DialogSurface>
    </Dialog>
  );
}
