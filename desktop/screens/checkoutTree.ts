import type { SessionRepoDto, TaskPullRequestLinkDto, WorkspaceRepoDto } from "devcroft/native";
import { formatBranchRef } from "./hostUtils";

export type CheckoutRow = {
  id: string;
  label: string;
  repo?: SessionRepoDto;
  pr?: TaskPullRequestLinkDto;
  local?: boolean;
  // A direct continuation stays in its parent’s column, even inside a fork.
  straight: boolean;
  foldedCount?: number;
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

// A checkout may have a manually selected comparison base. Follow its PR
// parent only when the chain actually connects back to that base.
function checkoutParent(
  branch: string,
  base: string,
  byHead: ReadonlyMap<string, TaskPullRequestLinkDto | undefined>,
): string {
  const parent = byHead.get(branch)?.baseRef;
  if (!parent) return base;
  const seen = new Set([branch]);
  let current: string | undefined = parent;
  while (current && !seen.has(current)) {
    if (current === base) return parent;
    seen.add(current);
    current = byHead.get(current)?.baseRef;
  }
  return base;
}

function branchTree(repos: SessionRepoDto[], prs: TaskPullRequestLinkDto[], defaultBranch: string) {
  // Branch names can be reused. An open PR supersedes merged history,
  // but multiple open PRs for one head have no unambiguous parent.
  const byHead = new Map<string, TaskPullRequestLinkDto | undefined>();
  for (const pr of prs.sort((a, b) => a.prNumber - b.prNumber)) {
    const previous = byHead.get(pr.headRef);
    if (!byHead.has(pr.headRef) || previous?.state.toLowerCase() === "merged") {
      byHead.set(pr.headRef, pr);
    } else if (pr.state.toLowerCase() === "open") {
      byHead.set(pr.headRef, undefined);
    }
  }

  const byBranch = new Map<string, SessionRepoDto | undefined>();
  for (const repo of repos) {
    const branch = repo.branchName;
    // A base ref alone cannot identify one of several checkouts of the same branch.
    if (branch) byBranch.set(branch, byBranch.has(branch) ? undefined : repo);
  }

  // Every session PR contributes a branch, including siblings and stacks
  // that no longer have a checkout. Real checkouts retain their own actions.
  type Node = SessionRepoDto | string;
  const parents = new Map<Node, Node>();
  for (const [head, pr] of byHead) {
    if (!pr || byBranch.has(head)) continue;
    parents.set(head, byBranch.get(pr.baseRef) ?? pr.baseRef);
  }
  for (const repo of repos) {
    const base = formatBranchRef(repo.baseRef) || defaultBranch;
    const branch = checkoutParent(repo.branchName, base, byHead);
    const parent = byBranch.get(branch);
    // A checkout of main can compare against origin/main without parenting itself.
    parents.set(repo, parent === repo ? repo.baseRef || base : parent ?? branch);
  }

  const local = new Set(repos.flatMap((repo) => repo.localBranches ?? []));
  local.delete(defaultBranch);
  const branches = new Set([...byBranch.keys(), ...byHead.keys(), ...local]);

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
  function visit(node: Node, guides: boolean[], straight = false) {
    visited.add(node);
    const nested = (children.get(node) ?? []).filter((child) => !visited.has(child));
    const pr = byHead.get(typeof node === "string" ? node : node.branchName);
    if (typeof node === "string") {
      rows.push({
        id: pr ? `branch:${pr.pullRequestId}` : `base:${node}`, label: node, pr, local: local.has(node) && !pr,
        guides, straight, hasChildren: nested.length > 0,
      });
    } else {
      rows.push({
        id: `repo:${node.workspaceRepoId}`, label: node.branchName || "detached", repo: node, pr,
        guides, straight, hasChildren: nested.length > 0,
      });
    }
    // Indent at the root and at forks. A single continuation keeps the
    // outer guides until the next sibling, regardless of checkout or PR state.
    if (guides.length > 0 && nested.length === 1) {
      visit(nested[0], guides, true);
    } else {
      nested.forEach((child, index) => visit(child, [...guides, index < nested.length - 1]));
    }
  }
  for (const root of roots) visit(root, []);
  // Circular bases have no root. Keep each checkout and PR reachable once.
  for (const node of parents.keys()) if (!visited.has(node)) visit(node, []);
  // Local-only branches have no recorded parent. Don't invent a Git relationship.
  for (const branch of branches) {
    if (!byBranch.has(branch) && !visited.has(branch)) visit(branch, []);
  }
  return { rows, count: branches.size };
}

const MAX_VISIBLE_ANCESTORS = 4;

// Keep both ends of long runs visible. Never fold a checkout or a fork.
export function visibleCheckoutRows(rows: readonly CheckoutRow[], expanded: ReadonlySet<string>): CheckoutRow[] {
  const visible: CheckoutRow[] = [];
  for (let i = 0; i < rows.length; i++) {
    const first = rows[i];
    visible.push(first);
    if (!first.pr || first.repo) continue;
    let end = i;
    while (rows[end + 1]?.pr && !rows[end + 1].repo && rows[end + 1].straight) end++;
    const count = end - i + 1;
    if (count > MAX_VISIBLE_ANCESTORS) {
      const middle = count - 2;
      const id = `stack:${first.pr.pullRequestId}`;
      visible.push({
        id, label: `${middle} more PRs`, foldedCount: middle,
        guides: first.guides, straight: true, hasChildren: true,
      });
      if (expanded.has(id)) visible.push(...rows.slice(i + 1, end));
      visible.push(rows[end]);
    } else {
      visible.push(...rows.slice(i + 1, end + 1));
    }
    i = end;
  }
  return visible;
}

export function checkoutGroups(
  repos: readonly SessionRepoDto[],
  sources: readonly WorkspaceRepoDto[],
  prs: readonly TaskPullRequestLinkDto[] = [],
): CheckoutGroup[] {
  const groups = new Map<string, { repos: SessionRepoDto[]; prs: TaskPullRequestLinkDto[] }>();
  function groupFor(id: string) {
    let group = groups.get(id);
    if (!group) {
      group = { repos: [], prs: [] };
      groups.set(id, group);
    }
    return group;
  }
  for (const repo of repos) groupFor(repo.sourceRepoId || repo.workspaceRepoId).repos.push(repo);
  for (const pr of prs) {
    if (!pr.headRef || !pr.baseRef || !["open", "merged"].includes(pr.state.toLowerCase())) continue;
    groupFor(pr.workspaceRepoId).prs.push(pr);
  }
  return Array.from(groups, ([id, group]) => {
    const source = sources.find((repo) => repo.workspaceRepoId === id);
    return {
      id,
      name: source?.repoName ?? group.repos[0]?.repoName ?? group.prs[0].repoName,
      ...branchTree(group.repos, group.prs, source?.defaultBranch || "main"),
    };
  });
}
