import { Overlay, Scroll, Text, View, cleanup, keymap, signal, windowSize } from "nsh";
import { Button, Input } from "nsh/base";
import type { ActionRegistry } from "./actionRegistry";
import { resolveStatusBarShortcuts, type PaneShortcut } from "./keymapEngine";
import { navigationModeStyle } from "./modeStyle";
import { focusNormalSink, setNavigationMode, showToast, activePane, navigationMode, feedbackToast, isNeovimPreset, pendingKeys, type StatusBarShortcut } from "./navigationStore";

const TOAST_TONES = {
  info: { bg: "#151a26", border: "#324566", text: "#c7d6f2" },
  success: { bg: "#11221b", border: "#2a664b", text: "#8ee6bd" },
  error: { bg: "#261417", border: "#6e3239", text: "#f2a8ac" },
};

const commands: Record<string, string> = {
  sessions: "nav.sessions", chat: "nav.sessions", tasks: "nav.tasks", prs: "nav.pullRequests",
  artifacts: "nav.artifacts", editor: "session.editor", repos: "nav.repositories",
  diff: "session.diff", term: "workspace.terminal", focus: "view.toggleZen",
  settings: "nav.settings", ws: "nav.workspaceSettings", workspaces: "nav.workspaces",
  wiki: "nav.wiki", general: "nav.generalChats", tools: "nav.tools", help: "help.keybindings",
};

function CommandLine(props: { registry: ActionRegistry; close: () => void; quit: () => void }) {
  const command = signal("");
  const suggestion = () => [...Object.keys(commands), "q"].find((word) => word.startsWith(command()));
  const dismiss = () => {
    props.close();
    setNavigationMode("normal");
    focusNormalSink();
  };
  const execute = () => {
    const name = command().trim();
    dismiss();
    if (!name) return;
    if (name === "q") return props.quit();
    const primaryId = Object.hasOwn(commands, name) ? commands[name] : undefined;
    const id = primaryId === "session.editor" && !props.registry.canRun("session.editor")
      ? "nav.repositories"
      : primaryId;
    if (!id) showToast(`Unknown command · :${name}`, "error");
    else if (!props.registry.canRun(id)) showToast(`:${name} is unavailable here`);
    else props.registry.run(id);
  };
  cleanup(keymap.bind({
    escape: dismiss,
    tab: () => { const completion = suggestion(); if (completion) command.set(completion); },
  }, { when: "always", overFocused: true }));
  return (
    <View class="min-w-0 flex-1 flex-row items-center gap-1">
      <Text class="font-mono text-[12px] text-dev-foreground">:</Text>
      <Input accessibilityLabel="Vim workspace command" autoFocus autoCorrect={false} autoCapitalize="none"
        class="h-5 min-w-0 flex-1 font-mono text-[12px] text-dev-foreground" value={command()}
        onChange={({ value }) => command.set(value)} onBlur={props.close} submitBehavior="submit" onSubmit={execute} />
      {!!suggestion() && suggestion() !== command() && (
        <Text class="font-mono text-[10px] text-dev-caption">Tab → :{suggestion()}</Text>
      )}
    </View>
  );
}

