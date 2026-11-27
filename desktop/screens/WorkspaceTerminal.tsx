import { Scroll, Text, View, batch, computed, effect, keymap, signal, windowSize, type InputRef } from "nsh";
import { Button, Dialog, Input, Menu, MenuItem } from "nsh/base";
import { workspacePath, type Conversation, type InspectorItem, type PreviewWorkspace } from "./workspacePreview";
import { Icon, IconButton, StatusDot } from "./workspaceUI";

export const terminalShortcut = "mod+`";

type TerminalEntry = { command: string; output: string };
const globalSession = Symbol("global terminal");
const quickCommands = ["ls -1", "git status", "pwd"];
const tabClass = "h-6 flex-row items-center gap-1.5 rounded-md px-2 hover:bg-[#1e1e23] selected:bg-[#212126] focus-visible:bg-[#282831]";
const commandClass = "h-[22px] justify-center rounded-md border border-[#28282e] bg-[#17171b] px-1.5 hover:bg-[#222229] focus-visible:border-[#729ce3]";
const clearClass = "h-6 shrink-0 justify-center rounded px-1 hover:bg-[#222229] focus-visible:bg-[#27272f]";
const testCommand = "go test ./internal/auth/... -v";
const testOutput = "--- PASS: TestCookieCipherMatchesPython (0.01s)\n--- PASS: TestCreateEphemeralDashboardToken (0.04s)\nPASS  ok  qdrant.io/cluster-service/internal/auth  0.182s";

function commandOutput(command: string, cwd: string, directories: string[], branch?: string) {
  const status = "## main...origin/main";
  const missingRepository = "fatal: not a git repository";
  switch (command) {
    case "pwd": return cwd;
    case "ls":
    case "ls -1": return directories.map((name) => `${name}/`).join("   ");
    case "git status": {
      if (!branch) return missingRepository;
      const tracking = branch === "main" ? "\nYour branch is up to date with 'origin/main'.\n" : "";
      return `On branch ${branch}${tracking}\nNothing to commit, working tree clean`;
    }
    case "git status -sb": return branch === "main" ? status : branch ? `## ${branch}` : missingRepository;
    case "help": return "Demo commands: ls -1, git status, git status -sb, pwd, clear";
    default: {
      const repository = /^git -C ([^\s]+) status -sb$/.exec(command)?.[1];
      return branch === "main" && repository && directories.includes(repository) ? status : "Command unavailable in demo terminal.";
    }
  }
}

function createTerminalSession(
  session: () => string | symbol,
  initialEntries: () => TerminalEntry[],
  outputFor: (command: string) => string,
) {
  const sessions = signal(new Map<string | symbol, { entries: TerminalEntry[]; draft: string }>());
  const current = () => sessions().get(session()) ?? { entries: initialEntries(), draft: "" };
  let input: InputRef | undefined;

  const revealPrompt = () => input?.reveal({ vertical: "end", animated: false });
  const focusPrompt = () => {
    input?.focus();
    revealPrompt();
  };
  const setInput = (node: InputRef | undefined) => {
    input = node;
    revealPrompt();
  };
  const update = (changes: Partial<ReturnType<typeof current>>) => {
    sessions.update((previous) => new Map(previous).set(session(), { ...current(), ...changes }));
  };
  const clear = () => {
    update({ entries: [] });
    focusPrompt();
  };
  const run = (raw: string) => {
    const command = raw.trim();
    if (!command) return;
    update({ entries: command === "clear" ? [] : [...current().entries, { command, output: outputFor(command) }], draft: "" });
    focusPrompt();
  };
  return { current, run, clear, focusPrompt, revealPrompt, setInput, setDraft: (draft: string) => update({ draft }) };
}

