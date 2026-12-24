import { Clipboard, Scroll, View, cleanup, signal, untracked, type InputRef, type ScrollRef } from "nsh";
import { Button } from "nsh/base";
import { Input, Text } from "./fontScale";
import { Icon, IconButton } from "./workspaceUI";
import { terminalCommand } from "./terminalCommand";

type Block = { command: string; output: string; styled?: string; code?: number; elapsed?: number };

const colors = ["#909099", "#ff797f", "#20d9a4", "#efbf61", "#7baaff", "#ce99ec", "#66d5ee", "#eeeeef"];

function coloredOutput(text: string) {
  let color = "#e7e7ed";
  return text.split(/(\x1b\[[0-9;]*m)/).map((part) => {
    if (!part.startsWith("\x1b[")) return part ? <Text style={{ color }}>{part}</Text> : null;
    for (const code of part.slice(2, -1).split(";").map(Number)) {
      if (code === 0 || code === 39) color = "#e7e7ed";
      if (code >= 30 && code <= 37) color = colors[code - 30];
      if (code >= 90 && code <= 97) color = colors[code - 90];
    }
    return null;
  });
}

export function createSessionCommands(props: {
  send: (text: string) => Promise<boolean>;
  ask: (text: string) => void;
  setCwd: (path: string) => void;
  fail: (text: string) => void;
}) {
  const blocks = signal<Block[]>([]);
  const draft = signal("");
  const live = signal(false);
  const running = signal(false);
  let input: InputRef | undefined;
  let scroll: ScrollRef | undefined;
  let pending: ReturnType<typeof terminalCommand> | undefined;
  let started = 0;
  let terminal = "";
  const history = new Map<string, Block[]>();
  let outputTimer: ReturnType<typeof setTimeout> | undefined;
  let queued = "";
  let timer: ReturnType<typeof setTimeout> | undefined;

  const update = (output: string, code?: number, styled?: string) => {
    const last = blocks().at(-1);
    if (!last || !pending) return;
    const elapsed = code === undefined ? undefined : (Date.now() - started) / 1000;
    blocks.set([...blocks().slice(0, -1), { ...last, output, styled, code, elapsed }]);
    if (code !== undefined) {
      pending = undefined;
      running.set(false);
    }
    if (!timer) timer = setTimeout(() => {
      timer = undefined;
      scroll?.scrollToEnd({ animated: false });
    }, 16);
  };

  const run = async (command: string) => {
    if (pending || !command.trim()) return;
    props.fail("");
    started = Date.now();
    try {
      pending = terminalCommand(command, started.toString(36));
      running.set(true);
      blocks.set([...blocks().slice(-99), { command, output: "" }]);
      const request = pending;
      if (!await props.send(request.input)) throw new Error("The terminal is disconnected.");
      if (draft() === command) draft.set("");
    } catch (err) {
      if (pending) update(String(err), 1);
      else props.fail(String(err));
    }
  };

  function CommandBlock({ block }: { block: Block }) {
    const transcript = () => "$ " + block.command + "\n" + block.output;
    return (
      <View accessibilityLabel={`Command: ${block.command}`} class="group shrink-0 gap-2 rounded-lg p-2 hover:bg-[#111215]">
        <View class="flex-row items-center gap-2">
          <Text class="font-mono text-[13px] text-[#22d6a2]">❯</Text>
          <Text class="min-w-0 flex-1 font-mono text-[13px] text-[#f1f1f4]">{block.command}</Text>
          <View class="pointer-events-none flex-row items-center gap-1 opacity-0 group-hover:pointer-events-auto group-hover:opacity-100 group-focus-within:pointer-events-auto group-focus-within:opacity-100">
            <Button accessibilityLabel="Ask about command" class="h-5 flex-row items-center gap-1 px-1"
              onPress={() => props.ask("\n" + transcript() + "\n")}>
              <Icon name="bubble" size={11} color="#7aa2f7" /><Text class="text-[11px] text-[#b9c9e8]">Ask</Text>
            </Button>
            <IconButton label="Copy command and output" icon="copy" size={11} onPress={() => void Clipboard.writeText(transcript())} />
            <IconButton label="Rerun command" icon="refresh" size={11} disabled={running()} onPress={() => void run(block.command)} />
          </View>
          <Text class={`font-mono text-[11px] ${block.code ? "text-[#ef8188]" : "text-[#21d5a1]"}`}>
            {block.code === undefined ? "…" : block.code === 0 ? "✓" : `exit ${block.code}`}
          </Text>
          {block.elapsed !== undefined && <Text class="font-mono text-[10.5px] text-dev-muted">{block.elapsed.toFixed(3)}s</Text>}
        </View>
        {block.output && <Text class="pl-3 font-mono text-[12px] leading-[20px] text-[#e7e7ed]">{block.styled ? coloredOutput(block.styled) : block.output}</Text>}
      </View>
    );
  }

  function Transcript() {
    cleanup(() => {
      input = undefined;
      scroll = undefined;
    });
    return (
      <View class="absolute inset-0 bg-[#0b0c0e]">
        <Scroll ref={(node) => { scroll = node; }} class="min-h-0 flex-1" contentClass="gap-1 px-2.5 py-2">
          {() => blocks().map((block) => <CommandBlock block={block} />)}
        </Scroll>
        <View class="h-10 shrink-0 flex-row items-center gap-2 border-t border-dev-divider bg-[#0e0f12] px-4">
          <Text class="font-mono text-[13px] text-[#22d6a2]">❯</Text>
          <Input ref={(node) => { input = node; }} accessibilityLabel="Run a command" autoFocus
            autoCorrect={false} autoCapitalize="none" placeholder={running() ? "Command running…" : "Run a command…"}
            class="h-full min-w-0 flex-1 font-mono text-[12px] text-dev-body placeholder:text-dev-subtle"
            value={draft()} onChange={({ value }) => draft.set(value)} onSubmit={({ text }) => void run(text)} />
          {running() && <IconButton label="Interrupt command" icon="stop" onPress={() => {
            void props.send("\x03");
            if (outputTimer) clearTimeout(outputTimer);
            flush();
            update(blocks().at(-1)?.output ?? "", 130);
            live.set(true);
          }} />}
        </View>
      </View>
    );
  }

  function flush() {
    outputTimer = undefined;
    const frame = pending?.read(queued);
    queued = "";
    if (!frame) return;
    if (frame.cwd) props.setCwd(frame.cwd);
    update(frame.output, frame.code, frame.styled);
  }
  cleanup(() => {
    if (timer) clearTimeout(timer);
    if (outputTimer) clearTimeout(outputTimer);
  });
  return {
    Transcript, live, running,
    focus: () => input?.focus(),
    clear: () => blocks.set(pending ? blocks().slice(-1) : []),
    switchTerminal(id: string) {
      if (terminal === id) return;
      if (terminal) history.set(terminal, untracked(blocks));
      terminal = id;
      blocks.set(history.get(id) ?? []);
      draft.set("");
      live.set(false);
    },
    read(text: string) {
      if (!pending) return;
      queued += text;
      if (queued.length > 131072) queued = queued.slice(0, 65536) + queued.slice(-65536);
      if (!outputTimer) outputTimer = setTimeout(flush, 32);
    },
    exit(code: number) {
      if (outputTimer) clearTimeout(outputTimer);
      flush();
      update(blocks().at(-1)?.output ?? "", code);
    },
  };
}
