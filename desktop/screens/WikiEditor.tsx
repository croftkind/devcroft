import { Buffer } from "buffer";
import { Text, scaleFont, scaleLineHeight } from "./fontScale";
import { View, cleanup, computed, effect, signal, type ViewRef } from "nsh";
import {
  Button, Highlight, RichEditor, RichImage, RichLink, StarterKit, TableKit,
  TaskItem, TaskList, Typography, command, createRichEditor, setSuggestionOpen, setTextSelection, suggestion,
  type RichEditorFile, type RichNodeJSON,
} from "nsh/base";
import { WikiHost, type WikiSummaryDto } from "devcroft-next/native";
import { toolbarButtonClass } from "./workspaceUI";
import { createRichVimController } from "./navigation/vimRichEditor";
import { isNeovimPreset, navigationMode } from "./navigation/navigationStore";

const assetName = /^[a-f0-9]{64}\.(?:png|jpg|gif|webp)$/;
const editorImageLimit = 2 * 1024 * 1024;

export function wikiAssetPrefix(slug: string) {
  return "../".repeat(slug.split("/").length) + "assets/";
}

export function WikiButton(props: {
  label: string;
  onPress: () => void;
  disabled?: boolean;
  selected?: boolean;
  buttonRef?: (node: ViewRef) => void;
}) {
  return (
    <Button ref={props.buttonRef} class={`${toolbarButtonClass} h-7 disabled:opacity-40`}
      onPress={props.onPress} disabled={props.disabled} selected={props.selected}>
      <Text class="text-[11px] font-medium text-[#e0e0e8]">{props.label}</Text>
    </Button>
  );
}

