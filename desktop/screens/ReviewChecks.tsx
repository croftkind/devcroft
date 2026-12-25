import { Scroll, View } from "nsh";
import { Text } from "./fontScale";
import { Button, Popover } from "nsh/base";
import { type PullRequestDto } from "devcroft-next/native";
import { shortSha } from "./hostUtils";
import { Icon, glassPopupClass, glassStyle, popoverMacosProps } from "./workspaceUI";

export type CheckStatus = "pending" | "passed" | "failed";
export type CheckEntry = { name: string; status: CheckStatus; durationSeconds?: number };

export const checkColors: Record<CheckStatus, string> = {
  pending: "#d9a441",
  passed: "#58b78f",
  failed: "#e16764",
};

export const checkLabels: Record<CheckStatus, string> = {
  pending: "Running",
  passed: "Passing",
  failed: "Failing",
};

export function parseChecks(json: string): CheckEntry[] {
  try {
    const entries: unknown = JSON.parse(json);
    if (!Array.isArray(entries)) return [];
    return entries.filter(
      (entry): entry is CheckEntry =>
        typeof entry?.name === "string"
        && (entry.status === "pending" || entry.status === "passed" || entry.status === "failed"),
    );
  } catch {
    return [];
  }
}

export function checksRollup(checks: readonly CheckEntry[]): CheckStatus | undefined {
  if (checks.some((c) => c.status === "failed")) return "failed";
  if (checks.some((c) => c.status === "pending")) return "pending";
  return checks.length > 0 ? "passed" : undefined;
}

export function ReviewChecks(props: { pr?: PullRequestDto | null; width: number; open: boolean; onOpenChange: (open: boolean) => void }) {
 return () => {
    const pr = props.pr;
    if (!pr) return null;
    const checks = parseChecks(pr.checksJson);
    const rollup = checksRollup(checks);
    if (!rollup) return null;
    return (
      <Popover
        open={props.open}
        onOpenChange={({ open }) => props.onOpenChange(open)}
        placement="bottom"
        align="start"
        offset={2}
        popupClass={glassPopupClass}
        popupStyle={{ ...glassStyle, width: Math.min(270, props.width - 24) }}
        popupMacos={popoverMacosProps}
        trigger={
          <Button accessibilityLabel="Toggle PR CI checks" selected={props.open}
            class="h-5 shrink-0 flex-row items-center gap-1 rounded-md border px-1.5"
            style={{ borderColor: checkColors[rollup] + "55", backgroundColor: checkColors[rollup] + "14" }}>
            {rollup === "pending"
              ? <View class="h-1 w-1 rounded-full" style={{ backgroundColor: checkColors[rollup] }} />
              : <Icon name={rollup === "passed" ? "check" : "close"} size={11} color={checkColors[rollup]} />}
            <Text class="text-[11px] font-medium" style={{ color: checkColors[rollup] }}>
              CI {checkLabels[rollup]} · {checks.length} {checks.length === 1 ? "check" : "checks"}
            </Text>
            <Icon name="chevron" size={10} color={checkColors[rollup]} />
          </Button>
        }
      >
        <View class="px-3 pb-1">
          <View class="h-[28px] flex-row items-center justify-between">
            <Text class="text-[10px] uppercase tracking-[0.6px] text-[#777785]">GitHub checks</Text>
            <Text class="font-mono text-[10px] text-[#777785]">{shortSha(pr.headOid).toUpperCase()}</Text>
          </View>
          <Scroll class="max-h-[224px]">
            {checks.map((check) => (
              <View class="h-7 flex-row items-center gap-1.5" accessibilityLabel={`${check.name} · ${checkLabels[check.status]}`}>
                {check.status === "pending"
                  ? <View class="mr-1 h-1.5 w-1.5 rounded-full bg-[#e9a43e]" />
                  : <Icon name={check.status === "passed" ? "check" : "close"} size={11} color={checkColors[check.status]} />}
                <Text class="min-w-0 flex-1 line-clamp-1 text-[11.5px] text-[#d3d3dd]">{check.name}</Text>
                <Text class="shrink-0 font-mono text-[11px] text-dev-caption">
                  {check.status === "pending" ? "running" : check.durationSeconds != null
                    ? `${check.durationSeconds}s` : check.status}
                </Text>
              </View>
            ))}
          </Scroll>
        </View>
      </Popover>
    );
  };

}
