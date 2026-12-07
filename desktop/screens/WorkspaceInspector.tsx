import { Scroll, View, computed, effect, signal, type ScrollRef, type ViewRef } from "nsh";
import { Text } from "./fontScale";
import { Button, Collapsible } from "nsh/base";
import type { JSX } from "nsh/jsx-runtime";
import {
  HostBridge,
  type ArtifactSummaryDto,
  type ConversationSummaryDto,
  type TaskArtifactLinkDto,
  type ProviderInstanceDto,
  type TaskDto,
  type TaskRepoDto,
  type TaskSummaryDto,
  type WorkspaceRepoDto,
} from "devcroft-next/native";
import { artifactFormat } from "./ArtifactView";
import { preferredExternalEditor } from "./editorPreference";
import { shortSha, taskStateToLabel, taskStatusColors } from "./hostUtils";
import {
  buildReviewRepoPills,
  providerBadgeLabel,
  reviewPillText,
  threadStatusMeta,
} from "./threadUiHelpers";
import { TaskPullRequests } from "./TaskPullRequests";
import { Icon, IconButton, Spinner, StatusDot } from "./workspaceUI";
import {
  getPaneCursor,
  isPaneFocused,
  paneBorderStyle,
  registerPane,
  setPaneCursor,
} from "./navigation/paneRegistry";
import { setActivePane } from "./navigation/navigationStore";
import { hintRef, invalidateHintsOnScroll } from "./navigation/hintRegistry";

export type TaskInspectorSection = "repositories" | "threads" | "artifacts" | "prs";
export type TaskTool = "diff" | "editor" | "terminal";

const rowText = "min-w-0 flex-1 line-clamp-1 text-[12.5px] text-[#e6e6ee]";
const mono = "font-mono text-[10.5px]";
const card = "min-w-0 rounded-lg border border-transparent";
const rowFocus = "focus-visible:border-[#729ce3] hover:bg-[#17171e]";

function ArtifactInspectorRow(props: {
  artifact: Pick<ArtifactSummaryDto, "title" | "latestRev"> & { artifactId?: string };
  detail: string;
  cursor?: boolean;
  rowRef?: (node: ViewRef | undefined) => void;
  clipRef?: () => ViewRef | undefined;
  onOpen: () => void;
}) {
  return (
    <Button
      ref={hintRef(
        {
          id: `inspector-artifact:${props.artifact.artifactId ?? props.artifact.title}`,
          label: props.artifact.title,
          paneId: "inspector",
          priority: 8,
          clipRef: props.clipRef,
          onActivate: props.onOpen,
          getYankText: () => props.artifact.artifactId || props.artifact.title,
        },
        props.rowRef,
      )}
      accessibilityLabel={props.artifact.title}
      accessibilityHint={`Open revision ${props.artifact.latestRev} · ${props.detail}`}
      class={`min-w-0 rounded-lg border gap-0.5 px-2 py-1.5 focus-visible:border-[#729ce3] ${
        props.cursor
          ? "border-[#4f7ce0] bg-[#172136]"
          : "border-transparent hover:bg-[#17171e]"
      }`}
      onPress={props.onOpen}
    >
      <View class="flex-row items-center gap-2">
        <Icon name="layers" size={12} color="#8b8b9c" />
        <Text class={`${rowText} font-medium`}>{props.artifact.title}</Text>
        <Text class={`${mono} shrink-0 text-[#666674]`}>v{props.artifact.latestRev}</Text>
      </View>
      <Text class="ml-5 text-[11px] text-[#6d6d7c]">{props.detail}</Text>
    </Button>
  );
}

function ChatInspectorSection(props: { title: string; count: number; children: JSX.Element }) {
  const open = signal(true);
  return (
    <Collapsible open={open()} class="px-2 pb-1 pt-1.5" content={
      <View class="gap-1.5 pb-1.5">{props.children}</View>
    }>
      <View
        role="button"
        accessibilityLabel={props.title}
        accessibilityState={{ expanded: open() }}
        class={`${rowFocus} mb-1 h-7 flex-row items-center gap-1.5 rounded-md border border-transparent px-1`}
        onPress={() => open.update((value) => !value)}
      >
        <Icon name={open() ? "chevron" : "right"} size={11} color="#818190" />
        <Text class="min-w-0 flex-1 text-[11px] uppercase tracking-[0.45px] text-[#8b8b99]">{props.title}</Text>
        <Text class={`${mono} shrink-0 text-[#878794]`}>{props.count}</Text>
      </View>
    </Collapsible>
  );
}

