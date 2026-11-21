import {
  Scroll,
  Text,
  View,
  type ViewRef,
  WebView,
  cleanup,
  computed,
  effect,
  keymap,
  signal,
} from "nsh";
import {
  type DiffAnnotation,
  type DiffLineRange,
  DiffView,
  Editor,
  type EditorRef,
  ResizablePanel,
  ResizablePanelGroup,
  TextView,
} from "nsh/base";
import {
  type EventSubscription,
  GhosttyTerminal,
  PreviewHost,
  type RuntimeRequestDto,
  type TimelineItemDto,
} from "devcroft-next/native";
import {
  type ArtifactBridgeEvent,
  SAMPLE_ARTIFACT_INNER_HTML,
  buildArtifactHostHtml,
  parseArtifactMessage,
} from "./artifactSandbox";

export type Connection = Awaited<ReturnType<typeof PreviewHost.connect>>;
type PaneId = "c" | "t" | "d" | "a" | "e";

type GhosttyTerminalRef = {
  focus(): void;
  sendText(text: string): Promise<boolean>;
  text(): Promise<string>;
  reset(): void;
};

const PANE_LABELS: Record<PaneId, string> = {
  c: "Chat & Approvals [c]",
  t: "Ghostty Terminal [t]",
  d: "DiffView [d]",
  a: "Sandboxed WebView [a]",
  e: "Quick Editor [e]",
};

const SPIKE_THREAD_ID = "spike-thread";
const SPIKE_TASK_ID = "spike-task";

const FALLBACK_PATCH = `diff --git a/src/lib.rs b/src/lib.rs
index 1111111..2222222 100644
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,3 +1,4 @@
 pub fn spike_status() -> &'static str {
-    "bootstrap"
+    // Streamed over gRPC on the preview UDS
+    "grpc-ready"
 }
`;

function nextCommandId(prefix: string): string {
  return `${prefix}-${Date.now()}-${Math.random().toString(16).slice(2, 8)}`;
}

