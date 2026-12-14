import { Scroll, View, computed, effect, signal, type ScrollRef, type ViewRef } from "nsh";
import { CreateTaskDialog } from "./CreateTaskDialog";
import { Text } from "./fontScale";
import { Button, Collapsible, MenuButton } from "nsh/base";
import {
  HostBridge,
  ContentHost,
  TaskHost,
  type TaskSummaryDto,
  type ArtifactSummaryDto,
  type ConversationSummaryDto,
  type ProviderInstanceDto,
  type SessionDto,
  type SessionRepoDto,
  type WorkspaceRepoDto,
} from "devcroft-next/native";
import { artifactFormat } from "./ArtifactView";
import { preferredExternalEditor } from "./editorPreference";
import { nextCommandId, taskStateToLabel, taskStatusColors } from "./hostUtils";
import {
  buildReviewRepoPills,
  providerBadgeLabel,
  reviewPillText,
  threadStatusMeta,
} from "./threadUiHelpers";
import { SessionPullRequests } from "./SessionPullRequests";
import { Icon, IconButton, Spinner, StatusDot } from "./workspaceUI";
import {
  getPaneCursor,
  isPaneFocused,
  registerPane,
  setPaneCursor,
} from "./navigation/paneRegistry";
import { PaneFocusRing } from "./navigation/PaneFocusRing";
import { setActivePane } from "./navigation/navigationStore";
import { hintRef, invalidateHintsOnScroll } from "./navigation/hintRegistry";

export type SessionInspectorSection = "repositories" | "threads" | "artifacts" | "prs" | "tasks";
export type SessionTool = "diff" | "editor" | "terminal";

const rowText = "min-w-0 flex-1 line-clamp-1 text-[12px] text-[#e6e6ee]";
const mono = "font-mono text-[10px]";
const card = "min-w-0 rounded-lg border border-transparent";
const rowFocus = "focus-visible:border-dev-focus hover:bg-[#17171e]";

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
      class={`min-w-0 rounded-lg border gap-0.5 px-2 py-1.5 focus-visible:border-dev-focus ${
        props.cursor
          ? "border-dev-cursor bg-[#172136]"
          : "border-transparent hover:bg-[#17171e]"
      }`}
      onPress={props.onOpen}
    >
      <View class="flex-row items-center gap-1.5">
        <Icon name={props.detail === "HTML" ? "code" : "layers"} size={12} color={props.detail === "HTML" ? "#a890f8" : "#858591"} />
        <View class="min-w-0 flex-1 gap-0.5">
          <Text class="line-clamp-1 text-[12px] text-[#d4d4dc]">{props.artifact.title}</Text>
          <Text class="text-[10.5px] text-[#747483]">{props.detail === "HTML" ? "Interactive HTML" : props.detail}</Text>
        </View>
        <Text class={`${mono} shrink-0 text-dev-placeholder`}>v{props.artifact.latestRev}</Text>
      </View>
    </Button>
  );
}

