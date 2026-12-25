import { View, cleanup, createMotion, reduceMotion, signal, type ViewRef } from "nsh";
import { Text } from "./fontScale";
import { Button } from "nsh/base";
import { Menu as DesktopMenu } from "nsh/desktop";
import { type ConversationSummaryDto, type SessionSummaryDto } from "devcroft-next/native";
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
      ? `border-transparent bg-[#ffffff1a] active:bg-[#ffffff24] ${colorTransitionClass}`
      : `border-transparent hover:bg-[#ffffff0f] active:bg-[#ffffff1a] ${colorTransitionClass}`;
export const actionMenuClass = `${glassPopupClass} w-[184px] gap-0.5 rounded-[12px] p-1`;
export const actionMenuItemClass = `min-h-7 flex-row items-center gap-2 rounded-md px-2 focus:bg-[#26262d] hover:bg-[#26262d] active:bg-[#31313a] ${colorTransitionClass}`;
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
  const remaining = props.completedAt + 650 - Date.now();
  const justFinished = signal(remaining > 0);
  if (remaining > 0) {
    const timer = setTimeout(() => justFinished.set(false), Math.min(650, remaining));
    cleanup(() => clearTimeout(timer));
  }
  const motion = reduceMotion() ? null : createMotion({ enter: "popIn" });
  return (
    <View style={reduceMotion() || !motion ? undefined : motion.style}>
      {justFinished() ? <Icon name="checkCircle" size={13} color="#54d9a3" />
        : <Icon name="mail" size={13} color="#34d399" />}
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
  onRename?: () => void;
  onArchive?: () => void;
  onDelete?: () => void;
}) {
  const hasHoverActions = () => !!(props.onRename || props.onArchive || props.onDelete);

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
          t.cleanupPhase === "active" && { label: "Rename", onSelect: props.onRename },
          t.cleanupPhase === "active" && { label: "Archive", onSelect: props.onArchive },
          { label: "Delete", onSelect: props.onDelete },
        ], pagePosition);
      }}
      class={`group relative min-w-0 gap-0.5 rounded-[10px] border px-[9px] py-1.5 ${
        props.cursor
          ? "border-dev-cursor bg-dev-cursor-fill"
          : props.selected
            ? "border-transparent bg-[#ffffff1c]"
            : "border-transparent hover:bg-[#ffffff0c]"
      }`}
    >
      {!props.selected && !props.cursor && props.unread && (
        <View
          accessibilityElementsHidden
          class="absolute bottom-2 left-0 top-2 w-[2px] rounded-full bg-[#34d399aa]"
        />
      )}
      <View class="relative min-h-5 flex-row items-start gap-1.5">
        <Button
          accessibilityLabel={props.entry.title}
          accessibilityHint={props.hasUncommittedChanges
            ? `${sidebarSessionStatusLabels[props.status]}. Uncommitted changes.`
            : sidebarSessionStatusLabels[props.status]}
          selected={props.selected}
          onPress={props.onPress}
          class="min-w-0 flex-1 flex-row items-start gap-1.5"
        >
          <Text
            class={`min-w-0 flex-1 truncate text-[12.5px] leading-[17px] ${
              emphasized() ? "font-medium text-[#f4f4f8]"
                : quiet() ? "text-[#d3d4dc] group-hover:text-dev-foreground" : "text-[#dcdce6]"
            }`}
          >
            {props.entry.title}
          </Text>
          {!quiet() && (
            <View accessibilityElementsHidden class="h-[17px] w-3 shrink-0 items-center justify-center">
              {props.status === "running" ? (
                <Spinner size={10} color={runningColor} label={sidebarSessionStatusLabels[props.status]} />
              ) : props.status === "attention" ? (
                <Icon name="alert" size={12} color="#d9a441" />
              ) : props.status === "unread" ? (
                <UnreadResult completedAt={props.completedAt} />
              ) : props.status === "approval" ? (
                <Spinner size={10} color="#fbbf24" />
              ) : props.status === "failed" ? (
                <Icon name="failed" size={12} color="#e47b80" />
              ) : (
                <Icon name="pause" size={11} color="#cf996a" />
              )}
            </View>
          )}
        </Button>

        <Text class={`shrink-0 font-mono text-[10px] tabular-nums ${
          emphasized() ? "text-dev-muted" : "text-dev-caption"
        } ${hasHoverActions() ? "group-hover:opacity-0" : ""}`}>
          {props.timestamp}
        </Text>

        {hasHoverActions() && (
          <View class="pointer-events-none absolute right-0 top-0 flex-row items-center gap-0.5 rounded-md bg-[#18181de6] pl-1 opacity-0 group-hover:pointer-events-auto group-hover:opacity-100">
            {props.onToggleRead && (
              <Button accessibilityLabel={props.unread ? "Mark as read" : "Mark as unread"}
                onPress={props.onToggleRead} class="h-5 w-5 items-center justify-center rounded hover:bg-[#24242e]">
                <Icon name={props.unread ? "eye" : "mail"} size={12} color="#9ba5b5" />
              </Button>
            )}
            {props.onRename && session().cleanupPhase === "active" && (
              <Button
                accessibilityLabel={`Rename ${props.entry.title}`}
                onPress={props.onRename}
                class="h-5 w-5 items-center justify-center rounded hover:bg-[#24242e]"
              >
                <Icon name="edit" size={11} color="#8e8e9c" />
              </Button>
            )}
            {props.onArchive && session().cleanupPhase === "active" && (
              <Button
                accessibilityLabel={`Archive ${props.entry.title}`}
                onPress={props.onArchive}
                class="h-5 w-5 items-center justify-center rounded hover:bg-[#24242e]"
              >
                <Icon name="archive" size={11} color="#8e8e9c" />
              </Button>
            )}
            {props.onDelete && (
              <Button
                accessibilityLabel={`Delete ${props.entry.title}`}
                onPress={props.onDelete}
                class="h-5 w-5 items-center justify-center rounded hover:bg-[#2d1a1d]"
              >
                <Icon name="trash" size={11} color="#9a8286" />
              </Button>
            )}
          </View>
        )}
      </View>

      {(secondaryNote() || props.hasUncommittedChanges) && (
        <Button
          accessibilityLabel={`Open ${props.entry.title}`}
          selected={props.selected}
          onPress={props.onPress}
          class="min-w-0 flex-row items-center gap-1.5"
        >
          {(() => {
            const secondary = secondaryNote();
            return secondary && (
              <Text class={`shrink-0 font-mono text-[10.5px] ${secondary.tone === "warn" ? "text-[#eab854]" : "text-dev-caption"}`}>
                {secondary.text}
              </Text>
            );
          })()}
          {secondaryNote() && props.hasUncommittedChanges && <Text class="text-[10px] text-dev-placeholder">·</Text>}
          {props.hasUncommittedChanges && (
            <View class="min-w-0 flex-row items-center gap-1">
              <View accessibilityElementsHidden class="h-[5px] w-[5px] shrink-0 rounded-full bg-[#c58d35]" />
              <Text class="min-w-0 shrink line-clamp-1 font-mono text-[10.5px] text-dev-caption">uncommitted changes</Text>
            </View>
          )}
        </Button>
      )}
    </View>
  );
}
