import { token, View, effect, createMotion, reduceMotion, signal, type ViewRef } from "nsh";
import { Text } from "./fontScale";
import { Button } from "../ui";
import { Menu as DesktopMenu } from "nsh/desktop";
import type { ConversationSummaryDto, SessionSummaryDto } from "devcroft/native";
import { Tooltip } from "../ui/Overlay";
import { colorTransitionClass } from "../ui/motion";
import { Icon, Spinner, runningColor, glassPopupClass, headerIconButtonClass } from "./workspaceUI";

export type SidebarEntry = { id: string; title: string; updatedAtMs: number; session: SessionSummaryDto };

export function sidebarSessionStatus(session: SessionSummaryDto, unread: boolean) {
  if (session.cleanupPhase === "archived") return "archived";
  if (session.uncertainCount || session.blockerCount) return "attention";
  if (session.pendingApprovalCount) return "approval";
  if (session.checkoutFailedCount) return "attention";
  if (session.runningThreadCount) return "running";
  if (unread) return "unread";
  switch (session.latestAttemptStatus) {
    case "completed": return "completed";
    case "failed": return "failed";
    case "cancelled":
    case "interrupted": return "interrupted";
    default: return "inactive";
  }
}

type SidebarSessionStatus = ReturnType<typeof sidebarSessionStatus>;

const sidebarSessionStatusLabels: Record<SidebarSessionStatus, string> = {
  approval: "Waiting for approval",
  attention: "Needs attention",
  running: "Agent running",
  unread: "Unread agent result",
  completed: "Turn completed",
  failed: "Turn failed",
  interrupted: "Turn interrupted",
  inactive: "Inactive",
  archived: "Archived",
};

export const hasLiveCheckout = (session: SessionSummaryDto) =>
  session.checkoutReadyCount > 0 && session.cleanupPhase === "active";

export const sidebarRowBase = "min-w-0 gap-0.5 rounded-[10px] border px-2.5 py-1.5 focus-visible:border-dev-focus";
export const sidebarRowTone = (selected: boolean, cursor: boolean) =>
  cursor
    ? `border-dev-cursor bg-dev-cursor-fill ${colorTransitionClass}`
    : selected
      ? `border-transparent bg-dev-row-selected active:bg-dev-row-selected ${colorTransitionClass}`
      : `border-transparent hover:bg-dev-row-hover active:bg-dev-row-selected ${colorTransitionClass}`;
export const actionMenuClass = `${glassPopupClass} w-[184px] gap-0.5 rounded-[12px] p-1`;
export const actionMenuItemClass = `min-h-7 flex-row items-center gap-2 rounded-md px-2 focus:bg-dev-hover hover:bg-dev-hover active:bg-dev-selected ${colorTransitionClass}`;
export const windowActionButtonClass = headerIconButtonClass;

export function conversationTitle(conversation: ConversationSummaryDto) {
  switch (conversation.kind) {
    case "session_main": return "Main";
    case "session_child": return conversation.title || "Child thread";
    case "session_review": return conversation.title || "Review";
    default: return conversation.title || "Conversation";
  }
}

function UnreadResult(props: { completedAt: number }) {
  const justFinished = signal(false);
  effect(() => {
    const remaining = props.completedAt + 650 - Date.now();
    justFinished.set(remaining > 0);
    if (remaining <= 0) return;
    const timer = setTimeout(() => justFinished.set(false), Math.min(650, remaining));
    return () => clearTimeout(timer);
  });
  const motion = createMotion();
  effect(() => {
    if (!reduceMotion()) void motion.play("popIn");
    return () => motion.reset();
  });
  return (
    <View style={reduceMotion() ? undefined : motion.style}>
      {justFinished() ? <Icon name="checkCircle" size={13} color={token("dev-positive")} />
        : <Icon name="mail" size={13} color={token("dev-positive")} />}
    </View>
  );
}

