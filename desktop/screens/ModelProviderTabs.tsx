import { Storage, View, computed, signal } from "nsh";
import { Button, Tab, Tabs, Icon } from "../ui";
import { Menu as DesktopMenu } from "nsh/desktop";
import { Menu, MenuItem, Tooltip } from "../ui/Overlay";
import { ProviderIcon } from "./BrandIcons";
import { Text } from "./fontScale";
import { iconWidth, moreWidth, providerTabLayout } from "./providerTabLayout";
import { providerMeta } from "./workspaceModels";

const pinsKey = "devcroft.modelPicker.pinnedProviders";
const pins = signal<string[]>([]);
void Storage.getItem(pinsKey).then((raw) => {
  if (!raw) return;
  const saved = JSON.parse(raw);
  if (Array.isArray(saved)) pins.set(saved.filter((id) => typeof id === "string"));
}).catch(() => {});

function togglePin(id: string) {
  const next = pins().includes(id) ? pins().filter((p) => p !== id) : [...pins(), id];
  pins.set(next);
  void Storage.setItem(pinsKey, JSON.stringify(next)).catch(() => {});
}

const tabClass = "h-6 shrink-0 flex-row items-center justify-center rounded-md hover:bg-dev-glass-hover selected:bg-dev-glass-selected";

export function ModelProviderTabs(props: {
  providers: string[];
  filter: string;
  active: string;
  onFilter: (provider: string) => void;
}) {
  const width = signal(0);
  const labelWidth = signal(0);
  const layout = computed(() => providerTabLayout(props.providers, width(), labelWidth(), pins(), props.filter, props.active));

  return (
    <Tabs variant="plain" accessibilityLabel="Filter by provider" class="items-center border-b border-dev-divider bg-dev-glass-hover px-2 py-[5px]">
      <Tab variant="plain" accessibilityLabel="Filter models: All" selected={!props.filter}
        onPress={() => props.onFilter("")} class={`${tabClass} px-2`}>
        <Text class={`text-[11px] ${props.filter ? "text-dev-muted" : "text-dev-foreground"}`}>All</Text>
      </Tab>
      <View class="relative min-w-0 flex-1 flex-row items-center gap-0.5"
        onLayout={({ bounds }) => width.set(bounds.size.width)}>
        {/* Keep measuring the full row even in icon mode so resizing and font changes work both ways. */}
        <View class="absolute inset-0 flex-row overflow-hidden opacity-0" accessibilityElementsHidden style={{ pointerEvents: "none" }}>
          <View class="shrink-0 flex-row gap-0.5" onLayout={({ bounds }) => labelWidth.set(bounds.size.width)}>
            {() => props.providers.map((id) => (
              <View class="shrink-0 flex-row items-center gap-1 px-2">
                <View class="w-3" />
                <Text class="text-[11px]">{providerMeta(id).name}</Text>
              </View>
            ))}
          </View>
        </View>
        {() => layout().visible.map((id) => {
          const name = providerMeta(id).name;
          const pinAction = () => pins().includes(id) ? "Unpin" : "Pin";
          return (
            <Tab variant="plain" accessibilityLabel={`Filter models: ${name}`} selected={props.filter === id}
              accessibilityHint={`Right-click to ${pinAction().toLowerCase()}`}
              tooltip={<Tooltip delay={0}><Text class="text-xs text-foreground">{name} · Right-click to {pinAction().toLowerCase()}</Text></Tooltip>}
              onContextMenu={({ pagePosition }) => {
                void DesktopMenu.popup([{ label: `${pinAction()} ${name}`, onSelect: () => togglePin(id) }], pagePosition);
              }}
              onPress={() => props.onFilter(id)}
              class={`${tabClass} gap-1 ${layout().compact ? "" : "px-2"}`}
              style={{ width: layout().compact ? iconWidth : undefined }}>
              <ProviderIcon provider={id} size={12} />
              {!layout().compact && <Text class={`text-[11px] ${props.filter === id ? "text-dev-foreground" : "text-dev-muted"}`}>{name}</Text>}
            </Tab>
          );
        })}
        {!!layout().hidden.length && (
          <Menu align="end" trigger={
            <Button embedded accessibilityLabel="More providers" class={tabClass} style={{ width: moreWidth }}>
              <Text class="text-[11px] text-dev-muted">+{layout().hidden.length}</Text>
              <Icon name="chevron" size={10} />
            </Button>
          }>
            {() => layout().hidden.map((id) => (
              <MenuItem accessibilityLabel={`Filter models: ${providerMeta(id).name}`} onSelect={() => props.onFilter(id)}>
                <ProviderIcon provider={id} size={12} />
                <Text class="text-xs text-dev-foreground">{providerMeta(id).name}</Text>
              </MenuItem>
            ))}
          </Menu>
        )}
      </View>
    </Tabs>
  );
}
