import { View, signal } from "nsh";
import { Text } from "../screens/fontScale";
import { Button, IconButton } from "./Button";
import { Checkbox } from "./Checkbox";
import { Input } from "./Input";
import { Select } from "./Select";
import { Badge, Separator, Spinner, Surface } from "./Surface";
import { Switch } from "./Switch";
import { Tab, Tabs, Toggle, ToggleGroup } from "./Tabs";

/**
 * Interactive preview of the shared `desktop/ui/` component layer so every
 * variant, size, and state can be inspected in both Light and Dark appearances.
 */
export function UiGallery() {
  const switched = signal(true);
  const checked = signal(true);
  const tab = signal("overview");
  const choice = signal("md");
  const selectVal = signal("system");
  const sampleText = signal("Semantic tokens");

  return (
    <Surface class="gap-3">
      <View class="gap-0.5">
        <Text class="text-xs font-semibold text-foreground">UI Component Gallery</Text>
        <Text class="text-xs text-muted-foreground">Shared controls built on nsh/base and theme tokens.</Text>
      </View>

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
        <Select
          accessibilityLabel="Sample select"
          items={[
            { value: "system", title: "System" },
            { value: "light", title: "Light" },
            { value: "dark", title: "Dark" },
          ]}
          value={selectVal()}
          onChange={({ value }) => { if (value) selectVal.set(value); }}
        />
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
