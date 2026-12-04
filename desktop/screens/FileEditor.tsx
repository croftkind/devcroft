import { View, computed } from "nsh";
import { Button, Editor } from "nsh/base";
import type { EditorBuffer } from "./editorStore";
import { Text, scaleFont } from "./fontScale";
import { MarkdownPreview } from "./MarkdownPreview";

export function FileEditor(props: {
  buffer: EditorBuffer;
  location: string;
  editorLabel: string;
  readOnly?: boolean;
  onTogglePreview: () => void;
  onChange: (value: string) => void;
}) {
  const name = computed(() => props.buffer.relPath.split("/").pop() ?? "");
  const isMarkdown = computed(() => /\.(?:md|markdown|mdx)$/i.test(name()));
  const previewOpen = computed(() => isMarkdown() && props.buffer.previewOpen);
  const isDirty = computed(() => props.buffer.content !== props.buffer.savedContent);

  return (
    <>
      <View class="h-[30px] shrink-0 flex-row items-center justify-between gap-2 border-b border-[#1f1f26] bg-[#0b0b0e] px-3">
        <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
          <Text class="shrink-0 font-mono text-[11px] text-[#6d6d7b]">{props.location}</Text>
          <Text class="shrink-0 font-mono text-[11px] text-[#4c4c58]">/</Text>
          <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#9b9ba9]">{props.buffer.relPath}</Text>
        </View>
        <Text class={`shrink-0 font-mono text-[10px] ${props.readOnly ? "text-[#eaa735]" : isDirty() ? "text-[#e9b343]" : "text-[#6d6d7b]"}`}>
          {props.readOnly ? "Read-only (Agent Lock)" : isDirty() ? "Modified" : "Writable"}
        </Text>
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
      <View class={previewOpen() ? "hidden" : "min-h-0 flex-1 bg-[#0b0b0e] pt-1.5"}>
        <Editor
          accessibilityLabel={`${props.editorLabel}: ${name()}`}
          class="min-h-0 flex-1 bg-[#0b0b0e]"
          value={props.buffer.content}
          language={name()}
          readOnly={props.readOnly || previewOpen()}
          fontSize={scaleFont(12.5)}
          lineHeight={21}
          folding={false}
          indentGuides={false}
          activeLine={!props.readOnly}
          classes={{
            gutter: "bg-[#0b0b0e] px-3",
            lineNumber: "text-[#545462]",
            content: "bg-[#0b0b0e] px-2",
          }}
          onChange={({ value }) => props.onChange(value)}
        />
      </View>
    </>
  );
}
