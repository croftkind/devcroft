import { signal, View, type JSX } from "nsh";
import { Switch, type SwitchProps } from "./Switch";
import { ToggleGroup } from "./Tabs";
import { appFontScale, Text } from "../screens/fontScale";

/** Allow the trailing control to move below its label in a narrow settings window. */
export function SettingRow(props: { title: string; description?: string; children?: JSX.Element }) {
  return (
    <View class="flex-row flex-wrap items-center gap-3">
      <View class="min-w-48 flex-1 gap-1">
        <Text class="text-(length:--text-ui) font-semibold text-foreground">{props.title}</Text>
        {props.description && <Text class="text-xs leading-relaxed text-muted-foreground">{props.description}</Text>}
      </View>
      {props.children}
    </View>
  );
}

/** Keep equal-width presets in one row or two balanced rows at larger text sizes. */
export function SettingPresets(props: { count: 4 | 6; children: JSX.Element }) {
  const width = signal(0);
  const columns = () => width() >= (props.count === 6 ? 624 : 496) * appFontScale() ? props.count : props.count / 2;
  return (
    <ToggleGroup class="gap-2" onLayout={({ bounds }) => width.set(bounds.size.width)}
      style={{ display: "grid", gridTemplateColumns: `repeat(${columns()}, minmax(0, 1fr))` }}>
      {props.children}
    </ToggleGroup>
  );
}

export function SettingSwitch(props: SwitchProps) {
  return <Switch {...props} trackClass="border-transparent bg-muted-foreground/50 checked:border-transparent checked:bg-dev-workspace-blue"
    thumbClass="bg-dev-inverse" />;
}
