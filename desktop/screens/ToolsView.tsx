import { Buffer } from "buffer";
import { Text, scaleFont } from "./fontScale";
import { cleanup, Clipboard, Picker, View, batch, computed, effect, signal, type ViewRef } from "nsh";
import { paneBorderStyle, registerPane } from "./navigation/paneRegistry";
import { setActivePane } from "./navigation/navigationStore";
import { Button, DiffView, Editor, Tree, type EditorDiagnostic, type EditorRef, type TreeItem } from "nsh/base";
import { Icon, toolbarButtonClass, type SidebarSlot } from "./workspaceUI";

const editorClass = "min-h-0 min-w-0 flex-1 overflow-hidden rounded-lg border border-[#292931] bg-[#101014]";
const labelClass = "text-[11px] font-semibold text-[#a3a3b0]";

function ToolButton(props: { label: string; onPress: () => void; disabled?: boolean; selected?: boolean }) {
  return (
    <Button class={`${toolbarButtonClass} h-7 disabled:opacity-40`}
      onPress={props.onPress} disabled={props.disabled} selected={props.selected}>
      <Text class="text-[11px] font-medium text-[#dedee7]">{props.label}</Text>
    </Button>
  );
}

function Status(props: { message: string; error?: boolean }) {
  return (
    <>
      {!!props.message && (
        <Text role={props.error ? "alert" : undefined} accessibilityLiveRegion="polite" class={`text-[11px] ${props.error ? "text-[#f1a6ad]" : "text-[#a3a3b0]"}`}>
          {props.message}
        </Text>
      )}
    </>
  );
}

async function copy(text: string): Promise<string> {
  try {
    return await Clipboard.writeText(text) === "failed" ? "Clipboard unavailable." : "Copied.";
  } catch {
    return "Clipboard unavailable.";
  }
}

function toolEditor() {
  const value = signal("");
  let node: EditorRef | undefined;
  return {
    value,
    ref: (ref: EditorRef) => { node = ref; },
    replace: (next: string) => {
      node?.setValue(next);
      value.set(next);
    },
  };
}

type JsonNode =
  | { kind: "literal"; raw: string }
  | { kind: "array"; items: JsonNode[] }
  | { kind: "object"; entries: { key: string; value: JsonNode }[] };

