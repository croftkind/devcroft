import { homedir } from "os";
import { Scroll, View, batch, cleanup, computed, effect, keymap, signal, untracked, windowSize } from "nsh";
import { Text, scaleFont } from "./fontScale";
import { Button, Dialog, Menu, MenuItem } from "nsh/base";
import {
  GhosttyTerminal,
  TerminalHost,
  type GhosttyTerminalRef,
  type SessionDto,
  type TerminalInfoDto,
  type WorkspaceSummaryDto,
} from "devcroft-next/native";
import { Icon, IconButton, StatusDot, toolbarButtonClass } from "./workspaceUI";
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
  defaultBranch?: string;
  onClose: () => void;
}) {
  const scope = signal<"workspace_root" | "unspecified">("workspace_root");
  const workspaceId = computed(() => props.workspace?.workspaceId ?? "");
  const terminalTarget = computed(() => scope() === "unspecified" || !workspaceId()
    ? { scope: "unspecified", workspaceId: "" }
    : { scope: "workspace_root", workspaceId: workspaceId() });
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

  const displayPath = computed(() => {
    const cwd = activeTerminal()?.cwd;
    const home = homedir();
    if (!cwd) return terminalTarget().scope === "workspace_root" ? `${props.workspace?.name}/repos` : "~";
    return cwd === home || cwd.startsWith(home + "/") ? "~" + cwd.slice(home.length) : cwd;
  });

  const openTerminal = (target: { scope: string; workspaceId: string }, index: number) =>
    TerminalHost.open(target.scope, target.workspaceId, "", "", target.scope === "unspecified" ? homedir() : "", 110, 32,
      `${target.scope === "workspace_root" ? "ws" : "global"}-${index}`);

  const openNewTab = async () => {
    const target = terminalTarget();
    if (loading()) return;
    loading.set(true);
    error.set("");
    try {
      const created = await openTerminal(target, terminals().length + 1);
      if (terminalTarget() !== target) return;
      batch(() => {
        terminals.update((prev) => [...prev, created]);
        activeId.set(created.terminalId);
      });
    } catch (err) {
      if (terminalTarget() === target) error.set(String(err));
    } finally {
      if (terminalTarget() === target) loading.set(false);
    }
  };

  const closeTab = async (terminalId: string) => {
    const target = terminalTarget();
    try {
      await TerminalHost.close(terminalId);
      if (terminalTarget() !== target) return;
      batch(() => {
        const next = terminals().filter((t) => t.terminalId !== terminalId);
        terminals.set(next);
        if (activeId() === terminalId) activeId.set(next[0]?.terminalId ?? "");
      });
    } catch (err) {
      if (terminalTarget() === target) error.set(String(err));
    }
  };

  effect(() => {
    if (!props.open) return;
    const target = terminalTarget();
    let current = true;
    terminals.set([]);
    loading.set(true);
    error.set("");
    void TerminalHost.list(target.workspaceId, "").then(async (list) => {
      if (!current) return;
      const tabs = list.filter((t) => t.scope === target.scope && t.workspaceId === target.workspaceId && !t.sessionId && !t.repoName && t.alive);
      if (!tabs.length) tabs.push(await openTerminal(target, 1));
      if (!current) return;
      batch(() => {
        terminals.set(tabs);
        if (!tabs.some((t) => t.terminalId === activeId())) activeId.set(tabs[0].terminalId);
      });
    }).catch((err) => {
      if (current) error.set(String(err));
    }).finally(() => {
      if (current) loading.set(false);
    });
    return () => { current = false; };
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
        class="overflow-hidden rounded-xl border bg-[#0b0b0e] px-3 shadow-xl"
        style={{ ...paneBorderStyle("terminal"), borderColor: "#976824", width: Math.min(1140, windowSize().width - 32), height: Math.min(738, windowSize().height - 56) }}
      >
        <View class="h-12 shrink-0 flex-row items-center gap-2">
          <View role="toolbar" accessibilityLabel="Terminal scope" class="shrink-0 flex-row rounded-lg border border-[#252528] bg-[#151517] p-0.5">
            {(["workspace_root", "unspecified"] as const).map((value) => (
              <Button selected={terminalTarget().scope === value}
                disabled={value === "workspace_root" && !props.workspace} onPress={() => scope.set(value)}
                class="h-6 flex-row items-center gap-1.5 rounded-md px-2 hover:bg-[#222225] selected:bg-[#303033] disabled:opacity-45">
                {terminalTarget().scope === value
                  ? <View class="h-1.5 w-1.5 rounded-full bg-[#449871]" />
                  : <Icon name="terminal" size={11} color="#90909d" />}
                <Text class={terminalTarget().scope === value ? "text-[11px] text-[#f1f1f4]" : "text-[11px] text-[#93939f]"}>
                  {value === "workspace_root" ? "Workspace Root" : "Global (~)"}
                </Text>
              </Button>
            ))}
          </View>
          <View class="h-3 w-px bg-[#252528]" />
          <View class="min-w-0 flex-1">
            <Menu align="start" popupClass="rounded-lg border border-[#303037] bg-[#151518] p-1 shadow-xl" popupStyle={{ width: 220 }}
              trigger={
                <View role="button" accessibilityLabel={`Workspace terminal tab ${activeTerminal()?.label || activeId()}`}
                  class="h-6 flex-row items-center gap-1 rounded hover:bg-[#19191d]">
                  <Text class="min-w-0 line-clamp-1 font-mono text-[11px] text-[#797986]">{displayPath()}</Text>
                  <Icon name="chevron" size={10} color="#797986" />
                </View>
              }>
              {() => terminals().map((term) => (
                <MenuItem class="h-7 flex-row items-center gap-2 rounded px-2 hover:bg-[#252529]" onSelect={() => activeId.set(term.terminalId)}>
                  <Icon name={term.terminalId === activeId() ? "check" : "terminal"} size={11} />
                  <Text class="text-[11px] text-[#dddddf]">{term.label || term.terminalId}</Text>
                </MenuItem>
              ))}
              <MenuItem class="h-7 justify-center rounded px-2 hover:bg-[#252529]" disabled={loading()} onSelect={() => void openNewTab()}>
                <Text class="text-[11px] text-[#dddddf]">New workspace terminal tab</Text>
              </MenuItem>
              <MenuItem class="h-7 justify-center rounded px-2 hover:bg-[#252529]" disabled={!activeTerminal()} onSelect={() => void closeTab(activeId())}>
                <Text class="text-[11px] text-[#dddddf]">Close current tab</Text>
              </MenuItem>
            </Menu>
          </View>
          {terminalTarget().scope === "workspace_root" && props.defaultBranch && (
            <View accessibilityLabel="Default branch" class="h-5 max-w-[140px] flex-row items-center gap-1 rounded border border-[#252528] bg-[#151517] px-1.5">
              <Icon name="branch" size={10} color="#797986" />
              <Text class="line-clamp-1 font-mono text-[10px] text-[#93939f]">default {props.defaultBranch}</Text>
            </View>
          )}
          <Button accessibilityLabel="Clear terminal screen" class={toolbarButtonClass} disabled={!activeTerminal()}
            onPress={() => { termRef?.reset(); termRef?.focus(); }}>
            <Text class="text-[11px] text-[#d8d8e2]">Clear</Text>
          </Button>
          <IconButton label="Close terminal" icon="close" size={13} class="h-6 w-6 rounded-full bg-[#17171a]" onPress={props.onClose} />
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
                {loading() ? "Opening terminal…" : "No active terminal tab."}
              </Text>
              {!loading() && (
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

        <View class="h-10 shrink-0 flex-row items-center gap-1.5">
          {["ls -1", "git status", "pwd"].map((command) => (
            <Button class="h-5 justify-center rounded border border-[#252528] bg-[#151517] px-1.5 hover:bg-[#252529] disabled:opacity-45"
              disabled={status() !== "attached"}
              onPress={() => {
                void termRef?.sendText(command);
                termRef?.focus();
              }}>
              <Text class="font-mono text-[10px] text-[#9999a7]">{command}</Text>
            </Button>
          ))}
          <View class="flex-1" />
          <Text class="line-clamp-1 font-mono text-[10px] text-[#737380]">
            {isNeovimPreset() ? `⌃\\ ⌃n · ${formatShortcutHint(terminalEscapeKey())} exit` : "Session persists when hidden"}
          </Text>
          <Text class="rounded border border-[#252528] bg-[#151517] px-1 font-mono text-[10px] text-[#9999a7]">{keymap.label(terminalShortcut)}</Text>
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
      sessions.find((session) => session.scope === "workspace_root" && !session.sessionId && session.repoName === repoName && session.alive)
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
          class="min-h-0 min-w-0 flex-1 border border-transparent bg-[#0b0b0e]"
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

export function SessionTerminal(props: {
  open: boolean;
  workspaceId: string;
  session: SessionDto | null;
  onClose: () => void;
}) {
  const terminalsBySession = signal<Record<string, TerminalInfoDto[]>>({});
  const activeTabBySession = signal<Record<string, string>>({});
  const pendingSessions = signal(new Set<string>());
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
    if (!props.open || !props.session) return;
    return registerPane({
      id: "terminal",
      isVisible: () => props.open && Boolean(props.session),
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

  const sessionId = computed(() => props.session?.summary.sessionId ?? "");
  const sessionKey = computed(() => `${props.workspaceId}:${sessionId()}`);
  const loading = computed(() => pendingSessions().has(sessionKey()));
  const tabs = computed(() => terminalsBySession()[sessionKey()] ?? []);
  const activeTab = computed(() => {
    const chosen = activeTabBySession()[sessionKey()];
    return tabs().find((t) => t.terminalId === chosen) ?? tabs()[0];
  });
  const activeTerminalId = computed(() => activeTab()?.terminalId);
  const selectedRepoName = computed(() => activeTab()?.repoName ?? "");
  const readyRepos = computed(() => props.session?.repos.filter((repo) => repo.checkoutPhase === "ready") ?? []);
  const rootScope = computed(() => readyRepos().length ? "session_scoped" : "workspace_root");
  const rootLabel = computed(() => rootScope() === "workspace_root" ? "Workspace repositories" : "Session root");
  const activeRepoLock = computed(() => {
    const tab = activeTab();
    const session = props.session;
    if (!tab || !session) return undefined;
    if (tab.repoName) {
      return session.repos.find((r) => r.repoName === tab.repoName && !!r.writeLockAttemptId);
    }
    return session.repos.find((r) => !!r.writeLockAttemptId);
  });

  const withSessionTabs = async (operation: (wsId: string, tid: string, key: string) => Promise<void>) => {
    const wsId = props.workspaceId;
    const tid = sessionId();
    const key = sessionKey();
    if (!wsId || !tid || loading()) return;
    pendingSessions.update((prev) => new Set(prev).add(key));
    error.set("");
    try {
      await operation(wsId, tid, key);
    } catch (err) {
      if (sessionKey() === key) error.set(String(err));
    } finally {
      pendingSessions.update((prev) => {
        const next = new Set(prev);
        next.delete(key);
        return next;
      });
    }
  };

  const activateTab = (key: string, tab: TerminalInfoDto) => {
    activeTabBySession.update((prev) => ({ ...prev, [key]: tab.terminalId }));
  };

  const createSessionTab = (wsId: string, tid: string, repoName: string, index: number) =>
    TerminalHost.open("session_scoped", wsId, tid, repoName, "", 100, 24, `${repoName || "session"} #${index}`);

  const openSessionTab = (repoName: string) =>
    withSessionTabs(async (wsId, tid, key) => {
      const currentTabs = terminalsBySession()[key] ?? [];
      const labelPrefix = `${repoName || "session"} #`;
      let index = currentTabs.length + 1;
      while (currentTabs.some((tab) => tab.label === `${labelPrefix}${index}`)) index++;
      const created = await createSessionTab(wsId, tid, repoName, index);
      batch(() => {
        terminalsBySession.update((prev) => ({ ...prev, [key]: [...(prev[key] ?? []), created] }));
        activateTab(key, created);
      });
    });

  const selectRepo = (repoName: string) => {
    const current = activeTab();
    const expectedScope = repoName ? "session_scoped" : rootScope();
    if (current?.alive && current.repoName === repoName && current.scope === expectedScope) return;
    const existing = tabs().find((tab) => tab.alive && tab.repoName === repoName && tab.scope === expectedScope);
    if (existing) {
      error.set("");
      activateTab(sessionKey(), existing);
    } else {
      void openSessionTab(repoName);
    }
  };

  const closeSessionTab = (terminalId: string) =>
    withSessionTabs(async (_wsId, _tid, key) => {
      await TerminalHost.close(terminalId);
      terminalsBySession.update((prev) => ({
        ...prev,
        [key]: (prev[key] ?? []).filter((tab) => tab.terminalId !== terminalId),
      }));
    });

  effect(() => {
    if (!props.open || !props.workspaceId || !sessionId()) return;
    void untracked(() => withSessionTabs(async (wsId, tid, key) => {
      const list = await TerminalHost.list(wsId, tid);
      if (sessionKey() !== key) return;
      const live = list.filter((tab) => tab.sessionId === tid && tab.alive);
      const previous = (terminalsBySession()[key] ?? []).find((tab) => tab.terminalId === activeTabBySession()[key]);
      const eligible = live.filter((tab) => tab.repoName
        ? readyRepos().some((repo) => repo.repoName === tab.repoName)
        : tab.scope === rootScope());
      const existing = eligible.find((tab) => tab.terminalId === previous?.terminalId) ?? eligible[0];
      const selected = existing ?? await createSessionTab(wsId, tid, "", live.length + 1);
      const available = existing ? live : [...live, selected];
      batch(() => {
        terminalsBySession.update((prev) => ({ ...prev, [key]: available }));
        activateTab(key, selected);
      });
    }));
  });

  const visible = computed(() => props.open && !!props.session);

  return (
    <>
      {visible() && (
        <TerminalPaneContainer
          accessibilityLabel="Session terminal panel"
          class="min-h-0 min-w-0 flex-1 border border-transparent bg-[#0e0e11]"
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
                  accessibilityLabel="Session terminal repository"
                  class="h-[26px] shrink-0 flex-row items-center gap-1.5 rounded-md border border-[#2d2d33] bg-[#17171b] px-2 hover:bg-[#232329]"
                >
                  <Icon name="terminal" size={12} />
                  <Text class="font-mono text-[11px] text-[#eeeef2]">
                    {selectedRepoName() || (activeTab()?.scope === "workspace_root" ? "Workspace repositories" : rootLabel())}
                  </Text>
                  <Icon name="chevron" size={10} />
                </View>
              }
            >
              <MenuItem
                accessibilityLabel={`Terminal repository: ${rootLabel()}`}
                role="menuitemradio"
                checked={!selectedRepoName() && activeTab()?.scope === rootScope()}
                class="relative h-7 flex-row items-center gap-2 rounded-md px-2 pr-6 hover:bg-[#202026]"
                indicatorClass="absolute right-2"
                indicator={<View>{!selectedRepoName() && activeTab()?.scope === rootScope() && <Icon name="check" size={11} color="#62c99d" />}</View>}
                disabled={loading()}
                onSelect={() => selectRepo("")}
              >
                <Icon name="folder" size={11} />
                <Text class="font-mono text-[11px] text-[#dedee6]">{rootLabel()}</Text>
              </MenuItem>
              {readyRepos().map((repo) => (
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
                      accessibilityLabel={`Session terminal tab ${tab.label || tab.terminalId}`}
                      selected={selected()}
                      onPress={() => activateTab(sessionKey(), tab)}
                      class={tabClass}
                    >
                      <Text class={`font-mono text-[11px] ${selected() ? "text-[#f1f1f4]" : "text-[#9595a3]"}`}>
                        {tab.label || tab.terminalId.slice(0, 8)}
                      </Text>
                    </Button>
                    <Button
                      accessibilityLabel={`Close session terminal tab ${tab.label || tab.terminalId}`}
                      disabled={loading()}
                      onPress={() => void closeSessionTab(tab.terminalId)}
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
                accessibilityLabel="Session terminal agent lock badge"
                class="shrink-0 flex-row items-center gap-1 rounded border border-[#62451e] bg-[#292014] px-1.5 py-0.5"
              >
                <Icon name="lock" size={10} color="#e9b343" />
                <Text class="font-mono text-[10px] text-[#efc15e]">
                  Agent lock · {activeRepoLock()!.repoName}
                </Text>
              </View>
            )}

            <Button
              accessibilityLabel="New session terminal tab"
              disabled={loading()}
              onPress={() => void openSessionTab(selectedRepoName())}
              class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-[#2d2d35] bg-[#17171d] px-2 hover:bg-[#23232b] disabled:opacity-45"
            >
              <Icon name="plus" size={10} color="#62c99d" />
              <Text class="text-[10.5px] text-[#d8d8e2]">Tab</Text>
            </Button>

            <Text class="shrink-0 font-mono text-[10px] text-[#808090]">{status()}</Text>
            <IconButton label="Close session terminal" icon="close" size={13} class="h-6 w-6" onPress={props.onClose} />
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
              const key = sessionKey();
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
                    terminalsBySession.update((prev) => ({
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
                  <Text class="text-xs text-[#8a8a98]">No active session terminal tab.</Text>
                  <Button
                    accessibilityLabel="Open session terminal"
                    disabled={loading()}
                    onPress={() => void openSessionTab(selectedRepoName())}
                    class="h-7 items-center justify-center rounded-md border border-[#30303a] bg-[#1a1a22] px-3 hover:bg-[#242430]"
                  >
                    <Text class="text-[11.5px] text-[#ededf2]">Open Session Shell</Text>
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
