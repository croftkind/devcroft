import { Scroll, Text, View, signal } from "nsh";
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
} from "devcroft-next/native";
import { artifactFormat } from "./ArtifactView";
import { shortSha, taskStateToLabel, taskStatusColors } from "./hostUtils";
import {
  buildReviewRepoPills,
  providerBadgeLabel,
  reviewPillText,
  threadStatusMeta,
} from "./threadUiHelpers";
import { Icon, IconButton, StatusDot } from "./workspaceUI";

export type TaskInspectorSection = "repositories" | "threads" | "artifacts" | "prs";
export type TaskTool = "diff" | "editor" | "terminal";

const rowText = "min-w-0 flex-1 line-clamp-1 text-[12px] text-[#ececf0]";
const mono = "font-mono text-[10px]";
const card = "min-w-0 rounded-xl border border-[#25252b] bg-[#111114]";
const rowFocus = "focus-visible:border-[#729ce3] hover:bg-[#1c1c22]";

function ArtifactInspectorRow(props: {
  artifact: Pick<ArtifactSummaryDto, "title" | "latestRev">;
  detail: string;
  onOpen: () => void;
}) {
  return (
    <Button
      accessibilityLabel={props.artifact.title}
      accessibilityHint={`Open revision ${props.artifact.latestRev} · ${props.detail}`}
      class={`${card} gap-0.5 px-2.5 py-2 hover:bg-[#202026] focus-visible:border-[#729ce3]`}
      onPress={props.onOpen}
    >
      <View class="flex-row items-center gap-1.5">
        <Icon name="layers" size={12} color="#b89bf5" />
        <Text class={`${rowText} font-medium`}>{props.artifact.title}</Text>
        <Text class={`${mono} shrink-0 text-[#878794]`}>r{props.artifact.latestRev}</Text>
      </View>
      <Text class="ml-[18px] text-[11px] text-[#9b9baa]">{props.detail}</Text>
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
      class={`w-[296px] shrink-0 px-2.5 py-3 ${props.overlay ? "absolute bottom-0 right-0 top-0 z-10" : "min-h-0"}`}
    >
      <View class="min-h-0 shrink overflow-hidden rounded-xl border border-[#29292f] bg-[#151518]">
        {props.overlay && (
          <View class="shrink-0 items-end px-1 pt-1">
            <IconButton label="Close chat inspector" icon="close" size={12} onPress={props.onClose} />
          </View>
        )}
        <Scroll class="min-h-0 shrink">
          <ChatInspectorSection title="Artifacts" count={props.artifacts.length}>
            {props.artifacts.map((artifact) => (
              <ArtifactInspectorRow artifact={artifact} detail={artifactFormat(artifact.mimeType)} onOpen={() => props.onOpenArtifact(artifact)} />
            ))}
            {props.error ? (
              <View class="items-start gap-1.5 p-1">
                <Text role="alert" class="text-[12px] text-[#f2a8ac]">Could not load artifacts. {props.error}</Text>
                <Button accessibilityLabel="Retry loading chat artifacts" class={`${card} px-2 py-1`} onPress={props.onRetry}>
                  <Text class="text-[11px] text-[#d6d6e0]">Retry</Text>
                </Button>
              </View>
            ) : !props.artifacts.length && (
              <Text class="p-1 text-[12px] text-[#9b9baa]">
                {props.loading ? "Loading artifacts…" : "No artifacts published in this chat yet."}
              </Text>
            )}
          </ChatInspectorSection>
          <View class="border-t border-[#29292f]">
            <ChatInspectorSection title="Created Tasks" count={props.tasks.length}>
              {props.tasks.map((task) => (
                <ChatTaskRow task={task} onOpen={() => props.onOpenTask(task.taskId)} />
              ))}
              {!props.tasks.length && (
                <Text class="p-1 text-[12px] text-[#9b9baa]">No tasks created from this chat yet.</Text>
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
      await HostBridge.openExternalEditor("VS Code", props.workspaceId, props.repo.canonicalRelPath);
      externalStatus.set("");
    } catch (err) {
      externalStatus.set(err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <View class={`${card} gap-1 px-2.5 py-2`}>
      <View class="min-w-0 flex-row items-center gap-1.5">
        <Icon
          name={failed() ? "alert" : locked() ? "lock" : "folder"}
          color={failed() ? "#f07178" : locked() ? "#eba736" : "#92929f"}
          size={12}
        />
        <Text class={rowText}>{props.repo.repoName}</Text>
        <View class="shrink-0 flex-row items-center gap-1">
          {props.repo.linesAdded > 0 && <Text class={`${mono} text-[#58b78f]`}>+{props.repo.linesAdded}</Text>}
          {props.repo.linesDeleted > 0 && <Text class={`${mono} text-[#e16764]`}>-{props.repo.linesDeleted}</Text>}
        </View>
      </View>

      <View class="ml-4 flex-row flex-wrap items-center gap-1.5">
        {props.repo.branchName ? (
          <Text class={`${mono} text-[#7c7c8a]`}>{props.repo.branchName}</Text>
        ) : null}
        {props.repo.latestCheckpointOid ? (
          <Text class={`${mono} text-[#9584d6]`}>@{shortSha(props.repo.latestCheckpointOid)}</Text>
        ) : null}
      </View>

      {locked() && (
        <View class="ml-4 flex-row items-center gap-1">
          <Icon name="lock" size={9} color="#e9bd52" />
          <Text class={`line-clamp-1 ${mono} text-[#e9bd52]`}>
            Write lock · {props.repo.writeLockAttemptId.slice(0, 10)}
          </Text>
        </View>
      )}
      {failed() && (
        <Text class={`ml-4 line-clamp-2 ${mono} text-[#f09a9e]`}>
          {props.repo.checkoutError || "Checkout failed"}
        </Text>
      )}
      {externalStatus() ? (
        <Text class={`ml-4 line-clamp-1 ${mono} text-[#f09a9e]`}>{externalStatus()}</Text>
      ) : null}

      <View class="ml-3.5 mt-0.5 flex-row flex-wrap items-center gap-1">
        <Button
          accessibilityLabel={`Diff: ${props.repo.repoName}`}
          onPress={() => props.onOpenDiff(props.repo)}
          class={`${rowFocus} h-5 justify-center rounded border border-transparent px-1`}
        >
          <Text class="text-[11px] text-[#9292a0]">Diff</Text>
        </Button>
        <Text class="text-[10px] text-[#5c5c69]">·</Text>
        <Button
          accessibilityLabel={`Editor: ${props.repo.repoName}`}
          onPress={() => props.onOpenEditor(props.repo)}
          class={`${rowFocus} h-5 justify-center rounded border border-transparent px-1`}
        >
          <Text class="text-[11px] text-[#9292a0]">Editor</Text>
        </Button>
        <Text class="text-[10px] text-[#5c5c69]">·</Text>
        <Button
          accessibilityLabel={`Review: ${props.repo.repoName}`}
          onPress={() => props.onStartReview(props.repo)}
          class={`${rowFocus} h-5 justify-center rounded border border-transparent px-1`}
        >
          <Text class="text-[11px] text-[#b49cf7]">Review</Text>
        </Button>
        <Text class="text-[10px] text-[#5c5c69]">·</Text>
        <Button
          accessibilityLabel={`Open in external IDE: ${props.repo.repoName}`}
          onPress={() => void openExternal()}
          class={`${rowFocus} h-5 flex-row items-center gap-0.5 rounded border border-transparent px-1`}
        >
          <Icon name="externalLink" size={9} color="#828292" />
          <Text class="text-[10.5px] text-[#8b8b9a]">IDE</Text>
        </Button>
      </View>
    </View>
  );
}

function ThreadRow(props: {
  title: string;
  accessibilityLabel: string;
  summary?: ConversationSummaryDto | null;
  selected: boolean;
  provider?: { name: string; color: string } | null;
  isReview?: boolean;
  reviewSubtitle?: string;
  reviewStale?: boolean;
  onPress: () => void;
}) {
  const status = () => threadStatusMeta(props.summary);
  const queued = () => props.summary?.queuedCount ?? 0;
  const approvals = () => props.summary?.pendingRequestCount ?? 0;

  return (
    <Button
      accessibilityLabel={props.accessibilityLabel}
      selected={props.selected}
      onPress={props.onPress}
      class={`${card} gap-1 px-2.5 py-2 hover:bg-[#191920] selected:border-[#4b5a80] selected:bg-[#161c2b] focus-visible:border-[#729ce3]`}
    >
      <View class="min-w-0 flex-row items-center gap-1.5">
        {props.isReview ? (
          <Icon name="shield" size={11} color={props.reviewStale ? "#f0b649" : "#a78bfa"} />
        ) : status().tone === "done" ? (
          <Icon name="check" size={11} color={status().dotColor} />
        ) : (
          <StatusDot color={status().dotColor} />
        )}
        <Text class={`min-w-0 flex-1 line-clamp-1 text-[12px] ${props.selected ? "font-semibold text-[#f2f2f8]" : "text-[#e4e4ec]"}`}>
          {props.title}
        </Text>
        <Text
          class={`shrink-0 ${mono} ${
            status().tone === "amber"
              ? "text-[#f2c66d]"
              : status().tone === "red"
                ? "text-[#f09a9e]"
                : status().tone === "running"
                  ? "text-[#7aa2f7]"
                  : "text-[#7f7f8f]"
          }`}
        >
          {status().label}
        </Text>
      </View>

      <View class="ml-3.5 flex-row flex-wrap items-center gap-1.5">
        {props.provider && (
          <View class="flex-row items-center gap-1">
            <StatusDot color={props.provider.color} />
            <Text class={`${mono} text-[#8f8f9e]`}>{props.provider.name}</Text>
          </View>
        )}
        {props.reviewSubtitle ? (
          <Text class={`line-clamp-1 ${mono} ${props.reviewStale ? "text-[#f0c878]" : "text-[#b6a2f5]"}`}>
            {props.reviewSubtitle}
          </Text>
        ) : null}
        {queued() > 0 && (
          <Text class={`${mono} text-[#f2c66d]`}>{queued()} queued</Text>
        )}
        {approvals() > 0 && (
          <Text class={`${mono} text-[#f2c66d]`}>{approvals()} approval</Text>
        )}
      </View>
    </Button>
  );
}

export function WorkspaceInspector(props: {
  workspaceId: string;
  task: TaskDto;
  mainSummary?: ConversationSummaryDto | null;
  activeConversationId: string;
  instances: readonly ProviderInstanceDto[];
  collapsed: ReadonlySet<TaskInspectorSection>;
  overlay: boolean;
  onToggleSection: (section: TaskInspectorSection) => void;
  onSelectConversation: (conversationId: string) => void;
  onOpenArtifact: (artifact: TaskArtifactLinkDto) => void;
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

  return (
    <View
      accessibilityLabel="Task inspector"
      class={`w-[296px] shrink-0 px-2.5 py-3 ${props.overlay ? "absolute bottom-0 right-0 top-0 z-10" : "min-h-0"}`}
    >
      <Scroll class="min-h-0 shrink overflow-hidden rounded-xl border border-[#29292f] bg-[#151518]" scrollbar={false}>
        {props.overlay && (
          <View class="items-end px-1 pt-1">
            <IconButton label="Close inspector" icon="close" size={12} onPress={props.onClose} />
          </View>
        )}

        <Collapsible
          open={reposOpen()}
          class="border-b border-[#29292f] px-2 py-1"
          content={
            <View class="gap-1.5 pb-1.5">
              {visibleRepos().map((repo) => (
                <RepoRow
                  workspaceId={props.workspaceId}
                  repo={repo}
                  onOpenDiff={props.onOpenRepoDiff}
                  onOpenEditor={props.onOpenRepoEditor}
                  onStartReview={props.onStartRepoReview}
                />
              ))}
              {visibleRepos().length === 0 && (
                <Text class="px-1.5 py-1.5 text-[11px] text-[#7a7a88]">No repositories in this task.</Text>
              )}
              {modifiedRepos().length > 0 && hiddenUntouchedCount() > 0 && (
                <Button
                  accessibilityLabel={showAllRepos() ? "Hide untouched repositories" : "Show untouched repositories"}
                  onPress={() => showAllRepos.update((v) => !v)}
                  class="h-6 items-center justify-center rounded-md border border-[#25252d] bg-[#111116] hover:bg-[#1a1a22]"
                >
                  <Text class="text-[10.5px] text-[#8d8d9c]">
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
            role="button"
            accessibilityLabel="Modified Repositories"
            accessibilityState={{ expanded: reposOpen() }}
            class={`${rowFocus} h-7 flex-row items-center gap-1 rounded-md border border-transparent px-1`}
            onPress={() => props.onToggleSection("repositories")}
          >
            <Icon name={reposOpen() ? "chevron" : "right"} size={11} color="#818190" />
            <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] uppercase tracking-[0.45px] text-[#8b8b99]">
              Modified Repositories
            </Text>
            <Text class={`${mono} shrink-0 text-[#878794]`}>
              {modifiedRepos().length}/{props.task.repos.length}
            </Text>
          </View>
        </Collapsible>

        <Collapsible
          open={threadsOpen()}
          class="border-b border-[#29292f] px-2 py-1"
          content={
            <View class="gap-1.5 pb-1.5">
              <ThreadRow
                title="Main Thread"
                accessibilityLabel="Inspector thread: Main Thread"
                summary={props.mainSummary}
                selected={props.activeConversationId === props.task.mainConversationId}
                provider={providerBadgeLabel(props.mainSummary?.providerInstanceId, props.instances)}
                onPress={() => props.onSelectConversation(props.task.mainConversationId)}
              />

              {props.task.childConversations.map((child) => {
                const title = child.title || "Child Thread";
                return (
                  <ThreadRow
                    title={title}
                    accessibilityLabel={`Inspector thread: ${title}`}
                    summary={child}
                    selected={props.activeConversationId === child.conversationId}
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
                    title={title}
                    accessibilityLabel={`Inspector review: ${title}`}
                    summary={review}
                    selected={props.activeConversationId === review.conversationId}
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
          <View
            role="button"
            accessibilityLabel="Threads & Reviews"
            accessibilityState={{ expanded: threadsOpen() }}
            class={`${rowFocus} h-7 flex-row items-center gap-1 rounded-md border border-transparent px-1`}
            onPress={() => props.onToggleSection("threads")}
          >
            <Icon name={threadsOpen() ? "chevron" : "right"} size={11} color="#818190" />
            <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] uppercase tracking-[0.45px] text-[#8b8b99]">
              Threads &amp; Reviews
            </Text>
            <Text class={`${mono} shrink-0 text-[#878794]`}>{totalThreads()}</Text>
          </View>
        </Collapsible>

        {props.task.artifacts.length > 0 && (
          <Collapsible
            open={artifactsOpen()}
            class="border-b border-[#29292f] px-2 py-1"
            content={
              <View class="gap-1.5 pb-1.5">
                {props.task.artifacts.map((art) => (
                  <ArtifactInspectorRow artifact={art} detail={art.relation} onOpen={() => props.onOpenArtifact(art)} />
                ))}
              </View>
            }
          >
            <View
              role="button"
              accessibilityLabel="Artifacts"
              accessibilityState={{ expanded: artifactsOpen() }}
              class={`${rowFocus} h-7 flex-row items-center gap-1 rounded-md border border-transparent px-1`}
              onPress={() => props.onToggleSection("artifacts")}
            >
              <Icon name={artifactsOpen() ? "chevron" : "right"} size={11} color="#818190" />
              <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] uppercase tracking-[0.45px] text-[#8b8b99]">
                Artifacts
              </Text>
              <Text class={`${mono} shrink-0 text-[#878794]`}>{props.task.artifacts.length}</Text>
            </View>
          </Collapsible>
        )}

        {props.task.pullRequests.length > 0 && (
          <Collapsible
            open={prsOpen()}
            class="border-b border-[#29292f] px-2 py-1"
            content={
              <View class="gap-1.5 pb-1.5">
                {props.task.pullRequests.map((pr) => (
                  <View class={`${card} gap-0.5 px-2.5 py-1.5`}>
                    <View class="flex-row items-center gap-1.5">
                      <Icon name="branch" size={11} color="#6cd09d" />
                      <Text class={rowText}>#{pr.prNumber} {pr.title}</Text>
                    </View>
                    <Text class={`ml-4 ${mono} text-[#7c7c8a]`}>
                      {pr.state} · {pr.headRef}
                    </Text>
                  </View>
                ))}
              </View>
            }
          >
            <View
              role="button"
              accessibilityLabel="Pull Requests"
              accessibilityState={{ expanded: prsOpen() }}
              class={`${rowFocus} h-7 flex-row items-center gap-1 rounded-md border border-transparent px-1`}
              onPress={() => props.onToggleSection("prs")}
            >
              <Icon name={prsOpen() ? "chevron" : "right"} size={11} color="#818190" />
              <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] uppercase tracking-[0.45px] text-[#8b8b99]">
                Pull Requests
              </Text>
              <Text class={`${mono} shrink-0 text-[#878794]`}>{props.task.pullRequests.length}</Text>
            </View>
          </Collapsible>
        )}
      </Scroll>
    </View>
  );
}
