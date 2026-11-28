// Run with playwright-cli run-code --filename=... in a disposable Vite mock session.
async page => {
  const origin = new URL(page.url()).origin;
  if (new URL(origin).hostname !== "127.0.0.1") throw Error("Use the localhost browser mock");
  await page.route("**/src/dev/mockIpc.ts*", async route => {
    const response = await route.fetch();
    const body = await response.text();
    const arm = 'case "favourites_list":';
    if (!body.includes(arm)) throw Error("Mock fixture hook missing");
    await route.fulfill({ response, body: body.replace(arm, arm + ' await new Promise(r => setTimeout(r, 350)); throw new Error("Fixture database unavailable");') });
  });
  try {
    await page.goto(origin + "/?seen&profiles=demo");
    await page.getByText("Preview · fake data", { exact: true }).waitFor();
    await page.keyboard.press("Escape");
    await page.getByRole("button", { name: /^Menu/ }).click();
    await page.locator("header").getByText("Launch profiles", { exact: true }).first().click();
    const main = page.locator("main");
    await main.getByRole("heading", { name: "Launch profiles", exact: true }).waitFor();
    await page.waitForFunction(async () => {
      const { queryClient, qk } = await import("/src/data.ts");
      const state = queryClient.getQueryState(qk.favourites);
      return state?.status === "error" && String(state.error?.message ?? state.error).includes("Fixture database unavailable");
    }, undefined, { timeout: 6000 });
    await main.getByText("Loading…", { exact: true }).waitFor({ state: "hidden" });
    const visible = await main.innerText();
    if (/no (saved |launch )*profiles/i.test(visible)) throw Error("Failed database read rendered empty state: " + visible);
    if (!/retry|try again|couldn.t|failed|unable|error/i.test(visible)) throw Error("Missing failure state: " + visible);
  } finally {
    await page.unroute("**/src/dev/mockIpc.ts*");
  }
}
