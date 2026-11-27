import { Scroll, Text, View, computed, effect, signal, type InputRef, type ScrollRef } from "nsh";
import { Button, Input, TextView } from "nsh/base";
import type {
  AttemptDto,
  ConversationSnapshotDto,
  ProviderInstanceDto,
  RepoDriftDisclosureDto,
  RuntimeRequestDto,
  TaskRepoDto,
  TimelineItemDto,
  WorkRequestDto,
  WorkspaceChatDriftResultDto,
} from "devcroft-next/native";
import { formatRelativeTime, shortSha } from "./hostUtils";
import { WorkspaceModelPicker } from "./WorkspaceModelPicker";
import { providerMeta, type ThreadModelSelection } from "./workspaceModels";
import { Icon, StatusDot } from "./workspaceUI";

function RuntimeRequestCard(props: {
  request: RuntimeRequestDto;
  busy: boolean;
  onAnswer: (requestId: string, decision: string, answerJson: string) => void;
}) {
  const answerText = signal("");
  const isQuestion = () => props.request.kind === "question";

  return (
    <View
      accessibilityLabel={`Pending ${props.request.kind}: ${props.request.title}`}
      class="gap-2.5 rounded-xl border border-[#775218] bg-[#241b0e] p-3.5"
    >
      <View class="flex-row items-center gap-2">
        <Icon name="alert" size={14} color="#f6b64b" />
        <Text class="flex-1 text-[12px] font-semibold text-[#f8d084]">
          {isQuestion() ? "Question from Agent" : "Permission Request"}
        </Text>
        <Text class="font-mono text-[10px] text-[#c7a163]">{props.request.runtimeRequestId.slice(0, 10)}</Text>
      </View>
      <Text class="text-[13px] font-semibold text-[#f5f2ec]">{props.request.title}</Text>
      {props.request.detail ? (
        <Text class="text-[12px] leading-[18px] text-[#d8cfc2]">{props.request.detail}</Text>
      ) : null}

      {isQuestion() ? (
        <View class="gap-2">
          {props.request.options.length > 0 && (
            <View class="flex-row flex-wrap gap-1.5">
              {props.request.options.map((opt) => (
                <Button
                  accessibilityLabel={`Answer: ${opt}`}
                  disabled={props.busy}
                  onPress={() => props.onAnswer(props.request.runtimeRequestId, "answer", JSON.stringify(opt))}
                  class="h-7 items-center justify-center rounded-md border border-[#6e5225] bg-[#332613] px-2.5 hover:bg-[#423219] disabled:opacity-45"
                >
                  <Text class="text-[11.5px] font-medium text-[#f6deb0]">{opt}</Text>
                </Button>
              ))}
            </View>
          )}
          <View class="flex-row items-center gap-2">
            <Input
              accessibilityLabel="Question answer"
              value={answerText()}
              onChange={({ value }) => answerText.set(value)}
              placeholder="Type your response..."
              submitBehavior="submit"
              onSubmit={({ text }) => {
                if (text.trim()) {
                  props.onAnswer(props.request.runtimeRequestId, "answer", JSON.stringify(text.trim()));
                }
              }}
              class="h-8 min-w-0 flex-1 rounded-lg border border-[#5c441e] bg-[#16110a] px-2.5 text-[12px] text-[#f5f2ec] placeholder:text-[#8f7b5d]"
            />
            <Button
              accessibilityLabel="Submit answer"
              disabled={props.busy || !answerText().trim()}
              onPress={() => props.onAnswer(props.request.runtimeRequestId, "answer", JSON.stringify(answerText().trim()))}
              class="h-8 items-center justify-center rounded-lg bg-[#eaa02a] px-3 hover:bg-[#f5af41] disabled:opacity-45"
            >
              <Text class="text-[11.5px] font-semibold text-[#181107]">Answer</Text>
            </Button>
          </View>
        </View>
      ) : (
        <View class="flex-row flex-wrap items-center gap-2">
          <Button
            accessibilityLabel="Allow request"
            disabled={props.busy}
            onPress={() => props.onAnswer(props.request.runtimeRequestId, "allow", "{}")}
            class="h-7 items-center justify-center rounded-md bg-[#eaa02a] px-3 hover:bg-[#f5af41] disabled:opacity-45"
          >
            <Text class="text-[11.5px] font-semibold text-[#181107]">Allow</Text>
          </Button>
          <Button
            accessibilityLabel="Allow for session"
            disabled={props.busy}
            onPress={() => props.onAnswer(props.request.runtimeRequestId, "allow_session", "{}")}
            class="h-7 items-center justify-center rounded-md border border-[#6e5225] bg-[#332613] px-2.5 hover:bg-[#423219] disabled:opacity-45"
          >
            <Text class="text-[11.5px] font-medium text-[#f6deb0]">Allow Session</Text>
          </Button>
          <Button
            accessibilityLabel="Deny request"
            disabled={props.busy}
            onPress={() => props.onAnswer(props.request.runtimeRequestId, "deny", "{}")}
            class="h-7 items-center justify-center rounded-md border border-[#5f3134] bg-[#2a1517] px-2.5 hover:bg-[#3a1c1f] disabled:opacity-45"
          >
            <Text class="text-[11.5px] font-medium text-[#f2a8ac]">Deny</Text>
          </Button>
        </View>
      )}
    </View>
  );
}

