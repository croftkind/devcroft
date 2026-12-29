import { token, Canvas, View, computed, signal, windowSize } from "nsh";
import { Button, Popover } from "../ui";
import { Text } from "./fontScale";
import { formatCompactTokens, type ContextUsage } from "./providerUsage";
import { Icon, glassPopupClass, glassStyle, popoverMacosProps } from "./workspaceUI";

function ContextRing(props: { percent: number; size?: number }) {
  const size = props.size ?? 14;
  return (
    <Canvas
      accessibilityElementsHidden
      style={{ width: size, height: size, flexShrink: 0 }}
      draw={(ctx, bounds) => {
        const cx = bounds.width / 2;
        const cy = bounds.height / 2;
        const r = Math.max(2, bounds.width / 2 - 1.75);
        const pct = Math.min(100, Math.max(0, props.percent));
        ctx.lineWidth = 2;
        ctx.lineCap = "round";
        ctx.strokeStyle = token("dev-glass-edge");
        ctx.beginPath();
        ctx.arc(cx, cy, r, 0, Math.PI * 2);
        ctx.stroke();
        if (pct > 0) {
          ctx.strokeStyle = pct >= 90 ? token("dev-negative") : pct >= 75 ? token("dev-caution") : token("dev-muted");
          ctx.beginPath();
          ctx.arc(cx, cy, r, -Math.PI / 2, -Math.PI / 2 + (pct / 100) * Math.PI * 2);
          ctx.stroke();
        }
      }}
    />
  );
}

