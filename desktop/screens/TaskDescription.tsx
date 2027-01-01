import { View, effect, signal } from "nsh";
import { TaskHost } from "devcroft/native";
import { Text } from "./fontScale";
import { RichMarkdownEditor, assetName } from "./RichMarkdownEditor";
import { MessageImage, type PreviewImage } from "./RichMessage";
import { ImagePreview } from "./ImagePreview";

const prefix = "task-images/";

export function TaskDescriptionEditor(props: {
  workspaceId: string;
  label: string;
  markdown: string;
  busy: boolean;
  autoFocus?: boolean;
  embedded?: boolean;
  onChange: (markdown: string) => void;
  onPending: (pending: boolean) => void;
}) {
  const error = signal("");
  return (
    <View class="min-h-0 shrink gap-1">
      <View class={props.embedded ? "h-96 min-h-0 shrink" : "h-48 overflow-hidden rounded-lg border border-border bg-dev-field"}>
        <RichMarkdownEditor label={props.label} placeholder={props.embedded ? "Add details or paste a screenshot…" : "Write a description or paste a screenshot…"}
          autoFocus={props.autoFocus} markdown={props.markdown} editable={!props.busy}
          imagePrefix={prefix} loadImage={(name) => TaskHost.image(props.workspaceId, name)}
          putImage={(data) => TaskHost.putImage(props.workspaceId, data)}
          onChange={(value) => props.onChange(value.replace(/\n$/, ""))} onPastePending={props.onPending} onError={error.set} />
      </View>
      {!!error() && <Text role="alert" class={`text-xs text-dev-error-label ${props.embedded ? "px-5 pb-3" : ""}`}>{error()}</Text>}
    </View>
  );
}

export function TaskImage(props: { workspaceId: string; src: string; alt: string }) {
  const loaded = signal<{ src: string; workspaceId: string; uri: string }>();
  const uri = () => {
    const image = loaded();
    return image?.src === props.src && image.workspaceId === props.workspaceId ? image.uri : "";
  };
  const preview = signal<PreviewImage>();
  effect(() => {
    const src = props.src;
    const name = src.slice(prefix.length);
    const workspaceId = props.workspaceId;
    if (!src.startsWith(prefix) || !assetName.test(name)) return;
    let active = true;
    void TaskHost.image(workspaceId, name).then((uri) => {
      if (active) loaded.set({ src, workspaceId, uri });
    }).catch(() => {});
    return () => { active = false; };
  });
  const alt = () => props.alt || "Screenshot";
  return <>
    {uri() ? <MessageImage src={uri()} alt={alt()} onPreview={preview.set} /> : <Text>{alt()}</Text>}
    {preview() && <ImagePreview src={preview()!.src} alt={preview()!.alt} onClose={() => preview.set(undefined)} />}
  </>;
}
