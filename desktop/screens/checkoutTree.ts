import type { SessionRepoDto, WorkspaceRepoDto } from "devcroft/native";
import { formatBranchRef } from "./hostUtils";

export type CheckoutRow = {
  id: string;
  label: string;
  repo?: SessionRepoDto;
  // Each level continues below this row when there is a following sibling.
  guides: boolean[];
  hasChildren: boolean;
};

export type CheckoutGroup = {
  id: string;
  name: string;
  count: number;
  rows: CheckoutRow[];
};

function checkoutRows(repos: SessionRepoDto[]): CheckoutRow[] {
  const byBranch = new Map<string, SessionRepoDto | undefined>();
  for (const repo of repos) {
    const branch = repo.branchName;
    // A base ref alone cannot identify one of several checkouts of the same branch.
    if (branch) byBranch.set(branch, byBranch.has(branch) ? undefined : repo);
  }

  const children = new Map<SessionRepoDto | string, SessionRepoDto[]>();
  const roots = new Set<string>();
  for (const repo of repos) {
    const base = formatBranchRef(repo.baseRef) || "main";
    const parent = byBranch.get(base);
    // A checkout of main can compare against origin/main without parenting itself.
    const key = parent === repo ? repo.baseRef || base : parent ?? base;
    if (typeof key === "string") roots.add(key);
    const siblings = children.get(key) ?? [];
    siblings.push(repo);
    children.set(key, siblings);
  }

  const rows: CheckoutRow[] = [];
  const visited = new Set<SessionRepoDto>();
  function visit(node: SessionRepoDto | string, guides: boolean[]) {
    const nested = (children.get(node) ?? []).filter((child) => !visited.has(child));
    if (typeof node === "string") {
      rows.push({ id: `base:${node}`, label: node, guides, hasChildren: true });
    } else {
      visited.add(node);
      rows.push({
        id: `repo:${node.workspaceRepoId}`, label: node.branchName || "detached", repo: node,
        guides, hasChildren: nested.length > 0,
      });
    }
    nested.forEach((child, index) => visit(child, [...guides, index < nested.length - 1]));
  }
  for (const root of roots) visit(root, []);
  // Circular comparison bases have no root. Keep every checkout accessible once.
  for (const repo of repos) if (!visited.has(repo)) visit(repo, []);
  return rows;
}

export function checkoutGroups(repos: readonly SessionRepoDto[], sources: readonly WorkspaceRepoDto[]): CheckoutGroup[] {
  const groups = new Map<string, SessionRepoDto[]>();
  for (const repo of repos) {
    const id = repo.sourceRepoId || repo.workspaceRepoId;
    const group = groups.get(id) ?? [];
    group.push(repo);
    groups.set(id, group);
  }
  return Array.from(groups, ([id, group]) => ({
    id,
    name: sources.find((source) => source.workspaceRepoId === id)?.repoName ?? group[0].repoName,
    count: group.length,
    rows: checkoutRows(group),
  }));
}
