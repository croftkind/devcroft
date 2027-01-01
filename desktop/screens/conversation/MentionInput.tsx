import { batch, cleanup, effect, signal, untracked } from "nsh";
import {
  Document, History, Paragraph, RichEditor, RichEditorPlugin, createRichEditor, defineExtension,
  insertContentAt, setTextSelection, type RichNodeJSON,
} from "nsh/base";
import { scaleFont, scaleLineHeight } from "../fontScale";
import { registerFocusedInput, unregisterFocusedInput } from "../navigation/navigationStore";
import { MentionChip } from "./MentionChip";
import { mentionSource, represents, type Mention, type MentionPart } from "./mentions";
import type { ConversationController } from "./conversationController";

function atom(mention: Mention, text = mentionSource(mention)): RichNodeJSON {
  return { type: "mention", attrs: { text, mention } };
}

function documentFor(parts: MentionPart[]): RichNodeJSON {
  const lines: RichNodeJSON[][] = [[]];
  for (const { text, mention } of parts) {
    if (mention) lines[lines.length - 1].push(atom(mention, text));
    else text.split("\n").forEach((line, i) => {
      if (i) lines.push([]);
      if (line) lines[lines.length - 1].push({ type: "text", text: line });
    });
  }
  return { type: "doc", content: lines.map(content => ({ type: "paragraph", content })) };
}

export function MentionInput(input: { controller: ConversationController }) {
  const controller = input.controller;
  const { props, autocomplete, composerFocused } = controller;
  const height = signal(32);
  const send = new RichEditorPlugin("send").captureKeys(["Enter"], () => {
    if (autocomplete.visible()) autocomplete.accept();
    else controller.submit(editor.getText());
  });
  const editor = createRichEditor({
    extensions: [
      defineExtension({
        name: "composer", priority: 1000, addProseMirrorPlugins: () => [send],
        addKeyboardShortcuts: () => ({
          "Shift-Enter": { command: "splitBlock" }, "Alt-Enter": { command: "splitBlock" },
        }),
      }),
      Document, Paragraph, History,
      defineExtension({ name: "text", node: { group: "inline" } }),
      defineExtension({
        name: "mention",
        node: { inline: true, group: "inline", atom: true, selectable: false,
          attrs: { text: { default: "" }, mention: { default: null } }, renderText: "{text}" },
        addNodeView: () => node => (
          <MentionChip mention={node.node.attrs.mention} onOpenArtifact={props.onOpenArtifactRevision}
            onOpenFile={props.onOpenFile} onOpenWiki={props.onOpenWiki} />
        ),
      }),
    ],
  });
  send.capturing = true;
  let lastText = "";
  // Only actual editor atoms own attachments. Pasting a Markdown link into
  // plain text must not silently attach its destination to the request.
  let previous: Extract<Mention, { kind: "artifact" }>[] = [];
  const artifactMentions = () => (editor.doc.content ?? []).flatMap(line =>
    (line.content ?? []).flatMap(node => {
      const mention = node.attrs?.mention as Mention | undefined;
      return mention?.kind === "artifact" ? [mention] : [];
    }));
  const change = () => {
    const text = editor.getText();
    if (text === lastText) return;
    lastText = text;
    const next = text.includes("$") ? artifactMentions() : [];
    batch(() => {
      for (const anchor of props.draftAnchors) {
        if (previous.some(m => represents(m, anchor))
          && !next.some(m => represents(m, anchor))) props.onRemoveArtifactAnchor(anchor);
      }
      for (const mention of next) {
        if (!previous.some(m => m.id === mention.id && m.rev === mention.rev)
          && !props.draftAnchors.some(a => represents(mention, a))) {
          props.onAddDraftAnchor?.({ kind: "artifact", artifact_id: mention.id, rev: mention.rev,
            selection: { kind: "document", quote: mention.title } });
        }
      }
      previous = next;
      controller.edits.changeText(text);
    });
  };
  controller.input = {
    focus: () => editor.focus(),
    complete(query, mention) {
      const to = editor.selection.head ?? 1;
      const from = to - query.length;
      if (from < 1 || editor.textBetween(from, to) !== query) return;
      if (!editor.run(insertContentAt({ from, to }, [atom(mention), { type: "text", text: " " }]))) return;
      change();
      editor.focus();
    },
  };
  effect(() => {
    const text = props.draft;
    if (lastText === text) return;
    lastText = text;
    untracked(() => {
      const doc = documentFor(controller.draftParts());
      editor.setContent(doc);
      previous = artifactMentions();
      const end = doc.content!.reduce((pos, line) =>
        pos + 2 + line.content!.reduce((n, node) => n + (node.text?.length ?? 1), 0), -1);
      editor.run(setTextSelection(end));
    });
  });
  const autoFocus = untracked(() => !props.inactive
    && (!!props.composerFocusRequest || (!props.emptyState && !props.snapshot?.items.length)));
  cleanup(() => unregisterFocusedInput(editor));
  return (
    <RichEditor accessibilityLabel="Message" autoFocus={autoFocus} editor={editor}
      placeholder={controller.composerPlaceholder()} class="shrink-0" style={{ height: Math.max(32, Math.min(200, height())) }}
      classes={{ content: "p-0", placeholder: "text-dev-placeholder", nodes: { paragraph: "m-0 text-dev-foreground" } }}
      styles={{ content: { fontSize: scaleFont(14), lineHeight: scaleLineHeight(20, 14) },
        nodes: { paragraph: { fontSize: scaleFont(14), lineHeight: scaleLineHeight(20, 14) } } }}
      onContentSizeChange={({ contentSize }) => height.set(Math.ceil(contentSize.height))}
      onFocus={() => { registerFocusedInput(editor); composerFocused.set(true); }}
      onBlur={() => { unregisterFocusedInput(editor); composerFocused.set(false); }}
      onChange={change}
      pasteMaxSize={12 * 1024 * 1024}
      onPasteFiles={({ paste }) => { void controller.pasteFiles(paste.files, paste.uris, paste.tooLarge.length > 0); }}
    />
  );
}
