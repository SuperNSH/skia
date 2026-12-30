import { expect, open, test } from "nsh/test";

const DRAWN_SCENES = 46;

test(
  "Skia draws on the web",
  async () => {
    const app = await open("./App.tsx");
    await app.waitFor("id:finished", { timeout: 240000 });
    await app.screenshot("page.png");
    const shown = app.texts();
    const checks = shown.filter((line) => line.startsWith("ok ") || line.startsWith("FAIL "));
    const pictures = shown.filter((line) => line.startsWith("PNG "));
    for (const line of [...checks, ...pictures]) console.log(line);
    expect(checks.filter((line) => line.startsWith("FAIL "))).toEqual([]);
    expect(shown.filter((line) => line.startsWith("finished"))).toEqual(["finished, 0 failed"]);
    expect(pictures.length).toBe(DRAWN_SCENES);
  },
  300000,
);
