import { Notifications, Scroll, Text, View, WebView, cleanup, mount, signal } from "nsh";
import { Button, TextView } from "nsh/base";
import { Application, Window } from "nsh/desktop";
import { buildArtifactHostHtml, parseArtifactMessage } from "../../screens/artifactSandbox";
import checkImage from "./assets/check.png";

const notificationId = "milestone-3:fixture-task";
const revisions = [
  '<p id="summary">The original queue uses one worker per repository.</p>',
  '<p id="summary">The revised queue uses one worker per task.</p>',
].map((body) => buildArtifactHostHtml('<main style="color: #172554; padding: 16px; font: 22px system-ui">' + body + "</main>"));

const markdown = [
  "**Queue status** is ready for review.",
  "",
  "| Repository | Check |",
  "| --- | --- |",
  "| api | Passed |",
  "",
  `![Green check](${checkImage.url})`,
  "",
  "```mermaid",
  "flowchart LR",
  "  Queue --> Worker",
  "```",
].join("\n");

function App() {
  const open = signal(true);
  const revision = signal(2);
  const htmlStatus = signal("Waiting for WebView");
  const selection = signal("");
  const notificationStatus = signal("Checking permission");
  const pressed = signal("");
  let armed = false;

  Application.setQuitMode("platform");
  cleanup(Notifications.on("press", ({ id }) => {
    if (id !== notificationId) return;
    pressed.set(id);
    open.set(true);
  }));
  cleanup(Application.on("reopen", () => open.set(true)));
  cleanup(Application.on("lastWindowClosed", () => {
    if (!armed) return;
    armed = false;
    void Notifications.show({
      id: notificationId,
      title: "Devcroft fixture task",
      body: "Open the feasibility window.",
    }).then(
      (accepted) => notificationStatus.set(accepted ? "OS accepted notification" : "OS declined notification"),
      (error) => notificationStatus.set(String(error)),
    );
  }));
  void Notifications.permission().then(
    (permission) => notificationStatus.set(permission),
    (error) => notificationStatus.set(String(error)),
  );

  return (
    <Window id="feasibility" title="Devcroft Next Feasibility" defaultSize={{ width: 940, height: 730 }}
      open={open()} onOpenChange={({ open: next }) => open.set(next)}>
      <View class="flex-1 gap-3 bg-[#121925] p-5">
        <View class="flex-row gap-3">
          <Button accessibilityLabel="Revision 1" onPress={() => { htmlStatus.set("Waiting for revision 1"); revision.set(1); }}>
            <Text class="text-white">Revision 1</Text>
          </Button>
          <Button accessibilityLabel="Revision 2" onPress={() => { htmlStatus.set("Waiting for revision 2"); revision.set(2); }}>
            <Text class="text-white">Revision 2</Text>
          </Button>
          <Button accessibilityLabel="Allow notifications" onPress={() => {
            void Notifications.requestPermission().then(
              (permission) => notificationStatus.set(permission),
              (error) => notificationStatus.set(String(error)),
            );
          }}><Text class="text-white">Allow notifications</Text></Button>
          <Button accessibilityLabel="Close and notify" onPress={() => { armed = true; open.set(false); }}>
            <Text class="text-white">Close and notify</Text>
          </Button>
        </View>
        <Text class="text-white">Notification: {notificationStatus()} · Press: {pressed() || "none"}</Text>
        <Text class="text-white">Revision {revision()} · {htmlStatus()}</Text>
        <WebView class="h-[160px]" incognito html={revisions[revision() - 1]}
          onError={({ message }) => htmlStatus.set(message)}
          onMessage={({ data }) => {
            const event = parseArtifactMessage(data);
            if (event?.kind === "ready") {
              htmlStatus.set(event.sandboxIsolated ? "Artifact frame isolated" : "Host bridge exposed");
            } else if (event?.kind === "selection") {
              htmlStatus.set(`${event.elementSelector} · "${event.quote}"`);
            }
          }}
        />
        <Text class="text-white">Markdown selection: {selection() || "none"}</Text>
        <Scroll class="flex-1">
          <TextView markdown={markdown} selectable
            classes={{ root: "text-white" }}
            onSelectionChange={({ text, start }) => {
              const source = markdown.indexOf(text);
              const unique = source >= 0 && source === markdown.lastIndexOf(text);
              selection.set(text
                ? `"${text}" · rendered offset ${start ?? "unavailable"} · source ${unique ? `${source}–${source + text.length}` : "unmapped"}`
                : "");
            }}
          />
        </Scroll>
      </View>
    </Window>
  );
}

mount(App);
