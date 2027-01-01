import { token, View } from "nsh";
import { focusPane, paneBorderStyle } from "./navigation/paneRegistry";
import { Text, Input } from "./fontScale";
import { MenuButton, Button } from "../ui";
import {
  Icon,
  IconButton,
  glassControlStyle,
  headerIconButtonClass,
  headerPillButtonClass,
  sidebarFilterClass,
  type CenterHeaderSlot,
  type RightPaneSlot,
  type SidebarSlot,
} from "./workspaceUI";
import { prControlText as controlText } from "./pr/prState";
import { createPrController, type PullRequestViewProps } from "./pr/prController";
import { createPrDiffAnnotations } from "./pr/PrDiffAnnotations";
import { createPrReviewDiff } from "./pr/PrReviewDiff";
import { createPrInspectorPane } from "./pr/PrInspectorPane";
import { createPrDashboard } from "./pr/PrDashboard";
import { createPrReviewChat } from "./pr/PrReviewChat";
export { createPrTabState, type PullRequestTarget } from "./pr/prState";

export function createPullRequestView(props: PullRequestViewProps) {
  const controller = createPrController(props);
  const {
    selectedPrId, resetReview, syncing, syncWorkspacePrs, reviewScrolled, selectedPr,
    listScrolled, chatDocked, setChatOpen, diff, fileSearchOpen, fileSearch, search,
  } = controller;

  const prDiffAnnotations = createPrDiffAnnotations(controller);
  const { renderFileNavigator, renderReview } = createPrReviewDiff(controller, prDiffAnnotations);
  const { PrInspector } = createPrInspectorPane(controller);
  const { renderIndexSidebar, renderPrDashboard } = createPrDashboard(controller);
  const { renderChat } = createPrReviewChat(controller);

  const centerHeaderSlot: CenterHeaderSlot = {
    sidebarToggleLabel: () => (selectedPrId()
      ? { hide: "Hide changed files", show: "Show changed files" }
      : { hide: "Hide pull request views", show: "Show pull request views" }),
    primary: () => () => selectedPrId() ? (
      <Button embedded accessibilityLabel="Back to pull requests" onPress={() => {
        resetReview("");
        focusPane("pr-list");
      }} class={headerPillButtonClass} style={glassControlStyle()}>
        <Icon name="arrowLeft" size={12} /><Text class={controlText}>All PRs</Text>
      </Button>
    ) : props.onAddPullRequest && (
      <Button embedded accessibilityLabel="Add PR" onPress={props.onAddPullRequest} class={headerPillButtonClass} style={glassControlStyle()}>
        <Icon name="plus" size={12} /><Text class="text-[12px] font-medium text-dev-foreground">Add PR</Text>
      </Button>
    ),
    utilities: () => () => !selectedPrId() && (
      <MenuButton accessibilityLabel="Pull request actions" class={headerIconButtonClass} style={glassControlStyle()}
        items={[{ id: "sync", label: syncing() ? "Syncing…" : "Sync pull requests" }, { id: "rules", label: "Watch Rules" }]}
        onSelect={({ id }) => id === "sync" ? void syncWorkspacePrs() : props.onOpenWatchRules?.()}>
        <Icon name="more" size={15} />
      </MenuButton>
    ),
    scrolledTitle: () => selectedPrId()
      ? reviewScrolled() && selectedPr() ? `#${selectedPr()!.prNumber} ${selectedPr()!.title}` : undefined
      : listScrolled() ? `Pull Requests · ${props.workspace.summary.name}` : undefined,
    scrollToTop: () => (selectedPrId() ? controller.diffScroll : controller.listScroll)?.scrollTo({ y: 0, animated: true }),
  };

  const rightPaneSlot: RightPaneSlot = {
    available: () => !selectedPrId() || !!selectedPr(),
    label: () => selectedPrId() ? "PR review chat" : "Pull request inspector",
    header: () => () => {
      if (!selectedPrId()) return (
        <>
          <Text class="flex-1 text-[13px] font-semibold text-dev-foreground">Pull Request</Text>
          {!chatDocked() && <IconButton label="Close PR inspector" icon="close" onPress={() => setChatOpen(false)} />}
        </>
      );
      const pr = selectedPr();
      if (!pr) return null;
      return (
        <>
          <Icon name="spark" size={13} color={token("dev-violet")} />
          <Text class="min-w-0 flex-1 line-clamp-1 text-[12px] font-medium text-dev-foreground">PR #{pr.prNumber} Review</Text>
          <Text class="font-mono text-[10.5px] text-dev-caption">{diff()?.files.length ?? 0} files</Text>
          {!chatDocked() && (
            <IconButton label="Hide PR review chat" icon="panelRight" iconSize={13} class="h-6 w-6" onPress={() => setChatOpen(false)} />
          )}
        </>
      );
    },
    render: () => () => selectedPrId() ? renderChat() : <PrInspector />,
  };

  const sidebarSlot: SidebarSlot = {
    pane: () => (selectedPrId() ? "diff-files" : "sidebar"),
    searchAction: () => () => selectedPrId() ? (
      <View class="h-9 flex-row items-center justify-between px-3">
        <Text class="text-[11px] font-semibold tracking-[0.8px] text-dev-muted">PR #{selectedPr()?.prNumber}</Text>
        <IconButton label="Search changed files" icon="search" selected={fileSearchOpen()} onPress={() => {
          if (fileSearchOpen()) fileSearch.set("");
          fileSearchOpen.update((open) => !open);
        }} />
      </View>
    ) : (
      <View class="shrink-0 flex-row px-2 pb-2 pt-0.5">
            <View class={sidebarFilterClass}>
              <Icon name="search" size={12} color={token("dev-caption")} />
              <Input
                ref={(node) => { controller.prSearchInput = node; }}
                accessibilityLabel="Search pull requests"
                value={search()}
                onChange={({ value }) => search.set(value)}
                placeholder="Filter pull requests…"
                autoCorrect={false}
                autoCapitalize="none"
                class="h-full min-w-0 flex-1 text-[11.5px] text-dev-foreground placeholder:text-dev-caption"
              />
              {search() ? (
                <IconButton label="Clear PR search" icon="close" iconSize={10} class="h-5 w-5" onPress={() => search.set("")} />
              ) : <Text class="font-mono text-[10px] text-dev-placeholder">⌘F</Text>}
            </View>
      </View>
    ),
    render: () => () => selectedPrId() ? renderFileNavigator() : renderIndexSidebar(),
  };

  return { sidebar: sidebarSlot, header: centerHeaderSlot, inspector: rightPaneSlot, render: () => (
    <View
      class="relative min-h-0 min-w-0 flex-1 border border-transparent bg-dev-canvas"
      style={paneBorderStyle(selectedPrId() ? "pr-diff" : "pr-list")}
    >
      {selectedPrId() ? renderReview() : renderPrDashboard()}
    </View>
  ) };
}
