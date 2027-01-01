import { Overlay, Scroll, View, cleanup, computed, keymap, signal, type JSX } from "nsh";
import { Input } from "nsh/base";
import { Text, scaleFont } from "../fontScale";
import { Button, Toast } from "../../ui";
import type { ActionRegistry } from "./actionRegistry";
import { resolveStatusBarShortcuts, type PaneShortcut } from "./keymapEngine";
import { navigationModeStyle } from "./modeStyle";
import {
  focusNormalSink,
  setNavigationMode,
  showToast,
  activePane,
  navigationMode,
  feedbackToast,
  isNeovimPreset,
  pendingKeys,
  type StatusBarShortcut,
} from "./navigationStore";

const commands: Record<string, string> = {
  sessions: "nav.sessions", chat: "nav.sessions", tasks: "nav.tasks", prs: "nav.pullRequests",
  artifacts: "nav.artifacts", editor: "session.editor",
  diff: "session.diff", term: "workspace.terminal", focus: "view.toggleZen",
  settings: "nav.settings", ws: "nav.workspaceSettings", workspaces: "nav.workspaces",
  wiki: "nav.wiki", general: "nav.generalChats", help: "help.keybindings",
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
      ? "nav.editor"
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
      <Text class="font-mono text-xs text-dev-foreground">:</Text>
      <Input accessibilityLabel="Vim workspace command" autoFocus autoCorrect={false} autoCapitalize="none"
        class="h-5 min-w-0 flex-1 font-mono text-xs text-dev-foreground" value={command()}
        onChange={({ value }) => command.set(value)} onBlur={props.close} submitBehavior="submit" onSubmit={execute} />
      {!!suggestion() && suggestion() !== command() && (
        <Text class="font-mono text-(length:--text-meta) text-dev-caption">Tab → :{suggestion()}</Text>
      )}
    </View>
  );
}

export function NavigationStatusBar(props: {
  paneWidth: number;
  registry: ActionRegistry;
  paneShortcuts: () => PaneShortcut[];
  settingsOpen: boolean;
  viewLabel?: string;
  children: JSX.Element;
  onPalette: () => void;
  onHelp: () => void;
  commandOpen: boolean;
  onCommands: () => void;
  onCloseCommand: () => void;
  onQuit: () => void;
  onPress: () => void;
}) {
  const compact = computed(() => props.paneWidth < scaleFont(720));
  const navigation = () => {
    if (!isNeovimPreset()) {
      return (
        <Button variant="ghost" size="xs" accessibilityLabel="Open Command Palette"
          class="min-w-0 shrink gap-2 rounded-md px-1" onPress={props.onPalette}>
          <Text class="shrink-0 text-xs font-medium text-dev-secondary">{keymap.label("mod+k")}</Text>
          <Text class="min-w-0 shrink line-clamp-1 text-xs text-dev-secondary">Command Palette</Text>
        </Button>
      );
    }
    const style = navigationModeStyle();
    const pane = activePane();
    const area = pane === "terminal" ? "Terminal" : pane === "inspector" || pane === "pr-chat" ? "Right"
      : ["sidebar", "diff-files", "wiki-tree", "settings-nav"].includes(pane) ? "Sidebar" : "Main";
    const showActionKeys = navigationMode() === "normal" && !props.commandOpen;
    const pending = pendingKeys();
    const shortcuts = resolveStatusBarShortcuts(props.registry, props.settingsOpen, props.paneShortcuts());
    return (
      <>
        <Button embedded
          accessibilityLabel={`Navigation mode: ${style.label}`}
          accessibilityHint={pending ? `Pending keys: ${pending}` : "Open keybindings settings"}
          onPress={props.onPress}
          class="h-[18px] shrink-0 flex-row items-center gap-1.5 rounded border px-1.5 focus-visible:border-dev-focus"
          style={{ backgroundColor: style.bg, borderColor: style.border }}
        >
          <View class="h-[5px] w-[5px] rounded-full" style={{ backgroundColor: style.text }} />
          <Text class="font-mono text-(length:--text-meta) font-semibold tracking-wide" style={{ color: style.text }}>
            {style.label}
          </Text>
          {pending ? (
            <Text class="font-mono text-(length:--text-meta) text-dev-body">{pending}</Text>
          ) : null}
        </Button>
        {props.commandOpen ? (
          <CommandLine registry={props.registry} close={props.onCloseCommand} quit={props.onQuit} />
        ) : (
          <Scroll horizontal scrollbar={false} fadingEdgeLength={12} class="min-w-0 flex-1" contentClass="flex-row items-center gap-2">
            {shortcuts.left.map(renderShortcut)}
            {(compact() || (!props.settingsOpen && !!props.viewLabel)) && shortcuts.right.map(renderShortcut)}
          </Scroll>
        )}
        {!compact() && !props.settingsOpen && props.viewLabel ? (
          <View class="shrink-0 flex-row items-center gap-2">
            <View class="flex-row items-center gap-1.5 border-l border-dev-divider pl-2">
              <View class="h-[5px] w-[5px] rounded-full" style={{ backgroundColor: style.text }} />
              <Text class="font-mono text-(length:--text-meta) text-dev-caption">{area} · {props.viewLabel}</Text>
            </View>
            <Button embedded accessibilityLabel="Open commands" class="h-5 justify-center" onPress={props.onCommands}>
              {renderShortcut({ key: showActionKeys ? ":" : "", label: "Cmd" })}
            </Button>
            <Button embedded accessibilityLabel="Open keyboard shortcuts" class="h-5 justify-center" onPress={props.onHelp}>
              {renderShortcut({ key: showActionKeys ? "?" : "", label: "Help" })}
            </Button>
          </View>
        ) : !compact() && shortcuts.right.length ? (
          <View class="shrink-0 flex-row items-center gap-2 border-l border-dev-outline pl-2">
            {shortcuts.right.map(renderShortcut)}
          </View>
        ) : null}
      </>
    );
  };

  return (
    <>
      <View testID="navigation-status-bar"
        class="h-8 shrink-0 flex-row items-center gap-2 border-t border-dev-divider bg-dev-chrome px-2">
        <View class="min-w-0 flex-1 flex-row items-center gap-2 overflow-hidden">
          {navigation}
        </View>
        {isNeovimPreset() && <View class="h-4 w-px shrink-0 bg-dev-divider" />}
        {props.children}
      </View>
      {() => {
        const toast = feedbackToast();
        return toast && (
          <Overlay class="pointer-events-none absolute inset-0 items-end justify-end p-4 pb-10">
            <Toast accessibilityLabel="Status feedback toast" role="status" tone={toast.tone}>
              <Text class="font-mono text-(length:--text-meta) font-medium">{toast.message}</Text>
            </Toast>
          </Overlay>
        );
      }}
    </>
  );
}

function renderShortcut({ key, label }: StatusBarShortcut) {
  return (
    <View accessibilityLabel={key ? `Shortcut ${key}: ${label}` : undefined} class="shrink-0 flex-row items-center gap-1">
      {key && <Text class="font-mono text-(length:--text-meta) text-dev-secondary">{key}</Text>}
      <Text class="font-mono text-(length:--text-meta) text-dev-muted">{label}</Text>
    </View>
  );
}
