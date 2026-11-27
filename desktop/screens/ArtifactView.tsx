import { Scroll, Text, View, batch, computed, effect, signal, windowSize, type InputRef } from "nsh";
import { Button, Editor, Input } from "nsh/base";
import { WorkspaceModelPicker } from "./WorkspaceModelPicker";
import { defaultModelSelection, type ModelSelection } from "./workspaceModels";
import type { InspectorItem } from "./workspacePreview";
import { Icon, IconButton, StatusDot } from "./workspaceUI";

const tokenSteps = [
  {
    title: "cluster-service",
    subtitle: "IAM Check + Nonce",
    detail: "Resolve effective permissions via GetEffectivePermissions and generate a 12-byte CSPRNG nonce for the cluster session.",
  },
  {
    title: "AES-256-GCM Seal",
    subtitle: "RawURLEncoding",
    detail: "AES-256-GCM with 12-byte CSPRNG nonce, encoded with unpadded base64.RawURLEncoding.",
  },
  {
    title: "Traefik Auth Middleware",
    subtitle: "local:v1:<unpadded_b64>",
    detail: "Validates the local:v1 cookie prefix, unwraps the AES-GCM payload, and checks cluster claims before proxying.",
  },
];

function artifactSource(item: InspectorItem) {
  if (item.id === "token-flow") {
    return [
      "<!doctype html>",
      "<html lang=\"en\">",
      "<body>",
      "  <section data-artifact=\"token-encryption-flow\" data-version=\"v3\">",
      "    <div class=\"node\" data-step=\"cluster-service\">IAM Check + Nonce</div>",
      "    <div class=\"node active\" data-step=\"aes-256-gcm-seal\">RawURLEncoding</div>",
      "    <div class=\"node\" data-step=\"traefik-middleware\">local:v1:&lt;unpadded_b64&gt;</div>",
      "  </section>",
      "</body>",
      "</html>",
    ].join("\n");
  }
  return JSON.stringify({
    artifact: item.title,
    type: item.subtitle ?? "Interactive HTML",
    revision: item.meta ?? "v1",
    source: item.source ?? "Workspace",
    summary: item.detail,
  }, null, 2);
}

