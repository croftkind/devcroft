import { View, effect, nativeComponent, signal } from "nsh";
import { Text } from "./fontScale";
import { ContentHost, type ArtifactBodyDto, type ArtifactPreviewAssetDto } from "devcroft/native";
import { isHtmlLocator, type HtmlLocator } from "./artifactAnchors";
import { nextCommandId } from "./hostUtils";

export type ReviewMode = "annotate" | "interact";

type PreviewDocument = {
  token: string;
  content: string;
  initialMode: ReviewMode;
  assets: ArtifactPreviewAssetDto[];
  reveal: HtmlLocator | null;
};

type PreviewMessage =
  | { token: string; kind: "ready" }
  | { token: string; kind: "selection"; selection: HtmlLocator | null }
  | { token: string; kind: "reveal"; found: boolean };

const NativePreview = nativeComponent<
  { mode: ReviewMode; document: PreviewDocument; reveal: HtmlLocator | null },
  { message: PreviewMessage; error: { token: string; message: string } }
>("devcroft/artifact", { props: ["document", "reveal", "mode"], events: ["message", "error"] });

export function ArtifactHtmlPreview(props: {
  workspaceId: string;
  body: ArtifactBodyDto;
  mode: ReviewMode;
  reveal: HtmlLocator | null;
  onSelection: (locator: HtmlLocator | null) => void;
}) {
  const document = signal<PreviewDocument | null>(null);
  const ready = signal(false);
  const error = signal("");
  const missing = signal(false);
  effect(() => {
    const { workspaceId, body } = props;
    const artifactId = body.artifact.artifactId;
    const rev = body.rev;
    const content = body.content;
    const paths = body.assets.map(asset => asset.path);
    const token = nextCommandId("artifact-preview");
    let active = true;
    document.set(null);
    ready.set(false);
    error.set("");
    missing.set(false);
    const assets = paths.length ? ContentHost.getArtifactAssets({
      workspaceId,
      artifactId,
      rev,
      paths,
      rasterizeSvg: false,
    }) : Promise.resolve([]);
    void assets.then(
      (assets) => { if (active) document.set({ token, content, assets, initialMode: props.mode, reveal: null }); },
      (errorValue) => { if (active) error.set(`Could not load revision assets. ${String(errorValue)}`); },
    );
    return () => { active = false; };
  });

  effect(() => {
    if (!document() || ready() || error()) return;
    const timeout = setTimeout(() => error.set("The isolated HTML preview did not finish loading."), 10000);
    return () => clearTimeout(timeout);
  });

  return (
    <View class="min-h-0 flex-1">
      {!!error() ? (
        <Text role="alert" class="p-3 text-[12px] text-dev-error-label">{error()}</Text>
      ) : (
        <>
          {missing() && (
            <Text role="alert" class="px-3 py-2 text-[12px] text-dev-error-label">The attached selection is unavailable in this revision.</Text>
          )}
          {() => {
            const activeDocument = document();
            return activeDocument && (
              <NativePreview
                class="min-h-0 flex-1"
                accessibilityLabel="HTML artifact preview"
                document={activeDocument}
                mode={ready() ? props.mode : activeDocument.initialMode}
                reveal={props.reveal}
                onMessage={(message) => {
                  if (document()?.token !== message.token) return;
                  if (message.kind === "ready") ready.set(true);
                  if (message.kind === "reveal" && typeof message.found === "boolean") missing.set(!message.found);
                  if (props.mode === "annotate" && message.kind === "selection" && (message.selection === null || isHtmlLocator(message.selection))) {
                    props.onSelection(message.selection);
                  }
                }}
                onError={(event) => {
                  if (document()?.token === event.token) error.set(event.message);
                }}
              />
            );
          }}
        </>
      )}
    </View>
  );
}
