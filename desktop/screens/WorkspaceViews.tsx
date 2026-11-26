import { Scroll, Text, View, computed, effect, signal, windowSize } from "nsh";
import { Button, DiffView, Editor, Input } from "nsh/base";
import { AgentCard, ToolbarButton, toolbarButtonClass } from "./WorkspaceActivity";
import { Icon, IconButton, WorkspaceBadge, WorkspaceMark } from "./workspaceUI";
import { workspacePath, type InspectorItem, type PreviewWorkspace } from "./workspacePreview";

export type TaskTool = "review" | "diff" | "editor" | "terminal";
export const taskTools = [
  { id: "review", title: "Review", icon: "shield" },
  { id: "diff", title: "Diff", icon: "code" },
  { id: "editor", title: "Editor", icon: "file" },
  { id: "terminal", title: "Terminal", icon: "terminal" },
] as const;

const demoFiles = [
  {
    name: "service.go",
    before: "package dashboard\n\nfunc (s *Service) Register(router *Router) {\n    router.Register(HealthCheck, s.HealthCheck)\n}\n",
    after: "package dashboard\n\nfunc (s *Service) Register(router *Router) {\n    router.Register(HealthCheck, s.HealthCheck)\n    router.Register(CreateEphemeralDashboardToken, s.CreateEphemeralDashboardToken)\n}\n",
  },
  {
    name: "token_test.go",
    before: "package dashboard\n",
    after: "package dashboard\n\nfunc TestTokenParity(t *testing.T) {\n    token := sealToken(testPayload, testKey)\n    assert.Equal(t, pythonTestVector, token)\n}\n",
  },
  {
    name: "routing.yaml",
    before: "routes:\n  dashboard-token:\n    service: cluster-api\n",
    after: "routes:\n  dashboard-token:\n    service: cluster-service-grpc\n",
  },
];
const diffModes = ["Against base", "Uncommitted", "Checkpoints"] as const;
const shellClass = "overflow-hidden rounded-xl border border-[#28282f] bg-[#101014]";
const titleClass = "text-[20px] font-semibold text-[#eeeeF2]";
const secondaryClass = "text-[13px] leading-[20px] text-[#a5a5b2]";

export function DemoTerminal(props: { cwd: string; onClose?: () => void }) {
  const lines = signal<string[]>([]);
  const command = signal("");
  const run = (raw: string) => {
    const input = raw.trim();
    if (!input) return;
    if (input === "clear") lines.set([]);
    else lines.update((previous) => [...previous, `$ ${input}`, input === "pwd" ? props.cwd : input === "git status" ? "On branch task/dashboard-token\nWorking tree clean" : input === "help" ? "Demo commands: pwd, git status, clear" : "Command unavailable in demo terminal."]);
    command.set("");
  };
  return (
    <View class="min-h-0 flex-1 bg-[#09090b]">
      <View class="h-8 shrink-0 flex-row items-center gap-2 border-b border-[#28282f] bg-[#141418] px-3">
        <Icon name="terminal" size={14} />
        <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#c2c2cc]">{props.cwd}</Text>
        {props.onClose && <IconButton label="Close terminal" icon="close" size={12} onPress={props.onClose} />}
      </View>
      <Scroll class="min-h-0 flex-1" contentClass="gap-1.5 p-3">
        <Text class="font-mono text-xs text-[#64caa3]">Devcroft demo terminal</Text>
        {() => lines().map((line) => <Text class="font-mono text-xs text-[#d5d5dd]">{line}</Text>)}
        <View class="flex-row items-center gap-2">
          <Text class="font-mono text-xs text-[#64caa3]">$</Text>
          <Input accessibilityLabel="Terminal command" class="h-6 flex-1 font-mono text-xs text-[#e7e7ed]" value={command()} onChange={({ value }) => command.set(value)} onSubmit={({ text }) => run(text)} autoCorrect={false} />
        </View>
      </Scroll>
    </View>
  );
}