export function ArtifactView(props: {
  item: InspectorItem;
  mode: "preview" | "source";
  chatOpen: boolean;
  onToggleChat: () => void;
}) {
  const step = signal(1);
  const sample = signal("qdr-prod-eu-01");
  const share = signal(false);
  const messagesByArtifact = signal<Record<string, { author: "user" | "assistant"; text: string }[]>>({});
  const draft = signal("");
  const modelSelection = signal<ModelSelection>(defaultModelSelection);
  let chatInput: InputRef | undefined;

  const itemId = computed(() => props.item.id);
  effect(() => {
    itemId();
    step.set(1);
    draft.set("");
  });

  const activeElement = () => props.item.id === "token-flow"
    ? tokenSteps[step()].title
    : props.item.id === "cookie-inspector"
      ? "Cookie Payload"
      : "Share Link";

  const messages = () => messagesByArtifact()[props.item.id] ?? [];

  const submit = (raw: string) => {
    const text = raw.trim();
    if (!text) return;
    const reply = props.item.id === "token-flow"
      ? `${tokenSteps[step()].title}: ${tokenSteps[step()].detail}`
      : props.item.detail;
    batch(() => {
      messagesByArtifact.update((entries) => ({
        ...entries,
        [props.item.id]: [...(entries[props.item.id] ?? []), { author: "user", text }, { author: "assistant", text: reply }],
      }));
      draft.set("");
    });
  };

  const referenceElement = () => {
    const token = `@${props.item.title} (${activeElement()}) `;
    const existing = draft();
    const prefix = existing && !existing.endsWith(" ") ? `${existing} ` : existing;
    batch(() => {
      if (!props.chatOpen) props.onToggleChat();
      draft.set(`${prefix}${token}`);
    });
    chatInput?.focus();
  };

  const showChat = computed(() => props.chatOpen && windowSize().width >= 960);
  const showChatOverlay = computed(() => props.chatOpen && windowSize().width < 960 && windowSize().width >= 640);
  const sourceMeta = () => [props.item.source, props.item.time].filter(Boolean).join(" · ");
  const taskTag = () => props.item.source?.split(" · ")[0];

  return (
    <View accessibilityLabel="Artifact viewer" class="relative min-h-0 min-w-0 flex-1 flex-row bg-[#0a0a0c]">
      <View class="min-h-0 min-w-0 flex-1">
        <View class="h-9 shrink-0 flex-row items-center gap-2 border-b border-[#222228] bg-[#0e0e12] px-3.5">
          <Text class="min-w-0 flex-1 line-clamp-1 text-[11px] text-[#838391]">
            {props.item.detail}{sourceMeta() ? ` · ${sourceMeta()}` : ""}
          </Text>
          <View class="shrink-0 rounded border border-[#3d3458] bg-[#1b1729] px-2 py-0.5">
            <Text class="font-mono text-[10.5px] text-[#c8b6fb]">{activeElement()}</Text>
          </View>
          <Button
            accessibilityLabel="Reference in chat"
            onPress={referenceElement}
            class="h-6 shrink-0 flex-row items-center gap-1 rounded-md border border-[#2c2c35] bg-[#16161c] px-2 hover:bg-[#22222a] focus-visible:border-[#729ce3]"
          >
            <Icon name="link" size={11} color="#7aa2f7" />
            <Text class="text-[11px] font-medium text-[#d6d6e0]">Reference in chat</Text>
          </Button>
        </View>

        {() => props.mode === "source" ? (
          <View class="min-h-0 flex-1 bg-[#0b0b0e] pt-1.5">
            <Editor
              accessibilityLabel={`Artifact source: ${props.item.title}`}
              class="min-h-0 flex-1 bg-[#0b0b0e]"
              value={artifactSource(props.item)}
              language={props.item.id === "token-flow" ? "index.html" : "artifact.json"}
              readOnly
              fontSize={12.5}
              lineHeight={21}
              folding={false}
              indentGuides={false}
              activeLine={false}
              classes={{
                gutter: "bg-[#0b0b0e] px-3",
                lineNumber: "text-[#545462]",
                content: "bg-[#0b0b0e] px-2",
              }}
            />
          </View>
        ) : (
          <Scroll class="min-h-0 flex-1" contentClass="grow items-center justify-center gap-3 p-6">
            {props.item.id === "token-flow" ? (
              <View class="w-full max-w-[660px] gap-3">
                <View class="flex-row flex-wrap items-center justify-center gap-3 rounded-xl border border-[#24242d] bg-[#101015] px-6 py-9">
                  {tokenSteps.map((node, index) => {
                    const selected = () => step() === index;
                    return (
                      <>
                        {index > 0 && (
                          <View class="flex-row items-center">
                            <View class="h-[1.5px] w-6 bg-[#5c8ef7]" />
                            <Icon name="right" color="#5c8ef7" size={12} />
                          </View>
                        )}
                        <Button
                          accessibilityLabel={node.title}
                          selected={selected()}
                          onPress={() => step.set(index)}
                          class="min-w-[144px] items-center justify-center gap-1 rounded-xl border border-[#2b2b36] bg-[#14141a] px-4 py-4 hover:border-[#3c3c4b] selected:border-[#7c65d6] selected:bg-[#191628] focus-visible:border-[#8e76eb]"
                        >
                          <Text class={`text-[12px] font-semibold ${selected() ? "text-[#f2f0fa]" : "text-[#d5d5df]"}`}>{node.title}</Text>
                          <Text class={`font-mono text-[10.5px] ${selected() ? "text-[#b5a0f8]" : "text-[#7a7a8a]"}`}>{node.subtitle}</Text>
                        </Button>
                      </>
                    );
                  })}
                </View>
                <View class="gap-1 rounded-xl border border-[#24242d] bg-[#101015] px-4 py-3">
                  <View class="flex-row items-center gap-2">
                    <View class="h-1.5 w-1.5 rounded-sm bg-[#9b82f6]" />
                    <Text class="text-[12px] font-semibold text-[#ececf2]">{tokenSteps[step()].title}</Text>
                  </View>
                  <Text class="pl-3.5 text-[12px] leading-[18px] text-[#8d8d9b]">{tokenSteps[step()].detail}</Text>
                </View>
              </View>
            ) : props.item.id === "cookie-inspector" ? (
              <View class="w-full max-w-[540px] gap-3 rounded-xl border border-[#24242d] bg-[#101015] p-5">
                <Text class="text-[12px] font-semibold text-[#e6e6ee]">Cluster ID</Text>
                <Input
                  accessibilityLabel="Cluster ID"
                  value={sample()}
                  onChange={({ value }) => sample.set(value)}
                  class="h-9 rounded-lg border border-[#32323d] bg-[#0c0c10] px-3 font-mono text-xs text-white"
                />
                <View class="rounded-lg border border-[#23232c] bg-[#0b0b0e] p-3">
                  <Text class="font-mono text-xs text-[#74d6af]">
                    {JSON.stringify({ cluster_id: sample(), encoding: "base64.RawURLEncoding", prefix: "local:v1:", ttl: "15m" }, null, 2)}
                  </Text>
                </View>
              </View>
            ) : (
              <View class="w-full max-w-[540px] gap-3 rounded-xl border border-[#24242d] bg-[#101015] p-5">
                <Text class="text-[13px] font-semibold text-[#ededf2]">Read-Only Share Link</Text>
                <Text class="text-[12px] text-[#8d8d9b]">Anyone with the signed link can inspect this draft without modifying workspace state.</Text>
                <Button
                  accessibilityLabel={share() ? "Revoke demo link" : "Create demo link"}
                  onPress={() => share.update((v) => !v)}
                  class="h-8 self-start flex-row items-center gap-1.5 rounded-lg border border-[#343440] bg-[#191922] px-3 hover:bg-[#23232e]"
                >
                  <Icon name="link" size={12} color="#7aa2f7" />
                  <Text class="text-xs font-medium text-[#e6e6ee]">{share() ? "Revoke demo link" : "Create demo link"}</Text>
                </Button>
                {share() && <Text class="font-mono text-xs text-[#74d6af]">https://devcroft.example/share/demo-draft</Text>}
              </View>
            )}
          </Scroll>
        )}
      </View>

      {() => (showChat() || showChatOverlay()) && (
        <View
          accessibilityLabel="Artifact Chat panel"
          class={`w-[328px] shrink-0 border-l border-[#24242a] bg-[#0e0e12] ${showChatOverlay() ? "absolute bottom-0 right-0 top-0 z-10 shadow-xl" : "min-h-0"}`}
        >
          <View class="h-9 shrink-0 flex-row items-center justify-between border-b border-[#24242a] px-3">
            <View class="flex-row items-center gap-1.5">
              <Icon name="spark" size={12} color="#a78bfa" />
              <Text class="text-[12px] font-semibold text-[#e6e6ee]">Artifact Chat</Text>
            </View>
            <IconButton label="Close Artifact Chat" icon="right" size={12} class="h-6 w-6" onPress={props.onToggleChat} />
          </View>

          {() => messages().length > 0 ? (
            <Scroll class="min-h-0 flex-1" scrollbar={false} contentClass="gap-2.5 p-3">
              {messages().map((entry) => (
                <View class={`gap-1 rounded-xl border p-2.5 ${entry.author === "user" ? "border-[#2d2d38] bg-[#181822]" : "border-[#25252e] bg-[#121217]"}`}>
                  <Text class="text-[10.5px] font-semibold text-[#9a9aa8]">{entry.author === "user" ? "Emruz Hossain" : "Devcroft"}</Text>
                  <Text class="text-[12px] leading-[18px] text-[#dcdce4]">{entry.text}</Text>
                </View>
              ))}
            </Scroll>
          ) : (
            <View class="min-h-0 flex-1 items-center justify-center gap-3 px-6">
              <View class="h-9 w-9 items-center justify-center rounded-xl border border-[#3a3154] bg-[#1b1729]">
                <Icon name="layers" size={16} color="#a78bfa" />
              </View>
              <Text class="text-center text-[13px] font-semibold text-[#ededf2]">{props.item.title}</Text>
              <Text class="text-center text-[11.5px] leading-[17px] text-[#838391]">
                Fresh AI session scoped to this artifact. Reference any diagram element or source lines, or explain how it works below.
              </Text>
              <Button
                accessibilityLabel="Explain Artifact"
                onPress={() => submit(`Explain ${props.item.title}.`)}
                class="mt-1 h-9 flex-row items-center justify-center gap-1.5 rounded-lg bg-[#ededf2] px-6 hover:bg-white focus-visible:border-[#729ce3]"
              >
                <Icon name="spark" size={12} color="#16161c" />
                <Text class="text-[12px] font-semibold text-[#141419]">Explain Artifact</Text>
              </Button>
              <Text class="mt-1 font-mono text-[10px] text-[#6d6d7b]">
                {[props.item.meta, taskTag(), props.item.time].filter(Boolean).join(" · ")}
              </Text>
            </View>
          )}

          <View class="shrink-0 gap-2 p-2.5">
            <View class="flex-row flex-wrap items-center gap-1.5">
              <Button
                accessibilityLabel="Check edge cases"
                onPress={() => { draft.set("Check edge cases for nonce reuse and invalid padding."); chatInput?.focus(); }}
                class="h-6 flex-row items-center gap-1 rounded-md border border-[#292931] bg-[#141418] px-2 hover:bg-[#1e1e26]"
              >
                <Icon name="reply" size={10} color="#8a8a98" />
                <Text class="text-[10.5px] text-[#a5a5b3]">Check edge cases</Text>
              </Button>
            </View>
            <View class="gap-2 rounded-xl border border-[#2d2d35] bg-[#141418] px-3 pb-2 pt-2">
              <Input
                ref={(node) => { chatInput = node; }}
                class="h-8 text-[12px] text-[#ededf1] placeholder:text-[#7d7d8a]"
                accessibilityLabel="Artifact chat message"
                placeholder={`Ask about ${props.item.title}...`}
                value={draft()}
                onChange={({ value }) => draft.set(value)}
                onSubmit={({ text }) => submit(text)}
                multiline
                submitBehavior="submit"
              />
              <View class="flex-row items-center justify-between gap-1.5">
                <Button disabled accessibilityLabel="Attach file" class="h-6 w-6 items-center justify-center opacity-55">
                  <Icon name="clip" size={14} />
                </Button>
                <View class="min-w-0 flex-row items-center gap-1">
                  <WorkspaceModelPicker compact value={modelSelection()} onChange={(next) => modelSelection.set(next)} />
                  <Button
                    accessibilityLabel="Send contextual message"
                    disabled={!draft().trim()}
                    class="h-6 w-6 shrink-0 items-center justify-center rounded-full bg-[#e8e8ee] hover:bg-white disabled:opacity-65"
                    onPress={() => submit(draft())}
                  >
                    <Icon name="send" size={12} color="#1b1b21" />
                  </Button>
                </View>
              </View>
            </View>
          </View>
        </View>
      )}
    </View>
  );
}
