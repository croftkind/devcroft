import { View, effect, signal, windowSize } from "nsh";
import { Text, scaleFont } from "./fontScale";
import { Button, Dialog } from "nsh/base";
import { GhosttyTerminal, TerminalHost, type ProviderInstanceDto } from "devcroft-next/native";
import { registerShortcutScope } from "./navigation/navigationStore";
import { ensureModelsLoadedForInstance } from "./workspaceModels";
import { ProviderIcon } from "./BrandIcons";

export type ProviderLoginTarget = {
  profileId: string;
  instance: ProviderInstanceDto;
};

type GitHubLoginTarget = { profileId: string; github: true };

export function ProviderLoginDialog(props: {
  target: ProviderLoginTarget | GitHubLoginTarget | null;
  onClose: () => void;
  onGitHubExit?: () => void;
}) {
  const terminalId = signal("");
  const error = signal("");
  const exited = signal(false);
  let terminalRef: { focus(): void } | undefined;

  effect(() => {
    const target = props.target;
    terminalId.set("");
    error.set("");
    exited.set(false);
    if (!target) return;
    let active = true;
    let id = "";
    const closeTerminal = (id: string) => { void TerminalHost.close(id).catch(() => {}); };
    const open = "github" in target
      ? TerminalHost.openGitHubLogin(target.profileId)
      : TerminalHost.openProviderLogin({ profileId: target.profileId, providerInstanceId: target.instance.providerInstanceId });
    void open.then(
      (terminal) => {
        id = terminal.terminalId;
        if (active) terminalId.set(id);
        else closeTerminal(id);
      },
      (err) => { if (active) error.set(String(err)); },
    );
    return () => {
      active = false;
      if (id) closeTerminal(id);
    };
  });

  const refreshAccount = () => {
    exited.set(true);
    const target = props.target;
    if (target && "github" in target) props.onGitHubExit?.();
    else if (target) void ensureModelsLoadedForInstance(target.instance, true);
  };

  const close = () => {
    if (!exited() && props.target && !("github" in props.target)) refreshAccount();
    props.onClose();
  };

  const title = () => {
    const target = props.target;
    return target && "github" in target ? "GitHub" : target?.instance.displayName;
  };

  effect(() => {
    if (!props.target) return;
    return registerShortcutScope({
      id: "provider-login-dialog",
      shortcuts: () => ({
        left: [],
        right: [{ key: "esc", label: "Close" }],
      }),
    });
  });

  return (
    <Dialog
      accessibilityLabel="Provider sign-in"
      open={!!props.target}
      class="absolute inset-0 items-center justify-center"
      backdropClass="bg-[#00000099]"
      onOpenChange={({ open }) => { if (!open) close(); }}
    >
      <View
        class="overflow-hidden rounded-xl border border-[#33333a] bg-[#0e0e11]"
        style={{ width: Math.min(800, windowSize().width - 32), height: Math.min(480, windowSize().height - 56) }}
      >
        <View class="h-11 shrink-0 flex-row items-center justify-between border-b border-[#27272c] bg-[#121215] px-3">
          <View class="flex-row items-center gap-2">
            {props.target && !("github" in props.target) && (
              <ProviderIcon provider={props.target.instance.provider} size={15} />
            )}
            <Text class="text-[12px] font-medium text-[#f1f1f4]">Sign in to {title()}</Text>
          </View>
          <Button
            accessibilityLabel="Close provider sign-in"
            class="h-7 items-center justify-center rounded-md border border-[#30303a] px-2"
            onPress={close}
          >
            <Text class="text-[11px] text-[#dedee7]">{exited() ? "Done" : "Close"}</Text>
          </Button>
        </View>
        <View class="min-h-0 flex-1">
          {terminalId() ? (
            <GhosttyTerminal
              ref={(node) => { terminalRef = node as { focus(): void } | undefined; }}
              terminalId={terminalId()}
              fontSize={scaleFont(13)}
              scrollback={400}
              onStatusChange={({ status }) => { if (status === "attached") terminalRef?.focus(); }}
              onExit={refreshAccount}
            />
          ) : (
            <Text class="p-4 text-[12px] text-[#a3a3b1]" role={error() ? "alert" : undefined}>
              {error() || "Opening sign-in terminal…"}
            </Text>
          )}
        </View>
      </View>
    </Dialog>
  );
}
