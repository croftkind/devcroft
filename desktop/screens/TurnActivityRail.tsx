import { token, Scroll, View, computed, signal } from "nsh";
import { Button } from "../ui";
import { Text } from "./fontScale";
import { formatDurationCompact } from "./providerUsage";
import { RichMessage } from "./RichMessage";
import type { CommentaryStep, ThoughtStep, ToolCallKind, ToolCallStep, TurnStep } from "./conversationStream";
import { Icon, StatusDot, runningColor, type IconName } from "./workspaceUI";

type DisplayItem =
  | { type: "thought"; step: ThoughtStep }
  | { type: "commentary"; step: CommentaryStep }
  | { type: "tool_call"; step: ToolCallStep }
  | { type: "explore_group"; id: string; tools: ToolCallStep[] };

function isReadOnlyCompletedTool(step: TurnStep): step is ToolCallStep {
  return (
    step.type === "tool_call"
    && (step.kind === "read" || step.kind === "search")
    && step.status === "completed"
  );
}

function groupStepsForDisplay(steps: readonly TurnStep[]): DisplayItem[] {
  const out: DisplayItem[] = [];
  let idx = 0;
  while (idx < steps.length) {
    const step = steps[idx];
    if (isReadOnlyCompletedTool(step)) {
      const run: ToolCallStep[] = [step];
      let next = idx + 1;
      while (next < steps.length && isReadOnlyCompletedTool(steps[next])) {
        run.push(steps[next] as ToolCallStep);
        next++;
      }
      if (run.length >= 2) {
        out.push({
          type: "explore_group",
          id: `explore:${run[0].tool_call_id}:${run.length}`,
          tools: run,
        });
      } else {
        out.push({ type: "tool_call", step });
      }
      idx = next;
      continue;
    }
    if (step.type === "thought") out.push({ type: "thought", step });
    else if (step.type === "commentary") out.push({ type: "commentary", step });
    else out.push({ type: "tool_call", step });
    idx++;
  }
  return out;
}

function toolIconForKind(kind: ToolCallKind): { icon: IconName; color: string } {
  switch (kind) {
    case "shell": return { icon: "terminal", color: token("dev-link") };
    case "read": return { icon: "file", color: token("dev-muted") };
    case "edit": return { icon: "edit", color: token("dev-positive") };
    case "search": return { icon: "search", color: token("dev-muted") };
    case "mcp": return { icon: "chip", color: token("dev-violet") };
    case "web": return { icon: "externalLink", color: token("dev-link") };
    case "subagent": return { icon: "agents", color: token("dev-caution") };
    default: return { icon: "tool", color: token("dev-muted") };
  }
}

