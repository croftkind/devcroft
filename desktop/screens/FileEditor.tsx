import { View, cleanup, computed, signal } from "nsh";
import { Button, Editor, type EditorRef } from "nsh/base";
import type { EditorBuffer } from "./editorStore";
import { Input, Text, scaleFont } from "./fontScale";
import { Icon } from "./workspaceUI";
import { MarkdownPreview } from "./MarkdownPreview";
import { createVimEditorController } from "./navigation/vimEditor";

type PromptKind = "search-forward" | "search-backward" | "command";

export function FileEditor(props: {
  buffer: EditorBuffer;
  location: string;
  editorLabel: string;
  readOnly?: boolean;
  onOpenLockOwner?: () => void;
  onTogglePreview: () => void;
  onChange: (value: string) => void;
  onAsk?: () => void;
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
      <View class="min-h-[33px] shrink-0 flex-row flex-wrap items-center justify-between gap-2 border-b border-[#1f1f26] bg-dev-canvas px-3">
        {props.buffer.scope === "session_repo" ? (
          <>
            <View class="min-w-0 flex-1 flex-row items-center">
              <Text class="min-w-0 shrink line-clamp-1 font-mono text-[11px] text-[#747484]">{props.location} / {props.buffer.relPath.slice(0, -name().length)}</Text>
              <Text class="min-w-0 shrink line-clamp-1 font-mono text-[11px] font-medium text-dev-body">{name()}</Text>
            </View>
            <Text class="shrink-0 font-mono text-[10.5px] text-dev-muted">
              {language()} · {lineCount()} {lineCount() === 1 ? "line" : "lines"}
            </Text>
            {props.readOnly ? (
              <Button accessibilityLabel={props.onOpenLockOwner ? "Open lock owner thread" : "Read-only"}
                disabled={!props.onOpenLockOwner} onPress={props.onOpenLockOwner}
                class="h-6 shrink-0 flex-row items-center gap-1 border-l border-dev-divider pl-2 hover:bg-[#ffffff08]">
                <Icon name="lock" size={10} color="#efb742" />
                <Text class="text-[11px] text-[#efb742]">Read-only</Text>
              </Button>
            ) : <Text class="shrink-0 text-[11px] text-dev-muted">{isDirty() ? "Modified" : "Writable"}</Text>}
          </>
        ) : (
          <>
            <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
              <Text class="shrink-0 font-mono text-[11px] text-[#6d6d7b]">{props.location}</Text>
              <Text class="shrink-0 font-mono text-[11px] text-[#4c4c58]">/</Text>
              <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#d8d8e2]">{props.buffer.relPath}</Text>
            </View>
            <Text class={`shrink-0 font-mono text-[10px] ${props.readOnly ? "text-[#eaa735]" : isDirty() ? "text-[#e9b343]" : "text-[#6d6d7b]"}`}>
              {props.readOnly ? "Read-only (Agent Lock)" : isDirty() ? "Modified" : "Writable"}
            </Text>
            <Text class="shrink-0 font-mono text-[10px] text-[#858594]">
              {language()} · {lineCount()} {lineCount() === 1 ? "line" : "lines"}
            </Text>
          </>
        )}
        {props.onAsk && (
          <Button accessibilityLabel="Ask about file" onPress={props.onAsk}
            class="h-6 flex-row items-center gap-1 border-l border-dev-divider pl-2 hover:bg-[#ffffff08]">
            <Icon name="bubble" size={11} color="#8fbdf1" /><Text class="text-[11px] text-[#bed2ed]">Ask</Text>
          </Button>
        )}
        {isMarkdown() && (
          <Button
            accessibilityLabel={previewOpen() ? "Show raw Markdown" : "Show Markdown preview"}
            onPress={props.onTogglePreview}
            class="h-5 shrink-0 items-center justify-center rounded border border-[#303545] bg-[#171a23] px-2 hover:bg-[#232838]"
          >
            <Text class="text-[10.5px] font-medium text-[#c5d5f8]">{previewOpen() ? "Raw Markdown" : "Preview"}</Text>
          </Button>
        )}
      </View>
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
          fontSize={scaleFont(props.buffer.scope === "session_repo" ? 12 : 13)}
          lineHeight={props.buffer.scope === "session_repo" ? 19 : 21}
          folding
          indentGuides={false}
          activeLine={props.buffer.scope === "session_repo" || !props.readOnly}
          search={searchQuery() ? { query: searchQuery() } : null}
          classes={{
            gutter: "bg-dev-canvas px-3",
            lineNumber: "text-[#545462]",
            content: "bg-dev-canvas px-2",
          }}
          onChange={({ value }) => props.onChange(value)}
          onFocus={() => vim.onFocus()}
          onBlur={() => vim.onBlur()}
        />
        {promptKind() && (
          <View
            accessibilityLabel={promptKind() === "command" ? "Editor ex command bar" : "Editor search bar"}
            class="h-7 shrink-0 flex-row items-center gap-1.5 border-t border-[#282b3a] bg-[#101219] px-2.5"
          >
            <Text class="font-mono text-[12px] font-semibold text-[#8ab4fb]">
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
              class="h-6 min-w-0 flex-1 bg-transparent font-mono text-[11.5px] text-[#eef0f8] placeholder:text-[#666b7d]"
            />
          </View>
        )}
      </View>
    </>
  );
}
