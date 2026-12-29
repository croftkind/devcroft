import {
  token,
  Clipboard,
  Image,
  Scroll,
  View,
  batch,
  keymap,
  computed,
  effect,
  platform,
  signal,
  untracked,
  type JSX,
  type ScrollRef,
  type Signal,
  type ViewRef,
} from "nsh";
import { paneBorderStyle, registerPane } from "./navigation/paneRegistry";
import { setActivePane, showToast } from "./navigation/navigationStore";
import { Text, scaleFont } from "./fontScale";
import { Editor, type EditorRef } from "nsh/base";
import { MenuButton, Button, Dialog, Popover } from "../ui";
import { ContentHost, type ArtifactBodyDto, type ArtifactRevisionDto, type ArtifactSummaryDto } from "devcroft/native";
import { ArtifactDiff } from "./ArtifactDiff";
import { MarkdownPreview } from "./MarkdownPreview";
import { ArtifactHtmlPreview, type ReviewMode } from "./ArtifactHtmlPreview";
import { TaskLinkMenu } from "./TaskLinkMenu";
import { markdownEditorRange, markdownPreviewRange, revealMarkdownRange, type ArtifactAnchor } from "./artifactAnchors";
import { formatRelativeTime, nextCommandId } from "./hostUtils";
import { Icon, glassControlStyle, headerPillButtonClass, toolbarButtonClass, type CenterHeaderSlot } from "./workspaceUI";

export function artifactFormat(mimeType: string) {
  return mimeType === "text/markdown" ? "Markdown" : mimeType === "text/html" ? "HTML" : "Image";
}

export type ArtifactLocation = { artifactId: string; rev: number; anchor?: ArtifactAnchor };

