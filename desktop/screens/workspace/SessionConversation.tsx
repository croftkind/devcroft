import { ChildBrief } from "../ChildBrief";
import { View, batch } from "nsh";
import { Text, Input } from "../fontScale";
import { Choice, MenuButton, Button } from "../../ui";
import { ContentHost, type ConversationSnapshotDto, type SessionDto } from "devcroft/native";
import { duplicateAnchor, maxArtifactAnchors } from "../artifactAnchors";
import type { ChildDraft } from "../sessionStore";
import { WorkspaceConversation } from "../WorkspaceConversation";
import { Icon, toolbarButtonClass } from "../workspaceUI";
import { type WorkspaceController, draftComposerId } from "./workspaceController";

export function createSessionConversation(controller: WorkspaceController) {
  const {
    sessionDraft, actionBusy, branchChoices, continuation, taskChoices, taskChoiceError, activeProfile,
    unreadAttempt, onResultSeen, inboxFocus, loadEarlierTimeline, openChatFile, openWikiEntry,
    openArtifact, tool, chatStartRequest, stackedHeader, floatingChatToolbarHeight, collapsedChatTitle,
    currentSelectionForConversation, draftModelSelection, executionOptionsByConv, newSessionOptions,
    workspaceArtifacts, activeWorkspace, profiles, actionError, providerLogin, draftAnchors, drafts,
    openPullRequest, stream, sendMessage, sendFirstSessionMessage, activeConversationId, warmCompaction,
    canRollover, coldWake, resumeFullContext, rolloverContext, modelSelections, convActions,
    retrySessionCheckouts, selectSessionConversation, returnToArtifactConversation, openCheckpointDiff,
    startReviewDialog, addressReview, createChildDialog, renameTarget, renameBusy, renameValue,
    submitRename, renameError, openRenameSession, openTask, sessionColumns, sessionSurfaceOpen,
  } = controller;

  const DraftChildHeader = (props: { child: ChildDraft }) => {
    const { session, returnConversationId, title, targetRepos } = props.child;
    return (
      <View accessibilityLabel="New child thread draft" class="flex-row flex-wrap items-center gap-2 border-b border-dev-divider px-4 py-2">
        <Icon name="chip" size={13} />
        <Text class="text-xs font-medium text-dev-secondary">New child in</Text>
        <Text class="max-w-48 line-clamp-1 text-xs font-semibold text-dev-foreground">{session.summary.title}</Text>
        <Input accessibilityLabel="Child thread title" placeholder="Child thread title" value={title()}
          readonly={actionBusy()} onChange={({ value }) => title.set(value)}
          class="h-8 min-w-40 flex-1 rounded-md border border-dev-field-outline bg-dev-field px-2 text-xs text-dev-foreground focus:border-dev-focus" />
        <MenuButton accessibilityLabel="Child write locks" class={toolbarButtonClass} disabled={actionBusy()}
          items={controller.activeRepos().map(({ repoName }) => ({
            id: repoName, label: repoName, checked: targetRepos().includes(repoName),
          }))}
          onSelect={({ id }) => targetRepos.update((repos) =>
            repos.includes(id) ? repos.filter((name) => name !== id) : [...repos, id])}>
          <Icon name="lock" size={11} />
          <Text class="text-xs text-dev-secondary">{targetRepos().length ? `Write locks (${targetRepos().length})` : "Locks on demand"}</Text>
          <Icon name="chevron" size={10} />
        </MenuButton>
        <ChildBrief workspaceId={activeWorkspace()?.summary.workspaceId ?? ""} sessionId={session.summary.sessionId}
          selected={props.child.brief} disabled={actionBusy()} />
        <Button embedded class={toolbarButtonClass} accessibilityLabel="Cancel child draft" disabled={actionBusy()}
          onPress={() => controller.openTaskSession(session.summary.sessionId, returnConversationId)}>
          <Text class="text-xs text-dev-secondary">Cancel</Text>
        </Button>
      </View>
    );
  };

  const DraftTaskPicker = () => (
    <View class="flex-row flex-wrap items-center gap-1.5 border-b border-dev-divider px-4 py-2">
      {(sessionDraft()?.tasks ?? []).map((task) => (
        <Button embedded
          accessibilityLabel={`Remove task #${task.taskNumber}`}
          disabled={actionBusy()}
          class={toolbarButtonClass}
          onPress={() => batch(() => {
            if (sessionDraft()?.tasks[0]?.taskId === task.taskId) {
              branchChoices.set([]);
              continuation.set(undefined);
            }
            sessionDraft.update((draft) => draft && ({
              ...draft, tasks: draft.tasks.filter((entry) => entry.taskId !== task.taskId),
              startTaskId: draft.startTaskId === task.taskId ? undefined : draft.startTaskId,
            }));
          })}
        >
          <Text class="text-xs text-dev-link">#{task.taskNumber} {task.title}</Text>
          <Icon name="close" size={9} />
        </Button>
      ))}
      <MenuButton
        accessibilityLabel="Attach Task"
        class={toolbarButtonClass}
        disabled={actionBusy() || taskChoices().every((task) => sessionDraft()?.tasks.some((entry) => entry.taskId === task.taskId))}
        items={taskChoices().filter((task) => !sessionDraft()?.tasks.some((entry) => entry.taskId === task.taskId))
          .map((task) => ({ id: task.taskId, label: `#${task.taskNumber} ${task.title}` }))}
        onSelect={({ id }) => {
          const task = taskChoices().find((entry) => entry.taskId === id);
          if (task) sessionDraft.update((draft) => draft && ({ ...draft, tasks: [...draft.tasks, task] }));
        }}
      >
        <Icon name="plus" size={10} />
        <Text class="text-xs text-dev-secondary">Attach task</Text>
      </MenuButton>
      {branchChoices().length > 0 && (
        <Choice label="Continue existing branch" disabled={actionBusy()}
          value={continuation() ? String(branchChoices().indexOf(continuation()!)) : "fresh"}
          items={[{ id: "fresh", label: "New branch" }, ...branchChoices().map((choice, index) => ({ id: String(index), label: choice.label }))]}
          onChange={id => continuation.set(id === "fresh" ? undefined : branchChoices()[Number(id)])}>
          <Icon name="branch" size={10} />
          <Text class="text-xs text-dev-secondary">{continuation()?.label ?? "New branch · Continue existing branch…"}</Text>
        </Choice>
      )}
      {taskChoiceError() && <Text role="alert" class="text-xs text-dev-error">{taskChoiceError()}</Text>}
    </View>
  );

  const ConversationSurface = (props: {
    inactive?: boolean;
    workspaceId: string;
    snapshot?: ConversationSnapshotDto;
    session: SessionDto | null;
    sidePane?: boolean;
    inSessionTool?: boolean;
    focusRingInColumn?: boolean;
  }) => {
    const convId = () => props.snapshot?.summary.conversationId ?? draftComposerId;
    const childDraft = () => !props.snapshot ? sessionDraft()?.child : undefined;
    const profileInstances = () => activeProfile()?.providerInstances ?? [];
    const showTimelineTitle = () => !!props.session && !!props.snapshot && !props.sidePane;
    return (
      <WorkspaceConversation
        inactive={props.inactive}
        unreadAttemptId={unreadAttempt(convId())}
        onResultSeen={(attemptId) => onResultSeen(convId(), attemptId)}
        snapshot={props.snapshot}
        draftKind={childDraft() ? "session_child" : undefined}
        composerFocusRequest={!props.snapshot ? sessionDraft()?.focus : undefined}
        inboxFocus={inboxFocus()?.item.conversationId === convId() ? inboxFocus() : undefined}
        workspaceId={props.workspaceId}
        onLoadEarlier={() => props.snapshot ? loadEarlierTimeline(props.workspaceId, convId()) : Promise.resolve()}
        onOpenFile={(path) => openChatFile(props.session, path)}
        onOpenWiki={openWikiEntry}
        onOpenArtifactRevision={(id, rev) => openArtifact(props.workspaceId, id, rev, undefined, convId())}
        sidePane={props.sidePane}
        toolPane={props.inSessionTool ? tool() : undefined}
        focusRingInColumn={props.focusRingInColumn}
        startRequested={showTimelineTitle() && chatStartRequest() === convId()}
        onStartHandled={() => chatStartRequest.set(null)}
        timelineHeader={showTimelineTitle()
          ? <SessionTitle session={props.session!} />
          : undefined}
        toolbarInset={showTimelineTitle() && !stackedHeader() ? floatingChatToolbarHeight() : 0}
        onTimelineHeaderHiddenChange={showTimelineTitle()
          ? (hidden) => collapsedChatTitle.set(hidden ? convId() : null)
          : undefined}
        instances={profileInstances()}
        selection={props.snapshot ? currentSelectionForConversation(props.snapshot) : draftModelSelection()}
        executionOptions={executionOptionsByConv()[convId()] ?? (convId() === draftComposerId ? newSessionOptions(draftModelSelection(), childDraft()) : undefined)}
        onExecutionOptionsChange={(next) =>
          executionOptionsByConv.update((current) => ({ ...current, [convId()]: next }))}
        artifacts={workspaceArtifacts()?.entries ?? []}
        onLoadMentionFiles={async (query = "") => {
          const ws = activeWorkspace();
          if (!ws) return { files: [], truncated: false };
          const session = props.session ?? childDraft()?.session;
          const sessionId = session?.summary.sessionId ?? "";
          const checkedOut = new Set(session?.repos.filter((repo) => repo.checkoutPhase === "ready").map((repo) => repo.workspaceRepoId));
          const trimmedQuery = query.trim();
          const activeRepos = ws.repos.filter((r) => !r.removedAtMs);
          const perRepo = await Promise.all(
            activeRepos.map(async (repo) => {
              let repoQuery = trimmedQuery;
              if (trimmedQuery) {
                const repoPrefixHead = `${repo.repoName.toLowerCase()}/`;
                if (trimmedQuery.toLowerCase() === repo.repoName.toLowerCase()) {
                  repoQuery = "";
                } else if (trimmedQuery.toLowerCase().startsWith(repoPrefixHead)) {
                  repoQuery = trimmedQuery.slice(repoPrefixHead.length);
                }
              }
              try {
                const res = await ContentHost.listFiles({
                  workspaceId: ws.summary.workspaceId,
                  scope: checkedOut.has(repo.workspaceRepoId) ? "session_repo" : "workspace_root",
                  sessionId: checkedOut.has(repo.workspaceRepoId) ? sessionId : "",
                  workspaceRepoId: repo.workspaceRepoId,
                  relPrefix: "",
                  maxEntries: 5000,
                  query: repoQuery,
                }
                );
                const files: string[] = [];
                for (const entry of res.entries) {
                  if (!entry.isDir) {
                    files.push(`${repo.repoName}/${entry.relPath}`);
                  }
                }
                return { files, truncated: res.truncated };
              } catch {
                // Ignore repo listing errors during autocomplete.
                return { files: [] as string[], truncated: false };
              }
            }),
          );
          const results: string[] = [];
          let anyTruncated = false;
          for (const part of perRepo) {
            if (part.truncated) anyTruncated = true;
            for (const file of part.files) results.push(file);
          }
          return { files: results, truncated: anyTruncated };
        }}
        onOpenProviderLogin={() => {
          const ws = activeWorkspace();
          const snap = props.snapshot;
          if (!ws) return;
          const sel = snap ? currentSelectionForConversation(snap) : draftModelSelection();
          const profile = profiles().find((item) => item.profileId === ws.summary.profileId);
          const instance = profile?.providerInstances.find((item) => item.providerInstanceId === sel.providerInstanceId);
          if (!profile || !instance || instance.provider === "scripted") {
            actionError.set("Select a provider that supports sign-in on this workspace’s profile.");
            return;
          }
          batch(() => {
            actionError.set("");
            providerLogin.set({ profileId: profile.profileId, instance });
          });
        }}
        onRestoreDraft={(text, anchors) => {
          const id = convId();
          drafts.update(all => ({ ...all, [id]: text }));
          draftAnchors.update(all => ({ ...all, [id]: anchors }));
        }}
        onAddDraftAnchor={childDraft() ? undefined : (anchor) => {
          const cid = convId();
          if (!cid) return;
          draftAnchors.update((prev) => {
            const list = prev[cid] ?? [];
            if (list.length >= maxArtifactAnchors) return prev;
            if (duplicateAnchor(list, anchor)) {
              return prev;
            }
            return { ...prev, [cid]: [...list, anchor] };
          });
        }}
        onClearDraft={() => {
          const cid = convId();
          if (!cid) return;
          draftAnchors.update((prev) => ({ ...prev, [cid]: [] }));
        }}
        draftIdentity={props.snapshot ? convId() : String(sessionDraft()?.focus)}
        draft={drafts()[convId()] ?? ""}
        draftAnchors={draftAnchors()[convId()] ?? []}
        onOpenArtifactAnchor={(anchor) => {
          if (anchor.kind === "artifact") {
            openArtifact(props.workspaceId, anchor.artifact_id, anchor.rev, anchor, convId());
          } else if (anchor.kind === "pr_diff") {
            void openPullRequest(props.workspaceId, anchor.pull_request_id);
          }
        }}
        onOpenArtifact={(artifact) => openArtifact(props.workspaceId, artifact.artifactId, artifact.rev, undefined, convId())}
        onRemoveArtifactAnchor={(anchor) => draftAnchors.update((all) => ({
          ...all,
          [convId()]: (all[convId()] ?? []).filter((item) => item !== anchor),
        }))}
        liveSteps={stream.stepsFor(convId())}
        actionBusy={actionBusy()}
        actionError={actionError()}
        sessionRepos={props.session?.repos}
        childConversations={props.session?.childConversations}
        reviewConversations={props.session?.reviewConversations}
        onDraft={(value) => drafts.update((prev) => ({ ...prev, [convId()]: value }))}
        onSubmit={(text) => props.snapshot ? void sendMessage(text) : void sendFirstSessionMessage(text)}
        warmCompaction={props.snapshot && convId() === activeConversationId() ? warmCompaction() : undefined}
        coldWake={props.snapshot && canRollover() && convId() === activeConversationId()
          ? coldWake(currentSelectionForConversation(props.snapshot).providerInstanceId) : undefined}
        onResumeFullContext={resumeFullContext}
        onRollover={canRollover() ? () => void rolloverContext() : undefined}
        onCompact={() => void sendMessage("/compact")}
        onSelectionChange={(sel) => modelSelections.update((prev) => ({ ...prev, [convId()]: sel }))}
        onStopBackgroundWork={(owner) => void convActions.stopBackgroundWork(owner)}
        onCancelAttempt={(attId) => void convActions.cancelAttempt(attId)}
        onCancelQueuedWork={(reqId, priorAttempts) => convActions.cancelQueuedWork(reqId, priorAttempts)}
        onRetryRequest={(reqId) => void convActions.retryRequest(reqId)}
        onResolveUncertain={(attId, res) => void convActions.resolveUncertain(attId, res)}
        onAnswerRequest={(reqId, dec, ans) => void convActions.answerRequest(reqId, dec, ans)}
        onRetryCheckouts={props.session ? () => void retrySessionCheckouts() : undefined}
        onBackToMain={
          props.session && props.snapshot?.summary.kind !== "session_main"
            ? () => selectSessionConversation(props.session!.mainConversationId, props.inSessionTool)
            : undefined
        }
        onOpenThread={props.session ? (targetId) => selectSessionConversation(targetId, props.inSessionTool) : undefined}
        onOpenCheckpointDiff={props.session ? (attemptId, repoName) => {
          if (props.sidePane && !props.inSessionTool) returnToArtifactConversation(true);
          openCheckpointDiff(attemptId, repoName);
        } : undefined}
        onStartReview={
          props.session
            ? (targetRepos) => startReviewDialog.set({ targetRepos })
            : undefined
        }
        onAddressReview={props.session ? (req) => void addressReview(req) : undefined}
        onNewChildWithOtherProvider={
          props.session && profileInstances().length > 1
            ? () =>
                createChildDialog.set({
                  preferAlternateProviderId: props.snapshot?.summary.providerInstanceId || undefined,
                })
            : undefined
        }
      />
    );
  };

  const SessionTitle = (props: { session: SessionDto }) => (
    <View class="group min-w-0 gap-1.5 pb-2 pt-4">
      {renameTarget()?.sessionId === props.session.summary.sessionId ? (
        <>
          <Input accessibilityLabel="Edit session title" autoFocus readonly={renameBusy()}
            value={renameValue()} onChange={({ value }) => renameValue.set(value)}
            submitBehavior="submit" onSubmit={() => void submitRename()}
            onBlur={() => { if (renameTarget()) void submitRename(); }}
            class="h-9 rounded-md border border-dev-focus bg-dev-field px-1.5 text-(length:--text-page) font-semibold text-dev-foreground" />
          {!!renameError() && <Text role="alert" class="text-xs text-dev-error">{renameError()}</Text>}
        </>
      ) : (
        <Button embedded
          accessibilityLabel={`Rename session ${props.session.summary.title}`}
          disabled={props.session.summary.cleanupPhase !== "active"}
          class="flex-row items-center gap-2 self-start rounded-lg focus-visible:bg-dev-row-hover"
          onPress={() => openRenameSession(props.session.summary)}
        >
          <Text class="min-w-0 shrink text-(length:--text-page) font-semibold text-dev-foreground">{props.session.summary.title}</Text>
          <View class="shrink-0 opacity-0 group-hover:opacity-100 group-focus-within:opacity-100"><Icon name="edit" size={13} /></View>
        </Button>
      )}
      <View class="flex-row flex-wrap items-center gap-2">
        {props.session.linkedTasks.map((task) => (
          <Button embedded accessibilityLabel={`Open session task #${task.taskNumber}`} class="h-5 justify-center rounded border border-dev-outline bg-dev-panel px-1" onPress={() => openTask(task.taskId)}>
            <Text class="font-mono text-(length:--text-meta) text-dev-body">#{task.taskNumber}</Text>
          </Button>
        ))}
        {!props.session.repos.length && <Text class="font-mono text-(length:--text-meta) text-dev-muted">read-only</Text>}
        {!!props.session.repos[0]?.branchName && (
          <View class="min-w-0 shrink flex-row items-center gap-1">
            <Icon name="branch" size={11} /><Text class="line-clamp-1 font-mono text-(length:--text-meta) text-dev-muted">{props.session.repos[0].branchName}</Text>
          </View>
        )}
      </View>
      {sessionColumns() && !sessionSurfaceOpen() && <View class="mt-1.5 h-px bg-dev-divider" />}
    </View>
  );

  return {
    ConversationSurface, DraftTaskPicker, DraftChildHeader,
  };
}
