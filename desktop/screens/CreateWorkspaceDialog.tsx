import { Scroll, View, cleanup, computed, effect, keymap, signal, windowSize, type InputRef } from "nsh";
import { Text, Input } from "./fontScale";
import { Button, Dialog, Select } from "nsh/base";
import { HostBridge, WorkspaceHost, type ProfileDto, type WorkspaceDto, type WorkspaceSummaryDto } from "devcroft-next/native";
import { pickFolder } from "./fileDialogs";
import {
  nextCommandId,
  subscribeWorkspaceCloneProgress,
  workspaceInitials,
  workspaceSlug,
  type RepoClonePhase,
} from "./hostUtils";
import { defaultSelectionForInstances, providerMeta } from "./workspaceModels";
import { registerShortcutScope } from "./navigation/navigationStore";
import { Icon, IconButton, Spinner, StatusDot, WorkspaceMark, workspaceSurfaceClass } from "./workspaceUI";

const accentColors = ["#059669", "#2563eb", "#6d28d9", "#b45309", "#be185d", "#0e7490"];

function isRepositoryLocation(value: string) {
  if (value.startsWith("/")) return /^\/[^\r\n]+$/.test(value);
  if (!value.includes("://")) return /^(?:[^@\s/]+@)?[\w.-]+:\S+$/.test(value);
  if (/\s/.test(value)) return false;
  try {
    const url = new URL(value);
    const hasRepository = url.pathname.length > 1;
    if (url.protocol === "file:") return hasRepository;
    return ["http:", "https:", "ssh:", "git:"].includes(url.protocol) && !!url.hostname && hasRepository;
  } catch {
    return false;
  }
}

