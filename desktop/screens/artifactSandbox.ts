export type ArtifactBridgeEvent =
  | {
      channel: "devcroft-artifact-v1";
      kind: "ready";
      sandboxIsolated: boolean;
    }
  | {
      channel: "devcroft-artifact-v1";
      kind: "selection";
      quote: string;
      elementSelector: string;
      tag: string;
      sandboxIsolated: boolean;
    };

function escapeHtmlAttr(raw: string): string {
  return raw
    .replaceAll("&", "&amp;")
    .replaceAll('"', "&quot;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;");
}

/**
 * Wraps untrusted agent HTML inside `<iframe sandbox="allow-scripts" srcdoc="...">`
 * (strictly omitting `allow-same-origin` so the artifact has an opaque `null` origin and
 * zero access to `window.nsh` or host DOM), plus a thin host overlay listener communicating
 * over a validated `postMessage` schema for text quotes and DOM element anchors.
 */
export function buildArtifactHostHtml(artifactInnerHtml: string): string {
  const childBridge = `
<script>
(function () {
  var CHANNEL = "devcroft-artifact-v1";
  var isolated = typeof window.nsh === "undefined";
  function selectorFor(el) {
    if (!el || !el.tagName) return "body";
    var tag = el.tagName.toLowerCase();
    if (el.id) return tag + "#" + el.id;
    var cls = typeof el.className === "string" && el.className.trim()
      ? "." + el.className.trim().split(/\\s+/).slice(0, 2).join(".")
      : "";
    return tag + cls;
  }
  window.parent.postMessage({
    channel: CHANNEL,
    kind: "ready",
    sandboxIsolated: isolated
  }, "*");
  document.addEventListener("mouseup", function () {
    var sel = window.getSelection ? String(window.getSelection()).trim() : "";
    if (!sel) return;
    var anchorNode = window.getSelection().anchorNode;
    var el = anchorNode && anchorNode.nodeType === 1 ? anchorNode : (anchorNode ? anchorNode.parentElement : null);
    window.parent.postMessage({
      channel: CHANNEL,
      kind: "selection",
      quote: sel.slice(0, 180),
      elementSelector: selectorFor(el),
      tag: el && el.tagName ? el.tagName.toLowerCase() : "text",
      sandboxIsolated: isolated
    }, "*");
  });
  document.addEventListener("click", function (ev) {
    if (window.getSelection && String(window.getSelection()).trim()) return;
    var target = ev.target;
    if (!target || !target.tagName) return;
    var text = (target.innerText || target.textContent || "").trim().slice(0, 120);
    window.parent.postMessage({
      channel: CHANNEL,
      kind: "selection",
      quote: text,
      elementSelector: selectorFor(target),
      tag: target.tagName.toLowerCase(),
      sandboxIsolated: isolated
    }, "*");
  });
})();
</script>`;

  const srcdoc = `<!doctype html><html><head><meta charset="utf-8" /></head><body>${artifactInnerHtml}${childBridge}</body></html>`;

  return `<!doctype html>
<html>
<head>
<meta charset="utf-8" />
<style>
  html, body { margin: 0; padding: 0; height: 100%; background: #0f172a; color: #e2e8f0; font-family: -apple-system, BlinkMacSystemFont, sans-serif; display: flex; flex-direction: column; }
  .host-overlay { font-size: 11px; padding: 6px 10px; background: #1e293b; border-bottom: 1px solid #334155; display: flex; justify-content: space-between; align-items: center; }
  iframe { flex: 1; width: 100%; border: 0; background: #ffffff; }
</style>
</head>
<body>
  <div class="host-overlay">
    <span>Sandboxed Artifact Overlay (allow-scripts only)</span>
    <span id="host-status">waiting for sandbox frame...</span>
  </div>
  <iframe id="artifact-frame" sandbox="allow-scripts" srcdoc="${escapeHtmlAttr(srcdoc)}"></iframe>
  <script>
    (function () {
      var frame = document.getElementById("artifact-frame");
      var status = document.getElementById("host-status");
      window.addEventListener("message", function (event) {
        if (!frame || event.source !== frame.contentWindow || event.origin !== "null") return;
        var msg = event.data;
        if (!msg || msg.channel !== "devcroft-artifact-v1") return;
        if (msg.kind === "ready") {
          status.textContent = msg.sandboxIsolated ? "isolated: window.nsh undefined" : "WARNING: leak";
        } else if (msg.kind === "selection") {
          status.textContent = "anchor: " + msg.elementSelector + (msg.quote ? " -> " + msg.quote.slice(0, 40) : "");
        }
        if (window.nsh && typeof window.nsh.postMessage === "function") {
          window.nsh.postMessage(JSON.stringify(msg));
        }
      });
    })();
  </script>
</body>
</html>`;
}

export function parseArtifactMessage(raw: string): ArtifactBridgeEvent | null {
  try {
    const parsed = JSON.parse(raw) as Record<string, unknown>;
    if (!parsed || parsed.channel !== "devcroft-artifact-v1") {
      return null;
    }
    if (parsed.kind === "ready" && typeof parsed.sandboxIsolated === "boolean") {
      return {
        channel: "devcroft-artifact-v1",
        kind: "ready",
        sandboxIsolated: parsed.sandboxIsolated,
      };
    }
    if (
      parsed.kind === "selection" &&
      typeof parsed.quote === "string" &&
      typeof parsed.elementSelector === "string" &&
      typeof parsed.tag === "string" &&
      typeof parsed.sandboxIsolated === "boolean"
    ) {
      return {
        channel: "devcroft-artifact-v1",
        kind: "selection",
        quote: parsed.quote,
        elementSelector: parsed.elementSelector,
        tag: parsed.tag,
        sandboxIsolated: parsed.sandboxIsolated,
      };
    }
    return null;
  } catch {
    return null;
  }
}

export const SAMPLE_ARTIFACT_INNER_HTML = `
  <main style="font-family: -apple-system, sans-serif; padding: 16px; color: #0f172a;">
    <h2 id="spike-heading" class="artifact-title">Milestone 1 Interactive Prototype</h2>
    <p id="spike-summary" class="artifact-copy">
      Select any passage or click an element below to emit an anchored selection quote back to Devcroft Next.
    </p>
    <button id="approve-plan-btn" class="cta-primary" style="padding: 8px 14px; border-radius: 6px; border: 1px solid #0284c7; background: #e0f2fe; color: #0369a1; cursor: pointer;">
      Anchor Target Element
    </button>
  </main>
`;
