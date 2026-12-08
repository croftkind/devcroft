import { Scroll, View, batch, cleanup, computed, effect, keymap, signal, untracked, windowSize } from "nsh";
import { Text, scaleFont } from "./fontScale";
import { Button, Dialog, Menu, MenuItem } from "nsh/base";
import {
  GhosttyTerminal,
  TerminalHost,
  type GhosttyTerminalRef,
  type TaskDto,
  type TerminalInfoDto,
  type WorkspaceSummaryDto,
} from "devcroft-next/native";
import { Icon, IconButton, StatusDot } from "./workspaceUI";
import {
  escapeTerminalToNormal,
  formatShortcutHint,
  isNeovimPreset,
  registerFocusedTerminal,
  setTerminalEscapePending,
  terminalEscapeKey,
  unregisterFocusedTerminal,
} from "./navigation/navigationStore";
import { paneBorderStyle, registerPane } from "./navigation/paneRegistry";

function TerminalPaneContainer(props: {
  accessibilityLabel: string;
  class: string;
  children: unknown;
}) {
  return (
    <View
      accessibilityLabel={props.accessibilityLabel}
      class={props.class}
      style={paneBorderStyle("terminal")}
    >
      {props.children as any}
    </View>
  );
}

export const terminalShortcut = "mod+`";

const tabClass =
  "h-6 shrink-0 flex-row items-center gap-1.5 rounded-md border border-transparent px-2 hover:bg-[#1e1e23] selected:border-[#30303a] selected:bg-[#212128]";

