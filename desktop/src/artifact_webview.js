const channel = "devcroft-artifact-v1";
const normalize = (text) => text.replace(/\s+/gu, " ").trim();
const validLocator = (value) =>
  value && Array.isArray(value.path) && value.path.length <= 24 &&
  value.path.every((n) => Number.isInteger(n) && n >= 0 && n <= 65535) &&
  typeof value.quote === "string" && value.quote.length <= 1024 &&
  value.quote.trim().length > 0 && new TextEncoder().encode(value.quote).length <= 1024;

if (window === parent) {
  window.__devcroftMode = (mode) => {
    document.getElementById("artifact-frame")?.contentWindow?.postMessage({ channel, token, kind: "mode", mode }, "*");
  };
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
  let annotate = initialMode === "annotate";
  let selected = null;
  let hover = null;
  const outline = (element, style) => {
    if (!element?.style || element === document.body) return null;
    const { outline, outlineOffset } = element.style;
    element.style.outline = style;
    element.style.outlineOffset = "-2px";
    return () => Object.assign(element.style, { outline, outlineOffset });
  };
  const highlight = (element) => {
    hover?.();
    hover = null;
    selected?.();
    selected = outline(element, "2px solid #5679f5");
  };
  document.addEventListener("mouseover", (event) => {
    if (!annotate || !event.isTrusted) return;
    hover?.();
    hover = outline(event.target, "1px dashed #5679f5");
  }, true);
  document.addEventListener("mouseout", () => { hover?.(); hover = null; }, true);
  document.addEventListener("click", (event) => {
    if (annotate && event.isTrusted) {
      event.preventDefault();
      event.stopImmediatePropagation();
    }
  }, true);
  const applyReveal = (targetLocator) => {
    highlight(null);
    if (!targetLocator) return;
    let element = document.body;
    for (const index of targetLocator.path) element = element?.children[index];
    const found = Boolean(element && text(element).includes(targetLocator.quote));
    if (found) {
      element.scrollIntoView({ block: "center" });
      highlight(element);
    }
    send({ kind: "reveal", found });
  };
  addEventListener("message", (event) => {
    const msg = event.data;
    if (event.source !== parent || !msg || msg.channel !== channel || msg.token !== token) return;
    event.stopImmediatePropagation();
    if (msg.kind === "mode" && (msg.mode === "annotate" || msg.mode === "interact")) {
      if (annotate === (msg.mode === "annotate")) return;
      annotate = msg.mode === "annotate";
      if (!annotate) {
        highlight(null);
        window.getSelection()?.removeAllRanges();
      }
    }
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
    if (!annotate || !event.isTrusted) return;
    const selection = window.getSelection();
    if (selection && !selection.isCollapsed && selection.rangeCount) {
      const node = selection.getRangeAt(0).commonAncestorContainer;
      const element = node.nodeType === Node.ELEMENT_NODE ? node : node.parentElement;
      const locator = locate(element, normalize(selection.toString()));
      highlight(locator && element);
      send({ kind: "selection", selection: locator });
    } else if (event.type === "mouseup") {
      const element = event.target;
      const locator = element instanceof Element && element !== document.body ? locate(element, text(element)) : null;
      highlight(locator && element);
      send({ kind: "selection", selection: locator });
    } else if (event.type === "keyup") {
      highlight(null);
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
