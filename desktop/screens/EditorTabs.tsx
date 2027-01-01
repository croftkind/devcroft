import { token, Scroll, View } from "nsh";
import { Button, Tab, Tabs } from "../ui";
import { bufferKeyFor, type EditorScopeKind, type EditorStore } from "./editorStore";
import { Text } from "./fontScale";
import { FileLanguageIcon } from "./FileIcon";
import { Icon, StatusDot } from "./workspaceUI";

export const editorTabBarClass = "h-[35px] shrink-0 flex-row items-center gap-1.5 border-b border-dev-outline bg-dev-field pr-2";

export function EditorTabs(props: {
  store: EditorStore;
  scope: EditorScopeKind;
  workspaceId: string;
  sessionId: string;
  repoId: string;
  paths: string[];
  activePath: string;
}) {
  const repository = props.scope === "workspace_root";
  return (
    <Scroll horizontal class="h-full min-w-0 flex-1" contentClass="flex-row items-stretch gap-0.5 px-1 pt-1">
      <Tabs variant="plain" accessibilityLabel="Open files" class="h-full">
        {() => props.paths.map((path) => {
          const name = path.split("/").pop() ?? path;
          const active = () => props.activePath === path;
          const target = [props.scope, props.workspaceId, props.sessionId, props.repoId, path] as const;
          const bKey = bufferKeyFor(...target);
          const buf = () => props.store.buffers()[bKey];
          const dirty = () => !!buf() && buf()!.content !== buf()!.savedContent;
          return (
            <View
              onAuxClick={({ button }) => {
                if (button === "middle") props.store.closeTab(...target);
              }}
              class={`group h-full shrink-0 flex-row items-center rounded-t-md border border-b-0 ${
                active()
                  ? "border-dev-outline bg-dev-canvas"
                  : "border-transparent hover:bg-dev-hover"
              }`}
            >
              <Tab variant="plain"
                accessibilityLabel={`${repository ? "Repo tab" : "Tab"} ${name}`}
                selected={active()}
                onPress={() => props.store.openFile(...target)}
                class="h-full flex-row items-center gap-1.5 pl-2 pr-1"
              >
                <FileLanguageIcon name={name} size={13} />
                <Text class={`max-w-[152px] line-clamp-1 font-mono text-(length:--text-meta) ${active() ? "font-medium text-dev-foreground" : "text-dev-caption"}`}>
                  {name}
                </Text>
                {dirty() && <StatusDot color={token("dev-caution")} />}
              </Tab>
              <Button iconOnly embedded
                accessibilityLabel={`${repository ? "Close repo tab" : "Close tab"} ${name}`}
                onPress={() => props.store.closeTab(...target)}
                class={`mr-1.5 h-5 w-5 items-center justify-center rounded hover:bg-dev-hover ${active() ? "opacity-100" : "opacity-0 group-hover:opacity-100 group-focus-within:opacity-100"}`}
              >
                <Icon name="close" size={10} color={active() ? token("dev-muted") : token("dev-caption")} />
              </Button>
            </View>
          );
        })}
      </Tabs>
    </Scroll>
  );
}