export function WikiEditor(props: {
  markdown: string;
  slug: string;
  entries: WikiSummaryDto[];
  editable: boolean;
  onChange: (markdown: string) => void;
  onPastePending: (pending: boolean) => void;
  onError: (error: string) => void;
  onFocusReady?: (focusFn: (() => void) | undefined) => void;
}) {
  const prefix = wikiAssetPrefix(props.slug);
  const images = new Map<string, string>();
  const pending = signal(false);
  const vim = createRichVimController({
    paneId: "wiki-body",
    suggestionKey: "wiki",
    isEditable: () => props.editable && !pending(),
  });
  const editor = createRichEditor({
    content: props.markdown,
    format: "markdown",
    extensions: [
      StarterKit.configure({
        link: false, image: false, highlight: false, typography: false, taskItem: false, taskList: false,
      }),
      TableKit, TaskList, TaskItem.configure({ nested: true }),
      RichLink.configure({ protocols: ["devcroft"], openOnClick: false }),
      RichImage.configure({ allowBase64: true }),
      Highlight, Typography,
    ],
    plugins: [
      suggestion({ key: "wiki", char: "[[", anyPrefix: true, captureKeys: ["ArrowUp", "ArrowDown", "Enter"] }),
      vim.plugin,
    ],
  });
  vim.attachSession(editor);
  props.onFocusReady?.(() => editor.focus());
  effect(() => {
    isNeovimPreset();
    navigationMode();
    vim.syncCapturing();
  });
  let lastMarkdown = editor.getMarkdown();
  let active = true;
  let hydrating = false;
  const reportChange = () => {
    if (!active || hydrating) return;
    const value = editor.getMarkdown();
    if (lastMarkdown === value) return;
    lastMarkdown = value;
    props.onChange(value.replace(/data:image\/[a-zA-Z0-9.+-]+;base64,[A-Za-z0-9+/=]+/g, (uri) => images.get(uri) ?? uri));
  };
  const suggestionState = signal(editor.suggestion("wiki"));
  const selected = signal(0);
  const hasSelection = signal(false);
  const suggestions = computed(() => {
    const state = suggestionState();
    if (!state?.active || !state.open || state.query?.includes("]")) return [];
    const query = (state.query ?? "").toLowerCase();
    return props.entries.filter((entry) =>
      entry.slug.toLowerCase().includes(query) || entry.title.toLowerCase().includes(query),
    ).slice(0, 6);
  });

  const insertLink = (entry: WikiSummaryDto) => {
    const range = editor.suggestion("wiki")?.range;
    if (!range) return;
    editor.run(setTextSelection(range.from, range.to));
    editor.insertContent({
      type: "text", text: entry.title,
      marks: [{ type: "link", attrs: { href: `devcroft:wiki/${entry.slug}` } }],
    });
    editor.focus();
  };
  let lastKeyCount = 0;
  let lastQuery: string | null | undefined;
  const off = editor.on("transaction", () => {
    if (!active) return;
    const state = editor.suggestion("wiki");
    if (state?.query !== lastQuery) selected.set(0);
    lastQuery = state?.query;
    suggestionState.set(state);
    if (state?.active && state.open && !suggestions().length) editor.run(setSuggestionOpen(false, "wiki"));
    if (!state?.active || state.keyCount === lastKeyCount) {
      lastKeyCount = state?.keyCount ?? 0;
      return;
    }
    lastKeyCount = state.keyCount;
    const results = suggestions();
    if (!results.length) return;
    if (state.lastKey === "Enter") insertLink(results[selected() % results.length]);
    else selected.update((index) => (index + (state.lastKey === "ArrowUp" ? -1 : 1) + results.length) % results.length);
  });

  const doc = editor.getJSON();
  const visitImages = (node: RichNodeJSON, handle: (attrs: Record<string, unknown>) => void) => {
    if (node.type === "image" && node.attrs) handle(node.attrs);
    node.content?.forEach((child) => visitImages(child, handle));
  };
  const assets = new Map<string, Record<string, unknown>[]>();
  visitImages(doc, (attrs) => {
    const src = attrs.src;
    if (typeof src !== "string" || !src.startsWith(prefix)) return;
    const name = src.slice(prefix.length);
    if (!assetName.test(name)) return;
    const nodes = assets.get(name) ?? [];
    nodes.push(attrs);
    assets.set(name, nodes);
  });
  if (assets.size) {
    hydrating = true;
    pending.set(true);
    void Promise.all([...assets].map(async ([name, nodes]) => {
      try {
        const uri = await WikiHost.image(name);
        images.set(uri, prefix + name);
        nodes.forEach((attrs) => { attrs.src = uri; });
      } catch {
        // The original relative image path can still be edited.
      }
    })).then(() => {
      if (!active) return;
      editor.setContent(doc);
      lastMarkdown = editor.getMarkdown();
      hydrating = false;
      pending.set(false);
    });
  }

  const pasteImages = async (files: RichEditorFile[]) => {
    if (pending() || !props.editable) return;
    const imagesToPaste = files.filter(({ mime }) => mime.startsWith("image/"));
    if (!imagesToPaste.length) return;
    const selection = editor.selection;
    const from = selection.anchor ?? 1;
    const to = selection.head ?? from;
    pending.set(true);
    props.onPastePending(true);
    try {
      const nodes: RichNodeJSON[] = [];
      for (const file of imagesToPaste) {
        if (file.data.length > editorImageLimit) throw new Error("Wiki images must be 2 MiB or smaller.");
        const data = Buffer.from(file.data).toString("base64");
        const name = await WikiHost.putImage(data);
        const uri = `data:${file.mime};base64,${data}`;
        images.set(uri, wikiAssetPrefix(props.slug) + name);
        nodes.push({ type: "image", attrs: { src: uri, alt: file.name } });
      }
      if (active) {
        editor.run(setTextSelection(from, to));
        if (!editor.insertContent(nodes)) throw new Error("Could not insert the Wiki image at this selection.");
        reportChange();
        editor.focus();
      }
    } catch (error) {
      if (active) props.onError(String(error));
    } finally {
      if (active) {
        pending.set(false);
        props.onPastePending(false);
      }
    }
  };

  const style = (name: string) => {
    editor.run(command(name));
    editor.focus();
  };
  cleanup(() => {
    active = false;
    props.onFocusReady?.(undefined);
    vim.dispose();
    off();
    editor.dispose();
  });

  return (
    <View class="min-h-0 flex-1">
      {suggestions().length > 0 && (
        <View class="max-h-[214px] shrink-0 gap-0.5 rounded-lg border border-[#34343e] bg-[#19191f] p-1.5">
          {suggestions().map((entry, index) => (
            <Button class="h-7 flex-row items-center gap-2 rounded px-2 hover:bg-[#252530] selected:bg-[#293449]"
              selected={index === selected()} onPress={() => insertLink(entry)}>
              <Text class="text-[12px] text-[#e7e7ef]">{entry.title}</Text>
              <Text class="font-mono text-[10px] text-[#9b9baa]">{entry.slug}</Text>
            </Button>
          ))}
        </View>
      )}
      <RichEditor class="min-h-0 flex-1" editor={editor} editable={props.editable && !pending()}
        accessibilityLabel="Wiki rich editor" placeholder="Write your notes…"
        classes={{
          content: "px-5 py-3", placeholder: "text-[#838392]",
          nodes: { paragraph: "text-[#dfdfe8]", heading: "text-[#eef0f9]" },
          marks: { link: "text-[#91b7ff]" },
        }}
        styles={{
          content: { fontSize: scaleFont(14), lineHeight: scaleLineHeight(22, 14) },
          placeholder: { fontSize: scaleFont(14) },
          nodes: {
            paragraph: { fontSize: scaleFont(14), lineHeight: scaleLineHeight(22, 14) },
            "heading[level=1]": { fontSize: scaleFont(24), lineHeight: scaleLineHeight(32, 24) },
            "heading[level=2]": { fontSize: scaleFont(20), lineHeight: scaleLineHeight(27, 20) },
            "heading[level=3]": { fontSize: scaleFont(17), lineHeight: scaleLineHeight(23, 17) },
            codeBlock: { fontSize: scaleFont(13), lineHeight: scaleLineHeight(20, 13) },
          },
          marks: { code: { fontSize: scaleFont(13) } },
        }}
        onSelectionChange={({ selection }) => hasSelection.set(!selection.empty)}
        onChange={reportChange}
        onFocus={() => vim.onFocus()}
        onBlur={() => vim.onBlur()}
        onPasteFiles={({ paste }) => { void pasteImages(paste.files); }}
        bubbleMenu={hasSelection() && props.editable && !pending() ? (
          <View class="flex-row items-center gap-1 rounded-lg border border-[#363641] bg-[#17171d] p-1 shadow-xl">
            <WikiButton label="Bold" onPress={() => style("toggleBold")} />
            <WikiButton label="Italic" onPress={() => style("toggleItalic")} />
            <WikiButton label="Code" onPress={() => style("toggleCode")} />
            <WikiButton label="Highlight" onPress={() => style("toggleHighlight")} />
          </View>
        ) : undefined}
      />
    </View>
  );

}
