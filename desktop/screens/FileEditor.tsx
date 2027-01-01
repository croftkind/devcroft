import { token, View, cleanup, computed, effect, signal, type JSX } from "nsh";
import { Editor, type EditorRef, type EditorSelection } from "nsh/base";
import { Button } from "../ui";
import type { EditorBuffer } from "./editorStore";
import { Input, Text, scaleFont } from "./fontScale";
import { Icon } from "./workspaceUI";
import { MarkdownPreview } from "./MarkdownPreview";
import { comparePos, createVimEditorController, sliceRange } from "./navigation/vimEditor";

type PromptKind = "search-forward" | "search-backward" | "command";

export type FileExcerpt = { path: string; lines: string; text: string };

export function FileEditor(props: {
  buffer: EditorBuffer;
  location: string;
  editorLabel: string;
  readOnly?: boolean;
  onTogglePreview: () => void;
  onChange: (value: string) => void;
  onAsk?: (excerpt?: FileExcerpt) => void;
  notice?: () => JSX.Element;
  onSave?: () => Promise<boolean> | boolean;
  onClose?: () => void;
  onScroll?: (y: number) => void;
  onEditorRef?: (ref: EditorRef | undefined) => void;
}) {
  const name = computed(() => props.buffer.relPath.split("/").pop() ?? "");
  const language = computed(() => {
    const ext = name().split(".").pop()?.toLowerCase() ?? "";
    const labels: Record<string, string> = {
      rs: "Rust", go: "Go", ts: "TypeScript", tsx: "TSX", js: "JavaScript", jsx: "JSX",
      py: "Python", md: "Markdown", markdown: "Markdown", yml: "YAML", sh: "Shell", swift: "Swift",
    };
    return labels[ext] ?? (name().includes(".") ? ext.toUpperCase() : "Text");
  });
  const lineCount = computed(() => {
    const text = props.buffer.content;
    let count = 1;
    for (let i = 0; i < text.length - 1; i++) if (text[i] === "\n") count++;
    return count;
  });
  const isMarkdown = computed(() => /\.(?:md|markdown|mdx)$/i.test(name()));
  const previewOpen = computed(() => isMarkdown() && props.buffer.previewOpen);
  const isDirty = computed(() => props.buffer.content !== props.buffer.savedContent);

  const selection = signal<EditorSelection | undefined>();
  effect(() => {
    props.buffer.relPath;
    props.buffer.sessionId;
    props.buffer.workspaceRepoId;
    previewOpen();
    selection.set(undefined);
  });
  const ask = () => {
    const range = selection();
    if (!range || previewOpen()) return props.onAsk?.();
    const { anchor, head } = range;
    const [start, end] = comparePos(anchor, head) <= 0 ? [anchor, head] : [head, anchor];
    const text = sliceRange(props.buffer.content.split("\n"), { start, end });
    const last = end.column ? end.line + 1 : end.line;
    const lines = last > start.line + 1 ? `L${start.line + 1}–${last}` : `L${start.line + 1}`;
    props.onAsk?.(text.trim() ? { path: props.buffer.relPath, lines, text } : undefined);
  };

  let editorRef: EditorRef | undefined;
  let promptSubmitted = false;
  const searchQuery = signal("");
  const promptKind = signal<PromptKind | null>(null);
  const promptValue = signal("");

  const vim = createVimEditorController({
    paneId: "editor-code",
    getRef: () => editorRef,
    isReadOnly: () => Boolean(props.readOnly || previewOpen()),
    onOpenPrompt: (kind) => {
      promptSubmitted = false;
      promptValue.set("");
      promptKind.set(kind);
    },
    onSetSearch: (query) => {
      searchQuery.set(query);
    },
    onSave: () => (props.onSave ? props.onSave() : false),
    onClose: () => props.onClose?.(),
  });

  cleanup(() => {
    props.onEditorRef?.(undefined);
    vim.dispose();
  });

  const submitPrompt = () => {
    const kind = promptKind();
    if (!kind) return;
    const raw = promptValue();
    promptSubmitted = true;
    promptKind.set(null);
    promptValue.set("");
    if (kind === "command") {
      vim.executeExCommand(raw);
    } else {
      vim.executeSearch(raw, kind === "search-forward" ? "forward" : "backward");
    }
  };

  const cancelPrompt = () => {
    if (promptSubmitted) {
      promptSubmitted = false;
      return;
    }
    if (!promptKind()) return;
    promptKind.set(null);
    promptValue.set("");
    vim.returnToNormal();
  };

  return (
    <>
      <View class="min-h-[33px] shrink-0 flex-row flex-wrap items-center justify-between gap-2 border-b border-dev-divider bg-dev-canvas px-3">
        <View class="min-w-0 flex-1 flex-row items-center">
          <Text class="min-w-0 shrink line-clamp-1 font-mono text-(length:--text-meta) text-dev-caption">{props.location} / {props.buffer.relPath.slice(0, -name().length)}</Text>
          <Text class="min-w-0 shrink line-clamp-1 font-mono text-(length:--text-meta) font-medium text-dev-body">{name()}</Text>
        </View>
        <Text class="shrink-0 font-mono text-(length:--text-meta) text-dev-muted">
          {language()} · {lineCount()} {lineCount() === 1 ? "line" : "lines"}
        </Text>
        {props.readOnly ? (
          <View class="h-6 shrink-0 flex-row items-center gap-1 border-l border-dev-divider pl-2">
            <Icon name="lock" size={10} color={token("dev-caution")} />
            <Text class="text-xs text-dev-caution">Read-only</Text>
          </View>
        ) : <Text class="shrink-0 text-xs text-dev-muted">{isDirty() ? "Modified" : "Writable"}</Text>}
        {props.onAsk && (
          <Button embedded accessibilityLabel="Ask about file" onPress={ask}
            class="h-6 flex-row items-center gap-1 border-l border-dev-divider pl-2 hover:bg-dev-row-hover">
            <Icon name="bubble" size={11} color={token("dev-link")} /><Text class="text-xs text-dev-link">Ask</Text>
          </Button>
        )}
        {isMarkdown() && (
          <Button embedded
            accessibilityLabel={previewOpen() ? "Show raw Markdown" : "Show Markdown preview"}
            onPress={props.onTogglePreview}
            class="h-5 shrink-0 items-center justify-center rounded border border-dev-link/35 bg-dev-hover px-2 hover:bg-dev-link/20"
          >
            <Text class="text-(length:--text-meta) font-medium text-dev-link">{previewOpen() ? "Raw Markdown" : "Preview"}</Text>
          </Button>
        )}
      </View>
      {props.notice?.()}
      {previewOpen() && <MarkdownPreview markdown={props.buffer.content} />}
      <View class={previewOpen() ? "hidden" : "min-h-0 flex-1 bg-dev-canvas pt-1.5"}>
        <Editor
          ref={(node) => {
            editorRef = node;
            props.onEditorRef?.(node);
          }}
          accessibilityLabel={`${props.editorLabel}: ${name()}`}
          class="min-h-0 flex-1 bg-dev-canvas"
          value={props.buffer.content}
          language={name()}
          onScroll={({ offset }) => props.onScroll?.(offset.y)}
          readOnly={props.readOnly || previewOpen()}
          fontSize={scaleFont(12)}
          lineHeight={19}
          folding
          indentGuides={false}
          activeLine={props.buffer.scope === "session_repo" || !props.readOnly}
          search={searchQuery() ? { query: searchQuery() } : null}
          classes={{
            gutter: "bg-dev-canvas px-3",
            lineNumber: "text-dev-subtle",
            content: "bg-dev-canvas px-2",
          }}
          onSelectionChange={({ selections }) => {
            const range = selections.at(-1);
            selection.set(range && comparePos(range.anchor, range.head) !== 0 ? range : undefined);
          }}
          onChange={({ value }) => props.onChange(value)}
          onFocus={() => vim.onFocus()}
          onBlur={() => vim.onBlur()}
        />
        {promptKind() && (
          <View
            accessibilityLabel={promptKind() === "command" ? "Editor ex command bar" : "Editor search bar"}
            class="h-7 shrink-0 flex-row items-center gap-1.5 border-t border-dev-link/35 bg-dev-panel px-2.5"
          >
            <Text class="font-mono text-xs font-semibold text-dev-link">
              {promptKind() === "command" ? ":" : promptKind() === "search-forward" ? "/" : "?"}
            </Text>
            <Input
              accessibilityLabel={promptKind() === "command" ? "Vim ex command" : "Vim search query"}
              autoFocus
              value={promptValue()}
              onChange={({ value }) => {
                promptValue.set(value);
                if (promptKind() !== "command") {
                  searchQuery.set(value);
                }
              }}
              submitBehavior="submit"
              onSubmit={submitPrompt}
              onBlur={cancelPrompt}
              placeholder={promptKind() === "command" ? "w, q, wq, or line number…" : "Search in buffer…"}
              class="h-6 min-w-0 flex-1 bg-transparent font-mono text-(length:--text-meta) text-dev-foreground placeholder:text-dev-link"
            />
          </View>
        )}
      </View>
    </>
  );
}
