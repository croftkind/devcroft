import { opaqueSurfaces, setOpaqueSurfaces, systemOpaqueSurfaces } from "../ui/glass";
import { View, signal } from "nsh";
import { Collapsible } from "nsh/base";
import { APPEARANCE_OPTIONS, appearancePreference, setAppearancePreference } from "./appearancePreference";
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
import { Button, Input, Surface, Switch, Toggle, ToggleGroup, UiGallery } from "../ui";

export function AppearanceSettings() {
  const galleryOpen = signal(false);

  return (
    <View class="gap-4">
      <Surface>
        <View class="flex-row items-center justify-between gap-3">
          <View class="min-w-0 flex-1 gap-1">
            <Text class="text-(length:--text-ui) font-semibold text-foreground">Appearance</Text>
            <Text class="text-xs text-muted-foreground">
              Match macOS System appearance or lock the app to Light or Dark mode.
            </Text>
          </View>
          <ToggleGroup>
            {APPEARANCE_OPTIONS.map((option) => (
              <Toggle
                accessibilityLabel={`Appearance: ${option.label}`}
                pressed={appearancePreference() === option.id}
                onChange={({ pressed }) => {
                  if (pressed) setAppearancePreference(option.id);
                }}
              >
                <Text>{option.label}</Text>
              </Toggle>
            ))}
          </ToggleGroup>
        </View>
      </Surface>

      <Surface>
        <View class="flex-row items-center justify-between gap-3">
          <View class="min-w-0 flex-1 gap-1">
            <Text class="text-(length:--text-ui) font-semibold text-foreground">Reduce transparency</Text>
            <Text class="text-xs text-muted-foreground">{systemOpaqueSurfaces() ? "Enabled by macOS accessibility settings." : "Use solid backgrounds for sidebars, controls and floating panels."}</Text>
          </View>
          <Switch accessibilityLabel="Reduce transparency" checked={systemOpaqueSurfaces() || opaqueSurfaces()} disabled={systemOpaqueSurfaces()}
            onChange={({ checked }) => setOpaqueSurfaces(checked)} />
        </View>
      </Surface>

      <Surface>
        <View class="flex-row items-center justify-between gap-3">
          <View class="min-w-0 flex-1 gap-1">
            <Text class="text-(length:--text-ui) font-semibold text-foreground">Compact conversation view</Text>
            <Text class="text-xs text-muted-foreground">Reduce spacing between messages in all conversations.</Text>
          </View>
          <Switch
            accessibilityLabel="Compact conversation view"
            checked={compactConversation()}
            onChange={() => toggleCompactConversation()}
          />
        </View>
      </Surface>

      <Surface>
        <View class="flex-row items-start justify-between gap-3">
          <View class="min-w-0 flex-1 gap-1">
            <Text class="text-(length:--text-ui) font-semibold text-foreground">App Font Size</Text>
            <Text class="text-xs leading-[18px] text-pretty text-muted-foreground">
              Scale text across the interface, chats, code editors, diffs, and terminals. You can also use ⌘+, ⌘-, and ⌘0 anytime.
            </Text>
          </View>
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
        </View>

        <ToggleGroup class="gap-2">
          {FONT_SCALE_PRESETS.map((preset) => {
            const active = () => appFontPreset().id === preset.id;
            return (
              <Toggle
                accessibilityLabel={`Font size preset: ${preset.label}`}
                pressed={active()}
                onChange={({ pressed }) => {
                  if (pressed) setAppFontPreset(preset.id);
                }}
                class="min-w-[100px] flex-1 flex-col gap-0.5 px-3 py-2"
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
        </ToggleGroup>

        <View class="gap-2 rounded-lg corner-squircle border border-border bg-dev-field p-3">
          <Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">Preview</Text>
          <Text class="text-(length:--text-ui) font-semibold text-foreground">
            Migrate CreateEphemeralDashboardToken RPC to cluster-service
          </Text>
          <Text class="text-xs leading-[18px] text-secondary-foreground">
            Reviewing pull requests, reading agent transcripts, and editing files will use this text scale across all workspaces.
          </Text>
          <Text class="font-mono text-xs text-ring">
            fn seal_cookie(cluster_id: &amp;str, ttl: Duration) -&gt; Result&lt;String&gt;
          </Text>
        </View>
      </Surface>

      <Surface>
        <View class="gap-1">
          <Text class="text-(length:--text-ui) font-semibold text-foreground">Preferred External Editor</Text>
          <Text class="text-xs leading-[18px] text-muted-foreground">
            Used by "Open in Editor" buttons in Session Editor, Session Diff, and Session Inspector.
          </Text>
        </View>

        <ToggleGroup class="gap-2">
          {EXTERNAL_EDITOR_PRESETS.map((preset) => {
            const active = () => externalEditorPreset() === preset;
            return (
              <Toggle
                accessibilityLabel={`External editor preset: ${preset}`}
                pressed={active()}
                onChange={({ pressed }) => {
                  if (pressed) setExternalEditorPreset(preset);
                }}
                class="min-w-[110px] flex-1 flex-row items-center justify-center gap-1.5 px-3 py-2"
              >
                <EditorIcon editor={preset === "Custom" ? externalEditorCustomTarget() : preset} size={15} />
                <Text class={`text-xs font-semibold ${active() ? "text-foreground" : "text-secondary-foreground"}`}>
                  {preset}
                </Text>
              </Toggle>
            );
          })}
        </ToggleGroup>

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
