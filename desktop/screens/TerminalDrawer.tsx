import { checkoutOptions } from "./checkoutOptions";
import { homedir } from "os";
import { View, batch, cleanup, computed, effect, keymap, platform, signal, token } from "nsh";
import { Text, scaleFont, scaleLineHeight } from "./fontScale";
import { Button, Tooltip } from "../ui";
import { Dialog, Menu, MenuItem } from "nsh/base";
import { titleBar } from "nsh/desktop";
import { dialogAnimation } from "../ui/motion";
import {
  GhosttyTerminal,
  TerminalHost,
  type GhosttyTerminalRef,
  type TerminalInfoDto,
  type WorkspaceDto,
  type WorkspaceRepoDto,
} from "devcroft/native";
import { Icon, StatusDot, floatingWorkspaceMarginClass, glassStyle, popupMacosProps } from "./workspaceUI";
import {
  activePane,
  escapeTerminalToNormal,
  formatShortcutHint,
  isNeovimPreset,
  navigationMode,
  navigationPreset,
  registerFocusedTerminal,
  registerShortcutScope,
  terminalShortcut,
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

function terminalPalette() {
  return {
    foreground: token("terminal-foreground"),
    background: token("terminal-background"),
    ansi: [
      token("terminal-black"), token("terminal-red"),
      token("terminal-green"), token("terminal-yellow"),
      token("terminal-blue"), token("terminal-magenta"),
      token("terminal-cyan"), token("terminal-white"),
      token("terminal-bright-black"), token("terminal-bright-red"),
      token("terminal-bright-green"), token("terminal-bright-yellow"),
      token("terminal-bright-blue"), token("terminal-bright-magenta"),
      token("terminal-bright-cyan"), token("terminal-bright-white"),
    ],
  };
}

export type TerminalSelection = { sourceRepoId?: string; workspaceId: string; repo: string | null; sessionId: string; branch: string };

export function TerminalDrawer(props: {
  selection: TerminalSelection | undefined;
  onSelect: (target: TerminalSelection) => void;
  open: boolean;
  workspace: WorkspaceDto | null;
  repos: WorkspaceRepoDto[];
  onClose: () => void;
}) {
  const workspaceId = computed(() => props.workspace?.summary.workspaceId ?? "");
  const selected = () => props.selection?.workspaceId === workspaceId() ? props.selection : undefined;
  const globalShell = () => selected()?.repo === null || !workspaceId();
  const repo = computed(() => {
    if (globalShell() || selected()?.repo === "") return undefined;
    return props.repos.find((r) => selected()?.sourceRepoId ? r.workspaceRepoId === selected()?.sourceRepoId : r.repoName === selected()?.repo);
  });
  const repoName = computed(() => repo() ? selected()?.repo ?? "" : "");
  const choose = (name: string | null, sessionId = "", branch = "", sourceRepoId?: string) => {
    props.onSelect({ workspaceId: workspaceId(), repo: name, sessionId, branch, sourceRepoId });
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
  }, {
    // Refreshing workspace metadata must not detach a live PTY or steal focus.
    equals: (a, b) => a.scope === b.scope && a.workspaceId === b.workspaceId
      && a.sessionId === b.sessionId && a.repoName === b.repoName && a.cwd === b.cwd,
  });

  const focused = signal(false);
  const menu = signal<"repo" | "branch" | "tab" | null>(null);
  effect(() => { if (!props.open && menu()) menu.set(null); });
  const { checkouts, fetching, failed } = checkoutOptions(() => props.workspace, () => props.open);
  const branches = computed(() => checkouts().filter((r) => (r.sourceRepoId || r.workspaceRepoId) === repo()?.workspaceRepoId));
  const canonical = () => repo()?.defaultBranch || "Canonical";
  const menuClass = "rounded-[10px] border border-border bg-popover p-1.5 shadow-xl";
  const heading = "px-1.5 py-1 text-[10px] font-medium tracking-[0.7px] text-muted-foreground";
  const maximized = signal(false);
  const triggerClass = "h-7 min-w-0 max-w-[30%] flex-row items-center gap-1.5 rounded-md px-2 hover:bg-dev-hover active:bg-dev-selected focus-visible:outline-2 focus-visible:outline-ring";
  const option = (active: boolean) => `min-h-7 flex-row items-center gap-1.5 rounded-lg px-1.5 py-1 hover:bg-dev-hover focus:bg-dev-hover ${active ? "bg-dev-selected" : ""}`;
  const label = "min-w-0 flex-1 line-clamp-1 font-mono text-[11.5px] text-foreground";
  const hint = "font-mono text-[10px] text-muted-foreground";
  const terminals = signal<TerminalInfoDto[]>([]);
  const activeId = signal<string>("");
  const activeTabs = new Map<string, string>();
  const selectTab = (id: string) => {
    activeTabs.set(JSON.stringify(terminalTarget()), id);
    activeId.set(id);
  };
  const loading = signal(false);
  const error = signal("");
  let termRef: GhosttyTerminalRef | undefined;
  cleanup(() => {
    if (termRef) unregisterFocusedTerminal(termRef);
  });
  effect(() => {
    if (!props.open && termRef) {
      focused.set(false);
      unregisterFocusedTerminal(termRef);
    }
  });

  effect(() => {
    if (!props.open) return;
    return registerPane({ id: "terminal", isVisible: () => props.open, focus: () => termRef?.focus() });
  });
  const activeTerminal = computed(() =>
    terminals().find((t) => t.terminalId === activeId()) ?? terminals()[0],
  );

  const displayPath = computed(() => {
    const cwd = activeTerminal()?.cwd;
    const home = homedir();
    if (!cwd) return "";
    const path = cwd === home || cwd.startsWith(home + "/") ? "~" + cwd.slice(home.length) : cwd;
    const parts = path.split("/");
    return path.length > 48 && parts.length > 4
      ? [parts[0], parts[1], "…", ...parts.slice(-2)].join("/")
      : path;
  });

  const openTerminal = (target: ReturnType<typeof terminalTarget>, index: number) =>
    TerminalHost.open({
      scope: target.scope,
      workspaceId: target.workspaceId,
      sessionId: target.sessionId,
      repoName: target.repoName,
      cwd: target.cwd,
      cols: 110,
      rows: 32,
      label: `${target.repoName || (target.workspaceId ? "ws" : "global")}-${index}`,
    });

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
        selectTab(created.terminalId);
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
      if (activeId() === terminalId) selectTab(next[0]?.terminalId ?? "");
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
    void TerminalHost.list({ workspaceId: target.workspaceId, sessionId: target.sessionId }).then(async (list) => {
      if (!current) return;
      const tabs = list.filter((t) => t.scope === target.scope && t.workspaceId === target.workspaceId
        && t.sessionId === target.sessionId && t.repoName === target.repoName && t.alive
        && (!target.cwd || (t.cwd === target.cwd && t.label.startsWith("global-"))));
      if (!tabs.length) tabs.push(await openTerminal(target, 1));
      if (!current) return;
      batch(() => {
        terminals.set(tabs);
        const saved = activeTabs.get(JSON.stringify(target));
        activeId.set(tabs.find((t) => t.terminalId === saved)?.terminalId ?? tabs[0].terminalId);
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
  const cycleCheckout = () => {
    const currentRepo = repo();
    const list = branches();
    if (!currentRepo || !list.length) return;
    const targets = [
      { repo: currentRepo.repoName, sessionId: "", branch: "" },
      ...list.map((r) => ({ repo: r.repoName, sessionId: r.session.summary.sessionId, branch: r.branchName || "detached" })),
    ];
    const currentSessionId = terminalTarget().sessionId;
    const idx = Math.max(0, targets.findIndex((t) => t.sessionId === currentSessionId && t.repo === repoName()));
    const next = targets[(idx + 1) % targets.length];
    if (next) choose(next.repo, next.sessionId, next.branch, currentRepo.workspaceRepoId);
  };
  const cycleTab = (delta: 1 | -1) => {
    const list = terminals();
    if (list.length <= 1) return;
    const idx = Math.max(0, list.findIndex((t) => t.terminalId === activeId()));
    const next = list[(idx + delta + list.length) % list.length];
    if (next) selectTab(next.terminalId);
  };

  effect(() => {
    if (!props.open || !menu()) return;
    return registerShortcutScope({
      id: "workspace-terminal-menu",
      shortcuts: () => ({
        left: [
          { key: "↑/↓", label: "Move" },
          { key: "↵", label: "Select" },
        ],
        right: [{ key: "esc", label: "Close" }],
      }),
    });
  });

  effect(() => {
    if (!props.open || (!focused() && activePane() !== "terminal" && !menu())) return;
    const unregScope = registerShortcutScope({
      id: "workspace-terminal",
      allowGlobalActions: ["workspace.terminal"],
      shortcuts: () => {
        const left: StatusBarShortcut[] = [];
        if (repoOptions().length > 1) {
          left.push({ key: bracketPairLabel("mod+shift+[", "mod+shift+]"), label: "Repo" });
        }
        if (repo() && branches().length > 0) {
          left.push({ key: keymap.label("mod+shift+b"), label: "Checkout" });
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
        }
        right.push({ key: keymap.label(terminalShortcut), label: "Hide" });
        return { left, right };
      },
    });
    const unbindKeys = keymap.bind(
      {
        "mod+shift+[": () => cycleRepo(-1),
        "mod+shift+]": () => cycleRepo(1),
        "mod+shift+b": () => cycleCheckout(),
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
      accessibilityLabel="Workspace Terminal dialog"
      open={props.open}
      animation={dialogAnimation("fade")}
      backdropClass="bg-black/40"
      closeOnEscape={false}
      class="absolute inset-x-0 top-0"
      style={{ bottom: maximized() && navigationPreset() === "neovim" ? 24 : 0 }}
      onOpenChange={({ open }) => { if (!open) props.onClose(); }}
    >
      <View
        accessibilityLabel="Workspace Terminal"
        class={`min-h-0 flex-1 overflow-hidden border border-terminal-border bg-terminal-background ${maximized() ? "" : `${floatingWorkspaceMarginClass} rounded-lg corner-squircle shadow-xl`}`}
        style={{
          ...(isNeovimPreset() && navigationMode() !== "terminal" ? paneBorderStyle("terminal") : undefined),
          marginTop: maximized() && platform.os === "macos" ? titleBar().height : undefined,
        }}
      >
        <View class="h-11 shrink-0 flex-row items-center gap-1 border-b border-terminal-border bg-terminal-toolbar px-2">
          <Menu align="start" offset={6} popupClass={menuClass} popupStyle={{ ...glassStyle(), width: 264 }} popupMacos={popupMacosProps}
            onOpenChange={({ open }) => menu.set(open ? "repo" : null)}
            trigger={<View role="button" accessibilityLabel="Workspace terminal repository" class={triggerClass}>
              <Icon name={globalShell() ? "terminal" : "folder"} size={12} color={token("terminal-blue")} />
              <Text class="min-w-0 shrink line-clamp-1 font-mono text-[12px] text-dev-foreground">{repoName() || (globalShell() ? "Global Shell" : "Workspace Root")}</Text>
              <View class={menu() === "repo" ? "rotate-180" : ""}><Icon name="chevron" size={10} /></View>
            </View>}>
            {props.repos.length > 0 && <Text class={heading}>REPOSITORIES</Text>}
            {() => props.repos.map((r) => {
              const active = repoName() === r.repoName;
              const count = checkouts().filter((c) => c.workspaceRepoId === r.workspaceRepoId).length;
              return (
                <MenuItem accessibilityLabel={`Terminal repository: ${r.repoName}`} class={option(active)} onSelect={() => choose(r.repoName)}>
                  <Icon name="folder" size={11} color={token("terminal-blue")} />
                  <Text class={label}>{r.repoName}</Text>
                  {count > 0 && <Text class={hint}>+{count}</Text>}
                  {active && <Icon name="check" size={11} color={token("terminal-green")} />}
                </MenuItem>
              );
            })}
            <View class="my-1 h-px bg-dev-hover" />
            <Text class={heading}>SCOPES</Text>
            {workspaceId() && (
              <MenuItem class={option(!repo() && !globalShell())} onSelect={() => choose("")}>
                <StatusDot color={token("success")} />
                <Text class="flex-1 text-[12px] text-foreground">Workspace Root</Text>
                <Text class={hint}>repos/</Text>
              </MenuItem>
            )}
            <MenuItem class={option(globalShell())} onSelect={() => choose(null)}>
              <Icon name="terminal" size={11} />
              <Text class="flex-1 text-[12px] text-foreground">Global Shell</Text>
              <Text class={hint}>~</Text>
            </MenuItem>
          </Menu>
          {repo() && (
            <Menu align="start" offset={6} popupClass={menuClass} popupStyle={{ ...glassStyle(), width: 310 }} popupMacos={popupMacosProps}
              onOpenChange={({ open }) => menu.set(open ? "branch" : null)}
              trigger={<View role="button" accessibilityLabel="Workspace terminal checkout" class={triggerClass}>
                <Icon name="branch" size={12} color={token("terminal-green")} />
                <Text class="min-w-0 shrink line-clamp-1 font-mono text-[12px] text-dev-foreground">
                  {terminalTarget().sessionId ? selected()?.branch : canonical()}
                </Text>
                <View class={menu() === "branch" ? "rotate-180" : ""}><Icon name="chevron" size={10} /></View>
              </View>}>
              <Text class={heading}>CANONICAL</Text>
              <MenuItem class={option(!terminalTarget().sessionId)} onSelect={() => choose(repo()?.repoName ?? "")}>
                <Icon name="branch" size={11} color={token("terminal-green")} />
                <Text class={label}>{canonical()}</Text>
                <Text class={hint}>default</Text>
                {!terminalTarget().sessionId && <Icon name="check" size={11} color={token("terminal-green")} />}
              </MenuItem>
              <View class="my-1 h-px bg-dev-hover" />
              <Text class={heading}>SESSION CHECKOUTS</Text>
              {() => branches().map((r) => {
                const active = terminalTarget().sessionId === r.session.summary.sessionId && repoName() === r.repoName;
                const branch = r.branchName || "detached";
                return (
                  <MenuItem accessibilityLabel={`Terminal checkout: ${r.session.summary.title}`} class={option(active)}
                    onSelect={() => choose(r.repoName, r.session.summary.sessionId, branch, r.sourceRepoId)}>
                    <Icon name="branch" size={11} color={token("terminal-blue")} />
                    <View class="min-w-0 flex-1 gap-1 py-0.5">
                      <Text class="line-clamp-1 font-mono text-[11.5px] text-foreground">{branch}</Text>
                      <Text class="line-clamp-1 text-[10.5px] text-muted-foreground">{r.session.summary.title}</Text>
                    </View>
                    {!!r.writeLockAttemptId && <Icon name="lock" size={11} color={token("warning")} />}
                    {active && <Icon name="check" size={11} color={token("terminal-green")} />}
                  </MenuItem>
                );
              })}
              {(failed() || !branches().length) && <Text class="px-2 py-1 text-[11px] text-dev-caption">
                {fetching() ? "Loading checkouts…" : failed() ? "Some checkouts could not be loaded." : "No session checkouts"}
              </Text>}
            </Menu>
          )}
          <View class="h-3 w-px bg-terminal-border" />
          <View class="min-w-0 flex-1">
            <Menu align="start" popupClass="rounded-lg border border-border bg-popover p-1 shadow-xl" popupStyle={{ width: 220 }}
              onOpenChange={({ open }) => menu.set(open ? "tab" : null)}
              trigger={
                <View role="button" tooltip={<Tooltip><Text class="text-xs text-foreground">{activeTerminal()?.cwd}</Text></Tooltip>}
                  accessibilityLabel={`Workspace terminal tab ${activeTerminal()?.label || activeId()}`}
                  class="h-7 flex-row items-center gap-1 rounded-md px-2 hover:bg-dev-hover active:bg-dev-selected focus-visible:outline-2 focus-visible:outline-ring">
                  <Text class="min-w-0 shrink line-clamp-1 font-mono text-[11px] text-terminal-muted">{displayPath()}</Text>
                  <Icon name="chevron" size={10} color={token("terminal-muted")} />
                </View>
              }>
              {() => terminals().map((term) => (
                <MenuItem class="h-7 flex-row items-center gap-2 rounded px-2 hover:bg-dev-selected" onSelect={() => selectTab(term.terminalId)}>
                  <Icon name={term.terminalId === activeId() ? "check" : "terminal"} size={11} />
                  <Text class="text-[11px] text-foreground">{term.label || term.terminalId}</Text>
                </MenuItem>
              ))}
              <MenuItem class="h-7 justify-center rounded px-2 hover:bg-dev-selected" disabled={loading()} onSelect={() => void openNewTab()}>
                <Text class="text-[11px] text-foreground">New workspace terminal tab</Text>
              </MenuItem>
              <MenuItem class="h-7 justify-center rounded px-2 hover:bg-dev-selected" disabled={!activeTerminal()} onSelect={() => void closeTab(activeId())}>
                <Text class="text-[11px] text-foreground">Close current tab</Text>
              </MenuItem>
            </Menu>
          </View>
          <Button variant="ghost" size="sm" class="w-7 px-0" accessibilityLabel="Clear terminal screen"
            tooltip={<Tooltip><Text class="text-xs text-foreground">Clear screen {keymap.label("mod+shift+k")}</Text></Tooltip>}
            disabled={!activeTerminal()} onPress={() => { termRef?.reset(); termRef?.focus(); }}>
            <Icon name="eraser" size={14} />
          </Button>
          <Button variant="ghost" size="sm" class="w-7 px-0" accessibilityLabel={maximized() ? "Restore terminal" : "Maximize terminal"}
            tooltip={<Tooltip><Text class="text-xs text-foreground">{maximized() ? "Restore terminal" : "Maximize terminal"}</Text></Tooltip>}
            onPress={() => { maximized.set(!maximized()); termRef?.focus(); }}>
            <Icon name={maximized() ? "compact" : "expand"} size={14} />
          </Button>
          <Button variant="ghost" size="sm" class="w-7 px-0" accessibilityLabel="Close terminal"
            tooltip={<Tooltip><Text class="text-xs text-foreground">Close terminal {keymap.label(terminalShortcut)}</Text></Tooltip>}
            onPress={props.onClose}>
            <Icon name="close" size={13} />
          </Button>
        </View>

        {error() ? (
          <View class="shrink-0 border-b border-destructive/30 bg-destructive/10 px-3 py-1.5">
            <Text role="alert" class="text-[11px] text-dev-error-label">{error()}</Text>
          </View>
        ) : null}

        <View
          class="min-h-0 flex-1 px-4 py-3"
          onFocusIn={() => { focused.set(true); if (termRef) registerFocusedTerminal(termRef); }}
          onFocusOut={() => { focused.set(false); if (termRef) unregisterFocusedTerminal(termRef); }}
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
                  registerFocusedTerminal(node);
                }
              }}
              terminalId={activeTerminal()!.terminalId}
              palette={terminalPalette()}
              fontFamily={token("font-terminal")}
              fontSize={scaleFont(14)}
              lineHeight={scaleLineHeight(20, 14)}
              scrollback={2000}
              neovimEscape={isNeovimPreset()}
              onEscapePendingChange={({ pending }) => setTerminalEscapePending(pending)}
              onTerminalEscape={() => escapeTerminalToNormal()}
              onStatusChange={({ status: next }) => {
                if (next === "attached" && termRef) {
                  termRef.focus();
                  registerFocusedTerminal(termRef);
                }
              }}
              onExit={removeTab.bind(null, activeTerminal()!.terminalId)}
            />
          ) : (
            <View class="min-h-0 flex-1 items-center justify-center gap-2 p-4">
              <Text class="text-xs text-terminal-muted">
                {loading() ? "Opening terminal…" : "No active terminal tab."}
              </Text>
              {!loading() && (
                <Button
                  accessibilityLabel="Open workspace terminal"
                  onPress={() => void openNewTab()}
                  class="h-7 items-center justify-center rounded-md border border-border bg-dev-card px-3 hover:bg-dev-hover"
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
