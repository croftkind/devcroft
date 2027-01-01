import { View, signal } from "nsh";
import { Text } from "../screens/fontScale";
import { Button, IconButton } from "./Button";
import { Checkbox } from "./Checkbox";
import { Input } from "./Input";
import { ConfirmationDialog } from "./ConfirmationDialog";
import { Menu, MenuItem, Popover } from "./Overlay";
import { ToolbarButton, NavigationPill, InspectorSection } from "./Chrome";
import { materialStyle } from "./glass";
import { Choice } from "./Select";
import { Badge, Separator, Spinner, Surface } from "./Surface";
import { Switch } from "./Switch";
import { Tab, Tabs, Toggle, ToggleGroup } from "./Tabs";

/**
 * Interactive preview of the shared `desktop/ui/` component layer so every
 * variant, size, and state can be inspected in both Light and Dark appearances.
 */
export function UiGallery() {
  const dialog = signal(false);
  const switched = signal(true);
  const checked = signal(true);
  const tab = signal("overview");
  const choice = signal("md");
  const selectVal = signal("system");
  const choices = [{ id: "system", label: "System" }, { id: "light", label: "Light" }, { id: "dark", label: "Dark" }];
  const sampleText = signal("Semantic tokens");

  return (
    <Surface class="gap-3">
      <View class="gap-0.5">
        <Text class="text-xs font-semibold text-foreground">UI Component Gallery</Text>
        <Text class="text-xs text-muted-foreground">Shared controls built on nsh/base and theme tokens.</Text>
      </View>

      <Text role="header" class="text-xs font-semibold text-foreground">Materials</Text>
      <View class="flex-row flex-wrap items-center gap-2">
        <NavigationPill canBack={tab() !== "overview"} canForward={tab() !== "details"}
          back={() => tab.set("overview")} forward={() => tab.set("details")} />
        <ToolbarButton accessibilityLabel="Preview toolbar" selected={switched()} onPress={() => switched.set(!switched())}>
          <Text class="text-xs text-dev-body">Toolbar</Text>
        </ToolbarButton>
        <Tabs variant="navigation" accessibilityLabel="Preview navigation">
          <Tab variant="navigation" class="px-3 text-xs font-medium text-muted-foreground selected:text-foreground" selected={tab() === "overview"} onPress={() => tab.set("overview")}><Text>Overview</Text></Tab>
          <Tab variant="navigation" class="px-3 text-xs font-medium text-muted-foreground selected:text-foreground" selected={tab() === "details"} onPress={() => tab.set("details")}><Text>Details</Text></Tab>
        </Tabs>
        <Menu popupWidth={180} trigger={<Button size="sm"><Text>Menu</Text></Button>}>
          <MenuItem onSelect={() => dialog.set(true)}><Text>Open dialog</Text></MenuItem>
          <MenuItem disabled><Text>Disabled</Text></MenuItem>
        </Menu>
        <Popover popupWidth={210} trigger={<Button size="sm"><Text>Popover</Text></Button>}>
          <Text class="p-2 text-xs text-popover-foreground">Check the contrast over scrolling text.</Text>
        </Popover>
        <Button size="sm" onPress={() => dialog.set(true)}><Text>Dialog</Text></Button>
      </View>
      <View class="gap-2 rounded-xl bg-dev-link/10 p-3">
        <View class="rounded-(--radius-dialog) p-3" style={materialStyle("composer")}>
          <Text class="text-sm text-foreground">Composer preview</Text>
        </View>
        <View class="self-start rounded-(--radius-popup) px-3 py-2" style={materialStyle("toast")}>
          <Text class="text-xs text-foreground">Notification preview</Text>
        </View>
      </View>
      {dialog() && <ConfirmationDialog label="Material preview" title="Dialog preview" action="Done"
        busy={false} onCancel={() => dialog.set(false)} onConfirm={() => dialog.set(false)}>
        <Text class="text-xs text-dev-muted">Check legibility over the controls behind this dialog.</Text>
      </ConfirmationDialog>}

      <InspectorSection label="Preview inspector" title="Inspector" count={1}>
        <Text class="text-xs text-dev-muted">Selected thread</Text>
      </InspectorSection>
      <Separator />

      <View class="flex-row flex-wrap items-center gap-2">
        <Button variant="primary" size="sm"><Text>Primary</Text></Button>
        <Button variant="default" size="sm"><Text>Default</Text></Button>
        <Button variant="secondary" size="sm"><Text>Secondary</Text></Button>
        <Button variant="outline" size="sm"><Text>Outline</Text></Button>
        <Button variant="ghost" size="sm"><Text>Ghost</Text></Button>
        <Button variant="danger" size="sm"><Text>Danger</Text></Button>
        <Button variant="default" size="sm" disabled><Text>Disabled</Text></Button>
        <IconButton label="Sample settings action" icon="settings" variant="outline" size="sm" />
      </View>

      <View class="flex-row flex-wrap items-center gap-3">
        <Switch accessibilityLabel="Sample switch" checked={switched()} onChange={({ checked: next }) => switched.set(next)}>
          <Text class="text-xs text-foreground">Switch ({switched() ? "On" : "Off"})</Text>
        </Switch>
        <Checkbox accessibilityLabel="Sample checkbox" checked={checked()} onChange={({ checked: next }) => checked.set(next)}>
          <Text class="text-xs text-foreground">Checkbox</Text>
        </Checkbox>
        <Spinner size={14} />
      </View>

      <View class="flex-row flex-wrap items-center gap-2">
        <Tabs orientation="horizontal">
          <Tab selected={tab() === "overview"} onPress={() => tab.set("overview")}><Text>Overview</Text></Tab>
          <Tab selected={tab() === "details"} onPress={() => tab.set("details")}><Text>Details</Text></Tab>
        </Tabs>
        <ToggleGroup>
          <Toggle pressed={choice() === "sm"} onChange={({ pressed }) => pressed && choice.set("sm")}><Text>Small</Text></Toggle>
          <Toggle pressed={choice() === "md"} onChange={({ pressed }) => pressed && choice.set("md")}><Text>Medium</Text></Toggle>
          <Toggle pressed={choice() === "lg"} onChange={({ pressed }) => pressed && choice.set("lg")}><Text>Large</Text></Toggle>
        </ToggleGroup>
      </View>

      <View class="flex-row flex-wrap items-center gap-2">
        <Input
          accessibilityLabel="Sample text input"
          value={sampleText()}
          onChange={({ value }) => sampleText.set(value)}
          class="min-w-[160px] flex-1"
        />
        <Choice label="Sample select" items={choices} value={selectVal()} onChange={selectVal.set}>
          <Text class="text-xs text-dev-body">{choices.find(item => item.id === selectVal())?.label}</Text>
        </Choice>
      </View>

      <View class="flex-row flex-wrap items-center gap-1.5">
        <Badge label="Neutral" tone="neutral" />
        <Badge label="Primary" tone="primary" />
        <Badge label="Success" tone="success" />
        <Badge label="Warning" tone="warning" />
        <Badge label="Destructive" tone="destructive" />
      </View>
    </Surface>
  );
}
