import { Scroll, View, batch, computed, effect, platform, signal, type JSX, type ScrollRef, type ViewRef } from "nsh";
import { paneBorderStyle, registerPane } from "./navigation/paneRegistry";
import { setActivePane } from "./navigation/navigationStore";
import { hintRef, invalidateHintsOnScroll } from "./navigation/hintRegistry";
import { Text, TextView, scaleFont } from "./fontScale";
import { Button, Editor, MenuButton, type EditorRef } from "nsh/base";
import { ContentHost, type ArtifactBodyDto, type ArtifactRevisionDto, type ArtifactSummaryDto } from "devcroft-next/native";
import { ArtifactHtmlPreview } from "./ArtifactHtmlPreview";
import { TaskLinkMenu } from "./TaskLinkMenu";
import { markdownEditorRange, markdownPreviewRange, revealMarkdownRange, type ArtifactAnchor } from "./artifactAnchors";
import { formatRelativeTime } from "./hostUtils";
import { Icon, IconButton, glassStyle, segmentedToolbarClass, toolbarButtonClass } from "./workspaceUI";

const controlClass = "h-7 shrink-0 flex-row items-center justify-center gap-1.5 rounded-md border border-[#303037] bg-[#17171c] px-2 hover:bg-[#24242b] selected:bg-[#262734] focus-visible:border-[#819bf6]";

export function artifactFormat(mimeType: string) {
  return mimeType === "text/markdown" ? "Markdown" : "HTML";
}

export type ArtifactLocation = { artifactId: string; rev: number; anchor?: ArtifactAnchor };