function ArtifactPreview(props: { item: InspectorItem }) {
  const step = signal(1);
  const preview = signal(true);
  const sample = signal("qdr-prod-eu-01");
  const share = signal(false);
  const steps = [
    { title: "cluster-service", subtitle: "IAM Check + Nonce", detail: "Resolve effective permissions and build cluster ID, user ID, and expiration claims." },
    { title: "AES-256-GCM Seal", subtitle: "RawURLEncoding", detail: "AES-256-GCM with a 12-byte CSPRNG nonce, encoded with unpadded base64.RawURLEncoding." },
    { title: "Traefik Auth Middleware", subtitle: "local:v1:<unpadded_b64>", detail: "The middleware unwraps the cookie and validates its claims." },
  ];
  const activeStep = () => steps[step()];
  return (
    <View class={`${shellClass} gap-4 p-4`}>
      <View class="flex-row gap-2">
        <ToolbarButton label="Preview" icon="layers" selected={preview()} onPress={() => preview.set(true)} />
        <ToolbarButton label="Source" icon="code" selected={!preview()} onPress={() => preview.set(false)} />
      </View>
      {() => !preview() ? <Text class="font-mono text-xs text-[#acbdf8]">{JSON.stringify({ artifact: props.item.title, revision: props.item.meta, steps: props.item.id === "token-flow" ? steps : undefined }, null, 2)}</Text>
        : props.item.id === "token-flow" ? (
          <View class="gap-3">
            <View class="flex-row flex-wrap items-center justify-center gap-2 rounded-xl border border-[#2d2a36] bg-[#121216] p-5">
              {steps.map((node, index) => (
                <>
                  {index > 0 && <Icon name="right" color="#78a5f5" size={16} />}
                  <Button class="gap-1 rounded-lg border border-[#3b3745] bg-[#1a1920] px-3 py-3 selected:border-[#a78bfa] selected:bg-[#252032]"
                    selected={step() === index} onPress={() => step.set(index)}>
                    <Text class="text-[12px] font-semibold text-[#e9e2fc]">{node.title}</Text>
                    <Text class="font-mono text-[10px] text-[#b5a3df]">{node.subtitle}</Text>
                  </Button>
                </>
              ))}
            </View>
            <View class="gap-1 rounded-lg border border-[#2d2a36] bg-[#121216] px-3 py-2">
              <Text class="text-xs font-semibold text-[#dac9fc]">{activeStep().title}</Text>
              <Text class={secondaryClass}>{activeStep().detail}</Text>
            </View>
          </View>
        ) : props.item.id === "cookie-inspector" ? (
          <View class="gap-2">
            <Text class={secondaryClass}>Cluster ID</Text>
            <Input accessibilityLabel="Cluster ID" value={sample()} onChange={({ value }) => sample.set(value)} class="h-8 rounded-md border border-[#373743] px-2 font-mono text-xs text-white" />
            <Text class="font-mono text-xs text-[#9ed4be]">{JSON.stringify({ cluster_id: sample(), ttl: "15m" }, null, 2)}</Text>
          </View>
        ) : (
          <View class="gap-3">
            <Text class={secondaryClass}>Anyone with the link can view this draft.</Text>
            <ToolbarButton label={share() ? "Revoke demo link" : "Create demo link"} icon="branch" onPress={() => share.update((value) => !value)} />
            {share() && <Text class="font-mono text-xs text-[#9ed4be]">https://devcroft.example/share/demo-draft</Text>}
          </View>
        )}
    </View>
  );
}

function ContextChat(props: { item: InspectorItem }) {
  const review = props.item.section === "pull-requests";
  const messages = signal<string[]>([]);
  const draft = signal("");
  const submit = (text: string) => {
    if (!text.trim()) return;
    messages.update((previous) => [...previous, text.trim(), props.item.detail]);
    draft.set("");
  };

  return (
    <View class="w-[260px] shrink-0 border-l border-[#28282f] bg-[#101014]">
      <View class="h-9 flex-row items-center gap-2 border-b border-[#28282f] px-3">
        <Icon name={review ? "branch" : "layers"} color="#a78bfa" size={14} />
        <Text class="text-xs font-semibold text-[#e1ddef]">{review ? "PR Review Chat" : "Artifact Chat"}</Text>
      </View>
      {() => messages().length ? (
        <Scroll class="min-h-0 flex-1" contentClass="gap-2 p-3">
          {messages().map((message, index) => <Text class={`rounded-lg p-2 text-xs ${index % 2 === 0 ? "bg-[#222230] text-[#eeeef2]" : "bg-[#17171c] text-[#bfbfc9]"}`}>{message}</Text>)}
        </Scroll>
      ) : (
        <View class="flex-1 items-center justify-center gap-3 p-4">
          <Icon name={review ? "branch" : "layers"} color="#a78bfa" size={21} />
          <Text class="text-center text-[13px] font-semibold text-[#e1ddef]">{props.item.title}</Text>
          <Text class="text-center text-[11px] text-[#a5a5b2]">{review ? "Review this PR and draft line comments." : "Ask about the artifact or reference a diagram step."}</Text>
          <ToolbarButton label={review ? "Summarize PR" : "Explain Artifact"} icon="spark" onPress={() => submit(review ? "Summarize this pull request." : "Explain this artifact.")} />
        </View>
      )}
      <View class="m-3 gap-1 rounded-lg border border-[#34343c] bg-[#18181e] p-2">
        <Input class="h-8 text-xs text-white placeholder:text-[#858591]" accessibilityLabel={review ? "PR review message" : "Artifact chat message"} placeholder={review ? "Ask about this PR…" : "Ask about this artifact…"} value={draft()} onChange={({ value }) => draft.set(value)} onSubmit={({ text }) => submit(text)} />
        <View class="items-end"><IconButton label="Send contextual message" icon="send" size={13} onPress={() => submit(draft())} /></View>
      </View>
    </View>
  );
}

export function WorkspaceDetail(props: {
  item?: InspectorItem;
  tool?: TaskTool;
  workspace: PreviewWorkspace;
  onBack?: () => void;
  onApprove: (item: InspectorItem) => void;
  resolvedComments: string[];
  onResolve: (id: string) => void;
}) {
  const editorValues = signal<Record<string, string>>({});
  const diffMode = signal<(typeof diffModes)[number]>("Against base");
  const file = signal(0);
  const itemId = computed(() => props.item?.id);
  const viewed = signal<string[]>([]);
  const fileKey = () => `${itemId() ?? props.workspace.id}/${currentFile().name}`;
  effect(() => {
    itemId();
    file.set(0);
  });
  const editor = () => props.tool === "editor";
  const files = () => props.item?.id === "config-diff" || props.item?.id === "pr-19" ? demoFiles.slice(2) : demoFiles.slice(0, 2);
  const currentFile = () => files()[file()] ?? files()[0];
  const title = () => props.item?.title ?? taskTools.find(({ id }) => id === props.tool)?.title;
  const oldCode = () => diffMode() === "Uncommitted" ? currentFile().after : currentFile().before;
  const newCode = () => diffMode() === "Uncommitted" ? `${currentFile().after}\n// Validate routing before release.\n` : currentFile().after;
  const codeView = () => editor() || props.tool === "diff" || props.item?.section === "repositories" || props.item?.section === "pull-requests";

  const withChat = () => (props.item?.section === "artifacts" || props.item?.section === "pull-requests") && windowSize().width >= 1000;
  const review = () => props.item?.section === "pull-requests";

  return (
    <View class="min-h-0 min-w-0 flex-1 flex-row">
      {props.tool === "terminal" ? (
        <DemoTerminal cwd={`${workspacePath(props.workspace)}/repos`} onClose={props.onBack} />
      ) : (
        <View class="min-h-0 min-w-0 flex-1 gap-3 p-4">
          <View class="flex-row flex-wrap items-center gap-2">
            {props.onBack && <ToolbarButton label="Back to conversation" icon="panelLeft" onPress={props.onBack} />}
            {props.item?.meta && <Text class="text-[11px] text-[#a5a5b2]">{props.item.meta}</Text>}
            {props.item?.checks && <Text class="text-[11px] text-[#64caa3]">CI {props.item.checks.toLowerCase()}</Text>}
            {props.item?.unresolved !== undefined && <Text class="text-[11px] text-[#f2bb62]">{props.item.unresolved} unresolved</Text>}
            {props.tool === "diff" && diffModes.map((mode) => <ToolbarButton label={mode} icon="branch" selected={diffMode() === mode} onPress={() => diffMode.set(mode)} />)}
            {props.tool === "diff" && diffMode() === "Checkpoints" && <Text class="font-mono text-[10px] text-[#ae98ed]">a1b2c3d</Text>}
          </View>
          <Text class={titleClass}>{title()}</Text>
          {props.item?.detail && props.item.section !== "threads" && <Text class={secondaryClass}>{props.item.detail}</Text>}
          {() => codeView() ? (
            <View class={`${shellClass} min-h-0 flex-1 flex-row`}>
              <View class="w-[140px] shrink-0 gap-1 border-r border-[#28282f] p-2">
                <Text class="px-1 py-1 text-[10px] font-semibold uppercase text-[#8b8b98]">{editor() ? "Explorer" : "Changed files"}</Text>
                {files().map(({ name }, index) => <ToolbarButton label={name} icon="file" selected={file() === index} onPress={() => file.set(index)} />)}
                {review() && <Text class="px-1 py-1 text-[10px] text-[#a5a5b2]">{files().filter(({ name }) => viewed().includes(`${itemId()}/${name}`)).length}/{files().length} viewed</Text>}
              </View>
              <View class="min-w-0 flex-1">
                <View class="h-8 shrink-0 flex-row items-center border-b border-[#28282f] px-2">
                  {editor() ? files().map(({ name }, index) => <ToolbarButton label={name} icon="file" selected={file() === index} onPress={() => file.set(index)} />)
                    : <Text class="min-w-0 flex-1 line-clamp-1 font-mono text-[11px] text-[#a5a5b2]">{currentFile().name}</Text>}
                  {review() && <ToolbarButton label={viewed().includes(fileKey()) ? "Viewed" : "Mark viewed"} icon="check" onPress={() => viewed.update((previous) => previous.includes(fileKey()) ? previous.filter((id) => id !== fileKey()) : [...previous, fileKey()])} />}
                </View>
                {editor() ? (
                  <Editor class="min-h-0 flex-1" value={editorValues()[fileKey()] ?? currentFile().after} language={currentFile().name} onChange={({ value }) => editorValues.update((values) => ({ ...values, [fileKey()]: value }))} />
                ) : (
                  <DiffView class="min-h-0 flex-1" oldValue={oldCode()} newValue={newCode()} language={currentFile().name} layout="unified" softWrap
                    annotations={props.item?.unresolved && !props.resolvedComments.includes(fileKey())
                      ? [{ id: fileKey(), side: "new", line: itemId() === "pr-19" ? 2 : 4 }] : []}
                    renderAnnotation={({ id }) => (
                      <View class="gap-1.5 border border-[#624819] bg-[#221c14] p-2">
                        <Text class="text-[11px] font-semibold text-[#f2bb62]">Review comment · Unresolved</Text>
                        <Text class="text-xs text-[#d9d3ca]">{itemId() === "pr-19" ? "Should staging route to the new endpoint after the service PR merges?" : file() === 0 ? "Can we distinguish an upstream IAM failure from a permission denial?" : "Can we cover legacy cookies with an unpadded payload?"}</Text>
                        <ToolbarButton label="Resolve comment" icon="check" onPress={() => props.onResolve(id)} />
                      </View>
                    )}
                  />
                )}
              </View>
            </View>
          ) : props.item?.section === "artifacts" ? <Scroll class="min-h-0 flex-1" contentClass="grow justify-center py-3"><ArtifactPreview item={props.item} /></Scroll>
            : props.item?.section === "threads" ? (
              <View class="gap-3">
                <AgentCard item={props.item} />
                {props.item.status === "Blocked" && <ToolbarButton label="Approve request" icon="check" onPress={() => props.onApprove(props.item!)} />}
              </View>
            ) : (
              <View class={`${shellClass} gap-2 p-4`}>
                <Text class="text-sm font-semibold text-[#e7e0fc]">Security & routing audit</Text>
                <Text class={secondaryClass}>The independent review verified the IAM checks and staging route. Two suggestions are ready to address in Main.</Text>
              </View>
            )}
        </View>
      )}
      {withChat() && <ContextChat item={props.item!} />}
    </View>
  );
}

const settingsSections = ["General & Profile", "Repositories & Branches", "Agent Defaults & Rules", "Environment & Hooks"];

export function WorkspaceSettings(props: { workspace: PreviewWorkspace; section: string; onSave: (workspace: PreviewWorkspace) => void }) {
  const name = signal(props.workspace.name);
  const initials = signal(props.workspace.initials);
  const root = signal(workspacePath(props.workspace));
  const color = signal(props.workspace.color);
  const profile = signal(props.workspace.category);
  return (
    <Scroll class="min-h-0 flex-1" contentClass="gap-4 p-5">
      <Text class={titleClass}>{props.section}</Text>
      {props.section === settingsSections[0] ? (
        <View class={`${shellClass} max-w-[640px] gap-3 p-4`}>
          <Text class="text-xs font-semibold text-[#dddde5]">Workspace name</Text>
          <View class="flex-row items-center gap-2">
            <WorkspaceMark initials={initials()} color={color()} size="large" />
            <Input accessibilityLabel="Workspace name" value={name()} onChange={({ value }) => name.set(value)} class="h-9 flex-1 rounded-md border border-[#35353c] px-2 text-sm text-white" />
          </View>
          <View class="flex-row gap-3">
            <View class="w-[100px] gap-1">
              <Text class="text-xs font-semibold text-[#dddde5]">Badge code</Text>
              <Input accessibilityLabel="Badge code" maxLength={3} value={initials()} onChange={({ value }) => initials.set(value.toUpperCase())} class="h-8 rounded-md border border-[#35353c] px-2 font-mono text-xs text-white" />
            </View>
            <View class="min-w-0 flex-1 gap-1">
              <Text class="text-xs font-semibold text-[#dddde5]">Root path</Text>
              <Input accessibilityLabel="Root path" value={root()} onChange={({ value }) => root.set(value)} class="h-8 rounded-md border border-[#35353c] px-2 font-mono text-xs text-white" />
            </View>
          </View>
          <View class="flex-row gap-2">
            {["#059669", "#365bdc", "#a52d59", "#b86721", "#8461bf"].map((accent) => (
              <Button accessibilityLabel={`Workspace accent ${accent}`} class="h-6 w-6 rounded-md border-2" style={{ backgroundColor: accent, borderColor: color() === accent ? "#f4f4f6" : accent }} onPress={() => color.set(accent)} />
            ))}
          </View>
          <View class="flex-row gap-2">
            {(["Work", "Personal"] as const).map((category) => <Button class={toolbarButtonClass} selected={profile() === category} onPress={() => profile.set(category)}><WorkspaceBadge category={category} /></Button>)}
          </View>
          <ToolbarButton label="Save workspace" icon="check" onPress={() => { if (name().trim() && initials().trim() && root().trim()) props.onSave({ ...props.workspace, name: name().trim(), initials: initials().trim(), rootPath: root().trim(), color: color(), category: profile() }); }} />
        </View>
      ) : (
        <View class={`${shellClass} max-w-[640px] gap-3 p-4`}>
          {props.section === settingsSections[1] ? (
            <Text class={secondaryClass}>{props.workspace.repositoryCount} repositories · Default branch: main</Text>
          ) : props.section === settingsSections[2] ? (
            <Text class={secondaryClass}>Claude Opus 4.6 · High effort · Review requests before granting permission</Text>
          ) : <Text class={secondaryClass}>Workspace environment · No configured hooks</Text>}
        </View>
      )}
    </Scroll>
  );
}

export { settingsSections };
