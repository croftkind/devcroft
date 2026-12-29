import { token, Scroll, View, computed, effect, signal, type ScrollRef, type ViewRef } from "nsh";
import { DiffTotals } from "../PullRequestSummary";
import { focusPane, registerPane } from "../navigation/paneRegistry";
import { setActivePane } from "../navigation/navigationStore";
import { PaneFocusRing } from "../navigation/PaneFocusRing";
import type { JSX } from "nsh/jsx-runtime";
import { Text } from "../fontScale";
import { FileLanguageIcon } from "../FileIcon";
import { Button } from "../../ui";
import { ContentHost, TaskHost, type TaskSummaryDto, type PrDiffFileDto, type PrGitHubCommentDto } from "devcroft/native";
import { formatRelativeTime, shortSha, taskStateToLabel } from "../hostUtils";
import type { PrFileLineRange } from "../prDiffLines";
import { Icon, IconButton, inspectorBodyClass, inspectorCardClass } from "../workspaceUI";
import { parseChecks, checksRollup, checkColors, checkLabels } from "../ReviewChecks";
import { prControlClass as controlClass, prControlText as controlText, stateBadgeMeta, toDiffSide } from "./prState";
import type { PrController } from "./prController";

export function createPrInspectorPane(controller: PrController) {
  const {
    prs, workspaceId, navigablePrs, effectivePrCursorId, openThreads, loadPrDetail, selectedPrId,
    jumpToFile, chatOpen, props, watchBusy, toggleWatched, reviewBarOpen,
  } = controller;

  const PrInspector = () => {
    const tasks = signal<TaskSummaryDto[]>([]);
    const hasLinkedTasks = computed(() => prs().some((pr) => pr.taskIds.length > 0));
    effect(() => {
      const ws = workspaceId();
      if (!hasLinkedTasks()) return;
      let current = true;
      void TaskHost.list({ workspaceId: ws, includeArchived: true }).then((list) => {
        if (current) tasks.set(list);
      }).catch(() => { /* Linked tasks can still be opened by ID. */ });
      return () => { current = false; };
    });
    const preview = computed(() => navigablePrs().find((pr) => pr.pullRequestId === effectivePrCursorId()));
    const files = signal<PrDiffFileDto[]>([]);
    const threads = signal<PrGitHubCommentDto[]>([]);
    const error = signal("");
    const pending = signal(false);
    effect(() => {
      const id = preview()?.pullRequestId;
      const ws = workspaceId();
      files.set([]);
      threads.set([]);
      error.set("");
      if (!id) return;
      let current = true;
      pending.set(true);
      void Promise.allSettled([
        ContentHost.getPullRequestDiff({ workspaceId: ws, pullRequestId: id }),
        ContentHost.listPullRequestComments({ workspaceId: ws, pullRequestId: id }),
      ]).then(([changes, comments]) => {
        if (!current) return;
        if (changes.status === "fulfilled") files.set(changes.value.files);
        if (comments.status === "fulfilled") threads.set(openThreads(comments.value.filter((c) => c.filePath && c.line > 0)));
        if (changes.status === "rejected" || comments.status === "rejected") error.set("Some review details could not be loaded.");
        pending.set(false);
      });
      return () => { current = false; };
    });

    const open = async (id: string, path?: string, range?: PrFileLineRange) => {
      await loadPrDetail(id);
      if (!controller.disposed && id === selectedPrId() && path) jumpToFile(path, range);
    };
    let inspectorContainerRef: ViewRef | undefined;
    let inspectorScrollRef: ScrollRef | undefined;
    let inspectorScrollY = 0;
    effect(() => registerPane({
      id: "inspector",
      isVisible: () => !selectedPrId() && chatOpen(),
      focusTarget: () => inspectorContainerRef,
      move: (delta) => {
        inspectorScrollY = Math.max(0, inspectorScrollY + delta * 72);
        inspectorScrollRef?.scrollTo({ y: inspectorScrollY, animated: false });
      },
      halfPage: (dir) => {
        inspectorScrollY = Math.max(0, inspectorScrollY + dir * 240);
        inspectorScrollRef?.scrollTo({ y: inspectorScrollY, animated: false });
      },
      top: () => {
        inspectorScrollY = 0;
        inspectorScrollRef?.scrollTo({ y: 0, animated: false });
      },
      bottom: () => {
        inspectorScrollRef?.scrollToEnd({ animated: false });
      },
      activate: () => {
        const pr = preview();
        if (pr) {
          void open(pr.pullRequestId).then(() => focusPane("pr-diff"));
        }
      },
    }));
    const workRow = "min-w-0 flex-row items-start gap-2 rounded-md px-1 py-1 hover:bg-dev-row-hover";
    const workTitle = "min-w-0 line-clamp-1 text-[12px] text-dev-body";
    const workMeta = "line-clamp-1 font-mono text-[10px] text-dev-subtle";
    const Section = (section: { title: string; count: string | number; color?: string; hint?: string; children: JSX.Element }) => {
      const expanded = signal(true);
      return (
        <View class={inspectorCardClass}>
          <Button embedded accessibilityLabel={`PR inspector ${section.title}`} accessibilityState={{ expanded: expanded() }}
            class="h-7 flex-row items-center gap-1.5 px-2 hover:bg-dev-row-hover" onPress={() => expanded.update((v) => !v)}>
            <Icon name={expanded() ? "chevron" : "right"} size={10} />
            <Text class="text-[10.5px] font-semibold tracking-[0.6px] text-dev-caption">{section.title}</Text>
            <Text class="font-mono text-[10px]" style={{ color: section.color ?? token("dev-caption") }}>{section.count}</Text>
            {section.hint && <Text class="ml-auto font-mono text-[10px] text-dev-subtle">{section.hint}</Text>}
          </Button>
          {expanded() && <View class="gap-1 px-1.5 pb-1.5">{section.children}</View>}
        </View>
      );
    };
    return () => {
      const pr = preview();
      if (!pr) return (
        <View
          ref={(node) => { inspectorContainerRef = node; }}
          focusable
          onFocusIn={() => setActivePane("inspector")}
          class="relative min-h-0 flex-1 gap-2 px-3 py-2"
        >
          <PaneFocusRing pane="inspector" />
          <Text class="text-[12px] text-dev-muted">Select a pull request to see its details.</Text>
          <Button accessibilityLabel="Manage watch rules" embedded class={controlClass} onPress={props.onOpenWatchRules}><Text class={controlText}>Manage watch rules</Text></Button>
        </View>
      );
      const badge = stateBadgeMeta(pr.state, pr.isDraft);
      const checks = parseChecks(pr.checksJson);
      const rollup = checksRollup(checks);
      const id = pr.pullRequestId;
      const sessions = props.workspace.sessions.filter((session) => session.sessionId === pr.sessionId
        || session.linkedTasks.some((task) => pr.taskIds.includes(task.taskId)));
      const linkedCount = pr.taskIds.length + sessions.length;
      return (
        <View
          ref={(node) => { inspectorContainerRef = node; }}
          focusable
          onFocusIn={() => setActivePane("inspector")}
          class="relative min-h-0 flex-1"
        >
          <PaneFocusRing pane="inspector" />
        <Scroll ref={(node) => { inspectorScrollRef = node; }} onScroll={({ offset }) => { inspectorScrollY = offset.y; }} class="min-h-0 flex-1" contentClass={inspectorBodyClass} scrollbar={false}>
          <View class={`${inspectorCardClass} gap-2 p-2.5`}>
            <View class="flex-row items-center gap-1.5">
              <Icon name="branch" color={badge.color} size={12} />
              <Text class="flex-1 font-mono text-[11px] text-dev-muted">#{pr.prNumber} · {badge.label} · {formatRelativeTime(pr.updatedAtMs)}</Text>
              <IconButton label="Toggle watch selected PR" icon="eye" selected={pr.watched} color={pr.watched ? token("dev-link") : token("dev-muted")}
                disabled={!!watchBusy()[id]} onPress={() => void toggleWatched(pr)} />
            </View>
            <Text class="text-[13px] font-semibold leading-[18px] text-dev-foreground">{pr.title}</Text>
            <View class="flex-row items-center gap-2">
              <Text class="min-w-0 shrink line-clamp-1 font-mono text-[10.5px] text-dev-muted">{pr.repoName} · @{pr.author}</Text>
              <DiffTotals additions={pr.additions} deletions={pr.deletions} />
            </View>
            <View class="min-w-0 flex-row items-center gap-1">
              <Icon name="branch" size={10} color={token("dev-caption")} />
              <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[10.5px] text-dev-subtle">{pr.headRef} → {pr.baseRef}</Text>
            </View>
            {!!pr.labels.length && <View class="flex-row flex-wrap gap-1">{pr.labels.map((label) => (
              <Text class="rounded border border-dev-divider bg-dev-panel px-1 font-mono text-[10px] text-dev-caption">{label}</Text>
            ))}</View>}
            {!!pr.body && <Text class="line-clamp-3 text-[11.5px] leading-[17px] text-dev-muted">{pr.body}</Text>}
            <View class="flex-row items-center gap-1.5">
              <Button embedded accessibilityLabel="Open Review" class="h-7 flex-1 flex-row items-center justify-center gap-1 rounded-lg bg-dev-row-selected hover:bg-dev-row-selected"
                onPress={() => void open(id)}>
                <Text class="text-[12px] font-medium text-dev-foreground">Open Review</Text><Icon name="right" size={11} />
              </Button>
              {pr.state === "open" && !pr.isDraft && (
                <Button embedded accessibilityLabel="Review approval" class={controlClass} onPress={() => {
                  void open(id);
                  reviewBarOpen.set(true);
                }}><Icon name="check" size={12} /><Text class={controlText}>Approve</Text></Button>
              )}
            </View>
          </View>
          {rollup && (
            <Section title="Checks" hint={shortSha(pr.headOid)} color={checkColors[rollup]} count={`${checks.filter((c) => c.status === "passed").length}/${checks.length}`}>
              {checks.map((check) => (
                <View class="h-6 flex-row items-center gap-1.5">
                  <Icon name={check.status === "passed" ? "check" : check.status === "pending" ? "refresh" : "close"} size={11} color={checkColors[check.status]} />
                  <Text class="min-w-0 flex-1 line-clamp-1 text-[11.5px] text-dev-body">{check.name}</Text>
                  <Text class="font-mono text-[10px] text-dev-subtle">{check.durationSeconds != null ? `${check.durationSeconds}s` : checkLabels[check.status]}</Text>
                </View>
              ))}
            </Section>
          )}
          {pending() && <Text class="p-2 text-[11px] text-dev-muted">Loading review details…</Text>}
          {!!error() && <Text class="p-2 text-[11px] text-dev-error">{error()}</Text>}
          {!!threads().length && (
            <Section title="Open Threads" color={token("dev-caution")} count={threads().length}>
              {threads().map((comment) => (
                <Button accessibilityLabel={comment.author} embedded class="gap-1 rounded-md px-1 py-1.5 hover:bg-dev-row-hover"
                  onPress={() => void open(id, comment.filePath, { side: toDiffSide(comment.side), startLine: comment.line, endLine: comment.line })}>
                  <View class="min-w-0 flex-row items-center gap-2">
                    <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[10px] text-dev-caution">{comment.filePath.split("/").pop()}:{comment.line}</Text>
                    <Text class={workMeta}>{formatRelativeTime(comment.createdAtMs)}</Text>
                  </View>
                  <Text class={controlText}>{comment.author}</Text>
                  <Text class="line-clamp-2 text-[11px] leading-[16px] text-dev-caption">{comment.body}</Text>
                </Button>
              ))}
            </Section>
          )}
          {!!files().length && (
            <Section title="Changed Files" count={files().length}>
              {files().map((file) => (
                <Button accessibilityLabel={`Open diff for ${file.path}`} embedded class="flex-row items-center gap-2 rounded-md px-1 py-1.5 hover:bg-dev-row-hover" onPress={() => void open(id, file.path)}>
                  <FileLanguageIcon name={file.path} size={12} />
                  <View class="min-w-0 flex-1 gap-0.5">
                    <Text class="line-clamp-1 font-mono text-[11px] text-dev-body">{file.path.split("/").pop()}</Text>
                    {file.path.includes("/") && <Text class={workMeta}>{file.path.slice(0, file.path.lastIndexOf("/"))}</Text>}
                  </View>
                  <DiffTotals additions={file.additions} deletions={file.deletions} />
                </Button>
              ))}
            </Section>
          )}
          {linkedCount > 0 && (
            <Section title="Linked Work" count={linkedCount}>
              {pr.taskIds.map((id) => {
                const task = tasks().find((item) => item.taskId === id);
                const title = task ? `#${task.taskNumber} ${task.title}` : "Linked task";
                return (
                  <Button embedded accessibilityLabel={`Open linked task ${title}`} class={workRow} onPress={() => props.onOpenTask(id)}>
                    <Icon name="checkCircle" size={12} color={token("dev-positive")} />
                    <View class="min-w-0 flex-1 gap-0.5">
                      <Text class={workTitle}>{title}</Text>
                      <Text class={workMeta}>{task ? `Task · ${task.archivedAtMs ? "Archived" : taskStateToLabel(task.status)}` : "Task"}</Text>
                    </View>
                  </Button>
                );
              })}
              {sessions.map((session) => (
                <Button embedded accessibilityLabel={`Open linked session ${session.title}`} class={workRow} onPress={() => props.onOpenSession(session.sessionId)}>
                  <Icon name="bubble" size={12} color={token("dev-link")} />
                  <View class="min-w-0 flex-1 gap-0.5">
                    <Text class={workTitle}>{session.title}</Text>
                    <Text class={workMeta}>Session · {formatRelativeTime(session.updatedAtMs)}</Text>
                  </View>
                </Button>
              ))}
            </Section>
          )}
        </Scroll>
        </View>
      );
    };
  };

  return {
    PrInspector,
  };
}
