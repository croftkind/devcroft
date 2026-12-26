const channel = "devcroft-artifact-v1";
const normalize = (text) => text.replace(/\s+/gu, " ").trim();
const validLocator = (value) =>
  value && Array.isArray(value.path) && value.path.length <= 24 &&
  value.path.every((n) => Number.isInteger(n) && n >= 0 && n <= 65535) &&
  typeof value.quote === "string" && value.quote.length <= 1024 &&
  value.quote.trim().length > 0 && new TextEncoder().encode(value.quote).length <= 1024;

if (window === parent) {
  window.__devcroftReveal = (nextLocator) => {
    const frame = document.getElementById("artifact-frame");
    if (frame?.contentWindow) {
      frame.contentWindow.postMessage({ channel, token, kind: "reveal_request", locator: nextLocator ?? null }, "*");
    }
  };
  addEventListener("message", (event) => {
    const frame = document.getElementById("artifact-frame");
    const msg = event.data;
    if (!frame || event.origin !== "null" || event.source !== frame.contentWindow ||
        !msg || msg.channel !== channel || msg.token !== token) return;
    let data;
    if (msg.kind === "ready") data = { kind: "ready", token };
    if (msg.kind === "reveal" && typeof msg.found === "boolean") {
      data = { kind: "reveal", token, found: msg.found };
    }
    if (msg.kind === "selection" && (msg.selection === null || validLocator(msg.selection))) {
      const selection = msg.selection && { path: Array.from(msg.selection.path), quote: msg.selection.quote };
      data = { kind: "selection", token, selection };
    }
    if (data) window.webkit.messageHandlers.artifact.postMessage(JSON.stringify(data));
  });
} else if (location.href === "devcroft-artifact://document/index.html") {
  const send = (message) => parent.postMessage({ channel, token, ...message }, "*");
  const text = (element) => normalize(element.innerText ?? element.textContent ?? "");
  let highlightedElement = null;
  const applyReveal = (targetLocator) => {
    if (highlightedElement) {
      highlightedElement.style.outline = "";
      highlightedElement.style.outlineOffset = "";
      highlightedElement = null;
    }
    if (!targetLocator) return;
    let element = document.body;
    for (const index of targetLocator.path) element = element?.children[index];
    const found = Boolean(element && text(element).includes(targetLocator.quote));
    if (found) {
      element.scrollIntoView({ block: "center" });
      element.style.outline = "2px solid #5679f5";
      element.style.outlineOffset = "-2px";
      highlightedElement = element;
    }
    send({ kind: "reveal", found });
  };
  addEventListener("message", (event) => {
    const msg = event.data;
    if (event.source !== parent || !msg || msg.channel !== channel || msg.token !== token) return;
    if (msg.kind === "reveal_request") {
      applyReveal(msg.locator && validLocator(msg.locator) ? msg.locator : null);
    }
  });
  const locate = (element, quote) => {
    if (!element || !document.body?.contains(element) || !quote) return null;
    const path = [];
    let current = element;
    while (current !== document.body) {
      const parent = current.parentElement;
      const index = Array.prototype.indexOf.call(parent.children, current);
      if (path.length >= 24 || index < 0 || index > 65535) return null;
      path.unshift(index);
      current = parent;
    }
    const bounded = Array.from(quote).slice(0, 256).join("").trimEnd();
    return bounded ? { path, quote: bounded } : null;
  };
  const select = (event) => {
    if (!event.isTrusted) return;
    const selection = window.getSelection();
    if (selection && !selection.isCollapsed && selection.rangeCount) {
      const node = selection.getRangeAt(0).commonAncestorContainer;
      const element = node.nodeType === Node.ELEMENT_NODE ? node : node.parentElement;
      send({ kind: "selection", selection: locate(element, normalize(selection.toString())) });
    } else if (event.type === "mouseup") {
      const element = event.target;
      send({ kind: "selection", selection: element instanceof Element && element !== document.body
        ? locate(element, text(element)) : null });
    } else if (event.type === "keyup") {
      send({ kind: "selection", selection: null });
    }
  };
  document.addEventListener("mouseup", select, { capture: true, passive: true });
  document.addEventListener("keyup", select, { capture: true, passive: true });
  addEventListener("load", () => {
    send({ kind: "ready" });
    applyReveal(locator);
  }, { once: true });
}