export function createArtifactView(props: {
  tab: {
    body: Signal<ArtifactBodyDto | null>;
    history: Signal<ArtifactRevisionDto[]>;
    mode: Signal<"preview" | "source" | "diff">;
    location?: ArtifactLocation;
  };
  workspaceId: string;
  selection: () => ArtifactLocation | null;
  metadata: () => ArtifactSummaryDto | undefined;
  historyVersion: () => number;
  originControls?: (close: () => void) => JSX.Element;
  onMetadataLoaded: (metadata: ArtifactSummaryDto) => void;
  onAttach: (anchor: ArtifactAnchor) => string | undefined;
  onOpenRevision: (workspaceId: string, artifactId: string, rev: number) => void;
}) {
  const { body, mode, history } = props.tab;
  const actionsOpen = signal(false);
  const detailsOpen = signal(false);
  const reviewMode = signal<ReviewMode>("interact");
  const confirmation = signal<{ artifactId: string; rev: number; expectedRev: number; commandId: string }>();
  const restoring = signal(false);
  const setReviewMode = (next: ReviewMode) => batch(() => {
    reviewMode.set(next);
    if (next === "interact") selected.set(null);
  });
  const bodyError = signal("");
  const historyError = signal("");
  const bodyRetry = signal(0);
  const historyRetry = signal(0);
  const attachError = signal("");
  const selected = signal<ArtifactAnchor["selection"] | null>(null);
  const previewRangeUnavailable = signal(false);
  const requested = computed(() => props.selection()?.anchor?.selection);
  const artifactId = computed(() => props.selection()?.artifactId);
  const rev = computed(() => props.selection()?.rev);
  let artifactContainerRef: ViewRef | undefined;
  let bodyScroll: ScrollRef | undefined;
  let bodyScrollY = 0;
  let sourceEditor: EditorRef | undefined;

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
      itemShortcutLabels: { p: "Preview/Source", a: "Annotate/Interact" },
      canItemAction: { p: () => Boolean(currentBody() && canPreview() && !image()), a: () => htmlPreview() },
      itemActions: {
        a: () => {
          if (htmlPreview()) setReviewMode(reviewMode() === "annotate" ? "interact" : "annotate");
        },
        p: () => {
          if (currentBody() && canPreview() && !image()) {
            changeMode(sourceVisible() ? "preview" : "source");
          }
        },
      },
    });
  });

  effect(() => {
    props.workspaceId;
    artifactId();
    history.set([]);
  });

  effect(() => {
    artifactId();
    rev();
    const selection = requested();
    batch(() => {
      const location = props.selection();
      if (location && location !== props.tab.location) {
        props.tab.location = location;
        mode.set(selection?.kind === "markdown" ? "source" : "preview");
        reviewMode.set("interact");
      }
      actionsOpen.set(false);
      confirmation.set(undefined);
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
    bodyError.set("");
    // Revisions are immutable. Replacing an identical body rebuilds the native web view.
    const cached = untracked(body);
    if (cached?.artifact.artifactId === id && cached.rev === revision) return;
    let current = true;
    void ContentHost.getArtifact({ workspaceId, artifactId: id, rev: revision }).then(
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
    void ContentHost.listArtifactRevisions({ workspaceId, artifactId: id }).then(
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
  const image = () => metadata()?.mimeType.startsWith("image/") ?? false;
  const canPreview = () => markdown() || image() || platform.os === "macos";
  const htmlPreview = () => currentBody()?.artifact.mimeType === "text/html" && canPreview() && mode() === "preview";
  effect(() => {
    if (!htmlPreview() || confirmation()) return;
    return keymap.bind("mod+alt+a", () => setReviewMode(reviewMode() === "annotate" ? "interact" : "annotate"),
      { when: "notEditing", overFocused: true });
  });
  const latest = () => Math.max(history()[0]?.rev ?? 0, metadata()?.latestRev ?? 0, currentBody()?.artifact.latestRev ?? 0);
  const restore = async () => {
    const request = confirmation();
    if (!request || restoring()) return;
    const workspaceId = props.workspaceId;
    restoring.set(true);
    attachError.set("");
    try {
      const restored = await ContentHost.restoreArtifactRevision({ workspaceId, ...request });
      if (confirmation() !== request) return;
      batch(() => {
        props.onMetadataLoaded(restored);
        historyRetry.update(n => n + 1);
        props.onOpenRevision(workspaceId, request.artifactId, restored.latestRev);
      });
    } catch (error) {
      if (confirmation() === request) {
        attachError.set(String(error));
        historyRetry.update(n => n + 1);
      }
    } finally {
      restoring.set(false);
      if (confirmation() === request) confirmation.set(undefined);
    }
  };
  const sourceVisible = () => !image() && (!canPreview() || mode() === "source");
  const changeMode = (next: "preview" | "source" | "diff") => batch(() => {
    if (mode() === next) return;
    mode.set(next);
    selected.set(null);
    previewRangeUnavailable.set(false);
  });
  const attach = () => {
    const value = currentBody();
    if (!value) return;
    const selection = selected() ?? { kind: "document" as const, quote: value.title || value.artifact.title || value.artifact.artifactId };
    attachError.set(props.onAttach({ kind: "artifact", artifact_id: value.artifact.artifactId, rev: value.rev, selection }) ?? "");
  };
  const selectedRevision = () => history().find((revision) => revision.rev === rev());

  const copyContent = async () => {
    const artifact = currentBody();
    if (!artifact || image()) return;
    actionsOpen.set(false);
    const result = await Clipboard.writeText(artifact.content).catch(() => "failed");
    if (result === "failed") showToast("Could not copy artifact", "error");
    else showToast("Copied artifact", "success");
  };

  const scrolled = signal(false);
  effect(() => { currentBody(); mode(); scrolled.set(false); });
  const centerHeaderSlot: CenterHeaderSlot = {
    scrolledTitle: () => scrolled() ? `${metadata()?.title}${latest() > 1 ? ` · v${rev()}` : ""}` : undefined,
    scrollToTop: () => sourceVisible() ? sourceEditor?.setScrollOffset({ x: 0, y: 0 }) : bodyScroll?.scrollTo({ y: 0, animated: true }),
    leading: () => (
      <View class="min-w-0 shrink flex-row items-center">
        <MenuButton
          accessibilityLabel="Revision history"
          class="min-w-0 shrink flex-row items-center gap-2 rounded-md px-1 py-1 hover:bg-dev-row-hover"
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
          <Icon name={markdown() ? "fileCode" : "layers"} size={13} color={markdown() ? token("dev-positive") : token("dev-violet")} />
          <Text class="min-w-0 shrink line-clamp-1 text-[13px] font-semibold text-dev-foreground">{currentBody()?.title || metadata()?.title || "Artifact"}</Text>
          {latest() > 1 && <Text class="font-mono text-[11px] text-dev-caption">v{rev()}</Text>}
          {metadata()?.archived && <Text class="text-[11px] text-dev-muted">Archived</Text>}
        </MenuButton>
      </View>
    ),
    center: () => () => (currentBody() && canPreview() ? (
      <View role="toolbar" accessibilityLabel="Artifact display mode" class="shrink-0 flex-row items-center rounded-md border border-dev-divider bg-dev-row-hover p-px">
        <Button accessibilityLabel="Preview" embedded
          class="h-5 justify-center rounded px-2 hover:bg-dev-row-hover selected:bg-dev-row-selected"
          selected={mode() === "preview"}
          onPress={() => changeMode("preview")}
        >
          <Text class="text-[11px] text-dev-body">Preview</Text>
        </Button>
        {!image() && <Button accessibilityLabel="Source" embedded
          class="h-5 justify-center rounded px-2 hover:bg-dev-row-hover selected:bg-dev-row-selected"
          selected={sourceVisible()}
          onPress={() => changeMode("source")}
        >
          <Text class="text-[11px] text-dev-body">Source</Text>
        </Button>}
        {latest() > 1 && <Button accessibilityLabel="Diff" embedded class={toolbarButtonClass} selected={mode() === "diff"} onPress={() => changeMode("diff")}>
          <Text class="text-xs text-dev-body">Diff</Text>
        </Button>}
      </View>
    ) : null),
    trailing: () => (
      <>
        {selected() && (
          <Button embedded accessibilityLabel="Attach selection" class={toolbarButtonClass} onPress={attach}>
            <Icon name="clip" size={12} color={token("dev-link")} />
            <Text class="text-[11px] text-dev-link">Attach selection</Text>
          </Button>
        )}
        <Popover placement="bottom" align="end" offset={6} open={actionsOpen()}
          onOpenChange={({ open }) => { actionsOpen.set(open); detailsOpen.set(false); }}
          popupClass="rounded-lg border border-dev-divider bg-dev-panel p-1 shadow-xl"
          trigger={<Button iconOnly embedded accessibilityLabel="Artifact actions" class="h-[22px] w-[22px] items-center justify-center rounded-md border border-dev-divider bg-dev-row-hover hover:bg-dev-row-hover">
            <Icon name="more" size={13} />
          </Button>}>
          <View class="gap-1">
            {() => props.originControls?.(() => actionsOpen.set(false))}
            <Button accessibilityLabel="Artifact details" embedded class={toolbarButtonClass} onPress={() => detailsOpen.update(open => !open)}>
              <Icon name={detailsOpen() ? "chevron" : "chevronRight"} size={12} />
              <Text class="text-xs text-dev-body">Artifact details</Text>
            </Button>
            {detailsOpen() && <View class="w-64 gap-1 px-2 pb-2">
              <Text class="text-xs text-dev-caption">{[metadata() && artifactFormat(metadata()!.mimeType), `v${rev()}`, selectedRevision() && formatRelativeTime(selectedRevision()!.createdAtMs)].filter(Boolean).join(" · ")}</Text>
              {!!selectedRevision()?.summary && <Scroll class="max-h-48"><View selectable><Text class="text-xs text-dev-body">{selectedRevision()?.summary}</Text></View></Scroll>}
            </View>}
            <Button accessibilityLabel={selected() ? "Reference selection in chat" : "Reference in chat"} embedded class={toolbarButtonClass} disabled={!currentBody()} onPress={() => { actionsOpen.set(false); attach(); }}>
              <Icon name="clip" size={12} color={token("dev-link")} />
              <Text class="text-[11px] text-dev-body">{selected() ? "Reference selection in chat" : "Reference in chat"}</Text>
            </Button>
            {currentBody() && !image() && (
              <Button accessibilityLabel="Copy content" embedded class={toolbarButtonClass} onPress={() => void copyContent()}>
                <Icon name="copy" size={12} />
                <Text class="text-xs text-dev-body">Copy content</Text>
              </Button>
            )}
            {currentBody() && currentBody()!.rev < latest() && (
              <Button accessibilityLabel="Restore this revision" embedded class={toolbarButtonClass} disabled={restoring()} onPress={() => {
                actionsOpen.set(false);
                confirmation.set({ artifactId: artifactId()!, rev: rev()!, expectedRev: latest(), commandId: nextCommandId("restore-artifact") });
              }}>
                <Text class="text-xs text-dev-body">Restore this revision</Text>
              </Button>
            )}
            {metadata() && !metadata()?.archived && (
              <TaskLinkMenu workspaceId={props.workspaceId} entityId={artifactId() ?? ""} kind="artifact" />
            )}
          </View>
        </Popover>
      </>
    ),
  };

  return { header: centerHeaderSlot, render: () => (
    <View
      ref={(node) => { artifactContainerRef = node; }}
      focusable
      accessibilityLabel="Artifact viewer"
      class="min-h-0 min-w-0 flex-1 border border-transparent bg-dev-canvas"
      style={paneBorderStyle("center")}
      onFocusIn={() => setActivePane("center")}
    >
      {htmlPreview() && <View role="toolbar" accessibilityLabel="HTML review mode" class="flex-row items-center gap-1 border-b border-dev-divider px-3 py-1">
        <Button accessibilityLabel="Annotate" embedded class={toolbarButtonClass} selected={reviewMode() === "annotate"} onPress={() => setReviewMode("annotate")}>
          <Text class="text-xs text-dev-body">Annotate</Text>
        </Button>
        <Button accessibilityLabel="Interact" embedded class={toolbarButtonClass} selected={reviewMode() === "interact"} onPress={() => setReviewMode("interact")}>
          <Text class="text-xs text-dev-body">Interact</Text>
        </Button>
        <Text class="text-xs text-dev-caption">{keymap.label("mod+alt+a")}</Text>
        <Text class="text-xs text-dev-caption">{reviewMode() === "annotate" ? "Select content to attach to chat" : "Use the prototype"}</Text>
      </View>}
      {confirmation() && <Dialog accessibilityLabel="Confirm artifact restore" class="absolute inset-0 items-center justify-center"
        onOpenChange={({ open }) => { if (!open && !restoring()) confirmation.set(undefined); }}>
        <View class="gap-3 rounded-lg border border-dev-divider bg-dev-canvas p-4">
          <Text class="text-sm font-semibold text-dev-foreground">Restore revision {confirmation()?.rev}?</Text>
          <Text class="text-xs text-dev-body">This creates a new revision and keeps all earlier versions.</Text>
          <View class="flex-row justify-end gap-2">
            <Button accessibilityLabel="Cancel" embedded class={toolbarButtonClass} disabled={restoring()} onPress={() => confirmation.set(undefined)}><Text>Cancel</Text></Button>
            <Button accessibilityLabel="Restore" embedded class={toolbarButtonClass} disabled={restoring()} onPress={() => void restore()}><Text>Restore</Text></Button>
          </View>
        </View>
      </Dialog>}
      {!!attachError() && <Text role="alert" class="px-3 py-2 text-[12px] text-dev-error-label">{attachError()}</Text>}
      {previewRangeUnavailable() && (
        <Text class="px-3 py-2 text-[12px] text-dev-muted">Select this passage in Source to attach it.</Text>
      )}
      {!!historyError() && (
        <View class="flex-row items-center gap-2 border-b border-dev-outline px-3 py-2">
          <Text role="alert" class="flex-1 text-[12px] text-dev-error-label">Could not load revision history. {historyError()}</Text>
          <Button accessibilityLabel="Retry history" embedded class={`${headerPillButtonClass} min-w-0 max-w-full`} style={glassControlStyle} onPress={() => historyRetry.update((n) => n + 1)}>
            <Text class="text-[11px] text-dev-body">Retry history</Text>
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
                  <Text role="alert" class="text-[12px] text-dev-error-label">Could not open revision {rev()}. {bodyError()}</Text>
                  <Button accessibilityLabel="Retry revision" embedded class={`${headerPillButtonClass} min-w-0 max-w-full`} style={glassControlStyle} onPress={() => bodyRetry.update((n) => n + 1)}>
                    <Text class="text-[11px] text-dev-body">Retry revision</Text>
                  </Button>
                </>
              ) : <Text class="text-[12px] text-dev-muted">Loading revision {rev()}…</Text>}
            </View>
          );
        }
        if (mode() === "diff") return <ArtifactDiff workspaceId={props.workspaceId} body={value} history={history()} />;
        if (image()) return <View class="min-h-0 flex-1 gap-2 p-3">
          <Image class="min-h-0 flex-1 object-contain" accessibilityLabel="Artifact image" src={value.content} />
          <View class="flex-row items-center justify-between gap-2">
            <Text class="text-xs text-dev-caption">{value.artifact.mimeType} · {value.sizeBytes} B · v{value.rev}</Text>
            <Button accessibilityLabel="Reference in chat" embedded class={toolbarButtonClass} onPress={attach}><Text class="text-xs text-dev-body">Reference in chat</Text></Button>
          </View>
        </View>;
        const target = requested();
        if (sourceVisible()) {
          const reveal = target?.kind === "markdown" ? revealMarkdownRange(value.content, target) : null;
          const revealInEditor = (editor: EditorRef) => {
            sourceEditor = editor;
            if (reveal) editor.setSelections([reveal]);
          };
          return (
            <View class="min-h-0 flex-1">
              {((target?.kind === "markdown" && !reveal) || (target?.kind === "html" && !canPreview())) && (
                <Text role="alert" class="px-3 py-2 text-[12px] text-dev-error-label">
                  The attached selection is unavailable in this revision.
                </Text>
              )}
              <Editor
                ref={revealInEditor}
                onScroll={({ offset }) => scrolled.set(offset.y > 44)}
                accessibilityLabel="Artifact source"
                class="min-h-0 flex-1 bg-dev-canvas"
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
            mode={reviewMode()}
            reveal={target?.kind === "html" ? { path: target.path, quote: target.quote } : null}
            onSelection={(locator) => {
              if (currentBody() === value && htmlPreview() && reviewMode() === "annotate") {
                selected.set(locator ? { kind: "html", ...locator } : null);
              }
            }}
          />;
        }
        return (
          <MarkdownPreview artifact={value} workspaceId={props.workspaceId} markdown={value.content}
            scrollRef={(node) => { bodyScroll = node; }}
            onScroll={(y) => { bodyScrollY = y; scrolled.set(y > 44); }}
            onSelection={(text, start, rendered) => {
              if (currentBody() !== value || mode() !== "preview") return;
              const range = markdownPreviewRange(value.content, rendered, text, start);
              selected.set(range);
              previewRangeUnavailable.set(!!text.trim() && !range);
            }} />
        );
      }}
    </View>
  ) };
}