export function ArtifactView(props: {
  workspaceId: string;
  selection: () => ArtifactLocation | null;
  metadata: () => ArtifactSummaryDto | undefined;
  historyVersion: () => number;
  attachesToConversation: () => boolean;
  inspectorOpen: boolean;
  onToggleInspector?: () => void;
  originControls?: () => JSX.Element;
  onMetadataLoaded: (metadata: ArtifactSummaryDto) => void;
  onAttach: (anchor: ArtifactAnchor) => string | undefined;
  onOpenRevision: (workspaceId: string, artifactId: string, rev: number) => void;
}) {
  const body = signal<ArtifactBodyDto | null>(null);
  const history = signal<ArtifactRevisionDto[]>([]);
  const bodyError = signal("");
  const historyError = signal("");
  const bodyRetry = signal(0);
  const historyRetry = signal(0);
  const mode = signal<"preview" | "source">("preview");
  const attachError = signal("");
  const selected = signal<ArtifactAnchor["selection"] | null>(null);
  const previewRangeUnavailable = signal(false);
  const requested = computed(() => props.selection()?.anchor?.selection);
  const artifactId = computed(() => props.selection()?.artifactId);
  const rev = computed(() => props.selection()?.rev);
  let artifactContainerRef: ViewRef | undefined;
  let bodyScroll: ScrollRef | undefined;
  let bodyScrollY = 0;

  effect(() => {
    return registerPane({
      id: "center",
      focusTarget: () => artifactContainerRef,
      move: (delta) => {
        bodyScrollY = Math.max(0, bodyScrollY + delta * 72);
        bodyScroll?.scrollTo({ y: bodyScrollY, animated: false });
      },
      halfPage: (dir) => {
        bodyScrollY = Math.max(0, bodyScrollY + dir * 260);
        bodyScroll?.scrollTo({ y: bodyScrollY, animated: false });
      },
      top: () => {
        bodyScrollY = 0;
        bodyScroll?.scrollTo({ y: 0, animated: false });
      },
      bottom: () => {
        bodyScroll?.scrollToEnd({ animated: false });
      },
    });
  });

  effect(() => {
    props.workspaceId;
    artifactId();
    batch(() => {
      history.set([]);
    });
  });

  effect(() => {
    artifactId();
    rev();
    const selection = requested();
    batch(() => {
      mode.set(selection?.kind === "markdown" ? "source" : "preview");
      selected.set(null);
      attachError.set("");
      previewRangeUnavailable.set(false);
    });
  });

  effect(() => {
    const id = artifactId();
    const revision = rev();
    if (!id || !revision) return;
    const { workspaceId } = props;
    bodyRetry();
    let current = true;
    batch(() => {
      body.set(null);
      bodyError.set("");
    });
    void ContentHost.getArtifact(workspaceId, id, revision).then(
      (value) => {
        if (!current) return;
        batch(() => {
          body.set(value);
          props.onMetadataLoaded(value.artifact);
        });
      },
      (error) => { if (current) bodyError.set(String(error)); },
    );
    return () => { current = false; };
  });

  effect(() => {
    const id = artifactId();
    if (!id) return;
    const { workspaceId } = props;
    props.historyVersion();
    historyRetry();
    let current = true;
    historyError.set("");
    void ContentHost.listArtifactRevisions(workspaceId, id).then(
      (value) => { if (current) history.set(value); },
      (error) => { if (current) historyError.set(String(error)); },
    );
    return () => { current = false; };
  });

  const currentBody = computed(() => {
    const value = body();
    return value && value.artifact.artifactId === artifactId() && value.rev === rev() ? value : null;
  });
  const metadata = () => props.metadata() ?? currentBody()?.artifact;
  const markdown = () => metadata()?.mimeType === "text/markdown";
  const canPreview = () => markdown() || platform.os === "macos";
  const sourceVisible = () => !canPreview() || mode() === "source";
  const document = computed(() => {
    const content = currentBody()?.content;
    return content === undefined || !markdown() ? null : { markdown: content, options: { html: false, images: false } };
  });
  const renderedText = computed(() => {
    const value = document();
    return value ? TextView.plainText(TextView.parse(value.markdown, value.options)) : "";
  });
  const changeMode = (next: "preview" | "source") => batch(() => {
    if (mode() === next) return;
    mode.set(next);
    selected.set(null);
    previewRangeUnavailable.set(false);
  });
  const attach = () => {
    const value = currentBody();
    if (!value) return;
    const selection = selected() ?? { kind: "document" as const, quote: value.artifact.title || value.artifact.artifactId };
    attachError.set(props.onAttach({ kind: "artifact", artifact_id: value.artifact.artifactId, rev: value.rev, selection }) ?? "");
  };
  const selectedRevision = () => history().find((revision) => revision.rev === rev());

  return (
    <View
      ref={(node) => { artifactContainerRef = node; }}
      focusable
      accessibilityLabel="Artifact viewer"
      class="min-h-0 min-w-0 flex-1 border border-transparent bg-[#0b0b0e]"
      style={paneBorderStyle("center")}
      onFocusIn={() => setActivePane("center")}
    >
      <View class="shrink-0 flex-row flex-wrap items-center gap-2 border-b border-[#26262d] bg-[#111115] px-3 py-2">
        <View class="min-w-0 flex-1 flex-row items-center gap-2">
          <View
            ref={hintRef({
              id: "artifact-viewer:header",
              label: "Artifact",
              paneId: "center",
              priority: 9,
              getYankText: () => currentBody()?.content || artifactId() || undefined,
            })}
            class="min-w-0 flex-1 gap-0.5"
          >
            <Text class="line-clamp-1 text-[13px] font-semibold text-[#efeff4]">{metadata()?.title ?? "Artifact"}</Text>
          </View>
          <MenuButton
            accessibilityLabel="Revision history"
            class={controlClass}
            disabled={!history().length}
            items={history().map((revision, index) => ({
              id: String(revision.rev),
              label: [
                `Revision ${revision.rev}${index === 0 ? " (latest)" : ""}`,
                revision.summary.slice(0, 70),
                revision.authorKind === "user" ? "User" : revision.authorKind === "agent" ? "Agent" : "",
                formatRelativeTime(revision.createdAtMs),
              ].filter(Boolean).join(" · "),
              checked: revision.rev === rev(),
            }))}
            onSelect={({ id }) => {
              const selectedId = artifactId();
              if (selectedId) props.onOpenRevision(props.workspaceId, selectedId, Number(id));
            }}
          >
            <Text class="text-[11px] text-[#d8d8e1]">Revision {rev()}</Text>
            <Icon name="chevron" size={10} />
          </MenuButton>
        </View>
        {currentBody() && canPreview() && (
          <View role="toolbar" accessibilityLabel="Artifact display mode" class={segmentedToolbarClass} style={glassStyle}>
            <Button
              ref={hintRef({ id: "artifact-viewer:preview", label: "Preview artifact", paneId: "center", onActivate: () => changeMode("preview") })}
              class={`${toolbarButtonClass} h-6`}
              selected={!sourceVisible()}
              onPress={() => changeMode("preview")}
            >
              <Text class="text-[11px] text-[#d8d8e1]">Preview</Text>
            </Button>
            <Button
              ref={hintRef({ id: "artifact-viewer:source", label: "Source artifact", paneId: "center", onActivate: () => changeMode("source") })}
              class={`${toolbarButtonClass} h-6`}
              selected={sourceVisible()}
              onPress={() => changeMode("source")}
            >
              <Text class="text-[11px] text-[#d8d8e1]">Source</Text>
            </Button>
          </View>
        )}
        <View class="min-w-0 flex-1 flex-row items-center justify-end gap-1">
          {metadata() && !metadata()?.archived && (
            <TaskLinkMenu workspaceId={props.workspaceId} entityId={artifactId() ?? ""} kind="artifact" />
          )}
          {props.onToggleInspector && (
            <IconButton label="Toggle artifact inspector" icon="panelRight" size={15}
              selected={props.inspectorOpen} onPress={props.onToggleInspector} />
          )}
        </View>
      </View>
      <View class="shrink-0 flex-row flex-wrap items-center gap-2 border-b border-[#26262d] px-3 py-1.5">
        {() => props.originControls?.()}
        <View class="min-w-0 flex-1">
          {metadata() && (
            <Text class="line-clamp-1 text-[11px] text-[#9696a3]">
              {artifactFormat(metadata()!.mimeType)}{metadata()!.archived ? " · Archived" : ""}
              {selectedRevision()?.summary ? ` · ${selectedRevision()!.summary}` : ""}
            </Text>
          )}
        </View>
        <Button class={toolbarButtonClass} disabled={!currentBody()} onPress={attach}>
          <Icon name="link" size={12} />
          <Text class="text-[11px] font-medium text-[#c8d7ff]">
            {selected()
              ? props.attachesToConversation() ? "Attach selection" : "New session with selection"
              : props.attachesToConversation() ? "Reference in chat" : "Discuss artifact"}
          </Text>
        </Button>
      </View>
      {!!attachError() && <Text role="alert" class="px-3 py-2 text-[12px] text-[#f2a8ac]">{attachError()}</Text>}
      {previewRangeUnavailable() && (
        <Text class="px-3 py-2 text-[12px] text-[#9696a3]">Select this passage in Source to attach it.</Text>
      )}
      {!!historyError() && (
        <View class="flex-row items-center gap-2 border-b border-[#32282d] px-3 py-2">
          <Text role="alert" class="flex-1 text-[12px] text-[#f2a8ac]">Could not load revision history. {historyError()}</Text>
          <Button class={controlClass} onPress={() => historyRetry.update((n) => n + 1)}>
            <Text class="text-[11px] text-[#d8d8e1]">Retry history</Text>
          </Button>
        </View>
      )}
      {() => {
        const value = currentBody();
        if (!value) {
          return (
            <View class="flex-1 items-center justify-center gap-2 p-5">
              {bodyError() ? (
                <>
                  <Text role="alert" class="text-[12px] text-[#f2a8ac]">Could not open revision {rev()}. {bodyError()}</Text>
                  <Button class={controlClass} onPress={() => bodyRetry.update((n) => n + 1)}>
                    <Text class="text-[11px] text-[#d8d8e1]">Retry revision</Text>
                  </Button>
                </>
              ) : <Text class="text-[12px] text-[#9696a3]">Loading revision {rev()}…</Text>}
            </View>
          );
        }
        const target = requested();
        if (sourceVisible()) {
          const reveal = target?.kind === "markdown" ? revealMarkdownRange(value.content, target) : null;
          const revealInEditor = (editor: EditorRef) => {
            if (reveal) editor.setSelections([reveal]);
          };
          return (
            <View class="min-h-0 flex-1">
              {((target?.kind === "markdown" && !reveal) || (target?.kind === "html" && !canPreview())) && (
                <Text role="alert" class="px-3 py-2 text-[12px] text-[#f2a8ac]">
                  The attached selection is unavailable in this revision.
                </Text>
              )}
              <Editor
                ref={revealInEditor}
                accessibilityLabel="Artifact source"
                class="min-h-0 flex-1 bg-[#0b0b0e]"
                value={value.content}
                language={markdown() ? "artifact.md" : "artifact.html"}
                fontSize={scaleFont(12)}
                readOnly
                folding={false}
                activeLine={false}
                onSelectionChange={({ selections }) => {
                  const selection = selections[selections.length - 1];
                  if (currentBody() === value && sourceVisible()) {
                    selected.set(markdown() && selection ? markdownEditorRange(value.content, selection) : null);
                  }
                }}
              />
            </View>
          );
        }
        if (!markdown()) {
          return <ArtifactHtmlPreview
            workspaceId={props.workspaceId}
            body={value}
            reveal={target?.kind === "html" ? { path: target.path, quote: target.quote } : null}
            onSelection={(locator) => {
              if (currentBody() === value && !sourceVisible()) {
                selected.set(locator ? { kind: "html", ...locator } : null);
              }
            }}
          />;
        }
        return (
          <Scroll
            ref={(node) => { bodyScroll = node; }}
            onScroll={({ offset }) => {
              invalidateHintsOnScroll();
              bodyScrollY = offset.y;
            }}
            class="min-h-0 flex-1"
            contentClass="items-center px-5 py-6"
          >
            <TextView
              markdown={value.content}
              options={{ html: false, images: false }}
              links="report"
              selectable
              class="w-full max-w-[740px]"
              onSelectionChange={({ text, start }) => {
                if (currentBody() !== value || sourceVisible()) return;
                const range = markdownPreviewRange(value.content, renderedText(), text, start);
                selected.set(range);
                previewRangeUnavailable.set(!!text.trim() && !range);
              }}
            />
          </Scroll>
        );
      }}
    </View>
  );
}
