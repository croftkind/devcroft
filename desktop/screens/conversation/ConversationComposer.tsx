import { PopupRow, ToolbarButton, Button as ActionButton, Button, Popover, Tooltip } from "../../ui";
import { Scroll, View, token, windowSize } from "nsh";
import { Text, Input } from "../fontScale";
import { UserMediaStrip } from "../UserMediaStrip";
import { ArtifactAttachmentChips } from "../ArtifactAttachmentChips";
import { parseMessageAnchors } from "../artifactAnchors";
import { ComposerStatus } from "../ComposerStatus";
import { formatCompactTokens, formatDurationCompact } from "../providerUsage";
import { WorkspaceModelPicker } from "../WorkspaceModelPicker";
import { formatEffortLabel } from "../workspaceModels";
import {
  Icon,
  StatusDot,
  materialStyle,
} from "../workspaceUI";
import type { ConversationController } from "./conversationController";

export function createConversationComposer(controller: ConversationController) {
  const { Autocomplete } = controller.autocomplete;
  const {
    chatColumnClass, props, scrolledAway, showLiveResponse, jumpToLatest, attachError, queuedRequests,
    activeAttempt, editQueuedRequest, background, stopLabel, backgroundOwner, now, canCompact,
    showEmptyState, composerPlaceholder, composerFocused, pasteFiles, submit,
    insertMenuOpen, isGeneralChat, insertComposerToken, attachFiles, approvalMenuOpen,
    currentApprovalOption, approvalScopeLabel, activeApprovalOptions, resolvedExecutionOptions,
    isNetworkLockedOn, isSwitchingProvider, isPrReview, composerContext, modelPickerOpen, sendDisabled,
  } = controller;

  // Keep notices, queued work and autocomplete in normal flow. When present
  // they also need a clear background and their own keyboard reveal area.
  const ConversationComposer = () => (
    <>
      <View class={`${chatColumnClass()} shrink-0 gap-2 pt-2 ${props.sidePane ? "pb-2.5" : "pb-4"}`}
        style={{ marginTop: -controller.composerInset() }}
        onLayout={({ bounds }) => {
          if (bounds.size.height > 0) controller.footerHeight.set(Math.ceil(bounds.size.height));
        }}>
        {scrolledAway() && (showLiveResponse() || (props.snapshot?.pendingRequests?.length ?? 0) > 0) && (
          <View class="items-center">
            <ToolbarButton grouped={props.sidePane}
              accessibilityLabel={(props.snapshot?.pendingRequests?.length ?? 0) > 0 ? "Jump to pending approval" : "Jump to latest activity"}
              onPress={jumpToLatest}>
              <Icon
                name="chevron"
                size={12}
                color={(props.snapshot?.pendingRequests?.length ?? 0) > 0 ? token("dev-caution") : token("dev-link")}
              />
              <Text
                class={`text-xs font-medium ${
                  (props.snapshot?.pendingRequests?.length ?? 0) > 0 ? "text-dev-caution" : "text-dev-link"
                }`}
              >
                {(props.snapshot?.pendingRequests?.length ?? 0) > 0 ? "Approval needed" : "Jump to live output"}
              </Text>
            </ToolbarButton>
          </View>
        )}
        {props.actionError || attachError() ? (
          <Text role="alert" class="text-xs text-dev-error">{props.actionError || attachError()}</Text>
        ) : null}
        {controller.edits.uncertain() && (
          <Button accessibilityLabel="Check queued message" onPress={() => void controller.edits.check()}>
            <Text>Check whether the queued message was cancelled</Text>
          </Button>
        )}
        {controller.edits.recoverable() && (
          <View class="flex-row items-center gap-2">
            <Text class="text-xs text-dev-muted">{controller.edits.occupied()
              ? "Send or clear your draft to restore the queued message." : "Queued message saved for editing."}</Text>
            <Button accessibilityLabel="Restore queued message" disabled={controller.edits.occupied()}
              onPress={controller.edits.restore}><Text>Restore</Text></Button>
          </View>
        )}
        {queuedRequests().length > 0 && (
          <View
            testID="queued-messages-tray"
            accessibilityLabel={`Queued messages (${queuedRequests().length})`}
            class={`gap-1.5 rounded-(--radius-popup) corner-squircle px-3 py-2 ${props.sidePane ? "bg-dev-row" : ""}`}
            style={props.sidePane ? undefined : materialStyle("popup")}
          >
            <View class="flex-row items-center justify-between gap-2">
              <View class="flex-row items-center gap-1.5">
                <Icon name="clock" size={11.5} color={token("dev-link")} />
                <Text class="text-xs font-medium text-dev-link">
                  Queued ({queuedRequests().length})
                </Text>
              </View>
              <Text class="text-xs text-dev-link">Runs next when the current turn finishes</Text>
            </View>
            <View class="gap-1">
              {queuedRequests().map((req, idx) => {
                const anchors = parseMessageAnchors(req.anchorsJson);
                const metaParts = [
                  req.model?.trim(),
                  req.effort?.trim() ? formatEffortLabel(req.effort.trim()) : "",
                  anchors.length > 0 ? `${anchors.length} ${anchors.length === 1 ? "attachment" : "attachments"}` : "",
                ].filter(Boolean);
                return (
                  <View
                    testID={`queued-request-${req.requestId}`}
                    class="flex-row items-center gap-2 rounded-lg border border-dev-link/35 bg-dev-link/10 px-2.5 py-1.5"
                  >
                    <Text class="shrink-0 font-mono text-(length:--text-meta) text-dev-link">{idx + 1}.</Text>
                    <View class="min-w-0 flex-1 gap-0.5">
                      <Text class="line-clamp-2 text-(length:--text-ui) leading-[17px] text-dev-body">
                        {req.prompt}
                      </Text>
                      {metaParts.length > 0 && (
                        <Text class="font-mono text-(length:--text-meta) text-dev-link">{metaParts.join(" · ")}</Text>
                      )}
                    </View>
                    {idx === 0 && activeAttempt() && activeAttempt()?.status !== "cancelling" && (
                      <Button embedded
                        accessibilityLabel="Interrupt active run and send now"
                        tooltip="Stop current run and send this now"
                        disabled={props.actionBusy}
                        onPress={() => {
                          const attempt = activeAttempt();
                          if (attempt) props.onCancelAttempt(attempt.attemptId);
                        }}
                        class="h-6 shrink-0 items-center justify-center rounded-md border border-dev-link/35 bg-dev-link/10 px-2 hover:bg-dev-link/16 disabled:opacity-45"
                      >
                        <Text class="text-(length:--text-meta) font-medium text-dev-link">Send now</Text>
                      </Button>
                    )}
                    {props.onCancelQueuedWork && (
                      <>
                        <Button embedded
                          accessibilityLabel="Edit queued message"
                          tooltip="Move back to composer"
                          disabled={props.actionBusy || controller.edits.pending()}
                          onPress={() => editQueuedRequest(req)}
                          class="h-6 w-6 shrink-0 items-center justify-center rounded-md hover:bg-dev-link/16 disabled:opacity-45"
                        >
                          <Icon name="edit" size={11.5} color={token("dev-link")} />
                        </Button>
                        <Button embedded
                          accessibilityLabel="Remove queued message"
                          tooltip="Remove from queue"
                          disabled={props.actionBusy}
                          onPress={() => props.onCancelQueuedWork?.(req.requestId)}
                          class="h-6 w-6 shrink-0 items-center justify-center rounded-md hover:bg-dev-negative/16 disabled:opacity-45"
                        >
                          <Icon name="close" size={11.5} color={token("dev-negative")} />
                        </Button>
                      </>
                    )}
                  </View>
                );
              })}
            </View>
          </View>
        )}
        {background() && (
          <View class="gap-1 rounded-lg border border-dev-link/35 bg-dev-link/10 px-3 py-2">
            <View class="flex-row flex-wrap items-center justify-between gap-2">
              <Text class="text-xs font-medium text-dev-link">Background work</Text>
              <Button embedded
                accessibilityLabel={stopLabel()}
                disabled={props.actionBusy || !backgroundOwner() || backgroundOwner()?.status === "cancelling"}
                onPress={() => {
                  const owner = backgroundOwner();
                  if (owner) props.onStopBackgroundWork(owner.attemptId);
                }}
                class="rounded-md bg-dev-negative/10 px-2 py-1 hover:bg-dev-negative/20 disabled:opacity-45"
              >
                <Text class="text-xs text-dev-negative">{stopLabel()}</Text>
              </Button>
            </View>
            <Scroll class="max-h-[112px]" contentClass="gap-1">
              {(props.snapshot?.backgroundTasks ?? []).map((task) => (
                <View class="min-w-0 flex-row items-center gap-2">
                  <Text class="min-w-0 flex-1 line-clamp-1 text-xs text-dev-body">
                    {task.title || task.taskId}{task.detail ? ` · ${task.detail}` : ""}
                  </Text>
                  <Text class="font-mono text-(length:--text-meta) text-dev-link">
                    {formatDurationCompact(now() - task.startedAtMs) || "0s"}
                  </Text>
                </View>
              ))}
            </Scroll>
          </View>
        )}
        {props.warmCompaction && canCompact() && !activeAttempt() && !background()
          && !queuedRequests().length && !props.snapshot?.pendingRequests.length && (
          <View class="flex-row flex-wrap items-center gap-2 px-2">
            <Text class="text-xs text-muted-foreground">
              {`${props.warmCompaction.milestone} · ~${formatCompactTokens(props.warmCompaction.tokens)} tokens in context`}
            </Text>
            <ActionButton size="xs" variant="ghost" accessibilityLabel="Compact while cache is warm" onPress={props.onCompact}>
              <Text class="text-xs text-dev-link">Compact while cache is warm</Text>
            </ActionButton>
          </View>
        )}
        {props.coldWake && (
          <View testID="cold-wake" class="gap-2 rounded-lg border border-border bg-muted px-3 py-2">
            <Text class="text-xs text-muted-foreground">
              {`Cache likely expired · ~${Math.round(props.coldWake.tokens / 1000)}k tokens in context. ${props.coldWake.automatic
                ? "Sending will start fresh with a handoff." : "Resuming may re-bill the full context."}`}
            </Text>
            <View class="flex-row flex-wrap gap-2">
              <ActionButton size="xs" variant="primary" accessibilityLabel="Continue Fresh with Handoff" onPress={props.onRollover}>
                <Text class="text-xs text-primary-foreground">Continue Fresh with Handoff</Text>
              </ActionButton>
              <ActionButton size="xs" variant="ghost" accessibilityLabel="Resume Full Context" onPress={props.onResumeFullContext}>
                <Text class="text-xs text-foreground">Resume Full Context</Text>
              </ActionButton>
            </View>
          </View>
        )}
        {!showEmptyState() && props.composerActions}
        <Autocomplete embedded={props.sidePane} />
        <View
          testID="conversation-composer"
          onFileDrop={({ uris }) => { void controller.dropFiles(uris); }}
          class={`gap-0.5 px-3.5 pb-2 pt-2.5 ${props.sidePane
            ? "rounded-(--radius-popup) corner-squircle border border-dev-divider bg-dev-row"
            : "rounded-(--radius-dialog) corner-squircle"}`}
          style={props.sidePane ? { borderCurve: "continuous" } : materialStyle("composer")}
        >
          <UserMediaStrip anchors={props.draftAnchors} workspaceId={props.workspaceId}
            conversationId={props.snapshot?.summary.conversationId ?? ""} onRemove={props.onRemoveArtifactAnchor} />
          {props.draftAnchors.length > 0 && (
            <ArtifactAttachmentChips
              anchors={props.draftAnchors}
              onOpen={props.onOpenArtifactAnchor}
              onRemove={props.onRemoveArtifactAnchor}
            />
          )}
          <Input
            ref={(node) => { controller.input = node; }}
            autoFocus={Boolean(props.composerFocusRequest)}
            class="min-h-8 max-h-[200px] text-sm leading-[20px] text-dev-foreground placeholder:text-dev-placeholder"
            accessibilityLabel="Message"
            placeholder={composerPlaceholder()}
            value={props.draft}
            onFocus={() => composerFocused.set(true)}
            onBlur={() => composerFocused.set(false)}
            onChange={(event) => controller.edits.changeText(event.value)}
            pasteMaxSize={12 * 1024 * 1024}
            onPaste={({ files, uris, tooLarge }) => { void pasteFiles(files, uris, tooLarge.length > 0); }}
            onSubmit={(event) => controller.autocomplete.visible() ? controller.autocomplete.accept() : submit(event.text)}
            multiline
            submitBehavior="submit"
          />
          <View class="flex-row flex-wrap items-center gap-x-2 gap-y-1.5">
            <View class="min-w-0 max-w-full flex-row items-center gap-1">
              <Popover
                open={insertMenuOpen()}
                onOpenChange={({ open: next }) => insertMenuOpen.set(next)}
                placement="top"
                align="start"
                offset={8}
                popupWidth={Math.min(248, windowSize().width - 24)}

                trigger={
                  <Button iconOnly embedded
                    accessibilityLabel="Add context or attachment"
                    selected={insertMenuOpen()}
                    class="h-6 w-6 shrink-0 items-center justify-center rounded-lg border border-transparent hover:bg-dev-row-hover selected:border-dev-outline selected:bg-dev-glass-selected focus-visible:border-dev-focus"
                  >
                    <Icon name="plus" size={14} color={insertMenuOpen() ? token("dev-foreground") : token("dev-muted")} />
                  </Button>
                }
              >
                <View class="gap-0.5">
                  {!isGeneralChat() && (
                    <PopupRow
                      accessibilityLabel="Workspace File"
                      onPress={() => {
                        insertMenuOpen.set(false);
                        insertComposerToken("@");
                      }}
                      class="min-h-9"
                    >
                      <Icon name="fileCode" size={14} color={token("dev-muted")} />
                      <Text class="flex-1 text-(length:--text-ui) text-dev-body">Workspace File</Text>
                      <Text class="font-mono text-(length:--text-meta) text-dev-caption">@</Text>
                      <Icon name="right" size={11} color={token("dev-caption")} />
                    </PopupRow>
                  )}
                  {props.onAddDraftAnchor && (
                    <PopupRow
                      accessibilityLabel="Upload files or images"
                      onPress={() => {
                        insertMenuOpen.set(false);
                        void attachFiles();
                      }}
                      class="min-h-9"
                    >
                      <Icon name="clip" size={14} color={token("dev-muted")} />
                      <Text class="flex-1 text-(length:--text-ui) text-dev-body">Upload files or images</Text>
                    </PopupRow>
                  )}
                  {props.onAddDraftAnchor && (
                    <PopupRow accessibilityLabel="Capture screenshot" class="min-h-9"
                      onPress={() => { insertMenuOpen.set(false); void controller.captureScreenshot(); }}>
                      <Icon name="eye" size={14} color={token("dev-muted")} />
                      <Text class="flex-1 text-(length:--text-ui) text-dev-body">Capture screenshot</Text>
                    </PopupRow>
                  )}
                  <PopupRow
                    accessibilityLabel="Wiki Page"
                    onPress={() => {
                      insertMenuOpen.set(false);
                      insertComposerToken("[[");
                    }}
                    class="min-h-9"
                  >
                    <Icon name="book" size={14} color={token("dev-muted")} />
                    <Text class="flex-1 text-(length:--text-ui) text-dev-body">Wiki Page</Text>
                    <Text class="font-mono text-(length:--text-meta) text-dev-caption">[[</Text>
                    <Icon name="right" size={11} color={token("dev-caption")} />
                  </PopupRow>
                  {!isGeneralChat() && (
                    <PopupRow
                      accessibilityLabel="Artifact"
                      onPress={() => {
                        insertMenuOpen.set(false);
                        insertComposerToken("$");
                      }}
                      class="min-h-9"
                    >
                      <Icon name="layers" size={14} color={token("dev-muted")} />
                      <Text class="flex-1 text-(length:--text-ui) text-dev-body">Artifact</Text>
                      <Text class="font-mono text-(length:--text-meta) text-dev-caption">$</Text>
                      <Icon name="right" size={11} color={token("dev-caption")} />
                    </PopupRow>
                  )}
                </View>
              </Popover>

              {props.onExecutionOptionsChange && (
                <Popover
                  open={approvalMenuOpen()}
                  onOpenChange={({ open: next }) => approvalMenuOpen.set(next)}
                  placement="top"
                  align="start"
                  offset={8}
                  flush
                  popupWidth={Math.min(304, windowSize().width - 24)}
                  trigger={
                    <Button embedded
                      accessibilityLabel="Turn approval policy"
                      tooltip={props.toolPane ? (
                        <Tooltip><Text class="text-xs text-foreground">{currentApprovalOption().label}</Text></Tooltip>
                      ) : undefined}
                      selected={approvalMenuOpen()}
                      class="h-6 shrink-0 flex-row items-center gap-1.5 rounded-lg bg-transparent px-2 hover:bg-dev-glass-hover active:bg-dev-glass-pressed selected:bg-dev-glass-selected focus-visible:outline-2 focus-visible:outline-ring"
                    >
                      <Icon name={currentApprovalOption().icon} size={14} color={currentApprovalOption().iconColor} />
                      {!props.toolPane && (
                        <>
                          <Text class="text-xs font-medium text-dev-foreground">
                            {currentApprovalOption().label}
                          </Text>
                          <Icon name={approvalMenuOpen() ? "chevronUp" : "chevron"} size={11} color={token("dev-caption")} />
                        </>
                      )}
                    </Button>
                  }
                >
                  <View>
                    <View class="flex-row items-center justify-between gap-2 border-b border-dev-divider px-3.5 py-2.5">
                      <Text class="text-xs font-medium text-dev-body">Approval Mode</Text>
                      <Text class="font-mono text-(length:--text-meta) text-dev-subtle">{approvalScopeLabel()}</Text>
                    </View>
                    <View class="gap-1 p-1.5">
                      {activeApprovalOptions().map((opt) => {
                        const selected = opt.value === resolvedExecutionOptions().approvalPolicy;
                        return (
                          <Button embedded
                            accessibilityLabel={opt.label}
                            selected={selected}
                            onPress={() => {
                              approvalMenuOpen.set(false);
                              props.onExecutionOptionsChange?.({
                                ...resolvedExecutionOptions(),
                                approvalPolicy: opt.value,
                              });
                            }}
                            class="flex-row items-start gap-2.5 rounded-lg border border-transparent px-2.5 py-2 hover:bg-dev-glass-hover selected:border-dev-outline selected:bg-dev-glass-selected focus-visible:border-dev-focus"
                          >
                            <View class="pt-0.5">
                              <Icon name={opt.icon} size={14} color={opt.iconColor} />
                            </View>
                            <View class="min-w-0 flex-1 gap-0.5">
                              <Text class={`text-(length:--text-ui) font-medium ${selected ? "text-dev-foreground" : "text-dev-body"}`}>
                                {opt.label}
                              </Text>
                              <Text class="text-xs leading-[15px] text-dev-caption">
                                {opt.description}
                              </Text>
                            </View>
                            {selected && (
                              <View class="pt-0.5">
                                <Icon name="check" size={12} color={token("dev-positive")} />
                              </View>
                            )}
                          </Button>
                        );
                      })}
                    </View>
                    {!isNetworkLockedOn() && (
                      <View class="flex-row items-center justify-between gap-2 border-t border-dev-divider px-3.5 py-2">
                        <Text class="text-xs text-dev-muted">Network access</Text>
                        <Button embedded
                          accessibilityLabel="Toggle turn network access"
                          selected={resolvedExecutionOptions().networkAccess}
                          onPress={() =>
                            props.onExecutionOptionsChange?.({
                              ...resolvedExecutionOptions(),
                              networkAccess: !resolvedExecutionOptions().networkAccess,
                            })}
                          class={`h-6 flex-row items-center gap-1.5 rounded-md border px-2 ${
                            resolvedExecutionOptions().networkAccess
                              ? "border-dev-positive/35 bg-dev-positive/10 hover:bg-dev-positive/16"
                              : "border-dev-caution/35 bg-dev-caution/10 hover:bg-dev-caution/16"
                          }`}
                        >
                          <StatusDot color={resolvedExecutionOptions().networkAccess ? token("dev-positive") : token("dev-caution")} />
                          <Text
                            class={`font-mono text-(length:--text-meta) font-medium ${
                              resolvedExecutionOptions().networkAccess ? "text-dev-positive" : "text-dev-caution"
                            }`}
                          >
                            {resolvedExecutionOptions().networkAccess ? "On" : "Off"}
                          </Text>
                        </Button>
                      </View>
                    )}
                  </View>
                </Popover>
              )}
            </View>

            <View class="ml-auto min-w-0 max-w-full flex-row items-center gap-1.5">
              {isSwitchingProvider() && (
                <View class="shrink-0 rounded-md border border-dev-caution/35 bg-dev-caution/10 px-1.5 py-0.5">
                  <Text class="text-(length:--text-meta) text-dev-caution">Handoff</Text>
                </View>
              )}
              <ComposerStatus
                ringOnly={!!props.toolPane || isPrReview()}
                context={composerContext()}
                onCompact={canCompact() ? props.onCompact : undefined}
              />
              {!!composerContext()?.capacityTokens && <View class="h-3.5 w-px shrink-0 bg-dev-divider" />}
              <WorkspaceModelPicker
                openState={modelPickerOpen}
                instances={props.instances}
                compact={props.sidePane}
                variant="composer"
                align="end"
                value={props.selection}
                onChange={props.onSelectionChange}
              />
              <Button embedded
                accessibilityLabel="Send message"
                tooltip={activeAttempt() ? "Queue follow-up message" : "Send message"}
                disabled={sendDisabled()}
                class="h-6 w-6 shrink-0 items-center justify-center rounded-full border border-transparent bg-dev-foreground hover:bg-dev-action-hover focus-visible:border-dev-focus disabled:border-dev-outline disabled:bg-dev-selected"
                onPress={() => submit(props.draft)}
              >
                <Icon name={activeAttempt() ? "clock" : "send"} size={13} color={sendDisabled() ? token("dev-caption") : token("dev-on-primary")} />
              </Button>
            </View>
          </View>
        </View>
      </View>
    </>
  );

  return {
    ConversationComposer,
  };
}
