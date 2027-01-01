import { token, Scroll, View, batch, cleanup, computed, openUrl, signal } from "nsh";
import { DiffTotals, CountBadge } from "../PullRequestSummary";
import { isPaneFocused } from "../navigation/paneRegistry";
import { setActivePane } from "../navigation/navigationStore";
import { Text, TextView, Input, appFontScale, scaleFont } from "../fontScale";
import { FileLanguageIcon } from "../FileIcon";
import { TaskLinkMenu } from "../TaskLinkMenu";
import { DiffView, type DiffAnnotation, type DiffLineRange, type DiffViewRef } from "nsh/base";
import { Button } from "../../ui";
import type { PrDiffFileDto, PullRequestDto } from "devcroft/native";
import { formatRelativeTime } from "../hostUtils";
import { buildFileTree, createFolderExpansion, FileTree } from "../FileTree";
import { createPrDiffLineMap, type PrFileLineRange } from "../prDiffLines";
import { Icon, IconButton } from "../workspaceUI";
import { ReviewChecks, parseChecks, checksRollup } from "../ReviewChecks";
import {
  PR_DIFF_LINE_HEIGHT as diffLineHeight,
  prControlClass as controlClass,
  prControlText as controlText,
  reviewDecisionMeta,
  stateBadgeMeta,
  toDiffSide,
  type PrFileRefs as FileRefs,
} from "./prState";
import type { PrController } from "./prController";
import type { createPrDiffAnnotations } from "./PrDiffAnnotations";