function TimelineEntry(props: {
  item: TimelineItemDto;
  compact: boolean;
  attempt?: AttemptDto;
  request?: WorkRequestDto;
  providerName?: string;
  onRetry?: (requestId: string) => void;
}) {
  const isUser = props.item.role === "user";
  const isSystem = props.item.role === "system";
  const status = props.attempt?.status;
  const canRetry =
    !!props.request &&
    !!props.onRetry &&
    ["failed", "interrupted", "cancelled"].includes(props.request.status);

  return (
    <View class={`gap-2 border-b border-[#242428] last:border-transparent ${props.compact ? "py-2.5" : "py-4"}`}>
      <View class="flex-row items-center gap-2">
        <View
          class={`h-6 w-6 shrink-0 items-center justify-center border ${
            isUser
              ? "rounded-full border-[#3c3c45] bg-[#1b1b21]"
              : isSystem
                ? "rounded-[7px] border-[#303d5c] bg-[#161e30]"
                : "rounded-[7px] border-[#683e2e] bg-[#36231c]"
          }`}
        >
          {isUser ? (
            <Text class="text-[10px] font-bold text-[#dedee5]">You</Text>
          ) : isSystem ? (
            <Icon name="chip" size={12} color="#8ab4fb" />
          ) : (
            <Icon name="spark" size={13} color="#da875f" />
          )}
        </View>
        <View class="min-w-0 flex-1 flex-row flex-wrap items-center gap-x-2 gap-y-0.5">
          <Text class="text-[13.5px] font-semibold text-[#ebebef]">
            {isUser ? "You" : isSystem ? "System" : props.providerName || "Devcroft"}
          </Text>
          <Text class="text-[11.5px] text-[#858591]">
            {formatRelativeTime(props.item.createdAtMs)}
            {props.item.kind && props.item.kind !== "message" ? ` · ${props.item.kind}` : ""}
          </Text>
        </View>
        {props.request?.model ? (
          <Text class="shrink-0 rounded-md border border-[#27272c] bg-[#151518] px-1.5 py-0.5 font-mono text-[10px] text-[#9696a1]">
            {props.request.model}{props.request.effort ? ` · ${props.request.effort}` : ""}
          </Text>
        ) : null}
      </View>

      <View class="gap-2 pl-8">
        {props.item.content ? (
          <TextView
            markdown={props.item.content}
            options={{ html: false, math: false }}
            selectable
            class="text-[13px] text-[#d5d5dd]"
            classes={{
              root: "gap-2",
              paragraph: "m-0 text-[13.5px] leading-[22px] text-[#d5d5dd]",
              orderedList: "gap-1",
              listMarker: "text-[13px] text-[#d5d5dd]",
              code: "font-mono text-[12px] text-[#d4d4dc] rounded border border-[#393940] bg-[#202025]",
              blockquote: "border-l-2 border-[#3b3b42] pl-3",
            }}
          />
        ) : null}
        {props.attempt?.errorMessage && !isUser ? (
          <View class="flex-row items-center justify-between gap-2 rounded-lg border border-[#5f3134] bg-[#241315] px-3 py-2">
            <Text class="min-w-0 flex-1 text-[12px] text-[#f2a8ac]">{props.attempt.errorMessage}</Text>
            {canRetry && (
              <Button
                accessibilityLabel="Retry request"
                onPress={() => props.onRetry?.(props.request!.requestId)}
                class="h-6 shrink-0 items-center justify-center rounded-md border border-[#6e3b3f] bg-[#361b1e] px-2 hover:bg-[#492529]"
              >
                <Text class="text-[11px] font-medium text-[#ffd0d2]">Retry</Text>
              </Button>
            )}
          </View>
        ) : canRetry && status !== "completed" ? (
          <View class="flex-row items-center gap-2">
            <Text class="font-mono text-[11px] text-[#a6a6b4]">Status: {props.request!.status}</Text>
            <Button
              accessibilityLabel="Retry request"
              onPress={() => props.onRetry?.(props.request!.requestId)}
              class="h-6 items-center justify-center rounded-md border border-[#30384e] bg-[#161c2c] px-2 hover:bg-[#1e273d]"
            >
              <Text class="text-[11px] font-medium text-[#9ec0ff]">Retry</Text>
            </Button>
          </View>
        ) : null}
      </View>
    </View>
  );
}