function inspectJson(source: string): { node?: JsonNode; diagnostic?: EditorDiagnostic } {
  // Preserve numeric lexemes, exact string escapes, property order, and repeated keys.
  const whitespace = /[ \r\n\t]*/y;
  const string = /"(?:[^"\\\x00-\x1f]|\\(?:["\\/bfnrt]|u[0-9a-fA-F]{4}))*"/y;
  const literal = /-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?|true|false|null/y;
  let offset = 0;

  const token = (pattern: RegExp) => {
    pattern.lastIndex = offset;
    const match = pattern.exec(source);
    if (match) offset = pattern.lastIndex;
    return match?.[0];
  };
  const read = (char: string) => {
    token(whitespace);
    if (source[offset] !== char) return false;
    offset++;
    return true;
  };
  const parse = (depth: number): JsonNode => {
    if (depth > 256) throw new Error("The inspector supports up to 256 levels of nesting.");
    if (read("{")) {
      const entries: { key: string; value: JsonNode }[] = [];
      if (!read("}")) {
        do {
          token(whitespace);
          const key = token(string);
          if (key === undefined) throw new Error("Expected an object key in double quotes.");
          if (!read(":")) throw new Error("Expected a colon after the key.");
          entries.push({ key, value: parse(depth + 1) });
        } while (read(","));
        if (!read("}")) throw new Error("Expected a comma or closing brace.");
      }
      return { kind: "object", entries };
    }
    if (read("[")) {
      const items: JsonNode[] = [];
      if (!read("]")) {
        do {
          items.push(parse(depth + 1));
        } while (read(","));
        if (!read("]")) throw new Error("Expected a comma or closing bracket.");
      }
      return { kind: "array", items };
    }
    const raw = token(string) ?? token(literal);
    if (raw === undefined) throw new Error("Expected a JSON value.");
    return { kind: "literal", raw };
  };

  try {
    token(whitespace);
    if (offset === source.length) return {};
    const node = parse(0);
    token(whitespace);
    if (offset !== source.length) throw new Error("Unexpected text after the JSON value.");
    return { node };
  } catch (error) {
    const lines = source.slice(0, offset).split(/\r\n|\r|\n/);
    const start = { line: lines.length - 1, column: lines[lines.length - 1].length };
    const end = { ...start, column: start.column + (offset < source.length ? 1 : 0) };
    const message = `Line ${start.line + 1}, column ${start.column + 1}. ${(error as Error).message}`;
    return { diagnostic: { range: { start, end }, message, severity: "error" } };
  }
}

function renderJson(node: JsonNode, spaces: number, sortKeys: boolean, depth = 0): string {
  if (node.kind === "literal") return node.raw;
  const indent = " ".repeat(spaces * depth);
  const childIndent = indent + " ".repeat(spaces);
  const entries = node.kind === "object" && sortKeys
    ? [...node.entries].sort((a, b) => {
      const keyA: string = JSON.parse(a.key);
      const keyB: string = JSON.parse(b.key);
      return keyA < keyB ? -1 : keyA > keyB ? 1 : 0;
    })
    : node.kind === "object" ? node.entries : [];
  const children = node.kind === "object"
    ? entries.map(({ key, value }) => `${key}:${spaces ? " " : ""}${renderJson(value, spaces, sortKeys, depth + 1)}`)
    : node.items.map((item) => renderJson(item, spaces, sortKeys, depth + 1));
  const body = spaces && children.length
    ? `\n${childIndent}${children.join(`,\n${childIndent}`)}\n${indent}`
    : children.join(",");
  return node.kind === "object" ? `{${body}}` : `[${body}]`;
}

function jsonTree(node: JsonNode, id = "root", name = "Root"): TreeItem {
  if (node.kind === "literal") return { id, label: `${name}: ${node.raw}` };
  const children = node.kind === "object"
    ? node.entries.map(({ key, value }, index) => jsonTree(value, `${id}/${index}`, key))
    : node.items.map((value, index) => jsonTree(value, `${id}/${index}`, String(index)));
  return { id, label: `${name} ${node.kind === "object" ? `{${children.length}}` : `[${children.length}]`}`, children };
}

function JsonFormatter() {
  const editor = toolEditor();
  const input = editor.value;
  const spaces = signal<2 | 4>(2);
  const status = signal("");
  const parsed = computed(() => inspectJson(input()));
  const tree = computed(() => {
    const node = parsed().node;
    return node ? [jsonTree(node)] : [];
  });
  const apply = (indent: number, sortKeys = false) => {
    const node = parsed().node;
    if (node) editor.replace(renderJson(node, indent, sortKeys));
    status.set("");
  };
  const paste = async () => {
    try {
      const value = await Clipboard.readText();
      if (value) editor.replace(value);
      status.set(value ? "" : "Clipboard has no text.");
    } catch {
      status.set("Clipboard unavailable.");
    }
  };

  return (
    <View class="min-h-0 flex-1 gap-3">
      <View class="shrink-0 flex-row flex-wrap gap-1.5">
        <ToolButton label="2 spaces" selected={spaces() === 2} onPress={() => spaces.set(2)} />
        <ToolButton label="4 spaces" selected={spaces() === 4} onPress={() => spaces.set(4)} />
        <ToolButton label="Format" disabled={!parsed().node} onPress={() => apply(spaces())} />
        <ToolButton label="Minify" disabled={!parsed().node} onPress={() => apply(0)} />
        <ToolButton label="Sort Keys" disabled={!parsed().node} onPress={() => apply(spaces(), true)} />
        <ToolButton label="Paste" onPress={() => void paste()} />
        <ToolButton label="Copy" disabled={!input()} onPress={() => void copy(input()).then(status.set)} />
      </View>
      <Status message={parsed().diagnostic?.message ?? status()} error={!!parsed().diagnostic} />
      <View class="min-h-0 flex-1 flex-row gap-3">
        <Editor accessibilityLabel="JSON input" class={editorClass} ref={editor.ref} language="json" fontSize={scaleFont(12)}
          tabSize={spaces()} softWrap placeholder="Paste or type JSON"
          diagnostics={parsed().diagnostic ? [parsed().diagnostic!] : []}
          onChange={({ value }) => { input.set(value); status.set(""); }} />
        <View class="w-[37%] min-w-0 gap-2 rounded-lg border border-[#292931] bg-[#111115] p-2.5">
          <Text class={labelClass}>JSON Inspector</Text>
          <Tree accessibilityLabel="JSON Inspector" class="min-h-0 flex-1" items={tree()}
            defaultExpanded={["root"]} itemClass="h-6 rounded px-1 text-[11px] text-[#c7c7d4] hover:bg-[#212129] selected:bg-[#2d3040]"
            empty={<Text class="text-[11px] text-[#a3a3b0]">Enter valid JSON to inspect it.</Text>} />
        </View>
      </View>
    </View>
  );
}

function DiffChecker() {
  const before = toolEditor();
  const after = toolEditor();
  const layout = signal<"split" | "unified">("split");
  const swap = () => batch(() => {
    const previous = before.value();
    before.replace(after.value());
    after.replace(previous);
  });
  const clear = () => batch(() => { before.replace(""); after.replace(""); });

  return (
    <View class="min-h-0 flex-1 gap-3">
      <View class="shrink-0 flex-row flex-wrap gap-1.5">
        <ToolButton label="Split" selected={layout() === "split"} onPress={() => layout.set("split")} />
        <ToolButton label="Unified" selected={layout() === "unified"} onPress={() => layout.set("unified")} />
        <ToolButton label="Swap" disabled={!before.value() && !after.value()} onPress={swap} />
        <ToolButton label="Clear" disabled={!before.value() && !after.value()} onPress={clear} />
      </View>
      <View class="min-h-0 flex-1 flex-row gap-3">
        <View class="min-w-0 flex-1 gap-1.5">
          <Text class={labelClass}>Original</Text>
          <Editor accessibilityLabel="Original text" placeholder="Paste original text" class={editorClass}
            ref={before.ref} onChange={({ value }) => before.value.set(value)} softWrap fontSize={scaleFont(12)} />
        </View>
        <View class="min-w-0 flex-1 gap-1.5">
          <Text class={labelClass}>Modified</Text>
          <Editor accessibilityLabel="Modified text" placeholder="Paste modified text" class={editorClass}
            ref={after.ref} onChange={({ value }) => after.value.set(value)} softWrap fontSize={scaleFont(12)} />
        </View>
      </View>
      <View accessibilityLabel="Text differences" class="min-h-0 flex-1 gap-1.5">
        <Text class={labelClass}>Changes</Text>
        <DiffView class={editorClass} oldValue={before.value()} newValue={after.value()}
          layout={layout()} inline="wordAlt" softWrap fontSize={scaleFont(12)} />
      </View>
    </View>
  );
}

function encodeBase64(bytes: Uint8Array, urlSafe: boolean): string {
  const encoded = Buffer.from(bytes).toString("base64");
  return urlSafe ? encoded.replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "") : encoded;
}

