import { View, token, type ViewRef } from "nsh";
import { Button } from "nsh/base";
import type { ProviderInstanceDto } from "devcroft/native";
import { Tooltip } from "../ui/Overlay";
import { rowPressClass } from "../ui/motion";
import { ProviderIcon } from "./BrandIcons";
import { Text, appFontScale } from "./fontScale";
import { Icon } from "./workspaceUI";
import type { ModelOption } from "./workspaceModels";

export type PickerModel = {
  inst: ProviderInstanceDto;
  name: string;
  model: ModelOption;
  key: string;
  effort: string;
};

// Keep common efforts in the same column across providers. Custom scales use
// their own order and wrap naturally instead of dropping unfamiliar options.
const columns = ["Low", "Medium", "High", "XHigh", "Max", "Ultra", "Persistent"];
const widths = [40, 40, 40, 48, 40, 40, 76];
const columnWidth = (index: number) => Math.ceil(widths[index] * Math.max(1, appFontScale()));
export const effortWidth = () => widths.reduce((sum, _, index) => sum + columnWidth(index), 0) + (columns.length - 1) * 2;

export function ModelPickerRow(props: {
  row: PickerModel;
  recent: boolean;
  stacked: boolean;
  current: boolean;
  highlighted: boolean;
  preview?: string;
  rowRef: (node: ViewRef | null) => void;
  onSelect: (effort: string) => void;
}) {
  const { inst, model, name, effort } = props.row;
  const context = model.description?.match(/\b(\d+(?:\.\d+)?[km])(?:[- ]tokens?)? context\b/i)?.[1];
  const label = props.recent ? `Recent: ${model.label} · ${name}` : model.label;
  const standard = model.efforts.every((e, i) =>
    columns.indexOf(e.label) > (i ? columns.indexOf(model.efforts[i - 1].label) : -1));
  const cells = standard
    ? columns.map((label) => model.efforts.find((e) => e.label === label))
    : model.efforts;
  const buttonClass = `rounded-md hover:bg-dev-hover focus-visible:outline-2 focus-visible:outline-ring ${rowPressClass}`;
  return (
    <View
      ref={props.rowRef}
      class={`gap-1 rounded-lg border p-1 ${props.stacked ? "" : "flex-row items-center"} ${props.highlighted ? "border-dev-outline bg-dev-selected" : "border-transparent"}`}
    >
      <Button
        accessibilityLabel={label}
        accessibilityHint={`${name} · ${effort}`}
        selected={props.highlighted}
        onPress={() => props.onSelect(effort)}
        class={`min-w-0 flex-row items-center gap-2 px-1 ${props.stacked ? "h-7" : "h-9 flex-1"} ${buttonClass}`}
      >
        <ProviderIcon provider={inst.provider} size={14} />
        <View class={`min-w-0 flex-1 ${props.stacked ? "flex-row items-center gap-2" : ""}`}>
          <Text class={`min-w-0 shrink line-clamp-1 text-[12.5px] font-medium ${props.current ? "text-dev-foreground" : "text-dev-secondary"}`}>{model.label}</Text>
          <Text class="min-w-0 shrink line-clamp-1 text-[10.5px] text-dev-subtle">{name}{context ? ` · ${context}` : ""}</Text>
        </View>
        {props.current && <Icon name="check" size={12} color={token("dev-positive")} />}
      </Button>
      <View
        testID={`effort-options-${inst.providerInstanceId}-${model.slug}`}
        class="shrink-0 flex-row flex-wrap items-center gap-0.5"
        style={{ width: props.stacked ? undefined : effortWidth() }}
      >
        {cells.map((option, index) => {
          const width = () => standard ? columnWidth(index) : undefined;
          if (!option) return <View style={{ width: width() }} />;
          const selected = () => (props.preview ?? effort) === option.label;
          const active = () => props.current && effort === option.label;
          return (
            <Button
              accessibilityLabel={`${model.label} · ${name} · ${option.label}`}
              accessibilityHint={option.description}
              tooltip={option.description ? <Tooltip><Text class="text-xs text-foreground">{option.description}</Text></Tooltip> : undefined}
              selected={selected()}
              onPress={() => props.onSelect(option.label)}
              class={`h-7 shrink-0 items-center justify-center px-1 ${buttonClass} ${active() ? "bg-dev-positive/15" : selected() ? "bg-dev-hover" : ""} ${props.preview === option.label ? "outline-2 outline-dev-focus" : ""}`}
              style={{ width: width() }}
            >
              <Text class={`text-[11.5px] ${active() ? "font-semibold text-dev-positive" : selected() ? "font-medium text-dev-foreground" : "text-dev-muted"}`}>
                {option.label === "Medium" ? "Med" : option.label}
              </Text>
            </Button>
          );
        })}
      </View>
    </View>
  );
}
