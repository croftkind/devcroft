(async () => {
    try {
        mermaid.initialize({
            startOnLoad: false,
            securityLevel: "strict",
            theme,
            look: "classic",
            layout: "elk",
            fontFamily: "Arial, DejaVu Sans, Liberation Sans, sans-serif",
            htmlLabels: false,
            flowchart: { wrappingWidth: 200 },
            suppressErrorRendering: true,
            secure: [
                "secure", "securityLevel", "startOnLoad", "maxTextSize",
                "suppressErrorRendering", "maxEdges", "htmlLabels",
            ],
        });
        const container = document.getElementById("diagram");
        const { svg } = await mermaid.render("mermaid-diagram", source, container);
        const documentSvg = new DOMParser().parseFromString(svg, "image/svg+xml");
        const root = documentSvg.documentElement;
        if (root.localName !== "svg") {
            throw new Error("Mermaid did not return an SVG");
        }
        const bounds = root.viewBox.baseVal;
        if (bounds.width > 0 && bounds.height > 0) {
            root.setAttribute("width", bounds.width);
            root.setAttribute("height", bounds.height);
        }
        root.style.removeProperty("max-width");
        window.ipc.postMessage(new XMLSerializer().serializeToString(root));
    } catch {
        window.ipc.postMessage("");
    }
})();