// Only unwrap a single shell argument. Keep compound invocations intact.
function shellPreview(command: string): string {
  const wrapper = command.match(/^(?:\/usr)?\/bin\/(?:zsh|bash|sh)\s+-lc\s+(?:'((?:[^']|'\\''|'"'"')*)'|"((?:[^"\\]|\\.)*)")$/);
  if (!wrapper) return command;
  const script = wrapper[1] !== undefined
    ? wrapper[1].replace(/'\\''|'"'"'/g, "'")
    : wrapper[2].replace(/\\(["\\$`])/g, "$1");
  return script.replace(/^\s*cd\s+(?:--\s+)?(?:'[^']+'|"[^"]+"|[^\s;&|]+)\s*&&\s*(?=\S)/, "") || command;
}

function toolPrimaryLabel(tool: ToolCallStep): string {
  if (tool.kind === "shell") return shellPreview(tool.target || tool.title || "Shell");
  if (tool.target && tool.title && !tool.title.includes(tool.target)) {
    return `${tool.title} · ${tool.target}`;
  }
  return tool.target || tool.title || "Tool call";
}

function formatStepDuration(startedAtMs: number, completedAtMs: number | undefined, nowMs: number): string {
  if (!startedAtMs) return "";
  const end = completedAtMs ?? nowMs;
  const diff = Math.max(0, end - startedAtMs);
  if (diff < 1000) return completedAtMs ? "" : "0s";
  return formatDurationCompact(diff) || "";
}

function summarizeExploreGroup(tools: readonly ToolCallStep[]): string {
  let reads = 0;
  let searches = 0;
  for (const t of tools) {
    if (t.kind === "search") searches++;
    else reads++;
  }
  const parts: string[] = [];
  if (reads > 0) parts.push(`${reads} ${reads === 1 ? "file" : "files"}`);
  if (searches > 0) parts.push(`${searches} ${searches === 1 ? "search" : "searches"}`);
  return `Explored ${parts.join(", ")}`;
}

export function summarizeTurnSteps(steps: readonly TurnStep[], durationText?: string | null): string {
  let commands = 0;
  let edits = 0;
  let otherTools = 0;
  let updates = 0;
  let failed = 0;
  for (const step of steps) {
    if (step.type === "commentary" && step.text.trim()) {
      updates++;
    } else if (step.type === "tool_call") {
      if (step.status === "failed") failed++;
      if (step.kind === "shell") commands++;
      else if (step.kind === "edit") edits++;
      else otherTools++;
    }
  }
  const parts: string[] = [];
  if (durationText) parts.push(`Worked for ${durationText}`);
  if (commands > 0) parts.push(`${commands} ${commands === 1 ? "command" : "commands"}`);
  if (edits > 0) parts.push(`${edits} ${edits === 1 ? "edit" : "edits"}`);
  if (otherTools > 0) parts.push(`${otherTools} ${otherTools === 1 ? "tool" : "tools"}`);
  if (updates > 0) parts.push(`${updates} ${updates === 1 ? "update" : "updates"}`);
  if (failed > 0) parts.push(`${failed} failed`);
  return parts.length > 0 ? parts.join(" · ") : "Activity trace";
}

function ToolCallRow(props: {
  tool: ToolCallStep;
  nowMs: number;
}) {
  const expanded = signal(false);
  const meta = () => toolIconForKind(props.tool.kind);
  const isRunning = () => props.tool.status === "running";
  const isFailed = () => props.tool.status === "failed";
  const isCancelled = () => props.tool.status === "cancelled";
  const detail = () => props.tool.kind === "shell" ? props.tool.target || props.tool.title : props.tool.target;
  const hasDetails = () => Boolean(props.tool.output?.trim() || (detail() && (props.tool.title || props.tool.kind === "shell")));
  const duration = () => formatStepDuration(props.tool.started_at_ms, props.tool.completed_at_ms, props.nowMs);

  return (
    <View class="gap-1">
      <Button embedded
        accessibilityLabel={`${props.tool.title}: ${props.tool.target || props.tool.status}`}
        onPress={() => { if (hasDetails()) expanded.set(!expanded()); }}
        class={`flex-row items-center gap-2 rounded-md pr-1.5 py-1 ${
          isRunning()
            ? "border border-dev-link/35 bg-dev-link/10"
            : isFailed()
              ? "border border-dev-negative/35 bg-dev-card hover:bg-dev-negative/16"
              : "hover:bg-dev-hover"
        }`}
      >
        <View class="w-3.5 shrink-0 items-center justify-center">
          {isRunning()
            ? <StatusDot color={runningColor()} />
            : <Icon name={meta().icon} size={12} color={isFailed() ? token("dev-negative") : meta().color} />}
        </View>
        <Text
          class={`min-w-0 flex-1 line-clamp-1 ${
            props.tool.kind === "shell" ? "font-mono text-(length:--text-meta)" : "text-xs"
          } ${
            isRunning()
              ? "text-dev-link"
              : isFailed()
                ? "text-dev-negative"
                : "text-dev-secondary"
          }`}
        >
          {toolPrimaryLabel(props.tool)}
        </Text>
        {duration() ? (
          <Text class="shrink-0 font-mono text-(length:--text-meta) text-dev-link">{duration()}</Text>
        ) : null}
        {isFailed() ? (
          <Text class="shrink-0 font-mono text-(length:--text-meta) font-medium text-dev-negative">
            {props.tool.exit_code !== undefined ? `exit ${props.tool.exit_code}` : "failed"}
          </Text>
        ) : isCancelled() ? (
          <Text class="shrink-0 font-mono text-(length:--text-meta) text-dev-muted">cancelled</Text>
        ) : !isRunning() ? (
          <Icon name="check" size={11} color={token("dev-positive")} />
        ) : null}
        {hasDetails() && (
          <Icon name={expanded() ? "chevron" : "chevronRight"} size={11} color={token("dev-link")} />
        )}
      </Button>
      {expanded() && hasDetails() && (
        <View class="ml-5 gap-1.5 rounded-lg border border-dev-divider bg-dev-panel px-2.5 py-2">
          {detail() ? (
            <Text class="font-mono text-(length:--text-meta) leading-[16px] text-dev-secondary">
              {props.tool.kind === "shell" ? `$ ${detail()}` : detail()}
            </Text>
          ) : null}
          {props.tool.output?.trim() ? (
            <Scroll class="max-h-[180px]" scrollbar={false}>
              <Text class="font-mono text-(length:--text-meta) leading-[16px] text-dev-link">
                {props.tool.output.trim()}
              </Text>
            </Scroll>
          ) : null}
        </View>
      )}
    </View>
  );
}

function ExploreGroupRow(props: { tools: ToolCallStep[]; nowMs: number }) {
  const expanded = signal(false);
  return (
    <View class="gap-1">
      <Button embedded
        accessibilityLabel={summarizeExploreGroup(props.tools)}
        onPress={() => expanded.set(!expanded())}
        class="self-start flex-row items-center gap-1.5 rounded-md pr-1.5 py-1 hover:bg-dev-hover"
      >
        <Icon name="search" size={11.5} color={token("dev-link")} />
        <Text class="text-xs text-dev-muted">{summarizeExploreGroup(props.tools)}</Text>
        <Icon name={expanded() ? "chevron" : "chevronRight"} size={11} color={token("dev-link")} />
      </Button>
      {expanded() && (
        <View class="ml-3 gap-0.5 border-l border-dev-divider pl-2.5">
          {props.tools.map((tool) => (
            <ToolCallRow tool={tool} nowMs={props.nowMs} />
          ))}
        </View>
      )}
    </View>
  );
}

function ThoughtRow(props: { step: ThoughtStep; nowMs: number }) {
  const expanded = signal(false);
  const isLive = () => props.step.completed_at_ms === undefined;
  const duration = () => formatStepDuration(props.step.started_at_ms, props.step.completed_at_ms, props.nowMs);
  const preview = () => props.step.text.replace(/\s+/g, " ").trim();

  return (
    <View class="gap-1">
      <Button embedded
        accessibilityLabel={isLive() ? "Thinking" : "Thought summary"}
        onPress={() => expanded.set(!expanded())}
        class="flex-row items-center gap-2 rounded-md pr-1.5 py-1 hover:bg-dev-hover"
      >
        <Icon name="spark" size={11.5} color={isLive() ? token("dev-violet") : token("dev-link")} />
        <Text class={`shrink-0 text-xs font-medium ${isLive() ? "text-dev-violet" : "text-dev-link"}`}>
          {isLive() ? "Thinking" : "Thought"}
        </Text>
        {duration() ? (
          <Text class="shrink-0 font-mono text-(length:--text-meta) text-dev-link">{duration()}</Text>
        ) : null}
        {!expanded() && preview() ? (
          <Text class="min-w-0 flex-1 line-clamp-1 text-xs text-dev-link">{preview()}</Text>
        ) : <View class="flex-1" />}
        <Icon name={expanded() ? "chevron" : "chevronRight"} size={11} color={token("dev-link")} />
      </Button>
      {expanded() && props.step.text.trim() ? (
        <View class="ml-5 rounded-lg border border-dev-violet/35 bg-dev-panel px-2.5 py-2">
          <Text class="text-xs leading-[18px] text-dev-secondary">{props.step.text.trim()}</Text>
        </View>
      ) : null}
    </View>
  );
}

const LIVE_VISIBLE_ITEMS = 5;

export function TurnActivityRail(props: {
  steps: readonly TurnStep[];
  workspaceId: string;
  requestingConversationId?: string;
  live: boolean;
  nowMs?: number;
  durationText?: string | null;
  onOpenFile?: (path: string) => void;
  onOpenWiki?: (slug: string) => void;
  onOpenArtifact?: (artifactId: string, rev: number) => void;
}) {
  const expanded = signal(false);
  const showAllLive = signal(false);

  const displayItems = computed(() => groupStepsForDisplay(props.steps));
  const nowMs = () => props.nowMs ?? Date.now();

  // In live mode, if the very last step is an actively streaming commentary after all tools
  // finished, render it in full reply typography below the muted activity rail so the user
  // reads the emerging answer cleanly without visual jump on completion.
  const liveSplit = computed(() => {
    const items = displayItems();
    if (!props.live || items.length === 0) {
      return { rail: items, trailingCommentary: undefined as CommentaryStep | undefined };
    }
    const last = items[items.length - 1];
    const hasRunningTool = props.steps.some((s) => s.type === "tool_call" && s.status === "running");
    if (!hasRunningTool && last.type === "commentary" && last.step.completed_at_ms === undefined) {
      return { rail: items.slice(0, -1), trailingCommentary: last.step };
    }
    return { rail: items, trailingCommentary: undefined };
  });

  const renderRailItems = (items: readonly DisplayItem[]) => (
    <View class="gap-1.5">
      {items.map((item) => {
        if (item.type === "thought") {
          return <ThoughtRow step={item.step} nowMs={nowMs()} />;
        }
        if (item.type === "explore_group") {
          return <ExploreGroupRow tools={item.tools} nowMs={nowMs()} />;
        }
        if (item.type === "tool_call") {
          return <ToolCallRow tool={item.step} nowMs={nowMs()} />;
        }
        return (
          <View class="py-0.5">
            <RichMessage
              markdown={item.step.text}
              workspaceId={props.workspaceId} requestingConversationId={props.requestingConversationId}
              class="text-(length:--text-ui) leading-[19px] text-dev-muted"
              onOpenFile={props.onOpenFile}
              onOpenWiki={props.onOpenWiki}
              onOpenArtifact={props.onOpenArtifact}
            />
          </View>
        );
      })}
    </View>
  );

  if (!props.live) {
    const summary = () => summarizeTurnSteps(props.steps, props.durationText);
    return (
      <View class="gap-1.5">
        <Button embedded
          accessibilityLabel={expanded() ? "Hide turn activity" : "Show turn activity"}
          onPress={() => expanded.set(!expanded())}
          class="self-start flex-row items-center gap-1.5 rounded-md pr-1.5 py-1 hover:bg-dev-hover focus-visible:bg-dev-hover"
        >
          <Icon name={expanded() ? "chevron" : "chevronRight"} size={12} color={token("dev-muted")} />
          <Text class={`text-xs ${expanded() ? "font-medium text-dev-secondary" : "font-normal text-dev-metadata"}`}>
            {summary()}
          </Text>
        </Button>
        {expanded() && renderRailItems(displayItems())}
      </View>
    );
  }

  const hiddenCount = () => {
    const rail = liveSplit().rail;
    if (showAllLive() || rail.length <= LIVE_VISIBLE_ITEMS) return 0;
    return rail.length - LIVE_VISIBLE_ITEMS;
  };
  const visibleRail = () => {
    const rail = liveSplit().rail;
    const hidden = hiddenCount();
    return hidden > 0 ? rail.slice(hidden) : rail;
  };

  return (
    <View class="gap-2">
      {liveSplit().rail.length > 0 && (
        <View class="gap-1">
          {hiddenCount() > 0 && (
            <Button embedded
              accessibilityLabel={`Show ${hiddenCount()} earlier steps`}
              onPress={() => showAllLive.set(true)}
              class="self-start flex-row items-center gap-1.5 rounded-md px-1.5 py-0.5 hover:bg-dev-hover"
            >
              <Icon name="chevronRight" size={11} color={token("dev-link")} />
              <Text class="text-xs text-dev-link">
                {hiddenCount()} earlier {hiddenCount() === 1 ? "step" : "steps"}
              </Text>
            </Button>
          )}
          {showAllLive() && liveSplit().rail.length > LIVE_VISIBLE_ITEMS && (
            <Button embedded
              accessibilityLabel="Collapse earlier steps"
              onPress={() => showAllLive.set(false)}
              class="self-start flex-row items-center gap-1.5 rounded-md px-1.5 py-0.5 hover:bg-dev-hover"
            >
              <Icon name="chevron" size={11} color={token("dev-link")} />
              <Text class="text-xs text-dev-link">Hide earlier steps</Text>
            </Button>
          )}
          {renderRailItems(visibleRail())}
        </View>
      )}
      {liveSplit().trailingCommentary && (
        <RichMessage
          markdown={liveSplit().trailingCommentary!.text}
          workspaceId={props.workspaceId} requestingConversationId={props.requestingConversationId}
          onOpenFile={props.onOpenFile}
          onOpenWiki={props.onOpenWiki}
          onOpenArtifact={props.onOpenArtifact}
          streaming
        />
      )}
    </View>
  );
}
