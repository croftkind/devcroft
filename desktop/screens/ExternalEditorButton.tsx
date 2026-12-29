import { token, View, batch, signal } from "nsh";
import { Button, Menu, MenuItem } from "../ui";
import { HostBridge } from "devcroft/native";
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
    <View class="h-7 shrink-0 flex-row items-center overflow-hidden rounded-lg border border-dev-outline bg-dev-card">
      <Button embedded
        accessibilityLabel={`Open in ${externalEditor()}`}
        onPress={() => void openExternal()}
        class="h-full flex-row items-center gap-1 px-2 hover:bg-dev-link/20"
      >
        <EditorIcon editor={externalEditor()} size={13} fallbackColor={token("dev-link")} />
        <Text class="text-[11px] font-medium text-dev-foreground">{editorStatus() || externalEditor()}</Text>
      </Button>
      <Menu
        align="end"
        offset={4}
        popupClass={`rounded-lg border border-dev-outline bg-dev-panel p-1 shadow-xl ${popupTransitionClass}`}
        popupStyle={{ width: 132 }}
        {...popupMotionProps("bottom")}
        trigger={
          <View role="button" accessibilityLabel="Choose external editor" class="h-full items-center justify-center border-l border-dev-outline px-1.5 hover:bg-dev-link/20">
            <Icon name="chevron" size={10} color={token("dev-link")} />
          </View>
        }
      >
        {externalEditors.map((name) => (
          <MenuItem
            accessibilityLabel={name}
            role="menuitemradio"
            checked={externalEditor() === name}
            class="relative h-7 flex-row items-center gap-1.5 rounded-md px-2 pr-6 hover:bg-dev-hover"
            indicatorClass="absolute right-2"
            indicator={<View>{externalEditor() === name && <Icon name="check" size={11} color={token("dev-positive")} />}</View>}
            onSelect={() => batch(() => { externalEditor.set(name); editorStatus.set(""); })}
          >
            <EditorIcon editor={name} size={13} fallbackColor={token("dev-link")} />
            <Text class="text-[11px] text-dev-body">{name}</Text>
          </MenuItem>
        ))}
      </Menu>
    </View>
  );
}