function decodeBase64(text: string, urlSafe: boolean): string {
  const value = text.replace(/[\t\r\n ]/g, "");
  const pattern = urlSafe ? /^[A-Za-z0-9_-]*={0,2}$/ : /^[A-Za-z0-9+/]*={0,2}$/;
  const standard = value.replace(/-/g, "+").replace(/_/g, "/");
  const raw = standard.replace(/=+$/, "");
  if (!pattern.test(value) || raw.length % 4 === 1 || (value.includes("=") && value.length % 4 !== 0)) {
    throw new Error("Enter valid Base64 for the selected alphabet.");
  }
  const bytes = Buffer.from(raw.padEnd(Math.ceil(raw.length / 4) * 4, "="), "base64");
  if (bytes.toString("base64").replace(/=+$/, "") !== raw) {
    throw new Error("Enter valid Base64 for the selected alphabet.");
  }
  try {
    return new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes);
  } catch {
    throw new Error("This Base64 contains binary data. Text decoding requires UTF-8.");
  }
}

function Base64Tool() {
  const editor = toolEditor();
  const input = editor.value;
  const mode = signal<"encode" | "decode">("encode");
  const urlSafe = signal(false);
  const file = signal<{ name: string; bytes: Uint8Array } | null>(null);
  const status = signal("");
  const fileError = signal("");
  const result = computed(() => {
    try {
      const selected = file();
      const value = mode() === "encode"
        ? encodeBase64(selected?.bytes ?? new TextEncoder().encode(input()), urlSafe())
        : decodeBase64(input(), urlSafe());
      return { value, error: "" };
    } catch (error) {
      return { value: "", error: (error as Error).message };
    }
  });
  const changeMode = (next: "encode" | "decode") => batch(() => {
    mode.set(next);
    file.set(null);
    fileError.set("");
    status.set("");
  });
  const chooseFile = async () => {
    fileError.set("");
    status.set("");
    try {
      const [selected] = await Picker.pickFiles({ maxSize: 1024 * 1024 });
      if (!selected || mode() !== "encode") return;
      if (!selected.file) { fileError.set("Pick a file of 1 MiB or smaller."); return; }
      const bytes = new Uint8Array(await selected.file.arrayBuffer());
      if (mode() === "encode") file.set({ name: selected.name, bytes });
    } catch {
      fileError.set("Could not read the selected file.");
    }
  };
  const swap = () => batch(() => {
    const value = result().value;
    changeMode(mode() === "encode" ? "decode" : "encode");
    editor.replace(value);
  });

  return (
    <View class="min-h-0 flex-1 gap-3">
      <View class="shrink-0 flex-row flex-wrap gap-1.5">
        <ToolButton label="Encode" selected={mode() === "encode"} onPress={() => changeMode("encode")} />
        <ToolButton label="Decode" selected={mode() === "decode"} onPress={() => changeMode("decode")} />
        <ToolButton label="Standard" selected={!urlSafe()} onPress={() => { urlSafe.set(false); status.set(""); }} />
        <ToolButton label="URL-safe" selected={urlSafe()} onPress={() => { urlSafe.set(true); status.set(""); }} />
        {mode() === "encode" && <ToolButton label="Pick File…" onPress={() => void chooseFile()} />}
        <ToolButton label="Swap" disabled={!!file() || !!result().error || !input()} onPress={swap} />
        <ToolButton label="Copy Output" disabled={!result().value} onPress={() => void copy(result().value).then(status.set)} />
      </View>
      <Status message={fileError() || result().error || status()} error={!!(fileError() || result().error)} />
      <View class="min-h-0 flex-1 flex-row gap-3">
        <View class="min-w-0 flex-1 gap-1.5">
          <Text class={labelClass}>{mode() === "encode" ? "UTF-8 input" : "Base64 input"}</Text>
          {file() && (
            <View class={`${editorClass} items-start gap-2 p-3`}>
              <Text class="text-xs text-[#dedee7]">{file()!.name}</Text>
              <ToolButton label="Use Text Input" onPress={() => { file.set(null); fileError.set(""); status.set(""); }} />
            </View>
          )}
          <View class={file() ? "hidden" : "min-h-0 flex-1"}>
            <Editor accessibilityLabel="Base64 tool input" class={editorClass} ref={editor.ref} softWrap
              lineNumbers={false} fontSize={scaleFont(12)} placeholder="Paste or type input"
              onChange={({ value }) => { input.set(value); status.set(""); }} />
          </View>
        </View>
        <View class="min-w-0 flex-1 gap-1.5">
          <Text class={labelClass}>{mode() === "encode" ? "Base64 output" : "UTF-8 output"}</Text>
          <Editor accessibilityLabel="Base64 tool output" class={editorClass} value={result().value}
            readOnly softWrap lineNumbers={false} fontSize={scaleFont(12)} />
        </View>
      </View>
    </View>
  );
}