function TerminalTranscript(props: { label: string; promptLabel: string; heading: string; placeholder: string; session: ReturnType<typeof createTerminalSession> }) {
  return (
    <Scroll class="min-h-0 flex-1" contentClass="gap-1 px-3 py-3" accessibilityLabel={props.label}>
      <Text class="font-mono text-xs text-[#81818f]">{props.heading}</Text>
      {props.session.current().entries.map(({ command, output }) => (
        <View selectable class="gap-1">
          <Text class="font-mono text-xs text-[#dedee6]">$ {command}</Text>
          {output && output.split("\n").map((line) => (
            <Text class="font-mono text-xs" style={{ color: /^(## |--- PASS:)/.test(line) ? "#62c99d" : "#a3a3b1" }}>{line}</Text>
          ))}
        </View>
      ))}
      <View class="flex-row items-center gap-1.5">
        <Text class="font-mono text-xs text-[#62c99d]">$</Text>
        <Input ref={props.session.setInput} accessibilityLabel={props.promptLabel} autoFocus autoCorrect={false} submitBehavior="submit"
          class="h-6 min-w-0 flex-1 font-mono text-xs text-[#ededf2] placeholder:text-[#676775]" value={props.session.current().draft}
          placeholder={props.placeholder} onChange={({ value }) => props.session.setDraft(value)} onSubmit={({ text }) => props.session.run(text)} />
      </View>
    </Scroll>
  );
}

export function WorkspaceTerminal(props: { open: boolean; workspace: PreviewWorkspace; repositories: string[]; onClose: () => void }) {
  const global = signal(false);
  const session = () => global() ? globalSession : props.workspace.id;
  const cwd = () => global() ? "~" : `${workspacePath(props.workspace)}/repos`;
  const directories = () => global() ? ["Desktop", "Documents", "devcroft"] : props.repositories;
  const terminal = createTerminalSession(session, () => session() === "cluster-service" ? [
    { command: "ls -1", output: commandOutput("ls -1", cwd(), directories(), "main") },
    { command: "git -C cluster-service status -sb", output: "## main...origin/main" },
  ] : [], (command) => commandOutput(command, cwd(), directories(), global() ? undefined : "main"));
  const selectScope = (next: boolean) => batch(() => {
    global.set(next);
    terminal.focusPrompt();
  });

  return (
    <Dialog accessibilityLabel="Terminal" open={props.open} animation="fade" class="absolute inset-0 items-center justify-center"
      backdropClass="bg-[#00000099]" onOpen={terminal.focusPrompt}
      onOpenChange={({ open }) => { if (!open) props.onClose(); }}>
      <View class="overflow-hidden rounded-xl border border-[#33333a] bg-[#101013] shadow-xl"
        style={{ width: Math.min(1140, windowSize().width - 32), height: Math.min(740, windowSize().height - 56) }}>
        <View class="h-11 shrink-0 flex-row items-center gap-2 border-b border-[#27272c] bg-[#121215] px-3">
          <View class="shrink-0 flex-row items-center gap-0.5 rounded-lg border border-[#28282e] p-0.5">
            <Button accessibilityLabel="Workspace Root" selected={!global()} class={tabClass} onPress={() => selectScope(false)}>
              <StatusDot color="#5cbc92" />
              <Text class={`text-[11px] ${global() ? "text-[#9999a7]" : "text-[#f1f1f4]"}`}>Workspace Root</Text>
            </Button>
            <Button accessibilityLabel="Global (~)" selected={global()} class={tabClass} onPress={() => selectScope(true)}>
              <Icon name="terminal" size={11} />
              <Text class={`text-[11px] ${global() ? "text-[#f1f1f4]" : "text-[#9999a7]"}`}>Global (~)</Text>
            </Button>
          </View>
          <View class="h-4 w-px shrink-0 bg-[#26262b]" />
          <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#9292a2]">{cwd()}</Text>
          {!global() && <View class="shrink-0 flex-row items-center gap-1 rounded border border-[#2b2b30] px-1.5 py-0.5">
            <Icon name="branch" size={10} />
            <Text class="font-mono text-[10px] text-[#9393a1]">main</Text>
          </View>}
          <Button accessibilityLabel="Clear terminal" class={clearClass} onPress={terminal.clear}>
            <Text class="text-[11px] text-[#a7a7b4]">Clear</Text>
          </Button>
          <IconButton label="Close terminal" icon="close" size={13} class="h-6 w-6" onPress={props.onClose} />
        </View>
        <TerminalTranscript label="Terminal transcript" promptLabel="Terminal command" session={terminal}
          heading={`${cwd()} (${global() ? "home directory" : "workspace root"})`}
          placeholder={global() ? "Run command in ~..." : `Run command in ${props.workspace.name}/repos...`} />
        <View class="h-9 shrink-0 flex-row items-center gap-1.5 border-t border-[#27272c] bg-[#121215] px-3">
          {quickCommands.map((command) => (
            <Button accessibilityLabel={`Run ${command}`} class={commandClass} onPress={() => terminal.run(command)}>
              <Text class="font-mono text-[10px] text-[#a5a5b3]">{command}</Text>
            </Button>
          ))}
          <View class="flex-1" />
          <Text class="font-mono text-[10px] text-[#9191a0]">Session persists when hidden</Text>
          <Text class={`${commandClass} px-1 font-mono text-[10px] text-[#a5a5b3]`}>{keymap.label(terminalShortcut)}</Text>
        </View>
      </View>
    </Dialog>
  );
}

export function TaskTerminal(props: { open: boolean; workspace: PreviewWorkspace; task?: Conversation; items: InspectorItem[]; onClose: () => void }) {
  const selections = signal(new Map<string, string>());
  const repositories = computed(() => props.items.filter(({ section }) => section === "repositories"));
  const taskKey = () => JSON.stringify([props.workspace.id, props.task?.id]);
  const repository = computed(() => repositories().find(({ id }) => id === selections().get(taskKey())) ?? repositories()[0]);
  const visible = computed(() => props.open && !!props.task);
  const hasRepository = computed(() => !!repository());
  const sessionKey = computed(() => JSON.stringify([props.workspace.id, props.task?.id, repository()?.id]));
  const taskNumber = () => props.task?.number ?? props.task?.id;
  const branch = () => `devcroft-next/task-${taskNumber()}`;
  const cwd = () => `${workspacePath(props.workspace)}/tasks/task-${taskNumber()}/repos/${repository()?.title}`;
  const seededTests = () => props.workspace.id === "cluster-service" && props.task?.number === 74 && repository()?.id === "cluster-diff";
  const lockOwner = computed(() => {
    const id = repository()?.lockOwnerId;
    return id ? props.items.find((item) => item.id === id && item.status !== "Completed") : undefined;
  });
  const terminal = createTerminalSession(sessionKey,
    () => seededTests() ? [{ command: testCommand, output: testOutput }] : [],
    (command) => seededTests() && command === testCommand ? testOutput : commandOutput(command, cwd(), [], branch()));
  effect(() => {
    sessionKey();
    if (visible() && hasRepository()) terminal.revealPrompt();
  });
  const selectRepository = (id: string) => batch(() => {
    selections.update((previous) => new Map(previous).set(taskKey(), id));
    terminal.focusPrompt();
  });

  return <>{() => visible() && (
    <View accessibilityLabel="Task terminal panel" class="min-h-0 min-w-0 flex-1 bg-[#101013]" onLayout={terminal.revealPrompt}>
      <View class="h-[38px] shrink-0 flex-row items-center gap-2 border-b border-[#26262b] bg-[#121215] px-2.5">
        {hasRepository() && (
          <Menu align="start" offset={4} popupClass="rounded-lg border border-[#303037] bg-[#151518] p-1 shadow-xl"
            popupStyle={{ width: 216 }} trigger={
              <View role="button" accessibilityLabel="Task terminal repository" accessibilityHint={repository()?.title}
                class="h-[26px] shrink-0 flex-row items-center gap-1.5 rounded-md border border-[#2d2d33] bg-[#17171b] px-2 hover:bg-[#232329] focus-visible:border-[#729ce3]">
                <Icon name="terminal" size={12} />
                <Text class="font-mono text-xs text-[#eeeef2]">{repository()?.title}</Text>
                <Icon name="chevron" size={10} />
              </View>
            }>
            {repositories().map(({ id, title }) => (
              <MenuItem accessibilityLabel={`Terminal repository: ${title}`} role="menuitemradio" checked={id === repository()?.id}
                class="relative h-7 flex-row items-center gap-2 rounded-md px-2 pr-6 hover:bg-[#202026] checked:bg-[#232329] focus:bg-[#282830]"
                indicatorClass="absolute right-2" indicator={<View>{id === repository()?.id && <Icon name="check" size={11} color="#62c99d" />}</View>}
                onSelect={() => selectRepository(id)}>
                <Icon name="folder" size={11} />
                <Text class="font-mono text-[11px] text-[#dedee6]">{title}</Text>
              </MenuItem>
            ))}
          </Menu>
        )}
        <Text class="shrink-0 rounded border border-[#292930] bg-[#1a1a1f] px-1.5 py-0.5 font-mono text-[10px] text-[#9696a5]">
          {props.task?.number ? `Task #${props.task.number}` : "Task"}
        </Text>
        {lockOwner() && (
          <View class="min-w-0 max-w-[390px] shrink flex-row items-center gap-1.5 rounded border border-[#62451e] bg-[#292014] px-1.5 py-0.5">
            <Icon name="lock" size={10} color="#e9b343" />
            <Text class="min-w-0 shrink line-clamp-1 font-mono text-[10px] text-[#efc15e]">Agent lock · {lockOwner()?.title}</Text>
          </View>
        )}
        <View class="min-w-0 flex-1 flex-row items-center gap-2">
          {hasRepository() && <>
            <View class="h-3.5 w-px shrink-0 bg-[#26262b]" />
            <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#777786]">{cwd()}</Text>
          </>}
        </View>
        {hasRepository() && windowSize().width >= 700 && <View class="shrink-0 flex-row items-center gap-1">
          <Icon name="branch" size={11} />
          <Text class="font-mono text-[10px] text-[#9292a0]">{branch()}</Text>
        </View>}
        {hasRepository() && <Button accessibilityLabel="Clear task terminal" class={clearClass} onPress={terminal.clear}>
          <Text class="text-[11px] text-[#a7a7b4]">Clear</Text>
        </Button>}
        <IconButton label="Close task terminal" icon="close" size={13} class="h-6 w-6" onPress={props.onClose} />
      </View>
      {hasRepository() ? <TerminalTranscript label="Task terminal transcript" promptLabel="Task terminal command" session={terminal}
        heading={`${cwd()} (${branch()})`} placeholder={`Run command in ${repository()?.title}...`} />
        : <Text class="px-3 py-3 text-xs text-[#a3a3b1]">This task has no modified repositories.</Text>}
    </View>
  )}</>;
}
