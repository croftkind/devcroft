import { View, cleanup, keymap, windowSize } from "nsh";
import { Text, Input } from "./fontScale";
import { Button, Dialog } from "nsh/base";
import type { ProviderInstanceDto } from "devcroft-next/native";
import type { ArtifactAnchor } from "./artifactAnchors";
import { WorkspaceModelPicker } from "./WorkspaceModelPicker";
import type { ThreadModelSelection } from "./workspaceModels";

export function ArtifactChatDialog(props: {
  anchor: ArtifactAnchor;
  instances: ProviderInstanceDto[];
  selection: ThreadModelSelection;
  prompt: string;
  busy: boolean;
  providerLocked: boolean;
  error: string;
  onSelection: (selection: ThreadModelSelection) => void;
  onPrompt: (prompt: string) => void;
  onSubmit: () => void;
  onClose: () => void;
}) {
  const valid = () => !!props.prompt.trim() && !!props.selection.providerInstanceId && !props.busy;
  const submit = () => { if (valid()) props.onSubmit(); };
  const dismiss = () => { if (!props.busy) props.onClose(); };
  cleanup(keymap.bind({ "mod+enter": submit, escape: dismiss }, { when: "always", overFocused: true }));

  return (
    <Dialog
      accessibilityLabel="New chat with artifact selection"
      animation="fade"
      backdropClass="bg-[#000000a6]"
      closeOnBackdropPress={false}
      class="absolute inset-0 items-center justify-center"
      onOpenChange={({ open }) => { if (!open) dismiss(); }}
    >
      <View class="gap-4 rounded-2xl border border-[#2f2f38] bg-[#141418] p-4 shadow-2xl"
        style={{ width: Math.min(520, windowSize().width - 24) }}
      >
        <Text class="text-[14px] font-semibold text-[#f1f1f5]">New chat with artifact selection</Text>
        <View class="gap-1 rounded-lg border border-[#343c56] bg-[#1b2130] p-2">
          <Text class="font-mono text-[10px] text-[#b1c5f5]">Revision {props.anchor.rev}</Text>
          <Text class="line-clamp-3 text-[12px] text-[#e0e6f6]">{props.anchor.selection.quote}</Text>
        </View>
        <Input
          accessibilityLabel="First message"
          autoFocus
          multiline
          readonly={props.busy}
          placeholder="What would you like to ask about this selection?"
          value={props.prompt}
          onChange={({ value }) => props.onPrompt(value)}
          class="h-[100px] rounded-lg border border-[#30303b] bg-[#0c0c0f] p-3 text-[13px] text-[#ededf2]"
        />
        {!!props.error && <Text role="alert" class="text-[12px] text-[#f09a9e]">{props.error}</Text>}
        <View class="flex-row items-center justify-between gap-2">
          <WorkspaceModelPicker
            instances={props.instances}
            value={props.selection}
            fixedProviderInstanceId={props.providerLocked ? props.selection.providerInstanceId : undefined}
            onChange={props.onSelection}
          />
          <View class="flex-row gap-2">
            <Button disabled={props.busy} onPress={dismiss} class="h-8 justify-center rounded-lg px-2 hover:bg-[#1e1e26]">
              <Text class="text-[12px] text-[#c4c4d0]">Cancel</Text>
            </Button>
            <Button disabled={!valid()} onPress={submit} class="h-8 justify-center rounded-lg bg-[#ededf2] px-3 disabled:opacity-45">
              <Text class="text-[12px] font-semibold text-[#141419]">{props.busy ? "Starting…" : "Start chat"}</Text>
            </Button>
          </View>
        </View>
      </View>
    </Dialog>
  );
}