function JwtInspector() {
  const token = signal("");
  const data = computed(() => {
    if (!token().trim()) return null;
    try {
      const parts = token().trim().split(".");
      if (parts.length !== 3 || parts.some((part) => !/^[a-zA-Z0-9_-]*$/.test(part))) throw new Error();
      const [header, payload] = parts.slice(0, 2).map((part) => JSON.parse(decodeBase64(part, true)));
      if (![header, payload].every((value) => value && typeof value === "object" && !Array.isArray(value))) throw new Error();
      const expiry = typeof payload.exp === "number" ? new Date(payload.exp * 1000) : undefined;
      return { header: JSON.stringify(header, null, 2), payload: JSON.stringify(payload, null, 2),
        signature: parts[2], expires: expiry && Number.isFinite(expiry.getTime()) ? expiry.toISOString() : undefined };
    } catch {
      return null;
    }
  });
  return (
    <View class="min-h-0 flex-1 gap-2">
      <View class="h-24">
        <Editor accessibilityLabel="JWT input" class={editorClass} softWrap lineNumbers={false}
          placeholder="Paste a JWT" fontSize={scaleFont(12)} onChange={({ value }) => token.set(value)} />
      </View>
      <Status message={token().trim() && !data() ? "Enter a three-part JWT with a JSON header and payload." : "Decoded locally. Signature and claims are unverified."}
        error={!!token().trim() && !data()} />
      {data() && (
        <>
          <View class="min-h-0 flex-1 flex-row gap-3">
            {(["header", "payload"] as const).map((key) => (
              <View class="min-w-0 flex-1 gap-1.5">
                <Text class={labelClass}>{key === "header" ? "Header" : "Payload"}</Text>
                <Editor accessibilityLabel={`JWT ${key}`} class={editorClass} value={data()?.[key] ?? ""}
                  language="json" readOnly softWrap lineNumbers={false} fontSize={scaleFont(12)} />
              </View>
            ))}
          </View>
          <Text class={labelClass}>Expiry · {data()?.expires ?? "No valid expiry claim"}</Text>
          <Text class="line-clamp-2 font-mono text-[11px] text-dev-muted">Signature · {data()?.signature || "Empty"}</Text>
        </>
      )}
    </View>
  );
}

