# Mermaid in the editor’s Markdown preview

## Goal

Open diagrams from fenced Mermaid source in Markdown Preview. Match Mermaid's flowchart layout on macOS, fit the whole diagram on open, and keep **Preview** and **Copy** visually distinct.

## Non-goals

Add Mermaid actions to Resources, chat, or the diff viewer. Enable interactive links or callbacks embedded in diagrams.

## Files that own this behavior

- `src/preview/resource_blocks.rs` places separate **Preview** and **Copy** actions beside the Mermaid source.
- `src/preview/mermaid.rs` owns the dialog and rasterizes diagrams on a background thread.
- `src/preview/mermaid/web_renderer.rs`, `render.js` in the same directory, and `assets/mermaid/` bundle the official Mermaid renderer for macOS.
- `src/webview/mod.rs` supplies the shared hardened WebKit host.
- `src/editor/native.rs` tests the editor entry point.

## Approach

- Pass the selected source to the pinned offline Mermaid engine in a hidden WebKit view, with ELK for flowcharts and native SVG text for rasterization.
- Retain the Rust renderer when WebKit is unavailable. Keep source and raster size limits, block network and SVG image loading, and use a bounded channel to return the static SVG.
- Fill the available window area. Fit the whole diagram by default and preserve two-axis scrolling at actual size.
- Keep the Mermaid source in the ordinary Markdown code block and give the two actions separate outlines and spacing.

## Acceptance criteria

Backtick and tilde Mermaid fences keep their code and both actions. Preview opens a diagram from the current draft. A large flowchart with subgraphs and labeled arrows appears in full on open, with optional scrolling at actual size. Other code blocks show **Copy**. Invalid Mermaid displays an error, and Escape returns to Markdown Preview.

## Verification commands

- `cargo test --locked mermaid`
- `cargo test --locked preview::`
- `cargo fmt --check`
- `cargo clippy --locked --all-targets -- -D warnings`
- `cargo build --locked`
- `cargo test --locked -- --test-threads=4`
- Inspect the built editor with nested subgraphs and labeled links, and toggle the diagram size.

## Results

The full suite passed with 896 tests passing and 7 ignored. The focused tests and Clippy passed after the final label-width adjustment. Native verification confirmed that the two buttons are separate, that a complex flowchart fits on open, and that Actual size, Fit to window, Escape, and the invalid-diagram message work. The final visual check confirmed readable labels with no observed labels overlapping nodes. Devcroft review `art-qwmrqaqa` found no blocking issues.

## Risks / open questions

Diagram layout can differ by platform when WebKit is unavailable. The offline browser renderer uses static SVG labels and may differ visually from a browser that renders Mermaid's HTML labels.