export function CreateWorkspaceDialog(props: {
  profiles: ProfileDto[];
  workspaces: WorkspaceSummaryDto[];
  dataDir: string;
  onClose: () => void;
  onOpenProfiles: () => void;
  onCreated: (workspace: WorkspaceDto) => void;
}) {
  const name = signal("");
  const accent = signal(accentColors[0]);
  const profileId = signal(props.profiles[0]?.profileId ?? "");
  const repositoryInput = signal("");
  const repositories = signal<string[]>([]);
  const cloneStatusByUrl = signal<Record<string, RepoClonePhase>>({});
  const repositoryError = signal("");
  const submitError = signal("");
  const submitting = signal(false);
  let repositoryField: InputRef | undefined;
  let pendingCommand: { key: string; id: string } | undefined;

  effect(() => {
    if (!profileId() && props.profiles[0]) {
      profileId.set(props.profiles[0].profileId);
    }
  });

  const activeProfile = computed(() =>
    props.profiles.find((p) => p.profileId === profileId()) ?? props.profiles[0],
  );
  const initials = computed(() => workspaceInitials(name() || "WS"));
  const nameError = computed(() => {
    const trimmed = name().trim();
    if (!trimmed) return "";
    if (props.workspaces.some((ws) => ws.name.toLowerCase() === trimmed.toLowerCase())) {
      return "A workspace with this name already exists.";
    }
    return "";
  });

  const appendRepository = (input: string) => {
    const url = input.trim();
    if (!url) return true;
    if (!isRepositoryLocation(url)) {
      repositoryError.set("Enter a Git URL or absolute repository path.");
      return false;
    }
    if (repositories().includes(url)) {
      repositoryError.set("This repository is already added.");
      return false;
    }
    repositories.update((entries) => [...entries, url]);
    repositoryInput.set("");
    repositoryError.set("");
    return true;
  };

  const canCreate = () =>
    !submitting() &&
    !!name().trim() &&
    !nameError() &&
    !!activeProfile() &&
    (repositories().length > 0 || !!repositoryInput().trim());

  const create = async () => {
    if (submitting() || !activeProfile()) return;
    if (!appendRepository(repositoryInput())) return;
    const trimmedName = name().trim();
    const urls = repositories();
    if (!trimmedName || nameError() || urls.length === 0) {
      if (urls.length === 0) repositoryError.set("Add at least one repository URL or local path.");
      return;
    }

    const profile = activeProfile()!;
    const defaultSel = defaultSelectionForInstances(profile.providerInstances);
    const routingRules = JSON.stringify({
      defaultProviderInstanceId: defaultSel.providerInstanceId,
      defaultModel: defaultSel.model,
      defaultEffort: defaultSel.effort,
      accentColor: accent(),
    });
    const key = JSON.stringify([profile.profileId, trimmedName, urls]);
    if (pendingCommand?.key !== key) {
      pendingCommand = { key, id: nextCommandId("create-ws") };
    }

    submitting.set(true);
    submitError.set("");
    const initialStatus: Record<string, RepoClonePhase> = {};
    urls.forEach((url, idx) => {
      initialStatus[url] = idx === 0 ? "cloning" : "queued";
    });
    cloneStatusByUrl.set(initialStatus);

    const stopProgress = await subscribeWorkspaceCloneProgress(pendingCommand.id, (evt) => {
      if (!evt.clone_url || !evt.phase) return;
      cloneStatusByUrl.update((prev) => ({ ...prev, [evt.clone_url!]: evt.phase! }));
    });
    try {
      const created = await WorkspaceHost.create(
        pendingCommand.id,
        profile.profileId,
        trimmedName,
        urls,
        routingRules,
      );
      const doneStatus: Record<string, RepoClonePhase> = {};
      for (const url of urls) doneStatus[url] = "completed";
      cloneStatusByUrl.set(doneStatus);
      pendingCommand = undefined;
      props.onCreated(created);
    } catch (err) {
      submitError.set(err instanceof Error ? err.message : String(err));
    } finally {
      stopProgress();
      submitting.set(false);
    }
  };

  cleanup(keymap.bind({
    "mod+enter": () => void create(),
    escape: () => { if (!submitting()) props.onClose(); },
  }, { when: "always", overFocused: true }));
  cleanup(registerShortcutScope({
    id: "create-workspace-dialog",
    shortcuts: () => ({
      left: canCreate() ? [{ key: keymap.label("mod+enter"), label: "Create workspace" }] : [],
      right: submitting() ? [] : [{ key: "esc", label: "Cancel" }],
    }),
  }));

  return (
    <Dialog
      accessibilityLabel="Create New Workspace"
      animation="fade"
      backdropClass="bg-[#00000099]"
      closeOnBackdropPress={false}
      onOpenChange={({ open }) => { if (!open && !submitting()) props.onClose(); }}
      class="absolute inset-0 items-center justify-center"
    >
      <View
        class="overflow-hidden rounded-2xl border border-dev-outline bg-dev-panel shadow-2xl"
        style={{ width: Math.min(540, windowSize().width - 20), maxHeight: windowSize().height - 24 }}
      >
        <View class="h-[52px] shrink-0 flex-row items-center gap-2.5 border-b border-[#25252d] px-4">
          <View
            class="h-6 w-6 shrink-0 items-center justify-center rounded-lg border"
            style={{ backgroundColor: `${accent()}24`, borderColor: `${accent()}66` }}
          >
            <Icon name="grid" color={accent()} size={13} />
          </View>
          <Text role="header" class="flex-1 text-[14px] font-semibold text-[#f1f1f5]">Create Workspace</Text>
          <IconButton label="Close workspace dialog" icon="close" size={13} disabled={submitting()} onPress={props.onClose} />
        </View>

        <Scroll class="min-h-0 shrink" contentClass="gap-4 p-4">
          <View class="gap-2">
            <View class="flex-row items-center justify-between gap-2">
              <Text class="text-[12px] font-medium text-[#b8b8c4]">Workspace Name</Text>
              <View class="flex-row items-center gap-1.5">
                {accentColors.map((swatch) => {
                  const selected = () => accent() === swatch;
                  return (
                    <Button
                      accessibilityLabel={`Accent ${swatch}`}
                      selected={selected()}
                      onPress={() => accent.set(swatch)}
                      class="h-[18px] w-[18px] items-center justify-center rounded-full border-2"
                      style={{ backgroundColor: swatch, borderColor: selected() ? "#f4f4f6" : "transparent" }}
                    />
                  );
                })}
              </View>
            </View>
            <View class="flex-row items-center gap-2.5">
              <WorkspaceMark initials={initials()} color={accent()} size="large" />
              <Input
                accessibilityLabel="Workspace Name"
                autoFocus
                placeholder="e.g. billing-platform"
                autoCorrect={false}
                autoCapitalize="none"
                maxLength={64}
                readonly={submitting()}
                class="h-10 min-w-0 flex-1 rounded-xl border border-dev-outline bg-[#0c0c0f] px-3 text-[13.5px] text-[#f0f0f5] placeholder:text-dev-placeholder focus:border-dev-focus"
                value={name()}
                onChange={({ value }) => name.set(value)}
                submitBehavior="submit"
                onSubmit={() => repositoryField?.focus()}
              />
            </View>
            {props.dataDir ? (
              <View class="min-w-0 flex-row items-center gap-1.5 pl-[50px]">
                <Icon name="folder" size={11} color="#6b6b78" />
                <Text class="min-w-0 shrink line-clamp-1 font-mono text-[11px] text-dev-caption">
                  {props.dataDir}/workspaces/{workspaceSlug(name())}
                </Text>
              </View>
            ) : null}
            {nameError() ? <Text role="alert" class="pl-[50px] text-[11px] text-[#f0a3a6]">{nameError()}</Text> : null}
          </View>

          <View class="gap-2">
            <View class="flex-row items-center justify-between gap-2">
              <Text class="text-[12px] font-medium text-[#b8b8c4]">Profile</Text>
              <Text class="text-[11px] text-[#6f6f7d]">Provider credentials &amp; Git identity</Text>
            </View>
            {props.profiles.length > 0 && activeProfile() ? (
              <Select
                accessibilityLabel="Profile"
                items={props.profiles.map((p) => ({ value: p.profileId, title: p.name }))}
                value={activeProfile()!.profileId}
                onChange={({ value }) => { if (value) profileId.set(value); }}
                cover={false}
                offset={4}
                popupClass={`${workspaceSurfaceClass} rounded-xl p-1.5 shadow-xl`}
                itemClass="rounded-lg px-2.5 py-2 text-[12px] text-[#e8e8ed] selected:bg-[#202026] focus:bg-[#27272e] hover:bg-[#27272e]"
                trigger={(
                  <View class="h-10 flex-row items-center gap-2 rounded-xl border border-dev-outline bg-[#0c0c0f] px-3 hover:bg-[#14141a]">
                    <StatusDot color="#5c8ef7" />
                    <Text class="shrink-0 text-[12.5px] font-semibold text-[#f0f0f5]">{activeProfile()!.name}</Text>
                    <Text class="shrink-0 text-[11px] text-[#555562]">·</Text>
                    <Text class="min-w-0 flex-1 line-clamp-1 text-[12px] text-dev-subtle">
                      {activeProfile()!.providerInstances.map((i) => providerMeta(i.provider).name).join(", ") || "No providers"}
                    </Text>
                    <Icon name="chevron" size={12} color="#7c7c8a" />
                  </View>
                )}
              />
            ) : (
              <View class="flex-row items-center justify-between gap-2 rounded-xl border border-[#5f471c] bg-[#241b0d] px-3 py-2.5">
                <Text class="flex-1 text-[11.5px] text-[#f0cf88]">Create a profile first to bind provider credentials.</Text>
                <Button
                  accessibilityLabel="Configure Profiles"
                  onPress={() => { props.onClose(); props.onOpenProfiles(); }}
                  class="h-7 items-center justify-center rounded-md bg-dev-foreground px-2.5"
                >
                  <Text class="text-[11px] font-semibold text-dev-on-primary">Open Profiles</Text>
                </Button>
              </View>
            )}
          </View>

          <View class="gap-2">
            <View class="flex-row items-center justify-between gap-2">
              <Text class="text-[12px] font-medium text-[#b8b8c4]">Repositories</Text>
              <Text class="font-mono text-[10.5px] text-[#6f6f7d]">
                {() => {
                  const statuses = Object.values(cloneStatusByUrl());
                  if (submitting() && repositories().length > 0) {
                    const done = statuses.filter((s) => s === "completed").length;
                    return `${done} / ${repositories().length} cloned`;
                  }
                  return repositories().length > 0
                    ? `${repositories().length} added · Git URL or local path`
                    : "Git URL or local path";
                }}
              </Text>
            </View>
            <View class="flex-row items-center gap-2">
              <View class="h-10 min-w-0 flex-1 flex-row items-center gap-2 rounded-xl border border-dev-outline bg-[#0c0c0f] pl-3 pr-1.5">
                <Icon name="link" size={13} color="#6f6f7d" />
                <Input
                  ref={(node) => { repositoryField = node; }}
                  accessibilityLabel="Repository Git URL"
                  placeholder="git@github.com:org/repo.git or /path/to/repo"
                  class="h-full min-w-0 flex-1 font-mono text-[12px] text-dev-foreground placeholder:text-dev-placeholder"
                  autoCorrect={false}
                  autoCapitalize="none"
                  readonly={submitting()}
                  value={repositoryInput()}
                  onChange={({ value }) => { repositoryInput.set(value); repositoryError.set(""); }}
                  submitBehavior="submit"
                  onSubmit={({ text }) => appendRepository(text)}
                />
                <Button
                  disabled={submitting() || !repositoryInput().trim()}
                  class="h-7 shrink-0 items-center justify-center rounded-lg bg-[#1d1d24] px-3 hover:bg-[#272732] disabled:opacity-45"
                  onPress={() => { appendRepository(repositoryInput()); repositoryField?.focus(); }}
                >
                  <Text class="text-[11.5px] font-medium text-[#d8d8e2]">Add</Text>
                </Button>
              </View>
              <Button
                accessibilityLabel="Browse local repository folder"
                disabled={submitting()}
                onPress={() => {
                  void pickFolder("Choose Local Git Repository")
                    .then((picked) => { if (picked) appendRepository(picked); })
                    .catch((err) => repositoryError.set(err instanceof Error ? err.message : String(err)));
                }}
                class="h-10 shrink-0 flex-row items-center gap-1.5 rounded-xl border border-dev-outline bg-[#16161c] px-3 hover:bg-[#202029] disabled:opacity-45"
              >
                <Icon name="folder" size={13} color="#8ab4fb" />
                <Text class="text-[12px] font-medium text-[#e4e4ec]">Browse…</Text>
              </Button>
            </View>
            {repositoryError() ? <Text role="alert" class="text-[11px] text-[#f0a3a6]">{repositoryError()}</Text> : null}
            {() => repositories().length > 0 ? (
              <View class="gap-1.5">
                {repositories().map((url) => {
                  const phase = () => cloneStatusByUrl()[url];
                  return (
                    <View
                      class={`min-h-[34px] flex-row items-center gap-2 rounded-xl border pl-2.5 pr-2 ${
                        phase() === "cloning"
                          ? "border-[#365a96] bg-[#121c2e]"
                          : phase() === "completed"
                            ? "border-[#234d39] bg-[#0f1f18]"
                            : phase() === "failed"
                              ? "border-[#632f34] bg-[#241316]"
                              : "border-[#262630] bg-[#0e0e13]"
                      }`}
                    >
                      <Icon name="branch" size={12} color="#7aa2f7" />
                      <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-dev-body">{url}</Text>
                      {() => {
                        const current = phase();
                        if (current === "cloning") {
                          return (
                            <View class="h-6 w-6 shrink-0 items-center justify-center">
                              <Spinner size={14} color="#7aa2f7" label={`Cloning: ${url}`} />
                            </View>
                          );
                        }
                        if (current === "completed") {
                          return (
                            <View
                              accessibilityLabel={`Cloned: ${url}`}
                              class="h-6 w-6 shrink-0 items-center justify-center"
                            >
                              <Icon name="checkCircle" size={14} color="#6cd09d" />
                            </View>
                          );
                        }
                        if (current === "failed") {
                          return (
                            <View
                              accessibilityLabel={`Failed: ${url}`}
                              class="h-6 w-6 shrink-0 items-center justify-center"
                            >
                              <Icon name="alert" size={14} color="#f07178" />
                            </View>
                          );
                        }
                        if (current === "queued") {
                          return (
                            <View
                              accessibilityLabel={`Queued: ${url}`}
                              class="h-6 w-6 shrink-0 items-center justify-center"
                            >
                              <Icon name="clock" size={13} color="#767686" />
                            </View>
                          );
                        }
                        return (
                          <IconButton
                            label={`Remove ${url}`}
                            icon="trash"
                            size={12}
                            class="h-6 w-6"
                            disabled={submitting()}
                            onPress={() => {
                              repositories.update((entries) => entries.filter((entry) => entry !== url));
                              cloneStatusByUrl.update((prev) => {
                                const next = { ...prev };
                                delete next[url];
                                return next;
                              });
                              repositoryError.set("");
                            }}
                          />
                        );
                      }}
                    </View>
                  );
                })}
              </View>
            ) : (
              <View class="flex-row items-center justify-between gap-2 rounded-xl border border-dashed border-[#282832] bg-[#0c0c10] px-3.5 py-3">
                <Text class="text-[11.5px] text-[#6d6d7b]">Paste a Git URL or local repo path above and press Enter.</Text>
                <Text class="font-mono text-[11px] text-[#5e5e6c]">↵</Text>
              </View>
            )}
          </View>

          {submitError() ? <Text role="alert" class="text-[12px] text-dev-error">{submitError()}</Text> : null}
        </Scroll>

        <View class="h-[54px] shrink-0 flex-row items-center justify-between border-t border-[#25252d] bg-[#121216] px-4">
          <Text class="font-mono text-[11px] text-[#727280]">
            {submitting() ? "Cloning repositories…" : "⌘↵ to create"}
          </Text>
          <View class="flex-row items-center gap-2.5">
            <Button
              accessibilityLabel="Cancel"
              disabled={submitting()}
              class="h-8 items-center justify-center rounded-lg px-3 hover:bg-[#202026]"
              onPress={props.onClose}
            >
              <Text class="text-[12.5px] font-medium text-[#b4b4c0]">Cancel</Text>
            </Button>
            <Button
              accessibilityLabel="Create Workspace"
              disabled={!canCreate()}
              class="h-9 items-center justify-center rounded-lg bg-dev-foreground px-4 hover:bg-white disabled:opacity-45"
              onPress={() => void create()}
            >
              <Text class="text-[12.5px] font-semibold text-dev-on-primary">
                {submitting() ? "Creating…" : "Create Workspace"}
              </Text>
            </Button>
          </View>
        </View>
      </View>
    </Dialog>
  );
}
