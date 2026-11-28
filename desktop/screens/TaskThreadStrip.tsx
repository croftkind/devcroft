import { Scroll, Text, View } from "nsh";
import { Button, Menu, MenuItem } from "nsh/base";
import type {
  ConversationSummaryDto,
  ProviderInstanceDto,
  TaskDto,
} from "devcroft-next/native";
import {
  buildReviewRepoPills,
  primaryReviewShortSha,
  providerBadgeLabel,
  threadStatusMeta,
} from "./threadUiHelpers";
import { Icon, StatusDot, workspaceSurfaceClass } from "./workspaceUI";

function ThreadPill(props: {
  label: string;
  accessibilityLabel: string;
  summary?: ConversationSummaryDto | null;
  selected: boolean;
  suffix?: string;
  isReview?: boolean;
  stale?: boolean;
  onPress: () => void;
}) {
  const status = () => threadStatusMeta(props.summary);
  const queued = () => props.summary?.queuedCount ?? 0;

  return (
    <Button
      accessibilityLabel={props.accessibilityLabel}
      selected={props.selected}
      onPress={props.onPress}
      class="h-7 shrink-0 flex-row items-center gap-1.5 rounded-lg border border-[#2a2a33] bg-[#141419] px-2.5 hover:bg-[#1d1d25] selected:border-[#4b5a80] selected:bg-[#1a2133] focus-visible:border-[#729ce3]"
    >
      {props.isReview ? (
        <Icon name="shield" size={11} color={props.stale ? "#f0b649" : "#a78bfa"} />
      ) : status().tone === "done" ? (
        <Icon name="check" size={11} color={status().dotColor} />
      ) : (
        <StatusDot color={status().dotColor} />
      )}
      <Text
        class={`max-w-[180px] line-clamp-1 text-[11.5px] ${
          props.selected ? "font-semibold text-[#f1f1f7]" : "font-medium text-[#c8c8d4]"
        }`}
      >
        {props.label}
      </Text>
      {props.suffix ? (
        <Text class={`shrink-0 font-mono text-[10px] ${props.stale ? "text-[#f0c878]" : "text-[#868696]"}`}>
          {props.suffix}
        </Text>
      ) : null}
      {queued() > 0 ? (
        <Text class="shrink-0 rounded border border-[#6e5225] bg-[#2a1f10] px-1 font-mono text-[9.5px] text-[#f6cf84]">
          {queued()} queued
        </Text>
      ) : null}
    </Button>
  );
}

export function TaskThreadStrip(props: {
  task: TaskDto;
  mainSummary?: ConversationSummaryDto | null;
  activeConversationId: string;
  instances: readonly ProviderInstanceDto[];
  hasAlternateProvider: boolean;
  onSelectConversation: (conversationId: string) => void;
  onNewChild: () => void;
  onNewChildAlternateProvider: () => void;
  onStartReview: () => void;
}) {
  const children = () => props.task.childConversations;
  const reviews = () => props.task.reviewConversations;

  if (children().length === 0 && reviews().length === 0) {
    return null;
  }

  return (
    <View
      accessibilityLabel="Task thread strip"
      class="h-10 shrink-0 flex-row items-center gap-1.5 border-b border-[#222229] bg-[#0f0f13] px-3"
    >
      <ThreadPill
        label="Main"
        accessibilityLabel="Thread pill: Main"
        summary={props.mainSummary}
        selected={props.activeConversationId === props.task.mainConversationId}
        onPress={() => props.onSelectConversation(props.task.mainConversationId)}
      />

      <View class="mx-0.5 h-4 w-[1px] shrink-0 bg-[#282832]" />

      <Scroll
        horizontal
        scrollbar={false}
        class="min-w-0 flex-1"
        contentClass="flex-row items-center gap-1.5"
      >
        {children().map((child) => {
          const provider = providerBadgeLabel(child.providerInstanceId, props.instances);
          const displayTitle = child.title || "Child";
          const label = displayTitle.toLowerCase().startsWith("child") ? displayTitle : `Child: ${displayTitle}`;
          return (
            <ThreadPill
              label={label}
              accessibilityLabel={`Thread pill: ${displayTitle}`}
              summary={child}
              selected={props.activeConversationId === child.conversationId}
              suffix={provider ? `(${provider.name})` : undefined}
              onPress={() => props.onSelectConversation(child.conversationId)}
            />
          );
        })}

        {reviews().map((review) => {
          const pills = buildReviewRepoPills(review.pinnedRefsJson, props.task.repos, true);
          const sha = primaryReviewShortSha(review.pinnedRefsJson, props.task.repos);
          const stale = pills.some((pill) => pill.stale);
          const displayTitle = review.title || "Review";
          return (
            <ThreadPill
              label={displayTitle}
              accessibilityLabel={`Thread pill: ${displayTitle}`}
              summary={review}
              selected={props.activeConversationId === review.conversationId}
              suffix={sha ? `· ${sha}` : undefined}
              isReview
              stale={stale}
              onPress={() => props.onSelectConversation(review.conversationId)}
            />
          );
        })}
      </Scroll>

      <Menu
        placement="bottom"
        align="end"
        offset={4}
        popupClass={`${workspaceSurfaceClass} w-[236px] gap-0.5 rounded-xl p-1 shadow-xl`}
        trigger={
          <View
            role="button"
            accessibilityLabel="Add task thread"
            class="h-7 w-7 shrink-0 items-center justify-center rounded-lg border border-[#2c2c35] bg-[#16161d] hover:bg-[#22222c] focus-visible:border-[#729ce3]"
          >
            <Icon name="plus" size={12} color="#d4d4de" />
          </View>
        }
      >
        <MenuItem
          accessibilityLabel="Add child thread"
          class="flex-row items-center gap-2 rounded-lg px-2.5 py-2 hover:bg-[#22222a] focus:bg-[#22222a]"
          onSelect={props.onNewChild}
        >
          <Icon name="chip" size={13} color="#7ea9f4" />
          <View class="min-w-0 flex-1">
            <Text class="text-[12px] font-medium text-[#ededf2]">New Child Thread</Text>
            <Text class="text-[10px] text-[#8c8c9a]">Parallel scoped work</Text>
          </View>
        </MenuItem>
        {props.hasAlternateProvider && (
          <MenuItem
            accessibilityLabel="Add child with another provider"
            class="flex-row items-center gap-2 rounded-lg px-2.5 py-2 hover:bg-[#22222a] focus:bg-[#22222a]"
            onSelect={props.onNewChildAlternateProvider}
          >
            <Icon name="spark" size={13} color="#44c797" />
            <View class="min-w-0 flex-1">
              <Text class="text-[12px] font-medium text-[#ededf2]">Child with another provider</Text>
              <Text class="text-[10px] text-[#8c8c9a]">Cross-provider delegation</Text>
            </View>
          </MenuItem>
        )}
        <MenuItem
          accessibilityLabel="Start review from strip"
          class="flex-row items-center gap-2 rounded-lg px-2.5 py-2 hover:bg-[#22222a] focus:bg-[#22222a]"
          onSelect={props.onStartReview}
        >
          <Icon name="shield" size={13} color="#a78bfa" />
          <View class="min-w-0 flex-1">
            <Text class="text-[12px] font-medium text-[#ededf2]">Start Independent Review</Text>
            <Text class="text-[10px] text-[#8c8c9a]">Fresh disposable snapshot</Text>
          </View>
        </MenuItem>
      </Menu>
    </View>
  );
}
