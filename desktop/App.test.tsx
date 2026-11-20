import { expect, open, test } from "nsh/test";

test("reports the current host and recovers after a failed connection", async () => {
  let attempts = 0;
  const app = await open("./App.tsx", {
    modules: {
      "devcroft-next/native": {
        "PreviewHost.connect": async () => {
          attempts += 1;
          if (attempts === 1) throw new Error("Host unavailable");
          return { hostId: "test-preview", channel: "next", protocolMajor: 1 };
        },
      },
    },
  });

  await app.waitFor("Disconnected");
  await app.press("Retry");
  await app.waitFor("Connected");
  expect(app.texts().join("\n")).toContain("test-preview");
});
