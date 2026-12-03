import type { DiffLineRange } from "nsh/base";

type Side = DiffLineRange["side"];

export type PrFileLineRange = {
  side: Side;
  startLine: number;
  endLine: number;
};

type HunkLines = {
  diffStart: number;
  fileStart: number;
  count: number;
};

// NSH numbers the gutter from the patch, but its selection and annotation APIs
// index the concatenated hunk excerpts. GitHub uses the gutter's file numbers.
export function createPrDiffLineMap(patch: string) {
  const hunks: Record<Side, HunkLines[]> = { old: [], new: [] };
  const nextDiffLine = { old: 0, new: 0 };
  const addHunk = (side: Side, fileStart: number, count: number) => {
    if (count === 0) return;
    hunks[side].push({ diffStart: nextDiffLine[side], fileStart, count });
    nextDiffLine[side] += count;
  };

  for (const match of patch.matchAll(/^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/gm)) {
    addHunk("old", Number(match[1]), Number(match[2] ?? 1));
    addHunk("new", Number(match[3]), Number(match[4] ?? 1));
  }

  function toDiffLine(side: Side, fileLine: number) {
    const hunk = hunks[side].find(({ fileStart, count }) => fileLine >= fileStart && fileLine < fileStart + count);
    return hunk ? hunk.diffStart + fileLine - hunk.fileStart : undefined;
  }

  function toFileLine(side: Side, diffLine: number) {
    const hunk = hunks[side].find(({ diffStart, count }) => diffLine >= diffStart && diffLine < diffStart + count);
    return hunk ? hunk.fileStart + diffLine - hunk.diffStart : undefined;
  }

  return {
    toDiffLine,
    toDiffRange({ side, startLine, endLine }: PrFileLineRange): DiffLineRange | undefined {
      const start = toDiffLine(side, startLine);
      const end = toDiffLine(side, endLine);
      if (start === undefined || end === undefined) return;
      return { side, start, end };
    },
    toFileRange({ side, start, end }: DiffLineRange): PrFileLineRange | undefined {
      const startLine = toFileLine(side, start);
      const endLine = toFileLine(side, end);
      if (startLine === undefined || endLine === undefined) return;
      return { side, startLine, endLine };
    },
  };
}
