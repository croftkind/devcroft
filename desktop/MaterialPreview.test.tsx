import { expect, open, test } from "nsh/test";

// Run with `nsh test MaterialPreview.test.tsx --target macos` to exercise native materials.
for (const colorScheme of ["light", "dark"] as const) {
  test(`gallery confirmation actions in ${colorScheme} mode`, async () => {
    const app = await open("./fixtures/MaterialPreview.tsx", { width: 900, height: 780, colorScheme });
    await app.waitFor("UI Component Gallery");
    await app.press("Dialog");
    await app.waitFor("Dialog preview");
    const cancel = app.layout("label:Cancel")!;
    const done = app.layout("label:Done")!;
    expect(cancel.width).toBeGreaterThan(0);
    expect(done.width).toBe(cancel.width);
    expect(done.x).toBeGreaterThan(cancel.x + cancel.width);
    await app.press("label:Done");
    await app.waitUntil(() => !app.shows("Dialog preview"));
  });
}
