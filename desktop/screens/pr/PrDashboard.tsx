import { token, Scroll, View, batch, openUrl } from "nsh";
import { DiffTotals } from "../PullRequestSummary";
import { isPaneFocused } from "../navigation/paneRegistry";
import { setActivePane } from "../navigation/navigationStore";
import { Text } from "../fontScale";
import { Button, Popover } from "../../ui";
import { formatRelativeTime } from "../hostUtils";
import { Icon, IconButton, glassStyle, popoverMacosProps } from "../workspaceUI";
import { parseChecks, checksRollup, checkColors, checkLabels } from "../ReviewChecks";
import {
  prControlText as controlText,
  prOptionChip as optionChip,
  prOptionHeading as optionHeading,
  prOptionPopup as optionPopup,
  prOptionRow as optionRow,
  prOptionTrigger as optionTrigger,
  prViews,
  reviewDecisionMeta,
  stateBadgeMeta,
} from "./prState";
import type { PrController } from "./prController";

export function createPrDashboard(controller: PrController) {
  const {
    effectivePrSidebarCursor, prSidebarRowRefs, activeView, selectView, prs, activeRepos, repoFilter,
    props, activeRuleCount, visiblePrs, listOptions, stateFilter, authorFilter, ciFilter, includeMerged,
    statusOptions, statusCounts, checkOptions, authors, ownAuthorNames, groupBy, sortBy, listError,
    listScrolled, loadingList, listLoaded, groupedPrs, collapsedGroups, effectivePrCursorId, prRowRefs,
    selectPreview, watchBusy, toggleWatched,
  } = controller;

  const renderIndexSidebar = () => (
    <Scroll class="min-h-0 flex-1" scrollbar={false} contentClass="gap-3 px-1.5 py-2.5">
          <View class="gap-0.5">
            <Text class="px-2 pb-1 text-[10px] font-semibold uppercase tracking-[0.6px] text-dev-caption">Views</Text>
            {prViews.map((view) => {
              const rowKey = `view:${view.id}`;
              const rowCursor = () => isPaneFocused("sidebar") && effectivePrSidebarCursor() === rowKey;
              return (
              <Button embedded
                ref={(node) => { if (node) prSidebarRowRefs.set(rowKey, node); else prSidebarRowRefs.delete(rowKey); }}
                accessibilityLabel={`Filter PRs: ${view.id}`}
                selected={activeView().id === view.id}
                onPress={() => selectView(view)}
                class={`h-7 flex-row items-center gap-2 rounded-[9px] border px-2 hover:bg-dev-row-hover selected:bg-dev-row-selected ${
                  rowCursor() && activeView().id !== view.id ? "border-dev-cursor bg-dev-link/10" : "border-transparent"
                }`}
              >
                <Icon name={view.icon} size={12} color={view.color} />
                <Text class={`min-w-0 flex-1 line-clamp-1 text-[12px] ${activeView().id === view.id ? "font-medium text-dev-foreground" : "text-dev-secondary"}`}>
                  {view.label}
                </Text>
                <Text class="font-mono text-[10.5px] text-dev-caption">{prs().filter(view.matches).length}</Text>
              </Button>
              );
            })}
          </View>

          {activeRepos().length > 0 && (
            <View class="gap-0.5">
              <Text class="px-2 pb-1 text-[10px] font-semibold uppercase tracking-[0.6px] text-dev-caption">Repositories</Text>
              {activeRepos().map((repo) => {
                const active = repoFilter() === repo.workspaceRepoId;
                const count = prs().filter((p) => p.workspaceRepoId === repo.workspaceRepoId).length;
                const rowKey = `repo:${repo.workspaceRepoId}`;
                const rowCursor = () => isPaneFocused("sidebar") && effectivePrSidebarCursor() === rowKey;
                return (
                  <Button embedded
                    ref={(node) => { if (node) prSidebarRowRefs.set(rowKey, node); else prSidebarRowRefs.delete(rowKey); }}
                    accessibilityLabel={`Filter PR repo ${repo.repoName}`}
                    selected={active}
                    onPress={() => repoFilter.set(active ? "" : repo.workspaceRepoId)}
                    class={`h-7 flex-row items-center gap-2 rounded-[9px] border px-2 hover:bg-dev-row-hover selected:bg-dev-row-selected ${
                      rowCursor() && !active ? "border-dev-cursor bg-dev-link/10" : "border-transparent"
                    }`}
                  >
                    <Icon name="folder" size={12} color={active ? token("dev-link") : token("dev-caption")} />
                    <Text class={`min-w-0 flex-1 line-clamp-1 font-mono text-[11.5px] ${active ? "font-medium text-dev-foreground" : "text-dev-secondary"}`}>
                      {repo.repoName}
                    </Text>
                    <Text class="font-mono text-[10.5px] text-dev-caption">{count}</Text>
                  </Button>
                );
              })}
            </View>
          )}

          {props.onOpenWatchRules && (
            <View class="border-t border-dev-divider pt-2">
              <Button embedded
                ref={(node) => { if (node) prSidebarRowRefs.set("watch-rules", node); else prSidebarRowRefs.delete("watch-rules"); }}
                accessibilityLabel="Open PR watch rules"
                onPress={props.onOpenWatchRules}
                class={`h-7 flex-row items-center gap-2 rounded-lg border px-2 hover:bg-dev-hover ${
                  isPaneFocused("sidebar") && effectivePrSidebarCursor() === "watch-rules"
                    ? "border-dev-cursor bg-dev-link/10"
                    : "border-transparent"
                }`}
              >
                <Icon name="eye" size={12} color={token("dev-caption")} />
                <Text class="min-w-0 flex-1 text-[11.5px] text-dev-muted">
                  {activeRuleCount()} active watch {activeRuleCount() === 1 ? "rule" : "rules"}
                </Text>
                <Icon name="right" size={11} color={token("dev-caption")} />
              </Button>
            </View>
          )}
        </Scroll>
  );
  const renderPrDashboard = () => {
    return (
      <View
        ref={(node) => { controller.prListContainerRef = node; }}
        focusable
        onFocusIn={() => setActivePane("pr-list")}
        class="min-h-0 min-w-0 flex-1 bg-dev-canvas"
      >
        {/* Filter & grouping toolbar */}
        <View class="shrink-0 flex-row flex-wrap items-center justify-between gap-2 border-b border-dev-divider bg-dev-canvas px-4 py-2">
          <View class="min-w-0 max-w-full flex-row flex-wrap items-center gap-1.5">
            <View class="flex-row items-center gap-1.5 border-r border-dev-outline pr-2">
              <Text class="text-[12px] font-medium text-dev-foreground">{activeView().label}</Text>
              <Text class="font-mono text-[11px] text-dev-caption">{visiblePrs().length}</Text>
            </View>
            <Popover placement="bottom" align="start" offset={6}
              open={listOptions() === "filter"}
              onOpenChange={({ open }) => listOptions.set(open ? "filter" : null)}
              popupClass={optionPopup} popupStyle={{ ...glassStyle(), width: 256 }} popupMacos={popoverMacosProps}
              trigger={
                <Button embedded accessibilityLabel="Filter pull requests" selected={listOptions() === "filter"} class={optionTrigger}>
                  <Icon name="sliders" size={12} />
                  <Text class={listOptions() === "filter" ? "text-[11.5px] text-dev-foreground" : controlText}>Filter{stateFilter() !== "all" || authorFilter() || ciFilter() || !includeMerged() ? " •" : ""}</Text>
                </Button>
              }>
              <View class="gap-0.5 p-2">
                <Text class={optionHeading}>Status</Text>
                <View class="flex-row flex-wrap gap-y-0.5 pb-1.5">
                  {statusOptions().map((status) => (
                    <Button embedded accessibilityLabel={`Filter PR status: ${status}`} selected={stateFilter() === status}
                      class={`${optionChip} w-1/2 justify-start px-1.5`}
                      onPress={() => batch(() => {
                        if (activeView().id === "merged") activeView.set(prViews[0]);
                        if (status === "merged") includeMerged.set(true);
                        stateFilter.set(status);
                      })}>
                      <Text class={stateFilter() === status ? "text-[11px] text-dev-foreground" : controlText}>
                        {status === "all" ? "All" : `${status[0].toUpperCase()}${status.slice(1)} (${statusCounts()[status]})`}
                      </Text>
                    </Button>
                  ))}
                </View>
                <Text class={optionHeading}>CI Checks</Text>
                <View class="flex-row gap-1 pb-1.5">
                  {checkOptions().map((ci) => (
                    <Button embedded accessibilityLabel={`Filter PR checks: ${ci || "all"}`} class={`${optionChip} flex-1 justify-center`}
                      selected={ciFilter() === ci} onPress={() => ciFilter.set(ci)}>
                      <Text class={ciFilter() === ci ? "text-[11px] text-dev-foreground" : controlText}>{ci ? checkLabels[ci] : "All"}</Text>
                    </Button>
                  ))}
                </View>
                <Text class={optionHeading}>Author</Text>
                <Scroll class="max-h-[140px]" scrollbar={false}>
                  {["", ...authors()].map((author) => (
                    <Button embedded accessibilityLabel={`Filter PR author: ${author || "all"}`} class="h-[25px] flex-row items-center rounded-md px-1.5 hover:bg-dev-row-hover"
                      selected={authorFilter() === author} onPress={() => authorFilter.set(author)}>
                      <Text class={`min-w-0 flex-1 line-clamp-1 ${author ? "font-mono text-[11px]" : "text-[12px]"} ${authorFilter() === author ? "text-dev-foreground" : "text-dev-secondary"}`}>
                        {author ? `@${author}${ownAuthorNames().has(author) ? " (me)" : ""}` : "All authors"}
                      </Text>
                      {authorFilter() === author && <Icon name="check" size={11} />}
                    </Button>
                  ))}
                </Scroll>
                <Button embedded accessibilityLabel="Include merged pull requests" selected={includeMerged()}
                  class="mt-1.5 flex-row items-center border-t border-dev-outline px-1 pt-2"
                  onPress={() => batch(() => {
                    if (activeView().id === "merged") activeView.set(prViews[0]);
                    if (stateFilter() === "merged") stateFilter.set("all");
                    includeMerged.set(!includeMerged());
                  })}>
                  <Text class="flex-1 text-[11.5px] text-dev-body">Show merged ({statusCounts().merged})</Text>
                  <View class={`h-[13px] w-[23px] flex-row items-center rounded-full px-0.5 ${includeMerged() ? "justify-end bg-dev-link" : "bg-dev-outline"}`}>
                    <View class="h-[10px] w-[10px] rounded-full bg-dev-inverse" />
                  </View>
                </Button>
              </View>
            </Popover>
          </View>
          <Popover placement="bottom" align="end" offset={6}
            open={listOptions() === "view"}
            onOpenChange={({ open }) => listOptions.set(open ? "view" : null)}
            popupClass={optionPopup} popupStyle={{ ...glassStyle(), width: 228 }} popupMacos={popoverMacosProps}
            trigger={
              <Button embedded accessibilityLabel="View pull requests" selected={listOptions() === "view"} class={optionTrigger}>
                <Icon name="listView" size={12} />
                <Text class={listOptions() === "view" ? "text-[11.5px] text-dev-foreground" : controlText}>View</Text>
              </Button>
            }>
            <View class="p-2">
              <Text class={optionHeading}>Grouping</Text>
              {([["repo", "Repository", "folder"], ["status", "Status", "branch"], ["flat", "No grouping", "bubble"]] as const).map(([id, label, icon]) => (
                <Button embedded accessibilityLabel={`Group PRs: ${label}`} selected={groupBy() === id} class={optionRow} onPress={() => groupBy.set(id)}>
                  <Icon name={icon} size={11} />
                  <Text class={`flex-1 text-[11.5px] ${groupBy() === id ? "text-dev-foreground" : "text-dev-secondary"}`}>{label}</Text>
                  {groupBy() === id && <Icon name="check" size={11} />}
                </Button>
              ))}
              <View class="mt-2 border-t border-dev-outline pt-1">
                <Text class={optionHeading}>Ordering</Text>
                {([["recent", "Recently updated"], ["unresolved", "Most unresolved"], ["size", "Largest diff"]] as const).map(([id, label]) => (
                  <Button embedded accessibilityLabel={`Order PRs: ${label}`} selected={sortBy() === id} class={optionRow} onPress={() => sortBy.set(id)}>
                    <Text class={`flex-1 text-[11.5px] ${sortBy() === id ? "text-dev-foreground" : "text-dev-secondary"}`}>{label}</Text>
                    {sortBy() === id && <Icon name="check" size={11} />}
                  </Button>
                ))}
              </View>
            </View>
          </Popover>
        </View>

        {!!listError() && (
          <Text role="alert" class="border-b border-dev-negative/35 bg-dev-negative/10 px-4 py-2 text-[11.5px] text-dev-error">{listError()}</Text>
        )}

        <Scroll accessibilityLabel="Pull request list" class="min-h-0 flex-1"
          ref={(node) => { controller.listScroll = node; }}
          onScroll={({ offset }) => listScrolled.set(offset.y > 44)}>
          <View class="w-full">
            {visiblePrs().length === 0 ? (
              <View class="items-center gap-2 rounded-xl border border-dev-outline bg-dev-panel px-6 py-10">
                <Icon name="branch" size={20} color={token("dev-caption")} />
                <Text class="text-[12.5px] text-dev-muted">
                  {loadingList() && !listLoaded() ? "Loading pull requests…" : "No pull requests match these filters."}
                </Text>
              </View>
            ) : (
              groupedPrs().map((group) => {
                const unresolved = group.items.reduce((sum, pr) => sum + pr.unresolvedThreads, 0);
                const collapsed = () => !!collapsedGroups()[group.id];
                return (
                  <View>
                    {group.kind !== "flat" && (
                      <Button embedded
                        accessibilityLabel={`Toggle PR group ${group.title}`}
                        onPress={() => collapsedGroups.update((prev) => ({ ...prev, [group.id]: !prev[group.id] }))}
                        class="h-[33px] flex-row items-center gap-2 border-b border-dev-divider bg-dev-canvas px-4 hover:bg-dev-on-primary"
                      >
                        <Icon name={collapsed() ? "right" : "chevron"} size={11} color={token("dev-caption")} />
                        <Icon name={group.kind === "repo" ? "folder" : "branch"} size={12} color={token("dev-link")} />
                        <Text class="min-w-0 shrink line-clamp-1 text-[12px] font-medium text-dev-foreground">{group.title}</Text>
                        <Text class="font-mono text-[10px] text-dev-subtle">
                          {group.items.length}
                        </Text>
                        <View class="flex-1" />
                        {unresolved > 0 && <Text class="font-mono text-[11px] text-dev-caption">{unresolved} unresolved</Text>}
                      </Button>
                    )}

                    {!collapsed() && (
                      <View>
                        {group.items.map((pr) => {
                          const badge = stateBadgeMeta(pr.state, pr.isDraft);
                          const decision = reviewDecisionMeta(pr.reviewDecision);
                          const checks = parseChecks(pr.checksJson);
                          const rollup = checksRollup(checks);
                          const isCursor = () => effectivePrCursorId() === pr.pullRequestId;
                          return (
                            <View
                              ref={(node) => {
                                if (node) prRowRefs.set(pr.pullRequestId, node);
                                else prRowRefs.delete(pr.pullRequestId);
                              }}
                              class={`group min-h-[55px] min-w-0 flex-row flex-wrap items-center gap-2 border-b px-4 py-2 hover:bg-dev-row-hover ${isCursor() ? "border-dev-divider bg-dev-row-selected" : "border-dev-divider bg-dev-canvas"}`}
                            >
                              <Button embedded
                                accessibilityLabel={`Open PR #${pr.prNumber} ${pr.title}`}
                                selected={isCursor()}
                                onPress={() => selectPreview(pr.pullRequestId)}
                                class="min-w-[220px] flex-1 gap-1"
                              >
                                <View class="min-w-0 flex-row items-center gap-2">
                                  <View class="min-w-[56px] shrink-0 flex-row items-center gap-1" accessibilityLabel={badge.label}>
                                    <Icon name="branch" size={12} color={badge.color} />
                                    <Text class="font-mono text-[11px] text-dev-muted">#{pr.prNumber}</Text>
                                  </View>
                                  <Text class="min-w-0 shrink line-clamp-1 text-[13px] font-medium text-dev-foreground">
                                    {pr.title}
                                  </Text>
                                </View>

                                <View class="min-w-0 flex-row flex-wrap items-center gap-2 pl-16">
                                  {pr.author ? (
                                    <Text class="font-mono text-[11px] text-dev-caption">@{pr.author}</Text>
                                  ) : null}
                                  {pr.reviewRequested ? <Text class="text-[11px] text-dev-link">Review requested</Text> : decision && (
                                    <Text class="text-[11px] font-medium" style={{ color: decision.color }}>
                                      {decision.label}
                                    </Text>
                                  )}
                                  {pr.taskIds.length ? (
                                    <View class="flex-row items-center gap-1">
                                      <Text class="text-[11px] text-dev-positive">Linked task</Text>
                                    </View>
                                  ) : null}
                                  {pr.updatedAtMs ? (
                                    <Text class="font-mono text-[10.5px] text-dev-placeholder">
                                      · {formatRelativeTime(pr.updatedAtMs)}
                                    </Text>
                                  ) : null}
                                </View>
                              </Button>

                              <View class="min-w-0 flex-row flex-wrap items-center gap-2">
                                <View class="w-9 flex-row items-center justify-end gap-1">
                                  {pr.unresolvedThreads > 0
                                    ? <><Icon name="bubble" size={10} color={token("dev-caution")} /><Text accessibilityLabel={`${pr.unresolvedThreads} unresolved threads`} class="font-mono text-[11px] text-dev-caution">{pr.unresolvedThreads}</Text></>
                                    : <Text class="text-[11px] text-dev-subtle">—</Text>}
                                </View>
                                <View class="w-[76px] flex-row items-center justify-end gap-1">
                                  {rollup && (
                                    <>
                                      <Icon name={rollup === "passed" ? "check" : rollup === "failed" ? "close" : "refresh"} size={11} color={checkColors[rollup]} />
                                      <Text class="font-mono text-[11px]" style={{ color: rollup === "passed" ? token("dev-muted") : checkColors[rollup] }}>{checkLabels[rollup]}</Text>
                                    </>
                                  )}
                                </View>
                                <View class="min-w-[62px] items-end">
                                  <DiffTotals additions={pr.additions} deletions={pr.deletions} />
                                </View>
                                <Button iconOnly embedded
                                  accessibilityLabel={pr.watched ? `Unwatch PR #${pr.prNumber}` : `Watch PR #${pr.prNumber}`}
                                  selected={pr.watched}
                                  disabled={!!watchBusy()[pr.pullRequestId]}
                                  onPress={() => void toggleWatched(pr)}
                                  class="h-6 w-6 shrink-0 items-center justify-center rounded-md opacity-0 selected:opacity-100 group-hover:opacity-100 group-focus-within:opacity-100 hover:bg-dev-hover disabled:opacity-50"
                                >
                                  <Icon name="eye" size={13} color={pr.watched ? token("dev-link") : token("dev-subtle")} />
                                </Button>
                                {pr.url ? (
                                  <IconButton
                                    label={`Open PR #${pr.prNumber} on GitHub`}
                                    icon="externalLink"
                                    iconSize={11}
                                    class="h-6 w-6 opacity-0 group-hover:opacity-100 group-focus-within:opacity-100"
                                    onPress={() => void openUrl(pr.url).catch(() => {})}
                                  />
                                ) : null}
                              </View>
                            </View>
                          );
                        })}
                      </View>
                    )}
                  </View>
                );
              })
            )}
          </View>
        </Scroll>
      </View>
    );
  };

  return {
    renderIndexSidebar, renderPrDashboard,
  };
}
