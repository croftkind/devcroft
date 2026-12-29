import { token, Scroll, View, cleanup, computed, effect, keymap, signal, windowSize } from "nsh";
import { Text, Input } from "./fontScale";
import { Button, Dialog, Select } from "../ui";
import { ContentHost, type DiscoveredPullRequestDto, type PullRequestDto, type WorkspaceDto } from "devcroft/native";
import { Icon, IconButton, Spinner, workspaceSurfaceClass } from "./workspaceUI";
import { registerShortcutScope } from "./navigation/navigationStore";

export function AddPullRequestDialog(props: {
  workspace: WorkspaceDto;
  onClose: () => void;
  onAdded: (pr: PullRequestDto) => void;
  onConfigureRules: () => void;
}) {
  const activeRepos = computed(() => props.workspace.repos.filter((repo) => repo.removedAtMs === 0));
  const reference = signal("");
  const selectedRepoId = signal(activeRepos()[0]?.workspaceRepoId ?? "");
  const prNumber = signal("");
  const watchUpdates = signal(true);
  const submitting = signal(false);
  const addingKey = signal("");
  const error = signal("");

  const loadingOpenPrs = signal(false);
  const openPrs = signal<DiscoveredPullRequestDto[]>([]);
  const openPrsError = signal("");

  effect(() => {
    const repos = activeRepos();
    if (!repos.some((r) => r.workspaceRepoId === selectedRepoId())) {
      selectedRepoId.set(repos[0]?.workspaceRepoId ?? "");
    }
  });

  let disposed = false;
  cleanup(() => {
    disposed = true;
  });

  const loadOpenPrs = async () => {
    const wsId = props.workspace.summary.workspaceId;
    if (!wsId) return;
    loadingOpenPrs.set(true);
    openPrsError.set("");
    try {
      const resp = await ContentHost.discoverOpenPullRequests({ workspaceId: wsId, workspaceRepoId: "" });
      if (disposed) return;
      openPrs.set(resp.pullRequests);
    } catch (err) {
      if (disposed) return;
      openPrsError.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (!disposed) loadingOpenPrs.set(false);
    }
  };

  effect(() => {
    void props.workspace.summary.workspaceId;
    void loadOpenPrs();
  });

  const resolvedInput = computed(() => {
    const ref = reference().trim();
    if (ref) return ref;
    return prNumber().trim();
  });

  const canSubmit = computed(() => !submitting() && !addingKey() && resolvedInput().length > 0);

  const dismiss = () => {
    if (!submitting() && !addingKey()) props.onClose();
  };

  const submitManual = async () => {
    if (!canSubmit()) return;
    const input = resolvedInput();
    const repoId = selectedRepoId();
    const watched = watchUpdates();
    submitting.set(true);
    error.set("");
    try {
      const pr = await ContentHost.addPullRequest({
        workspaceId: props.workspace.summary.workspaceId,
        workspaceRepoId: repoId,
        pullRequest: input,
        watched,
      }
      );
      if (!disposed) props.onAdded(pr);
    } catch (err) {
      if (!disposed) error.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (!disposed) submitting.set(false);
    }
  };

  const addDiscovered = async (item: DiscoveredPullRequestDto) => {
    if (submitting() || addingKey()) return;
    const key = `${item.workspaceRepoId}#${item.prNumber}`;
    addingKey.set(key);
    error.set("");
    try {
      const pr = await ContentHost.addPullRequest({
        workspaceId: props.workspace.summary.workspaceId,
        workspaceRepoId: item.workspaceRepoId,
        pullRequest: String(item.prNumber),
        watched: watchUpdates(),
      }
      );
      if (!disposed) props.onAdded(pr);
    } catch (err) {
      if (!disposed) error.set(err instanceof Error ? err.message : String(err));
    } finally {
      if (!disposed) addingKey.set("");
    }
  };

  cleanup(keymap.bind({
    "mod+enter": () => void submitManual(),
    escape: dismiss,
  }, { when: "always", overFocused: true }));
  cleanup(registerShortcutScope({
    id: "add-pr-dialog",
    shortcuts: () => ({
      left: [{ key: keymap.label("mod+enter"), label: "Add PR" }],
      right: [{ key: "esc", label: "Cancel" }],
    }),
  }));

  const firstRepoName = computed(() => activeRepos()[0]?.repoName ?? "repo");
  const secondRepoName = computed(() => activeRepos()[1]?.repoName ?? firstRepoName());

  return (
    <Dialog
      accessibilityLabel="Add Pull Request"
      backdropClass="bg-dev-scrim"
      closeOnBackdropPress={false}
      class="absolute inset-0 items-center justify-center"
      onOpenChange={({ open }) => { if (!open) dismiss(); }}
    >
      <View
        class="overflow-hidden rounded-2xl corner-squircle border border-dev-outline bg-dev-panel shadow-2xl"
        style={{ width: Math.min(540, windowSize().width - 24), maxHeight: windowSize().height - 24 }}
      >
        {/* Header */}
        <View class="h-[52px] shrink-0 flex-row items-center gap-2 border-b border-dev-outline px-4">
          <View class="h-6 w-6 shrink-0 items-center justify-center rounded-lg border border-dev-violet/35 bg-dev-violet/10">
            <Icon name="branch" size={13} color={token("dev-violet")} />
          </View>
          <Text class="shrink-0 text-[14px] font-semibold text-dev-foreground">Add Pull Request</Text>
          <Text class="shrink-0 text-[12px] text-dev-subtle">·</Text>
          <Text class="min-w-0 shrink line-clamp-1 font-mono text-[12px] text-dev-muted">
            {props.workspace.summary.name}
          </Text>
          <View class="flex-1" />
          <IconButton
            label="Close dialog"
            icon="close"
            iconSize={13}
            disabled={submitting() || !!addingKey()}
            onPress={dismiss}
          />
        </View>

        {/* Body */}
        <Scroll class="min-h-0 shrink" contentClass="gap-4 p-4">
          <View class="gap-1.5">
            <Text class="text-[12px] font-medium text-dev-secondary">GitHub PR URL or Reference</Text>
            <Input
              accessibilityLabel="GitHub PR URL or Reference"
              autoFocus
              autoCorrect={false}
              autoCapitalize="none"
              readonly={submitting() || !!addingKey()}
              placeholder={`https://github.com/org/${firstRepoName()}/pull/82 or ${secondRepoName()}#42`}
              class="h-10 rounded-xl border border-dev-field-outline bg-dev-field px-3 font-mono text-[12.5px] text-dev-foreground placeholder:text-dev-subtle focus:border-dev-focus"
              value={reference()}
              onChange={({ value }) => reference.set(value)}
              submitBehavior="submit"
              onSubmit={() => void submitManual()}
            />
          </View>

          <View class="flex-row items-start gap-3">
            <View class="min-w-0 flex-1 gap-1.5">
              <Text class="text-[12px] font-medium text-dev-secondary">Repository</Text>
              <Select
                accessibilityLabel="Repository"
                disabled={activeRepos().length === 0 || submitting() || !!addingKey()}
                items={activeRepos().map((repo) => ({
                  value: repo.workspaceRepoId,
                  title: repo.repoName,
                }))}
                value={selectedRepoId()}
                onChange={({ value }) => { if (value != null) selectedRepoId.set(value); }}
                cover={false}
                offset={4}
                popupClass={`${workspaceSurfaceClass} min-w-[220px] rounded-xl p-1.5 shadow-xl`}
                itemClass="rounded-lg px-2.5 py-1.5 font-mono text-[12px] text-dev-foreground hover:bg-dev-hover"
                trigger={(
                  <View class="h-9 flex-row items-center justify-between gap-2 rounded-xl border border-dev-field-outline bg-dev-field px-3">
                    <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[12.5px] text-dev-foreground">
                      {activeRepos().find((r) => r.workspaceRepoId === selectedRepoId())?.repoName ?? "No repositories"}
                    </Text>
                    <Icon name="chevron" size={11} color={token("dev-caption")} />
                  </View>
                )}
              />
            </View>

            <View class="w-[152px] shrink-0 gap-1.5">
              <Text class="text-[12px] font-medium text-dev-secondary">PR Number</Text>
              <Input
                accessibilityLabel="PR Number"
                autoCorrect={false}
                autoCapitalize="none"
                readonly={submitting() || !!addingKey()}
                placeholder="# 82"
                class="h-9 rounded-xl border border-dev-field-outline bg-dev-field px-3 font-mono text-[12.5px] text-dev-foreground placeholder:text-dev-subtle focus:border-dev-focus"
                value={prNumber()}
                onChange={({ value }) => prNumber.set(value)}
                submitBehavior="submit"
                onSubmit={() => void submitManual()}
              />
            </View>
          </View>

          {/* Watch toggle card */}
          <Button embedded
            accessibilityLabel="Watch for updates and CI changes"
            disabled={submitting() || !!addingKey()}
            onPress={() => watchUpdates.update((v) => !v)}
            class="flex-row items-center gap-3 rounded-xl border border-dev-outline bg-dev-canvas px-3.5 py-3 hover:bg-dev-hover"
          >
            <Icon name="eye" size={15} color={watchUpdates() ? token("dev-link") : token("dev-caption")} />
            <View class="min-w-0 flex-1 gap-0.5">
              <Text class="text-[12.5px] font-semibold text-dev-foreground">Watch for updates &amp; CI changes</Text>
              <Text class="text-[11px] text-dev-subtle">
                Notify Inbox on new review comments, force-pushes, or failing checks.
              </Text>
            </View>
            <View
              class={`h-[18px] w-[18px] shrink-0 items-center justify-center rounded-[5px] border ${
                watchUpdates()
                  ? "border-primary bg-primary"
                  : "border-dev-outline bg-dev-field"
              }`}
            >
              {watchUpdates() && <Icon name="check" size={11} color={token("primary-foreground")} />}
            </View>
          </Button>

          {/* Open PRs in workspace repos */}
          <View class="gap-2">
            <View class="flex-row items-center justify-between">
              <Text class="text-[10.5px] font-semibold uppercase tracking-wide text-dev-subtle">
                Open PRs in Workspace Repos
              </Text>
              <Text class="font-mono text-[10.5px] text-dev-placeholder">Click to add</Text>
            </View>

            <View class="overflow-hidden rounded-xl border border-dev-outline bg-dev-canvas">
              {loadingOpenPrs() ? (
                <View class="flex-row items-center justify-center gap-2 py-6">
                  <Spinner size={12} color={token("dev-link")} label="Loading open PRs" />
                  <Text class="text-[11.5px] text-dev-caption">Loading open pull requests…</Text>
                </View>
              ) : openPrsError() ? (
                <View class="gap-1 px-3.5 py-4">
                  <Text class="text-[11.5px] text-dev-muted">Could not load open pull requests from GitHub.</Text>
                  <Text class="text-[11px] text-dev-caption">{openPrsError()}</Text>
                </View>
              ) : openPrs().length === 0 ? (
                <View class="px-3.5 py-5">
                  <Text class="text-center text-[11.5px] text-dev-caption">
                    No open pull requests found in workspace repositories.
                  </Text>
                </View>
              ) : (
                <Scroll class="max-h-[240px]" contentClass="">
                  {openPrs().map((item, idx) => {
                    const key = `${item.workspaceRepoId}#${item.prNumber}`;
                    const busy = addingKey() === key;
                    return (
                      <View
                        class={`flex-row items-center gap-3 px-3.5 py-2.5 ${
                          idx > 0 ? "border-t border-dev-hover" : ""
                        }`}
                      >
                        <View class="min-w-0 flex-1 gap-0.5">
                          <View class="flex-row items-center gap-1.5">
                            <Text class="shrink-0 font-mono text-[11.5px] text-dev-subtle">#{item.prNumber}</Text>
                            <Text class="min-w-0 flex-1 line-clamp-1 text-[12.5px] font-semibold text-dev-foreground">
                              {item.title}
                            </Text>
                          </View>
                          <View class="flex-row flex-wrap items-center gap-1.5">
                            <Text class="font-mono text-[11px] text-dev-subtle">{item.repoName}</Text>
                            {item.author ? (
                              <>
                                <Text class="text-[10.5px] text-dev-subtle">·</Text>
                                <Text class="font-mono text-[11px] text-dev-caption">@{item.author}</Text>
                              </>
                            ) : null}
                            {item.isDraft && (
                              <>
                                <Text class="text-[10.5px] text-dev-subtle">·</Text>
                                <Text class="font-mono text-[11px] text-dev-muted">Draft</Text>
                              </>
                            )}
                            {item.reviewRequested && (
                              <>
                                <Text class="text-[10.5px] text-dev-subtle">·</Text>
                                <Text class="font-mono text-[11px] text-dev-caution">review requested</Text>
                              </>
                            )}
                          </View>
                        </View>

                        {item.alreadyWatched ? (
                          <View class="h-7 shrink-0 flex-row items-center gap-1 rounded-lg border border-dev-positive/35 bg-dev-positive/10 px-2.5">
                            <Icon name="eye" size={11} color={token("dev-positive")} />
                            <Text class="text-[11px] font-medium text-dev-positive">Watching</Text>
                          </View>
                        ) : (
                          <Button embedded
                            accessibilityLabel={`Watch PR #${item.prNumber} in ${item.repoName}`}
                            disabled={submitting() || !!addingKey()}
                            onPress={() => void addDiscovered(item)}
                            class="h-7 shrink-0 flex-row items-center gap-1 rounded-lg border border-dev-outline bg-dev-card px-2.5 hover:bg-dev-hover disabled:opacity-45"
                          >
                            <Text class="text-[11px] font-medium text-dev-body">
                              {busy ? "Adding…" : watchUpdates() ? "+ Watch" : "+ Add"}
                            </Text>
                          </Button>
                        )}
                      </View>
                    );
                  })}
                </Scroll>
              )}
            </View>
          </View>

          {error() ? <Text role="alert" class="text-[12px] text-dev-error">{error()}</Text> : null}
        </Scroll>

        {/* Footer */}
        <View class="flex-row items-center justify-between gap-2 border-t border-dev-outline bg-dev-panel px-4 py-3">
          <Button embedded
            accessibilityLabel="Configure automatic watch rules"
            disabled={submitting() || !!addingKey()}
            onPress={() => {
              props.onClose();
              props.onConfigureRules();
            }}
            class="flex-row items-center gap-1.5 rounded-md px-1.5 py-1 hover:bg-dev-card"
          >
            <Icon name="eye" size={13} color={token("dev-link")} />
            <Text class="text-[12px] font-medium text-dev-link">Configure automatic watch rules</Text>
          </Button>

          <View class="flex-row items-center gap-2">
            <Button embedded
              accessibilityLabel="Cancel"
              disabled={submitting() || !!addingKey()}
              onPress={dismiss}
              class="h-8 items-center justify-center rounded-lg px-3 hover:bg-dev-hover disabled:opacity-45"
            >
              <Text class="text-[12px] font-medium text-dev-secondary">Cancel</Text>
            </Button>
            <Button embedded
              accessibilityLabel={watchUpdates() ? "Add & Watch PR" : "Add PR"}
              disabled={!canSubmit()}
              onPress={() => void submitManual()}
              class="h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-dev-foreground px-3.5 hover:bg-dev-action-hover disabled:opacity-45"
            >
              <Icon name="eye" size={13} color={token("primary-foreground")} />
              <Text class="text-[12px] font-semibold text-dev-on-primary">
                {submitting() ? "Adding…" : watchUpdates() ? "Add & Watch PR" : "Add PR"}
              </Text>
            </Button>
          </View>
        </View>
      </View>
    </Dialog>
  );
}
