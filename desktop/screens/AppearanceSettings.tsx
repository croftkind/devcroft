import { compactConversation, toggleCompactConversation } from "./conversationAppearance";
import { View } from "nsh";
import { FONT_SCALE_PRESETS, Input, Text, appFontPreset, appFontSize, canDecreaseFontScale, canIncreaseFontScale, resetAppFontScale, setAppFontPreset, stepAppFontScale } from "./fontScale";
import { EXTERNAL_EDITOR_PRESETS, externalEditorCustomTarget, externalEditorPreset, setExternalEditorCustomTarget, setExternalEditorPreset } from "./editorPreference";
import { Button } from "nsh/base";
import { EditorIcon } from "./BrandIcons";

const cardClass = "gap-4 rounded-xl corner-squircle border border-[#24242b] bg-[#111115] p-4";
const monoInputClass = "h-9 rounded-lg border border-dev-outline bg-dev-field px-3 font-mono text-[12px] text-dev-body placeholder:text-dev-placeholder focus:border-dev-focus";
const secondaryBtnClass = "h-8 shrink-0 flex-row items-center justify-center gap-1.5 rounded-lg border border-dev-field-outline bg-[#17171d] px-3 hover:bg-[#22222c] disabled:opacity-45";
export function AppearanceSettings() {
  return (
          <View class="gap-4">
            <View class={cardClass}>
              <View class="flex-row items-center justify-between gap-3">
                <View class="min-w-0 flex-1 gap-1">
                  <Text class="text-[13px] font-semibold text-dev-foreground">Compact conversation view</Text>
                  <Text class="text-[12px] text-dev-muted">Reduce spacing between messages in all conversations.</Text>
                </View>
                <Button
                  accessibilityLabel="Compact conversation view"
                  selected={compactConversation()}
                  onPress={toggleCompactConversation}
                  class="h-8 justify-center rounded-lg border border-dev-field-outline bg-dev-panel px-3"
                >
                  <Text class="text-[12px] text-dev-foreground">{compactConversation() ? "On" : "Off"}</Text>
                </Button>
              </View>
            </View>
            <View class={cardClass}>
              <View class="flex-row items-start justify-between gap-3">
                <View class="min-w-0 flex-1 gap-1">
                  <Text class="text-[13px] font-semibold text-dev-foreground">App Font Size</Text>
                  <Text class="text-[12px] leading-[18px] text-dev-muted">
                    Scale text across the interface, chats, code editors, diffs, and terminals. You can also use ⌘+, ⌘-, and ⌘0 anytime.
                  </Text>
                </View>
                <View class="flex-row items-center gap-1.5">
                  <Button
                    accessibilityLabel="Decrease font size"
                    disabled={!canDecreaseFontScale()}
                    onPress={() => stepAppFontScale(-1)}
                    class="h-8 w-8 items-center justify-center rounded-lg border border-dev-field-outline bg-[#17171d] hover:bg-[#22222c] disabled:opacity-40"
                  >
                    <Text class="font-mono text-[13px] font-semibold text-[#e4e4ec]">−</Text>
                  </Button>
                  <View class="h-8 min-w-[58px] items-center justify-center rounded-lg border border-[#262630] bg-[#0d0d11] px-2">
                    <Text class="font-mono text-[12px] font-semibold text-dev-foreground">
                      {appFontSize()}px
                    </Text>
                  </View>
                  <Button
                    accessibilityLabel="Increase font size"
                    disabled={!canIncreaseFontScale()}
                    onPress={() => stepAppFontScale(1)}
                    class="h-8 w-8 items-center justify-center rounded-lg border border-dev-field-outline bg-[#17171d] hover:bg-[#22222c] disabled:opacity-40"
                  >
                    <Text class="font-mono text-[13px] font-semibold text-[#e4e4ec]">+</Text>
                  </Button>
                  <Button
                    accessibilityLabel="Reset font size"
                    disabled={appFontPreset().id === "default"}
                    onPress={() => resetAppFontScale()}
                    class={secondaryBtnClass}
                  >
                    <Text class="text-[12px] font-medium text-[#d4d4de]">Reset</Text>
                  </Button>
                </View>
              </View>

              <View class="flex-row flex-wrap gap-2">
                {FONT_SCALE_PRESETS.map((preset) => {
                  const active = () => appFontPreset().id === preset.id;
                  return (
                    <Button
                      accessibilityLabel={`Font size preset: ${preset.label}`}
                      selected={active()}
                      onPress={() => setAppFontPreset(preset.id)}
                      class="min-w-[100px] flex-1 gap-0.5 rounded-lg border border-[#262630] bg-[#0e0e12] px-3 py-2 hover:bg-[#16161d] selected:border-dev-cursor selected:bg-[#142038]"
                    >
                      <Text class={`text-[12px] font-semibold ${active() ? "text-[#f2f5ff]" : "text-[#d4d4de]"}`}>
                        {preset.label}
                      </Text>
                      <Text class={`font-mono text-[11px] ${active() ? "text-[#8cb4ff]" : "text-dev-subtle"}`}>
                        {preset.baseSize}px
                      </Text>
                    </Button>
                  );
                })}
              </View>

              <View class="gap-2 rounded-lg border border-[#23232c] bg-dev-field p-3">
                <Text class="text-[11px] font-semibold uppercase tracking-wide text-dev-subtle">Preview</Text>
                <Text class="text-[13px] font-semibold text-dev-foreground">
                  Migrate CreateEphemeralDashboardToken RPC to cluster-service
                </Text>
                <Text class="text-[12px] leading-[18px] text-[#b4b4c2]">
                  Reviewing pull requests, reading agent transcripts, and editing files will use this text scale across all workspaces.
                </Text>
                <Text class="font-mono text-[12px] text-[#7ea9f4]">
                  fn seal_cookie(cluster_id: &amp;str, ttl: Duration) -&gt; Result&lt;String&gt;
                </Text>
              </View>
            </View>

            <View class={cardClass}>
              <View class="gap-1">
                <Text class="text-[13px] font-semibold text-dev-foreground">Preferred External Editor</Text>
                <Text class="text-[12px] leading-[18px] text-dev-muted">
                  Used by "Open in Editor" buttons in Session Editor, Session Diff, and Session Inspector.
                </Text>
              </View>

              <View class="flex-row flex-wrap gap-2">
                {EXTERNAL_EDITOR_PRESETS.map((preset) => {
                  const active = () => externalEditorPreset() === preset;
                  return (
                    <Button
                      accessibilityLabel={`External editor preset: ${preset}`}
                      selected={active()}
                      onPress={() => setExternalEditorPreset(preset)}
                      class="min-w-[110px] flex-1 flex-row items-center justify-center gap-1.5 rounded-lg border border-[#262630] bg-[#0e0e12] px-3 py-2 hover:bg-[#16161d] selected:border-dev-cursor selected:bg-[#142038]"
                    >
                      <EditorIcon editor={preset === "Custom" ? externalEditorCustomTarget() : preset} size={15} />
                      <Text class={`text-[12px] font-semibold ${active() ? "text-[#f2f5ff]" : "text-[#d4d4de]"}`}>
                        {preset}
                      </Text>
                    </Button>
                  );
                })}
              </View>

              {externalEditorPreset() === "Custom" && (
                <View class="gap-1.5">
                  <Text class="text-[11px] font-medium text-[#b8b8c6]">Custom App Name or CLI Binary</Text>
                  <Input
                    accessibilityLabel="Custom external editor target"
                    value={externalEditorCustomTarget()}
                    onChange={({ value }) => setExternalEditorCustomTarget(value)}
                    placeholder="e.g. Windsurf, Sublime Text, /usr/local/bin/nvim"
                    autoCorrect={false}
                    autoCapitalize="none"
                    class={monoInputClass}
                  />
                </View>
              )}
            </View>
          </View>
  );
}
