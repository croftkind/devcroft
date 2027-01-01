import { View, type InputRef } from "nsh";
import { Input, Text } from "./fontScale";
import { Icon, IconButton, continuousCornerStyle, sidebarFilterClass } from "./workspaceUI";

export function SidebarSearch(props: {
  label: string;
  placeholder: string;
  value: string;
  onChange: (value: string) => void;
  inputRef: (node: InputRef) => void;
  autoFocus?: boolean;
  onFocus?: () => void;
}) {
  return (
    <View class={sidebarFilterClass} style={continuousCornerStyle}>
      <Icon name="search" size={12} />
      <Input ref={props.inputRef} autoFocus={props.autoFocus} onFocus={props.onFocus}
        class="h-full min-w-0 flex-1 text-xs text-dev-foreground placeholder:text-dev-subtle"
        accessibilityLabel={props.label} placeholder={props.placeholder} autoCorrect={false}
        value={props.value} onChange={({ value }) => props.onChange(value)} />
      {props.value ? <IconButton label="Clear search" icon="close" iconSize={11} class="h-5 w-5" onPress={() => props.onChange("")} />
        : <Text class="font-mono text-(length:--text-meta) text-dev-placeholder">⌘F</Text>}
    </View>
  );
}
