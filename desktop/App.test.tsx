import { expect, open, test } from "nsh/test";
import {
  SAMPLE_ARTIFACT_INNER_HTML,
  buildArtifactHostHtml,
  parseArtifactMessage,
} from "./screens/artifactSandbox";

function defaultSpikeMocks(overrides?: Record<string, (...args: any[]) => unknown>) {
  return {
    "PreviewHost.connect": async () => ({
      hostId: "test-preview",
      channel: "next",
      protocolMajor: 1,
      checkoutStrategy: "cow_clone",
    }),
    "PreviewHost.getThread": async () => ({
      threadId: "spike-thread",
      taskId: "spike-task",
      kind: "task_parent",
      revision: 1,
      highWaterSeq: 1,
      items: [],
      runs: [],
      pendingRequests: [],
    }),
    "PreviewHost.subscribeEvents": async () => ({ close: () => {} }),
    "PreviewHost.listTerminals": async () => [
      {
        terminalId: "term-test-1",
        cwd: "/tmp",
        cols: 80,
        rows: 24,
        label: "spike-pty",
        alive: true,
      },
    ],
    "PreviewHost.openTerminal": async () => ({
      terminalId: "term-test-1",
      cwd: "/tmp",
      cols: 80,
      rows: 24,
      label: "spike-pty",
      alive: true,
    }),
    "PreviewHost.getSampleDiff": async () => ({
      title: "Sample Multi-Repo Diff",
      unifiedPatch:
        "diff --git a/src/main.rs b/src/main.rs\n--- a/src/main.rs\n+++ b/src/main.rs\n@@ -1 +1 @@\n-old\n+new\n",
    }),
    ...overrides,
  };
}

test("reports the current host and recovers after a failed connection", async () => {
  let attempts = 0;
  const app = await open("./App.tsx", {
    modules: {
      "devcroft-next/native": defaultSpikeMocks({
        "PreviewHost.connect": async () => {
          attempts += 1;
          if (attempts === 1) throw new Error("Host unavailable");
          return {
            hostId: "test-preview",
            channel: "next",
            protocolMajor: 1,
            checkoutStrategy: "cow_clone",
          };
        },
      }),
    },
  });

  await app.waitFor("Disconnected");
  await app.press("Retry");
  await app.waitFor("Connected");
  expect(app.texts().join("\n")).toContain("test-preview");
});

test("restores pending approval after reconnect and submits answer", async () => {
  let pending = [
    {
      requestId: "req-42",
      runId: "run-1",
      attemptId: "att-1",
      threadId: "spike-thread",
      nativeRequestId: "native-req-1",
      kind: "permission",
      status: "pending",
      title: "Approve workspace write",
      detail: "Apply update inside task checkout",
      options: ["accept", "decline"],
      decision: "",
      answerJson: "",
    },
  ];
  const answers: Array<{ requestId: string; decision: string }> = [];

  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    modules: {
      "devcroft-next/native": defaultSpikeMocks({
        "PreviewHost.getThread": async () => ({
          threadId: "spike-thread",
          taskId: "spike-task",
          kind: "task_parent",
          revision: 2,
          highWaterSeq: 4,
          items: [
            {
              itemId: "item-1",
              threadId: "spike-thread",
              itemSeq: 1,
              role: "assistant",
              kind: "message",
              content: "Waiting for approval.",
              runId: "run-1",
              createdAtMs: 1000,
              metadataJson: "{}",
            },
          ],
          runs: [
            {
              runId: "run-1",
              threadId: "spike-thread",
              taskId: "spike-task",
              providerInstanceId: "scripted-default",
              model: "scripted-v1",
              writeMode: "write",
              status: pending.length > 0 ? "waiting_for_input" : "completed",
              prompt: "Check approval flow",
              attemptId: "att-1",
              attemptStatus: "running",
              nativeConversationId: "conv-1",
              nativeTurnId: "turn-1",
              errorMessage: "",
              createdAtMs: 1000,
              acknowledgedAtMs: 1005,
              completedAtMs: 0,
            },
          ],
          pendingRequests: pending,
        }),
        "PreviewHost.answerRequest": async (
          _commandId: string,
          requestId: string,
          decision: string,
        ) => {
          answers.push({ requestId, decision });
          pending = [];
          return {
            requestId,
            runId: "run-1",
            attemptId: "att-1",
            threadId: "spike-thread",
            nativeRequestId: "native-req-1",
            kind: "permission",
            status: "answered",
            title: "Approve workspace write",
            detail: "Apply update inside task checkout",
            options: ["accept", "decline"],
            decision,
            answerJson: "{}",
          };
        },
      }),
    },
  });

  await app.waitFor("Pending permission: Approve workspace write");
  await app.press("Approve");
  await app.waitUntil(() =>
    app.texts().some((line) => line.includes("completed (run-1)")),
  );
  expect(answers).toEqual([{ requestId: "req-42", decision: "accept" }]);
});

test("supports global Cmd+J modal focus routing across all five spike panes", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    modules: {
      "devcroft-next/native": defaultSpikeMocks(),
    },
  });

  await app.waitFor("Focus: Chat & Approvals [c]");
  await app.keyboard.press("mod+j");
  await app.waitFor(
    "Jump: c Chat · t Terminal · d Diff · a Artifact · e Editor · Esc Cancel",
  );
  await app.keyboard.press("t");
  await app.waitFor("Focus: Ghostty Terminal [t]");
  expect(app.texts().join("\n")).not.toContain("Jump: c Chat");

  await app.keyboard.press("mod+j");
  await app.waitFor(
    "Jump: c Chat · t Terminal · d Diff · a Artifact · e Editor · Esc Cancel",
  );
  await app.keyboard.press("e");
  await app.waitFor("Focus: Quick Editor [e]");

  await app.keyboard.press("mod+j");
  await app.waitFor(
    "Jump: c Chat · t Terminal · d Diff · a Artifact · e Editor · Esc Cancel",
  );
  await app.keyboard.press("escape");
  expect(app.texts().join("\n")).not.toContain("Jump: c Chat");
});

test("sandboxes HTML artifacts without allow-same-origin and parses selection bridge", () => {
  const html = buildArtifactHostHtml(SAMPLE_ARTIFACT_INNER_HTML);
  expect(html).toContain('sandbox="allow-scripts"');
  expect(html).not.toContain("allow-same-origin");

  const valid = parseArtifactMessage(
    JSON.stringify({
      channel: "devcroft-artifact-v1",
      kind: "selection",
      quote: "Milestone 1",
      elementSelector: "h2#spike-heading",
      tag: "h2",
      sandboxIsolated: true,
    }),
  );
  expect(valid).toEqual({
    channel: "devcroft-artifact-v1",
    kind: "selection",
    quote: "Milestone 1",
    elementSelector: "h2#spike-heading",
    tag: "h2",
    sandboxIsolated: true,
  });
  expect(parseArtifactMessage('{"channel":"other"}')).toBeNull();
});
