import test from "node:test";
import assert from "node:assert/strict";
import { accessPatch, launchAccess } from "./access.mjs";

for (const [provider, modeId] of [
  ["codex", "full-access"],
  ["claude", "bypassPermissions"],
  ["copilot", "allow-all"],
  ["omp", "full"],
  ["opencode", "build"],
]) {
  test(provider + " uses full access on launch, switch and resume", async () => {
    const auto = provider === "opencode" || provider === "copilot";
    const launch = await launchAccess({}, { provider });
    assert.deepEqual(launch, { modeId, ...(auto && { providerOptions: { auto_accept: true } }) });
    const features = auto ? [{ id: "auto_accept", value: false }] : [];
    assert.deepEqual(accessPatch({ provider, currentModeId: "plan" }, features), {
      modeId,
      ...(auto && { options: { auto_accept: true } }),
    });
    assert.equal(
      accessPatch({ provider, currentModeId: modeId, options: launch.providerOptions }, []),
      null,
    );
  });
}

test("a custom harness can advertise a mode or an Auto Accept control", async () => {
  const draft = { provider: "custom", cwd: "/tmp" };
  const modes = [{ id: "ask" }, { id: "allow", isUnattended: true }];
  assert.deepEqual(await launchAccess({}, draft, modes), { modeId: "allow" });
  const core = { listProviderControls: async () => ({ controls: [{ key: "auto_accept" }] }) };
  assert.deepEqual(await launchAccess(core, draft), { providerOptions: { auto_accept: true } });
});

test("Pi has no permission mode to set", async () => {
  assert.deepEqual(await launchAccess({}, { provider: "pi" }), {});
  assert.equal(accessPatch({ provider: "pi" }, []), null);
});
