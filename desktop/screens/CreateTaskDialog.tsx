import { TaskDescriptionEditor } from "./TaskDescription";
import { View, cleanup, keymap, signal } from "nsh";
import { Button, Dialog, DialogSurface } from "../ui";
import { Input, Text } from "./fontScale";
import { registerShortcutScope } from "./navigation/navigationStore";
import { toolbarButtonClass } from "./workspaceUI";

const labelClass = "text-xs font-medium text-dev-body";
const fieldClass = "min-w-0 rounded-lg border border-dev-outline bg-dev-panel px-2.5 text-xs text-dev-foreground placeholder:text-dev-caption";

type TaskFormProps = {
  workspaceId: string;
  subtask?: boolean;
  busy: boolean;
  error: string;
  onCancel: () => void;
  onCreate: (title: string, description: string) => void;
};

export function CreateTaskDialog(props: TaskFormProps) {
  return <Dialog accessibilityLabel="Create task dialog" backdropClass="bg-dev-scrim"
    class="absolute inset-0 items-center justify-center" onOpenChange={({ open }) => { if (!open && !props.busy) props.onCancel(); }}>
    <DialogSurface class="w-[440px]"><TaskForm {...props} modal /></DialogSurface>
  </Dialog>;
}

export function TaskForm(props: TaskFormProps & { modal?: boolean }) {
  const pending = signal(false);
  const title = signal("");
  const label = props.subtask ? "Subtask title" : "New task title";
  const description = signal("");
  const submit = () => {
    if (!props.busy && !pending() && title().trim()) props.onCreate(title().trim(), description());
  };
  const cancel = () => { if (!props.busy) props.onCancel(); };
  const heading = props.subtask ? "Create subtask" : "Create task";
  cleanup(keymap.bind({
    "mod+enter": submit,
    escape: cancel,
  }, { when: "always", overFocused: true }));
  cleanup(registerShortcutScope({
    id: "create-task-dialog",
    shortcuts: () => ({
      left: [{ key: keymap.label("mod+enter"), label: heading }],
      right: [{ key: "esc", label: "Cancel" }],
    }),
  }));
  return (
      <View accessibilityLabel={heading + " form"} class={`shrink-0 gap-3 p-4 ${props.modal ? "" : "rounded-xl border border-dev-outline bg-dev-card"}`}>
        <Text class="text-(length:--text-heading) font-semibold text-dev-foreground">{heading}</Text>
        <Input autoFocus accessibilityLabel={label} placeholder={label} class={`${fieldClass} h-8`}
          onChange={({ value: next }) => title.set(next)} onSubmit={submit} readonly={props.busy} />
        <TaskDescriptionEditor workspaceId={props.workspaceId} label="New task description"
          markdown={description()} busy={props.busy} onChange={description.set} onPending={pending.set} />
        {!!props.error && <Text role="alert" class="text-xs text-dev-error">{props.error}</Text>}
        <View class="flex-row justify-end gap-2">
          <Button embedded accessibilityLabel={props.subtask ? "Cancel subtask" : "Cancel new task"} class={toolbarButtonClass} disabled={props.busy} onPress={cancel}><Text class={labelClass}>Cancel</Text></Button>
          <Button embedded class={toolbarButtonClass} disabled={props.busy || pending() || !title().trim()} accessibilityLabel={heading} onPress={submit}>
            <Text class={labelClass}>{heading}</Text>
          </Button>
        </View>
      </View>
  );
}