export function SidebarConversationRow(props: {
  entry: SidebarEntry;
  timestamp: string;
  selected: boolean;
  cursor?: boolean;
  status: SidebarSessionStatus;
  hasUncommittedChanges: boolean;
  rowRef?: (node: ViewRef | undefined) => void;
  clipRef?: () => ViewRef | undefined;
  onPress: () => void;
  onSecondary?: () => void;
  onToggleRead?: () => void;
  unread: boolean;
  completedAt: number;
  onTogglePin?: () => void;
  onRename?: () => void;
  onArchive?: () => void;
  onDelete?: () => void;
}) {
  const hasHoverActions = () => !!(props.onTogglePin || props.onRename || props.onArchive || props.onDelete);

  const session = () => props.entry.session;
  const secondaryNote = (): { text: string; tone: "warn" | "muted" } | null => {
    const t = session();
    if (t.uncertainCount > 0) return { text: "uncertain", tone: "warn" };
    if (t.blockerCount > 0) {
      return { text: `${t.blockerCount} ${t.blockerCount === 1 ? "blocker" : "blockers"}`, tone: "warn" };
    }
    if (t.pendingApprovalCount > 0) {
      return { text: `${t.pendingApprovalCount} ${t.pendingApprovalCount === 1 ? "approval" : "approvals"}`, tone: "warn" };
    }
    if (t.checkoutFailedCount > 0) return { text: "checkout failed", tone: "warn" };
    if (t.cleanupPhase === "archived") return { text: "archived", tone: "muted" };
    return null;
  };
  const prIndicator = () => {
    switch (session().openPrStatus) {
      case "changes_requested": return { label: "Pull request changes requested", color: token("dev-caution") };
      case "open": return { label: "Open pull request", color: token("dev-positive") };
      case "draft": return { label: "Draft pull request", color: token("dev-muted") };
    }
  };
  const emphasized = () => props.selected || props.status === "unread";
  const quiet = () => props.status === "completed" || props.status === "inactive" || props.status === "archived";

  return (
    <View
      ref={props.rowRef}
      style={{ borderCurve: "continuous" }}
      onContextMenu={({ pagePosition }) => {
        const t = session();
        void DesktopMenu.popup([
          props.onToggleRead && { label: props.unread ? "Mark as read" : "Mark as unread", onSelect: props.onToggleRead },
          t.cleanupPhase === "active" && props.onTogglePin && { label: t.pinned ? "Unpin" : "Pin", onSelect: props.onTogglePin },
          t.cleanupPhase === "active" && { label: "Rename", onSelect: props.onRename },
          t.cleanupPhase === "active" && { label: "Archive", onSelect: props.onArchive },
          { label: "Delete", onSelect: props.onDelete },
        ], pagePosition);
      }}
      class={`group relative min-w-0 rounded-[10px] border ${
        props.cursor
          ? "border-dev-cursor bg-dev-cursor-fill"
          : props.selected
            ? "border-transparent bg-dev-row-selected"
            : "border-transparent hover:bg-dev-row-hover"
      }`}
    >
      {!props.selected && !props.cursor && props.unread && (
        <View
          accessibilityElementsHidden
          class="pointer-events-none absolute bottom-2 left-0 top-2 w-[2px] rounded-full bg-dev-positive/70"
        />
      )}
      <Button embedded
        accessibilityLabel={props.entry.title}
        accessibilityHint={[
          sidebarSessionStatusLabels[props.status],
          props.hasUncommittedChanges && "Uncommitted changes",
          prIndicator()?.label,
        ].filter(Boolean).join(". ")}
        selected={props.selected}
        onPress={props.onPress}
        class="min-w-0 w-full gap-0.5 rounded-[10px] px-[9px] py-1.5"
      >
        <View class="min-h-5 w-full flex-row items-start gap-1.5">
          <Text
            class={`min-w-0 flex-1 truncate text-[12.5px] leading-[17px] ${
              emphasized() ? "font-medium text-dev-foreground"
                : quiet() ? "text-dev-secondary group-hover:text-dev-foreground" : "text-dev-body"
            }`}
          >
            {props.entry.title}
          </Text>
          {!quiet() && (
            <View accessibilityElementsHidden class="h-[17px] w-3 shrink-0 items-center justify-center">
              {props.status === "running" ? (
                <Spinner size={10} color={runningColor()} label={sidebarSessionStatusLabels[props.status]} />
              ) : props.status === "attention" ? (
                <Icon name="alert" size={12} color={token("dev-caution")} />
              ) : props.status === "unread" ? (
                <UnreadResult completedAt={props.completedAt} />
              ) : props.status === "approval" ? (
                <Spinner size={10} color={token("dev-caution")} />
              ) : props.status === "failed" ? (
                <Icon name="failed" size={12} color={token("dev-negative")} />
              ) : (
                <Icon name="pause" size={11} color={token("dev-caution")} />
              )}
            </View>
          )}
          {prIndicator() && (
            <View accessibilityElementsHidden class="h-[17px] w-3 shrink-0 items-center justify-center">
              <Icon name="branch" size={12} color={prIndicator()?.color} />
            </View>
          )}
          <Text class={`shrink-0 font-mono text-[10px] tabular-nums ${
            emphasized() ? "text-dev-muted" : "text-dev-caption"
          } ${hasHoverActions() ? "group-hover:opacity-0" : ""}`}>
            {props.timestamp}
          </Text>
        </View>

        {(secondaryNote() || props.hasUncommittedChanges) && (
          <View class="min-w-0 w-full flex-row items-center gap-1.5">
            {(() => {
              const secondary = secondaryNote();
              return secondary && (
                <Text class={`shrink-0 font-mono text-[10.5px] ${secondary.tone === "warn" ? "text-dev-caution" : "text-dev-caption"}`}>
                  {secondary.text}
                </Text>
              );
            })()}
            {secondaryNote() && props.hasUncommittedChanges && <Text class="text-[10px] text-dev-placeholder">·</Text>}
            {props.hasUncommittedChanges && (
              <View class="min-w-0 flex-row items-center gap-1">
                <View accessibilityElementsHidden class="h-[5px] w-[5px] shrink-0 rounded-full bg-dev-caution" />
                <Text class="min-w-0 shrink line-clamp-1 font-mono text-[10.5px] text-dev-caption">uncommitted changes</Text>
              </View>
            )}
          </View>
        )}
      </Button>

      {hasHoverActions() && (
        <View class="pointer-events-none absolute right-[9px] top-1.5 z-10 flex-row items-center gap-0.5 rounded-md bg-dev-panel pl-1 opacity-0 group-hover:pointer-events-auto group-hover:opacity-100 group-focus-within:pointer-events-auto group-focus-within:opacity-100">
          {props.onToggleRead && (
            <Button iconOnly embedded accessibilityLabel={props.unread ? "Mark as read" : "Mark as unread"}
              onPress={props.onToggleRead} class="h-5 w-5 items-center justify-center rounded hover:bg-dev-hover">
              <Icon name={props.unread ? "eye" : "mail"} size={12} color={token("dev-link")} />
            </Button>
          )}
          {props.onTogglePin && session().cleanupPhase === "active" && (
            <Button embedded
              accessibilityLabel={`${session().pinned ? "Unpin" : "Pin"} ${props.entry.title}`}
              tooltip={<Tooltip><Text class="text-xs text-foreground">{session().pinned ? "Unpin session" : "Pin session"}</Text></Tooltip>}
              onPress={props.onTogglePin}
              class="h-5 w-5 items-center justify-center rounded hover:bg-dev-hover active:bg-dev-row-selected focus-visible:outline-2 focus-visible:outline-ring"
            >
              <Icon name="pin" size={12} color={token(session().pinned ? "dev-link" : "dev-muted")} />
            </Button>
          )}
          {props.onRename && session().cleanupPhase === "active" && (
            <Button iconOnly embedded
              accessibilityLabel={`Rename ${props.entry.title}`}
              onPress={props.onRename}
              class="h-5 w-5 items-center justify-center rounded hover:bg-dev-hover"
            >
              <Icon name="edit" size={11} color={token("dev-muted")} />
            </Button>
          )}
          {props.onArchive && session().cleanupPhase === "active" && (
            <Button iconOnly embedded
              accessibilityLabel={`Archive ${props.entry.title}`}
              onPress={props.onArchive}
              class="h-5 w-5 items-center justify-center rounded hover:bg-dev-hover"
            >
              <Icon name="archive" size={11} color={token("dev-muted")} />
            </Button>
          )}
          {props.onDelete && (
            <Button iconOnly embedded
              accessibilityLabel={`Delete ${props.entry.title}`}
              onPress={props.onDelete}
              class="h-5 w-5 items-center justify-center rounded hover:bg-dev-negative/16"
            >
              <Icon name="trash" size={11} color={token("dev-negative")} />
            </Button>
          )}
        </View>
      )}
    </View>
  );
}

export function activityBuckets<T>(today: Date, includePreviousWeek = true) {
  const midnight = (daysAgo: number) => new Date(today.getFullYear(), today.getMonth(), today.getDate() - daysAgo).getTime();
  return [
    { label: "Today", since: midnight(0), items: [] as T[] },
    { label: "Yesterday", since: midnight(1), items: [] as T[] },
    ...(includePreviousWeek ? [{ label: "Previous 7 Days", since: midnight(7), items: [] as T[] }] : []),
    { label: "Older", since: -Infinity, items: [] as T[] },
  ];
}
