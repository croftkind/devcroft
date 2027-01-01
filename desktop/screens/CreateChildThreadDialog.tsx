import { ChildBrief } from "./ChildBrief";
import { token, Scroll, View, cleanup, computed, keymap, signal, windowSize } from "nsh";
import { Text, Input } from "./fontScale";
import { Button, Dialog, DialogSurface } from "../ui";
import {
  ThreadHost,
  type ConversationSnapshotDto,
  type ProfileDto,
  type SessionDto,
  type WorkspaceRepoDto,
} from "devcroft/native";
import { nextCommandId } from "./hostUtils";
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

export function CreateChildThreadDialog(props: {
  workspaceId: string;
  session: SessionDto;
  workspaceRepos: readonly WorkspaceRepoDto[];
  profile: ProfileDto | null;
  initialTitle?: string;
  initialPrompt?: string;
  initialSelection?: Partial<ThreadModelSelection>;
  preferAlternateProviderId?: string;
  onClose: () => void;
  onCreated: (snapshot: ConversationSnapshotDto) => void;
}) {
  const instances = computed(() => props.profile?.providerInstances ?? []);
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

  const title = signal(props.initialTitle ?? "");
  const prompt = signal(props.initialPrompt ?? "");
  const brief=signal<import("devcroft/native").BriefSourceDto[]>([]);
  const selectedRepos = signal<string[]>([]);
  const selection = signal<ThreadModelSelection>(pickInitialSelection());
  const effectiveSelection = computed(() =>
    reconcileSelectionForInstances(instances(), selection()),
  );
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
      repos, brief().map(s => s.sourceId),
    ]);
    if (pendingDelegateCmd?.key !== delegateKey) {
      pendingDelegateCmd = { key: delegateKey, id: nextCommandId("delegate-child") };
    }

    submitting.set(true);
    error.set("");
    try {
      const res = await ThreadHost.delegateChild({
        commandId: pendingDelegateCmd.id,
        workspaceId: props.workspaceId,
        sessionId: props.session.summary.sessionId,
        title: derivedTitle,
        prompt: trimmedPrompt,
        providerInstanceId: sel.providerInstanceId,
        model: sel.model,
        effort: effortToWire(sel.effort),
        optionsJson: "{}",
        targetRepos: repos, briefSourceIds: brief().map(s => s.sourceId),
      }
      );
      pendingDelegateCmd = undefined;
      if (!res.conversation) {
        throw new Error("Host did not return the created child conversation.");
      }
      recordModelUse(instances().find((inst) => inst.providerInstanceId === sel.providerInstanceId), sel);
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
      backdropClass="bg-dev-scrim"
      closeOnBackdropPress={false}
      class="absolute inset-0 items-center justify-center"
      onOpenChange={({ open }) => { if (!open) dismiss(); }}
    >
      <DialogSurface
        style={{ width: Math.min(624, windowSize().width - 24), maxHeight: windowSize().height - 24 }}
      >
        <View class="h-[52px] shrink-0 flex-row items-center gap-2 border-b border-dev-outline px-4">
          <View class="h-6 w-6 shrink-0 items-center justify-center rounded-lg border border-dev-link/35 bg-dev-link/10">
            <Icon name="chip" size={13} color={token("dev-link")} />
          </View>
          <Text class="shrink-0 text-sm font-semibold text-dev-foreground">New Child Thread</Text>
          <Text class="shrink-0 text-xs text-dev-subtle">·</Text>
          <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-(length:--text-meta) text-dev-muted">
            {props.session.summary.title}
          </Text>
          <IconButton label="Close dialog" icon="close" iconSize={13} disabled={submitting()} onPress={dismiss} />
        </View>

        <Scroll class="min-h-0 shrink" contentClass="gap-4 p-4">
          <ChildBrief workspaceId={props.workspaceId} sessionId={props.session.summary.sessionId} selected={brief} disabled={submitting()} />
          <View class="gap-1.5">
            <Text class="text-xs font-medium text-dev-secondary">Thread Title (optional)</Text>
            <Input
              accessibilityLabel="Child thread title"
              autoFocus
              readonly={submitting()}
              placeholder="e.g. api · token bucket middleware"
              class="h-10 rounded-xl border border-dev-field-outline bg-dev-field px-3 text-(length:--text-ui) text-dev-foreground placeholder:text-dev-placeholder focus:border-dev-outline"
              value={title()}
              onChange={({ value }) => title.set(value)}
            />
          </View>

          <View class="gap-1.5">
            <View class="flex-row items-center justify-between gap-2">
              <Text class="text-xs font-medium text-dev-secondary">Focused Instruction</Text>
              <Text class="text-xs text-dev-caption">Reports results &amp; blockers back to Main</Text>
            </View>
            <Input
              accessibilityLabel="Child thread prompt"
              multiline
              readonly={submitting()}
              placeholder="Describe the scoped work for this child thread..."
              class="h-[96px] rounded-xl border border-dev-field-outline bg-dev-field p-3 text-(length:--text-ui) leading-[20px] text-dev-foreground placeholder:text-dev-placeholder focus:border-dev-outline"
              value={prompt()}
              onChange={({ value }) => prompt.set(value)}
            />
          </View>

          <View class="gap-2 rounded-xl border border-dev-outline bg-dev-canvas p-3">
            <View class="flex-row items-center justify-between gap-2">
              <Text class="text-xs font-medium text-dev-secondary">Write-Lock Target Repositories (optional)</Text>
              <Text class="text-(length:--text-meta) text-dev-subtle">
                {selectedRepos().length > 0
                  ? `${selectedRepos().length} locked for writes`
                  : "None selected (read-only or on-demand)"}
              </Text>
            </View>
            <Text class="text-xs leading-[16px] text-dev-muted">
              Sibling repositories remain readable. If a selected repository is currently locked by another thread, this child queues automatically until the lock releases.
            </Text>
            <View class="flex-row flex-wrap gap-1.5 pt-0.5">
              {targetRepos().map((repo) => {
                const chosen = () => selectedRepos().includes(repo.repoName);
                const busy = () => repo.locked;
                return (
                  <Button embedded
                    accessibilityLabel={`Target repo: ${repo.repoName}`}
                    selected={chosen()}
                    disabled={submitting()}
                    onPress={() => toggleRepo(repo.repoName)}
                    class="h-7 flex-row items-center gap-1.5 rounded-lg border border-dev-outline bg-dev-panel px-2.5 hover:bg-dev-hover selected:border-dev-link/35 selected:bg-dev-link/10"
                  >
                    <StatusDot color={chosen() ? token("dev-link") : busy() ? token("dev-caution") : token("dev-subtle")} />
                    <Text class={`font-mono text-(length:--text-meta) ${chosen() ? "font-semibold text-dev-foreground" : "text-dev-secondary"}`}>
                      {repo.repoName}
                    </Text>
                    {busy() && (
                      <Text class="font-mono text-(length:--text-meta) text-dev-caution">locked</Text>
                    )}
                  </Button>
                );
              })}
            </View>
          </View>

          <View class="gap-2.5 rounded-xl border border-dev-outline bg-dev-canvas px-3 py-2.5">
            <View class="flex-row items-center justify-between gap-2">
              <View class="min-w-0 flex-1 gap-0.5">
                <Text class="text-xs text-dev-secondary">Provider &amp; Model</Text>
                <Text class="text-(length:--text-meta) text-dev-subtle">Pick any profile provider · switchable mid-thread</Text>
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
            {submitting() ? "Launching child thread…" : "⌘↵ to start child thread"}
          </Text>
          <View class="flex-row items-center gap-3">
            <Button embedded
              accessibilityLabel="Cancel"
              disabled={submitting()}
              onPress={dismiss}
              class="h-8 items-center justify-center rounded-lg px-3 hover:bg-dev-hover"
            >
              <Text class="text-(length:--text-ui) font-medium text-dev-secondary">Cancel</Text>
            </Button>
            <Button embedded
              accessibilityLabel="Create Child Thread"
              disabled={!valid()}
              onPress={() => void launch()}
              class="h-9 flex-row items-center justify-center gap-1.5 rounded-lg bg-dev-foreground px-4 hover:bg-dev-action-hover disabled:opacity-45"
            >
              <Icon name="chip" size={13} color={token("primary-foreground")} />
              <Text class="text-(length:--text-ui) font-semibold text-dev-on-primary">
                {submitting() ? "Starting…" : "Start Child Thread"}
              </Text>
            </Button>
          </View>
        </View>
      </DialogSurface>
    </Dialog>
  );
}
