import { opaqueSurfaces, setOpaqueSurfaces, systemOpaqueSurfaces } from "../ui/glass";
import { View, signal, token } from "nsh";
import { Collapsible } from "nsh/base";
import { APPEARANCE_OPTIONS, appearancePreference, setAppearancePreference, type AppearancePreference } from "./appearancePreference";
import { compactConversation, toggleCompactConversation } from "./conversationAppearance";
import {
  FONT_SCALE_PRESETS,
  Text,
  appFontPreset,
  appFontSize,
  canDecreaseFontScale,
  canIncreaseFontScale,
  resetAppFontScale,
  setAppFontPreset,
  stepAppFontScale,
} from "./fontScale";
import {
  EXTERNAL_EDITOR_PRESETS,
  externalEditorCustomTarget,
  externalEditorPreset,
  setExternalEditorCustomTarget,
  setExternalEditorPreset,
} from "./editorPreference";
import { EditorIcon } from "./BrandIcons";
import { Icon } from "./workspaceUI";
import { Button, Input, Separator, SettingPresets, SettingRow, SettingSwitch, Surface, Toggle, ToggleGroup, UiGallery } from "../ui";

// A scaled-down sidebar and conversation. System shows both palettes.
function ThemePreview(props: { mode: AppearancePreference }) {
  const darkSidebar = props.mode === "dark";
  const darkBody = props.mode !== "light";
  return (
    <View accessibilityElementsHidden class="h-16 w-full flex-row overflow-hidden rounded-md corner-squircle border border-dev-divider">
      <View class={`w-1/3 gap-1.5 p-2 ${darkSidebar ? "bg-dev-preview-dark" : "bg-dev-preview-light"}`}>
        <View class="flex-row gap-0.5">
          {[0, 1, 2].map(() => <View class={`size-1 rounded-full ${darkSidebar ? "bg-dev-preview-light/50" : "bg-dev-preview-dark/35"}`} />)}
        </View>
        <View class="h-2 rounded-sm bg-dev-workspace-blue/70" />
        <View class={`h-1 w-2/3 rounded-full ${darkSidebar ? "bg-dev-preview-light/30" : "bg-dev-preview-dark/25"}`} />
      </View>
      <View class={`min-w-0 flex-1 justify-center gap-1.5 border-l border-dev-divider px-3 ${darkBody ? "bg-dev-preview-dark" : "bg-dev-preview-light"}`}>
        <View class={`h-1.5 w-2/3 rounded-full ${darkBody ? "bg-dev-preview-light/80" : "bg-dev-preview-dark/70"}`} />
        <View class={`h-1 rounded-full ${darkBody ? "bg-dev-preview-light/30" : "bg-dev-preview-dark/25"}`} />
        <View class={`h-1 w-1/2 rounded-full ${darkBody ? "bg-dev-preview-light/30" : "bg-dev-preview-dark/25"}`} />
        <View class="mt-1 h-2 w-1/3 rounded-sm bg-dev-workspace-blue" />
      </View>
    </View>
  );
}

