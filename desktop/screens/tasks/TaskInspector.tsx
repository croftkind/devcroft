import { isPaneFocused, registerPane } from "../navigation/paneRegistry";
import { setActivePane } from "../navigation/navigationStore";
import { PaneFocusRing } from "../navigation/PaneFocusRing";
import { Scroll, View, computed, effect, signal, token, type ScrollRef, type ViewRef } from "nsh";
import { MenuButton, Button } from "../../ui";
import { TaskHost } from "devcroft/native";
import { Text } from "../fontScale";
import { formatRelativeTime } from "../hostUtils";
import { Icon, IconButton, StatusDot, toolbarButtonClass, inspectorBodyClass, type RightPaneSlot } from "../workspaceUI";
import { mutedClass, TaskSection, cardClass, labelClass, rowMeta, unlinkClass } from "./taskPresentation";
import type { TaskController } from "./taskController";

export function createTaskInspector(controller: TaskController) {
  const {
    artifacts, current, pullRequests, props, run, displayedTaskId, inspectorOpen, inspectorDocked,
    editable,
  } = controller;

  const unlinkedArtifacts = () => artifacts().filter((artifact) => !current()!.artifacts.some((link) => link.artifactId === artifact.artifactId));
  const unlinkedPrs = () => pullRequests().filter((pr) => !current()!.pullRequests.some((link) => link.pullRequestId === pr.pullRequestId));
  const unlinkedSessions = () => props.workspace.sessions
    .filter((session) => session.cleanupPhase === "active" && !current()!.sessions.some(({ sessionId }) => sessionId === session.sessionId));

  const LinkSessions = (propsLink: { full?: boolean }) => (
    <View class="flex-row items-center gap-1">
      <MenuButton accessibilityLabel="Link session to task" class={toolbarButtonClass} disabled={!unlinkedSessions().length}
        items={unlinkedSessions().map(({ sessionId, title }) => ({ id: sessionId, label: title }))}
        onSelect={({ id }) => void run((ws, taskId) => TaskHost.linkSession({
          workspaceId: ws,
          sessionId: id,
          taskId,
        }))}>
        <Text class={mutedClass}>{propsLink.full ? "Session" : "Link"}</Text>
      </MenuButton>
      {!propsLink.full && <Button embedded accessibilityLabel="New linked session" class={toolbarButtonClass} onPress={() => props.onNewSession(current()!)}>
        <Text class={mutedClass}>+ New</Text>
      </Button>}
    </View>
  );
  const LinkPullRequests = (propsLink: { full?: boolean }) => (
    <MenuButton accessibilityLabel="Link pull request" class={toolbarButtonClass} disabled={!unlinkedPrs().length}
      items={unlinkedPrs().map((pr) => ({ id: pr.pullRequestId, label: `${pr.repoName} #${pr.prNumber} ${pr.title}` }))}
      onSelect={({ id }) => void run((ws, taskId) => TaskHost.linkPullRequest({
        workspaceId: ws,
        taskId,
        pullRequestId: id,
      }))}>
      <Text class={mutedClass}>{propsLink.full ? "Pull request" : "+ Link"}</Text>
    </MenuButton>
  );
  const LinkArtifacts = (propsLink: { full?: boolean }) => (
    <MenuButton accessibilityLabel="Link artifact" class={toolbarButtonClass} disabled={!unlinkedArtifacts().length}
      items={unlinkedArtifacts().map((artifact) => ({ id: artifact.artifactId, label: artifact.title }))}
      onSelect={({ id }) => void run((ws, taskId) => TaskHost.linkArtifact({
        workspaceId: ws,
        taskId,
        artifactId: id,
      }))}>
      <Text class={mutedClass}>{propsLink.full ? "Artifact" : "+ Link"}</Text>
    </MenuButton>
  );

  let taskInspectorRef: ViewRef | undefined;
  let taskInspectorScroll: ScrollRef | undefined;
  let taskInspectorScrollY = 0;
  const taskInspectorCursor = signal<string>("");
  const taskInspectorRowRefs = new Map<string, ViewRef>();
  const taskInspectorItems = computed(() => {
    const task = current();
    if (!task) return [] as { key: string; activate: () => void }[];
    return [
      ...task.sessions.map((session) => ({
        key: `session:${session.sessionId}`,
        activate: () => props.onOpenSession(session.sessionId),
      })),
      ...task.pullRequests.map((pr) => ({
        key: `pr:${pr.pullRequestId}`,
        activate: () => props.onOpenPullRequest(pr.pullRequestId),
      })),
      ...task.artifacts.map((artifact) => ({
        key: `artifact:${artifact.artifactId}`,
        activate: () => props.onOpenArtifact(artifact.artifactId, artifact.latestRev),
      })),
    ];
  });
  const effectiveTaskInspectorCursor = computed(() => {
    const items = taskInspectorItems();
    const cur = taskInspectorCursor();
    if (cur && items.some((item) => item.key === cur)) return cur;
    return items[0]?.key ?? "";
  });

  effect(() => {
    if (!displayedTaskId() || !inspectorOpen()) return;
    return registerPane({
      id: "inspector",
      isVisible: () => !!displayedTaskId() && inspectorOpen(),
      focusTarget: () => taskInspectorRef,
      move: (delta) => {
        const items = taskInspectorItems();
        if (!items.length) {
          taskInspectorScrollY = Math.max(0, taskInspectorScrollY + delta * 72);
          taskInspectorScroll?.scrollTo({ y: taskInspectorScrollY, animated: false });
          return;
        }
        const idx = Math.max(0, items.findIndex((item) => item.key === effectiveTaskInspectorCursor()));
        const next = items[Math.max(0, Math.min(items.length - 1, idx + delta))];
        if (next) {
          taskInspectorCursor.set(next.key);
          taskInspectorRowRefs.get(next.key)?.reveal({ vertical: "nearest", animated: false });
        }
      },
      halfPage: (dir) => {
        taskInspectorScrollY = Math.max(0, taskInspectorScrollY + dir * 220);
        taskInspectorScroll?.scrollTo({ y: taskInspectorScrollY, animated: false });
      },
      top: () => {
        const first = taskInspectorItems()[0];
        if (first) taskInspectorCursor.set(first.key);
        taskInspectorScrollY = 0;
        taskInspectorScroll?.scrollTo({ y: 0, animated: false });
      },
      bottom: () => {
        const items = taskInspectorItems();
        const last = items[items.length - 1];
        if (last) taskInspectorCursor.set(last.key);
        taskInspectorScroll?.scrollToEnd({ animated: false });
      },
      activate: () => {
        taskInspectorItems().find((item) => item.key === effectiveTaskInspectorCursor())?.activate();
      },
    });
  });

  const rightPaneSlot: RightPaneSlot = {
    available: () => !!displayedTaskId(),
    label: () => "Task inspector",
    header: () => <Text class="text-(length:--text-ui) font-semibold text-dev-foreground">Task</Text>,
    render: () => () => {
      const task = () => current()!;
      if (!current()) return null;
      return (
        <View
          ref={(node) => { taskInspectorRef = node; }}
          focusable
          onFocusIn={() => setActivePane("inspector")}
          class="relative min-h-0 flex-1"
        >
          <PaneFocusRing pane="inspector" />
          {!inspectorDocked() && (
            <View class="shrink-0 flex-row justify-end px-2 py-1">
              <IconButton label="Close task inspector" icon="close" onPress={() => props.onInspectorOpen(false)} />
            </View>
          )}
          <Scroll ref={(node) => { taskInspectorScroll = node; }} onScroll={({ offset }) => { taskInspectorScrollY = offset.y; }} class="min-h-0 flex-1" contentClass={inspectorBodyClass} scrollbar={false}>
            <TaskSection title="Sessions" count={task().sessions.length} action={editable() ? <LinkSessions /> : undefined}>
              {task().sessions.map((session) => {
                const info = props.workspace.sessions.find((entry) => entry.sessionId === session.sessionId);
                const approvals = session.pendingApprovalCount;
                const attention = approvals > 0 || session.blockerCount > 0;
                const state = approvals ? `${approvals} approval${approvals === 1 ? "" : "s"}` : session.blockerCount ? "Blocked"
                  : session.runningThreadCount ? "Running" : session.cleanupPhase === "archived" ? "Archived" : "";
                const count = info?.checkoutReadyCount;
                const repos = count ? `${count} repo${count === 1 ? "" : "s"}` : info ? "read-only" : "";
                const meta = [state, repos, formatRelativeTime(info?.updatedAtMs ?? 0)].filter(Boolean).join(" · ");
                const rowKey = `session:${session.sessionId}`;
                const rowCursor = () => isPaneFocused("inspector") && effectiveTaskInspectorCursor() === rowKey;
                return (
                  <View
                    ref={(node) => { if (node) taskInspectorRowRefs.set(rowKey, node); else taskInspectorRowRefs.delete(rowKey); }}
                    class={`${cardClass} border pr-2 ${rowCursor() ? "border-dev-cursor bg-dev-link/10" : "border-transparent"}`}
                  >
                    <Button accessibilityLabel={`Open session ${session.title}`} embedded class="min-w-0 flex-1 flex-row items-center gap-2 px-2 py-1" onPress={() => props.onOpenSession(session.sessionId)}>
                      <StatusDot color={attention ? token("dev-caution") : state === "Running" ? token("dev-link") : token("dev-muted")} />
                      <View class="min-w-0 flex-1 gap-0.5">
                        <Text class={`${labelClass} line-clamp-1`}>{session.title}</Text>
                        <Text class={rowMeta} style={attention ? { color: token("dev-caution") } : undefined}>{meta || "Idle"}</Text>
                      </View>
                    </Button>
                    {editable() && <IconButton label={`Unlink session ${session.title}`} icon="close" iconSize={12} class={unlinkClass}
                      onPress={() => void run((ws, taskId) => TaskHost.unlinkSession({
                        workspaceId: ws,
                        sessionId: session.sessionId,
                        taskId,
                      }))} />}
                  </View>
                );
              })}
            </TaskSection>
            <TaskSection title="Pull Requests" count={task().pullRequests.length} action={editable() ? <LinkPullRequests /> : undefined}>
              {task().pullRequests.map((pr) => {
                const info = pullRequests().find((entry) => entry.pullRequestId === pr.pullRequestId);
                const state = info?.isDraft ? "Draft" : pr.state.charAt(0).toUpperCase() + pr.state.slice(1).toLowerCase();
                const rowKey = `pr:${pr.pullRequestId}`;
                const rowCursor = () => isPaneFocused("inspector") && effectiveTaskInspectorCursor() === rowKey;
                return (
                  <View
                    ref={(node) => { if (node) taskInspectorRowRefs.set(rowKey, node); else taskInspectorRowRefs.delete(rowKey); }}
                    class={`${cardClass} border pr-2 ${rowCursor() ? "border-dev-cursor bg-dev-link/10" : "border-transparent"}`}
                  >
                    <Button accessibilityLabel={`Open PR #${pr.prNumber}`} embedded class="min-w-0 flex-1 flex-row items-center gap-2 px-2 py-1" onPress={() => props.onOpenPullRequest(pr.pullRequestId)}>
                      <Icon name="branch" size={13} color={state === "Open" ? token("dev-positive") : token("dev-muted")} />
                      <View class="min-w-0 flex-1">
                        <Text class={`${labelClass} line-clamp-1`}>#{pr.prNumber} {pr.title}</Text>
                        <View class="flex-row items-center gap-1">
                          <Text class={`${rowMeta} min-w-0 flex-1`}>{pr.repoName} · {state}</Text>
                          {!!info?.unresolvedThreads && <><Icon name="bubble" size={10} /><Text class={rowMeta}>{info.unresolvedThreads}</Text></>}
                        </View>
                      </View>
                    </Button>
                    {editable() && <IconButton label={`Unlink PR #${pr.prNumber}`} icon="close" iconSize={12} class={unlinkClass}
                      onPress={() => void run((ws, taskId) => TaskHost.unlinkPullRequest({
                        workspaceId: ws,
                        taskId,
                        pullRequestId: pr.pullRequestId,
                      }))} />}
                  </View>
                );
              })}
            </TaskSection>
            <TaskSection title="Artifacts" count={task().artifacts.length} action={editable() ? <LinkArtifacts /> : undefined}>
              {task().artifacts.map((artifact) => {
                const rowKey = `artifact:${artifact.artifactId}`;
                const rowCursor = () => isPaneFocused("inspector") && effectiveTaskInspectorCursor() === rowKey;
                return (
                <View
                  ref={(node) => { if (node) taskInspectorRowRefs.set(rowKey, node); else taskInspectorRowRefs.delete(rowKey); }}
                  class={`${cardClass} border pr-2 ${rowCursor() ? "border-dev-cursor bg-dev-link/10" : "border-transparent"}`}
                >
                  <Button accessibilityLabel={artifact.title} embedded class="min-w-0 flex-1 flex-row items-center gap-2 px-2 py-1" onPress={() => props.onOpenArtifact(artifact.artifactId, artifact.latestRev)}>
                    <Icon name={artifact.mimeType.includes("html") ? "code" : "layers"} size={13} color={token("dev-muted")} />
                    <Text class={`${labelClass} min-w-0 flex-1 line-clamp-1`}>{artifact.title}</Text>
                    <Text class={rowMeta}>v{artifact.latestRev}</Text>
                  </Button>
                  {editable() && <IconButton label={`Unlink artifact ${artifact.title}`} icon="close" iconSize={12} class={unlinkClass}
                    onPress={() => void run((ws, taskId) => TaskHost.unlinkArtifact({
                      workspaceId: ws,
                      taskId,
                      artifactId: artifact.artifactId,
                      relation: artifact.relation,
                    }))} />}
                </View>
                );
              })}
            </TaskSection>
          </Scroll>
        </View>
      );
    },
  };

  return {
    LinkSessions, LinkPullRequests, LinkArtifacts, rightPaneSlot,
  };
}
