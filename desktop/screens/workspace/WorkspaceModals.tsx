import { batch, untracked } from "nsh";
import { AddPullRequestDialog } from "../AddPullRequestDialog";
import { CreateChildThreadDialog } from "../CreateChildThreadDialog";
import { CreateWorkspaceDialog } from "../CreateWorkspaceDialog";
import { StartReviewDialog } from "../StartReviewDialog";
import { ConversationCleanupDialog } from "../ConversationCleanupDialog";
import { CommandPalette } from "../navigation/CommandPalette";
import { KeybindingsHelpModal } from "../navigation/KeybindingsHelpModal";
import { navigationPreset } from "../navigation/navigationStore";
import { CodeSearchDialog } from "../CodeSearchDialog";
import { ProviderLoginDialog } from "../ProviderLoginDialog";
import type { WorkspaceController } from "./workspaceController";
import type { createWorkspaceActions } from "./workspaceActions";

export function createWorkspaceModals(controller: WorkspaceController, { actionRegistry }: ReturnType<typeof createWorkspaceActions>) {
  const {
    providerLogin, headerDialog, paletteGroups, workspacePage, activeWorkspace, paletteProfiles,
    paletteRepos, paletteInitialQuery, openWikiEntry, openTask, openGeneralChat, openPullRequest,
    closeHeaderDialog, settingsSection, navigate, codeSearchMode, isSessionSelected, activeSession, page,
    editorSession, openEditorFile, createWorkspaceOpen, profiles, workspaces, dataDir, connection,
    activateWorkspaceState, addPrWorkspace, prTarget, settingsTarget, createChildDialog, activeProfile,
    activeSnapshot, currentSelectionForConversation, modelSelections, defaultSessionSelection,
    activeRepos, openTaskSession, activeSessionThreadId, tool, toolInitialRepoId, loadSession,
    refreshWorkspace, startReviewDialog, cleanupDialog, removeDeletedEntry,
  } = controller;

  const WorkspaceModals = () => (
    <>
      <ProviderLoginDialog target={providerLogin()} onClose={() => providerLogin.set(null)} />
      {() => headerDialog() === "switcher" && (
        <CommandPalette
          groups={paletteGroups()}
          registry={actionRegistry}
          preset={navigationPreset()}
          workspaceId={workspacePage() ? activeWorkspace()?.summary.workspaceId : undefined}
          profiles={paletteProfiles()}
          repoNameById={paletteRepos()}
          initialQuery={paletteInitialQuery()}
          onOpenWiki={openWikiEntry}
          onOpenTask={openTask}
          onOpenGeneralChat={openGeneralChat}
          onOpenPullRequest={(wsId, prId) => { void openPullRequest(wsId, prId); }}
          onClose={() => closeHeaderDialog("switcher")}
        />
      )}
      {() => headerDialog() === "keybindingsHelp" && (
        <KeybindingsHelpModal
          registry={actionRegistry}
          onOpenSettings={() => {
            closeHeaderDialog("keybindingsHelp");
            batch(() => {
              settingsSection.set("Keybindings");
              navigate("settings");
            });
          }}
          onClose={() => closeHeaderDialog("keybindingsHelp")}
        />
      )}

      {() => {
        const mode = codeSearchMode();
        if (!mode) return null;
        return untracked(() => {
          const ws = activeWorkspace();
          if (!ws) return null;
          const session = isSessionSelected() ? activeSession() : page() === "editor" ? editorSession() : null;
          const repos = session
            ? session.repos
                .filter((r) => r.checkoutPhase === "ready")
                .map((r) => ({ workspaceRepoId: r.workspaceRepoId, repoName: r.repoName }))
            : ws.repos
                .filter((r) => !r.removedAtMs)
                .map((r) => ({ workspaceRepoId: r.workspaceRepoId, repoName: r.repoName }));
          return (
            <CodeSearchDialog
              mode={mode}
              workspaceId={ws.summary.workspaceId}
              sessionId={session?.summary.sessionId ?? ""}
              repos={repos}
              onClose={() => codeSearchMode.set(null)}
              onOpenFile={(repoId, relPath) => openEditorFile(session ?? null, repoId, relPath)}
            />
          );
        });
      }}

      {() => createWorkspaceOpen() && (
        <CreateWorkspaceDialog
          profiles={profiles()}
          workspaces={workspaces()}
          dataDir={dataDir()?.activeDir ?? connection()?.dataDir ?? ""}
          onClose={() => createWorkspaceOpen.set(false)}
          onOpenProfiles={() => batch(() => { settingsSection.set("Profiles & Providers"); navigate("settings"); })}
          onCreated={(ws) => {
            createWorkspaceOpen.set(false);
            activateWorkspaceState(ws);
          }}
        />
      )}

      {() => {
        const ws = addPrWorkspace();
        if (!ws) return null;
        return (
          <AddPullRequestDialog
            workspace={ws}
            onClose={() => addPrWorkspace.set(null)}
            onAdded={(pr) => {
              batch(() => {
                addPrWorkspace.set(null);
                if (ws.summary.workspaceId !== activeWorkspace()?.summary.workspaceId) return;
                prTarget.set({ pullRequestId: pr.pullRequestId, nonce: ++controller.prTargetNonce });
                page.set("pull-requests");
              });
            }}
            onConfigureRules={() => {
              batch(() => {
                addPrWorkspace.set(null);
                settingsSection.set("PR Watch Rules");
                navigate("workspace-settings");
                if (ws.summary.workspaceId !== activeWorkspace()?.summary.workspaceId) settingsTarget.set(ws);
              });
            }}
          />
        );
      }}

      {() => {
        const dialog = createChildDialog();
        if (!dialog) return null;
        return untracked(() => {
          const ws = activeWorkspace();
          const session = dialog.session ?? activeSession();
          if (!ws || !session) return null;
          const profile = activeProfile();
          const main = activeSnapshot();
          const initialSelection = main?.summary.conversationId === session.mainConversationId
            ? currentSelectionForConversation(main)
            : modelSelections()[session.mainConversationId] ?? defaultSessionSelection(ws);
          return (
            <CreateChildThreadDialog
              initialTitle={dialog.title}
              initialPrompt={dialog.prompt}
              workspaceRepos={activeRepos()}
              workspaceId={ws.summary.workspaceId}
              session={session}
              profile={profile}
              preferAlternateProviderId={dialog.preferAlternateProviderId}
              initialSelection={initialSelection}
              onClose={() => createChildDialog.set(null)}
              onCreated={(createdSnap) => {
                const wsId = ws.summary.workspaceId;
                const sessionId = session.summary.sessionId;
                batch(() => {
                  createChildDialog.set(null);
                  if (page() === "tasks") openTaskSession(sessionId, createdSnap.summary.conversationId);
                  activeSessionThreadId.set(createdSnap.summary.conversationId);
                  activeSnapshot.set(createdSnap);
                  tool.set(undefined);
                  toolInitialRepoId.set(undefined);
                });
                void loadSession(wsId, sessionId, createdSnap.summary.conversationId);
                void refreshWorkspace(wsId);
              }}
            />
          );
        });
      }}

      {() => {
        const dialog = startReviewDialog();
        if (!dialog) return null;
        return untracked(() => {
          const ws = activeWorkspace();
          const session = activeSession();
          if (!ws || !session) return null;
          const profile = activeProfile();
          const main = activeSnapshot();
          const initialSelection = main?.summary.conversationId === session.mainConversationId
            ? currentSelectionForConversation(main)
            : modelSelections()[session.mainConversationId] ?? defaultSessionSelection(ws);
          return (
            <StartReviewDialog
              workspaceId={ws.summary.workspaceId}
              session={session}
              profile={profile}
              initialTargetRepos={dialog.targetRepos}
              initialSelection={initialSelection}
              onClose={() => startReviewDialog.set(null)}
              onStarted={(result) => {
                const wsId = ws.summary.workspaceId;
                const sessionId = session.summary.sessionId;
                const reviewConv = result.conversation;
                batch(() => {
                  startReviewDialog.set(null);
                  tool.set(undefined);
                  toolInitialRepoId.set(undefined);
                  if (reviewConv) {
                    activeSessionThreadId.set(reviewConv.summary.conversationId);
                    activeSnapshot.set(reviewConv);
                  }
                });
                void loadSession(wsId, sessionId, reviewConv?.summary.conversationId);
                void refreshWorkspace(wsId);
              }}
            />
          );
        });
      }}

      {() => {
        const target = cleanupDialog();
        return target && <ConversationCleanupDialog
          workspaceId={target.workspaceId}
          target={target}
          onClose={() => cleanupDialog.set(null)}
          onCompleted={() => {
            cleanupDialog.set(null);
            if (target.workspaceId !== controller.activeWorkspaceIdRef) return;
            if (target.mode === "archive") {
              void loadSession(target.workspaceId, target.id);
              void refreshWorkspace(target.workspaceId);
            } else {
              removeDeletedEntry(target.workspaceId, target.id);
            }
          }}
        />;
      }}
    </>
  );

  return {
    WorkspaceModals,
  };
}
