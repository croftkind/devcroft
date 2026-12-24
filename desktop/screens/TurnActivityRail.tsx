import { Scroll, View, computed, signal } from "nsh";
import { Button } from "nsh/base";
import { Text } from "./fontScale";
import { formatDurationCompact } from "./providerUsage";
import { RichMessage } from "./RichMessage";
import type {
  CommentaryStep,
  ThoughtStep,
  ToolCallKind,
  ToolCallStep,
  TurnStep,
} from "./conversationStream";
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
    case "shell": return { icon: "terminal", color: "#8fb3f8" };
    case "read": return { icon: "file", color: "#9898aa" };
    case "edit": return { icon: "edit", color: "#58b78f" };
    case "search": return { icon: "search", color: "#9898aa" };
    case "mcp": return { icon: "chip", color: "#b89bf5" };
    case "web": return { icon: "externalLink", color: "#7cc4fa" };
    case "subagent": return { icon: "agents", color: "#eab854" };
    default: return { icon: "tool", color: "#9898aa" };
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
      <Button
        accessibilityLabel={`${props.tool.title}: ${props.tool.target || props.tool.status}`}
        onPress={() => { if (hasDetails()) expanded.set(!expanded()); }}
        class={`flex-row items-center gap-2 rounded-md pr-1.5 py-1 ${
          isRunning()
            ? "border border-[#2b3b58] bg-[#141a26]"
            : isFailed()
              ? "border border-[#53292d] bg-[#1e1214] hover:bg-[#27171a]"
              : "hover:bg-[#191922]"
        }`}
      >
        <View class="w-3.5 shrink-0 items-center justify-center">
          {isRunning()
            ? <StatusDot color={runningColor} />
            : <Icon name={meta().icon} size={12} color={isFailed() ? "#f07178" : meta().color} />}
        </View>
        <Text
          class={`min-w-0 flex-1 line-clamp-1 ${
            props.tool.kind === "shell" ? "font-mono text-[11.5px]" : "text-[12px]"
          } ${
            isRunning()
              ? "text-[#dbe6fb]"
              : isFailed()
                ? "text-[#f4b6ba]"
                : "text-[#b6b8c7]"
          }`}
        >
          {toolPrimaryLabel(props.tool)}
        </Text>
        {duration() ? (
          <Text class="shrink-0 font-mono text-[10.5px] text-[#7f8394]">{duration()}</Text>
        ) : null}
        {isFailed() ? (
          <Text class="shrink-0 font-mono text-[10.5px] font-medium text-[#f07178]">
            {props.tool.exit_code !== undefined ? `exit ${props.tool.exit_code}` : "failed"}
          </Text>
        ) : isCancelled() ? (
          <Text class="shrink-0 font-mono text-[10.5px] text-[#8d8d9c]">cancelled</Text>
        ) : !isRunning() ? (
          <Icon name="check" size={11} color="#4ec493" />
        ) : null}
        {hasDetails() && (
          <Icon name={expanded() ? "chevron" : "chevronRight"} size={11} color="#6f7282" />
        )}
      </Button>
      {expanded() && hasDetails() && (
        <View class="ml-5 gap-1.5 rounded-lg border border-[#262630] bg-[#101016] px-2.5 py-2">
          {detail() ? (
            <Text class="font-mono text-[11px] leading-[16px] text-[#c7cbd9]">
              {props.tool.kind === "shell" ? `$ ${detail()}` : detail()}
            </Text>
          ) : null}
          {props.tool.output?.trim() ? (
            <Scroll class="max-h-[180px]" scrollbar={false}>
              <Text class="font-mono text-[11px] leading-[16px] text-[#9fa4b5]">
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
      <Button
        accessibilityLabel={summarizeExploreGroup(props.tools)}
        onPress={() => expanded.set(!expanded())}
        class="self-start flex-row items-center gap-1.5 rounded-md pr-1.5 py-1 hover:bg-[#191922]"
      >
        <Icon name="search" size={11.5} color="#8c8fa0" />
        <Text class="text-[12px] text-[#9b9eae]">{summarizeExploreGroup(props.tools)}</Text>
        <Icon name={expanded() ? "chevron" : "chevronRight"} size={11} color="#6f7282" />
      </Button>
      {expanded() && (
        <View class="ml-3 gap-0.5 border-l border-[#282834] pl-2.5">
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
      <Button
        accessibilityLabel={isLive() ? "Thinking" : "Thought summary"}
        onPress={() => expanded.set(!expanded())}
        class="flex-row items-center gap-2 rounded-md pr-1.5 py-1 hover:bg-[#191922]"
      >
        <Icon name="spark" size={11.5} color={isLive() ? "#a78bfa" : "#7e7a99"} />
        <Text class={`shrink-0 text-[11.5px] font-medium ${isLive() ? "text-[#cbb8fb]" : "text-[#908fa6]"}`}>
          {isLive() ? "Thinking" : "Thought"}
        </Text>
        {duration() ? (
          <Text class="shrink-0 font-mono text-[10.5px] text-[#7c7c8e]">{duration()}</Text>
        ) : null}
        {!expanded() && preview() ? (
          <Text class="min-w-0 flex-1 line-clamp-1 text-[11.5px] text-[#7e8091]">{preview()}</Text>
        ) : <View class="flex-1" />}
        <Icon name={expanded() ? "chevron" : "chevronRight"} size={11} color="#6f7282" />
      </Button>
      {expanded() && props.step.text.trim() ? (
        <View class="ml-5 rounded-lg border border-[#2a2738] bg-[#13121c] px-2.5 py-2">
          <Text class="text-[12px] leading-[18px] text-[#b4b2c9]">{props.step.text.trim()}</Text>
        </View>
      ) : null}
    </View>
  );
}

const LIVE_VISIBLE_ITEMS = 5;

export function TurnActivityRail(props: {
  steps: readonly TurnStep[];
  workspaceId: string;
  live: boolean;
  nowMs?: number;
  durationText?: string | null;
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
              workspaceId={props.workspaceId}
              class="text-[12.5px] leading-[19px] text-[#a6a9b8]"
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
        <Button
          accessibilityLabel={expanded() ? "Hide turn activity" : "Show turn activity"}
          onPress={() => expanded.set(!expanded())}
          class="self-start flex-row items-center gap-1.5 rounded-md pr-1.5 py-1 hover:bg-[#202029] focus-visible:bg-[#252530]"
        >
          <Icon name={expanded() ? "chevron" : "chevronRight"} size={12} color="#9898ac" />
          <Text class={`text-[12px] ${expanded() ? "font-medium text-[#b4b6c5]" : "font-normal text-dev-metadata"}`}>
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
            <Button
              accessibilityLabel={`Show ${hiddenCount()} earlier steps`}
              onPress={() => showAllLive.set(true)}
              class="self-start flex-row items-center gap-1.5 rounded-md px-1.5 py-0.5 hover:bg-[#1b1b24]"
            >
              <Icon name="chevronRight" size={11} color="#858899" />
              <Text class="text-[11.5px] text-[#8a8d9e]">
                {hiddenCount()} earlier {hiddenCount() === 1 ? "step" : "steps"}
              </Text>
            </Button>
          )}
          {showAllLive() && liveSplit().rail.length > LIVE_VISIBLE_ITEMS && (
            <Button
              accessibilityLabel="Collapse earlier steps"
              onPress={() => showAllLive.set(false)}
              class="self-start flex-row items-center gap-1.5 rounded-md px-1.5 py-0.5 hover:bg-[#1b1b24]"
            >
              <Icon name="chevron" size={11} color="#858899" />
              <Text class="text-[11.5px] text-[#8a8d9e]">Hide earlier steps</Text>
            </Button>
          )}
          {renderRailItems(visibleRail())}
        </View>
      )}
      {liveSplit().trailingCommentary && (
        <RichMessage
          markdown={liveSplit().trailingCommentary!.text}
          workspaceId={props.workspaceId}
          onOpenWiki={props.onOpenWiki}
          onOpenArtifact={props.onOpenArtifact}
          streaming
        />
      )}
    </View>
  );
}