export function SpikeWorkbench(props: { connection: Connection }) {
  const activePane = signal<PaneId>("c");
  const jumpOpen = signal(false);

  // Chat / live run state
  const threadItems = signal<TimelineItemDto[]>([]);
  const streamingDelta = signal("");
  const pendingRequests = signal<RuntimeRequestDto[]>([]);
  const runStatusNote = signal("idle");
  const threadHighWater = signal(0);
  const hostError = signal<string | null>(null);

  // Terminal state
  const terminalId = signal<string | null>(null);
  const terminalStatus = signal("detached");
  let terminalRef: GhosttyTerminalRef | undefined;

  // DiffView state
  const diffTitle = signal("Sample Multi-Repo Unified Diff");
  const diffPatch = signal(FALLBACK_PATCH);
  const selectedRange = signal<DiffLineRange | null>(null);
  const annotations = signal<DiffAnnotation[]>([]);
  const annotationNotes = signal<Record<string, string>>({});

  // Sandboxed Artifact WebView state
  const artifactHtml = buildArtifactHostHtml(SAMPLE_ARTIFACT_INNER_HTML);
  const artifactBridgeNote = signal("waiting for sandbox bridge");
  const lastArtifactSelection = signal<ArtifactBridgeEvent | null>(null);

  // Editor state
  const editorValue = signal(
    "// Milestone 1 NSH Quick Editor\npub fn checkout_strategy() -> &'static str {\n    \"cow_clone\"\n}\n",
  );
  let editorRef: EditorRef | undefined;
  let chatPaneRef: ViewRef | undefined;
  let diffPaneRef: ViewRef | undefined;
  let artifactPaneRef: ViewRef | undefined;

  let subscription: EventSubscription | null = null;
  let disposed = false;

  const focusPane = (pane: PaneId) => {
    activePane.set(pane);
    jumpOpen.set(false);
    switch (pane) {
      case "t":
        terminalRef?.focus();
        break;
      case "e":
        editorRef?.focus();
        break;
      case "c":
        chatPaneRef?.focus();
        break;
      case "d":
        diffPaneRef?.focus();
        break;
      case "a":
        artifactPaneRef?.focus();
        break;
    }
  };

  // Global Cmd+J shortcut works even while focused inside Editor, GhosttyTerminal, or WebView.
  const unbindJump = keymap.bind(
    "mod+j",
    () => {
      jumpOpen.update((open) => !open);
    },
    { when: "always" },
  );
  cleanup(unbindJump);

  // Modal jump keys are only bound while the Jump HUD is open so normal typing is undisturbed.
  effect(() => {
    if (!jumpOpen()) return;
    return keymap.bind(
      {
        c: () => focusPane("c"),
        t: () => focusPane("t"),
        d: () => focusPane("d"),
        a: () => focusPane("a"),
        e: () => focusPane("e"),
        escape: () => jumpOpen.set(false),
      },
      { when: "always" },
    );
  });

  const refreshThreadSnapshot = async (resubscribe = false) => {
    try {
      const snap = await PreviewHost.getThread(SPIKE_THREAD_ID, 50);
      if (disposed) return;
      threadItems.set(snap.items);
      pendingRequests.set(snap.pendingRequests);
      threadHighWater.set(snap.highWaterSeq);
      const latestRun = snap.runs.at(-1);
      if (latestRun) {
        runStatusNote.set(`${latestRun.status} (${latestRun.runId.slice(0, 8)})`);
      }
      if (resubscribe) {
        subscription?.close();
        subscription = await PreviewHost.subscribeEvents(
          `thread:${SPIKE_THREAD_ID}`,
          snap.highWaterSeq,
          (env) => {
            if (disposed) return;
            if (env.resnapshotRequired) {
              void refreshThreadSnapshot(true);
              return;
            }
            if (env.kind === "stream_delta") {
              try {
                const payload = JSON.parse(env.payloadJson) as { delta?: string };
                if (payload.delta) {
                  streamingDelta.update((prev) => prev + payload.delta);
                }
              } catch {
                // Ignore malformed partial payload.
              }
            } else {
              if (env.kind === "run_settled") {
                streamingDelta.set("");
              }
              void refreshThreadSnapshot(false);
            }
          },
          (err) => {
            if (!disposed) hostError.set(`stream: ${err}`);
          },
        );
      }
      hostError.set(null);
    } catch (error) {
      if (!disposed) hostError.set(`thread: ${String(error)}`);
    }
  };

  const attachOrOpenTerminal = async () => {
    try {
      const existing = await PreviewHost.listTerminals();
      if (disposed) return;
      const alive = existing.find((item) => item.alive);
      const target = alive ?? (await PreviewHost.openTerminal(null, 80, 24, "spike-pty"));
      if (disposed) return;
      terminalId.set(target.terminalId);
      hostError.set(null);
    } catch (error) {
      if (!disposed) terminalStatus.set(`unavailable: ${String(error)}`);
    }
  };

  const loadSampleDiff = async () => {
    try {
      const sample = await PreviewHost.getSampleDiff();
      if (disposed) return;
      if (sample.unifiedPatch.trim().length > 0) {
        diffTitle.set(sample.title || diffTitle());
        diffPatch.set(sample.unifiedPatch);
      }
    } catch {
      // Fallback patch stays visible when mocked/unavailable.
    }
  };

  const triggerLiveRun = async (withApproval: boolean) => {
    try {
      streamingDelta.set("");
      const scriptSpec = withApproval
        ? {
            steps: [
              { kind: "ack_after_ms", ms: 20 },
              {
                kind: "request_permission",
                native_request_id: "spike-perm-1",
                title: "Approve task write inside sandbox",
                detail: "Scripted provider wants to apply verified change to spike target.",
                options: ["accept", "decline"],
              },
              { kind: "text_delta", text: "Permission accepted! ", delay_ms: 20 },
              { kind: "complete", text: "Permission accepted! Completed live host run cleanly." },
            ],
          }
        : {
            steps: [
              { kind: "ack_after_ms", ms: 15 },
              { kind: "text_delta", text: "Streaming ", delay_ms: 25 },
              { kind: "text_delta", text: "over gRPC ", delay_ms: 25 },
              { kind: "text_delta", text: "UDS cleanly.", delay_ms: 25 },
              { kind: "complete", text: "Streaming over gRPC UDS cleanly." },
            ],
          };
      const res = await PreviewHost.startRun(
        nextCommandId("run"),
        SPIKE_THREAD_ID,
        SPIKE_TASK_ID,
        withApproval
          ? "Request approval then report outcome."
          : "Stream status across gRPC UDS.",
        "write",
        JSON.stringify(scriptSpec),
      );
      if (!disposed && res.run) {
        runStatusNote.set(`${res.run.status} (${res.run.runId.slice(0, 8)})`);
      }
      await refreshThreadSnapshot(false);
    } catch (error) {
      if (!disposed) hostError.set(`startRun: ${String(error)}`);
    }
  };

  const resolveRequest = async (requestId: string, decision: "accept" | "decline") => {
    try {
      await PreviewHost.answerRequest(
        nextCommandId("ans"),
        requestId,
        decision,
        JSON.stringify({ decision }),
      );
      await refreshThreadSnapshot(false);
    } catch (error) {
      if (!disposed) hostError.set(`answerRequest: ${String(error)}`);
    }
  };

  const addAnchoredDiffNote = () => {
    const range = selectedRange();
    const side = range?.side ?? "new";
    const line = range?.start ?? 0;
    const id = `note-${annotations().length + 1}`;
    const label = range
      ? `Anchored note (${range.side} L${range.start + 1}..${range.end + 1})`
      : "Anchored note (new L1)";
    annotations.update((prev) => [...prev, { id, side, line }]);
    annotationNotes.update((prev) => ({ ...prev, [id]: label }));
  };

  const threadMarkdown = computed(() => {
    const lines = threadItems().map(
      (item) => `**${item.role}** (${item.kind}): ${item.content}`,
    );
    const delta = streamingDelta();
    if (delta.length > 0) {
      lines.push(`**assistant (streaming)**: ${delta}`);
    }
    if (lines.length === 0) {
      return "_No persisted items yet. Click **Start Live Run** or **Start Approval Run**._";
    }
    return lines.join("\n\n");
  });

  cleanup(() => {
    disposed = true;
    subscription?.close();
    subscription = null;
  });

  void refreshThreadSnapshot(true);
  void attachOrOpenTerminal();
  void loadSampleDiff();

  return (
    <View class="flex-1 min-h-0 bg-[#14161b] text-[#f3f4f6]">
      {/* Compact top bar */}
      <View class="flex-row flex-wrap items-center justify-between gap-2 border-b border-[#2a2f3a] bg-[#181b22] px-4 py-2">
        <View class="flex-row flex-wrap items-center gap-3">
          <Text class="text-sm font-semibold text-[#f3f4f6]">Devcroft Next · Spike</Text>
          <Text class="text-xs text-[#94a3b8]">
            {`Host ${props.connection.hostId.slice(0, 8)} · ${props.connection.channel} v${props.connection.protocolMajor} · ${props.connection.checkoutStrategy}`}
          </Text>
        </View>
        <View class="flex-row items-center gap-3">
          <Text class="text-xs text-[#7dd3fc]">
            {() => `Focus: ${PANE_LABELS[activePane()]}`}
          </Text>
          <View
            role="button"
            onPress={() => jumpOpen.update((v) => !v)}
            class="rounded border border-[#3a4254] bg-[#232834] px-2.5 py-1"
          >
            <Text class="text-xs text-[#e2e8f0]">Cmd+J Jump</Text>
          </View>
        </View>
      </View>

      {() =>
        jumpOpen() ? (
          <View class="border-b border-[#3b82f6] bg-[#172554] px-4 py-2 flex-row items-center justify-between">
            <Text class="text-xs font-medium text-[#dbeafe]">
              Jump: c Chat · t Terminal · d Diff · a Artifact · e Editor · Esc Cancel
            </Text>
            <View class="flex-row gap-2">
              {(["c", "t", "d", "a", "e"] as PaneId[]).map((key) => (
                <View
                  role="button"
                  onPress={() => focusPane(key)}
                  class="rounded bg-[#1e3a8a] px-2 py-0.5"
                >
                  <Text class="text-xs text-[#eff6ff]">{key}</Text>
                </View>
              ))}
            </View>
          </View>
        ) : null
      }

      {() =>
        hostError() ? (
          <View class="bg-[#451a1a] px-4 py-1.5">
            <Text class="text-xs text-[#fecaca]">{() => hostError() ?? ""}</Text>
          </View>
        ) : null
      }

      {/* 5-pane split layout */}
      <ResizablePanelGroup axis="horizontal" class="flex-1 min-h-0" handleClass="bg-[#2a2f3a]">
        {/* Left: Chat & Approvals (c) + Ghostty Terminal (t) */}
        <ResizablePanel size={480} minSize={260} class="min-h-0">
          <ResizablePanelGroup axis="vertical" class="flex-1 min-h-0" handleClass="bg-[#2a2f3a]">
            <ResizablePanel size={360} minSize={180} class="min-h-0">
              <View
                ref={(r) => {
                  chatPaneRef = r;
                }}
                focusable
                class={`flex-1 min-h-0 p-3 gap-2 border ${activePane() === "c" ? "border-[#60a5fa]" : "border-transparent"}`}
              >
                <View class="flex-row items-center justify-between">
                  <Text class="text-xs font-semibold text-[#e2e8f0]">[c] Live Host Thread</Text>
                  <Text class="text-xs text-[#94a3b8]">
                    {() => `${runStatusNote()} · seq ${threadHighWater()}`}
                  </Text>
                </View>
                <View class="flex-row flex-wrap gap-2">
                  <View
                    role="button"
                    onPress={() => void triggerLiveRun(false)}
                    class="rounded bg-[#2563eb] px-2.5 py-1"
                  >
                    <Text class="text-xs font-medium text-white">Start Live Run</Text>
                  </View>
                  <View
                    role="button"
                    onPress={() => void triggerLiveRun(true)}
                    class="rounded bg-[#4f46e5] px-2.5 py-1"
                  >
                    <Text class="text-xs font-medium text-white">Start Approval Run</Text>
                  </View>
                  <View
                    role="button"
                    onPress={() => void refreshThreadSnapshot(true)}
                    class="rounded border border-[#3a4254] bg-[#232834] px-2.5 py-1"
                  >
                    <Text class="text-xs text-[#e2e8f0]">Reconnect Snapshot</Text>
                  </View>
                </View>

                {() =>
                  pendingRequests().length > 0 ? (
                    <View class="gap-2 rounded border border-[#f59e0b] bg-[#2b2112] p-2.5">
                      {() =>
                        pendingRequests().map((req) => (
                          <View class="gap-1.5">
                            <Text class="text-xs font-semibold text-[#fde68a]">
                              {`Pending ${req.kind}: ${req.title}`}
                            </Text>
                            <Text class="text-xs text-[#fcd34d]">{req.detail}</Text>
                            <View class="flex-row gap-2">
                              <View
                                role="button"
                                onPress={() => void resolveRequest(req.requestId, "accept")}
                                class="rounded bg-[#16a34a] px-2.5 py-1"
                              >
                                <Text class="text-xs font-medium text-white">Approve</Text>
                              </View>
                              <View
                                role="button"
                                onPress={() => void resolveRequest(req.requestId, "decline")}
                                class="rounded bg-[#dc2626] px-2.5 py-1"
                              >
                                <Text class="text-xs font-medium text-white">Deny</Text>
                              </View>
                            </View>
                          </View>
                        ))
                      }
                    </View>
                  ) : null
                }

                <Scroll class="flex-1 min-h-0 rounded border border-[#2a2f3a] bg-[#1a1d24] p-2.5">
                  <TextView
                    markdown={threadMarkdown()}
                    options={{ streaming: true }}
                    selectable
                  />
                </Scroll>
              </View>
            </ResizablePanel>

            <ResizablePanel minSize={160} class="min-h-0">
              <View
                class={`flex-1 min-h-0 p-3 gap-2 border ${activePane() === "t" ? "border-[#60a5fa]" : "border-transparent"}`}
              >
                <View class="flex-row items-center justify-between">
                  <Text class="text-xs font-semibold text-[#e2e8f0]">
                    [t] GhosttyTerminal (gRPC PTY)
                  </Text>
                  <Text class="text-xs text-[#94a3b8]">{() => terminalStatus()}</Text>
                </View>
                <View class="flex-row gap-2">
                  <View
                    role="button"
                    onPress={() => void attachOrOpenTerminal()}
                    class="rounded border border-[#3a4254] bg-[#232834] px-2.5 py-1"
                  >
                    <Text class="text-xs text-[#e2e8f0]">Reconnect Terminal</Text>
                  </View>
                  <View
                    role="button"
                    onPress={() => void terminalRef?.sendText("echo devcroft-next-pty-ok\r")}
                    class="rounded border border-[#3a4254] bg-[#232834] px-2.5 py-1"
                  >
                    <Text class="text-xs text-[#e2e8f0]">Send Echo</Text>
                  </View>
                </View>
                <View class="flex-1 min-h-0 overflow-hidden rounded border border-[#2a2f3a] bg-[#0f1116]">
                  <GhosttyTerminal
                    ref={(r: unknown) => {
                      terminalRef = r as GhosttyTerminalRef;
                    }}
                    terminalId={terminalId()}
                    scrollback={2000}
                    fontSize={12}
                    lineHeight={17}
                    onStatusChange={(event) => terminalStatus.set(event.status)}
                  />
                </View>
              </View>
            </ResizablePanel>
          </ResizablePanelGroup>
        </ResizablePanel>

        {/* Right: DiffView (d), Sandboxed WebView (a), Quick Editor (e) */}
        <ResizablePanel minSize={280} class="min-h-0">
          <ResizablePanelGroup axis="vertical" class="flex-1 min-h-0" handleClass="bg-[#2a2f3a]">
            <ResizablePanel size={240} minSize={130} class="min-h-0">
              <View
                ref={(r) => {
                  diffPaneRef = r;
                }}
                focusable
                class={`flex-1 min-h-0 p-3 gap-2 border ${activePane() === "d" ? "border-[#60a5fa]" : "border-transparent"}`}
              >
                <View class="flex-row items-center justify-between">
                  <Text class="text-xs font-semibold text-[#e2e8f0]">
                    {() => `[d] ${diffTitle()}`}
                  </Text>
                  <View class="flex-row items-center gap-2">
                    <Text class="text-xs text-[#94a3b8]">
                      {() => {
                        const r = selectedRange();
                        return r ? `${r.side} L${r.start + 1}..${r.end + 1}` : "No selection";
                      }}
                    </Text>
                    <View
                      role="button"
                      onPress={addAnchoredDiffNote}
                      class="rounded border border-[#3a4254] bg-[#232834] px-2 py-0.5"
                    >
                      <Text class="text-xs text-[#e2e8f0]">Add Anchored Note</Text>
                    </View>
                  </View>
                </View>
                <View class="flex-1 min-h-0 overflow-hidden rounded border border-[#2a2f3a]">
                  <DiffView
                    patch={diffPatch()}
                    layout="unified"
                    onLineSelectionChange={(e) => selectedRange.set(e.range)}
                    annotations={annotations()}
                    renderAnnotation={(ann) => (
                      <View class="bg-[#1e293b] px-2 py-1">
                        <Text class="text-xs text-[#93c5fd]">
                          {() => annotationNotes()[ann.id] ?? ann.id}
                        </Text>
                      </View>
                    )}
                  />
                </View>
              </View>
            </ResizablePanel>

            <ResizablePanel size={220} minSize={120} class="min-h-0">
              <View
                ref={(r) => {
                  artifactPaneRef = r;
                }}
                focusable
                class={`flex-1 min-h-0 p-3 gap-1.5 border ${activePane() === "a" ? "border-[#60a5fa]" : "border-transparent"}`}
              >
                <View class="flex-row items-center justify-between">
                  <Text class="text-xs font-semibold text-[#e2e8f0]">
                    [a] Sandboxed Artifact WebView
                  </Text>
                  <Text class="text-xs text-[#94a3b8]">
                    {() => {
                      const sel = lastArtifactSelection();
                      if (sel && sel.kind === "selection") {
                        return `Anchor ${sel.elementSelector}: ${sel.quote}`;
                      }
                      return artifactBridgeNote();
                    }}
                  </Text>
                </View>
                <WebView
                  class="flex-1 min-h-0 rounded border border-[#2a2f3a]"
                  incognito
                  html={artifactHtml}
                  onMessage={(e) => {
                    const parsed = parseArtifactMessage(e.data);
                    if (!parsed) return;
                    lastArtifactSelection.set(parsed);
                    if (parsed.kind === "ready") {
                      artifactBridgeNote.set(
                        parsed.sandboxIsolated
                          ? "sandbox isolated (window.nsh absent)"
                          : "sandbox warning",
                      );
                    }
                  }}
                />
              </View>
            </ResizablePanel>

            <ResizablePanel minSize={120} class="min-h-0">
              <View
                class={`flex-1 min-h-0 p-3 gap-1.5 border ${activePane() === "e" ? "border-[#60a5fa]" : "border-transparent"}`}
              >
                <Text class="text-xs font-semibold text-[#e2e8f0]">[e] Quick Editor</Text>
                <View class="flex-1 min-h-0 overflow-hidden rounded border border-[#2a2f3a]">
                  <Editor
                    ref={(r) => {
                      editorRef = r;
                    }}
                    class="flex-1 min-h-0"
                    value={editorValue()}
                    language="rust"
                    onChange={(e) => editorValue.set(e.value)}
                  />
                </View>
              </View>
            </ResizablePanel>
          </ResizablePanelGroup>
        </ResizablePanel>
      </ResizablePanelGroup>
    </View>
  );
}
