import { createSessionCommands } from "./SessionCommands";
import type { SidebarSlot } from "./workspaceUI";
import { homedir } from "os";
import { Scroll, View, batch, cleanup, computed, effect, keymap, platform, signal, untracked, windowSize } from "nsh";
import { titleBar } from "nsh/desktop";
import { Text, scaleFont } from "./fontScale";
import { Button, Dialog, Menu, MenuItem } from "nsh/base";
import {
  GhosttyTerminal,
  TerminalHost,
  type GhosttyTerminalRef,
  type SessionDto,
  type TerminalInfoDto,
  WorkspaceHost,
  type WorkspaceDto,
  type WorkspaceRepoDto,
} from "devcroft-next/native";
import { Icon, IconButton, StatusDot, glassStyle } from "./workspaceUI";
import {
  activePane,
  escapeTerminalToNormal,
  formatShortcutHint,
  isNeovimPreset,
  navigationMode,
  registerFocusedTerminal,
  registerShortcutScope,
  sessionTerminalShortcut,
  setTerminalEscapePending,
  terminalEscapeKey,
  unregisterFocusedTerminal,
  type StatusBarShortcut,
} from "./navigation/navigationStore";
import { paneBorderStyle, registerPane } from "./navigation/paneRegistry";

function bracketPairLabel(prevChord: string, nextChord: string): string {
  const prev = keymap.label(prevChord);
  const next = keymap.label(nextChord);
  if (prev.endsWith("[") && next.endsWith("]") && prev.slice(0, -1) === next.slice(0, -1)) {
    return `${prev.slice(0, -1)}[/]`;
  }
  return `${prev}/${next}`;
}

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
  workspace: WorkspaceDto | null;
  repos: WorkspaceRepoDto[];
  onClose: () => void;
}) {
  const workspaceId = computed(() => props.workspace?.summary.workspaceId ?? "");
  const selection = signal<{ workspaceId: string; repo: string | null; sessionId: string; branch: string }>();
  const selected = () => selection()?.workspaceId === workspaceId() ? selection() : undefined;
  const globalShell = () => selected()?.repo === null || !workspaceId();
  const repo = computed(() => {
    if (globalShell() || selected()?.repo === "") return undefined;
    return props.repos.find((r) => r.repoName === selected()?.repo) ?? props.repos[0];
  });
  const repoName = computed(() => repo()?.repoName ?? "");
  const choose = (name: string | null, sessionId = "", branch = "") => {
    selection.set({ workspaceId: workspaceId(), repo: name, sessionId, branch });
  };
  const terminalTarget = computed(() => {
    const sessionId = selected()?.repo === repoName() ? selected()?.sessionId ?? "" : "";
    return {
      workspaceId: globalShell() ? "" : workspaceId(),
      sessionId,
      repoName: repoName(),
      scope: globalShell() ? "unspecified" : sessionId ? "session_scoped" : "workspace_root",
      cwd: globalShell() ? homedir() : "",
    };
  });

  const menu = signal<"repo" | "branch" | null>(null);
  const sessions = signal<SessionDto[]>([]);
  const fetching = signal(false);
  const failed = signal(false);
  effect(() => {
    if (!props.open) {
      sessions.set([]);
      menu.set(null);
      return;
    }
    if (!menu()) return;
    const ws = props.workspace;
    if (!ws) return;
    let current = true;
    fetching.set(true);
    failed.set(false);
    const ready = ws.sessions.filter((s) => s.checkoutReadyCount && s.cleanupPhase === "active");
    // getSession also runs Git checks. Reuse unchanged sessions between the two menus.
    const cached = new Map(untracked(() => sessions()).map((s) => [s.summary.sessionId, s]));
    void Promise.all(ready.map(async (s) => {
      const previous = cached.get(s.sessionId);
      if (previous?.summary.workspaceId === ws.summary.workspaceId && previous.summary.updatedAtMs === s.updatedAtMs) {
        return previous;
      }
      try {
        return await WorkspaceHost.getSession(ws.summary.workspaceId, s.sessionId);
      } catch {
        if (current) failed.set(true);
      }
    })).then((results) => {
      if (!current) return;
      sessions.set(results.filter((s): s is SessionDto => !!s));
      fetching.set(false);
    });
    return () => { current = false; };
  });
  const checkouts = computed(() => sessions().flatMap((session) =>
    session.summary.workspaceId === workspaceId()
      ? session.repos.filter((r) => r.checkoutPhase === "ready").map((r) => ({ ...r, session: session.summary }))
      : []));
  const branches = computed(() => checkouts().filter((r) => r.workspaceRepoId === repo()?.workspaceRepoId));
  const canonical = () => repo()?.defaultBranch || "Canonical";
  const menuClass = "rounded-[10px] border border-[#ffffff26] bg-[#191b22] p-1.5 shadow-xl";
  const heading = "px-1.5 py-1 text-[10px] font-medium tracking-[0.7px] text-[#818397]";
  const triggerClass = "h-[30px] min-w-0 max-w-[30%] flex-row items-center gap-1.5 rounded-lg border border-[#ffffff18] bg-[#1d1e23] px-2 hover:bg-[#292a30]";
  const option = (active: boolean) => `min-h-7 flex-row items-center gap-1.5 rounded-lg px-1.5 py-1 hover:bg-[#ffffff14] focus:bg-[#ffffff14] ${active ? "bg-[#ffffff19]" : ""}`;
  const label = "min-w-0 flex-1 line-clamp-1 font-mono text-[11.5px] text-[#e7e7ef]";
  const hint = "font-mono text-[10px] text-[#85889b]";
  const terminals = signal<TerminalInfoDto[]>([]);
  const activeId = signal<string>("");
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
    if (!cwd) return "";
    return cwd === home || cwd.startsWith(home + "/") ? "~" + cwd.slice(home.length) : cwd;
  });

  const openTerminal = (target: ReturnType<typeof terminalTarget>, index: number) =>
    TerminalHost.open(target.scope, target.workspaceId, target.sessionId, target.repoName, target.cwd, 110, 32,
      `${target.repoName || (target.workspaceId ? "ws" : "global")}-${index}`);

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

  const removeTab = (terminalId: string) => {
    batch(() => {
      const next = terminals().filter((t) => t.terminalId !== terminalId);
      terminals.set(next);
      if (activeId() === terminalId) activeId.set(next[0]?.terminalId ?? "");
    });
  };

  const closeTab = async (terminalId: string) => {
    const target = terminalTarget();
    try {
      await TerminalHost.close(terminalId);
      if (terminalTarget() !== target) return;
      removeTab(terminalId);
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
    void TerminalHost.list(target.workspaceId, target.sessionId).then(async (list) => {
      if (!current) return;
      const tabs = list.filter((t) => t.scope === target.scope && t.workspaceId === target.workspaceId
        && t.sessionId === target.sessionId && t.repoName === target.repoName && t.alive
        && (!target.cwd || (t.cwd === target.cwd && t.label.startsWith("global-"))));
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

  const repoOptions = computed(() => [...props.repos.map((r) => r.repoName), "", null]);
  const cycleRepo = (delta: 1 | -1) => {
    const options = repoOptions();
    if (options.length <= 1) return;
    const idx = Math.max(0, options.indexOf(globalShell() ? null : repoName()));
    choose(options[(idx + delta + options.length) % options.length]);
  };
  const cycleTab = (delta: 1 | -1) => {
    const list = terminals();
    if (list.length <= 1) return;
    const idx = Math.max(0, list.findIndex((t) => t.terminalId === activeId()));
    const next = list[(idx + delta + list.length) % list.length];
    if (next) activeId.set(next.terminalId);
  };

  effect(() => {
    if (!props.open) return;
    const unregScope = registerShortcutScope({
      id: "workspace-terminal",
      allowGlobalActions: ["workspace.terminal"],
      shortcuts: () => {
        const left: StatusBarShortcut[] = [];
        if (repoOptions().length > 1) {
          left.push({ key: bracketPairLabel("mod+shift+[", "mod+shift+]"), label: "Repo" });
        }
        left.push({ key: keymap.label("mod+t"), label: "New tab" });
        if (terminals().length > 1) {
          left.push({ key: bracketPairLabel("mod+alt+[", "mod+alt+]"), label: "Tab" });
        }
        if (activeTerminal()) {
          left.push(
            { key: keymap.label("mod+shift+w"), label: "Close tab" },
            { key: keymap.label("mod+shift+k"), label: "Clear" },
          );
        }
        const right: StatusBarShortcut[] = [];
        if (navigationMode() === "terminal") {
          right.push({ key: formatShortcutHint(terminalEscapeKey()), label: "Exit" });
        } else {
          right.push({ key: "esc", label: "Close" });
        }
        right.push({ key: keymap.label(terminalShortcut), label: "Close" });
        return { left, right };
      },
    });
    const unbindKeys = keymap.bind(
      {
        "mod+shift+[": () => cycleRepo(-1),
        "mod+shift+]": () => cycleRepo(1),
        "mod+t": () => { void openNewTab(); },
        "mod+alt+[": () => cycleTab(-1),
        "mod+alt+]": () => cycleTab(1),
        "mod+shift+w": () => {
          const current = activeTerminal();
          if (current) void closeTab(current.terminalId);
        },
        "mod+shift+k": () => {
          if (activeTerminal()) {
            termRef?.reset();
            termRef?.focus();
          }
        },
      },
      { when: "always", overFocused: true },
    );
    return () => {
      unregScope();
      unbindKeys();
    };
  });

  return (
    <Dialog
      accessibilityLabel="Workspace Terminal"
      open={props.open}
      animation="fade"
      class="absolute inset-0"
      backdropClass="bg-[#00000099]"
      onOpen={() => termRef?.focus()}
      onOpenChange={({ open }) => { if (!open) props.onClose(); }}
    >
      <View
        class="absolute overflow-hidden rounded-[18px] border bg-[#0d0e10] shadow-2xl"
        style={{
          ...paneBorderStyle("terminal"),
          borderColor: "#ffffff28",
          top: platform.os === "macos" ? Math.max(52, titleBar().height) : 12,
          bottom: 12,
          left: 10,
          right: 10,
        }}
      >
        <View class="h-12 shrink-0 flex-row items-center gap-1.5 border-b border-[#24252a] bg-[#111217] px-3">
          <Menu align="start" offset={6} popupClass={menuClass} popupStyle={{ ...glassStyle, width: 264 }}
            onOpenChange={({ open }) => menu.set(open ? "repo" : null)}
            trigger={<View role="button" accessibilityLabel="Workspace terminal repository" class={triggerClass}>
              <Icon name={globalShell() ? "terminal" : "folder"} size={12} color="#60a5fa" />
              <Text class="min-w-0 shrink line-clamp-1 font-mono text-[12px] text-dev-foreground">{repoName() || (globalShell() ? "Global Shell" : "Workspace Root")}</Text>
              <View class={menu() === "repo" ? "rotate-180" : ""}><Icon name="chevron" size={10} /></View>
            </View>}>
            {props.repos.length > 0 && <Text class={heading}>REPOSITORIES</Text>}
            {() => props.repos.map((r) => {
              const active = repoName() === r.repoName;
              const count = checkouts().filter((c) => c.workspaceRepoId === r.workspaceRepoId).length;
              return (
                <MenuItem accessibilityLabel={`Terminal repository: ${r.repoName}`} class={option(active)} onSelect={() => choose(r.repoName)}>
                  <Icon name="folder" size={11} color="#60a5fa" />
                  <Text class={label}>{r.repoName}</Text>
                  {count > 0 && <Text class={hint}>+{count}</Text>}
                  {active && <Icon name="check" size={11} color="#34d399" />}
                </MenuItem>
              );
            })}
            <View class="my-1 h-px bg-[#ffffff14]" />
            <Text class={heading}>SCOPES</Text>
            {workspaceId() && (
              <MenuItem class={option(!repo() && !globalShell())} onSelect={() => choose("")}>
                <StatusDot color="#10b981" />
                <Text class="flex-1 text-[12px] text-[#dddddf]">Workspace Root</Text>
                <Text class={hint}>repos/</Text>
              </MenuItem>
            )}
            <MenuItem class={option(globalShell())} onSelect={() => choose(null)}>
              <Icon name="terminal" size={11} />
              <Text class="flex-1 text-[12px] text-[#dddddf]">Global Shell</Text>
              <Text class={hint}>~</Text>
            </MenuItem>
          </Menu>
          {repo() && (
            <Menu align="start" offset={6} popupClass={menuClass} popupStyle={{ ...glassStyle, width: 310 }}
              onOpenChange={({ open }) => menu.set(open ? "branch" : null)}
              trigger={<View role="button" accessibilityLabel="Workspace terminal checkout" class={triggerClass}>
                <Icon name="branch" size={12} color="#34d399" />
                <Text class="min-w-0 shrink line-clamp-1 font-mono text-[12px] text-dev-foreground">
                  {terminalTarget().sessionId ? selected()?.branch : canonical()}
                </Text>
                <View class={menu() === "branch" ? "rotate-180" : ""}><Icon name="chevron" size={10} /></View>
              </View>}>
              <Text class={heading}>CANONICAL</Text>
              <MenuItem class={option(!terminalTarget().sessionId)} onSelect={() => choose(repoName())}>
                <Icon name="branch" size={11} color="#34d399" />
                <Text class={label}>{canonical()}</Text>
                <Text class={hint}>default</Text>
                {!terminalTarget().sessionId && <Icon name="check" size={11} color="#34d399" />}
              </MenuItem>
              <View class="my-1 h-px bg-[#ffffff14]" />
              <Text class={heading}>SESSION CHECKOUTS</Text>
              {() => branches().map((r) => {
                const active = terminalTarget().sessionId === r.session.sessionId;
                const branch = r.branchName || "detached";
                return (
                  <MenuItem accessibilityLabel={`Terminal checkout: ${r.session.title}`} class={option(active)}
                    onSelect={() => choose(repoName(), r.session.sessionId, branch)}>
                    <Icon name="branch" size={11} color="#60a5fa" />
                    <View class="min-w-0 flex-1 gap-1 py-0.5">
                      <Text class="line-clamp-1 font-mono text-[11.5px] text-[#dddddf]">{branch}</Text>
                      <Text class="line-clamp-1 text-[10.5px] text-[#85889b]">{r.session.title}</Text>
                    </View>
                    {!!r.writeLockAttemptId && <Icon name="lock" size={11} color="#fbbf24" />}
                    {active && <Icon name="check" size={11} color="#34d399" />}
                  </MenuItem>
                );
              })}
              {(failed() || !branches().length) && <Text class="px-2 py-1 text-[11px] text-dev-caption">
                {fetching() ? "Loading checkouts…" : failed() ? "Some checkouts could not be loaded." : "No session checkouts"}
              </Text>}
            </Menu>
          )}
          <View class="h-3 w-px bg-[#252528]" />
          <View class="min-w-0 flex-1">
            <Menu align="start" popupClass="rounded-lg border border-[#303037] bg-[#151518] p-1 shadow-xl" popupStyle={{ width: 220 }}
              trigger={
                <View role="button" accessibilityLabel={`Workspace terminal tab ${activeTerminal()?.label || activeId()}`}
                  class="h-6 flex-row items-center gap-1 rounded hover:bg-[#19191d]">
                  <Text class="min-w-0 line-clamp-1 font-mono text-[11px] text-[#797986]">{displayPath()}</Text>
                </View>
              }>
              {() => terminals().map((term) => (
                <MenuItem class="h-7 flex-row items-center gap-2 rounded px-2 hover:bg-dev-selected" onSelect={() => activeId.set(term.terminalId)}>
                  <Icon name={term.terminalId === activeId() ? "check" : "terminal"} size={11} />
                  <Text class="text-[11px] text-[#dddddf]">{term.label || term.terminalId}</Text>
                </MenuItem>
              ))}
              <MenuItem class="h-7 justify-center rounded px-2 hover:bg-dev-selected" disabled={loading()} onSelect={() => void openNewTab()}>
                <Text class="text-[11px] text-[#dddddf]">New workspace terminal tab</Text>
              </MenuItem>
              <MenuItem class="h-7 justify-center rounded px-2 hover:bg-dev-selected" disabled={!activeTerminal()} onSelect={() => void closeTab(activeId())}>
                <Text class="text-[11px] text-[#dddddf]">Close current tab</Text>
              </MenuItem>
            </Menu>
          </View>
          <Button accessibilityLabel="Clear terminal screen" class="h-7 justify-center rounded-md px-2 hover:bg-[#ffffff0d]" disabled={!activeTerminal()}
            onPress={() => { termRef?.reset(); termRef?.focus(); }}>
            <Text class="text-[11px] text-[#9396a6]">Clear</Text>
          </Button>
          <Button accessibilityLabel="Close terminal" class="h-7 flex-row items-center gap-1 rounded-lg border border-[#ffffff18] bg-[#1d1e23] px-2 hover:bg-[#292a30]" onPress={props.onClose}>
            <Text class={hint}>Esc</Text>
            <Icon name="close" size={11} />
          </Button>
        </View>

        {error() ? (
          <View class="shrink-0 border-b border-[#5f3134] bg-[#241315] px-3 py-1.5">
            <Text role="alert" class="text-[11px] text-dev-error-label">{error()}</Text>
          </View>
        ) : null}

        <View
          class="min-h-0 flex-1 p-3"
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
              fontSize={scaleFont(12)}
              lineHeight={scaleFont(20)}
              scrollback={2000}
              neovimEscape={isNeovimPreset()}
              onEscapePendingChange={({ pending }) => setTerminalEscapePending(pending)}
              onTerminalEscape={() => escapeTerminalToNormal()}
              onStatusChange={({ status: next }) => {
                if (next === "attached" && termRef) {
                  termRef.focus();
                  registerFocusedTerminal(termRef, undefined, props.onClose);
                }
              }}
              onExit={removeTab.bind(null, activeTerminal()!.terminalId)}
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
                  class="h-7 items-center justify-center rounded-md border border-[#30303a] bg-dev-card px-3 hover:bg-[#242430]"
                >
                  <Text class="text-[11.5px] text-dev-foreground">Open Shell</Text>
                </Button>
              )}
            </View>
          )}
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
  const terminalFocused = signal(false);
  const pending = new Map<string, Promise<TerminalInfoDto>>();
  let termRef: GhosttyTerminalRef | undefined;
  cleanup(() => {
    if (termRef) unregisterFocusedTerminal(termRef);
  });
  effect(() => {
    if (!props.open) {
      terminalFocused.set(false);
      if (termRef) unregisterFocusedTerminal(termRef);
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

  const clearAction = {
    chord: "mod+shift+k",
    label: "Clear",
    canRun: () => Boolean(activeSession()),
    run: () => {
      if (activeSession()) termRef?.reset();
    },
  };

  effect(() => {
    if (!props.open || !(terminalFocused() || (activePane() === "terminal" && navigationMode() === "terminal"))) return;
    return keymap.bind(
      {
        [clearAction.chord]: clearAction.run,
      },
      { when: "always", overFocused: true },
    );
  });

  effect(() => {
    if (!props.open || activePane() !== "terminal" || navigationMode() !== "terminal") return;
    return registerShortcutScope({
      id: "repository-terminal",
      blocksGlobal: false,
      shortcuts: () => ({
        left: clearAction.canRun() ? [{ key: keymap.label(clearAction.chord), label: clearAction.label }] : [],
        right: [
          { key: formatShortcutHint(terminalEscapeKey()), label: "Normal" },
          { key: keymap.label(sessionTerminalShortcut), label: "Hide" },
        ],
      }),
    });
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
          class="min-h-0 min-w-0 flex-1 border border-transparent bg-dev-field"
        >
          <View class="h-8 shrink-0 flex-row items-center gap-2 border-b border-[#24242a] bg-[#111115] px-3">
            <Icon name="terminal" size={12} color="#858594" />
            <Text class="shrink-0 font-mono text-[11px] font-medium text-dev-foreground">{props.repoName || "Workspace Root"}</Text>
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
            <Text role="alert" class="px-3 py-2 text-[11px] text-dev-error-label">{error()}</Text>
          )}
          <View
            class="min-h-0 flex-1"
            onFocusIn={() => {
              terminalFocused.set(true);
              if (termRef) registerFocusedTerminal(termRef, "editor-code");
            }}
            onFocusOut={() => {
              terminalFocused.set(false);
              if (termRef) unregisterFocusedTerminal(termRef);
            }}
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
                      terminalFocused.set(true);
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
  requestedRepo?: string;
  onSidebar?: (slot: SidebarSlot | null, owner?: SidebarSlot) => void;
  chatOpen?: boolean;
  onToggleChat?: () => void;
  onAsk?: (text: string) => void;
  open: boolean;
  workspaceId: string;
  session: SessionDto | null;
  onClose: () => void;
}) {
  const sheet = !!props.onSidebar;
  const terminalFocused = signal(false);
  const cwd = signal("");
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
        if (!live()) { commands.focus(); return; }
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
  const commands = createSessionCommands({
    send: (text) => status() === "attached" && termRef ? termRef.sendText(text) : Promise.resolve(false),
    ask: (text) => props.onAsk?.(text),
    setCwd: (path) => cwd.set(path),
    fail: (message) => error.set(message),
  });
  const Transcript = commands.Transcript;
  const live = () => !sheet || commands.live();
  const clear = () => {
    commands.clear();
    termRef?.reset();
  };
  effect(() => {
    if (!sheet) return;
    const tab = activeTab();
    cwd.set(tab?.cwd ?? "");
    commands.switchTerminal(tab?.terminalId ?? "");
  });
  effect(() => {
    if (!sheet || !props.open) return;
    if (!terminalFocused()) return;
    return keymap.bind({
      "mod+k": clear,
      ...(!live() ? { "escape": props.onClose } : {}),
    }, { when: "always", overFocused: true });
  });
  const selectedRepoName = computed(() => activeTab()?.repoName ?? "");
  const readyRepos = computed(() => props.session?.repos.filter((repo) => repo.checkoutPhase === "ready") ?? []);
  const defaultRepo = computed(() => (readyRepos().find((repo) => repo.modified) ?? readyRepos()[0])?.repoName ?? "");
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
    TerminalHost.open("session_scoped", wsId, tid, repoName, "", 100, 24, `${repoName || "workspace"} #${index}`);

  const openSessionTab = (repoName: string) =>
    withSessionTabs(async (wsId, tid, key) => {
      const currentTabs = terminalsBySession()[key] ?? [];
      const labelPrefix = `${repoName || "workspace"} #`;
      let index = currentTabs.length + 1;
      while (currentTabs.some((tab) => tab.label === `${labelPrefix}${index}`)) index++;
      const created = await createSessionTab(wsId, tid, repoName, index);
      batch(() => {
        terminalsBySession.update((prev) => ({ ...prev, [key]: [...(prev[key] ?? []), created] }));
        activateTab(key, created);
      });
    });

  const selectRepo = (repoName: string) => {
    if (commands.running()) return;
    const current = activeTab();
    if (current?.alive && current.repoName === repoName) return;
    const existing = tabs().find((tab) => tab.alive && tab.repoName === repoName);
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
    const requested = props.requestedRepo;
    void untracked(() => withSessionTabs(async (wsId, tid, key) => {
      const list = await TerminalHost.list(wsId, tid);
      if (sessionKey() !== key) return;
      const live = list.filter((tab) => tab.sessionId === tid && tab.alive);
      const previous = (terminalsBySession()[key] ?? []).find((tab) => tab.terminalId === activeTabBySession()[key]);
      const eligible = live.filter((tab) => tab.repoName
        ? readyRepos().some((repo) => repo.repoName === tab.repoName)
        : !defaultRepo() && tab.scope === "workspace_root");
      const target = requested && readyRepos().some((repo) => repo.repoName === requested) ? requested : undefined;
      const existing = target ? eligible.find((tab) => tab.repoName === target)
        : eligible.find((tab) => tab.terminalId === previous?.terminalId) ?? eligible.find((tab) => tab.repoName === defaultRepo());
      const selected = existing ?? await createSessionTab(wsId, tid, target ?? defaultRepo(), eligible.length + 1);
      const available = existing ? eligible : [...eligible, selected];
      batch(() => {
        terminalsBySession.update((prev) => ({ ...prev, [key]: available }));
        activateTab(key, selected);
      });
    }));
  });

  const visible = computed(() => props.open && !!props.session);

  const cycleRepo = (delta: 1 | -1) => {
    const repos = readyRepos();
    if (repos.length <= 1) return;
    const currentName = selectedRepoName() || defaultRepo();
    const idx = Math.max(0, repos.findIndex((r) => r.repoName === currentName));
    const next = repos[(idx + delta + repos.length) % repos.length];
    if (next) selectRepo(next.repoName);
  };

  const cycleTab = (delta: 1 | -1) => {
    const list = tabs();
    if (list.length <= 1) return;
    const idx = Math.max(0, list.findIndex((t) => t.terminalId === activeTerminalId()));
    const next = list[(idx + delta + list.length) % list.length];
    if (next) activateTab(sessionKey(), next);
  };


  effect(() => {
    if (sheet || !visible() || !(terminalFocused() || (activePane() === "terminal" && navigationMode() === "terminal"))) return;
    const unbindKeys = keymap.bind(
      {
        "mod+shift+[": () => cycleRepo(-1),
        "mod+shift+]": () => cycleRepo(1),
        "mod+t": () => { void openSessionTab(selectedRepoName() || defaultRepo()); },
        "mod+alt+[": () => cycleTab(-1),
        "mod+alt+]": () => cycleTab(1),
        "mod+shift+w": () => {
          const id = activeTerminalId();
          if (id) void closeSessionTab(id);
        },
      },
      { when: "always", overFocused: true },
    );
    return unbindKeys;
  });

  effect(() => {
    if (!visible() || activePane() !== "terminal" || navigationMode() !== "terminal") return;
    return registerShortcutScope({
      id: "session-terminal",
      blocksGlobal: false,
      shortcuts: () => {
        const left: StatusBarShortcut[] = [];
        if (readyRepos().length > 1) {
          left.push({ key: bracketPairLabel("mod+shift+[", "mod+shift+]"), label: "Repo" });
        }
        left.push({ key: keymap.label("mod+t"), label: "New tab" });
        if (tabs().length > 1) {
          left.push({ key: bracketPairLabel("mod+alt+[", "mod+alt+]"), label: "Tab" });
        }
        if (activeTerminalId()) {
          left.push({ key: keymap.label("mod+shift+w"), label: "Close tab" });
        }
        return {
          left,
          right: [
            { key: formatShortcutHint(terminalEscapeKey()), label: "Normal" },
            { key: keymap.label(sessionTerminalShortcut), label: "Hide" },
          ],
        };
      },
    });
  });

  const RepositoryPicker = () => (
    <Menu
      align="start"
      offset={4}
      popupClass="rounded-lg border border-[#303037] bg-[#151518] p-1 shadow-xl"
      popupStyle={{ width: 220 }}
      trigger={
        <View
          role="button"
          accessibilityLabel="Session terminal repository"
          class={sheet ? "h-7 min-w-0 shrink flex-row items-center gap-1.5 rounded-md px-1 hover:bg-[#232329]" : "h-[26px] shrink-0 flex-row items-center gap-1.5 rounded-md border border-[#2d2d33] bg-[#17171b] px-2 hover:bg-[#232329]"}
        >
          <Icon name={sheet ? activeRepoLock() ? "lock" : "folder" : "terminal"} size={12} color={sheet && activeRepoLock() ? "#efb742" : undefined} />
          <Text class="min-w-0 shrink line-clamp-1 font-mono text-[12px] font-medium text-[#eeeef2]">
            {selectedRepoName() || defaultRepo() || "Workspace repositories"}
          </Text>
          <Icon name="chevron" size={10} />
        </View>
      }
    >
      {readyRepos().map((repo) => (
        <MenuItem
          accessibilityLabel={`Terminal repository: ${repo.repoName}`}
          role="menuitemradio"
          checked={selectedRepoName() === repo.repoName}
          class="relative h-7 flex-row items-center gap-2 rounded-md px-2 pr-6 hover:bg-[#202026]"
          indicatorClass="absolute right-2"
          indicator={<View>{selectedRepoName() === repo.repoName && <Icon name="check" size={11} color="#62c99d" />}</View>}
          disabled={loading() || commands.running()}
          onSelect={() => selectRepo(repo.repoName)}
        >
          <Icon name={repo.writeLockAttemptId ? "lock" : "folder"} size={11} color={repo.writeLockAttemptId ? "#eaa735" : undefined} />
          <Text class="font-mono text-[11px] text-dev-body">{repo.repoName}</Text>
        </MenuItem>
      ))}
    </Menu>
  );

  const repo = () => readyRepos().find((item) => item.repoName === (selectedRepoName() || defaultRepo()));
  const Toolbar = () => (
    <View accessibilityLabel="Session terminal toolbar" class="h-12 shrink-0 flex-row items-center gap-2 border-b border-dev-divider bg-[#111217] px-3">
      <View class="min-w-0 flex-1 flex-row items-center gap-1.5 overflow-hidden">
        <RepositoryPicker />
        {windowSize().width >= 980 && repo() && (
          <View class="min-w-0 shrink flex-row items-center gap-1">
            <Icon name="branch" size={11} />
            <Text class="min-w-0 shrink line-clamp-1 font-mono text-[11px] text-dev-muted">
              {repo()!.baseRef.replace(/^(refs\/heads\/|refs\/remotes\/origin\/|origin\/)/, "")} → {repo()!.branchName}
            </Text>
          </View>
        )}
        {windowSize().width >= 800 && (
          <View class="min-w-0 flex-1 flex-row items-center gap-1">
            {activeRepoLock() && <Icon name="lock" size={10} color="#efb742" />}
            <Text class="min-w-0 shrink line-clamp-1 text-[11px] text-[#efb742]">{props.session?.summary.title}</Text>
          </View>
        )}
      </View>
      <View class="flex-row items-center gap-1.5">
        <Icon name="terminal" size={13} />
        <Text class="text-[12px] font-medium text-dev-body">Session Terminal</Text>
      </View>
      <View class="min-w-0 flex-1 flex-row items-center justify-end gap-1.5">
        <Button accessibilityLabel="Toggle terminal chat" selected={props.chatOpen} onPress={props.onToggleChat}
          class="h-7 flex-row items-center gap-1 rounded-lg border border-[#313137] bg-[#1d1e22] px-2 selected:bg-[#303034]">
          <Icon name="panelRight" size={12} /><Text class="text-[11px] text-dev-body">Chat</Text>
        </Button>
        <Button accessibilityLabel="Close session tools" onPress={props.onClose} class="h-7 flex-row items-center gap-1 rounded-lg border border-dev-divider bg-[#1d1e22] px-2">
          <Text class="font-mono text-[10px] text-dev-muted">Esc</Text><Icon name="close" size={11} />
        </Button>
      </View>
    </View>
  );
  if (sheet) {
    const slot: SidebarSlot = { render: () => null, surfaceToolbar: Toolbar };
    props.onSidebar?.(slot);
    cleanup(() => props.onSidebar?.(null, slot));
  }

  return (
    <>
      {visible() && (
        <TerminalPaneContainer
          accessibilityLabel="Session terminal panel"
          class="min-h-0 min-w-0 flex-1 border border-transparent bg-[#0e0e11]"
        >
          {sheet ? (
            <View class="h-8 shrink-0 flex-row items-center gap-2 border-b border-[#191a1d] bg-[#0b0c0e] px-4">
              <Text accessibilityLabel={`Session terminal tab ${activeTab()?.label ?? ""}`} class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#797b8a]">
                {cwd().startsWith(homedir() + "/") ? "~" + cwd().slice(homedir().length) : cwd()}
              </Text>
              <IconButton label={live() ? "Show commands" : "Show live terminal"} icon="terminal" size={12}
                selected={live()} onPress={() => {
                  commands.live.update((value) => !value);
                  if (live()) termRef?.focus();
                }} />
              <Button accessibilityLabel="Clear session terminal" onPress={clear} class="h-6 flex-row items-center gap-1 px-1 hover:bg-[#202026]">
                <Text class="text-[11px] text-dev-muted">Clear</Text>
                <Text class="font-mono text-[10px] text-dev-subtle">{keymap.label("mod+k")}</Text>
              </Button>
            </View>
          ) : (
          <View class="h-[38px] shrink-0 flex-row items-center gap-2 border-b border-[#26262b] bg-[#121215] px-2.5">
            <RepositoryPicker />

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
              onPress={() => void openSessionTab(selectedRepoName() || defaultRepo())}
              class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-[#2d2d35] bg-[#17171d] px-2 hover:bg-[#23232b] disabled:opacity-45"
            >
              <Icon name="plus" size={10} color="#62c99d" />
              <Text class="text-[10.5px] text-[#d8d8e2]">Tab</Text>
            </Button>

            <Text class="shrink-0 font-mono text-[10px] text-[#808090]">{status()}</Text>
            <IconButton label="Close session terminal" icon="close" size={13} class="h-6 w-6" onPress={props.onClose} />
          </View>
          )}

          {error() ? (
            <View class="shrink-0 border-b border-[#5f3134] bg-[#241315] px-3 py-1">
              <Text role="alert" class="text-[11px] text-dev-error-label">{error()}</Text>
            </View>
          ) : null}

          <View
            class="relative min-h-0 flex-1 bg-dev-field"
            onFocusIn={() => { terminalFocused.set(true); if (live() && termRef) registerFocusedTerminal(termRef, "center"); }}
            onFocusOut={() => { terminalFocused.set(false); if (termRef) unregisterFocusedTerminal(termRef); }}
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
                  reportOutput={sheet}
                  onOutput={({ text }) => commands.read(text)}
                  fontSize={scaleFont(13)}
                  scrollback={2000}
                  neovimEscape={isNeovimPreset()}
                  onEscapePendingChange={({ pending }) => setTerminalEscapePending(pending)}
                  onTerminalEscape={() => escapeTerminalToNormal()}
                  onStatusChange={({ status: next }) => {
                    if (activeTerminalId() !== terminalId) return;
                    status.set(next);
                    if (sheet && (next === "host offline" || next.includes("error:"))) {
                      error.set(next);
                      commands.exit(1);
                    }
                    if (next === "attached" && live() && termRef) {
                      termRef.focus();
                      registerFocusedTerminal(termRef, "center");
                    }
                  }}
                  onExit={({ code }) => {
                    if (activeTerminalId() === terminalId) commands.exit(code);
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
                    onPress={() => void openSessionTab(selectedRepoName() || defaultRepo())}
                    class="h-7 items-center justify-center rounded-md border border-[#30303a] bg-dev-card px-3 hover:bg-[#242430]"
                  >
                    <Text class="text-[11.5px] text-dev-foreground">Open Session Shell</Text>
                  </Button>
                </View>
              );
            }}
            {!live() && activeTab()?.alive && <Transcript />}
          </View>
        </TerminalPaneContainer>
      )}
    </>
  );
}