function ChatTaskRow(props: { task: TaskSummaryDto; onOpen: () => void }) {
  const status = () => taskStateToLabel(props.task.userState);
  return (
    <Button
      accessibilityLabel={`Open created task: ${props.task.title}`}
      class={`${card} gap-1 px-2.5 py-2 hover:bg-[#202026] focus-visible:border-[#729ce3]`}
      onPress={props.onOpen}
    >
      <View class="flex-row items-center gap-1.5">
        <StatusDot color={taskStatusColors[status()]} />
        <Text class="min-w-0 flex-1 text-[11px] text-[#9b9baa]">
          {status()}{props.task.cleanupPhase === "archived" ? " · archived" : ""}
        </Text>
        <Icon name="right" size={10} color="#878794" />
      </View>
      <Text class="line-clamp-2 text-[12px] font-medium text-[#ececf0]">{props.task.title}</Text>
      <Text class={`${mono} text-[#878794]`}>
        {props.task.checkoutTotalCount} {props.task.checkoutTotalCount === 1 ? "repo" : "repos"}
      </Text>
    </Button>
  );
}

export function WorkspaceChatInspector(props: {
  artifacts: ArtifactSummaryDto[];
  tasks: TaskSummaryDto[];
  loading: boolean;
  error: string;
  overlay: boolean;
  onOpenArtifact: (artifact: ArtifactSummaryDto) => void;
  onOpenTask: (taskId: string) => void;
  onClose: () => void;
  onRetry: () => void;
}) {
  return (
    <View
      accessibilityLabel="Workspace Chat inspector"
      class={`w-[292px] shrink-0 p-2.5 ${props.overlay ? "absolute bottom-0 right-0 top-0 z-10" : "min-h-0"}`}
    >
      <View class={`min-h-0 shrink overflow-hidden rounded-xl border border-[#24242c] bg-[#111115] ${props.overlay ? "shadow-2xl" : ""}`}>
        {props.overlay && (
          <View class="shrink-0 items-end px-1.5 pt-1.5">
            <IconButton label="Close chat inspector" icon="close" size={12} onPress={props.onClose} />
          </View>
        )}
        <Scroll class="min-h-0 shrink" scrollbar={false}>
          <ChatInspectorSection title="Artifacts" count={props.artifacts.length}>
            {props.artifacts.map((artifact) => (
              <ArtifactInspectorRow artifact={artifact} detail={artifactFormat(artifact.mimeType)} onOpen={() => props.onOpenArtifact(artifact)} />
            ))}
            {props.error ? (
              <View class="items-start gap-1.5 p-1">
                <Text role="alert" class="text-[12px] text-[#f2a8ac]">Could not load artifacts. {props.error}</Text>
                <Button accessibilityLabel="Retry loading chat artifacts" class="rounded-md border border-[#2a2a33] px-2 py-1 hover:bg-[#1c1c24]" onPress={props.onRetry}>
                  <Text class="text-[11px] text-[#d6d6e0]">Retry</Text>
                </Button>
              </View>
            ) : !props.artifacts.length && (
              <Text class="px-2 py-1 text-[11.5px] text-[#6d6d7c]">
                {props.loading ? "Loading artifacts…" : "No artifacts published in this chat yet."}
              </Text>
            )}
          </ChatInspectorSection>
          <View class="border-t border-[#1e1e24]">
            <ChatInspectorSection title="Created Tasks" count={props.tasks.length}>
              {props.tasks.map((task) => (
                <ChatTaskRow task={task} onOpen={() => props.onOpenTask(task.taskId)} />
              ))}
              {!props.tasks.length && (
                <Text class="px-2 py-1 text-[11.5px] text-[#6d6d7c]">No tasks created from this chat yet.</Text>
              )}
            </ChatInspectorSection>
          </View>
        </Scroll>
      </View>
    </View>
  );
}