export function ComposerStatus(props: {
  context?: ContextUsage | null;
  ringOnly?: boolean;
  onCompact?: () => void;
}) {
  const open = signal(false);

  const info = computed(() => {
    const ctx = props.context;
    if (!ctx?.capacityTokens) return null;
    const capacity = ctx.capacityTokens;
    const used = ctx.usedTokens ?? null;
    const pct = used != null ? Math.min(100, Math.round((used / capacity) * 100)) : null;
    const remaining = used != null ? Math.max(0, capacity - used) : capacity;
    const hasBreakdown =
      ctx.systemTokens != null || ctx.filesTokens != null || ctx.historyTokens != null;
    const usedText = used != null ? `${ctx.estimated ? "≈" : ""}${formatCompactTokens(used)}` : "—";
    const capacityText = formatCompactTokens(capacity);
    return {
      capacity,
      used,
      pct,
      remaining,
      estimated: !!ctx.estimated,
      hasBreakdown,
      systemTokens: ctx.systemTokens ?? 0,
      filesTokens: ctx.filesTokens ?? 0,
      historyTokens: ctx.historyTokens ?? 0,
      usedText,
      capacityText,
      headerValue:
        pct != null ? `${usedText} / ${capacityText} (${pct}%)` : `— / ${capacityText}`,
      triggerText: pct != null ? `${pct}%` : "—",
      accessibilityLabel:
        used != null
          ? `Context window ${pct}% used (${ctx.estimated ? "approximately " : ""}${used.toLocaleString()} of ${capacity.toLocaleString()} tokens)`
          : `Context window ${capacity.toLocaleString()} tokens`,
    };
  });

  return () => {
    const data = info();
    if (!data) return null;
    const segmentPct = (tokens: number): `${number}%` =>
      `${Math.min(100, Math.max(0, (tokens / data.capacity) * 100))}%`;

    return (
      <Popover
        open={open()}
        onOpenChange={({ open: next }) => open.set(next)}
        placement="top"
        align="end"
        offset={8}
        popupClass={glassPopupClass}
        popupStyle={{ ...glassStyle(), width: Math.min(312, windowSize().width - 24) }}
        popupMacos={popoverMacosProps}
        trigger={
          <Button embedded
            testID="composer-context-trigger"
            accessibilityLabel={data.accessibilityLabel}
            selected={open()}
            class="h-6 shrink-0 flex-row items-center gap-1.5 rounded-lg border border-transparent px-2 hover:bg-dev-hover selected:border-dev-outline selected:bg-dev-selected focus-visible:border-dev-focus"
          >
            <ContextRing percent={data.pct ?? 0} size={14} />
            {!props.ringOnly && <Text class="font-mono text-[11.5px] text-dev-muted">{data.triggerText}</Text>}
          </Button>
        }
      >
        <View>
          <View class="flex-row items-center justify-between gap-2 border-b border-dev-divider px-3.5 py-2.5">
            <Text class="text-[12px] font-medium text-dev-body">Context Window</Text>
            <Text class="font-mono text-[11.5px] text-dev-body">{data.headerValue}</Text>
          </View>

          <View class="gap-3 px-3.5 py-3">
            <View class="h-1.5 w-full flex-row overflow-hidden rounded-full bg-dev-selected">
              {data.hasBreakdown ? (
                <>
                  {data.systemTokens > 0 && (
                    <View class="h-full bg-dev-link" style={{ width: segmentPct(data.systemTokens) }} />
                  )}
                  {data.filesTokens > 0 && (
                    <View class="h-full bg-dev-violet" style={{ width: segmentPct(data.filesTokens) }} />
                  )}
                  {data.historyTokens > 0 && (
                    <View class="h-full bg-dev-positive" style={{ width: segmentPct(data.historyTokens) }} />
                  )}
                </>
              ) : (
                data.pct != null && data.pct > 0 && (
                  <View
                    class={`h-full rounded-full ${
                      data.pct >= 90 ? "bg-dev-negative" : data.pct >= 75 ? "bg-dev-caution" : "bg-dev-link"
                    }`}
                    style={{ width: `${data.pct}%` }}
                  />
                )
              )}
            </View>

            {data.hasBreakdown ? (
              <View class="gap-2">
                <View class="flex-row items-center justify-between gap-2">
                  <View class="flex-row items-center gap-2">
                    <View class="h-2 w-2 rounded-[2px] bg-dev-link" />
                    <Text class="font-mono text-[11.5px] text-dev-muted">System & tools</Text>
                  </View>
                  <Text class="font-mono text-[12px] text-dev-body">
                    {formatCompactTokens(data.systemTokens)}
                  </Text>
                </View>
                <View class="flex-row items-center justify-between gap-2">
                  <View class="flex-row items-center gap-2">
                    <View class="h-2 w-2 rounded-[2px] bg-dev-violet" />
                    <Text class="font-mono text-[11.5px] text-dev-muted">Files & references</Text>
                  </View>
                  <Text class="font-mono text-[12px] text-dev-body">
                    {formatCompactTokens(data.filesTokens)}
                  </Text>
                </View>
                <View class="flex-row items-center justify-between gap-2">
                  <View class="flex-row items-center gap-2">
                    <View class="h-2 w-2 rounded-[2px] bg-dev-positive" />
                    <Text class="font-mono text-[11.5px] text-dev-muted">Conversation history</Text>
                  </View>
                  <Text class="font-mono text-[12px] text-dev-body">
                    {formatCompactTokens(data.historyTokens)}
                  </Text>
                </View>
              </View>
            ) : (
              <View class="flex-row items-center justify-between gap-2">
                <View class="flex-row items-center gap-2">
                  <View class="h-2 w-2 rounded-[2px] bg-dev-link" />
                  <Text class="font-mono text-[11.5px] text-dev-muted">
                    {data.estimated ? "Estimated context" : "Used context"}
                  </Text>
                </View>
                <Text class="font-mono text-[12px] text-dev-body">{data.usedText}</Text>
              </View>
            )}
          </View>

          <View class="flex-row items-center justify-between gap-2 border-t border-dev-divider px-3.5 py-2.5">
            <Text class="font-mono text-[11.5px] text-dev-caption">Remaining headroom</Text>
            <Text class="font-mono text-[12px] text-dev-body">
              {formatCompactTokens(data.remaining)}
            </Text>
          </View>

          {props.onCompact && (
            <View class="flex-row items-center justify-between gap-2 border-t border-dev-divider px-3.5 py-2.5">
              <Text class="text-[11.5px] text-dev-subtle">Summarize older turns</Text>
              <Button embedded
                accessibilityLabel="Compact session context"
                onPress={() => {
                  open.set(false);
                  props.onCompact?.();
                }}
                class="h-7 flex-row items-center gap-1.5 rounded-lg border border-dev-outline bg-dev-card px-2.5 hover:bg-dev-hover selected:border-dev-outline selected:bg-dev-selected"
              >
                <Icon name="compact" size={12} color={token("dev-secondary")} />
                <Text class="text-[11.5px] font-medium text-dev-foreground">Compact</Text>
              </Button>
            </View>
          )}
        </View>
      </Popover>
    );
  };
}
