import { Text, View, effect, keymap, signal } from "nsh";
import { Menu, MenuItem, MenuSeparator } from "nsh/base";
import { workspacePath, type PreviewWorkspace } from "./workspacePreview";
import { Icon, WorkspaceBadge, WorkspaceMark, workspaceSurfaceClass } from "./workspaceUI";

const newWorkspaceShortcut = "shift+w";

export function WorkspaceSwitcher(props: {
  workspace: PreviewWorkspace;
  workspaces: PreviewWorkspace[];
  onSelect: (workspace: PreviewWorkspace) => void;
  onNew: () => void;
}) {
  const open = signal(false);
  const createWorkspace = () => {
    open.set(false);
    props.onNew();
  };
  effect(() => {
    if (open()) return keymap.bind(newWorkspaceShortcut, createWorkspace);
  });

  return (
    <View class="h-11 shrink-0 justify-center px-2">
      <Menu
        open={open()}
        onOpenChange={({ open: next }) => open.set(next)}
        offset={4}
        popupClass={`${workspaceSurfaceClass} w-[249px] rounded-xl p-1.5 shadow-lg`}
        trigger={(
          <View
            role="button"
            accessibilityLabel="Workspace"
            class="h-8 flex-row items-center gap-1.5 rounded-lg border border-transparent bg-[#1c1c21] px-2 hover:bg-[#232329] focus-visible:border-[#729ce3]"
          >
            <WorkspaceMark initials={props.workspace.initials} color={props.workspace.color} />
            <Text class="min-w-0 shrink line-clamp-1 text-[13px] font-semibold text-[#e7e7ed]">{props.workspace.name}</Text>
            <WorkspaceBadge category={props.workspace.category} />
            <View class="flex-1" />
            <Text class="text-[10px] text-[#858591]">{props.workspace.repositoryCount} {props.workspace.repositoryCount === 1 ? "repo" : "repos"}</Text>
            <Icon name="chevron" size={12} />
          </View>
        )}
      >
        <View class="flex-row items-center justify-between px-2 pb-1 pt-1.5">
          <Text class="text-[10px] font-semibold uppercase tracking-[0.8px] text-[#858591]">Workspaces</Text>
          <Text class="text-[10px] text-[#858591]">{props.workspaces.length}</Text>
        </View>
        {props.workspaces.map((workspace) => (
          <MenuItem
            accessibilityLabel={workspace.name}
            role="menuitemradio"
            checked={props.workspace.id === workspace.id}
            onSelect={() => props.onSelect(workspace)}
            class="min-w-0 flex-row items-center gap-2 rounded-lg px-2 py-1.5 checked:bg-[#202025] focus:bg-[#27272e] hover:bg-[#27272e]"
          >
            <WorkspaceMark initials={workspace.initials} color={workspace.color} />
            <View class="min-w-0 flex-1">
              <View class="flex-row items-center gap-1.5">
                <Text class="min-w-0 shrink line-clamp-1 text-[12px] text-[#e8e8ed]">{workspace.name}</Text>
                <WorkspaceBadge category={workspace.category} />
              </View>
              <Text class="line-clamp-1 font-mono text-[10px] text-[#858591]">
                {`${workspace.repositoryCount} ${workspace.repositoryCount === 1 ? "repo" : "repos"} · ${workspacePath(workspace)}`}
              </Text>
            </View>
            <View class="w-3.5 shrink-0 items-center">
              {props.workspace.id === workspace.id && <Icon name="check" size={13} color="#6ac999" />}
            </View>
          </MenuItem>
        ))}
        <MenuSeparator class="mx-0.5 my-1.5 h-px bg-[#303037]" />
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
      </Menu>
    </View>
  );
}