function RepoRow(props: {
  workspaceId: string;
  repo: TaskRepoDto;
  cursor?: boolean;
  rowRef?: (node: ViewRef | undefined) => void;
  clipRef?: () => ViewRef | undefined;
  onOpenDiff: (repo: TaskRepoDto) => void;
  onOpenEditor: (repo: TaskRepoDto) => void;
  onStartReview: (repo: TaskRepoDto) => void;
}) {
  const externalStatus = signal("");
  const locked = () => !!props.repo.writeLockAttemptId;
  const failed = () => props.repo.checkoutPhase === "failed";

  const openExternal = async () => {
    externalStatus.set("Opening…");
    try {
      await HostBridge.openExternalEditor(preferredExternalEditor().target, props.workspaceId, props.repo.canonicalRelPath);
      externalStatus.set("");
    } catch (err) {
      externalStatus.set(err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <View
      ref={hintRef(
        {
          id: `inspector-repo:${props.repo.workspaceRepoId}`,
          label: `${props.repo.repoName} (${props.repo.branchName || props.repo.canonicalRelPath})`,
          paneId: "inspector",
          priority: 9,
          clipRef: props.clipRef,
          onActivate: () => props.onOpenDiff(props.repo),
          onSecondary: () => props.onOpenEditor(props.repo),
          getYankText: () => props.repo.latestCheckpointOid || props.repo.branchName || props.repo.canonicalRelPath,
        },
        props.rowRef,
      )}
      class={`gap-1 rounded-lg border px-1.5 py-1.5 ${
        props.cursor ? "border-[#4f7ce0] bg-[#172136]" : "border-transparent"
      }`}
    >
      <View class="min-w-0 flex-row items-center gap-1.5">
        <Icon
          name={failed() ? "alert" : locked() ? "lock" : "folder"}
          color={failed() ? "#f07178" : locked() ? "#e5a63a" : "#787886"}
          size={12}
        />
        <Text class={`${rowText} font-medium`}>{props.repo.repoName}</Text>
        <View class="shrink-0 flex-row items-center gap-1">
          {props.repo.linesAdded > 0 && <Text class={`${mono} text-[#58b78f]`}>+{props.repo.linesAdded}</Text>}
          {props.repo.linesDeleted > 0 && <Text class={`${mono} text-[#e16764]`}>-{props.repo.linesDeleted}</Text>}
        </View>
      </View>

      {locked() && (
        <Text class="ml-[18px] line-clamp-1 text-[11px] text-[#d9a441]">
          Write lock · {props.repo.writeLockAttemptId.slice(0, 10)}
        </Text>
      )}
      {failed() && (
        <Text class={`ml-[18px] line-clamp-2 ${mono} text-[#f09a9e]`}>
          {props.repo.checkoutError || "Checkout failed"}
        </Text>
      )}
      {externalStatus() ? (
        <Text class={`ml-[18px] line-clamp-1 ${mono} text-[#f09a9e]`}>{externalStatus()}</Text>
      ) : null}

      <View class="ml-[14px] flex-row flex-wrap items-center gap-2">
        <Button
          ref={hintRef({
            id: `inspector-repo-diff:${props.repo.workspaceRepoId}`,
            label: `Diff ${props.repo.repoName}`,
            paneId: "inspector",
            clipRef: props.clipRef,
            onActivate: () => props.onOpenDiff(props.repo),
          })}
          accessibilityLabel={`Diff: ${props.repo.repoName}`}
          onPress={() => props.onOpenDiff(props.repo)}
          class="h-5 justify-center rounded px-1 hover:bg-[#1a1a22] focus-visible:border-[#729ce3]"
        >
          <Text class="text-[11px] text-[#6f6f7e]">Diff</Text>
        </Button>
        <Button
          ref={hintRef({
            id: `inspector-repo-editor:${props.repo.workspaceRepoId}`,
            label: `Editor ${props.repo.repoName}`,
            paneId: "inspector",
            clipRef: props.clipRef,
            onActivate: () => props.onOpenEditor(props.repo),
          })}
          accessibilityLabel={`Editor: ${props.repo.repoName}`}
          onPress={() => props.onOpenEditor(props.repo)}
          class="h-5 justify-center rounded px-1 hover:bg-[#1a1a22] focus-visible:border-[#729ce3]"
        >
          <Text class="text-[11px] text-[#6f6f7e]">Editor</Text>
        </Button>
        <Button
          ref={hintRef({
            id: `inspector-repo-review:${props.repo.workspaceRepoId}`,
            label: `Review ${props.repo.repoName}`,
            paneId: "inspector",
            clipRef: props.clipRef,
            onActivate: () => props.onStartReview(props.repo),
          })}
          accessibilityLabel={`Review: ${props.repo.repoName}`}
          onPress={() => props.onStartReview(props.repo)}
          class="h-5 justify-center rounded px-1 hover:bg-[#1a1a22] focus-visible:border-[#729ce3]"
        >
          <Text class="text-[11px] text-[#6f6f7e]">Review</Text>
        </Button>
        <Button
          ref={hintRef({
            id: `inspector-repo-ide:${props.repo.workspaceRepoId}`,
            label: `IDE ${props.repo.repoName}`,
            paneId: "inspector",
            clipRef: props.clipRef,
            onActivate: () => void openExternal(),
            getYankText: () => props.repo.canonicalRelPath,
          })}
          accessibilityLabel={`Open in external IDE: ${props.repo.repoName}`}
          onPress={() => void openExternal()}
          class="h-5 flex-row items-center gap-0.5 rounded px-1 hover:bg-[#1a1a22] focus-visible:border-[#729ce3]"
        >
          <Icon name="externalLink" size={9} color="#666674" />
          <Text class="text-[10.5px] text-[#6f6f7e]">IDE</Text>
        </Button>
      </View>
    </View>
  );
}

function ThreadRow(props: {
  id: string;
  title: string;
  accessibilityLabel: string;
  summary?: ConversationSummaryDto | null;
  selected: boolean;
  cursor?: boolean;
  rowRef?: (node: ViewRef | undefined) => void;
  clipRef?: () => ViewRef | undefined;
  provider?: { name: string; color: string } | null;
  isReview?: boolean;
  reviewSubtitle?: string;
  reviewStale?: boolean;
  onPress: () => void;
}) {
  const status = () => threadStatusMeta(props.summary);
  const queued = () => props.summary?.queuedCount ?? 0;
  const approvals = () => props.summary?.pendingRequestCount ?? 0;
  const needsApproval = () => approvals() > 0;
  const isRunning = () => status().tone === "running";

  return (
    <Button
      ref={hintRef(
        {
          id: `inspector-thread:${props.id}`,
          label: props.title,
          paneId: "inspector",
          priority: 8,
          clipRef: props.clipRef,
          onActivate: props.onPress,
          getYankText: () => props.title,
        },
        props.rowRef,
      )}
      accessibilityLabel={props.accessibilityLabel}
      selected={props.selected}
      onPress={props.onPress}
      class={`min-w-0 gap-0.5 rounded-lg border px-2 py-1.5 focus-visible:border-[#729ce3] ${
        props.cursor
          ? "border-[#4f7ce0] bg-[#172136]"
          : needsApproval()
            ? "border-[#5e4419] bg-[#1e170c] hover:bg-[#261d0e]"
            : "border-transparent hover:bg-[#16161d] selected:border-[#2c2c35] selected:bg-[#17171f]"
      }`}
    >
      <View class="min-w-0 flex-row items-center gap-2">
        {needsApproval() ? (
          <Spinner size={11} color="#e5a63a" label="Waiting for approval" />
        ) : isRunning() ? (
          <Spinner size={11} color="#7eaaf7" label="Thread running" />
        ) : status().tone === "done" ? (
          <Icon name="check" size={11} color="#58b78f" />
        ) : props.isReview ? (
          <Icon name="shield" size={11} color={props.reviewStale ? "#e5a63a" : "#9c82ec"} />
        ) : (
          <StatusDot color={status().dotColor} />
        )}
        <Text class={`min-w-0 flex-1 line-clamp-2 text-[12px] ${props.selected || needsApproval() ? "font-medium text-[#f0f0f6]" : "text-[#d4d4de]"}`}>
          {props.title}
        </Text>
      </View>

      <View class="ml-[18px] flex-row items-center gap-1.5">
        <View class="min-w-0 flex-1 flex-row flex-wrap items-center gap-1.5">
          {needsApproval() ? (
            <Text class="text-[11px] text-[#d9a441]">Approval</Text>
          ) : props.reviewSubtitle ? (
            <Text class={`line-clamp-1 ${mono} ${props.reviewStale ? "text-[#d9a441]" : "text-[#78788a]"}`}>
              {props.reviewSubtitle}
            </Text>
          ) : props.provider ? (
            <Text class="text-[11px] text-[#6d6d7c]">{props.provider.name}</Text>
          ) : null}
          {queued() > 0 && (
            <Text class={`${mono} text-[#d9a441]`}>{queued()} queued</Text>
          )}
        </View>
        {needsApproval() && (
          <Text class="shrink-0 rounded border border-[#6e4f1c] bg-[#2e220e] px-1.5 py-0.5 text-[10px] font-medium text-[#eab854]">
            Review
          </Text>
        )}
      </View>
    </Button>
  );
}

export function WorkspaceInspector(props: {
  workspaceId: string;
  task: TaskDto;
  activeRepos: readonly WorkspaceRepoDto[];
  onProjectionChanged: (taskId: string) => Promise<void>;
  mainSummary?: ConversationSummaryDto | null;
  activeConversationId: string;
  instances: readonly ProviderInstanceDto[];
  collapsed: ReadonlySet<TaskInspectorSection>;
  overlay: boolean;
  onToggleSection: (section: TaskInspectorSection) => void;
  onSelectConversation: (conversationId: string) => void;
  onNewChild?: () => void;
  onOpenArtifact: (artifact: TaskArtifactLinkDto) => void;
  onOpenPullRequest?: (pullRequestId: string) => void;
  onOpenRepoDiff: (repo: TaskRepoDto) => void;
  onOpenRepoEditor: (repo: TaskRepoDto) => void;
  onStartRepoReview: (repo: TaskRepoDto) => void;
  onClose: () => void;
}) {
  const showAllRepos = signal(false);
  const modifiedRepos = () =>
    props.task.repos.filter((r) => r.modified || !!r.writeLockAttemptId || r.checkoutPhase === "failed");
  const visibleRepos = () => {
    const mod = modifiedRepos();
    if (showAllRepos() || mod.length === 0) return props.task.repos;
    return mod;
  };
  const hiddenUntouchedCount = () => Math.max(0, props.task.repos.length - modifiedRepos().length);

  const reposOpen = () => !props.collapsed.has("repositories");
  const threadsOpen = () => !props.collapsed.has("threads");
  const artifactsOpen = () => !props.collapsed.has("artifacts");
  const prsOpen = () => !props.collapsed.has("prs");
  const totalThreads = () => 1 + props.task.childConversations.length + props.task.reviewConversations.length;

  type InspectorNavItem = {
    id: string;
    section: TaskInspectorSection;
    isHeader?: boolean;
    isOpen?: boolean;
    activate: () => void;
  };

  const navItems = computed<InspectorNavItem[]>(() => {
    const list: InspectorNavItem[] = [];
    list.push({
      id: "section:repositories",
      section: "repositories",
      isHeader: true,
      isOpen: reposOpen(),
      activate: () => props.onToggleSection("repositories"),
    });
    if (reposOpen()) {
      for (const repo of visibleRepos()) {
        list.push({
          id: `repo:${repo.workspaceRepoId}`,
          section: "repositories",
          isOpen: true,
          activate: () => props.onOpenRepoDiff(repo),
        });
      }
    }
    list.push({
      id: "section:threads",
      section: "threads",
      isHeader: true,
      isOpen: threadsOpen(),
      activate: () => props.onToggleSection("threads"),
    });
    if (threadsOpen()) {
      list.push({
        id: `thread:${props.task.mainConversationId}`,
        section: "threads",
        isOpen: true,
        activate: () => props.onSelectConversation(props.task.mainConversationId),
      });
      for (const child of props.task.childConversations) {
        list.push({
          id: `thread:${child.conversationId}`,
          section: "threads",
          isOpen: true,
          activate: () => props.onSelectConversation(child.conversationId),
        });
      }
      for (const review of props.task.reviewConversations) {
        list.push({
          id: `thread:${review.conversationId}`,
          section: "threads",
          isOpen: true,
          activate: () => props.onSelectConversation(review.conversationId),
        });
      }
    }
    if (props.task.artifacts.length > 0) {
      list.push({
        id: "section:artifacts",
        section: "artifacts",
        isHeader: true,
        isOpen: artifactsOpen(),
        activate: () => props.onToggleSection("artifacts"),
      });
      if (artifactsOpen()) {
        for (const art of props.task.artifacts) {
          list.push({
            id: `artifact:${art.artifactId}`,
            section: "artifacts",
            isOpen: true,
            activate: () => props.onOpenArtifact(art),
          });
        }
      }
    }
    list.push({
      id: "section:prs",
      section: "prs",
      isHeader: true,
      isOpen: prsOpen(),
      activate: () => props.onToggleSection("prs"),
    });
    if (prsOpen()) {
      for (const pr of props.task.pullRequests) {
        list.push({
          id: `pr:${pr.pullRequestId}`,
          section: "prs",
          isOpen: true,
          activate: () => props.onOpenPullRequest?.(pr.pullRequestId),
        });
      }
    }
    return list;
  });

  const cursorId = signal<string>(getPaneCursor<string>("inspector") ?? "section:repositories");
  let inspectorContainerRef: ViewRef | undefined;
  let scrollRef: ScrollRef | undefined;
  let scrollY = 0;
  const rowRefs = new Map<string, ViewRef>();
  const bindRowRef = (id: string) => (node: ViewRef | undefined) => {
    if (node) rowRefs.set(id, node);
    else rowRefs.delete(id);
  };

  const currentItemIndex = () => {
    const list = navItems();
    const idx = list.findIndex((item) => item.id === cursorId());
    return idx >= 0 ? idx : 0;
  };
  const currentItem = () => navItems()[currentItemIndex()];
  const isRowCursor = (id: string) => isPaneFocused("inspector") && currentItem()?.id === id;

  const setCursorByIndex = (nextIndex: number) => {
    const list = navItems();
    if (!list.length) return;
    const clamped = Math.max(0, Math.min(list.length - 1, nextIndex));
    const target = list[clamped];
    cursorId.set(target.id);
    setPaneCursor("inspector", target.id);
    rowRefs.get(target.id)?.reveal({ vertical: "nearest", animated: false });
  };

  effect(() => {
    return registerPane({
      id: "inspector",
      focusTarget: () => inspectorContainerRef,
      clipTarget: () => inspectorContainerRef,
      move: (delta) => setCursorByIndex(currentItemIndex() + delta),
      top: () => {
        setCursorByIndex(0);
        scrollY = 0;
        scrollRef?.scrollTo({ y: 0, animated: false });
      },
      bottom: () => {
        setCursorByIndex(navItems().length - 1);
        scrollRef?.scrollToEnd({ animated: false });
      },
      halfPage: (dir) => {
        scrollY = Math.max(0, scrollY + dir * 200);
        scrollRef?.scrollTo({ y: scrollY, animated: false });
      },
      activate: () => currentItem()?.activate(),
      collapse: () => {
        const item = currentItem();
        if (!item) return false;
        if (item.isHeader && item.isOpen) {
          props.onToggleSection(item.section);
          return true;
        }
        return false;
      },
      expand: () => {
        const item = currentItem();
        if (!item) return false;
        if (item.isHeader && !item.isOpen) {
          props.onToggleSection(item.section);
          return true;
        }
        return false;
      },
    });
  });

  return (
    <View
      ref={(node) => { inspectorContainerRef = node; }}
      focusable
      accessibilityLabel="Task inspector"
      class={`w-[292px] shrink-0 p-2.5 ${props.overlay ? "absolute bottom-0 right-0 top-0 z-10" : "min-h-0"}`}
      onFocusIn={() => setActivePane("inspector")}
    >
      <Scroll
        ref={(node) => { scrollRef = node; }}
        onScroll={({ offset }) => {
          invalidateHintsOnScroll();
          scrollY = offset.y;
        }}
        class={`min-h-0 shrink overflow-hidden rounded-xl border border-[#24242c] bg-[#111115] ${props.overlay ? "shadow-2xl" : ""}`}
        style={paneBorderStyle("inspector")}
        scrollbar={false}
      >
        {props.overlay && (
          <View class="items-end px-2 pt-1.5">
            <IconButton label="Close inspector" icon="close" size={12} onPress={props.onClose} />
          </View>
        )}

        <Collapsible
          open={reposOpen()}
          class="border-b border-[#1e1e24] px-2.5 py-2"
          content={
            <View class="gap-1 pt-1">
              {visibleRepos().map((repo) => (
                <RepoRow
                  workspaceId={props.workspaceId}
                  repo={repo}
                  cursor={isRowCursor(`repo:${repo.workspaceRepoId}`)}
                  rowRef={bindRowRef(`repo:${repo.workspaceRepoId}`)}
                  clipRef={() => inspectorContainerRef}
                  onOpenDiff={props.onOpenRepoDiff}
                  onOpenEditor={props.onOpenRepoEditor}
                  onStartReview={props.onStartRepoReview}
                />
              ))}
              {visibleRepos().length === 0 && (
                <Text class="px-1.5 py-1.5 text-[11px] text-[#6d6d7c]">No repositories in this task.</Text>
              )}
              {modifiedRepos().length > 0 && hiddenUntouchedCount() > 0 && (
                <Button
                  accessibilityLabel={showAllRepos() ? "Hide untouched repositories" : "Show untouched repositories"}
                  onPress={() => showAllRepos.update((v) => !v)}
                  class="mt-0.5 h-6 items-center justify-center rounded-md border border-[#22222a] bg-[#121216] hover:bg-[#191920]"
                >
                  <Text class="text-[10.5px] text-[#7c7c8c]">
                    {showAllRepos()
                      ? "Hide untouched repos"
                      : `Show ${hiddenUntouchedCount()} untouched ${hiddenUntouchedCount() === 1 ? "repo" : "repos"}`}
                  </Text>
                </Button>
              )}
            </View>
          }
        >
          <View
            ref={bindRowRef("section:repositories")}
            role="button"
            accessibilityLabel="Modified Repositories"
            accessibilityState={{ expanded: reposOpen() }}
            class={`${rowFocus} h-6 flex-row items-center gap-1.5 rounded-md border px-1 ${isRowCursor("section:repositories") ? "border-[#4f7ce0] bg-[#172136]" : "border-transparent"}`}
            onPress={() => props.onToggleSection("repositories")}
          >
            <Icon name={reposOpen() ? "chevron" : "right"} size={10} color="#686876" />
            <Text class="min-w-0 flex-1 line-clamp-1 text-[10.5px] font-semibold uppercase tracking-[0.5px] text-[#6d6d7c]">
              Modified Repositories
            </Text>
            <Text class={`${mono} shrink-0 text-[#5e5e6c]`}>
              {modifiedRepos().length || props.task.repos.length}
            </Text>
          </View>
        </Collapsible>

        <Collapsible
          open={threadsOpen()}
          class="border-b border-[#1e1e24] px-2.5 py-2"
          content={
            <View class="gap-1 pt-1">
              <ThreadRow
                id={props.task.mainConversationId}
                title="Main"
                accessibilityLabel="Inspector thread: Main Thread"
                summary={props.mainSummary}
                selected={props.activeConversationId === props.task.mainConversationId}
                cursor={isRowCursor(`thread:${props.task.mainConversationId}`)}
                rowRef={bindRowRef(`thread:${props.task.mainConversationId}`)}
                clipRef={() => inspectorContainerRef}
                provider={providerBadgeLabel(props.mainSummary?.providerInstanceId, props.instances)}
                onPress={() => props.onSelectConversation(props.task.mainConversationId)}
              />

              {props.task.childConversations.map((child) => {
                const title = child.title || "Child Thread";
                return (
                  <ThreadRow
                    id={child.conversationId}
                    title={title}
                    accessibilityLabel={`Inspector thread: ${title}`}
                    summary={child}
                    selected={props.activeConversationId === child.conversationId}
                    cursor={isRowCursor(`thread:${child.conversationId}`)}
                    rowRef={bindRowRef(`thread:${child.conversationId}`)}
                    clipRef={() => inspectorContainerRef}
                    provider={providerBadgeLabel(child.providerInstanceId, props.instances)}
                    onPress={() => props.onSelectConversation(child.conversationId)}
                  />
                );
              })}

              {props.task.reviewConversations.map((review) => {
                const title = review.title || "Independent Review";
                const pills = buildReviewRepoPills(review.pinnedRefsJson, props.task.repos, true);
                const stale = pills.some((pill) => pill.stale);
                const subtitle = pills.map(reviewPillText).join(" · ");
                return (
                  <ThreadRow
                    id={review.conversationId}
                    title={title}
                    accessibilityLabel={`Inspector review: ${title}`}
                    summary={review}
                    selected={props.activeConversationId === review.conversationId}
                    cursor={isRowCursor(`thread:${review.conversationId}`)}
                    rowRef={bindRowRef(`thread:${review.conversationId}`)}
                    clipRef={() => inspectorContainerRef}
                    provider={providerBadgeLabel(review.providerInstanceId, props.instances)}
                    isReview
                    reviewSubtitle={subtitle}
                    reviewStale={stale}
                    onPress={() => props.onSelectConversation(review.conversationId)}
                  />
                );
              })}
            </View>
          }
        >
          <View class="h-6 flex-row items-center gap-1">
            <View
              ref={bindRowRef("section:threads")}
              role="button"
              accessibilityLabel="Threads & Reviews"
              accessibilityState={{ expanded: threadsOpen() }}
              class={`${rowFocus} min-w-0 flex-1 h-6 flex-row items-center gap-1.5 rounded-md border px-1 ${isRowCursor("section:threads") ? "border-[#4f7ce0] bg-[#172136]" : "border-transparent"}`}
              onPress={() => props.onToggleSection("threads")}
            >
              <Icon name={threadsOpen() ? "chevron" : "right"} size={10} color="#686876" />
              <Text class="shrink line-clamp-1 text-[10.5px] font-semibold uppercase tracking-[0.5px] text-[#6d6d7c]">
                Threads &amp; Reviews
              </Text>
              <Text class={`${mono} shrink-0 text-[#5e5e6c]`}>{totalThreads()}</Text>
            </View>
            {props.onNewChild && (
              <Button
                accessibilityLabel="New Child Thread"
                onPress={props.onNewChild}
                class="h-5 shrink-0 flex-row items-center gap-0.5 rounded px-1.5 hover:bg-[#1a1a22] focus-visible:border-[#729ce3]"
              >
                <Icon name="plus" size={10} color="#7e7e8e" />
                <Text class="text-[10.5px] font-medium text-[#8a8a9a]">Child</Text>
              </Button>
            )}
          </View>
        </Collapsible>

        {props.task.artifacts.length > 0 && (
          <Collapsible
            open={artifactsOpen()}
            class="border-b border-[#1e1e24] px-2.5 py-2"
            content={
              <View class="gap-1 pt-1">
                {props.task.artifacts.map((art) => (
                  <ArtifactInspectorRow
                    artifact={art}
                    detail={art.relation}
                    cursor={isRowCursor(`artifact:${art.artifactId}`)}
                    rowRef={bindRowRef(`artifact:${art.artifactId}`)}
                    clipRef={() => inspectorContainerRef}
                    onOpen={() => props.onOpenArtifact(art)}
                  />
                ))}
              </View>
            }
          >
            <View
              ref={bindRowRef("section:artifacts")}
              role="button"
              accessibilityLabel="Artifacts"
              accessibilityState={{ expanded: artifactsOpen() }}
              class={`${rowFocus} h-6 flex-row items-center gap-1.5 rounded-md border px-1 ${isRowCursor("section:artifacts") ? "border-[#4f7ce0] bg-[#172136]" : "border-transparent"}`}
              onPress={() => props.onToggleSection("artifacts")}
            >
              <Icon name={artifactsOpen() ? "chevron" : "right"} size={10} color="#686876" />
              <Text class="min-w-0 flex-1 line-clamp-1 text-[10.5px] font-semibold uppercase tracking-[0.5px] text-[#6d6d7c]">
                Artifacts
              </Text>
              <Text class={`${mono} shrink-0 text-[#5e5e6c]`}>{props.task.artifacts.length}</Text>
            </View>
          </Collapsible>
        )}

        <TaskPullRequests
          workspaceId={props.workspaceId}
          task={props.task}
          activeRepos={props.activeRepos}
          open={prsOpen()}
          headerCursor={isRowCursor("section:prs")}
          headerRef={bindRowRef("section:prs")}
          activePrCursorId={isPaneFocused("inspector") && currentItem()?.id.startsWith("pr:") ? currentItem()!.id.slice(3) : ""}
          bindPrRowRef={(prId) => bindRowRef(`pr:${prId}`)}
          clipRef={() => inspectorContainerRef}
          onToggle={() => props.onToggleSection("prs")}
          onOpenReview={props.onOpenPullRequest}
          onProjectionChanged={props.onProjectionChanged}
        />
      </Scroll>
    </View>
  );
}
