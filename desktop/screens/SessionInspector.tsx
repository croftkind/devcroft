import { Scroll, View, computed, effect, signal, type ScrollRef, type ViewRef } from "nsh";
import { Text, Input } from "./fontScale";
import { Button, Collapsible, MenuButton, TitleBar } from "nsh/base";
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
import { Icon, IconButton, Spinner, StatusDot, sidebarIconColor, sidebarTabClass, sidebarTabsClass } from "./workspaceUI";
import {
  getPaneCursor,
  isPaneFocused,
  registerPane,
  setPaneCursor,
} from "./navigation/paneRegistry";
import { PaneFocusRing } from "./navigation/PaneFocusRing";
import { setActivePane } from "./navigation/navigationStore";
import { hintRef, invalidateHintsOnScroll } from "./navigation/hintRegistry";

export type SessionInspectorSection = "repositories" | "threads" | "artifacts" | "prs";
export type SessionTool = "diff" | "editor" | "terminal";

const rowText = "min-w-0 flex-1 line-clamp-1 text-[12px] text-[#e6e6ee]";
const mono = "font-mono text-[10px]";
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
      <View class="flex-row items-center gap-1.5">
        <Icon name={props.detail === "HTML" ? "code" : "layers"} size={12} color={props.detail === "HTML" ? "#a890f8" : "#858591"} />
        <View class="min-w-0 flex-1 gap-0.5">
          <Text class="line-clamp-1 text-[12px] text-[#d4d4dc]">{props.artifact.title}</Text>
          <Text class="text-[10.5px] text-[#747483]">{props.detail === "HTML" ? "Interactive HTML" : props.detail}</Text>
        </View>
        <Text class={`${mono} shrink-0 text-[#666674]`}>v{props.artifact.latestRev}</Text>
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
          class="h-5 justify-center rounded px-1 hover:bg-[#1a1a22] focus-visible:border-[#729ce3]"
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
          class="h-5 justify-center rounded px-1 hover:bg-[#1a1a22] focus-visible:border-[#729ce3]"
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
          class="h-5 justify-center rounded px-1 hover:bg-[#1a1a22] focus-visible:border-[#729ce3]"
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
  const tab = signal<"threads" | "prs" | "artifacts" | "tasks">("threads");
  const tabs = [
    { id: "threads", label: "Threads", icon: "bubble", count: () => totalThreads() },
    { id: "prs", label: "Pull Requests", icon: "branch", count: () => props.session.pullRequests.length },
    { id: "artifacts", label: "Artifacts", icon: "layers", count: () => artifacts().length },
    { id: "tasks", label: "Linked Tasks", icon: "checkCircle", count: () => props.session.linkedTasks.length },
  ] as const;
  const artifacts = signal<ArtifactSummaryDto[]>([]);
  const artifactError = signal("");
  const checkoutBusy = signal(false);
  const checkoutError = signal("");
  const linkChoices = signal<TaskSummaryDto[] | null>(null);
  const createOpen = signal(false);
  const taskTitle = signal("");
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
    taskTitle.set("");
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

  const createTask = () => updateTasks(async (workspaceId, sessionId) => {
    const title = taskTitle().trim();
    if (!title) return;
    await TaskHost.create(nextCommandId("create-task"), workspaceId, title, [sessionId]);
    createOpen.set(false);
    taskTitle.set("");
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
    if (tab() === "threads") {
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
      list.push({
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
    }
    if (tab() === "artifacts" && artifacts().length > 0) {
      list.push({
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
    }
    if (tab() === "prs") {
      list.push({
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

  effect(() => {
    if (props.inactive) return;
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
      accessibilityLabel="Session inspector"
      class={`${props.inactive ? "hidden" : ""} max-w-full shrink-0 bg-[#101016] ${props.columnHeader ? "border-l border-[#26262a]" : ""} ${props.overlay ? "absolute bottom-0 right-0 top-0 z-10 shadow-2xl" : "relative min-h-0"}`}
      style={{ width: SESSION_INSPECTOR_WIDTH }}
      onFocusIn={() => setActivePane("inspector")}
    >
      <PaneFocusRing pane="inspector" />
      {props.columnHeader && !props.overlay ? (
        <TitleBar class="h-[52px] shrink-0 items-center justify-center gap-1 px-2.5">
          <View role="toolbar" accessibilityLabel="Session inspector tabs"
            class={`${sidebarTabsClass} min-w-0 flex-1 max-w-[220px]`}>
            {tabs.map(({ id, label, icon, count }) => (
              <Button accessibilityLabel={`${label} inspector tab`} selected={tab() === id} class={sidebarTabClass}
                onPress={() => {
                  tab.set(id);
                  setCursorByIndex(0);
                  scrollRef?.scrollTo({ y: 0 });
                  setActivePane("inspector");
                }}>
                <Icon name={icon} size={13} color={tab() === id ? "#d9d9e0" : sidebarIconColor} />
                <Text class={`text-[10px] ${tab() === id ? "text-[#d9d9e0]" : "text-[#858591]"}`}>{count()}</Text>
                {id === "threads" && tab() !== id && props.session.summary.pendingApprovalCount > 0 && (
                  <View class="absolute right-1 top-1 h-1 w-1 rounded-full bg-[#efbe4b]" />
                )}
              </Button>
            ))}
          </View>
        </TitleBar>
      ) : (
        <View class="h-[52px] shrink-0 flex-row items-center justify-center gap-1 px-2.5">
          <View role="toolbar" accessibilityLabel="Session inspector tabs"
            class={`${sidebarTabsClass} min-w-0 flex-1 max-w-[220px]`}>
            {tabs.map(({ id, label, icon, count }) => (
              <Button accessibilityLabel={`${label} inspector tab`} selected={tab() === id} class={sidebarTabClass}
                onPress={() => {
                  tab.set(id);
                  setCursorByIndex(0);
                  scrollRef?.scrollTo({ y: 0 });
                  setActivePane("inspector");
                }}>
                <Icon name={icon} size={13} color={tab() === id ? "#d9d9e0" : sidebarIconColor} />
                <Text class={`text-[10px] ${tab() === id ? "text-[#d9d9e0]" : "text-[#858591]"}`}>{count()}</Text>
                {id === "threads" && tab() !== id && props.session.summary.pendingApprovalCount > 0 && (
                  <View class="absolute right-1 top-1 h-1 w-1 rounded-full bg-[#efbe4b]" />
                )}
              </Button>
            ))}
          </View>
          {props.overlay && <IconButton label="Close inspector" icon="close" size={12} onPress={props.onClose} />}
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
        {tab() === "tasks" && (
          <View class="gap-1 px-2 py-1">
            <View class="flex-row items-center gap-1">
              <Text class="ml-1 text-[10.5px] font-medium uppercase tracking-[0.5px] text-[#777787]">Linked Tasks</Text>
              <Text class={`${mono} flex-1 text-[#686876]`}>{props.session.linkedTasks.length}</Text>
              {editable() && (
                <>
                  <Button accessibilityLabel="Link Task" disabled={taskBusy()} onPress={() => void loadTaskChoices()} class="rounded px-1.5 py-1 hover:bg-[#1a1a22]">
                    <View class="flex-row items-center gap-1"><Icon name="link" size={10} /><Text class="text-[10.5px] text-[#9393a0]">Link</Text></View>
                  </Button>
                  <Button accessibilityLabel="Create linked task" disabled={taskBusy()} onPress={() => createOpen.update((open) => !open)} class="rounded px-1.5 py-1 hover:bg-[#1a1a22]">
                    <Text class="text-[10.5px] text-[#9393a0]">+ New</Text>
                  </Button>
                </>
              )}
            </View>
            {linkChoices() !== null && (
              <View class="gap-1 rounded-md border border-[#282833] p-1">
                {(linkChoices() ?? []).filter((task) => !props.session.linkedTasks.some((entry) => entry.taskId === task.taskId)).map((task) => (
                  <Button disabled={taskBusy()} onPress={() => void linkTask(task.taskId)} class="rounded px-1 py-1 hover:bg-[#1a1a22]">
                    <Text class={rowText}>#{task.taskNumber} {task.title}</Text>
                  </Button>
                ))}
                {(linkChoices() ?? []).every((task) => props.session.linkedTasks.some((entry) => entry.taskId === task.taskId)) && (
                  <Text class="p-1 text-[11px] text-[#8a8a9a]">No other active tasks.</Text>
                )}
                <Button onPress={() => linkChoices.set(null)} class="rounded px-1 py-1 hover:bg-[#1a1a22]">
                  <Text class="text-[11px] text-[#a3a3b0]">Close</Text>
                </Button>
              </View>
            )}
            {createOpen() && (
              <View class="flex-row items-center gap-1">
                <Input
                  autoFocus
                  accessibilityLabel="New task title"
                  class="min-w-0 flex-1 rounded border border-[#303039] px-1.5 py-1 text-[11px] text-[#e6e6ee]"
                  value={taskTitle()}
                  onChange={({ value }) => taskTitle.set(value)}
                  onSubmit={() => void createTask()}
                />
                <Button disabled={taskBusy() || !taskTitle().trim()} onPress={() => void createTask()} class="rounded px-1.5 py-1 hover:bg-[#1a1a22]">
                  <Text class="text-[11px] text-[#a4baf0]">Create</Text>
                </Button>
              </View>
            )}
            {props.session.linkedTasks.map((task) => {
              const status = taskStateToLabel(task.status);
              return (
                <View class="min-w-0 flex-row items-center gap-1.5 rounded px-1 py-0.5">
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
            {!props.session.linkedTasks.length && <Text class="text-[11px] text-[#7a7a89]">No linked tasks.</Text>}
            {taskError() && <Text role="alert" class="text-[11px] text-[#f09a9e]">{taskError()}</Text>}
          </View>
        )}

        {tab() === "threads" && (
          <>
            <Collapsible
              open={threadsOpen()}
              class="border-b border-[#1e1e24] px-2 pb-2"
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
                  class={`${rowFocus} min-w-0 flex-1 h-6 flex-row items-center gap-1.5 rounded-md border px-1 ${isRowCursor("section:threads") ? "border-[#4f7ce0] bg-[#172136]" : "border-transparent"}`}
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
                    class="h-5 shrink-0 flex-row items-center gap-0.5 rounded px-1.5 hover:bg-[#1a1a22] focus-visible:border-[#729ce3]"
                  >
                    <Icon name="plus" size={10} color="#7e7e8e" />
                    <Text class="text-[10.5px] font-medium text-[#8a8a9a]">Child</Text>
                  </Button>
                )}
              </View>
            </Collapsible>
            <Collapsible
              open={reposOpen()}
              class="px-2 py-1"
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
                  {changedRepos().length === 0 && (
                    <Text class="px-1.5 py-1.5 text-[11px] text-[#8a8a9a]">
                      No repository changes.
                    </Text>
                  )}
                  {checkoutError() && <Text role="alert" class="text-[11px] text-[#f09a9e]">{checkoutError()}</Text>}
                </View>
              }
            >
              <View class="h-6 flex-row items-center gap-1">
                <View
                  ref={bindRowRef("section:repositories")}
                  role="button"
                  accessibilityLabel="Repositories"
                  accessibilityState={{ expanded: reposOpen() }}
                  class={`${rowFocus} min-w-0 flex-1 h-6 flex-row items-center gap-1.5 rounded-md border px-1 ${isRowCursor("section:repositories") ? "border-[#4f7ce0] bg-[#172136]" : "border-transparent"}`}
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
                    class="h-5 flex-row items-center gap-1 rounded px-1.5 hover:bg-[#1a1a22]"
                    items={availableRepos().map((repo) => ({ id: repo.workspaceRepoId, label: repo.repoName }))}
                    onSelect={({ id }) => void checkout(id)}
                  >
                    <Icon name="plus" size={10} />
                    <Text class="text-[11px] text-[#9494a0]">{checkoutBusy() ? "Checking out…" : "Check out"}</Text>
                  </MenuButton>
                )}
              </View>
            </Collapsible>
          </>
        )}

        {tab() === "artifacts" && (
          <Collapsible
            open={artifactsOpen()}
            class="px-2 py-1"
            content={
              <View class="gap-0.5 pt-1">
                {!artifacts().length && !artifactError() && <Text class="px-1.5 text-[11px] text-[#a3a3ad]">No artifacts in this session.</Text>}
                {artifactError() && <Text role="alert" class="text-[11px] text-[#f09a9e]">{artifactError()}</Text>}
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
              class={`${rowFocus} h-6 flex-row items-center gap-1.5 rounded-md border px-1 ${isRowCursor("section:artifacts") ? "border-[#4f7ce0] bg-[#172136]" : "border-transparent"}`}
              onPress={() => props.onToggleSection("artifacts")}
            >
              {!artifactsOpen() && <Icon name="right" size={10} color="#686876" />}
              <Text class="min-w-0 flex-1 line-clamp-1 text-[10.5px] font-semibold uppercase tracking-[0.5px] text-[#6d6d7c]">
                Artifacts
              </Text>
              <Text class={`${mono} shrink-0 text-[#5e5e6c]`}>{artifacts().length}</Text>
            </View>
          </Collapsible>
        )}

        {tab() === "prs" && (
          <SessionPullRequests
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
        )}
      </Scroll>
    </View>
  );
}