const tools = ["JSON Formatter", "Diff Checker", "Base64", "JWT Inspector"] as const;

export function ToolsView(props: {
  onSidebar: (slot: SidebarSlot | null, owner?: SidebarSlot) => void;
  onChoose: () => void;
}) {
  const selected = signal<(typeof tools)[number]>("JSON Formatter");
  let containerRef: ViewRef | undefined;

  const sidebar: SidebarSlot = {
    render: () => (
      <View class="gap-0.5 px-2">
        <Text class="px-2 py-2 text-[10px] font-semibold uppercase tracking-wide text-dev-caption">Utilities</Text>
        {tools.map((tool) => (
          <Button selected={selected() === tool} onPress={() => { selected.set(tool); props.onChoose(); }}
            class="h-8 flex-row items-center gap-2 rounded-[9px] px-2 hover:bg-[#ffffff0e] selected:bg-[#ffffff1c]">
            <Icon name={tool === "JSON Formatter" ? "fileCode" : tool === "Diff Checker" ? "branch" : tool === "JWT Inspector" ? "shield" : "code"} size={13} color="#83b6f9" />
            <Text class="text-[12.5px] text-dev-body">{tool}</Text>
          </Button>
        ))}
      </View>
    ),
  };
  props.onSidebar(sidebar);
  cleanup(() => props.onSidebar(null, sidebar));

  const stepTool = (delta: number) => {
    const idx = tools.indexOf(selected());
    const next = tools[(idx + delta + tools.length) % tools.length];
    if (next) selected.set(next);
  };

  effect(() => {
    return registerPane({
      id: "center",
      focusTarget: () => containerRef,
      move: (delta) => stepTool(delta),
      top: () => selected.set(tools[0]),
      bottom: () => selected.set(tools[tools.length - 1]),
      collapse: () => {
        stepTool(-1);
        return true;
      },
      expand: () => {
        stepTool(1);
        return true;
      },
    });
  });

  return (
    <View
      ref={(node) => { containerRef = node; }}
      focusable
      class="min-h-0 min-w-0 flex-1 gap-3 border border-transparent bg-dev-canvas p-4"
      style={paneBorderStyle("center")}
      onFocusIn={() => setActivePane("center")}
    >
      <Text class="text-[20px] font-semibold text-dev-foreground">{selected()}</Text>
      <View class={selected() === "JSON Formatter" ? "min-h-0 flex-1" : "hidden"}><JsonFormatter /></View>
      <View class={selected() === "Diff Checker" ? "min-h-0 flex-1" : "hidden"}><DiffChecker /></View>
      <View class={selected() === "JWT Inspector" ? "min-h-0 flex-1" : "hidden"}><JwtInspector /></View>
      <View class={selected() === "Base64" ? "min-h-0 flex-1" : "hidden"}><Base64Tool /></View>
    </View>
  );
}
