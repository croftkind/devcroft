import { View } from "nsh";
import { Text } from "./fontScale";
import type { PrDiffFileDto } from "devcroft/native";

export function groupByFile<T extends { filePath: string }>(items: readonly T[]) {
  const byFile = new Map<string, T[]>();
  for (const item of items) {
    const group = byFile.get(item.filePath);
    if (group) group.push(item);
    else byFile.set(item.filePath, [item]);
  }
  return byFile;
}

export function diffTotals(files: readonly PrDiffFileDto[]) {
  return files.reduce((totals, file) => ({
    additions: totals.additions + file.additions,
    deletions: totals.deletions + file.deletions,
  }), { additions: 0, deletions: 0 });
}

export function DiffTotals(props: { additions: number; deletions: number }) {
  return (
    <View class="shrink-0 flex-row items-center gap-1">
      {props.additions > 0 && <Text class="font-mono text-(length:--text-meta) text-dev-positive">+{props.additions}</Text>}
      {props.deletions > 0 && <Text class="font-mono text-(length:--text-meta) text-dev-negative">-{props.deletions}</Text>}
    </View>
  );
}

export function CountBadge(props: { count: number; label?: string }) {
  return (
    <Text class="shrink-0 font-mono text-(length:--text-meta) text-dev-caution">
      {props.count}{props.label ? ` ${props.label}` : ""}
    </Text>
  );
}