function RepoRow(props: {
  workspaceId: string;
  repo: SessionRepoDto;
  cursor?: boolean;
  rowRef?: (node: ViewRef | undefined) => void;
  clipRef?: () => ViewRef | undefined;
  onOpenDiff: (repo: SessionRepoDto) => void;
  onOpenEditor: (repo: SessionRepoDto) => void;
  onStartReview: (repo: SessionRepoDto) => void;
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
        props.cursor ? "border-dev-cursor bg-[#172136]" : "border-transparent"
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
        <Text class={`ml-[18px] line-clamp-2 ${mono} text-dev-error`}>
          {props.repo.checkoutError || "Checkout failed"}
        </Text>
      )}
      {externalStatus() ? (
        <Text class={`ml-[18px] line-clamp-1 ${mono} text-dev-error`}>{externalStatus()}</Text>
      ) : null}

      <View class="ml-[12px] flex-row flex-wrap items-center gap-0.5">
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
          class="h-5 justify-center rounded px-1 hover:bg-dev-card focus-visible:border-dev-focus"
        >
          <Text class="text-[10.5px] text-[#81818f]">Diff</Text>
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
          class="h-5 justify-center rounded px-1 hover:bg-dev-card focus-visible:border-dev-focus"
        >
          <Text class="text-[10.5px] text-[#81818f]">Editor</Text>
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
          class="h-5 justify-center rounded px-1 hover:bg-dev-card focus-visible:border-dev-focus"
        >
          <Text class="text-[10.5px] text-[#81818f]">Review</Text>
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
          class="h-5 flex-row items-center gap-0.5 rounded px-1 hover:bg-dev-card focus-visible:border-dev-focus"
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
      class={`min-w-0 gap-0.5 rounded-lg border px-2 py-1.5 focus-visible:border-dev-focus ${
        props.cursor
          ? "border-dev-cursor bg-[#172136]"
          : needsApproval()
            ? "border-[#50391b] bg-[#191619] hover:bg-[#261d0e]"
            : "border-transparent hover:bg-[#16161d] selected:border-[#303035] selected:bg-[#26262c]"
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
        <Text class={`min-w-0 flex-1 line-clamp-1 text-[12px] ${props.selected || needsApproval() ? "font-medium text-[#f0f0f6]" : "text-[#d4d4de]"}`}>
          {props.title}
        </Text>
      </View>

      <View class="ml-[18px] flex-row items-center gap-1.5">
        <View class="min-w-0 flex-1 flex-row flex-wrap items-center gap-1.5">
          {needsApproval() ? (
            <Text class="font-mono text-[10px] text-[#efb735]">Approval</Text>
          ) : props.reviewSubtitle ? (
            <Text class={`line-clamp-1 ${mono} ${props.reviewStale ? "text-[#d9a441]" : "text-[#78788a]"}`}>
              {props.reviewSubtitle}
            </Text>
          ) : props.provider ? (
            <Text class="font-mono text-[10px] text-[#898997]">{props.provider.name}</Text>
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

export const SESSION_INSPECTOR_WIDTH = 322;

export function SessionInspector(props: {
  inactive: boolean;
  workspaceId: string;
  session: SessionDto;
  activeRepos: readonly WorkspaceRepoDto[];
  onProjectionChanged: (sessionId: string) => Promise<void>;
  mainSummary?: ConversationSummaryDto | null;
  activeConversationId: string;
  instances: readonly ProviderInstanceDto[];
  collapsed: ReadonlySet<SessionInspectorSection>;
  overlay: boolean;
  columnHeader: boolean;
  onToggleSection: (section: SessionInspectorSection) => void;
  onSelectConversation: (conversationId: string) => void;
  onOpenTask: (taskId: string) => void;
  onNewChild?: () => void;
  onOpenArtifact: (artifact: ArtifactSummaryDto) => void;
  artifactVersion: number;
  onCheckoutRepo: (repoId: string) => Promise<void>;
  onOpenPullRequest?: (pullRequestId: string) => void;
  onOpenRepoDiff: (repo: SessionRepoDto) => void;
  onOpenRepoEditor: (repo: SessionRepoDto) => void;
  onStartRepoReview: (repo: SessionRepoDto) => void;
  onClose: () => void;
}) {
  const changedRepos = computed(() => props.session.repos.filter((repo) => repo.checkoutPhase === "ready" && repo.modified));
  const availableRepos = () => props.activeRepos.filter((repo) =>
    !props.session.repos.some((entry) => entry.workspaceRepoId === repo.workspaceRepoId && entry.checkoutPhase !== "failed"));
  const editable = () => props.session.summary.cleanupPhase === "active";
  const artifacts = signal<ArtifactSummaryDto[]>([]);
  const artifactError = signal("");
  const checkoutBusy = signal(false);
  const checkoutError = signal("");
  const linkChoices = signal<TaskSummaryDto[] | null>(null);
  const createOpen = signal(false);
  const taskBusy = signal(false);
  const taskError = signal("");

  effect(() => {
    const workspaceId = props.workspaceId;
    const sessionId = props.session.summary.sessionId;
    props.artifactVersion;
    let current = true;
    artifacts.set([]);
    artifactError.set("");
    void ContentHost.listArtifacts(workspaceId, sessionId).then(
      (list) => { if (current) artifacts.set(list.filter((entry) => !entry.archived)); },
      (error) => { if (current) artifactError.set(String(error)); },
    );
    return () => { current = false; };
  });

  effect(() => {
    props.session.summary.sessionId;
    linkChoices.set(null);
    createOpen.set(false);
    taskError.set("");
  });

  const updateTasks = async (update: (workspaceId: string, sessionId: string) => Promise<void>) => {
    if (taskBusy()) return;
    const workspaceId = props.workspaceId;
    const sessionId = props.session.summary.sessionId;
    taskBusy.set(true);
    taskError.set("");
    try {
      await update(workspaceId, sessionId);
      await props.onProjectionChanged(sessionId);
    } catch (error) {
      if (sessionId === props.session.summary.sessionId) taskError.set(String(error));
    } finally {
      taskBusy.set(false);
    }
  };

  const loadTaskChoices = () => updateTasks(async (workspaceId, sessionId) => {
    const choices = await TaskHost.list(workspaceId);
    if (sessionId === props.session.summary.sessionId) linkChoices.set(choices);
  });

  const linkTask = (taskId: string) => updateTasks(async (workspaceId, sessionId) => {
    await TaskHost.linkSession(nextCommandId("link-task"), workspaceId, sessionId, taskId);
    linkChoices.set(null);
  });

  const createTask = (title: string, description: string) => updateTasks(async (workspaceId, sessionId) => {
    await TaskHost.create(nextCommandId("create-task"), workspaceId, title, description, [sessionId]);
    createOpen.set(false);
  });

  const checkout = async (repoId: string) => {
    if (checkoutBusy()) return;
    checkoutBusy.set(true);
    checkoutError.set("");
    try {
      await props.onCheckoutRepo(repoId);
    } catch (error) {
      checkoutError.set(String(error));
    } finally {
      checkoutBusy.set(false);
    }
  };


  const reposOpen = () => !props.collapsed.has("repositories");
  const threadsOpen = () => !props.collapsed.has("threads");
  const artifactsOpen = () => !props.collapsed.has("artifacts");
  const prsOpen = () => !props.collapsed.has("prs");
  const tasksOpen = () => !props.collapsed.has("tasks");
  const expandTasks = () => {
    if (!tasksOpen()) props.onToggleSection("tasks");
  };
  const openTaskLinker = () => {
    expandTasks();
    void loadTaskChoices();
  };
  const openTaskCreator = () => {
    expandTasks();
    taskError.set("");
    createOpen.set(true);
  };
  const hasRepos = () => changedRepos().length > 0;
  const hasPrs = () => props.session.pullRequests.length > 0;
  const hasArtifacts = () => artifacts().length > 0;
  const hasTasks = () => props.session.linkedTasks.length > 0;
  const prActions = signal<{ create: () => void; refresh: () => void }>();
  const inspectorActions = computed(() => {
    const items = [];
    const pr = prActions();
    if (!hasPrs() && pr) {
      items.push({ id: "create-pr", label: "Create PR", run: pr.create },
        { id: "refresh", label: "Refresh pull requests", run: pr.refresh });
    }
    if (editable() && !hasTasks() && !taskBusy()) {
      items.push({ id: "link", label: "Link task", run: openTaskLinker },
        { id: "new", label: "Create linked task", run: openTaskCreator });
    }
    if (editable() && !hasRepos() && !checkoutBusy()) {
      for (const repo of availableRepos()) {
        items.push({ id: `checkout:${repo.workspaceRepoId}`, label: `Check out ${repo.repoName}`, run: () => void checkout(repo.workspaceRepoId) });
      }
    }
    return items;
  });
  const totalThreads = () => 1 + props.session.childConversations.length + props.session.reviewConversations.length;

  type InspectorNavItem = {
    id: string;
    section: SessionInspectorSection;
    isHeader?: boolean;
    isOpen?: boolean;
    activate: () => void;
  };

  const navItems = computed<InspectorNavItem[]>(() => {
    const list: InspectorNavItem[] = [];
    list.push({
      id: "section:threads",
      section: "threads",
      isHeader: true,
      isOpen: threadsOpen(),
      activate: () => props.onToggleSection("threads"),
    });
    if (threadsOpen()) {
      list.push({
        id: `thread:${props.session.mainConversationId}`,
        section: "threads",
        isOpen: true,
        activate: () => props.onSelectConversation(props.session.mainConversationId),
      });
      for (const child of props.session.childConversations) {
        list.push({
          id: `thread:${child.conversationId}`,
          section: "threads",
          isOpen: true,
          activate: () => props.onSelectConversation(child.conversationId),
        });
      }
      for (const review of props.session.reviewConversations) {
        list.push({
          id: `thread:${review.conversationId}`,
          section: "threads",
          isOpen: true,
          activate: () => props.onSelectConversation(review.conversationId),
        });
      }
    }
    if (hasRepos()) list.push({
      id: "section:repositories",
      section: "repositories",
      isHeader: true,
      isOpen: reposOpen(),
      activate: () => props.onToggleSection("repositories"),
    });
    if (reposOpen()) {
      for (const repo of changedRepos()) {
        list.push({
          id: `repo:${repo.workspaceRepoId}`,
          section: "repositories",
          isOpen: true,
          activate: () => props.onOpenRepoDiff(repo),
        });
      }
    }
    if (hasPrs()) list.push({
      id: "section:prs",
      section: "prs",
      isHeader: true,
      isOpen: prsOpen(),
      activate: () => props.onToggleSection("prs"),
    });
    if (prsOpen()) {
      for (const pr of props.session.pullRequests) {
        list.push({
          id: `pr:${pr.pullRequestId}`,
          section: "prs",
          isOpen: true,
          activate: () => props.onOpenPullRequest?.(pr.pullRequestId),
        });
      }
    }
    if (hasArtifacts()) list.push({
      id: "section:artifacts",
      section: "artifacts",
      isHeader: true,
      isOpen: artifactsOpen(),
      activate: () => props.onToggleSection("artifacts"),
    });
    if (artifactsOpen()) {
      for (const art of artifacts()) {
        list.push({
          id: `artifact:${art.artifactId}`,
          section: "artifacts",
          isOpen: true,
          activate: () => props.onOpenArtifact(art),
        });
      }
    }
    if (hasTasks()) list.push({
      id: "section:tasks",
      section: "tasks",
      isHeader: true,
      isOpen: tasksOpen(),
      activate: () => props.onToggleSection("tasks"),
    });
    if (tasksOpen()) {
      for (const task of props.session.linkedTasks) {
        list.push({
          id: `task:${task.taskId}`,
          section: "tasks",
          isOpen: true,
          activate: () => props.onOpenTask(task.taskId),
        });
      }
    }
    return list;
  });

  const cursorId = signal<string>(getPaneCursor<string>("inspector") ?? "section:threads");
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

  const jumpTo = (section: SessionInspectorSection) => {
    const index = navItems().findIndex((item) => item.id === `section:${section}`);
    if (index >= 0) setCursorByIndex(index);
  };

  effect(() => {
    if (props.inactive) return;
    return registerPane({
      itemShortcutLabels: { c: "Threads", p: "PRs", a: "Artifacts" },
      itemActions: { c: () => jumpTo("threads"), p: () => jumpTo("prs"), a: () => jumpTo("artifacts") },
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
      accessibilityLabel="Session inspector"
      class={`${props.inactive ? "hidden" : ""} max-w-full shrink-0 bg-dev-sidebar ${props.columnHeader ? "border-l border-dev-divider" : ""} ${props.overlay ? "absolute bottom-0 right-0 top-0 z-10 shadow-2xl" : "relative min-h-0"}`}
      style={{ width: SESSION_INSPECTOR_WIDTH }}
      onFocusIn={() => setActivePane("inspector")}
    >
      <PaneFocusRing pane="inspector" />
      {props.overlay && (
        <View class="shrink-0 flex-row justify-end px-2 py-1">
          <IconButton label="Close inspector" icon="close" size={12} onPress={props.onClose} />
        </View>
      )}
      <Scroll
        ref={(node) => { scrollRef = node; }}
        onScroll={({ offset }) => {
          invalidateHintsOnScroll();
          scrollY = offset.y;
        }}
        class={`min-h-0 flex-1 overflow-hidden ${props.columnHeader ? "" : "border-l border-[#303032]"}`}
        scrollbar={false}
      >
        <Collapsible
          open={threadsOpen()}
          class="border-b border-[#1e1e24] px-2 py-2"
          content={
            <View class="gap-0.5 pt-1">
              <ThreadRow
                id={props.session.mainConversationId}
                title="Main"
                accessibilityLabel="Inspector thread: Main Thread"
                summary={props.mainSummary}
                selected={props.activeConversationId === props.session.mainConversationId}
                cursor={isRowCursor(`thread:${props.session.mainConversationId}`)}
                rowRef={bindRowRef(`thread:${props.session.mainConversationId}`)}
                clipRef={() => inspectorContainerRef}
                provider={providerBadgeLabel(props.mainSummary?.providerInstanceId, props.instances)}
                onPress={() => props.onSelectConversation(props.session.mainConversationId)}
              />

              {props.session.childConversations.map((child) => {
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

              {props.session.reviewConversations.map((review) => {
                const title = review.title || "Independent Review";
                const pills = buildReviewRepoPills(review.pinnedRefsJson, props.session.repos, true);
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
              class={`${rowFocus} min-w-0 flex-1 h-6 flex-row items-center gap-1.5 rounded-md border px-1 ${isRowCursor("section:threads") ? "border-dev-cursor bg-[#172136]" : "border-transparent"}`}
              onPress={() => props.onToggleSection("threads")}
            >
              <Icon name={threadsOpen() ? "chevron" : "right"} size={10} color="#686876" />
              <Text class="shrink line-clamp-1 text-[10.5px] font-medium tracking-[0.5px] text-[#6d6d7c]">
                Threads
              </Text>
              <Text class={`${mono} shrink-0 text-[#5e5e6c]`}>{totalThreads()}</Text>
            </View>
            {editable() && props.onNewChild && (
              <Button
                accessibilityLabel="New Child Thread"
                onPress={props.onNewChild}
                class="h-5 shrink-0 flex-row items-center gap-0.5 rounded px-1.5 hover:bg-dev-card focus-visible:border-dev-focus"
              >
                <Icon name="plus" size={10} color="#7e7e8e" />
                <Text class="text-[10.5px] font-medium text-[#8a8a9a]">Child</Text>
              </Button>
            )}
            {inspectorActions().length > 0 && (
              <MenuButton accessibilityLabel="Inspector actions" class="h-5 w-5 items-center justify-center rounded hover:bg-dev-card"
                items={inspectorActions().map(({ id, label }) => ({ id, label }))}
                onSelect={({ id }) => inspectorActions().find((item) => item.id === id)?.run()}>
                <Icon name="more" size={13} />
              </MenuButton>
            )}
          </View>
        </Collapsible>
        {hasRepos() && (
          <Collapsible
            open={reposOpen()}
            class="border-b border-[#1e1e24] px-2 py-2"
            content={
              <View class="gap-0.5 pt-1">
                {changedRepos().map((repo) => (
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
              </View>
            }
          >
            <View class="h-6 flex-row items-center gap-1">
              <View
                ref={bindRowRef("section:repositories")}
                role="button"
                accessibilityLabel="Repositories"
                accessibilityState={{ expanded: reposOpen() }}
                class={`${rowFocus} min-w-0 flex-1 h-6 flex-row items-center gap-1.5 rounded-md border px-1 ${isRowCursor("section:repositories") ? "border-dev-cursor bg-[#172136]" : "border-transparent"}`}
                onPress={() => props.onToggleSection("repositories")}
              >
                <Icon name={reposOpen() ? "chevron" : "right"} size={10} color="#686876" />
                <Text class="shrink line-clamp-1 text-[10.5px] font-medium tracking-[0.5px] text-[#6d6d7c]">
                  Repositories
                </Text>
                <Text class={`${mono} shrink-0 text-[#5e5e6c]`}>
                  {changedRepos().length}
                </Text>
              </View>
              {editable() && availableRepos().length > 0 && (
                <MenuButton
                  accessibilityLabel="Check out repo"
                  disabled={checkoutBusy()}
                  class="h-5 flex-row items-center gap-1 rounded px-1.5 hover:bg-dev-card"
                  items={availableRepos().map((repo) => ({ id: repo.workspaceRepoId, label: repo.repoName }))}
                  onSelect={({ id }) => void checkout(id)}
                >
                  <Icon name="plus" size={10} />
                  <Text class="text-[11px] text-[#9494a0]">{checkoutBusy() ? "Checking out…" : "Check out"}</Text>
                </MenuButton>
              )}
            </View>
          </Collapsible>
        )}
        {!!checkoutError() && <Text role="alert" class="px-2 text-[11px] text-dev-error">{checkoutError()}</Text>}
        <SessionPullRequests
          onActions={prActions.set}
          workspaceId={props.workspaceId}
          session={props.session}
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
        {!!artifactError() && <Text role="alert" class="px-2 text-[11px] text-dev-error">{artifactError()}</Text>}
        {hasArtifacts() && (
          <Collapsible
            open={artifactsOpen()}
            class="border-b border-[#1e1e24] px-2 py-2"
            content={
              <View class="gap-0.5 pt-1">
                {artifacts().map((art) => (
                  <ArtifactInspectorRow
                    artifact={art}
                    detail={artifactFormat(art.mimeType)}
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
              class={`${rowFocus} h-6 flex-row items-center gap-1.5 rounded-md border px-1 ${isRowCursor("section:artifacts") ? "border-dev-cursor bg-[#172136]" : "border-transparent"}`}
              onPress={() => props.onToggleSection("artifacts")}
            >
              <Icon name={artifactsOpen() ? "chevron" : "right"} size={10} color="#686876" />
              <Text class="shrink line-clamp-1 text-[10.5px] font-medium tracking-[0.5px] text-[#6d6d7c]">
                Artifacts
              </Text>
              <Text class={`${mono} shrink-0 text-[#5e5e6c]`}>{artifacts().length}</Text>
            </View>
          </Collapsible>
        )}
        {(hasTasks() || createOpen() || linkChoices() !== null || !!taskError()) && (
          <Collapsible
            open={tasksOpen()}
            class="px-2 py-2"
            content={
              <View class="gap-1 pt-1">
                {linkChoices() !== null && (
                  <View class="gap-1 rounded-md border border-[#282833] p-1">
                    {(linkChoices() ?? []).filter((task) => !props.session.linkedTasks.some((entry) => entry.taskId === task.taskId)).map((task) => (
                      <Button disabled={taskBusy()} onPress={() => void linkTask(task.taskId)} class="rounded px-1 py-1 hover:bg-dev-card">
                        <Text class={rowText}>#{task.taskNumber} {task.title}</Text>
                      </Button>
                    ))}
                    {(linkChoices() ?? []).every((task) => props.session.linkedTasks.some((entry) => entry.taskId === task.taskId)) && (
                      <Text class="p-1 text-[11px] text-[#8a8a9a]">No other active tasks.</Text>
                    )}
                    <Button onPress={() => linkChoices.set(null)} class="rounded px-1 py-1 hover:bg-dev-card">
                      <Text class="text-[11px] text-[#a3a3b0]">Close</Text>
                    </Button>
                  </View>
                )}
                {createOpen() && <CreateTaskDialog busy={taskBusy()} error={taskError()}
                  onCancel={() => createOpen.set(false)} onCreate={createTask} />}
                {taskError() && <Text role="alert" class="text-[11px] text-dev-error">{taskError()}</Text>}
                {props.session.linkedTasks.map((task) => {
                  const status = taskStateToLabel(task.status);
                  return (
                    <View ref={bindRowRef(`task:${task.taskId}`)}
                      class={`min-w-0 flex-row items-center gap-1.5 rounded border px-1 py-0.5 ${isRowCursor(`task:${task.taskId}`) ? "border-dev-cursor bg-[#172136]" : "border-transparent"}`}>
                      <Button class="min-w-0 flex-1 flex-row items-center gap-1.5 rounded px-1 py-0.5 hover:bg-[#22222a]"
                        accessibilityLabel={`Open linked task #${task.taskNumber}`} onPress={() => props.onOpenTask(task.taskId)}>
                        <Icon name={status === "Done" ? "checkCircle" : "circle"} size={13} color={taskStatusColors[status]} />
                        <Text class={rowText} style={status === "Done" ? { textDecorationLine: "line-through", color: "#828291" } : undefined}>{task.title}</Text>
                      </Button>
                      {editable() && <IconButton
                        label={`Unlink task #${task.taskNumber}`}
                        icon="close"
                        size={10}
                        disabled={taskBusy()}
                        onPress={() => void updateTasks((workspaceId, sessionId) =>
                          TaskHost.unlinkSession(nextCommandId("unlink-task"), workspaceId, sessionId, task.taskId))}
                      />}
                    </View>
                  );
                })}
              </View>
            }
          >
            {hasTasks() && (
              <View class="h-6 flex-row items-center gap-1">
                <View
                  ref={bindRowRef("section:tasks")}
                  role="button"
                  accessibilityLabel="Tasks"
                  accessibilityState={{ expanded: tasksOpen() }}
                  class={`${rowFocus} min-w-0 flex-1 h-6 flex-row items-center gap-1.5 rounded-md border px-1 ${isRowCursor("section:tasks") ? "border-dev-cursor bg-[#172136]" : "border-transparent"}`}
                  onPress={() => props.onToggleSection("tasks")}
                >
                  <Icon name={tasksOpen() ? "chevron" : "right"} size={10} color="#686876" />
                  <Text class="shrink line-clamp-1 text-[10.5px] font-medium tracking-[0.5px] text-[#6d6d7c]">
                    Tasks
                  </Text>
                  <Text class={`${mono} shrink-0 text-[#5e5e6c]`}>{props.session.linkedTasks.length}</Text>
                </View>
                {editable() && (
                  <>
                    <Button accessibilityLabel="Link Task" disabled={taskBusy()} onPress={openTaskLinker} class="rounded px-1.5 py-1 hover:bg-dev-card">
                      <View class="flex-row items-center gap-1"><Icon name="link" size={10} /><Text class="text-[10.5px] text-[#9393a0]">Link</Text></View>
                    </Button>
                    <Button accessibilityLabel="Create linked task" disabled={taskBusy()} onPress={openTaskCreator} class="rounded px-1.5 py-1 hover:bg-dev-card">
                      <Text class="text-[10.5px] text-[#9393a0]">+ New</Text>
                    </Button>
                  </>
                )}
              </View>
            )}
          </Collapsible>
        )}
      </Scroll>
    </View>
  );
}
