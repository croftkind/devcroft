import type { SessionRepoDto, TaskPullRequestLinkDto, WorkspaceRepoDto } from "devcroft/native";
import { formatBranchRef } from "./hostUtils";

export type CheckoutRow = {
  id: string;
  label: string;
  repo?: SessionRepoDto;
  pr?: TaskPullRequestLinkDto;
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

// Use only a continuous PR stack that includes the checkout's comparison base.
// A retargeted PR or a manual base edit must not silently replace that base.
function stackParents(
  branch: string,
  base: string,
  byHead: ReadonlyMap<string, TaskPullRequestLinkDto | undefined>,
): string[] {
  const parents: string[] = [];
  const seen = new Set([branch]);
  let pr = byHead.get(branch);
  while (pr) {
    if (seen.has(pr.baseRef)) return [base];
    parents.push(pr.baseRef);
    seen.add(pr.baseRef);
    pr = byHead.get(pr.baseRef);
  }
  return parents.includes(base) ? parents : [base];
}

function checkoutRows(repos: SessionRepoDto[], prs: TaskPullRequestLinkDto[]): CheckoutRow[] {
  const byHead = new Map<string, TaskPullRequestLinkDto | undefined>();
  for (const pr of prs) {
    if (pr.state.toLowerCase() !== "open" || !pr.headRef || !pr.baseRef) continue;
    // Multiple open PRs with the same head have no unambiguous parent.
    byHead.set(pr.headRef, byHead.has(pr.headRef) ? undefined : pr);
  }

  const byBranch = new Map<string, SessionRepoDto | undefined>();
  for (const repo of repos) {
    const branch = repo.branchName;
    // A base ref alone cannot identify one of several checkouts of the same branch.
    if (branch) byBranch.set(branch, byBranch.has(branch) ? undefined : repo);
  }

  // Strings represent branches without a checkout. Share them across stacks,
  // and let a real checkout supply its own parents and actions when present.
  type Node = SessionRepoDto | string;
  const parents = new Map<Node, Node>();
  for (const repo of repos) {
    const base = formatBranchRef(repo.baseRef) || "main";
    let child: Node = repo;
    for (const branch of stackParents(repo.branchName, base, byHead)) {
      const parent = byBranch.get(branch);
      // A checkout of main can compare against origin/main without parenting itself.
      parents.set(child, parent === repo ? repo.baseRef || base : parent ?? branch);
      if (parent || parents.has(branch)) break;
      child = branch;
    }
  }

  const children = new Map<Node, Node[]>();
  const roots = new Set<string>();
  for (const [child, parent] of parents) {
    if (typeof parent === "string" && !parents.has(parent)) roots.add(parent);
    const siblings = children.get(parent) ?? [];
    siblings.push(child);
    children.set(parent, siblings);
  }

  const rows: CheckoutRow[] = [];
  const visited = new Set<Node>();
  function visit(node: Node, guides: boolean[]) {
    visited.add(node);
    const nested = (children.get(node) ?? []).filter((child) => !visited.has(child));
    if (typeof node === "string") {
      const pr = byHead.get(node);
      rows.push({
        id: pr ? `ancestor:${pr.pullRequestId}` : `base:${node}`, label: node, pr,
        guides, hasChildren: nested.length > 0,
      });
    } else {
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

export function checkoutGroups(
  repos: readonly SessionRepoDto[],
  sources: readonly WorkspaceRepoDto[],
  prs: readonly TaskPullRequestLinkDto[] = [],
): CheckoutGroup[] {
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
    rows: checkoutRows(group, prs.filter((pr) => pr.workspaceRepoId === id)),
  }));
}