export function AppearanceSettings() {
  const galleryOpen = signal(false);

  return (
    <View class="gap-4">
      <Surface>
        <SettingRow title="Theme" description="System follows your Mac’s appearance." />
        <ToggleGroup class="gap-3">
          {APPEARANCE_OPTIONS.map((option) => (
            <Toggle
              accessibilityLabel={`Appearance: ${option.label}`}
              pressed={appearancePreference() === option.id}
              onChange={({ pressed }) => {
                if (pressed) setAppearancePreference(option.id);
              }}
              class="min-w-0 flex-1 gap-2 rounded-lg p-2"
            >
              <ThemePreview mode={option.id} />
              <View class="flex-row items-center gap-1">
                {appearancePreference() === option.id && <Icon name="checkCircle" size={14} color={token("dev-link")} />}
                <Text class="text-xs font-medium text-foreground">{option.label}</Text>
              </View>
            </Toggle>
          ))}
        </ToggleGroup>
        <Separator />
        <SettingRow title="Reduce transparency" description={systemOpaqueSurfaces() ? "Enabled by macOS accessibility settings." : "Use solid backgrounds for sidebars, controls and floating panels."}>
          <SettingSwitch accessibilityLabel="Reduce transparency" checked={systemOpaqueSurfaces() || opaqueSurfaces()} disabled={systemOpaqueSurfaces()}
            onChange={({ checked }) => setOpaqueSurfaces(checked)} />
        </SettingRow>
        <Separator />
        <SettingRow title="Compact conversation view" description="Reduce spacing between messages in all conversations.">
          <SettingSwitch
            accessibilityLabel="Compact conversation view"
            checked={compactConversation()}
            onChange={() => toggleCompactConversation()}
          />
        </SettingRow>
      </Surface>

      <Surface>
        <SettingRow title="App Font Size" description="Scale text throughout Devcroft with ⌘+, ⌘− or ⌘0.">
          <View class="flex-row items-center gap-1.5">
            <Button
              accessibilityLabel="Decrease font size"
              disabled={!canDecreaseFontScale()}
              onPress={() => stepAppFontScale(-1)}
              class="w-8 px-0"
            >
              <Text class="font-mono text-(length:--text-ui) font-semibold text-foreground">−</Text>
            </Button>
            <View class="min-h-8 min-w-[58px] items-center justify-center rounded-(--radius) corner-squircle border border-border bg-dev-field px-2">
              <Text class="font-mono text-xs font-semibold tabular-nums text-foreground">
                {appFontSize()}px
              </Text>
            </View>
            <Button
              accessibilityLabel="Increase font size"
              disabled={!canIncreaseFontScale()}
              onPress={() => stepAppFontScale(1)}
              class="w-8 px-0"
            >
              <Text class="font-mono text-(length:--text-ui) font-semibold text-foreground">+</Text>
            </Button>
            <Button
              accessibilityLabel="Reset font size"
              disabled={appFontPreset().id === "default"}
              onPress={() => resetAppFontScale()}
            >
              <Text class="text-xs font-medium text-secondary-foreground">Reset</Text>
            </Button>
          </View>
        </SettingRow>

        <SettingPresets count={6}>
          {FONT_SCALE_PRESETS.map((preset) => {
            const active = () => appFontPreset().id === preset.id;
            return (
              <Toggle
                accessibilityLabel={`Font size preset: ${preset.label}`}
                pressed={active()}
                onChange={({ pressed }) => {
                  if (pressed) setAppFontPreset(preset.id);
                }}
                class="min-w-0 flex-col gap-1 px-1 py-2"
              >
                <Text class={`text-xs font-semibold ${active() ? "text-foreground" : "text-secondary-foreground"}`}>
                  {preset.label}
                </Text>
                <Text class={`font-mono text-(length:--text-meta) tabular-nums ${active() ? "text-ring" : "text-muted-foreground"}`}>
                  {preset.baseSize}px
                </Text>
              </Toggle>
            );
          })}
        </SettingPresets>

        <View class="flex-row items-center gap-4 rounded-lg corner-squircle border border-dev-divider bg-dev-field p-3">
          <Text class="px-2 text-3xl font-medium text-foreground">Aa</Text>
          <Separator vertical />
          <View class="min-w-0 flex-1 gap-1">
            <Text class="text-(length:--text-ui) font-semibold text-foreground">Preview</Text>
            <Text class="text-xs text-secondary-foreground">Review pull requests, read conversations and edit code.</Text>
            <Text class="font-mono text-xs text-dev-link">fn main() -&gt; Result&lt;()&gt;</Text>
          </View>
        </View>
      </Surface>

      <Surface>
        <SettingRow title="Preferred External Editor" description="Choose which app opens files when you use “Open in Editor”." />
        <SettingPresets count={4}>
          {EXTERNAL_EDITOR_PRESETS.map((preset) => {
            const active = () => externalEditorPreset() === preset;
            return (
              <Toggle
                accessibilityLabel={`External editor preset: ${preset}`}
                pressed={active()}
                onChange={({ pressed }) => {
                  if (pressed) setExternalEditorPreset(preset);
                }}
                class="min-w-0 flex-row items-center justify-center gap-1.5 px-3 py-2"
              >
                <EditorIcon editor={preset === "Custom" ? externalEditorCustomTarget() : preset} size={16} fallbackColor={token("muted-foreground")} />
                <Text class={`text-xs font-semibold ${active() ? "text-foreground" : "text-secondary-foreground"}`}>
                  {preset}
                </Text>
              </Toggle>
            );
          })}
        </SettingPresets>

        {externalEditorPreset() === "Custom" && (
          <View class="gap-1.5">
            <Text class="text-xs font-medium text-secondary-foreground">Custom App Name or CLI Binary</Text>
            <Input
              mono
              size="lg"
              accessibilityLabel="Custom external editor target"
              value={externalEditorCustomTarget()}
              onChange={({ value }) => setExternalEditorCustomTarget(value)}
              placeholder="e.g. Windsurf, Sublime Text, /usr/local/bin/nvim"
              autoCorrect={false}
              autoCapitalize="none"
            />
          </View>
        )}
      </Surface>

      <Collapsible open={galleryOpen()} content={<View class="pt-2"><UiGallery /></View>}>
        <Button
          variant="ghost"
          size="sm"
          accessibilityLabel="Toggle UI Component Gallery"
          onPress={() => galleryOpen.update((v) => !v)}
          class="w-full justify-between"
        >
          <Text class="text-xs font-medium text-muted-foreground">UI Component Gallery</Text>
          <Icon name={galleryOpen() ? "chevron" : "right"} size={12} />
        </Button>
      </Collapsible>
    </View>
  );
}
