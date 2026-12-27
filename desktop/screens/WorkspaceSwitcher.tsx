import { token, View, effect, keymap, signal } from "nsh";
import { Text } from "./fontScale";
import { Menu, MenuItem, MenuSeparator } from "nsh/base";
import type { ProfileDto, WorkspaceSummaryDto } from "devcroft/native";
import { workspaceAccentColor, workspaceInitials } from "./hostUtils";
import { registerShortcutScope, type StatusBarShortcut } from "./navigation/navigationStore";
import { Icon, StatusDot, WorkspaceBadge, WorkspaceMark, glassControlClass, glassControlStyle, glassPopupClass, glassStyle, popupMacosProps, type IconName } from "./workspaceUI";
import { popupMotionProps } from "../ui/motion";

const newWorkspaceShortcut = "shift+w";
const actionRow = "min-w-0 flex-row items-center gap-1.5 rounded-md px-1.5 focus:bg-dev-selected hover:bg-dev-selected";
const sectionTitle = "text-[10px] font-semibold uppercase tracking-[0.8px] text-dev-subtle";

export function WorkspaceSwitcher(props: {
  openState: ReturnType<typeof signal<boolean>>;
  inToolbar?: boolean;
  workspace: WorkspaceSummaryDto | null;
  workspaces: WorkspaceSummaryDto[];
  profiles: ProfileDto[];
  onSelect: (workspaceId: string) => void;
  onNew: () => void;
  onSettings: () => void;
  onGlobalSettings: () => void;
  destinations: readonly { label: string; description: string; icon: IconName; onSelect: () => void }[];
}) {
  const open = props.openState;
  const createWorkspace = () => {
    open.set(false);
    props.onNew();
  };
  effect(() => {
    if (!open()) return;
    const unbindKeys = keymap.bind({
      [newWorkspaceShortcut]: createWorkspace,
      ",": () => {
        if (!props.workspace) return;
        open.set(false);
        props.onSettings();
      },
    }, { when: "notEditing", overFocused: true });
    const unregScope = registerShortcutScope({
      id: "workspace-switcher",
      shortcuts: () => {
        const left: StatusBarShortcut[] = [
          { key: "↑/↓", label: "Move" },
          { key: "↵", label: "Select" },
          { key: "W", label: "New workspace" },
        ];
        if (props.workspace) left.push({ key: ",", label: "Settings" });
        return { left, right: [{ key: "esc", label: "Close" }] };
      },
    });
    return () => {
      unbindKeys();
      unregScope();
    };
  });

  const profileLabel = (profileId: string) =>
    props.profiles.find((p) => p.profileId === profileId)?.name;

  return (
    <View class="min-w-0 shrink justify-center">
      <Menu
        open={open()}
        onOpenChange={({ open: next }) => open.set(next)}
        placement="bottom"
        align="start"
        offset={2}
        popupClass={`${glassPopupClass} w-[276px] p-[5px]`}
        popupStyle={glassStyle()}
        popupMacos={popupMacosProps}
        {...popupMotionProps("bottom")}
        trigger={(
          <View
            role="button"
            accessibilityLabel="Workspace"
            class={props.inToolbar
              ? `${glassControlClass} h-8 w-[174px] min-w-0 max-w-full shrink justify-start pl-1.5 pr-2`
              : `h-8 min-w-0 shrink flex-row items-center gap-1.5 rounded-md border border-transparent px-1.5 hover:bg-dev-row-hover focus-visible:border-dev-focus ${open() ? "bg-dev-selected" : ""}`}
            style={props.inToolbar ? glassControlStyle : undefined}
          >
            {props.inToolbar && props.workspace && (
              <WorkspaceMark round initials={workspaceInitials(props.workspace.name)} color={props.workspace.accentColor || workspaceAccentColor(props.workspace.workspaceId)} />
            )}
            <Text class={`min-w-0 line-clamp-1 text-[13px] text-dev-foreground ${props.inToolbar ? "flex-1 font-medium" : "shrink font-semibold"}`}>
              {props.workspace?.name ?? "No workspace"}
            </Text>
            {!props.inToolbar && (() => {
              const profile = props.workspace && profileLabel(props.workspace.profileId);
              return profile && (
                <Text class="min-w-0 max-w-[72px] shrink line-clamp-1 text-[10px] text-dev-subtle">{profile}</Text>
              );
            })}
            <Icon name={open() ? "chevronUp" : "chevron"} size={10} color={open() ? token("dev-secondary") : token("dev-muted")} />
          </View>
        )}
      >
        <View class="flex-row items-center justify-between px-1.5 pb-1 pt-1">
          <Text class={sectionTitle}>Workspaces</Text>
          <Text class="font-mono text-[10px] text-dev-placeholder">{props.workspaces.length}</Text>
        </View>
        {props.workspaces.map((ws) => {
          const profile = profileLabel(ws.profileId) ?? "Profile";
          const repos = `${ws.repoCount} ${ws.repoCount === 1 ? "repo" : "repos"}`;
          const selected = props.workspace?.workspaceId === ws.workspaceId;
          const needsAttention = ws.attentionCount > 0;
          return (
            <MenuItem
              accessibilityLabel={ws.name}
              accessibilityDescription={`${profile}, ${repos}${needsAttention ? ". Needs attention." : ""}`}
              role="menuitemradio"
              checked={selected}
              onSelect={() => {
                open.set(false);
                props.onSelect(ws.workspaceId);
              }}
              class={`${actionRow} min-h-[42px] py-1 checked:bg-dev-positive/16`}
            >
              <WorkspaceMark size="small" initials={workspaceInitials(ws.name)} color={ws.accentColor || workspaceAccentColor(ws.workspaceId)} />
              <View class="min-w-0 flex-1 gap-0.5">
                <View class="min-w-0 flex-row items-center gap-1">
                  <Text class="min-w-0 shrink line-clamp-1 text-[13px] font-medium text-dev-foreground">{ws.name}</Text>
                  {needsAttention && <StatusDot color={token("dev-caution")} />}
                </View>
                <Text class="line-clamp-1 font-mono text-[10px] text-dev-subtle">{repos}</Text>
              </View>
              <WorkspaceBadge compact label={profile} />
              {selected && <Icon name="check" size={15} color={token("dev-positive")} />}
            </MenuItem>
          );
        })}
        <MenuSeparator class="my-1 h-px bg-dev-divider" />
        {props.workspace && (
          <MenuItem
            accessibilityLabel="Workspace Settings"
            class={`${actionRow} min-h-7`}
            onSelect={() => { open.set(false); props.onSettings(); }}
          >
            <View class="w-4 shrink-0 items-start"><Icon name="sliders" size={12} color={token("dev-muted")} /></View>
            <Text class="text-[12px] text-dev-body">Workspace Settings</Text>
          </MenuItem>
        )}
        <MenuItem
          accessibilityLabel="New Workspace"
          accessibilityDescription={`Keyboard shortcut ${keymap.label(newWorkspaceShortcut)}`}
          class={`${actionRow} min-h-7`}
          onSelect={createWorkspace}
        >
          <View class="w-4 shrink-0 items-start"><Icon name="plus" size={12} color={token("dev-muted")} /></View>
          <Text class="text-[12px] text-dev-body">New Workspace</Text>
        </MenuItem>
        <MenuSeparator class="my-1 h-px bg-dev-divider" />
        <Text class={`${sectionTitle} px-1.5 pb-0.5 pt-0.5`}>Global</Text>
        {props.destinations.map(({ label, description, icon, onSelect }) => (
          <MenuItem
            accessibilityLabel={label}
            accessibilityDescription={description}
            class={`${actionRow} min-h-[44px] py-1`}
            onSelect={() => { open.set(false); onSelect(); }}
          >
            <View class="h-4 w-4 shrink-0 items-center justify-center rounded-[5px] bg-dev-row">
              <Icon name={icon} size={11} color={token("dev-secondary")} />
            </View>
            <View class="min-w-0 flex-1 gap-0.5">
              <Text class="text-[13px] font-medium text-dev-foreground">{label}</Text>
              <Text class="text-[10.5px] text-dev-subtle">{description}</Text>
            </View>
          </MenuItem>
        ))}
        <MenuSeparator class="my-1 h-px bg-dev-divider" />
        <MenuItem accessibilityLabel="Settings" class={`${actionRow} h-7`}
          onSelect={() => { open.set(false); props.onGlobalSettings(); }}>
          <Icon name="settings" size={13} />
          <Text class="flex-1 text-[12px] text-dev-foreground">Global Settings</Text>
          <Text class="font-mono text-[11px] text-dev-muted">⌘,</Text>
        </MenuItem>
      </Menu>
    </View>
  );
}