export function createPrReviewDiff(controller: PrController, { renderAnnotationCard }: ReturnType<typeof createPrDiffAnnotations>) {
  const {
    watchBusy, toggleWatched, diff, viewedFiles, revisionKey, viewedByRevision, filteredDiffFiles,
    selectedPrId, fileSearchOpen, fileSearch, fileTab, unresolvedThreads, selectedPr, totals,
    unresolvedByFile, draftsByFile, effectiveFileCursorPath, activeFile, jumpToFile, commentsByFile,
    composer, selection, fileRefs, activeFilePath, diffLayout, attachDiffAnchor, convActionError,
    reviewScrolled, descriptionOpen, showGeneralComments, generalComments, diffCardVersion,
    loadingDetail, detailError, loadPrDetail, queuedDrafts, reviewOptions, syncing, syncWorkspacePrs,
    materializingCheckout, materializeCheckout, checkoutPath, mergeBarOpen, mergingPr, rerunningChecks,
    submitRerunChecks, workspaceId, prs, mergeMethod, mergeDeleteBranch, submitMergePr, reviewBarOpen,
    reviewSummaryBody, submittingReview, submitReview, reviewBanner, props, showChecks, allCollapsed,
  } = controller;

  const renderWatchButton = (pr: PullRequestDto, iconOnly = false) => (
    <Button embedded
      accessibilityLabel={pr.watched ? `Unwatch PR #${pr.prNumber}` : `Watch PR #${pr.prNumber}`}
      selected={pr.watched}
      disabled={!!watchBusy()[pr.pullRequestId]}
      onPress={() => void toggleWatched(pr)}
      class={iconOnly ? "h-6 w-6 shrink-0 items-center justify-center rounded hover:bg-dev-hover" : controlClass}
    >
      <Icon name="eye" size={12} color={pr.watched ? token("dev-link") : token("dev-muted")} />
      {!iconOnly && (
        <Text class={pr.watched ? "text-xs text-dev-link" : controlText}>{pr.watched ? "Watching" : "Watch"}</Text>
      )}
    </Button>
  );

  const viewedCount = computed(() => (diff()?.files ?? []).filter((file) => viewedFiles()?.has(file.path)).length);
  const toggleViewed = (path: string): boolean => {
    const key = revisionKey();
    if (!key) return false;
    const viewed = new Set(viewedFiles());
    const nextViewed = !viewed.has(path);
    if (nextViewed) viewed.add(path);
    else viewed.delete(path);
    viewedByRevision.update((revisions) => new Map(revisions).set(key, viewed));
    return nextViewed;
  };

  const fileTree = computed(() => buildFileTree(filteredDiffFiles(), (file) => file.path));
  const folderExpansion = createFolderExpansion(selectedPrId);

  const renderFileNavigator = () => (
    <View
      ref={(node) => { controller.fileNavContainerRef = node; }}
      focusable
      class="relative min-h-0 flex-1"
    >
      {fileSearchOpen() && (
        <View class="shrink-0 px-2 pb-2">
          <View class="h-[29px] flex-row items-center gap-1.5 rounded-lg border border-dev-outline bg-dev-field px-2">
            <Icon name="search" size={12} color={token("dev-caption")} />
            <Input
              ref={(node) => { controller.fileSearchInput = node; }}
              autoFocus
              accessibilityLabel="Filter changed files"
              value={fileSearch()}
              onChange={({ value }) => fileSearch.set(value)}
              placeholder="Filter changed files…"
              autoCorrect={false}
              autoCapitalize="none"
              class="h-full min-w-0 flex-1 text-xs text-dev-foreground placeholder:text-dev-caption"
            />
            {fileSearch() ? (
              <IconButton label="Clear file filter" icon="close" iconSize={10} class="h-5 w-5" onPress={() => fileSearch.set("")} />
            ) : null}
          </View>
        </View>
      )}
      <View class="shrink-0 gap-3 px-1.5 pb-1">
        <View class="flex-row items-center gap-0.5 rounded-lg border border-dev-outline bg-dev-card p-0.5">
          <Button embedded
            accessibilityLabel="Changed files"
            selected={fileTab() === "files"}
            onPress={() => fileTab.set("files")}
            class="h-6 flex-1 flex-row items-center justify-center gap-1 rounded-md hover:bg-dev-hover selected:bg-dev-selected"
          >
            <Text class="text-xs font-medium text-dev-body">Files</Text>
            <Text class="font-mono text-(length:--text-meta) text-dev-muted">{diff()?.files.length ?? 0}</Text>
          </Button>
          <Button embedded
            accessibilityLabel="Unresolved threads"
            selected={fileTab() === "unresolved"}
            onPress={() => fileTab.set("unresolved")}
            class="h-6 flex-1 flex-row items-center justify-center gap-1 rounded-md hover:bg-dev-hover selected:bg-dev-selected"
          >
            <Text class="text-xs text-dev-secondary">Unresolved</Text>
            {unresolvedThreads().length > 0 && <CountBadge count={unresolvedThreads().length} />}
          </Button>
        </View>
        <View class="gap-1.5 rounded-lg border border-dev-divider bg-dev-canvas p-2">
          <View class="flex-row items-center justify-between gap-1">
            <Text class="text-(length:--text-meta) text-dev-muted">Review progress</Text>
            <Text class="font-mono text-(length:--text-meta) text-dev-muted">{viewedCount()}/{diff()?.files.length ?? 0} viewed</Text>
          </View>
          <View class="h-[3px] overflow-hidden rounded-full bg-dev-selected">
            <View class="h-full rounded-full bg-success" style={{ width: `${100 * viewedCount() / Math.max(1, diff()?.files.length ?? 0)}%` }} />
          </View>
        </View>
      </View>

      <Scroll class="min-h-0 flex-1">
        {fileTab() === "files" ? (
          <View class="gap-1 p-2">
            <View class="flex-row items-center gap-1.5 px-1 py-1">
              <Icon name="folder" size={12} color={token("dev-link")} />
              <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-(length:--text-meta) text-dev-body">{selectedPr()?.repoName || "Changed files"}</Text>
              <DiffTotals additions={totals().additions} deletions={totals().deletions} />
            </View>
            <FileTree
              branch={fileTree()}
              expansion={folderExpansion}
              folderLabel="PR folder"
              renderFile={(file, name) => {
                const viewed = () => viewedFiles()?.has(file.path);
                const unresolvedCount = () => unresolvedByFile().get(file.path)?.length ?? 0;
                const draftCount = () => draftsByFile().get(file.path)?.length ?? 0;
                const isCursor = () => isPaneFocused("diff-files") && effectiveFileCursorPath() === file.path;
                return (
                  <Button embedded
                    accessibilityLabel={`View diff file ${file.path}`}
                    selected={activeFile()?.path === file.path || isCursor()}
                    onPress={() => jumpToFile(file.path)}
                    class={`h-[26px] min-w-0 flex-row items-center gap-1 rounded-md border pl-[14px] pr-1 hover:bg-dev-hover ${
                      isCursor()
                        ? "border-dev-cursor bg-dev-cursor-fill"
                        : "border-transparent selected:bg-dev-selected"
                    }`}
                  >
                    {viewed()
                      ? <Icon name="checkCircle" size={12} color={token("dev-positive")} />
                      : <FileLanguageIcon name={name} size={13} />}
                    <Text class={`min-w-0 flex-1 line-clamp-1 font-mono text-(length:--text-meta) ${viewed() ? "text-dev-muted" : "text-dev-body"}`}>{name}</Text>
                    {unresolvedCount() > 0 && <><Icon name="bubble" size={10} color={token("dev-caution")} /><CountBadge count={unresolvedCount()} /></>}
                    {draftCount() > 0 && <Text class="shrink-0 rounded bg-dev-violet/10 px-1 font-mono text-(length:--text-meta) text-dev-violet">{draftCount()}</Text>}
                    <DiffTotals additions={file.additions} deletions={file.deletions} />
                  </Button>
                );
              }}
            />
          </View>
        ) : (
          <View class="gap-1 p-2">
            {unresolvedThreads().length === 0 && <Text class="px-1 py-2 text-xs text-dev-muted">No unresolved threads.</Text>}
            <Each of={unresolvedThreads()} key={(comment) => comment.threadId || comment.commentId}>
              {(comment) => {
                const inDiff = () => diff()?.files.some((file) => file.path === comment().filePath);
                return (
                  <Button embedded
                    accessibilityLabel={`Open thread by ${comment().author || "reviewer"} in ${comment().filePath}`}
                    disabled={!inDiff() && !comment().url}
                    onPress={() => {
                      const item = comment();
                      if (inDiff() && !item.outdated) {
                        jumpToFile(item.filePath, { side: toDiffSide(item.side), startLine: item.line, endLine: item.line });
                      } else if (item.url) void openUrl(item.url).catch(() => {});
                      else jumpToFile(item.filePath);
                    }}
                    class="gap-0.5 rounded-md border border-dev-caution/35 bg-dev-panel px-2 py-1.5 hover:bg-dev-caution/20"
                  >
                    <Text class="line-clamp-1 font-mono text-(length:--text-meta) text-dev-caution">{comment().filePath}:{comment().line}</Text>
                    <Text class="line-clamp-1 text-(length:--text-meta) font-semibold text-dev-body">{comment().author || "Reviewer"}</Text>
                    <Text class="line-clamp-2 text-xs text-dev-secondary">{comment().body}</Text>
                  </Button>
                );
              }}
            </Each>
          </View>
        )}
      </Scroll>
    </View>
  );

  function ReviewDiffFile(props: { file: PrDiffFileDto }) {
    const path = props.file.path;
    const collapsed = signal(!!viewedFiles()?.has(path));
    const showResolved = signal(false);
    const maxHeight = 1600;
    const contentHeight = signal(120);
    const height = computed(() => Math.max(25, Math.min(maxHeight, contentHeight())));
    const hasHunks = computed(() => /^@@ /m.test(props.file.patch));
    const lineMap = computed(() => createPrDiffLineMap(props.file.patch));
    const resolvedCount = computed(() => (commentsByFile().get(path) ?? []).filter((comment) => comment.resolved).length);
    const fileDraftCount = computed(() => draftsByFile().get(path)?.length ?? 0);
    const annotations = computed<DiffAnnotation[]>(() => {
      const map = lineMap();
      const atFileLine = (id: string, side: DiffLineRange["side"], fileLine: number) => {
        const line = map.toDiffLine(side, fileLine);
        return line === undefined ? [] : [{ id, side, line }];
      };
      const threadSeen = new Set<string>();
      const github = (commentsByFile().get(path) ?? []).flatMap((comment) => {
        const key = comment.threadId || comment.commentId;
        if (threadSeen.has(key)) return [];
        threadSeen.add(key);
        if (comment.resolved && !showResolved()) return [];
        return atFileLine(`thread:${key}`, toDiffSide(comment.side), comment.line);
      });
      const drafts = (draftsByFile().get(path) ?? []).flatMap((draft) =>
        atFileLine(`draft:${draft.draftId}`, toDiffSide(draft.side), draft.lineEnd || draft.lineStart));
      const pending = composer();
      const inline = pending ?? selection();
      if (inline?.path !== path) return [...github, ...drafts];
      return [...github, ...drafts, ...atFileLine(pending ? "composer" : "selection", inline.range.side, inline.range.endLine)];
    });
    let jumpRange: PrFileLineRange | undefined;
    let selectingWithPointer = false;
    let pointerSelection: DiffLineRange | null | undefined;
    const selectLines = (nativeRange: DiffLineRange | null) => {
      const range = nativeRange && lineMap().toFileRange(nativeRange);
      if (range) {
        const oldPath = selection()?.path;
        if (oldPath && oldPath !== path) fileRefs.get(oldPath)?.diff?.setSelectedLines(null);
        batch(() => {
          activeFilePath.set(path);
          selection.set({ path, range });
        });
      } else if (selection()?.path === path) {
        selection.set(null);
      }
    };

    const refs: FileRefs = {
      lineMap,
      selectLines,
      async revealHunk(hunkIndex) {
        const node = refs.diff;
        if (!node || collapsed()) return;
        try {
          const [bounds, position, viewport] = await Promise.all([
            node.hunkBounds(), node.node.measure(), controller.diffScroll?.measure(),
          ]);
          if (fileRefs.get(path) !== refs) return;
          const hunk = bounds.find((item) => item.index === hunkIndex);
          if (hunk && position && viewport) {
            const rowY = hunk.bounds.origin.y;
            const innerOffset = Math.min(rowY, Math.max(0, contentHeight() - height()));
            node.setScrollOffset({ x: 0, y: innerOffset });
            const fileTop = controller.diffOffset + position.pagePosition.y - viewport.pagePosition.y;
            const nextOuterY = Math.max(0, fileTop + rowY - innerOffset - 36);
            controller.diffOffset = nextOuterY;
            controller.diffScroll?.scrollTo({ y: nextOuterY, animated: false });
          } else {
            refs.card?.reveal({ animated: false });
          }
        } catch {
          refs.card?.reveal({ animated: false });
        }
      },
      setCollapsed: collapsed.set,
      toggleCollapse() {
        if (!collapsed()) refs.diff = undefined;
        collapsed.update((value) => !value);
      },
      jump(range) {
        const wasCollapsed = collapsed();
        collapsed.set(false);
        if (range && hasHunks()) {
          jumpRange = range;
          if (!wasCollapsed && refs.diff) void applyJump(refs.diff);
        } else {
          refs.card?.reveal({ animated: false });
        }
      },
    };
    fileRefs.set(path, refs);
    cleanup(() => {
      if (fileRefs.get(path) === refs) fileRefs.delete(path);
    });

    const finishPointerSelection = () => {
      selectingWithPointer = false;
      if (pointerSelection === undefined) return;
      const range = pointerSelection;
      pointerSelection = undefined;
      selectLines(range);
    };

    const applyJump = async (node: DiffViewRef) => {
      const requested = jumpRange;
      if (!requested) return;
      jumpRange = undefined;
      const range = lineMap().toDiffRange(requested);
      if (!range) return;
      node.setSelectedLines(range);
      try {
        const [hunks, bounds, position, viewport] = await Promise.all([
          node.hunks(), node.hunkBounds(), node.node.measure(), controller.diffScroll?.measure(),
        ]);
        if (fileRefs.get(path) !== refs || selection()?.range !== requested) return;
        const next = hunks.find((hunk) =>
          (range.side === "new" ? hunk.newStart + hunk.newLines : hunk.oldStart + hunk.oldLines) > range.start);
        const target = next ?? hunks[hunks.length - 1];
        const hunk = bounds.find((item) => item.index === target?.index);
        if (target && hunk && position && viewport) {
          const start = range.side === "new" ? target.newStart : target.oldStart;
          const preceding = range.side === "new" && diffLayout() === "unified" ? target.oldLines : 0;
          const rowsIntoHunk = range.start < start ? 0 : preceding + range.start - start;
          const rowY = hunk.bounds.origin.y + Math.min(Math.max(0, hunk.bounds.size.height - diffLineHeight), rowsIntoHunk * diffLineHeight);
          const innerOffset = Math.min(rowY, Math.max(0, contentHeight() - height()));
          node.setScrollOffset({ x: 0, y: innerOffset });
          const fileTop = controller.diffOffset + position.pagePosition.y - viewport.pagePosition.y;
          controller.diffScroll?.scrollTo({ y: Math.max(0, fileTop + rowY - innerOffset - 36), animated: false });
        } else {
          refs.card?.reveal({ animated: false });
        }
      } catch {
        refs.card?.reveal({ animated: false });
      }
    };

    const referenceFile = async () => {
      const node = refs.diff;
      if (!node || collapsed()) return;
      const first = (await node.hunks())[0];
      if (!first || fileRefs.get(path) !== refs) return;
      const side = first.newLines > 0 ? "new" : "old";
      const line = side === "new" ? first.newStart : first.oldStart;
      const range = lineMap().toFileRange({ side, start: line, end: line });
      if (range) await attachDiffAnchor(path, range);
    };

    return (
      <View
        ref={(card) => { refs.card = card; }}
        accessibilityLabel={`File diff ${path}`}
        onTouchStartCapture={() => { selectingWithPointer = true; }}
        onTouchEndCapture={finishPointerSelection}
        onTouchCancelCapture={finishPointerSelection}
        onMouseUp={finishPointerSelection}
        class={`shrink-0 overflow-hidden rounded-(--radius-row) border bg-dev-canvas ${activeFile()?.path === path ? "border-dev-outline" : "border-dev-outline"}`}
      >
        <View class={`flex-row flex-wrap items-center justify-between gap-1 bg-dev-panel px-2 py-1 ${collapsed() ? "" : "border-b border-dev-outline"}`}>
          <Button embedded
            accessibilityLabel={`${collapsed() ? "Expand" : "Collapse"} diff ${path}`}
            onPress={() => {
              if (!collapsed()) refs.diff = undefined;
              collapsed.update((value) => !value);
            }}
            class="h-6 min-w-0 flex-1 flex-row items-center gap-1.5 rounded px-1 hover:bg-dev-hover"
          >
            <Icon name={collapsed() ? "right" : "chevron"} size={12} color={token("dev-muted")} />
            <Text class="min-w-0 shrink line-clamp-1 font-mono text-(length:--text-meta) font-medium text-dev-foreground">{path}</Text>
            <DiffTotals additions={props.file.additions} deletions={props.file.deletions} />
            {(unresolvedByFile().get(path)?.length ?? 0) > 0 && <CountBadge count={unresolvedByFile().get(path)!.length} label="unresolved" />}
            {fileDraftCount() > 0 && (
              <Text class="shrink-0 rounded border border-dev-violet/35 bg-dev-violet/10 px-1 font-mono text-(length:--text-meta) text-dev-violet">
                {fileDraftCount()} {fileDraftCount() === 1 ? "draft" : "drafts"}
              </Text>
            )}
          </Button>
          <View class="shrink-0 flex-row items-center gap-1">
            {resolvedCount() > 0 && (
              <Button embedded
                accessibilityLabel={`${showResolved() ? "Hide" : "Show"} resolved comments in ${path}`}
                selected={showResolved()}
                class="h-6 justify-center rounded-md px-1.5 hover:bg-dev-hover"
                onPress={() => showResolved.update((value) => !value)}
              >
                <Text class={controlText}>{showResolved() ? "Hide" : "Show"} {resolvedCount()} resolved</Text>
              </Button>
            )}
            {hasHunks() && !collapsed() && (
              <Button embedded
                accessibilityLabel={`Reference first change in ${path}`}
                class="h-6 flex-row items-center gap-1 rounded-md px-2 hover:bg-dev-hover"
                onPress={() => void referenceFile().catch((error) => {
                  if (!controller.disposed && fileRefs.get(path) === refs) convActionError.set(String(error));
                })}
              >
                <Icon name="clip" size={11} color={token("dev-link")} />
                <Text class={controlText}>Reference</Text>
              </Button>
            )}
            <Button embedded
              accessibilityLabel={`Mark ${path} as ${viewedFiles()?.has(path) ? "unviewed" : "viewed"}`}
              selected={viewedFiles()?.has(path)}
              class="h-6 shrink-0 flex-row items-center gap-1 rounded-md px-1.5 hover:bg-dev-hover"
              onPress={() => {
                const nowViewed = toggleViewed(path);
                if (nowViewed) {
                  refs.diff = undefined;
                  collapsed.set(true);
                } else {
                  collapsed.set(false);
                }
              }}
            >
              <View
                class={`h-[11px] w-[11px] items-center justify-center rounded-[2px] border ${
                  viewedFiles()?.has(path)
                    ? "border-dev-positive/35 bg-success"
                    : "border-dev-outline"
                }`}
              >
                {viewedFiles()?.has(path) && <Icon name="check" size={9} color={token("success-foreground")} />}
              </View>
              <Text class={viewedFiles()?.has(path) ? "text-xs font-medium text-dev-positive" : controlText}>Viewed</Text>
            </Button>
          </View>
        </View>

        {!collapsed() && (hasHunks() ? (
            <DiffView
              ref={(node) => {
                refs.diff = node;
                const selected = selection();
                if (selected?.path === path) node.setSelectedLines(lineMap().toDiffRange(selected.range) ?? null);
              }}
              class="w-full shrink-0"
              style={{ height: height() }}
              patch={props.file.patch}
              language={path}
              layout={diffLayout()}
              fontSize={scaleFont(12)}
              lineHeight={Math.round(diffLineHeight * appFontScale())}
              indicators="classic"
              inline="wordAlt"
              classes={{
                lineAdded: "bg-dev-positive/10",
                lineDeleted: "bg-dev-negative/10",
                separator: "border-y border-dev-outline bg-dev-canvas font-mono text-(length:--text-meta) text-dev-link",
              }}
              annotations={annotations()}
              renderAnnotation={renderAnnotationCard}
              onScroll={({ contentSize }) => contentHeight.set(Math.ceil(contentSize.height))}
              onHunkBoundsChange={() => {
                if (jumpRange && refs.diff) void applyJump(refs.diff);
              }}
              onLineSelectionChange={({ range }) => {
                // Inserting the action row during a drag would move the lines under the pointer.
                if (selectingWithPointer) pointerSelection = range;
                else selectLines(range);
              }}
            />
        ) : (
          <Text class="px-3 py-2 text-xs text-dev-muted">No textual changes in this file.</Text>
        ))}
      </View>
    );
  }

  const renderDiff = () => (
    <Scroll
      ref={(node) => { controller.diffScroll = node; }}
      accessibilityLabel="Pull request diff"
      class="min-h-0 min-w-0 flex-1 bg-dev-canvas"
      onScroll={({ offset }) => {
        controller.diffOffset = offset.y;
        reviewScrolled.set(offset.y > 44);
      }}
    >
      <View class="min-w-0 gap-2.5 px-4 py-2.5">
        {!!selectedPr()?.body && (
          <View class="overflow-hidden rounded-(--radius-row) border border-dev-divider bg-dev-panel">
            <Button embedded accessibilityLabel="Toggle PR description" class="h-8 flex-row items-center gap-2 px-3" onPress={() => descriptionOpen.update((v) => !v)}>
              <Icon name={descriptionOpen() ? "chevron" : "right"} size={11} />
              <Text class="text-xs font-medium text-dev-body">Description</Text>
              <Text class="font-mono text-(length:--text-meta) text-dev-subtle">@{selectedPr()?.author} · {formatRelativeTime(selectedPr()?.updatedAtMs ?? 0)}</Text>
            </Button>
            {descriptionOpen() && <View class="border-t border-dev-divider p-3">
              <TextView classes={{
                root: "gap-2 text-(length:--text-ui) leading-[19px] text-dev-secondary",
                paragraph: "m-0 text-(length:--text-ui) leading-[19px] text-dev-secondary",
                code: "rounded bg-dev-inline-code px-1 font-mono text-(length:--text-meta) text-dev-body",
              }} markdown={selectedPr()!.body} options={{ html: false, images: false }} selectable links="report" />
            </View>}
          </View>
        )}
        {showGeneralComments() && generalComments().length > 0 && (
          <View class="gap-1.5">
            {generalComments().map((comment) => (
              <View class="gap-0.5 rounded-md border border-dev-outline bg-dev-panel px-2.5 py-2">
                <Text class="text-xs font-semibold text-dev-body">@{comment.author || "reviewer"}</Text>
                <Text class="text-xs text-dev-secondary">{comment.body}</Text>
              </View>
            ))}
          </View>
        )}
        <Each of={diff()?.files ?? []} key={(file) => `${diffCardVersion()}:${file.path}`}>
          {(file) => <ReviewDiffFile file={file()} />}
        </Each>
        {(diff()?.files.length ?? 0) === 0 && (
          <Text class="px-3 py-5 text-center text-xs text-dev-muted">
            {loadingDetail() ? "Loading pull request diff…" : "No diff files available for this pull request."}
          </Text>
        )}
      </View>
    </Scroll>
  );

  const renderReview = () => {
    const pr = selectedPr();
    if (!pr) {
      return (
        <View class="min-w-0 flex-1 items-center justify-center gap-2 p-4">
          {detailError() ? (
            <>
              <Text role="alert" class="text-center text-xs text-dev-error">{detailError()}</Text>
              <Button accessibilityLabel="Retry pull request" embedded class={controlClass} onPress={() => void loadPrDetail(selectedPrId())}><Text class={controlText}>Retry pull request</Text></Button>
            </>
          ) : (
            <Text class="text-xs text-dev-muted">{selectedPrId() ? "Loading pull request…" : "Select a pull request to review."}</Text>
          )}
        </View>
      );
    }

    const badge = stateBadgeMeta(pr.state, pr.isDraft);
    const decision = reviewDecisionMeta(pr.reviewDecision);
    const checks = parseChecks(pr.checksJson);
    const rollup = checksRollup(checks);
    const queuedCount = () => queuedDrafts().length;

    const renderReviewSubHeader = () => (
      <>
        <View class="shrink-0 gap-1.5 bg-dev-canvas px-2.5">
          {reviewOptions() && (
            <View class="min-w-0 flex-row flex-wrap items-center gap-x-2 gap-y-1 pb-2">
              <IconButton
                label="Sync pull requests"
                icon="refresh"
                iconSize={12}
                class="h-6 w-6"
                disabled={syncing()}
                onPress={() => void syncWorkspacePrs()}
              />
              <Button embedded
                accessibilityLabel="Materialize read-only PR checkout"
                disabled={materializingCheckout()}
                onPress={() => void materializeCheckout()}
                class={controlClass}
              >
                <Icon name="folder" size={12} color={token("dev-muted")} />
                <Text class={controlText}>{materializingCheckout() ? "Checking out…" : checkoutPath() ? "Checkout ready" : "Checkout"}</Text>
              </Button>
              {renderWatchButton(pr)}
              {pr.state === "open" && !pr.isDraft && (
                <Button embedded
                  accessibilityLabel="Open merge PR bar"
                  selected={mergeBarOpen()}
                  disabled={mergingPr()}
                  onPress={() => mergeBarOpen.update((v) => !v)}
                  class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-dev-positive/35 bg-dev-positive/10 px-2 hover:bg-dev-positive/20 selected:bg-dev-positive/10 disabled:opacity-45"
                >
                  <Icon name="check" size={11} color={token("dev-positive")} />
                  <Text class="text-xs font-medium text-dev-positive">Merge</Text>
                </Button>
              )}
              {rollup && (
                <View class="flex-row items-center gap-1">
                  {checks.some((c) => c.status === "failed") && (
                    <Button embedded
                      accessibilityLabel="Re-run failed CI checks"
                      disabled={rerunningChecks()}
                      onPress={() => void submitRerunChecks(true)}
                      class="h-5 rounded border border-dev-negative/35 bg-dev-negative/10 px-1.5 hover:bg-dev-negative/20 disabled:opacity-45"
                    >
                      <Text class="text-(length:--text-meta) text-dev-error-label">{rerunningChecks() ? "Re-running…" : "Re-run failed"}</Text>
                    </Button>
                  )}
                  <Button embedded
                    accessibilityLabel="Re-run all CI checks"
                    disabled={rerunningChecks()}
                    onPress={() => void submitRerunChecks(false)}
                    class="h-5 rounded border border-dev-outline bg-dev-card px-1.5 hover:bg-dev-hover disabled:opacity-45"
                  >
                    <Text class="text-(length:--text-meta) text-dev-secondary">{rerunningChecks() ? "Re-running…" : "Re-run CI"}</Text>
                  </Button>
                </View>
              )}
              <Text class="text-xs" style={{ color: badge.color }}>{badge.label}</Text>
              {!!pr.repoName && <Text class="font-mono text-(length:--text-meta) text-dev-secondary">{pr.repoName}</Text>}
              {!!pr.author && <Text class="text-(length:--text-meta) text-dev-muted">@{pr.author}</Text>}
              <Text class="min-w-0 line-clamp-1 rounded border border-dev-outline bg-dev-panel px-1 font-mono text-(length:--text-meta) text-dev-muted">{pr.headRef} → {pr.baseRef}</Text>
              <TaskLinkMenu workspaceId={workspaceId()} entityId={pr.pullRequestId} kind="pull request"
                linkedTaskIds={pr.taskIds} onLinked={(taskId) => {
                  const addTask = (record: PullRequestDto) => record.taskIds.includes(taskId)
                    ? record : { ...record, taskIds: [...record.taskIds, taskId] };
                  selectedPr.update((record) => record?.pullRequestId === pr.pullRequestId ? addTask(record) : record);
                  prs.update((records) => records.map((record) => record.pullRequestId === pr.pullRequestId ? addTask(record) : record));
                }} />
              {decision && <Text class="rounded border px-1 text-(length:--text-meta)" style={{ color: decision.color, backgroundColor: decision.bg, borderColor: decision.border }}>{decision.label}</Text>}
              {!!pr.url && <IconButton label="Open PR on GitHub" icon="externalLink" iconSize={12} class="h-5 w-5" onPress={() => void openUrl(pr.url).catch(() => detailError.set("Could not open PR in browser."))} />}
              {generalComments().length > 0 && (
                <Button embedded accessibilityLabel="Toggle general PR comments" onPress={() => showGeneralComments.update((value) => !value)} class="h-5 items-center justify-center rounded px-1 hover:bg-dev-hover">
                  <Text class="text-(length:--text-meta) text-dev-link">{showGeneralComments() ? "Hide" : "Show"} {generalComments().length} general {generalComments().length === 1 ? "comment" : "comments"}</Text>
                </Button>
              )}
              <View class="min-w-0 flex-1" />
              <Button embedded accessibilityLabel="Toggle diff layout" onPress={() => diffLayout.update((layout) => layout === "split" ? "unified" : "split")} class="h-5 items-center justify-center rounded border border-dev-outline px-1.5 hover:bg-dev-hover">
                <Text class={controlText}>{diffLayout() === "split" ? "Split" : "Unified"}</Text>
              </Button>
            </View>
          )}

          {mergeBarOpen() && pr.state === "open" && !pr.isDraft && (
            <View class="flex-row flex-wrap items-center gap-2 rounded-lg border border-dev-positive/35 bg-dev-positive/10 px-2.5 py-2">
              <Text class="text-xs font-medium text-dev-positive">Merge #{pr.prNumber}</Text>
              <View class="flex-row items-center rounded-md border border-dev-positive/35 bg-dev-panel p-0.5">
                {(["squash", "merge", "rebase"] as const).map((method) => (
                  <Button embedded
                    accessibilityLabel={`Merge method ${method}`}
                    selected={mergeMethod() === method}
                    disabled={mergingPr()}
                    onPress={() => mergeMethod.set(method)}
                    class="h-5 rounded px-2 hover:bg-dev-positive/20 selected:bg-dev-positive/10"
                  >
                    <Text class={`text-(length:--text-meta) ${mergeMethod() === method ? "font-semibold text-dev-positive" : "text-dev-positive"}`}>
                      {method === "squash" ? "Squash" : method === "merge" ? "Merge" : "Rebase"}
                    </Text>
                  </Button>
                ))}
              </View>
              <Button embedded
                accessibilityLabel="Delete head branch after merge"
                selected={mergeDeleteBranch()}
                disabled={mergingPr()}
                onPress={() => mergeDeleteBranch.update((v) => !v)}
                class="h-6 rounded border border-dev-positive/35 px-2 hover:bg-dev-positive/20 selected:border-dev-positive/35 selected:bg-dev-positive/10"
              >
                <Text class="text-(length:--text-meta) text-dev-body">
                  {mergeDeleteBranch() ? "Delete branch: On" : "Delete branch: Off"}
                </Text>
              </Button>
              <View class="flex-1" />
              <Button embedded
                accessibilityLabel="Confirm merge pull request"
                disabled={mergingPr()}
                onPress={() => void submitMergePr()}
                class="h-6 rounded-md bg-success px-2.5 hover:bg-success disabled:opacity-45"
              >
                <Text class="text-xs font-semibold text-success-foreground">
                  {mergingPr() ? "Merging…" : "Confirm Merge"}
                </Text>
              </Button>
              <Button accessibilityLabel="Cancel" embedded
                disabled={mergingPr()}
                onPress={() => mergeBarOpen.set(false)}
                class="h-6 rounded px-2 hover:bg-dev-positive/20"
              >
                <Text class="text-(length:--text-meta) text-dev-secondary">Cancel</Text>
              </Button>
            </View>
          )}
          {reviewBarOpen() && (
            <View class="gap-2 rounded-lg border border-dev-link/35 bg-dev-link/10 p-2.5">
              <View class="flex-row items-center justify-between gap-2">
                <Text class="text-xs font-medium text-dev-foreground">
                  Submit GitHub Review · {queuedDrafts().length} queued {queuedDrafts().length === 1 ? "draft" : "drafts"}
                </Text>
                <Button accessibilityLabel="Close" embedded class="h-5 items-center justify-center rounded px-1.5 hover:bg-dev-link/20" onPress={() => reviewBarOpen.set(false)}>
                  <Text class="text-(length:--text-meta) text-dev-muted">Close</Text>
                </Button>
              </View>
              <Input
                accessibilityLabel="PR review summary"
                multiline
                value={reviewSummaryBody()}
                onChange={({ value }) => reviewSummaryBody.set(value)}
                placeholder="Optional review summary comment…"
                class="min-h-[54px] rounded-md border border-dev-link/35 bg-dev-panel px-2 py-1.5 text-xs text-dev-foreground placeholder:text-dev-caption"
              />
              <View class="flex-row items-center justify-end gap-1.5">
                <Button embedded
                  accessibilityLabel="Submit review comment"
                  disabled={submittingReview()}
                  onPress={() => void submitReview("COMMENT")}
                  class="h-6 items-center justify-center rounded-md border border-dev-link/35 bg-dev-hover px-2.5 hover:bg-dev-hover"
                >
                  <Text class="text-xs text-dev-foreground">Comment</Text>
                </Button>
                <Button embedded
                  accessibilityLabel="Submit request changes"
                  disabled={submittingReview()}
                  onPress={() => void submitReview("REQUEST_CHANGES")}
                  class="h-6 items-center justify-center rounded-md border border-dev-negative/35 bg-dev-negative/10 px-2.5 hover:bg-dev-negative/20"
                >
                  <Text class="text-xs text-dev-error">Request Changes</Text>
                </Button>
                <Button embedded
                  accessibilityLabel="Submit approve review"
                  disabled={submittingReview()}
                  onPress={() => void submitReview("APPROVE")}
                  class="h-6 items-center justify-center rounded-md border border-dev-positive/35 bg-dev-positive/10 px-2.5 hover:bg-dev-positive/20"
                >
                  <Text class="text-xs font-medium text-dev-positive">Approve</Text>
                </Button>
              </View>
            </View>
          )}

          {!!detailError() && (
            <Text role="alert" class="text-xs text-dev-error">{detailError()}</Text>
          )}
          {!!reviewBanner() && (
            <Text class="text-xs text-dev-positive">{reviewBanner()}</Text>
          )}
        </View>

        {queuedCount() > 0 && (
          <View class="shrink-0 border-b border-dev-violet/35 bg-dev-violet/10 px-2.5 py-1.5">
            <Text class="text-xs text-dev-foreground">
              {queuedCount()} {queuedCount() === 1 ? "comment" : "comments"} queued for GitHub review
            </Text>
          </View>
        )}
      </>
    );

    return (
      <View class="min-h-0 min-w-0 flex-1">
        <View class="shrink-0 gap-2 border-b border-dev-divider px-4 pb-2 pt-1">
          {!reviewScrolled() && (
            <View class="gap-1.5">
              <View class="flex-row items-start gap-2">
                <Text class="pt-1 font-mono text-(length:--text-heading) text-dev-caption">#{pr.prNumber}</Text>
                <Text class="min-w-0 flex-1 line-clamp-2 text-(length:--text-page) font-semibold text-dev-foreground">{pr.title}</Text>
              </View>
              <View class="min-w-0 flex-row flex-wrap items-center gap-2">
                <Icon name="branch" size={13} color={badge.color} /><Text class={controlText}>{badge.label}</Text>
                <ReviewChecks pr={selectedPr()} width={props.width} open={showChecks()} onOpenChange={showChecks.set} />
                <Text class="min-w-0 shrink line-clamp-1 font-mono text-(length:--text-meta) text-dev-muted">{pr.repoName}  ·  {pr.headRef} → {pr.baseRef}</Text>
                <DiffTotals additions={totals().additions} deletions={totals().deletions} />
                <Text class="text-xs text-dev-subtle">{diff()?.files.length ?? 0} files</Text>
              </View>
            </View>
          )}
          <View class="flex-row flex-wrap items-center gap-1.5">
            {!!unresolvedThreads().length && (
              <Button embedded accessibilityLabel="Next unresolved thread" class="h-6 justify-center rounded-md border border-dev-caution/35 bg-dev-caution/10 px-2" onPress={() => {
                const comment = unresolvedThreads()[controller.nextThread++ % unresolvedThreads().length];
                jumpToFile(comment.filePath, { side: toDiffSide(comment.side), startLine: comment.line, endLine: comment.line });
              }}>
                <Text class="text-xs text-dev-caution">Next unresolved  {unresolvedThreads().length}</Text>
              </Button>
            )}
            <Button accessibilityLabel={allCollapsed() ? "Expand all" : "Collapse all"} embedded class="h-6 justify-center px-1" onPress={() => {
              allCollapsed.update((value) => !value);
              for (const file of fileRefs.values()) file.setCollapsed(allCollapsed());
            }}><Text class={controlText}>{allCollapsed() ? "Expand all" : "Collapse all"}</Text></Button>
            <View class="flex-1" />
            {reviewScrolled() && <ReviewChecks pr={selectedPr()} width={props.width} open={showChecks()} onOpenChange={showChecks.set} />}
            <ReviewActions />
          </View>
        </View>
        {renderReviewSubHeader()}
        <View
          ref={(node) => { controller.prDiffContainerRef = node; }}
          focusable
          onFocusIn={() => setActivePane("pr-diff")}
          class="min-h-0 min-w-0 flex-1"
        >
          {renderDiff()}
        </View>
      </View>
    );
  };

  const ReviewActions = () => () => {
    const pr = selectedPr();
    if (!pr) return null;
    const badge = stateBadgeMeta(pr.state, pr.isDraft);
    return (
      <>
        <Button embedded
          accessibilityLabel="Open submit review bar"
          selected={reviewBarOpen()}
          onPress={() => reviewBarOpen.update((value) => !value)}
          class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-dev-outline bg-dev-row-hover px-2 hover:bg-dev-row-selected"
        >
          <Icon name="check" size={13} color={token("dev-foreground")} />
          <Text class="text-xs font-medium text-dev-foreground">
            {badge.label === "Open" || badge.label === "Draft" ? "Approve" : "Review"}{queuedDrafts().length > 0 ? ` (${queuedDrafts().length})` : ""}
          </Text>
        </Button>
        <Button iconOnly embedded accessibilityLabel="PR review actions" selected={reviewOptions()} class="h-6 w-6 items-center justify-center rounded-md border border-dev-outline bg-dev-row-hover hover:bg-dev-row-selected selected:bg-dev-row-selected"
          onPress={() => reviewOptions.update((open) => !open)}>
          <Icon name="more" size={14} />
        </Button>
      </>
    );
  };

  return {
    renderFileNavigator, renderReview,
  };
}