export function WorkspaceConversation(props: {
  snapshot: ConversationSnapshotDto;
  instances: ProviderInstanceDto[];
  selection: ThreadModelSelection;
  draft: string;
  compact: boolean;
  streamingText: string;
  toolActivity: string;
  actionBusy: boolean;
  actionError: string;
  chatDrift?: WorkspaceChatDriftResultDto | null;
  taskRepos?: TaskRepoDto[];
  driftDisclosures?: RepoDriftDisclosureDto[];
  onDraft: (draft: string) => void;
  onSubmit: (text: string) => void;
  onCompact: () => void;
  onSelectionChange: (selection: ThreadModelSelection) => void;
  onCancelAttempt: (attemptId: string) => void;
  onRetryRequest: (requestId: string) => void;
  onResolveUncertain: (attemptId: string, resolution: string) => void;
  onAnswerRequest: (requestId: string, decision: string, answerJson: string) => void;
  onCreateTaskFromChat?: () => void;
  onRetryCheckouts?: () => void;
}) {
  let input: InputRef | undefined;
  let timeline: ScrollRef | undefined;
  const conversationId = computed(() => props.snapshot.summary.conversationId);

  effect(() => {
    conversationId();
    timeline?.scrollTo({ y: 0, animated: false });
    if (props.snapshot.items.length === 0) input?.focus();
  });

  const isWorkspaceChat = () => props.snapshot.summary.kind === "workspace_chat";
  const activeAttempt = computed(() =>
    [...props.snapshot.attempts]
      .reverse()
      .find((att) => ["dispatching", "running", "waiting_for_input", "cancelling"].includes(att.status)),
  );
  const uncertainAttempts = computed(() =>
    props.snapshot.attempts.filter((att) => att.status === "uncertain"),
  );
  const retryableRequests = computed(() =>
    props.snapshot.workRequests.filter((req) => ["failed", "interrupted", "cancelled"].includes(req.status)),
  );
  const failedRepos = computed(() =>
    (props.taskRepos ?? []).filter((repo) => repo.checkoutPhase === "failed"),
  );
  const driftedChatRepos = computed(() =>
    (props.chatDrift?.repos ?? []).filter((repo) => repo.headMoved || repo.hasUncommittedChanges),
  );

  const attemptById = computed(() => new Map(props.snapshot.attempts.map((a) => [a.attemptId, a])));
  const requestById = computed(() => new Map(props.snapshot.workRequests.map((r) => [r.requestId, r])));

  const providerDisplayName = (providerInstanceId: string) => {
    const inst = props.instances.find((i) => i.providerInstanceId === providerInstanceId);
    if (!inst) return undefined;
    return inst.displayName || providerMeta(inst.provider).name;
  };

  const submit = (text: string) => {
    if (!text.trim() || props.actionBusy) return;
    props.onSubmit(text.trim());
    timeline?.scrollToEnd({ animated: false });
  };

  return (
    <View class="min-h-0 min-w-0 flex-1">
      {isWorkspaceChat() && (props.chatDrift || props.onCreateTaskFromChat) && (
        <View
          accessibilityLabel="Workspace chat status bar"
          class={`shrink-0 flex-row flex-wrap items-center gap-2 border-b px-4 py-2 ${
            driftedChatRepos().length > 0
              ? "border-[#63481c] bg-[#21180c]"
              : "border-[#22222a] bg-[#101014]"
          }`}
        >
          {driftedChatRepos().length > 0 ? (
            <View class="min-w-0 flex-1 flex-row items-center gap-2">
              <Icon name="alert" size={13} color="#f0b649" />
              <Text class="min-w-0 flex-1 text-[11.5px] text-[#f2cf88]">
                {driftedChatRepos().map((r) => r.summary || `${r.repoName} drifted`).join(" · ")}
              </Text>
            </View>
          ) : (
            <View class="min-w-0 flex-1 flex-row flex-wrap items-center gap-1.5">
              <Icon name="branch" size={11} color="#7aa2f7" />
              <Text class="text-[11px] text-[#8d8d9c]">Workspace exploration (read-only)</Text>
              {(props.chatDrift?.repos ?? []).slice(0, 4).map((repo) => (
                <Text class="rounded border border-[#282832] bg-[#15151b] px-1.5 py-0.5 font-mono text-[10px] text-[#b4b4c2]">
                  {repo.repoName}@{repo.liveRefName || shortSha(repo.liveOid)}
                </Text>
              ))}
            </View>
          )}
          {props.onCreateTaskFromChat && (
            <Button
              accessibilityLabel="Create Task from Chat"
              onPress={props.onCreateTaskFromChat}
              class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-[#2f5b46] bg-[#142a1f] px-2.5 hover:bg-[#1a3829]"
            >
              <Icon name="plus" size={11} color="#6cd09d" />
              <Text class="text-[11px] font-medium text-[#82dfb0]">Create Task</Text>
            </Button>
          )}
        </View>
      )}

      {(props.driftDisclosures?.length ?? 0) > 0 && (
        <View accessibilityLabel="Task drift disclosure" class="shrink-0 gap-1 border-b border-[#63481c] bg-[#21180c] px-4 py-2">
          <View class="flex-row items-center gap-1.5">
            <Icon name="alert" size={12} color="#f0b649" />
            <Text class="text-[11.5px] font-semibold text-[#f5cb78]">Pinned to discussed commits (live workspace drifted)</Text>
          </View>
          {props.driftDisclosures!.map((d) => (
            <Text class="text-[11px] text-[#dfc28a]">{d.summary}</Text>
          ))}
        </View>
      )}

      {failedRepos().length > 0 && (
        <View class="shrink-0 flex-row items-center justify-between gap-2 border-b border-[#5f3134] bg-[#241315] px-4 py-2">
          <Text class="min-w-0 flex-1 text-[11.5px] text-[#f2a8ac]">
            Checkout preparation failed for {failedRepos().map((r) => r.repoName).join(", ")}.
          </Text>
          {props.onRetryCheckouts && (
            <Button
              accessibilityLabel="Retry checkouts"
              onPress={props.onRetryCheckouts}
              class="h-6 shrink-0 items-center justify-center rounded-md border border-[#6e3b3f] bg-[#361b1e] px-2.5 hover:bg-[#492529]"
            >
              <Text class="text-[11px] font-medium text-[#ffd0d2]">Retry Checkouts</Text>
            </Button>
          )}
        </View>
      )}

      {uncertainAttempts().map((att) => (
        <View
          accessibilityLabel="Uncertain attempt warning"
          class="shrink-0 gap-2 border-b border-[#72363a] bg-[#261417] px-4 py-2.5"
        >
          <View class="flex-row items-center gap-2">
            <Icon name="alert" size={14} color="#f07178" />
            <Text class="flex-1 text-[12px] font-semibold text-[#ffb3b8]">
              Uncertain write attempt ({att.attemptId.slice(0, 10)}) — repo locks retained until resolved
            </Text>
          </View>
          <Text class="text-[11.5px] text-[#e0b2b6]">
            {att.errorMessage || "The previous run stopped unexpectedly or could not be confirmed dead. Confirm no external process is writing, then resolve to release repo locks."}
            {att.lockedRepos.length > 0 ? ` Locked: ${att.lockedRepos.join(", ")}.` : ""}
          </Text>
          <View class="flex-row flex-wrap items-center gap-2">
            <Button
              accessibilityLabel="Resolve uncertain as interrupted"
              disabled={props.actionBusy}
              onPress={() => props.onResolveUncertain(att.attemptId, "interrupted")}
              class="h-7 items-center justify-center rounded-md bg-[#eaa02a] px-3 hover:bg-[#f5af41] disabled:opacity-45"
            >
              <Text class="text-[11.5px] font-semibold text-[#181107]">Mark Interrupted &amp; Release Locks</Text>
            </Button>
            <Button
              accessibilityLabel="Resolve uncertain as failed"
              disabled={props.actionBusy}
              onPress={() => props.onResolveUncertain(att.attemptId, "failed")}
              class="h-7 items-center justify-center rounded-md border border-[#6e3b3f] bg-[#361b1e] px-2.5 hover:bg-[#492529] disabled:opacity-45"
            >
              <Text class="text-[11.5px] font-medium text-[#ffd0d2]">Mark Failed &amp; Release Locks</Text>
            </Button>
          </View>
        </View>
      ))}

      {activeAttempt() && (
        <View
          accessibilityLabel="Active run banner"
          class="shrink-0 flex-row items-center gap-2 border-b border-[#24324e] bg-[#111827] px-4 py-2"
        >
          <StatusDot color={activeAttempt()!.status === "waiting_for_input" ? "#f0b649" : "#62a0ff"} />
          <Text class="min-w-0 flex-1 text-[11.5px] text-[#c7dcff]">
            {activeAttempt()!.status === "cancelling"
              ? "Stopping active run…"
              : activeAttempt()!.status === "waiting_for_input"
                ? "Waiting for your approval or answer…"
                : props.toolActivity || `Running (${activeAttempt()!.status})…`}
            {props.snapshot.summary.queuedCount > 0 ? ` · ${props.snapshot.summary.queuedCount} queued` : ""}
          </Text>
          <Button
            accessibilityLabel="Cancel active run"
            disabled={props.actionBusy || activeAttempt()!.status === "cancelling"}
            onPress={() => props.onCancelAttempt(activeAttempt()!.attemptId)}
            class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-[#612d31] bg-[#2a1518] px-2 hover:bg-[#3a1c20] disabled:opacity-45"
          >
            <Icon name="stop" size={10} color="#f2a8ac" />
            <Text class="text-[11px] font-medium text-[#f2a8ac]">Cancel</Text>
          </Button>
        </View>
      )}

      <Scroll ref={(node) => { timeline = node; }} class="min-h-0 flex-1" scrollbar={false}>
        <View class="w-full max-w-[752px] self-center gap-2 px-5 pb-4 pt-1">
          {() => props.snapshot.items.length > 0 ? (
            props.snapshot.items.map((item) => {
              const att = item.attemptId ? attemptById().get(item.attemptId) : undefined;
              const req = att ? requestById().get(att.requestId) : undefined;
              return (
                <TimelineEntry
                  item={item}
                  compact={props.compact}
                  attempt={att}
                  request={req}
                  providerName={providerDisplayName(req?.providerInstanceId || props.snapshot.summary.providerInstanceId)}
                  onRetry={props.onRetryRequest}
                />
              );
            })
          ) : (
            <Text class="py-5 text-[13px] text-[#9696a1]">
              {isWorkspaceChat()
                ? "Ask across workspace repositories (read-only exploration) or spawn tasks from here."
                : "Write a prompt to start working in this task's isolated checkouts."}
            </Text>
          )}

          {props.streamingText ? (
            <View class="gap-2 border-b border-[#242428] py-4">
              <View class="flex-row items-center gap-2">
                <View class="h-6 w-6 shrink-0 items-center justify-center rounded-[7px] border border-[#683e2e] bg-[#36231c]">
                  <Icon name="spark" size={13} color="#da875f" />
                </View>
                <Text class="text-[13.5px] font-semibold text-[#ebebef]">
                  {providerDisplayName(props.snapshot.summary.providerInstanceId) || "Devcroft"}
                </Text>
                <Text class="font-mono text-[10.5px] text-[#7aa2f7]">streaming…</Text>
              </View>
              <View class="pl-8">
                <TextView
                  markdown={props.streamingText}
                  options={{ html: false, math: false }}
                  selectable
                  class="text-[13px] text-[#d5d5dd]"
                  classes={{
                    root: "gap-2",
                    paragraph: "m-0 text-[13.5px] leading-[22px] text-[#d5d5dd]",
                    code: "font-mono text-[12px] text-[#d4d4dc] rounded border border-[#393940] bg-[#202025]",
                  }}
                />
              </View>
            </View>
          ) : null}

          {!activeAttempt() && retryableRequests().length > 0 && (
            <View class="flex-row items-center justify-between gap-2 rounded-xl border border-[#3c2d2e] bg-[#1a1416] px-3 py-2">
              <Text class="min-w-0 flex-1 text-[11.5px] text-[#d6b6b8]">
                Last work request ended with status "{retryableRequests()[retryableRequests().length - 1].status}".
              </Text>
              <Button
                accessibilityLabel="Retry last request"
                disabled={props.actionBusy}
                onPress={() => props.onRetryRequest(retryableRequests()[retryableRequests().length - 1].requestId)}
                class="h-7 shrink-0 flex-row items-center gap-1 rounded-md border border-[#32466e] bg-[#162036] px-2.5 hover:bg-[#1d2b47]"
              >
                <Icon name="refresh" size={11} color="#8ab4fb" />
                <Text class="text-[11px] font-medium text-[#b8d2ff]">Retry</Text>
              </Button>
            </View>
          )}

          {props.snapshot.pendingRequests.map((req) => (
            <RuntimeRequestCard
              request={req}
              busy={props.actionBusy}
              onAnswer={props.onAnswerRequest}
            />
          ))}
        </View>
      </Scroll>

      <View class="w-full max-w-[752px] shrink-0 self-center gap-2 px-5 pb-4 pt-2">
        {props.actionError ? (
          <Text role="alert" class="text-[11.5px] text-[#f09a9e]">{props.actionError}</Text>
        ) : null}
        <View class="gap-1.5 rounded-2xl border border-[#33333b] bg-[#141418] px-3 pb-2.5 pt-2">
          <Input
            ref={(node) => { input = node; }}
            class="h-10 text-[13px] text-[#ededf1] placeholder:text-[#858591]"
            accessibilityLabel="Message"
            placeholder={
              isWorkspaceChat()
                ? "Explore repositories, inspect branches, or brainstorm tasks (read-only)..."
                : "Instruct the agent to inspect or edit files in this task..."
            }
            value={props.draft}
            onChange={(event) => props.onDraft(event.value)}
            onSubmit={(event) => submit(event.text)}
            multiline
            submitBehavior="submit"
          />
          <View class="flex-row items-center justify-between gap-2">
            <Button
              accessibilityLabel="Compact conversation"
              selected={props.compact}
              onPress={props.onCompact}
              class="h-7 flex-row items-center gap-1 rounded-md px-1.5 hover:bg-[#202027] selected:bg-[#272730]"
            >
              <Icon name="compact" size={13} />
              <Text class="text-[11px] text-[#aeaeb9]">Compact</Text>
            </Button>
            <View class="min-w-0 flex-row items-center gap-1.5">
              <WorkspaceModelPicker
                instances={props.instances}
                value={props.selection}
                fixedProviderInstanceId={props.snapshot.summary.providerInstanceId || undefined}
                onChange={props.onSelectionChange}
              />
              <Button
                accessibilityLabel="Send message"
                disabled={props.actionBusy || !props.draft.trim() || !props.selection.providerInstanceId}
                class="h-7 w-7 shrink-0 items-center justify-center rounded-full bg-[#ededf1] hover:bg-white disabled:opacity-45"
                onPress={() => submit(props.draft)}
              >
                <Icon name="send" size={14} color="#24242b" />
              </Button>
            </View>
          </View>
        </View>
      </View>
    </View>
  );
}