export function WorkspaceTerminal(props: {
  open: boolean;
  workspace: WorkspaceSummaryDto | null;
  onClose: () => void;
}) {
  const terminals = signal<TerminalInfoDto[]>([]);
  const activeId = signal<string>("");
  const status = signal("detached");
  const loading = signal(false);
  const error = signal("");
  let termRef: GhosttyTerminalRef | undefined;
  cleanup(() => {
    if (termRef) unregisterFocusedTerminal(termRef);
  });
  effect(() => {
    if (!props.open && termRef) {
      unregisterFocusedTerminal(termRef);
    }
  });

  const activeTerminal = computed(() =>
    terminals().find((t) => t.terminalId === activeId()) ?? terminals()[0],
  );

  const openNewTab = async () => {
    const ws = props.workspace;
    if (!ws || loading()) return;
    loading.set(true);
    error.set("");
    try {
      const idx = terminals().length + 1;
      const created = await TerminalHost.open(
        "workspace_root",
        ws.workspaceId,
        "",
        "",
        "",
        110,
        32,
        `ws-${idx}`,
      );
      batch(() => {
        terminals.update((prev) => [...prev.filter((t) => t.terminalId !== created.terminalId), created]);
        activeId.set(created.terminalId);
      });
    } catch (err) {
      error.set(String(err));
    } finally {
      loading.set(false);
    }
  };

  const syncTabs = async (workspaceId: string) => {
    loading.set(true);
    error.set("");
    try {
      const list = await TerminalHost.list(workspaceId, "");
      const rootTerms = list.filter((t) => t.scope === "workspace_root" && !t.repoName && t.alive);
      if (rootTerms.length > 0) {
        batch(() => {
          terminals.set(rootTerms);
          if (!rootTerms.some((t) => t.terminalId === activeId())) {
            activeId.set(rootTerms[0].terminalId);
          }
        });
      } else {
        const created = await TerminalHost.open(
          "workspace_root",
          workspaceId,
          "",
          "",
          "",
          110,
          32,
          "ws-1",
        );
        batch(() => {
          terminals.set([created]);
          activeId.set(created.terminalId);
        });
      }
    } catch (err) {
      error.set(String(err));
    } finally {
      loading.set(false);
    }
  };

  const closeTab = async (terminalId: string) => {
    try {
      await TerminalHost.close(terminalId);
      batch(() => {
        const next = terminals().filter((t) => t.terminalId !== terminalId);
        terminals.set(next);
        if (activeId() === terminalId) {
          activeId.set(next[0]?.terminalId ?? "");
        }
      });
    } catch (err) {
      error.set(String(err));
    }
  };

  effect(() => {
    const wsId = props.workspace?.workspaceId;
    if (props.open && wsId) {
      void syncTabs(wsId);
    }
  });

  return (
    <Dialog
      accessibilityLabel="Workspace Terminal"
      open={props.open}
      animation="fade"
      class="absolute inset-0 items-center justify-center"
      backdropClass="bg-[#00000099]"
      onOpen={() => termRef?.focus()}
      onOpenChange={({ open }) => { if (!open) props.onClose(); }}
    >
      <View
        class="overflow-hidden rounded-xl border border-[#33333a] bg-[#0e0e11] shadow-xl"
        style={{ width: Math.min(1140, windowSize().width - 32), height: Math.min(720, windowSize().height - 56) }}
      >
        <View class="h-11 shrink-0 flex-row items-center gap-2 border-b border-[#27272c] bg-[#121215] px-3">
          <View class="shrink-0 flex-row items-center gap-1.5 rounded-md border border-[#28282e] bg-[#17171c] px-2 py-1">
            <StatusDot color="#5cbc92" />
            <Text class="text-[11px] font-medium text-[#f1f1f4]">Workspace Root</Text>
          </View>
          <Scroll horizontal scrollbar={false} class="min-w-0 flex-1" contentClass="flex-row items-center gap-1">
            {() => terminals().map((term) => {
              const selected = () => activeTerminal()?.terminalId === term.terminalId;
              return (
                <View class="flex-row items-center">
                  <Button
                    accessibilityLabel={`Workspace terminal tab ${term.label || term.terminalId}`}
                    selected={selected()}
                    onPress={() => activeId.set(term.terminalId)}
                    class={tabClass}
                  >
                    <Icon name="terminal" size={11} color={selected() ? "#62c99d" : "#8b8b99"} />
                    <Text class={`font-mono text-[11px] ${selected() ? "text-[#f1f1f4]" : "text-[#9999a7]"}`}>
                      {term.label || term.terminalId.slice(0, 8)}
                    </Text>
                  </Button>
                  <Button
                    accessibilityLabel={`Close workspace terminal tab ${term.label || term.terminalId}`}
                    onPress={() => void closeTab(term.terminalId)}
                    class="ml-0.5 h-5 w-5 items-center justify-center rounded hover:bg-[#23232d]"
                  >
                    <Icon name="close" size={9} color="#858594" />
                  </Button>
                </View>
              );
            })}
          </Scroll>
          <Button
            accessibilityLabel="New workspace terminal tab"
            disabled={!props.workspace || loading()}
            onPress={() => void openNewTab()}
            class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-[#2d2d35] bg-[#17171d] px-2 hover:bg-[#23232b] disabled:opacity-45"
          >
            <Icon name="plus" size={10} color="#62c99d" />
            <Text class="text-[11px] text-[#d8d8e2]">Tab</Text>
          </Button>
          <Text class="shrink-0 font-mono text-[10px] text-[#848494]">{status()}</Text>
          <IconButton label="Close terminal" icon="close" size={13} class="h-6 w-6" onPress={props.onClose} />
        </View>

        {error() ? (
          <View class="shrink-0 border-b border-[#5f3134] bg-[#241315] px-3 py-1.5">
            <Text role="alert" class="text-[11px] text-[#f2a8ac]">{error()}</Text>
          </View>
        ) : null}

        <View
          class="min-h-0 flex-1 bg-[#0b0b0e]"
          onFocusIn={() => { if (termRef) registerFocusedTerminal(termRef, undefined, props.onClose); }}
          onFocusOut={() => { if (termRef) unregisterFocusedTerminal(termRef); }}
        >
          {() => props.open && activeTerminal() ? (
            <GhosttyTerminal
              ref={(node) => {
                termRef = node;
                if (props.open && node) {
                  try {
                    node.focus();
                  } catch {
                    // Ignore if host focus unavailable
                  }
                  registerFocusedTerminal(node, undefined, props.onClose);
                }
              }}
              terminalId={activeTerminal()!.terminalId}
              fontSize={scaleFont(13)}
              scrollback={2000}
              neovimEscape={isNeovimPreset()}
              onEscapePendingChange={({ pending }) => setTerminalEscapePending(pending)}
              onTerminalEscape={() => escapeTerminalToNormal()}
              onStatusChange={({ status: next }) => {
                status.set(next);
                if (next === "attached" && termRef) {
                  termRef.focus();
                  registerFocusedTerminal(termRef, undefined, props.onClose);
                }
              }}
              onExit={() => status.set("exited")}
            />
          ) : (
            <View class="min-h-0 flex-1 items-center justify-center gap-2 p-4">
              <Text class="text-xs text-[#8a8a98]">
                {props.workspace ? "No active workspace terminal tab." : "Select a workspace to open a terminal."}
              </Text>
              {props.workspace && (
                <Button
                  accessibilityLabel="Open workspace terminal"
                  onPress={() => void openNewTab()}
                  class="h-7 items-center justify-center rounded-md border border-[#30303a] bg-[#1a1a22] px-3 hover:bg-[#242430]"
                >
                  <Text class="text-[11.5px] text-[#ededf2]">Open Shell</Text>
                </Button>
              )}
            </View>
          )}
        </View>

        <View class="h-8 shrink-0 flex-row items-center justify-between gap-2 border-t border-[#27272c] bg-[#121215] px-3">
          <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[10.5px] text-[#808090]">
            {activeTerminal()?.cwd || `${props.workspace?.name ?? "workspace"}/repos`}
          </Text>
          <Text class="font-mono text-[10px] text-[#9191a0]">
            {isNeovimPreset()
              ? `⌃\\ ⌃n · ${formatShortcutHint(terminalEscapeKey())} exit · ${keymap.label(terminalShortcut)}`
              : `Persistent host PTY · ${keymap.label(terminalShortcut)}`}
          </Text>
        </View>
      </View>
    </Dialog>
  );
}

export function RepositoryTerminal(props: {
  open: boolean;
  workspaceId: string;
  repoName: string;
  onClose: () => void;
}) {
  const terminal = signal<TerminalInfoDto>();
  const status = signal("connecting");
  const error = signal("");
  const retry = signal(0);
  const pending = new Map<string, Promise<TerminalInfoDto>>();
  let termRef: GhosttyTerminalRef | undefined;
  cleanup(() => {
    if (termRef) unregisterFocusedTerminal(termRef);
  });
  effect(() => {
    if (!props.open && termRef) {
      unregisterFocusedTerminal(termRef);
    }
  });
  effect(() => {
    if (!props.open) return;
    return registerPane({
      id: "terminal",
      isVisible: () => props.open,
      focus: () => {
        if (termRef) {
          termRef.focus();
          registerFocusedTerminal(termRef, "editor-code");
        }
      },
    });
  });
  const activeSession = computed(() => {
    const session = terminal();
    if (props.open && session?.workspaceId === props.workspaceId && session.repoName === props.repoName) {
      return session;
    }
  });

  const connect = (workspaceId: string, repoName: string) => {
    const key = JSON.stringify([workspaceId, repoName]);
    const connecting = pending.get(key);
    if (connecting) return connecting;

    const request = TerminalHost.list(workspaceId, "").then((sessions) =>
      sessions.find((session) => session.scope === "workspace_root" && session.repoName === repoName && session.alive)
        ?? TerminalHost.open("workspace_root", workspaceId, "", repoName, "", 100, 24, repoName || "Workspace Root"),
    ).finally(() => pending.delete(key));
    pending.set(key, request);
    return request;
  };

  effect(() => {
    const { open, workspaceId, repoName } = props;
    retry();
    if (!open || !workspaceId) return;

    terminal.set(undefined);
    status.set("connecting");
    error.set("");
    let current = true;
    void connect(workspaceId, repoName).then(
      (session) => { if (current) terminal.set(session); },
      (err) => {
        if (!current) return;
        error.set(String(err));
        status.set("disconnected");
      },
    );
    return () => { current = false; };
  });

  return (
    <>
      {props.open && (
        <TerminalPaneContainer
          accessibilityLabel="Repository terminal panel"
          class="min-h-0 min-w-0 flex-1 border-t border-transparent bg-[#0b0b0e]"
        >
          <View class="h-8 shrink-0 flex-row items-center gap-2 border-b border-[#24242a] bg-[#111115] px-3">
            <Icon name="terminal" size={12} color="#858594" />
            <Text class="shrink-0 font-mono text-[11px] font-medium text-[#ededf2]">{props.repoName || "Workspace Root"}</Text>
            <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[10px] text-[#888896]">{activeSession()?.cwd ?? ""}</Text>
            {status() !== "attached" && <Text class="shrink-0 text-[10px] text-[#888896]">{status()}</Text>}
            {(error() || status() === "exited") && (
              <Button onPress={() => retry.update((attempt) => attempt + 1)} class="h-5 shrink-0 rounded px-2 hover:bg-[#23232a]">
                <Text class="text-[10.5px] text-[#c7c7d2]">{status() === "exited" ? "New Shell" : "Retry"}</Text>
              </Button>
            )}
            <Button accessibilityLabel="Clear repository terminal screen" disabled={!activeSession()}
              onPress={() => termRef?.reset()} class="h-5 shrink-0 items-center justify-center rounded px-2 hover:bg-[#23232a] disabled:opacity-40">
              <Text class="text-[10.5px] text-[#a6a6b3]">Clear</Text>
            </Button>
            <IconButton label="Close repository terminal" icon="close" size={11} class="h-5 w-5" onPress={props.onClose} />
          </View>
          {error() && (
            <Text role="alert" class="px-3 py-2 text-[11px] text-[#f2a8ac]">{error()}</Text>
          )}
          <View
            class="min-h-0 flex-1"
            onFocusIn={() => { if (termRef) registerFocusedTerminal(termRef, "editor-code"); }}
            onFocusOut={() => { if (termRef) unregisterFocusedTerminal(termRef); }}
          >
            {() => {
              const session = activeSession();
              if (!session) return null;
              return (
                <GhosttyTerminal
                  ref={(node) => { termRef = node; }}
                  terminalId={session.terminalId}
                  fontSize={scaleFont(13)}
                  scrollback={2000}
                  neovimEscape={isNeovimPreset()}
                  onEscapePendingChange={({ pending }) => setTerminalEscapePending(pending)}
                  onTerminalEscape={() => escapeTerminalToNormal()}
                  onStatusChange={({ status: next }) => {
                    if (activeSession() !== session) return;
                    if (next === "host offline" || next.startsWith("error:") || next.startsWith("stream error:")) {
                      error.set(next);
                      status.set("disconnected");
                      return;
                    }
                    status.set(next);
                    if (next === "attached" && termRef) {
                      termRef.focus();
                      registerFocusedTerminal(termRef, "editor-code");
                    }
                  }}
                  onExit={() => { if (activeSession() === session) status.set("exited"); }}
                />
              );
            }}
          </View>
        </TerminalPaneContainer>
      )}
    </>
  );
}

export function TaskTerminal(props: {
  open: boolean;
  workspaceId: string;
  task: TaskDto | null;
  onClose: () => void;
}) {
  const terminalsByTask = signal<Record<string, TerminalInfoDto[]>>({});
  const activeTabByTask = signal<Record<string, string>>({});
  const pendingTasks = signal(new Set<string>());
  const status = signal("detached");
  const error = signal("");
  let termRef: GhosttyTerminalRef | undefined;
  let pendingFocus = false;
  cleanup(() => {
    if (termRef) unregisterFocusedTerminal(termRef);
  });
  effect(() => {
    if (!props.open) {
      pendingFocus = false;
      if (termRef) unregisterFocusedTerminal(termRef);
    }
  });
  effect(() => {
    if (!props.open || !props.task) return;
    return registerPane({
      id: "terminal",
      isVisible: () => props.open && Boolean(props.task),
      focus: () => {
        if (termRef) {
          pendingFocus = false;
          try {
            termRef.focus();
          } catch {
            // Ignore if native terminal focus fails
          }
          registerFocusedTerminal(termRef, "center");
        } else {
          pendingFocus = true;
        }
      },
    });
  });

  const taskId = computed(() => props.task?.summary.taskId ?? "");
  const taskKey = computed(() => `${props.workspaceId}:${taskId()}`);
  const loading = computed(() => pendingTasks().has(taskKey()));
  const tabs = computed(() => terminalsByTask()[taskKey()] ?? []);
  const activeTab = computed(() => {
    const chosen = activeTabByTask()[taskKey()];
    return tabs().find((t) => t.terminalId === chosen) ?? tabs()[0];
  });
  const activeTerminalId = computed(() => activeTab()?.terminalId);
  const selectedRepoName = computed(() => activeTab()?.repoName ?? "");
  const activeRepoLock = computed(() => {
    const tab = activeTab();
    const task = props.task;
    if (!tab || !task) return undefined;
    if (tab.repoName) {
      return task.repos.find((r) => r.repoName === tab.repoName && !!r.writeLockAttemptId);
    }
    return task.repos.find((r) => !!r.writeLockAttemptId);
  });

  const withTaskTabs = async (operation: (wsId: string, tid: string, key: string) => Promise<void>) => {
    const wsId = props.workspaceId;
    const tid = taskId();
    const key = taskKey();
    if (!wsId || !tid || loading()) return;
    pendingTasks.update((prev) => new Set(prev).add(key));
    error.set("");
    try {
      await operation(wsId, tid, key);
    } catch (err) {
      if (taskKey() === key) error.set(String(err));
    } finally {
      pendingTasks.update((prev) => {
        const next = new Set(prev);
        next.delete(key);
        return next;
      });
    }
  };

  const activateTab = (key: string, tab: TerminalInfoDto) => {
    activeTabByTask.update((prev) => ({ ...prev, [key]: tab.terminalId }));
  };

  const createTaskTab = (wsId: string, tid: string, repoName: string, index: number) =>
    TerminalHost.open("task_scoped", wsId, tid, repoName, "", 100, 24, `${repoName || "task"} #${index}`);

  const openTaskTab = (repoName: string) =>
    withTaskTabs(async (wsId, tid, key) => {
      const currentTabs = terminalsByTask()[key] ?? [];
      const labelPrefix = `${repoName || "task"} #`;
      let index = currentTabs.length + 1;
      while (currentTabs.some((tab) => tab.label === `${labelPrefix}${index}`)) index++;
      const created = await createTaskTab(wsId, tid, repoName, index);
      batch(() => {
        terminalsByTask.update((prev) => ({ ...prev, [key]: [...(prev[key] ?? []), created] }));
        activateTab(key, created);
      });
    });

  const selectRepo = (repoName: string) => {
    const current = activeTab();
    if (current?.alive && current.repoName === repoName) return;
    const existing = tabs().find((tab) => tab.alive && tab.repoName === repoName);
    if (existing) {
      error.set("");
      activateTab(taskKey(), existing);
    } else {
      void openTaskTab(repoName);
    }
  };

  const closeTaskTab = (terminalId: string) =>
    withTaskTabs(async (_wsId, _tid, key) => {
      await TerminalHost.close(terminalId);
      terminalsByTask.update((prev) => ({
        ...prev,
        [key]: (prev[key] ?? []).filter((tab) => tab.terminalId !== terminalId),
      }));
    });

  effect(() => {
    if (!props.open || !props.workspaceId || !taskId()) return;
    void untracked(() => withTaskTabs(async (wsId, tid, key) => {
      const list = await TerminalHost.list(wsId, tid);
      const live = list.filter((tab) => tab.scope === "task_scoped" && tab.alive);
      const previous = (terminalsByTask()[key] ?? []).find((tab) => tab.terminalId === activeTabByTask()[key]);
      const available = live.length ? live : [await createTaskTab(wsId, tid, previous?.repoName ?? "", 1)];
      const selected = available.find((tab) => tab.terminalId === previous?.terminalId) ?? available[0];
      batch(() => {
        terminalsByTask.update((prev) => ({ ...prev, [key]: available }));
        activateTab(key, selected);
      });
    }));
  });

  const visible = computed(() => props.open && !!props.task);

  return (
    <>
      {visible() && (
        <TerminalPaneContainer
          accessibilityLabel="Task terminal panel"
          class="min-h-0 min-w-0 flex-1 border-t border-transparent bg-[#0e0e11]"
        >
          <View class="h-[38px] shrink-0 flex-row items-center gap-2 border-b border-[#26262b] bg-[#121215] px-2.5">
            <Menu
              align="start"
              offset={4}
              popupClass="rounded-lg border border-[#303037] bg-[#151518] p-1 shadow-xl"
              popupStyle={{ width: 220 }}
              trigger={
                <View
                  role="button"
                  accessibilityLabel="Task terminal repository"
                  class="h-[26px] shrink-0 flex-row items-center gap-1.5 rounded-md border border-[#2d2d33] bg-[#17171b] px-2 hover:bg-[#232329]"
                >
                  <Icon name="terminal" size={12} />
                  <Text class="font-mono text-[11px] text-[#eeeef2]">
                    {selectedRepoName() || "Task root"}
                  </Text>
                  <Icon name="chevron" size={10} />
                </View>
              }
            >
              <MenuItem
                accessibilityLabel="Terminal repository: Task root"
                role="menuitemradio"
                checked={!selectedRepoName()}
                class="relative h-7 flex-row items-center gap-2 rounded-md px-2 pr-6 hover:bg-[#202026]"
                indicatorClass="absolute right-2"
                indicator={<View>{!selectedRepoName() && <Icon name="check" size={11} color="#62c99d" />}</View>}
                disabled={loading()}
                onSelect={() => selectRepo("")}
              >
                <Icon name="folder" size={11} />
                <Text class="font-mono text-[11px] text-[#dedee6]">Task root (repos/)</Text>
              </MenuItem>
              {(props.task?.repos ?? []).map((repo) => (
                <MenuItem
                  accessibilityLabel={`Terminal repository: ${repo.repoName}`}
                  role="menuitemradio"
                  checked={selectedRepoName() === repo.repoName}
                  class="relative h-7 flex-row items-center gap-2 rounded-md px-2 pr-6 hover:bg-[#202026]"
                  indicatorClass="absolute right-2"
                  indicator={<View>{selectedRepoName() === repo.repoName && <Icon name="check" size={11} color="#62c99d" />}</View>}
                  disabled={loading()}
                  onSelect={() => selectRepo(repo.repoName)}
                >
                  <Icon name={repo.writeLockAttemptId ? "lock" : "folder"} size={11} color={repo.writeLockAttemptId ? "#eaa735" : undefined} />
                  <Text class="font-mono text-[11px] text-[#dedee6]">{repo.repoName}</Text>
                </MenuItem>
              ))}
            </Menu>

            <Scroll horizontal scrollbar={false} class="min-w-0 flex-1" contentClass="flex-row items-center gap-1">
              {() => tabs().map((tab) => {
                const selected = () => activeTab()?.terminalId === tab.terminalId;
                return (
                  <View class="flex-row items-center">
                    <Button
                      accessibilityLabel={`Task terminal tab ${tab.label || tab.terminalId}`}
                      selected={selected()}
                      onPress={() => activateTab(taskKey(), tab)}
                      class={tabClass}
                    >
                      <Text class={`font-mono text-[11px] ${selected() ? "text-[#f1f1f4]" : "text-[#9595a3]"}`}>
                        {tab.label || tab.terminalId.slice(0, 8)}
                      </Text>
                    </Button>
                    <Button
                      accessibilityLabel={`Close task terminal tab ${tab.label || tab.terminalId}`}
                      disabled={loading()}
                      onPress={() => void closeTaskTab(tab.terminalId)}
                      class="ml-0.5 h-5 w-5 items-center justify-center rounded hover:bg-[#23232d]"
                    >
                      <Icon name="close" size={9} color="#858594" />
                    </Button>
                  </View>
                );
              })}
            </Scroll>

            {activeRepoLock() && (
              <View
                accessibilityLabel="Task terminal agent lock badge"
                class="shrink-0 flex-row items-center gap-1 rounded border border-[#62451e] bg-[#292014] px-1.5 py-0.5"
              >
                <Icon name="lock" size={10} color="#e9b343" />
                <Text class="font-mono text-[10px] text-[#efc15e]">
                  Agent lock · {activeRepoLock()!.repoName}
                </Text>
              </View>
            )}

            <Button
              accessibilityLabel="New task terminal tab"
              disabled={loading()}
              onPress={() => void openTaskTab(selectedRepoName())}
              class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-[#2d2d35] bg-[#17171d] px-2 hover:bg-[#23232b] disabled:opacity-45"
            >
              <Icon name="plus" size={10} color="#62c99d" />
              <Text class="text-[10.5px] text-[#d8d8e2]">Tab</Text>
            </Button>

            <Text class="shrink-0 font-mono text-[10px] text-[#808090]">{status()}</Text>
            <IconButton label="Close task terminal" icon="close" size={13} class="h-6 w-6" onPress={props.onClose} />
          </View>

          {error() ? (
            <View class="shrink-0 border-b border-[#5f3134] bg-[#241315] px-3 py-1">
              <Text role="alert" class="text-[11px] text-[#f2a8ac]">{error()}</Text>
            </View>
          ) : null}

          <View
            class="min-h-0 flex-1 bg-[#0b0b0e]"
            onFocusIn={() => { if (termRef) registerFocusedTerminal(termRef, "center"); }}
            onFocusOut={() => { if (termRef) unregisterFocusedTerminal(termRef); }}
          >
            {() => {
              const terminalId = activeTerminalId();
              const key = taskKey();
              return terminalId ? (
                <GhosttyTerminal
                  ref={(node) => {
                    if (termRef && termRef !== node) unregisterFocusedTerminal(termRef);
                    termRef = node;
                    if (pendingFocus && node) {
                      pendingFocus = false;
                      node.focus();
                      registerFocusedTerminal(node, "center");
                    }
                  }}
                  terminalId={terminalId}
                  fontSize={scaleFont(13)}
                  scrollback={2000}
                  neovimEscape={isNeovimPreset()}
                  onEscapePendingChange={({ pending }) => setTerminalEscapePending(pending)}
                  onTerminalEscape={() => escapeTerminalToNormal()}
                  onStatusChange={({ status: next }) => {
                    if (activeTerminalId() !== terminalId) return;
                    status.set(next);
                    if (next === "attached" && termRef) {
                      termRef.focus();
                      registerFocusedTerminal(termRef, "center");
                    }
                  }}
                  onExit={() => {
                    terminalsByTask.update((prev) => ({
                      ...prev,
                      [key]: (prev[key] ?? []).map((item) =>
                        item.terminalId === terminalId ? { ...item, alive: false } : item,
                      ),
                    }));
                    if (activeTerminalId() === terminalId) status.set("exited");
                  }}
                />
              ) : (
                <View class="min-h-0 flex-1 items-center justify-center gap-2 p-3">
                  <Text class="text-xs text-[#8a8a98]">No active task terminal tab.</Text>
                  <Button
                    accessibilityLabel="Open task terminal"
                    disabled={loading()}
                    onPress={() => void openTaskTab(selectedRepoName())}
                    class="h-7 items-center justify-center rounded-md border border-[#30303a] bg-[#1a1a22] px-3 hover:bg-[#242430]"
                  >
                    <Text class="text-[11.5px] text-[#ededf2]">Open Task Shell</Text>
                  </Button>
                </View>
              );
            }}
          </View>
        </TerminalPaneContainer>
      )}
    </>
  );
}
