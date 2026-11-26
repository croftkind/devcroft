import { Scroll, Text, View, signal, windowSize } from "nsh";
import { Button, Dialog, Input, MenuButton } from "nsh/base";
import { toolbarButtonClass } from "./WorkspaceActivity";
import type { InspectorItem, PreviewWorkspace } from "./workspacePreview";
import { Icon, IconButton, workspaceSurfaceClass } from "./workspaceUI";

export type WorkspaceAction = "task" | "chat" | "review";
export type WorkspaceActionValues = { title: string; prompt: string; model: string; effort: string; };

export const models = [
  { id: "opus", label: "Claude Opus 4.6", color: "#e17c46" },
  { id: "sonnet", label: "Claude Sonnet 4.6", color: "#e17c46" },
  { id: "codex", label: "GPT-5.4 Codex", color: "#75cda7" },
  { id: "gemini", label: "Gemini", color: "#81aaf8" },
];

const titles: Record<WorkspaceAction, string> = { task: "New Task", chat: "New Workspace Chat", review: "Start Independent Review" };
const actions: Record<WorkspaceAction, string> = { task: "Create Task", chat: "Start Chat", review: "Start Review" };
const labelClass = "text-[12px] font-semibold text-[#c6c6cf]";
const fieldClass = "min-w-0 rounded-lg border border-[#383840] bg-[#101014] px-3 text-[13px] text-[#ededf1] placeholder:text-[#81818e] focus:border-[#849bf1]";

export function WorkspaceActionDialog(props: {
  action: WorkspaceAction;
  workspace: PreviewWorkspace;
  repositories: InspectorItem[];
  initialModel: string;
  onClose: () => void;
  onSubmit: (values: WorkspaceActionValues) => void;
}) {
  const title = signal("");
  const prompt = signal("");
  const model = signal(props.initialModel);
  const effort = signal(props.action === "chat" ? "Medium" : "High");
  const valid = () => props.action !== "task" || title().trim().length > 0;
  const submit = () => {
    if (valid()) props.onSubmit({ title: title().trim(), prompt: prompt().trim(), model: model(), effort: effort() });
  };
  const review = props.action === "review";

  return (
    <Dialog accessibilityLabel={titles[props.action]} animation="fade" backdropClass="bg-[#000000a0]" class="absolute inset-0 items-center justify-center"
      onOpenChange={({ open }) => { if (!open) props.onClose(); }}>
      <View class={`${workspaceSurfaceClass} overflow-hidden rounded-2xl shadow-xl`} style={{ width: Math.min(500, windowSize().width - 24), maxHeight: windowSize().height - 24 }}>
        <View class="h-[52px] shrink-0 flex-row items-center gap-2 border-b border-[#323239] px-4">
          <Icon name={review ? "shield" : props.action === "chat" ? "bubble" : "plus"} color="#a78bfa" size={16} />
          <Text class="flex-1 text-[15px] font-semibold text-[#eeeef2]">{titles[props.action]}</Text>
          <IconButton label="Close dialog" icon="close" size={13} onPress={props.onClose} />
        </View>
        <Scroll class="min-h-0 shrink" contentClass="gap-4 p-4">
          {props.action === "task" && (
            <View class="gap-1.5">
              <Text class={labelClass}>Task Name</Text>
              <Input accessibilityLabel="Task Name" autoFocus class={`${fieldClass} h-9`} placeholder="Name this task…" value={title()} onChange={({ value }) => title.set(value)} />
            </View>
          )}
          <View class="gap-1.5">
            <Text class={labelClass}>{review ? "Review Focus" : "Initial Prompt"}</Text>
            <Input accessibilityLabel={review ? "Review Focus" : "Initial Prompt"} autoFocus={props.action !== "task"} class={`${fieldClass} h-[72px] py-2`} multiline
              placeholder={review ? "What should the reviewer focus on?" : "What would you like to work on?"}
              value={prompt()} onChange={({ value }) => prompt.set(value)} />
          </View>
          {props.action !== "chat" && (
            <View class="gap-1.5">
              <Text class={labelClass}>{review ? "Snapshot revisions" : "Isolated worktrees"}</Text>
              <View class="gap-1.5 rounded-lg border border-[#303037] bg-[#111115] p-2.5">
                {props.repositories.length > 0 ? props.repositories.map((repo) => (
                  <View class="flex-row items-center gap-2">
                    <Icon name="branch" size={12} color="#6dc39e" />
                    <Text class="flex-1 text-[12px] text-[#dadbe2]">{repo.title}</Text>
                    <Text class="font-mono text-[10px] text-[#a1a1ac]">{review ? "a1b2c3d" : "main"}</Text>
                  </View>
                )) : <Text class="text-xs text-[#a1a1ac]">{props.workspace.repositoryCount} repositories in {props.workspace.name}</Text>}
              </View>
            </View>
          )}
          <View class="flex-row gap-3">
            <View class="flex-1 gap-1.5">
              <Text class={labelClass}>Agent model</Text>
              <MenuButton accessibilityLabel="Agent model" class={toolbarButtonClass} items={models.map(({ id, label }) => ({ id, label, checked: id === model() }))} onSelect={({ id }) => model.set(id)}>
                <Text class="flex-1 text-[11px] text-[#dddde5]">{models.find(({ id }) => id === model())?.label}</Text><Icon name="chevron" size={11} />
              </MenuButton>
            </View>
            <View class="w-[130px] gap-1.5">
              <Text class={labelClass}>Reasoning effort</Text>
              <MenuButton accessibilityLabel="Reasoning effort" class={toolbarButtonClass} items={["Low", "Medium", "High"].map((value) => ({ id: value, label: value, checked: value === effort() }))} onSelect={({ id }) => effort.set(id)}>
                <Text class="flex-1 text-[11px] text-[#dddde5]">{effort()}</Text><Icon name="chevron" size={11} />
              </MenuButton>
            </View>
          </View>
        </Scroll>
        <View class="shrink-0 flex-row justify-end gap-2 border-t border-[#323239] p-3">
          <Button class={`${toolbarButtonClass} h-8 px-3`} onPress={props.onClose}><Text class="text-xs text-[#dddde5]">Cancel</Text></Button>
          <Button class="h-8 items-center justify-center rounded-lg bg-[#e9e6ef] px-3 hover:bg-white disabled:opacity-50" disabled={!valid()} onPress={submit}>
            <Text class="text-xs font-semibold text-[#1b1722]">{actions[props.action]}</Text>
          </Button>
        </View>
      </View>
    </Dialog>
  );
}