export function NavigationStatusBar(props: {
  registry: ActionRegistry;
  paneShortcuts: () => PaneShortcut[];
  settingsOpen: boolean;
  viewLabel?: string;
  branch?: string;
  onHelp: () => void;
  commandOpen: boolean;
  onCommands: () => void;
  onCloseCommand: () => void;
  onQuit: () => void;
  onPress: () => void;
}) {
  return () => {
    const toast = feedbackToast();
    const showBar = isNeovimPreset();
    if (!showBar && !toast) return null;

    const style = showBar ? navigationModeStyle() : null;
    const pane = activePane();
    const area = pane === "terminal" ? "Terminal" : pane === "inspector" || pane === "pr-chat" ? "Right"
      : ["sidebar", "diff-files", "wiki-tree", "settings-nav"].includes(pane) ? "Sidebar" : "Main";
    const showActionKeys = navigationMode() === "normal" && !props.commandOpen;
    const pending = showBar ? pendingKeys() : "";
    const shortcuts = showBar
      ? resolveStatusBarShortcuts(props.registry, props.settingsOpen, props.paneShortcuts())
      : null;

    return (
      <>
        {showBar && style && shortcuts && (
          <View
            testID="navigation-status-bar"
            class="h-[24px] shrink-0 flex-row items-center gap-2 border-t border-dev-divider bg-[#101012] px-2"
          >
            <Button
              accessibilityLabel={`Navigation mode: ${style.label}`}
              accessibilityHint={pending ? `Pending keys: ${pending}` : "Open keybindings settings"}
              onPress={props.onPress}
              class="h-[18px] shrink-0 flex-row items-center gap-1.5 rounded border px-1.5 focus-visible:border-[#b3caff]"
              style={{ backgroundColor: style.bg, borderColor: style.border }}
            >
              <View class="h-[5px] w-[5px] rounded-full" style={{ backgroundColor: style.text }} />
              <Text class="font-mono text-[10px] font-semibold tracking-wide" style={{ color: style.text }}>
                {style.label}
              </Text>
              {pending ? (
                <Text class="font-mono text-[10px] text-[#e4e4ee]">{pending}</Text>
              ) : null}
            </Button>
            {props.commandOpen ? (
              <CommandLine registry={props.registry} close={props.onCloseCommand} quit={props.onQuit} />
            ) : (
              <Scroll horizontal scrollbar={false} class="min-w-0 flex-1" contentClass="flex-row items-center gap-2">
                {shortcuts.left.map(renderShortcut)}
                {!props.settingsOpen && !!props.viewLabel && shortcuts.right.map(renderShortcut)}
              </Scroll>
            )}
            {!props.settingsOpen && props.viewLabel ? (
              <View class="shrink-0 flex-row items-center gap-2">
                {windowSize().width >= 1024 && !!props.branch && <Text class="max-w-[154px] line-clamp-1 font-mono text-[10px] text-[#676b79]">{props.branch}</Text>}
                <View class="flex-row items-center gap-1.5 border-l border-dev-divider pl-2">
                  <View class="h-[5px] w-[5px] rounded-full" style={{ backgroundColor: style.text }} />
                  <Text class="font-mono text-[10.5px] text-dev-caption">{area} · {props.viewLabel}</Text>
                </View>
                <Button accessibilityLabel="Open commands" class="h-5 justify-center" onPress={props.onCommands}>
                  {renderShortcut({ key: showActionKeys ? ":" : "", label: "Cmd" })}
                </Button>
                <Button accessibilityLabel="Open keyboard shortcuts" class="h-5 justify-center" onPress={props.onHelp}>
                  {renderShortcut({ key: showActionKeys ? "?" : "", label: "Help" })}
                </Button>
              </View>
            ) : shortcuts.right.length ? (
              <View class="shrink-0 flex-row items-center gap-2 border-l border-[#303038] pl-2">
                {shortcuts.right.map(renderShortcut)}
              </View>
            ) : null}
          </View>
        )}

        {toast && (
          <Overlay class="pointer-events-none absolute inset-0 items-end justify-end p-4 pb-8">
            <View
              accessibilityLabel="Status feedback toast"
              class="rounded-lg border px-3 py-1.5 shadow-xl"
              style={{
                backgroundColor: TOAST_TONES[toast.tone].bg,
                borderColor: TOAST_TONES[toast.tone].border,
              }}
            >
              <Text
                class="font-mono text-[11px] font-medium"
                style={{ color: TOAST_TONES[toast.tone].text }}
              >
                {toast.message}
              </Text>
            </View>
          </Overlay>
        )}
      </>
    );
  };
}

function renderShortcut({ key, label }: StatusBarShortcut) {
  return (
    <View accessibilityLabel={key ? `Shortcut ${key}: ${label}` : undefined} class="shrink-0 flex-row items-center gap-1">
      {key && <Text class="font-mono text-[10px] text-[#b5b5c4]">{key}</Text>}
      <Text class="font-mono text-[10px] text-[#8a8a9a]">{label}</Text>
    </View>
  );
}
