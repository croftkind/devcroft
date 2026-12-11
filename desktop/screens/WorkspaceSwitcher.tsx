import { View, effect, keymap, signal } from "nsh";
import { Text } from "./fontScale";
import { Menu, MenuItem, MenuSeparator } from "nsh/base";
import type { ProfileDto, WorkspaceSummaryDto } from "devcroft-next/native";
import { workspaceAccentColor, workspaceInitials } from "./hostUtils";
import { Icon, WorkspaceBadge, WorkspaceMark, glassControlClass, glassControlStyle, glassPopupClass, glassStyle, type IconName } from "./workspaceUI";

const newWorkspaceShortcut = "shift+w";

export function WorkspaceSwitcher(props: {
  compact?: boolean;
  workspace: WorkspaceSummaryDto | null;
  workspaces: WorkspaceSummaryDto[];
  profiles: ProfileDto[];
  onSelect: (workspaceId: string) => void;
  onNew: () => void;
  onSettings: () => void;
  destinations: readonly { id: string; label: string; icon: IconName; onSelect: () => void }[];
}) {
  const open = signal(false);
  const createWorkspace = () => {
    open.set(false);
    props.onNew();
  };
  effect(() => {
    if (open()) return keymap.bind(newWorkspaceShortcut, createWorkspace);
  });

  const profileLabel = (profileId: string) =>
    props.profiles.find((p) => p.profileId === profileId)?.name ?? "Profile";

  return (
    <View class={props.compact ? "min-w-0 max-w-[185px] shrink justify-center" : "h-10 shrink-0 justify-center px-2"}>
      <Menu
        open={open()}
        onOpenChange={({ open: next }) => open.set(next)}
        offset={4}
        popupClass={`${glassPopupClass} w-[249px] p-1.5`}
        popupStyle={glassStyle}
        trigger={(
          <View
            role="button"
            accessibilityLabel="Workspace"
            class={props.compact ? `${glassControlClass} min-w-0 shrink` : "h-8 flex-row items-center gap-1.5 rounded-lg border border-transparent px-1.5 hover:bg-[#ffffff14] focus-visible:border-[#729ce3]"}
            style={props.compact ? glassControlStyle : undefined}
          >
            {props.workspace ? (
              <>
                <WorkspaceMark
                  initials={workspaceInitials(props.workspace.name)}
                  color={workspaceAccentColor(props.workspace.workspaceId)}
                />
                <Text class="min-w-0 shrink line-clamp-1 text-[13px] font-semibold text-[#e7e7ed]">
                  {props.workspace.name}
                </Text>
                {!props.compact && (
                  <>
                    <WorkspaceBadge label={profileLabel(props.workspace.profileId)} />
                    <View class="flex-1" />
                    <Text class="text-[10px] text-[#858591]">
                      {props.workspace.repoCount} {props.workspace.repoCount === 1 ? "repo" : "repos"}
                    </Text>
                  </>
                )}
              </>
            ) : (
              <Text class="min-w-0 flex-1 text-[12.5px] font-semibold text-[#b8b8c4]">No workspace</Text>
            )}
            <Icon name="chevron" size={12} />
          </View>
        )}
      >
        <View class="flex-row items-center justify-between px-2 pb-1 pt-1.5">
          <Text class="text-[10px] font-semibold uppercase tracking-[0.8px] text-[#858591]">Workspaces</Text>
          <Text class="text-[10px] text-[#858591]">{props.workspaces.length}</Text>
        </View>
        {props.workspaces.map((ws) => (
          <MenuItem
            accessibilityLabel={ws.name}
            role="menuitemradio"
            checked={props.workspace?.workspaceId === ws.workspaceId}
            onSelect={() => {
              open.set(false);
              props.onSelect(ws.workspaceId);
            }}
            class="min-w-0 flex-row items-center gap-2 rounded-lg px-2 py-1.5 checked:bg-[#202025] focus:bg-[#27272e] hover:bg-[#27272e]"
          >
            <WorkspaceMark initials={workspaceInitials(ws.name)} color={workspaceAccentColor(ws.workspaceId)} />
            <View class="min-w-0 flex-1">
              <View class="flex-row items-center gap-1.5">
                <Text class="min-w-0 shrink line-clamp-1 text-[12px] text-[#e8e8ed]">{ws.name}</Text>
                <WorkspaceBadge label={profileLabel(ws.profileId)} />
              </View>
              <Text class="line-clamp-1 font-mono text-[10px] text-[#858591]">
                {ws.repoCount} {ws.repoCount === 1 ? "repo" : "repos"} · {ws.activeSessionCount} active {ws.activeSessionCount === 1 ? "session" : "sessions"}
              </Text>
            </View>
            <View class="w-3.5 shrink-0 items-center">
              {props.workspace?.workspaceId === ws.workspaceId && <Icon name="check" size={13} color="#6ac999" />}
            </View>
          </MenuItem>
        ))}
        <MenuSeparator class="mx-0.5 my-1.5 h-px bg-[#303037]" />
        {props.workspace && (
          <MenuItem
            accessibilityLabel="Workspace Settings"
            class="flex-row items-center gap-2 rounded-lg px-2 py-1.5 focus:bg-[#27272e] hover:bg-[#27272e]"
            onSelect={() => { open.set(false); props.onSettings(); }}
          >
            <Icon name="settings" size={13} />
            <Text class="text-[12px] text-[#e8e8ed]">Workspace Settings</Text>
          </MenuItem>
        )}
        <MenuItem
          accessibilityLabel="New Workspace"
          class="flex-row items-center gap-2 rounded-lg px-2 py-1.5 focus:bg-[#27272e] hover:bg-[#27272e]"
          onSelect={createWorkspace}
        >
          <View class="h-[17px] w-[17px] items-center justify-center rounded bg-[#2c253a]">
            <Icon name="plus" size={11} color="#ab8df3" />
          </View>
          <Text class="flex-1 text-[11px] text-[#e8e8ed]">New Workspace</Text>
          <Text class="rounded border border-[#303037] bg-[#202026] px-1 py-0.5 font-mono text-[9px] text-[#9595a1]">
            {keymap.label(newWorkspaceShortcut)}
          </Text>
        </MenuItem>
        <MenuSeparator class="mx-0.5 my-1.5 h-px bg-[#303037]" />
        <Text class="px-2 py-1 text-[10px] font-semibold uppercase tracking-[0.8px] text-[#858591]">Global</Text>
        {props.destinations.map(({ label, icon, onSelect }) => (
          <MenuItem
            accessibilityLabel={label}
            class="flex-row items-center gap-2 rounded-lg px-2 py-1.5 focus:bg-[#27272e] hover:bg-[#27272e]"
            onSelect={() => { open.set(false); onSelect(); }}
          >
            <Icon name={icon} size={13} />
            <Text class="text-[12px] text-[#e8e8ed]">{label}</Text>
          </MenuItem>
        ))}
      </Menu>
    </View>
  );
}
