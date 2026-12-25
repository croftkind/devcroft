import { View, batch, signal } from "nsh";
import { Button, Menu, MenuItem } from "nsh/base";
import { HostBridge } from "devcroft-next/native";
import { preferredExternalEditor } from "./editorPreference";
import { EditorIcon } from "./BrandIcons";
import { Text } from "./fontScale";
import { Icon } from "./workspaceUI";
import { popupMotionProps, popupTransitionClass } from "../ui/motion";

const externalEditors = ["VS Code", "Cursor", "Zed"] as const;

export function ExternalEditorButton(props: { workspaceId: string; targetRel: string }) {
  const externalEditor = signal<string>(preferredExternalEditor().target);
  const editorStatus = signal("");
  const openExternal = async () => {
    const targetRel = props.targetRel;
    editorStatus.set("Opening…");
    try {
      await HostBridge.openExternalEditor({ editor: externalEditor(), workspaceId: props.workspaceId, relPath: targetRel });
      editorStatus.set("Opened");
    } catch (err) {
      editorStatus.set(String(err));
    }
  };

  return (
    <View class="h-7 shrink-0 flex-row items-center overflow-hidden rounded-lg border border-[#29292e] bg-[#1d1e22]">
      <Button
        accessibilityLabel={`Open in ${externalEditor()}`}
        onPress={() => void openExternal()}
        class="h-full flex-row items-center gap-1 px-2 hover:bg-[#1e2433]"
      >
        <EditorIcon editor={externalEditor()} size={13} fallbackColor="#7aa2f7" />
        <Text class="text-[11px] font-medium text-[#dce4f7]">{editorStatus() || externalEditor()}</Text>
      </Button>
      <Menu
        align="end"
        offset={4}
        popupClass={`rounded-lg border border-[#303037] bg-[#151518] p-1 shadow-xl ${popupTransitionClass}`}
        popupStyle={{ width: 132 }}
        {...popupMotionProps("bottom")}
        trigger={
          <View role="button" accessibilityLabel="Choose external editor" class="h-full items-center justify-center border-l border-[#29292e] px-1.5 hover:bg-[#1e2433]">
            <Icon name="chevron" size={10} color="#7f93c2" />
          </View>
        }
      >
        {externalEditors.map((name) => (
          <MenuItem
            accessibilityLabel={name}
            role="menuitemradio"
            checked={externalEditor() === name}
            class="relative h-7 flex-row items-center gap-1.5 rounded-md px-2 pr-6 hover:bg-[#202026]"
            indicatorClass="absolute right-2"
            indicator={<View>{externalEditor() === name && <Icon name="check" size={11} color="#62c99d" />}</View>}
            onSelect={() => batch(() => { externalEditor.set(name); editorStatus.set(""); })}
          >
            <EditorIcon editor={name} size={13} fallbackColor="#8b96b0" />
            <Text class="text-[11px] text-dev-body">{name}</Text>
          </MenuItem>
        ))}
      </Menu>
    </View>
  );
}
