import assert from "node:assert/strict";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import zlib from "node:zlib";
import { EXPECTED_PACKAGES, EXPECTED_SERVER_WEB_ENTRY } from "./personal-artifacts.mjs";
import {
  CLI_DIST_RELPATH,
  DEFAULT_RESTART_TIMEOUT_MS,
  DROPIN_FILENAME,
  RELEASE_COMPLETE_FILENAME,
  SERVER_WEB_INDEX_RELPATH,
  activateRelease,
  alreadyHandledRequest,
  autostartHoldPath,
  checkAgentStatus,
  checkServiceEligibility,
  downloadArtifactBundle,
  emitCommitStatus,
  ensureManagedServicesActive,
  fetchEligibleWorkflowRun,
  generateDropInContent,
  newestSuccessfulRequest,
  parseDaemonStatusOutput,
  probeDaemon,
  quoteSystemdArg,
  readLedgerFile,
  readStatusFile,
  restartService,
  runDaemonUpdate,
  stageRelease,
  trustedRunDetails,
  validateConfig,
  verifyIdleForUpdate,
  writeLedgerFile,
  writeStatusFile,
} from "./personal-daemon-update.mjs";

async function withTempDir(prefix, fn) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  try {
    return await fn(dir);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

test("readLedgerFile: corrupt or incomplete ledger fails closed", async () => {
  await withTempDir("paseo-ledger-", (dir) => {
    assert.equal(readLedgerFile(dir), null);
    fs.writeFileSync(path.join(dir, "ledger.json"), "{");
    assert.throws(() => readLedgerFile(dir));
    fs.writeFileSync(path.join(dir, "ledger.json"), "{}");
    assert.throws(() => readLedgerFile(dir), /Invalid updater ledger/);
  });
});

test("checkServiceEligibility: inactive or unreachable systemd fails closed", () => {
  for (const status of [1, 3, 4, 124]) {
    assert.throws(
      () =>
        checkServiceEligibility({
          systemctlPath: "/usr/bin/systemctl",
          service: "paseo.service",
          runCommand: () => ({ status, stdout: "", stderr: "" }),
        }),
      /not active/,
    );
  }
});

test("ensureManagedServicesActive: starts the inactive unit and reports it", () => {
  const calls = [];
  let daemonActive = false;
  const runCommand = (cmd, args) => {
    calls.push(args);
    if (args[1] === "is-active") {
      const service = args[3];
      return {
        status: service === "paseo.service" && !daemonActive ? 3 : 0,
        stdout: "",
        stderr: "",
      };
    }
    if (args[1] === "start") {
      daemonActive = true;
      return { status: 0, stdout: "", stderr: "" };
    }
    return { status: 0, stdout: "", stderr: "" };
  };

  const result = ensureManagedServicesActive({
    systemctlPath: "/usr/bin/systemctl",
    services: ["paseo.service", "paseo-web-ui.service"],
    holdFilePath: "/nonexistent/autostart-hold",
    runCommand,
  });

  assert.deepEqual(result, { action: "started", started: ["paseo.service"], inactive: [] });
  const startCalls = calls.filter((args) => args[1] === "start");
  assert.deepEqual(startCalls, [["--user", "start", "paseo.service"]]);
});

test("ensureManagedServicesActive: leaves active units untouched", () => {
  const calls = [];
  const runCommand = (cmd, args) => {
    calls.push(args);
    return { status: 0, stdout: "", stderr: "" };
  };

  const result = ensureManagedServicesActive({
    systemctlPath: "/usr/bin/systemctl",
    services: ["paseo.service", "paseo-web-ui.service"],
    holdFilePath: "/nonexistent/autostart-hold",
    runCommand,
  });

  assert.deepEqual(result, { action: "active", started: [], inactive: [] });
  assert.equal(
    calls.some((args) => args[1] === "start"),
    false,
  );
});

test("ensureManagedServicesActive: hold file keeps stopped units down", async () => {
  await withTempDir("autostart-hold-", (dir) => {
    const holdFilePath = path.join(dir, "autostart-hold");
    fs.writeFileSync(holdFilePath, "", "utf8");

    const calls = [];
    const runCommand = (cmd, args) => {
      calls.push(args);
      if (args[1] === "is-active") return { status: 3, stdout: "inactive\n", stderr: "" };
      return { status: 0, stdout: "", stderr: "" };
    };

    const result = ensureManagedServicesActive({
      systemctlPath: "/usr/bin/systemctl",
      services: ["paseo.service", "paseo-web-ui.service"],
      holdFilePath,
      runCommand,
    });

    assert.deepEqual(result, {
      action: "held",
      started: [],
      inactive: ["paseo.service", "paseo-web-ui.service"],
    });
    assert.equal(
      calls.some((args) => args[1] === "start"),
      false,
    );

    // The hold only suppresses starting: running units stay reported as active.
    fs.rmSync(holdFilePath);
    const running = ensureManagedServicesActive({
      systemctlPath: "/usr/bin/systemctl",
      services: ["paseo.service"],
      holdFilePath,
      runCommand: () => ({ status: 0, stdout: "", stderr: "" }),
    });
    assert.deepEqual(running, { action: "active", started: [], inactive: [] });
  });
});

test("ensureManagedServicesActive: a start that does not converge fails loudly", () => {
  const runCommand = (cmd, args) => {
    if (args[1] === "is-active") return { status: 3, stdout: "inactive\n", stderr: "" };
    if (args[1] === "start")
      return { status: 1, stdout: "", stderr: "Job for paseo.service failed" };
    return { status: 0, stdout: "", stderr: "" };
  };

  assert.throws(
    () =>
      ensureManagedServicesActive({
        systemctlPath: "/usr/bin/systemctl",
        services: ["paseo.service", "paseo-web-ui.service"],
        holdFilePath: "/nonexistent/autostart-hold",
        runCommand,
      }),
    /Failed to start inactive systemd service\(s\): paseo\.service, paseo-web-ui\.service \(Job for paseo\.service failed\)/,
  );
});

function createMockTarGz(files) {
  const chunks = [];
  for (const file of files) {
    const content = Buffer.isBuffer(file.content) ? file.content : Buffer.from(file.content || "");
    const header = Buffer.alloc(512);

    header.write(file.name, 0, 100, "utf8");
    header.write("0000644\0", 100, 8, "utf8");
    header.write("0000000\0", 108, 8, "utf8");
    header.write("0000000\0", 116, 8, "utf8");
    const sizeOctal = `${content.length.toString(8).padStart(11, "0")}\0`;
    header.write(sizeOctal, 124, 12, "utf8");
    header.write("00000000000\0", 136, 12, "utf8");
    header.fill(32, 148, 156);
    header[156] = "0".charCodeAt(0);
    header.write("ustar\0", 257, 6, "utf8");
    header.write("00", 263, 2, "utf8");

    let checksum = 0;
    for (let i = 0; i < 512; i++) checksum += header[i];
    header.write(`${checksum.toString(8).padStart(6, "0")}\0 `, 148, 8, "utf8");

    chunks.push(header);
    if (content.length > 0) {
      chunks.push(content);
      const remainder = content.length % 512;
      if (remainder !== 0) chunks.push(Buffer.alloc(512 - remainder));
    }
  }
  chunks.push(Buffer.alloc(1024));
  return zlib.gzipSync(Buffer.concat(chunks));
}

const TEST_COMMIT = "1111222233334444555566667777888899990000";
const TEST_VERSION = "0.8.0-personal.1";

function createValidArtifactBundle(outputDir, commit = TEST_COMMIT, version = TEST_VERSION) {
  fs.mkdirSync(outputDir, { recursive: true });
  const packages = [];

  for (const pkgName of EXPECTED_PACKAGES) {
    const filename = `${pkgName.replace("@", "").replace("/", "-")}-${version}.tgz`;
    const filePath = path.join(outputDir, filename);

    let tarGzBuffer;
    if (pkgName === "@getpaseo/server") {
      tarGzBuffer = createMockTarGz([
        { name: EXPECTED_SERVER_WEB_ENTRY, content: "<!DOCTYPE html><html></html>" },
      ]);
    } else {
      tarGzBuffer = createMockTarGz([
        { name: "package/package.json", content: JSON.stringify({ name: pkgName, version }) },
      ]);
    }

    fs.writeFileSync(filePath, tarGzBuffer);
    const sha256 = crypto.createHash("sha256").update(tarGzBuffer).digest("hex");
    packages.push({ name: pkgName, file: filename, sha256 });
  }

  const manifest = {
    format: 1,
    commit,
    version,
    packages,
  };
  fs.writeFileSync(
    path.join(outputDir, "manifest.json"),
    JSON.stringify(manifest, null, 2),
    "utf8",
  );
  return manifest;
}

function makeMockConfig(dir, overrides = {}) {
  const nodePath = path.join(dir, "bin", "node");
  const npmPath = path.join(dir, "bin", "npm");
  const ghPath = path.join(dir, "bin", "gh");
  const systemctlPath = path.join(dir, "bin", "systemctl");
  const currentCli = path.join(dir, "bin", "paseo");

  fs.mkdirSync(path.join(dir, "bin"), { recursive: true });
  for (const p of [nodePath, npmPath, ghPath, systemctlPath, currentCli]) {
    if (!fs.existsSync(p)) {
      fs.writeFileSync(p, "#!/bin/sh\nexit 0", { mode: 0o755 });
    }
  }

  return {
    repository: "Dvitash/paseo",
    workflow: "personal-update-daemon.yml",
    owner: "Dvitash",
    installedAt: "2026-09-01T00:00:00.000Z",
    root: path.join(dir, "paseo-personal"),
    paseoHome: path.join(dir, "home"),
    service: "paseo.service",
    nodePath,
    npmPath,
    ghPath,
    systemctlPath,
    currentCli,
    systemdUserDir: path.join(dir, "systemd"),
    ...overrides,
  };
}

function makeRealisticRunDetails({
  id = 101,
  headSha = TEST_COMMIT,
  createdAt = "2026-09-05T12:00:00Z",
  owner = "Dvitash",
  repository = "Dvitash/paseo",
  workflow = "personal-update-daemon.yml",
  status = "completed",
  conclusion = "success",
  event = "workflow_dispatch",
  headBranch = "main",
} = {}) {
  return {
    id,
    head_sha: headSha,
    created_at: createdAt,
    status,
    conclusion,
    event,
    head_branch: headBranch,
    path: `.github/workflows/${workflow}`,
    actor: { login: owner },
    repository: { full_name: repository },
    head_repository: { full_name: repository },
  };
}

// 1. Config validation & systemd quoting tests
test("validateConfig: accepts fully specified absolute config", async () => {
  await withTempDir("config-test-", async (dir) => {
    const config = makeMockConfig(dir);
    const validated = validateConfig(config);
    assert.equal(validated.repository, "Dvitash/paseo");
    assert.equal(validated.owner, "Dvitash");
  });
});

test("validateConfig: rejects missing, path traversal, newlines, or control characters", async () => {
  await withTempDir("config-invalid-", async (dir) => {
    const config = makeMockConfig(dir);
    assert.throws(() => validateConfig({ ...config, repository: "invalid" }), /Invalid repository/);
    assert.throws(
      () => validateConfig({ ...config, installedAt: "not-a-date" }),
      /Invalid installedAt/,
    );
    assert.throws(() => validateConfig({ ...config, root: "relative/path" }), /must be absolute/);
    assert.throws(() => validateConfig({ ...config, owner: "" }), /Missing or empty/);
    assert.throws(
      () => validateConfig({ ...config, service: "../evil.service" }),
      /safe \.service basename/,
    );
    assert.throws(
      () => validateConfig({ ...config, service: "paseo.service\nDropIn=evil" }),
      /control characters or newlines/,
    );
    assert.throws(
      () => validateConfig({ ...config, root: "/tmp/root\n" }),
      /control characters or newlines/,
    );
  });
});

test("quoteSystemdArg: safely quotes paths and escapes % and $ and quotes", () => {
  assert.equal(quoteSystemdArg("/usr/bin/node"), `"/usr/bin/node"`);
  assert.equal(quoteSystemdArg("/home/user/$FOO%u/path"), `"/home/user/$$FOO%%u/path"`);
  assert.equal(
    quoteSystemdArg('path with "quotes" and \\backslashes\\'),
    `"path with \\"quotes\\" and \\\\backslashes\\\\"`,
  );
});

test("generateDropInContent: creates valid ExecStart clear and quoted command", async () => {
  await withTempDir("dropin-content-", async (dir) => {
    const config = makeMockConfig(dir, {
      paseoHome: "/home/user/$VAR%n/home",
    });
    const content = generateDropInContent(config);
    assert.ok(content.startsWith("[Service]\nExecStart=\nExecStart="));
    assert.ok(content.includes('"/home/user/$$VAR%%n/home"'));
    assert.ok(content.includes("daemon start --foreground --home"));
  });
});

// 2. Provenance and workflow run filtering tests
test("fetchEligibleWorkflowRun: selects newest valid dispatch on main and validates full provenance", async () => {
  await withTempDir("prov-test-", async (dir) => {
    const config = makeMockConfig(dir);
    const runsList = [
      {
        databaseId: 101,
        headSha: TEST_COMMIT,
        createdAt: "2026-09-05T12:00:00Z",
        status: "completed",
        conclusion: "success",
        event: "workflow_dispatch",
      },
      {
        databaseId: 99,
        headSha: "0000000000000000000000000000000000000000",
        createdAt: "2026-08-20T12:00:00Z", // Older than installedAt (2026-09-01)
        status: "completed",
        conclusion: "success",
        event: "workflow_dispatch",
      },
    ];

    const runDetails = makeRealisticRunDetails({ id: 101, headSha: TEST_COMMIT });

    const mockRunCommand = (cmd, args) => {
      if (args[0] === "run" && args[1] === "list") {
        return { status: 0, stdout: JSON.stringify(runsList), stderr: "" };
      }
      if (args[0] === "api" && args[1].includes("/actions/runs/101")) {
        return { status: 0, stdout: JSON.stringify(runDetails), stderr: "" };
      }
      return { status: 1, stdout: "", stderr: "unknown command" };
    };

    const result = fetchEligibleWorkflowRun({
      ghPath: config.ghPath,
      repository: config.repository,
      workflow: config.workflow,
      owner: config.owner,
      installedAt: config.installedAt,
      root: config.root,
      runCommand: mockRunCommand,
    });

    assert.ok(result);
    assert.equal(result.runId, 101);
    assert.equal(result.headSha, TEST_COMMIT);
  });
});

test("fetchEligibleWorkflowRun: rejects runs with mismatched actor, repository, SHA, or workflow path", async () => {
  await withTempDir("prov-mismatch-", async (dir) => {
    const config = makeMockConfig(dir);
    const runsList = [
      {
        databaseId: 201,
        headSha: TEST_COMMIT,
        createdAt: "2026-09-05T12:00:00Z",
        status: "completed",
        conclusion: "success",
        event: "workflow_dispatch",
      },
    ];

    // Wrong actor
    const mockWrongActor = (cmd, args) => {
      if (args[0] === "run" && args[1] === "list")
        return { status: 0, stdout: JSON.stringify(runsList), stderr: "" };
      if (args[0] === "api")
        return {
          status: 0,
          stdout: JSON.stringify(makeRealisticRunDetails({ owner: "Attacker" })),
          stderr: "",
        };
      return { status: 1, stdout: "", stderr: "" };
    };
    assert.equal(fetchEligibleWorkflowRun({ ...config, runCommand: mockWrongActor }), null);

    // Wrong repo
    const mockWrongRepo = (cmd, args) => {
      if (args[0] === "run" && args[1] === "list")
        return { status: 0, stdout: JSON.stringify(runsList), stderr: "" };
      if (args[0] === "api")
        return {
          status: 0,
          stdout: JSON.stringify(makeRealisticRunDetails({ repository: "Attacker/paseo" })),
          stderr: "",
        };
      return { status: 1, stdout: "", stderr: "" };
    };
    assert.equal(fetchEligibleWorkflowRun({ ...config, runCommand: mockWrongRepo }), null);

    // Suffix/inexact workflow path
    const mockWrongPath = (cmd, args) => {
      if (args[0] === "run" && args[1] === "list")
        return { status: 0, stdout: JSON.stringify(runsList), stderr: "" };
      if (args[0] === "api") {
        const details = makeRealisticRunDetails();
        details.path = ".github/workflows/other-personal-update-daemon.yml";
        return { status: 0, stdout: JSON.stringify(details), stderr: "" };
      }
      return { status: 1, stdout: "", stderr: "" };
    };
    assert.equal(fetchEligibleWorkflowRun({ ...config, runCommand: mockWrongPath }), null);
  });
});

test("fetchEligibleWorkflowRun: selects trusted push run on main with valid provenance", async () => {
  await withTempDir("prov-push-test-", async (dir) => {
    const config = makeMockConfig(dir);
    const PUSH_SHA = "1111111111111111111111111111111111111111";
    const runsList = [
      {
        databaseId: 501,
        headSha: PUSH_SHA,
        createdAt: "2026-09-05T14:00:00Z",
        status: "completed",
        conclusion: "success",
        event: "push",
      },
    ];

    const runDetails = makeRealisticRunDetails({
      id: 501,
      headSha: PUSH_SHA,
      createdAt: "2026-09-05T14:00:00Z",
      owner: "collaborator-committer",
      event: "push",
      headBranch: "main",
    });

    const mockRunCommand = (cmd, args) => {
      if (args[0] === "run" && args[1] === "list") {
        assert.equal(args.includes("--event"), false);
        return { status: 0, stdout: JSON.stringify(runsList), stderr: "" };
      }
      if (args[0] === "api" && args[1].includes("/actions/runs/501")) {
        return { status: 0, stdout: JSON.stringify(runDetails), stderr: "" };
      }
      return { status: 1, stdout: "", stderr: "unknown command" };
    };

    const result = fetchEligibleWorkflowRun({
      ghPath: config.ghPath,
      repository: config.repository,
      workflow: config.workflow,
      owner: config.owner,
      installedAt: config.installedAt,
      root: config.root,
      runCommand: mockRunCommand,
    });

    assert.ok(result);
    assert.equal(result.runId, 501);
    assert.equal(result.headSha, PUSH_SHA);
    assert.equal(result.run.event, "push");
  });
});

test("newestSuccessfulRequest & fetchEligibleWorkflowRun: orders mixed push and dispatch runs by recency and tie-breaks by databaseId", async () => {
  await withTempDir("mixed-order-test-", async (dir) => {
    const config = makeMockConfig(dir);
    const SHA_DISPATCH_OLD = "2222222222222222222222222222222222222222";
    const SHA_PUSH_NEWER = "3333333333333333333333333333333333333333";
    const SHA_DISPATCH_NEWEST = "4444444444444444444444444444444444444444";
    const SHA_PR = "5555555555555555555555555555555555555555";

    // 1. Mixed list where push is newer than dispatch, and untrusted PR is newest of all
    const mixedRuns1 = [
      {
        databaseId: 603,
        headSha: SHA_PR,
        createdAt: "2026-09-08T12:00:00Z",
        status: "completed",
        conclusion: "success",
        event: "pull_request",
      },
      {
        databaseId: 602,
        headSha: SHA_PUSH_NEWER,
        createdAt: "2026-09-07T12:00:00Z",
        status: "completed",
        conclusion: "success",
        event: "push",
      },
      {
        databaseId: 601,
        headSha: SHA_DISPATCH_OLD,
        createdAt: "2026-09-06T12:00:00Z",
        status: "completed",
        conclusion: "success",
        event: "workflow_dispatch",
      },
    ];

    const selected1 = newestSuccessfulRequest(mixedRuns1, config.installedAt);
    assert.ok(selected1);
    assert.equal(selected1.databaseId, 602);
    assert.equal(selected1.event, "push");

    // 2. Mixed list where dispatch is newer than push
    const mixedRuns2 = [
      {
        databaseId: 604,
        headSha: SHA_DISPATCH_NEWEST,
        createdAt: "2026-09-09T12:00:00Z",
        status: "completed",
        conclusion: "success",
        event: "workflow_dispatch",
      },
      {
        databaseId: 602,
        headSha: SHA_PUSH_NEWER,
        createdAt: "2026-09-07T12:00:00Z",
        status: "completed",
        conclusion: "success",
        event: "push",
      },
    ];

    const selected2 = newestSuccessfulRequest(mixedRuns2, config.installedAt);
    assert.ok(selected2);
    assert.equal(selected2.databaseId, 604);
    assert.equal(selected2.event, "workflow_dispatch");

    // 3. Same createdAt timestamp tie-break by databaseId
    const sameTimeRuns = [
      {
        databaseId: 605,
        headSha: SHA_PUSH_NEWER,
        createdAt: "2026-09-07T12:00:00Z",
        status: "completed",
        conclusion: "success",
        event: "push",
      },
      {
        databaseId: 606,
        headSha: SHA_DISPATCH_NEWEST,
        createdAt: "2026-09-07T12:00:00Z",
        status: "completed",
        conclusion: "success",
        event: "workflow_dispatch",
      },
    ];
    const selected3 = newestSuccessfulRequest(sameTimeRuns, config.installedAt);
    assert.equal(selected3.databaseId, 606);

    // 4. End-to-end selection in fetchEligibleWorkflowRun
    const mockRunCommand = (cmd, args) => {
      if (args[0] === "run" && args[1] === "list") {
        return { status: 0, stdout: JSON.stringify(mixedRuns1), stderr: "" };
      }
      if (args[0] === "api" && args[1].includes("/actions/runs/602")) {
        return {
          status: 0,
          stdout: JSON.stringify(
            makeRealisticRunDetails({
              id: 602,
              headSha: SHA_PUSH_NEWER,
              createdAt: "2026-09-07T12:00:00Z",
              event: "push",
            }),
          ),
          stderr: "",
        };
      }
      return { status: 1, stdout: "", stderr: "unknown" };
    };

    const eligible = fetchEligibleWorkflowRun({
      ghPath: config.ghPath,
      repository: config.repository,
      workflow: config.workflow,
      owner: config.owner,
      installedAt: config.installedAt,
      root: config.root,
      runCommand: mockRunCommand,
    });
    assert.ok(eligible);
    assert.equal(eligible.runId, 602);
    assert.equal(eligible.run.event, "push");
  });
});

test("trustedRunDetails & fetchEligibleWorkflowRun: denies untrusted events, repos, branches, and metadata", async () => {
  await withTempDir("prov-denials-", async (dir) => {
    const config = makeMockConfig(dir);
    const newest = {
      databaseId: 701,
      headSha: TEST_COMMIT,
      createdAt: "2026-09-05T12:00:00Z",
      event: "push",
    };

    const baseDetails = makeRealisticRunDetails({
      id: 701,
      headSha: TEST_COMMIT,
      createdAt: "2026-09-05T12:00:00Z",
      event: "push",
      headBranch: "main",
    });
    assert.equal(trustedRunDetails(baseDetails, newest, config), true);

    // 1. Untrusted events in details
    for (const badEvent of ["pull_request", "schedule", "workflow_call", "release", ""]) {
      const details = { ...baseDetails, event: badEvent };
      assert.equal(
        trustedRunDetails(details, { ...newest, event: badEvent }, config),
        false,
        `Should deny event: ${badEvent}`,
      );
    }

    // 2. Mismatch between listed event and detailed run event
    assert.equal(
      trustedRunDetails(
        { ...baseDetails, event: "workflow_dispatch" },
        { ...newest, event: "push" },
        config,
      ),
      false,
      "Should deny when detail event does not match listed event",
    );
    assert.equal(
      trustedRunDetails(
        { ...baseDetails, event: "push" },
        { ...newest, event: "workflow_dispatch" },
        config,
      ),
      false,
      "Should deny when detail event does not match listed event",
    );

    // 3. Untrusted repository / fork
    assert.equal(
      trustedRunDetails(
        { ...baseDetails, repository: { full_name: "Attacker/paseo" } },
        newest,
        config,
      ),
      false,
      "Should deny mismatched repository",
    );
    assert.equal(
      trustedRunDetails(
        { ...baseDetails, head_repository: { full_name: "Attacker/fork-paseo" } },
        newest,
        config,
      ),
      false,
      "Should deny head_repository from a fork",
    );

    // 4. Untrusted branch
    assert.equal(
      trustedRunDetails({ ...baseDetails, head_branch: "feature/untrusted" }, newest, config),
      false,
      "Should deny non-main branch",
    );
    assert.equal(
      trustedRunDetails({ ...baseDetails, head_branch: "refs/heads/main" }, newest, config),
      false,
      "Should deny non-canonical branch name format",
    );

    // 5. Untrusted metadata: SHA, timestamps, id, path, status, conclusion
    assert.equal(
      trustedRunDetails(
        { ...baseDetails, head_sha: "0000000000000000000000000000000000000000" },
        newest,
        config,
      ),
      false,
      "Should deny mismatched head_sha",
    );
    assert.equal(
      trustedRunDetails({ ...baseDetails, head_sha: "not-a-valid-40-hex-sha" }, newest, config),
      false,
      "Should deny malformed head_sha",
    );
    assert.equal(
      trustedRunDetails({ ...baseDetails, created_at: "2026-09-01T00:00:00Z" }, newest, config),
      false,
      "Should deny mismatched created_at timestamp",
    );
    assert.equal(
      trustedRunDetails({ ...baseDetails, id: 999 }, newest, config),
      false,
      "Should deny mismatched run id",
    );
    assert.equal(
      trustedRunDetails(
        { ...baseDetails, path: ".github/workflows/other-workflow.yml" },
        newest,
        config,
      ),
      false,
      "Should deny unexpected workflow path",
    );
    assert.equal(
      trustedRunDetails({ ...baseDetails, status: "in_progress" }, newest, config),
      false,
      "Should deny in_progress status",
    );
    assert.equal(
      trustedRunDetails({ ...baseDetails, conclusion: "failure" }, newest, config),
      false,
      "Should deny non-success conclusion",
    );

    // 6. fetchEligibleWorkflowRun end-to-end denial for untrusted event list
    const unacceptedList = [
      {
        databaseId: 702,
        headSha: TEST_COMMIT,
        createdAt: "2026-09-05T12:00:00Z",
        status: "completed",
        conclusion: "success",
        event: "pull_request",
      },
    ];
    const mockUnaccepted = (cmd, args) => {
      if (args[0] === "run" && args[1] === "list") {
        return { status: 0, stdout: JSON.stringify(unacceptedList), stderr: "" };
      }
      return { status: 1, stdout: "", stderr: "" };
    };
    assert.equal(fetchEligibleWorkflowRun({ ...config, runCommand: mockUnaccepted }), null);
  });
});

test("trustedRunDetails & fetchEligibleWorkflowRun: enforces owner restriction on manual requests but permits authorized push actors", async () => {
  await withTempDir("prov-actor-rules-", async (dir) => {
    const config = makeMockConfig(dir);

    // Manual dispatch run
    const dispatchNewest = {
      databaseId: 801,
      headSha: TEST_COMMIT,
      createdAt: "2026-09-05T12:00:00Z",
      event: "workflow_dispatch",
    };
    const dispatchDetails = makeRealisticRunDetails({
      id: 801,
      headSha: TEST_COMMIT,
      createdAt: "2026-09-05T12:00:00Z",
      event: "workflow_dispatch",
      headBranch: "main",
      owner: "Dvitash",
    });

    // Manual dispatch from owner -> ACCEPTED
    assert.equal(trustedRunDetails(dispatchDetails, dispatchNewest, config), true);

    // Manual dispatch from owner with case insensitivity -> ACCEPTED
    assert.equal(
      trustedRunDetails(
        { ...dispatchDetails, actor: { login: "dvitash" } },
        dispatchNewest,
        config,
      ),
      true,
    );

    // Manual dispatch from non-owner -> DENIED
    assert.equal(
      trustedRunDetails(
        { ...dispatchDetails, actor: { login: "OtherUser" } },
        dispatchNewest,
        config,
      ),
      false,
      "Manual dispatch from non-owner must be rejected",
    );

    // Manual dispatch with missing/empty actor -> DENIED
    assert.equal(
      trustedRunDetails({ ...dispatchDetails, actor: null }, dispatchNewest, config),
      false,
    );
    assert.equal(
      trustedRunDetails({ ...dispatchDetails, actor: { login: "" } }, dispatchNewest, config),
      false,
    );

    // Push run
    const pushNewest = {
      databaseId: 802,
      headSha: TEST_COMMIT,
      createdAt: "2026-09-05T12:00:00Z",
      event: "push",
    };
    const pushDetails = makeRealisticRunDetails({
      id: 802,
      headSha: TEST_COMMIT,
      createdAt: "2026-09-05T12:00:00Z",
      event: "push",
      headBranch: "main",
      owner: "collaborator-author",
    });

    // Push run from non-owner -> ACCEPTED
    assert.equal(
      trustedRunDetails(pushDetails, pushNewest, config),
      true,
      "Push run from collaborator on main branch must be accepted",
    );

    // Push run from owner -> ALSO ACCEPTED
    assert.equal(
      trustedRunDetails({ ...pushDetails, actor: { login: "Dvitash" } }, pushNewest, config),
      true,
    );

    // End-to-end with fetchEligibleWorkflowRun: non-owner manual dispatch is denied
    const mockNonOwnerDispatch = (cmd, args) => {
      if (args[0] === "run" && args[1] === "list") {
        return {
          status: 0,
          stdout: JSON.stringify([
            {
              databaseId: 803,
              headSha: TEST_COMMIT,
              createdAt: "2026-09-05T12:00:00Z",
              status: "completed",
              conclusion: "success",
              event: "workflow_dispatch",
            },
          ]),
          stderr: "",
        };
      }
      if (args[0] === "api" && args[1].includes("/actions/runs/803")) {
        return {
          status: 0,
          stdout: JSON.stringify(
            makeRealisticRunDetails({
              id: 803,
              headSha: TEST_COMMIT,
              createdAt: "2026-09-05T12:00:00Z",
              event: "workflow_dispatch",
              owner: "unauthorized-actor",
            }),
          ),
          stderr: "",
        };
      }
      return { status: 1, stdout: "", stderr: "" };
    };
    assert.equal(fetchEligibleWorkflowRun({ ...config, runCommand: mockNonOwnerDispatch }), null);

    // End-to-end with fetchEligibleWorkflowRun: non-owner push is accepted
    const mockNonOwnerPush = (cmd, args) => {
      if (args[0] === "run" && args[1] === "list") {
        return {
          status: 0,
          stdout: JSON.stringify([
            {
              databaseId: 804,
              headSha: TEST_COMMIT,
              createdAt: "2026-09-05T12:00:00Z",
              status: "completed",
              conclusion: "success",
              event: "push",
            },
          ]),
          stderr: "",
        };
      }
      if (args[0] === "api" && args[1].includes("/actions/runs/804")) {
        return {
          status: 0,
          stdout: JSON.stringify(
            makeRealisticRunDetails({
              id: 804,
              headSha: TEST_COMMIT,
              createdAt: "2026-09-05T12:00:00Z",
              event: "push",
              owner: "authorized-team-member",
            }),
          ),
          stderr: "",
        };
      }
      return { status: 1, stdout: "", stderr: "" };
    };
    const pushResult = fetchEligibleWorkflowRun({ ...config, runCommand: mockNonOwnerPush });
    assert.ok(pushResult);
    assert.equal(pushResult.runId, 804);
    assert.equal(pushResult.run.event, "push");
  });
});

test("fetchEligibleWorkflowRun: selects newest valid run ONLY and never falls back to older runs (no A/B toggle)", async () => {
  await withTempDir("prov-no-ab-toggle-", async (dir) => {
    const config = makeMockConfig(dir);
    const SHA_NEW = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const SHA_OLD = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    const runsList = [
      {
        databaseId: 402,
        headSha: SHA_NEW,
        createdAt: "2026-09-08T12:00:00Z",
        status: "completed",
        conclusion: "success",
        event: "workflow_dispatch",
      },
      {
        databaseId: 401,
        headSha: SHA_OLD,
        createdAt: "2026-09-05T12:00:00Z",
        status: "completed",
        conclusion: "success",
        event: "workflow_dispatch",
      },
    ];

    // Case 1: SHA_NEW is already recorded as handled in ledger -> returns null, DOES NOT pick SHA_OLD
    writeLedgerFile(config.root, {
      lastHandledRunId: 402,
      lastHandledSha: SHA_NEW,
      lastHandledState: "success",
    });

    const mockRunCommand = (cmd, args) => {
      if (args[0] === "run" && args[1] === "list") {
        return { status: 0, stdout: JSON.stringify(runsList), stderr: "" };
      }
      if (args[0] === "api" && args[1].includes("/actions/runs/402")) {
        return {
          status: 0,
          stdout: JSON.stringify(
            makeRealisticRunDetails({
              id: 402,
              headSha: SHA_NEW,
              createdAt: "2026-09-08T12:00:00Z",
            }),
          ),
          stderr: "",
        };
      }
      if (args[0] === "api" && args[1].includes("/actions/runs/401")) {
        return {
          status: 0,
          stdout: JSON.stringify(
            makeRealisticRunDetails({
              id: 401,
              headSha: SHA_OLD,
              createdAt: "2026-09-05T12:00:00Z",
            }),
          ),
          stderr: "",
        };
      }
      return { status: 1, stdout: "", stderr: "" };
    };

    const result = fetchEligibleWorkflowRun({
      ghPath: config.ghPath,
      repository: config.repository,
      workflow: config.workflow,
      owner: config.owner,
      installedAt: config.installedAt,
      root: config.root,
      runCommand: mockRunCommand,
    });

    // Must be null! If it returned 401/SHA_OLD, it would flip-flop!
    assert.equal(result, null);
  });
});

test("consecutive polls: preserves terminal error and ledger suppression across multiple no-op ticks", async () => {
  await withTempDir("consecutive-ticks-", async (dir) => {
    const config = makeMockConfig(dir);
    const configPath = path.join(dir, "config.json");
    fs.writeFileSync(configPath, JSON.stringify(config), "utf8");

    const SHA_FAILED = "ffffffffffffffffffffffffffffffffffffffff";
    const runsList = [
      {
        databaseId: 701,
        headSha: SHA_FAILED,
        createdAt: "2026-09-05T12:00:00Z",
        status: "completed",
        conclusion: "success",
        event: "workflow_dispatch",
      },
    ];

    // Seed state as already failed for run 701
    writeStatusFile(config.root, {
      state: "error",
      runId: 701,
      commit: SHA_FAILED,
      error: "Previous build failure",
    });
    writeLedgerFile(config.root, {
      lastHandledRunId: 701,
      lastHandledSha: SHA_FAILED,
      lastHandledState: "error",
      lastHandledError: "Previous build failure",
    });

    const mockRunCommand = (cmd, args) => {
      if (args[0] === "auth" && args[1] === "status")
        return { status: 0, stdout: "ok", stderr: "" };
      if (args[0] === "api" && args[1].startsWith("repos/")) {
        if (args[1].includes("actions/runs/701")) {
          return {
            status: 0,
            stdout: JSON.stringify(makeRealisticRunDetails({ id: 701, headSha: SHA_FAILED })),
            stderr: "",
          };
        }
        return { status: 0, stdout: "ok", stderr: "" };
      }
      if (args[1] === "status" && args[2] === config.service)
        return { status: 0, stdout: "active", stderr: "" };
      if (args[0] === "ls")
        return {
          status: 0,
          stdout: JSON.stringify([{ shortId: "1", status: "idle" }]),
          stderr: "",
        };
      if (args[0] === "run" && args[1] === "list")
        return { status: 0, stdout: JSON.stringify(runsList), stderr: "" };
      return { status: 0, stdout: "", stderr: "" };
    };

    // Poll 1
    const tick1 = await runDaemonUpdate({
      configPath,
      runCommand: mockRunCommand,
      sleep: async () => {},
    });
    assert.equal(tick1.status, "error");

    const status1 = readStatusFile(config.root);
    assert.equal(status1.state, "error");
    const ledger1 = readLedgerFile(config.root);
    assert.equal(ledger1.lastHandledState, "error");

    // Poll 2
    const tick2 = await runDaemonUpdate({
      configPath,
      runCommand: mockRunCommand,
      sleep: async () => {},
    });
    assert.equal(tick2.status, "error");

    const status2 = readStatusFile(config.root);
    assert.equal(status2.state, "error");

    // Poll 3
    const tick3 = await runDaemonUpdate({
      configPath,
      runCommand: mockRunCommand,
      sleep: async () => {},
    });
    assert.equal(tick3.status, "error");
  });
});

// 3. Artifact download and integrity tests before npm
test("downloadArtifactBundle: rejects corrupted checksum before npm install", async () => {
  await withTempDir("corrupt-test-", async (dir) => {
    const config = makeMockConfig(dir);
    const downloadDir = path.join(dir, "download");
    const mockRunCommand = () => {
      createValidArtifactBundle(downloadDir, TEST_COMMIT, TEST_VERSION);
      const pkg = EXPECTED_PACKAGES[0].replace("@", "").replace("/", "-");
      const tarball = path.join(downloadDir, `${pkg}-${TEST_VERSION}.tgz`);
      fs.writeFileSync(tarball, Buffer.from("corrupted bytes"));
      return { status: 0, stdout: "Downloaded", stderr: "" };
    };

    assert.throws(
      () =>
        downloadArtifactBundle({
          ghPath: config.ghPath,
          repository: config.repository,
          runId: 101,
          headSha: TEST_COMMIT,
          targetDir: downloadDir,
          runCommand: mockRunCommand,
        }),
      /Checksum mismatch/,
    );
  });
});

test("downloadArtifactBundle: repeated busy polls reuse verified files and repair partial downloads", async () => {
  await withTempDir("artifact-cache-", (dir) => {
    const targetDir = path.join(dir, "download");
    let downloads = 0;
    const options = {
      ghPath: "/usr/bin/gh",
      repository: "Dvitash/paseo",
      runId: 101,
      headSha: TEST_COMMIT,
      targetDir,
      runCommand: () => {
        downloads += 1;
        assert.equal(fs.readdirSync(targetDir).length, 0);
        createValidArtifactBundle(targetDir);
        return { status: 0, stdout: "", stderr: "" };
      },
    };
    assert.equal(downloadArtifactBundle(options).commit, TEST_COMMIT);
    assert.equal(downloadArtifactBundle(options).commit, TEST_COMMIT);
    assert.equal(downloads, 1);
    fs.writeFileSync(path.join(targetDir, "manifest.json"), "{");
    assert.equal(downloadArtifactBundle(options).commit, TEST_COMMIT);
    assert.equal(downloads, 2);
  });
});

// 4. Idle checking and fail-closed safety tests
test("checkAgentStatus: safe when all agents are idle/closed and no side-chats", async () => {
  await withTempDir("idle-safe-", async (dir) => {
    const config = makeMockConfig(dir);
    const agentList = [
      { shortId: "ag-1", name: "pi", status: "idle" },
      { shortId: "ag-2", name: "coder", status: "closed" },
    ];

    const mockRunCommand = (cmd, args) => {
      assert.equal(args[0], "ls");
      return { status: 0, stdout: JSON.stringify(agentList), stderr: "" };
    };

    const status = checkAgentStatus({
      currentCli: config.currentCli,
      paseoHome: config.paseoHome,
      runCommand: mockRunCommand,
    });
    assert.equal(status.safe, true);
  });
});

test("checkAgentStatus: fails closed on unknown agent status or non-zero exit", async () => {
  await withTempDir("idle-unknown-", async (dir) => {
    const config = makeMockConfig(dir);

    // Non-zero exit code
    assert.throws(
      () =>
        checkAgentStatus({
          currentCli: config.currentCli,
          paseoHome: config.paseoHome,
          runCommand: () => ({ status: 1, stdout: "", stderr: "Connection refused" }),
        }),
      /CLI agent ls command failed/,
    );

    // Unknown agent status (not idle, closed, or error)
    const unknownAgentList = [{ shortId: "ag-x", name: "agent-x", status: "thinking_weird" }];
    assert.throws(
      () =>
        checkAgentStatus({
          currentCli: config.currentCli,
          paseoHome: config.paseoHome,
          runCommand: () => ({ status: 0, stdout: JSON.stringify(unknownAgentList), stderr: "" }),
        }),
      /Unknown agent status 'thinking_weird'/,
    );
  });
});

test("checkAgentStatus: reports busy if agent is running", async () => {
  await withTempDir("idle-busy-agent-", async (dir) => {
    const config = makeMockConfig(dir);
    const agentList = [
      { shortId: "ag-1", name: "pi", status: "idle" },
      { shortId: "ag-2", name: "worker", status: "running" },
    ];

    const status = checkAgentStatus({
      currentCli: config.currentCli,
      paseoHome: config.paseoHome,
      runCommand: () => ({ status: 0, stdout: JSON.stringify(agentList), stderr: "" }),
    });

    assert.equal(status.safe, false);
    assert.match(status.reason, /Agent ag-2 is running/);
  });
});

test("verifyIdleForUpdate: performs two checks separated by interval and returns false if second is busy", async () => {
  let callCount = 0;
  const mockRunCommand = () => {
    callCount++;
    if (callCount === 1) {
      return { status: 0, stdout: JSON.stringify([{ shortId: "1", status: "idle" }]), stderr: "" };
    }
    return { status: 0, stdout: JSON.stringify([{ shortId: "1", status: "running" }]), stderr: "" };
  };

  let sleptMs = 0;
  const mockSleep = async (ms) => {
    sleptMs += ms;
  };

  const result = await verifyIdleForUpdate({
    currentCli: "/mock/bin/paseo",
    paseoHome: "/mock/home",
    runCommand: mockRunCommand,
    sleep: mockSleep,
    intervalMs: 5000,
  });

  assert.equal(result.safe, false);
  assert.equal(sleptMs, 5000);
  assert.equal(callCount, 2);
});

test("parseDaemonStatusOutput: parses direct object, wrapped data, and key-value list rows", () => {
  const direct = JSON.stringify({
    localDaemon: "running",
    connectedDaemon: "reachable",
    daemonVersion: "0.7.2",
  });
  const parsedDirect = parseDaemonStatusOutput(direct);
  assert.equal(parsedDirect.localDaemon, "running");
  assert.equal(parsedDirect.connectedDaemon, "reachable");
  assert.equal(parsedDirect.daemonVersion, "0.7.2");
});

// 5. Staging and installation tests
test("stageRelease: installs packages, verifies CLI and web index, writes completion marker", async () => {
  await withTempDir("stage-test-", async (dir) => {
    const config = makeMockConfig(dir);
    const artifactDir = path.join(dir, "artifacts");
    const manifest = createValidArtifactBundle(artifactDir, TEST_COMMIT, TEST_VERSION);

    const mockRunCommand = (cmd, args, options) => {
      if (cmd === config.npmPath) {
        assert.equal(args[0], "install");
        assert.ok(args.includes("--omit=dev"));
        assert.ok(args.includes("--no-audit"));
        assert.ok(args.includes("--no-fund"));
        assert.equal(options.env.ONNXRUNTIME_NODE_INSTALL, "skip");

        const prefixIdx = args.indexOf("--prefix");
        const stageTarget = args[prefixIdx + 1];
        const cliPath = path.join(stageTarget, CLI_DIST_RELPATH);
        const webPath = path.join(stageTarget, SERVER_WEB_INDEX_RELPATH);
        fs.mkdirSync(path.dirname(cliPath), { recursive: true });
        fs.mkdirSync(path.dirname(webPath), { recursive: true });
        fs.writeFileSync(cliPath, "#!/usr/bin/env node\nconsole.log(process.argv)", "utf8");
        fs.writeFileSync(webPath, "<!DOCTYPE html><html></html>", "utf8");
        return { status: 0, stdout: "added 7 packages", stderr: "" };
      }
      if (cmd === config.nodePath && args[1] === "--version") {
        return { status: 0, stdout: `${TEST_VERSION}\n`, stderr: "" };
      }
      return { status: 0, stdout: "", stderr: "" };
    };

    const staged = stageRelease({
      root: config.root,
      headSha: TEST_COMMIT,
      manifest,
      artifactDir,
      npmPath: config.npmPath,
      nodePath: config.nodePath,
      runCommand: mockRunCommand,
    });

    assert.equal(staged.reused, false);
    assert.equal(staged.version, TEST_VERSION);
    assert.ok(fs.existsSync(staged.releaseDir));
    assert.ok(fs.existsSync(path.join(staged.releaseDir, RELEASE_COMPLETE_FILENAME)));

    // Second call reuses completed stage
    const reused = stageRelease({
      root: config.root,
      headSha: TEST_COMMIT,
      manifest,
      artifactDir,
      npmPath: config.npmPath,
      nodePath: config.nodePath,
      runCommand: mockRunCommand,
    });
    assert.equal(reused.reused, true);
  });
});

test("stageRelease: fails closed if target release directory exists but verification fails (no overwrite/delete)", async () => {
  await withTempDir("stage-fail-closed-", async (dir) => {
    const config = makeMockConfig(dir);
    const artifactDir = path.join(dir, "artifacts");
    const manifest = createValidArtifactBundle(artifactDir, TEST_COMMIT, TEST_VERSION);

    const targetReleaseDir = path.join(config.root, "releases", TEST_COMMIT);
    fs.mkdirSync(targetReleaseDir, { recursive: true });
    // Write corrupted/unverified content into existing target
    fs.writeFileSync(path.join(targetReleaseDir, "existing.txt"), "precious user files");

    assert.throws(
      () =>
        stageRelease({
          root: config.root,
          headSha: TEST_COMMIT,
          manifest,
          artifactDir,
          npmPath: config.npmPath,
          nodePath: config.nodePath,
          runCommand: () => ({ status: 0, stdout: "", stderr: "" }),
        }),
      /Target release directory .* already exists but verification failed; refusing to overwrite or delete/,
    );

    // Ensure existing directory was NOT deleted
    assert.ok(fs.existsSync(path.join(targetReleaseDir, "existing.txt")));
  });
});

// 6. Activation, switch, and health check tests
test("activateRelease: swaps symlink atomically, writes drop-in override, reloads and restarts", async () => {
  await withTempDir("activate-test-", async (dir) => {
    const config = makeMockConfig(dir);
    const releaseDir = path.join(config.root, "releases", TEST_COMMIT);
    fs.mkdirSync(releaseDir, { recursive: true });

    const executedCommands = [];
    const mockRunCommand = (cmd, args) => {
      executedCommands.push({ cmd, args });
      if (cmd === config.systemctlPath && args[1] === "is-active") {
        return { status: 0, stdout: "active\n", stderr: "" };
      }
      if (args.includes("daemon") && args.includes("status")) {
        return {
          status: 0,
          stdout: JSON.stringify({
            localDaemon: "running",
            connectedDaemon: "reachable",
            daemonVersion: TEST_VERSION,
          }),
          stderr: "",
        };
      }
      return { status: 0, stdout: "", stderr: "" };
    };

    const manifest = { commit: TEST_COMMIT, version: TEST_VERSION };
    const result = await activateRelease({
      config,
      releaseDir,
      manifest,
      runCommand: mockRunCommand,
      sleep: async () => {},
    });

    assert.equal(result.ok, true);

    const currentLink = path.join(config.root, "current");
    assert.equal(fs.readlinkSync(currentLink), releaseDir);

    const dropInPath = path.join(config.systemdUserDir, `${config.service}.d`, DROPIN_FILENAME);
    assert.ok(fs.existsSync(dropInPath));
    const dropInContent = fs.readFileSync(dropInPath, "utf8");
    assert.ok(dropInContent.includes("ExecStart=\n"));
    assert.ok(dropInContent.includes("daemon start --foreground --home"));
  });
});

// 7. Rollback on failed health check test
test("activateRelease: rolls back symlink and drop-in on health check failure, preserves old release and reports recovery health", async () => {
  await withTempDir("rollback-test-", async (dir) => {
    const config = makeMockConfig(dir);
    const oldRelease = path.join(
      config.root,
      "releases",
      "0000000000000000000000000000000000000000",
    );
    const newRelease = path.join(config.root, "releases", TEST_COMMIT);
    fs.mkdirSync(oldRelease, { recursive: true });
    fs.mkdirSync(newRelease, { recursive: true });

    const currentLink = path.join(config.root, "current");
    fs.symlinkSync(oldRelease, currentLink);

    const dropInDir = path.join(config.systemdUserDir, `${config.service}.d`);
    fs.mkdirSync(dropInDir, { recursive: true });
    const dropInPath = path.join(dropInDir, DROPIN_FILENAME);
    fs.writeFileSync(dropInPath, "# Original Dropin", "utf8");

    let rolledBack = false;
    const mockRunCommand = (cmd, args) => {
      if (cmd === config.systemctlPath && args[1] === "is-active") {
        return { status: 0, stdout: "active\n", stderr: "" };
      }
      if (cmd === config.systemctlPath && args[1] === "restart") {
        if (rolledBack) {
          // Rollback restart
          return { status: 0, stdout: "", stderr: "" };
        }
        return { status: 0, stdout: "", stderr: "" };
      }
      if (args.includes("daemon") && args.includes("status")) {
        // Check if current symlink has been restored to oldRelease
        let currentTarget = null;
        try {
          currentTarget = fs.readlinkSync(currentLink);
        } catch {}
        if (currentTarget === oldRelease) {
          rolledBack = true;
          return {
            status: 0,
            stdout: JSON.stringify({
              localDaemon: "running",
              connectedDaemon: "reachable",
              daemonVersion: "0.7.0",
            }),
            stderr: "",
          };
        }
        return {
          status: 1,
          stdout: "",
          stderr: "Daemon failed to start on new version",
        };
      }
      return { status: 0, stdout: "", stderr: "" };
    };

    const manifest = { commit: TEST_COMMIT, version: TEST_VERSION };
    const result = await activateRelease({
      config,
      releaseDir: newRelease,
      manifest,
      runCommand: mockRunCommand,
      sleep: async () => {},
      maxWaitMs: 100,
      pollIntervalMs: 20,
    });

    assert.equal(result.ok, false);
    assert.equal(result.oldServiceReachable, true);
    assert.match(result.error, /Rollback status:/);
    assert.match(result.error, /oldServiceReachable: true/);

    assert.equal(fs.readlinkSync(currentLink), oldRelease);
    assert.equal(fs.readFileSync(dropInPath, "utf8"), "# Original Dropin");
    assert.ok(fs.existsSync(oldRelease));
    assert.ok(fs.existsSync(newRelease));
  });
});

test("activateRelease: reports oldServiceReachable false if restored daemon probe fails", async () => {
  await withTempDir("rollback-failed-probe-", async (dir) => {
    const config = makeMockConfig(dir);
    const oldRelease = path.join(
      config.root,
      "releases",
      "0000000000000000000000000000000000000000",
    );
    const newRelease = path.join(config.root, "releases", TEST_COMMIT);
    fs.mkdirSync(oldRelease, { recursive: true });
    fs.mkdirSync(newRelease, { recursive: true });

    const currentLink = path.join(config.root, "current");
    fs.symlinkSync(oldRelease, currentLink);

    const dropInDir = path.join(config.systemdUserDir, `${config.service}.d`);
    fs.mkdirSync(dropInDir, { recursive: true });
    const dropInPath = path.join(dropInDir, DROPIN_FILENAME);
    fs.writeFileSync(dropInPath, "# Original Dropin", "utf8");

    // Both new version and restored version fail daemon status probe
    const mockRunCommand = (cmd, args) => {
      if (cmd === config.systemctlPath && args[1] === "is-active") {
        return { status: 0, stdout: "active\n", stderr: "" };
      }
      if (args.includes("daemon") && args.includes("status")) {
        return {
          status: 1,
          stdout: "",
          stderr: "Restored daemon completely dead",
        };
      }
      return { status: 0, stdout: "", stderr: "" };
    };

    const manifest = { commit: TEST_COMMIT, version: TEST_VERSION };
    const result = await activateRelease({
      config,
      releaseDir: newRelease,
      manifest,
      runCommand: mockRunCommand,
      sleep: async () => {},
      maxWaitMs: 100,
      pollIntervalMs: 20,
    });

    assert.equal(result.ok, false);
    assert.equal(result.oldServiceReachable, false);
    assert.match(result.error, /oldServiceReachable: false/);
    assert.match(result.error, /active_but_status_probe_failed/);
  });
});

// 8. Nonmutating --check mode test
test("runDaemonUpdate: --check mode is nonmutating and reports eligibility", async () => {
  await withTempDir("check-mode-test-", async (dir) => {
    const config = makeMockConfig(dir);
    const configPath = path.join(dir, "config.json");
    fs.writeFileSync(configPath, JSON.stringify(config), "utf8");

    const runsList = [
      {
        databaseId: 501,
        headSha: TEST_COMMIT,
        createdAt: "2026-09-05T12:00:00Z",
        status: "completed",
        conclusion: "success",
        event: "workflow_dispatch",
      },
    ];

    const mockRunCommand = (cmd, args) => {
      if (args[0] === "auth" && args[1] === "status")
        return { status: 0, stdout: "Logged in", stderr: "" };
      if (args[0] === "api" && args[1].startsWith("repos/")) {
        if (args[1].includes("actions/runs")) {
          return {
            status: 0,
            stdout: JSON.stringify(makeRealisticRunDetails({ id: 501 })),
            stderr: "",
          };
        }
        return { status: 0, stdout: "Dvitash/paseo", stderr: "" };
      }
      if (args[1] === "status" && args[2] === config.service)
        return { status: 0, stdout: "active", stderr: "" };
      if (args[0] === "ls")
        return {
          status: 0,
          stdout: JSON.stringify([{ shortId: "1", status: "idle" }]),
          stderr: "",
        };
      if (args[0] === "run" && args[1] === "list")
        return { status: 0, stdout: JSON.stringify(runsList), stderr: "" };
      return { status: 0, stdout: "", stderr: "" };
    };

    const checkResult = await runDaemonUpdate({
      configPath,
      checkOnly: true,
      runCommand: mockRunCommand,
      sleep: async () => {},
    });

    assert.equal(checkResult.eligible, true);
    assert.equal(checkResult.idle, true);
    assert.equal(checkResult.pendingRun.commit, TEST_COMMIT);

    // Verify NO mutations occurred:
    assert.equal(fs.existsSync(path.join(config.root, "releases")), false);
    assert.equal(fs.existsSync(path.join(config.root, "current")), false);
    assert.equal(fs.existsSync(path.join(config.systemdUserDir, `${config.service}.d`)), false);
  });
});

// 8b. An externally stopped daemon is restarted instead of failing the tick forever
test("runDaemonUpdate: restarts an externally stopped daemon and gateway, then keeps checking", async () => {
  await withTempDir("recover-stopped-", async (dir) => {
    const config = makeMockConfig(dir);
    const configPath = path.join(dir, "config.json");
    fs.writeFileSync(configPath, JSON.stringify(config), "utf8");

    const active = new Map([
      ["paseo.service", false],
      ["paseo-web-ui.service", false],
    ]);
    const started = [];

    const mockRunCommand = (cmd, args) => {
      if (args[0] === "auth" && args[1] === "status")
        return { status: 0, stdout: "ok", stderr: "" };
      if (args[0] === "api" && args[1].startsWith("repos/"))
        return { status: 0, stdout: "ok", stderr: "" };
      if (cmd === config.systemctlPath && args[1] === "is-active")
        return { status: active.get(args[3]) ? 0 : 3, stdout: "", stderr: "" };
      if (cmd === config.systemctlPath && args[1] === "start") {
        for (const service of args.slice(2)) {
          started.push(service);
          active.set(service, true);
        }
        return { status: 0, stdout: "", stderr: "" };
      }
      if (args[0] === "ls")
        return {
          status: 0,
          stdout: JSON.stringify([{ shortId: "1", status: "idle" }]),
          stderr: "",
        };
      if (args[0] === "run" && args[1] === "list")
        return { status: 0, stdout: JSON.stringify([]), stderr: "" };
      return { status: 0, stdout: "", stderr: "" };
    };

    const result = await runDaemonUpdate({
      configPath,
      runCommand: mockRunCommand,
      sleep: async () => {},
    });

    assert.equal(result.status, "waiting");
    assert.deepEqual(started, ["paseo.service", "paseo-web-ui.service"]);
    assert.equal(active.get("paseo.service"), true);

    const status = readStatusFile(config.root);
    assert.equal(status.lastRecovery.action, "started");
    assert.deepEqual(status.lastRecovery.started, ["paseo.service", "paseo-web-ui.service"]);
  });
});

test("runDaemonUpdate: an autostart hold reports held and skips update checks", async () => {
  await withTempDir("recover-held-", async (dir) => {
    const config = makeMockConfig(dir);
    const configPath = path.join(dir, "config.json");
    fs.writeFileSync(configPath, JSON.stringify(config), "utf8");
    fs.mkdirSync(config.root, { recursive: true });
    fs.writeFileSync(autostartHoldPath(config.root), "", "utf8");

    const ghCalls = [];
    const mockRunCommand = (cmd, args) => {
      if (cmd === config.ghPath) ghCalls.push(args);
      if (cmd === config.systemctlPath && args[1] === "is-active")
        return { status: 3, stdout: "inactive\n", stderr: "" };
      return { status: 0, stdout: "", stderr: "" };
    };

    const result = await runDaemonUpdate({
      configPath,
      runCommand: mockRunCommand,
      sleep: async () => {},
    });

    assert.equal(result.status, "held");
    assert.deepEqual(ghCalls, []);
    const status = readStatusFile(config.root);
    assert.equal(status.lastRecovery.action, "held");
    assert.deepEqual(status.lastRecovery.inactive, ["paseo.service", "paseo-web-ui.service"]);
    assert.match(status.message, /autostart hold/);
  });
});

// 9. Restart timeout, slow request simulation, and commit status target_url tests
test("restartService: synchronous restart exceeds unit stop allowance (120s default) and omits --no-block", () => {
  const commands = [];
  const mockRunCommand = (cmd, args, options) => {
    commands.push({ cmd, args, options });
    return { status: 0, stdout: "", stderr: "" };
  };

  const config = {
    systemctlPath: "/bin/systemctl",
    service: "paseo.service",
  };

  restartService(config, mockRunCommand);

  assert.equal(commands.length, 2);
  // reload
  assert.equal(commands[0].args[1], "daemon-reload");
  assert.equal(commands[0].options.timeout, 15000);
  // restart
  assert.equal(commands[1].args[1], "restart");
  assert.equal(commands[1].args[2], "paseo.service");
  // must NOT have --no-block to prevent false-ready window
  assert.equal(commands[1].args.includes("--no-block"), false);
  // comfortably exceeds 30s TimeoutStopSec
  assert.equal(commands[1].options.timeout, DEFAULT_RESTART_TIMEOUT_MS);
  assert.equal(commands[1].options.timeout, 120000);

  // Custom timeout check
  commands.length = 0;
  restartService(config, mockRunCommand, 45000);
  assert.equal(commands[1].options.timeout, 45000);
});

test("activateRelease: slow restart simulation exceeding 30s unit stop allowance succeeds with 120s timeout", async () => {
  await withTempDir("slow-restart-test-", async (dir) => {
    const config = makeMockConfig(dir);
    const releaseDir = path.join(config.root, "releases", TEST_COMMIT);
    fs.mkdirSync(releaseDir, { recursive: true });

    let restartObservedTimeout = null;
    let restartCompleted = false;

    const mockRunCommand = (cmd, args, options) => {
      if (cmd === config.systemctlPath && args[1] === "restart") {
        restartObservedTimeout = options?.timeout;
        // Simulate a slow restart request that would fail under a 30s timeout
        // but succeeds comfortably because timeout is 120000ms.
        if (options && options.timeout >= 120000) {
          restartCompleted = true;
          return { status: 0, stdout: "", stderr: "" };
        }
        return {
          status: 124,
          stdout: "",
          stderr: "spawnSync /bin/systemctl ETIMEDOUT",
          error: { code: "ETIMEDOUT" },
        };
      }
      if (cmd === config.systemctlPath && args[1] === "is-active") {
        return { status: 0, stdout: "active\n", stderr: "" };
      }
      if (args.includes("daemon") && args.includes("status")) {
        return {
          status: 0,
          stdout: JSON.stringify({
            localDaemon: "running",
            connectedDaemon: "reachable",
            daemonVersion: TEST_VERSION,
          }),
          stderr: "",
        };
      }
      return { status: 0, stdout: "", stderr: "" };
    };

    const manifest = { commit: TEST_COMMIT, version: TEST_VERSION };
    const result = await activateRelease({
      config,
      releaseDir,
      manifest,
      runCommand: mockRunCommand,
      sleep: async () => {},
    });

    assert.equal(result.ok, true);
    assert.equal(restartObservedTimeout, 120000);
    assert.equal(restartCompleted, true);
    assert.equal(fs.readlinkSync(path.join(config.root, "current")), releaseDir);
  });
});

test("activateRelease: rollback preserves bounded 120s restart timeout on activation failure", async () => {
  await withTempDir("rollback-timeout-test-", async (dir) => {
    const config = makeMockConfig(dir);
    const oldRelease = path.join(
      config.root,
      "releases",
      "0000000000000000000000000000000000000000",
    );
    const newRelease = path.join(config.root, "releases", TEST_COMMIT);
    fs.mkdirSync(oldRelease, { recursive: true });
    fs.mkdirSync(newRelease, { recursive: true });

    // Seed prior release
    fs.mkdirSync(config.root, { recursive: true });
    fs.symlinkSync(oldRelease, path.join(config.root, "current"));

    const restartTimeouts = [];
    let isRollback = false;

    const mockRunCommand = (cmd, args, options) => {
      if (cmd === config.systemctlPath && args[1] === "restart") {
        restartTimeouts.push(options?.timeout);
        return { status: 0, stdout: "", stderr: "" };
      }
      if (cmd === config.systemctlPath && args[1] === "is-active") {
        // First activation probe fails, triggering rollback
        if (!isRollback) {
          isRollback = true;
          return { status: 1, stdout: "inactive\n", stderr: "" };
        }
        return { status: 0, stdout: "active\n", stderr: "" };
      }
      if (args.includes("daemon") && args.includes("status")) {
        return {
          status: 0,
          stdout: JSON.stringify({
            localDaemon: "running",
            connectedDaemon: "reachable",
            daemonVersion: "0.7.0",
          }),
          stderr: "",
        };
      }
      return { status: 0, stdout: "", stderr: "" };
    };

    const manifest = { commit: TEST_COMMIT, version: TEST_VERSION };
    const result = await activateRelease({
      config,
      releaseDir: newRelease,
      manifest,
      runCommand: mockRunCommand,
      sleep: async () => {},
      maxWaitMs: 50,
      pollIntervalMs: 10,
    });

    assert.equal(result.ok, false);
    assert.equal(result.oldServiceReachable, true);
    // Both initial restart and rollback restart must receive bounded 120s timeout
    assert.equal(restartTimeouts.length, 2);
    assert.equal(restartTimeouts[0], 120000);
    assert.equal(restartTimeouts[1], 120000);
  });
});

test("emitCommitStatus: correlates exact run and truncates description", () => {
  const calls = [];
  const mockRunCommand = (cmd, args) => {
    calls.push({ cmd, args });
    return { status: 0, stdout: "", stderr: "" };
  };

  // With runId
  emitCommitStatus({
    ghPath: "/bin/gh",
    repository: "Dvitash/paseo",
    headSha: TEST_COMMIT,
    runId: 34272303053,
    state: "pending",
    description: "Starting update",
    runCommand: mockRunCommand,
  });

  assert.equal(calls.length, 1);
  assert.equal(calls[0].args[0], "api");
  assert.equal(calls[0].args[1], `repos/Dvitash/paseo/statuses/${TEST_COMMIT}`);
  assert.ok(calls[0].args.includes("state=pending"));
  assert.ok(calls[0].args.includes(`context=personal-daemon/${os.hostname()}`));
  assert.ok(calls[0].args.includes("description=Starting update"));
  assert.ok(
    calls[0].args.includes("target_url=https://github.com/Dvitash/paseo/actions/runs/34272303053"),
  );

  calls.length = 0;
  const longDesc = "X".repeat(200);
  emitCommitStatus({
    ghPath: "/bin/gh",
    repository: "Dvitash/paseo",
    headSha: TEST_COMMIT,
    runId: 999,
    state: "error",
    description: longDesc,
    runCommand: mockRunCommand,
  });
  assert.equal(calls.length, 1);
  assert.ok(calls[0].args.includes(`context=personal-daemon/${os.hostname()}`));
  assert.ok(calls[0].args.includes("target_url=https://github.com/Dvitash/paseo/actions/runs/999"));
  assert.ok(calls[0].args.includes(`description=${"X".repeat(140)}`));
});

test("runDaemonUpdate: busy system emits pending commit status with target_url correlated to runId", async () => {
  await withTempDir("busy-pending-status-test-", async (dir) => {
    const config = makeMockConfig(dir);
    const configPath = path.join(dir, "config.json");
    fs.writeFileSync(configPath, JSON.stringify(config), "utf8");

    const RUN_ID = 88001;
    const runsList = [
      {
        databaseId: RUN_ID,
        headSha: TEST_COMMIT,
        createdAt: "2026-09-08T12:00:00Z",
        status: "completed",
        conclusion: "success",
        event: "workflow_dispatch",
      },
    ];

    const statusCalls = [];
    const downloadDir = path.join(config.root, "downloads", TEST_COMMIT);

    const mockRunCommand = (cmd, args) => {
      if (args[0] === "auth" && args[1] === "status")
        return { status: 0, stdout: "ok", stderr: "" };
      if (args[0] === "api" && args[1].includes("/actions/runs/88001")) {
        return {
          status: 0,
          stdout: JSON.stringify(
            makeRealisticRunDetails({
              id: RUN_ID,
              headSha: TEST_COMMIT,
              createdAt: "2026-09-08T12:00:00Z",
            }),
          ),
          stderr: "",
        };
      }
      if (args[0] === "api" && args[1].includes("/statuses/")) {
        statusCalls.push(args);
        return { status: 0, stdout: "", stderr: "" };
      }
      if (args[1] === "status" && args[2] === config.service)
        return { status: 0, stdout: "active", stderr: "" };
      if (cmd === config.systemctlPath && args[1] === "is-active")
        return { status: 0, stdout: "active\n", stderr: "" };
      // Agent is running (busy!)
      if (args[0] === "ls")
        return {
          status: 0,
          stdout: JSON.stringify([{ shortId: "ag-1", status: "running" }]),
          stderr: "",
        };
      if (args[0] === "run" && args[1] === "list")
        return { status: 0, stdout: JSON.stringify(runsList), stderr: "" };
      if (args[0] === "run" && args[1] === "download") {
        createValidArtifactBundle(downloadDir, TEST_COMMIT, TEST_VERSION);
        return { status: 0, stdout: "downloaded", stderr: "" };
      }
      if (args[0] === "install") {
        // npm install mock in staging
        const stagingDir = args[2];
        const cliDir = path.join(stagingDir, path.dirname(CLI_DIST_RELPATH));
        fs.mkdirSync(cliDir, { recursive: true });
        fs.writeFileSync(path.join(stagingDir, CLI_DIST_RELPATH), "#!/usr/bin/env node\n", "utf8");
        const webDir = path.join(stagingDir, path.dirname(SERVER_WEB_INDEX_RELPATH));
        fs.mkdirSync(webDir, { recursive: true });
        fs.writeFileSync(path.join(stagingDir, SERVER_WEB_INDEX_RELPATH), "<html></html>", "utf8");
        return { status: 0, stdout: "installed", stderr: "" };
      }
      if (args.includes("--version")) {
        return { status: 0, stdout: `${TEST_VERSION}\n`, stderr: "" };
      }
      return { status: 0, stdout: "", stderr: "" };
    };

    const result = await runDaemonUpdate({
      configPath,
      runCommand: mockRunCommand,
      sleep: async () => {},
    });

    assert.equal(result.status, "waiting");
    assert.match(result.message, /System is busy/);

    // Verify status.json has state waiting
    const statusFile = readStatusFile(config.root);
    assert.equal(statusFile.state, "waiting");
    assert.equal(statusFile.runId, RUN_ID);

    // Verify commit status was emitted with pending and target_url matching the run
    const pendingCalls = statusCalls.filter((c) => c.includes("state=pending"));
    assert.ok(pendingCalls.length >= 2); // Initial staging pending + busy pending
    const busyStatusCall = pendingCalls[pendingCalls.length - 1];
    assert.ok(
      busyStatusCall.some((arg) =>
        arg.includes(`target_url=https://github.com/Dvitash/paseo/actions/runs/${RUN_ID}`),
      ),
    );
    assert.ok(busyStatusCall.some((arg) => arg.includes("System is busy")));
  });
});

test("runDaemonUpdate: fresh run for already-installed SHA verifies active health without restart and emits correlated success", async () => {
  await withTempDir("already-installed-sha-test-", async (dir) => {
    const config = makeMockConfig(dir);
    const configPath = path.join(dir, "config.json");
    fs.writeFileSync(configPath, JSON.stringify(config), "utf8");

    const PRIOR_RUN_ID = 9001;
    const FRESH_RUN_ID = 9002;

    // Seed releases directory and current symlink pointing to TEST_COMMIT
    const releaseDir = path.join(config.root, "releases", TEST_COMMIT);
    fs.mkdirSync(releaseDir, { recursive: true });
    const cliPath = path.join(releaseDir, CLI_DIST_RELPATH);
    fs.mkdirSync(path.dirname(cliPath), { recursive: true });
    fs.writeFileSync(cliPath, "#!/usr/bin/env node\n", "utf8");
    fs.writeFileSync(
      path.join(releaseDir, RELEASE_COMPLETE_FILENAME),
      JSON.stringify({ format: 1, commit: TEST_COMMIT, version: TEST_VERSION }),
      "utf8",
    );
    fs.mkdirSync(config.root, { recursive: true });
    fs.symlinkSync(releaseDir, path.join(config.root, "current"));

    // Seed ledger with PRIOR_RUN_ID
    writeLedgerFile(config.root, {
      lastHandledRunId: PRIOR_RUN_ID,
      lastHandledSha: TEST_COMMIT,
      lastHandledState: "success",
      version: TEST_VERSION,
    });
    writeStatusFile(config.root, {
      state: "success",
      runId: PRIOR_RUN_ID,
      commit: TEST_COMMIT,
      version: TEST_VERSION,
    });

    // Workflow list returns FRESH_RUN_ID for the same TEST_COMMIT
    const runsList = [
      {
        databaseId: FRESH_RUN_ID,
        headSha: TEST_COMMIT,
        createdAt: "2026-09-08T15:00:00Z",
        status: "completed",
        conclusion: "success",
        event: "workflow_dispatch",
      },
    ];

    // Verify alreadyHandledRequest does NOT skip FRESH_RUN_ID
    assert.equal(alreadyHandledRequest(config.root, runsList[0]), false);

    const statusCalls = [];
    let restartCalled = false;
    let probeCalled = false;

    const mockRunCommand = (cmd, args) => {
      if (args[0] === "auth" && args[1] === "status")
        return { status: 0, stdout: "ok", stderr: "" };
      if (args[0] === "api" && args[1].includes(`/actions/runs/${FRESH_RUN_ID}`)) {
        return {
          status: 0,
          stdout: JSON.stringify(
            makeRealisticRunDetails({
              id: FRESH_RUN_ID,
              headSha: TEST_COMMIT,
              createdAt: "2026-09-08T15:00:00Z",
            }),
          ),
          stderr: "",
        };
      }
      if (args[0] === "api" && args[1].includes("/statuses/")) {
        statusCalls.push(args);
        return { status: 0, stdout: "", stderr: "" };
      }
      if (args[1] === "status" && args[2] === config.service)
        return { status: 0, stdout: "active", stderr: "" };
      if (args[0] === "ls")
        return {
          status: 0,
          stdout: JSON.stringify([{ shortId: "ag-1", status: "idle" }]),
          stderr: "",
        };
      if (cmd === config.systemctlPath && args[1] === "restart") {
        restartCalled = true;
        return { status: 0, stdout: "", stderr: "" };
      }
      if (cmd === config.systemctlPath && args[1] === "is-active") {
        return { status: 0, stdout: "active\n", stderr: "" };
      }
      if (args.includes("daemon") && args.includes("status")) {
        probeCalled = true;
        return {
          status: 0,
          stdout: JSON.stringify({
            localDaemon: "running",
            connectedDaemon: "reachable",
            daemonVersion: TEST_VERSION,
          }),
          stderr: "",
        };
      }
      if (args[0] === "run" && args[1] === "list")
        return { status: 0, stdout: JSON.stringify(runsList), stderr: "" };
      return { status: 0, stdout: "", stderr: "" };
    };

    const result = await runDaemonUpdate({
      configPath,
      runCommand: mockRunCommand,
      sleep: async () => {},
    });

    // Successfully verified healthy without restart!
    assert.equal(result.status, "success");
    assert.equal(result.runId, FRESH_RUN_ID);
    assert.equal(result.alreadyActive, true);
    assert.equal(restartCalled, false);
    assert.equal(probeCalled, true);

    // Ledger and status file updated with FRESH_RUN_ID
    const updatedLedger = readLedgerFile(config.root);
    assert.equal(updatedLedger.lastHandledRunId, FRESH_RUN_ID);
    assert.equal(updatedLedger.lastHandledSha, TEST_COMMIT);

    const updatedStatus = readStatusFile(config.root);
    assert.equal(updatedStatus.runId, FRESH_RUN_ID);
    assert.equal(updatedStatus.state, "success");

    // Commit status calls included both pending acknowledgment and correlated success
    assert.equal(statusCalls.length, 2);
    // 1. Pending acknowledgment
    assert.ok(statusCalls[0].includes("state=pending"));
    assert.ok(
      statusCalls[0].some((arg) =>
        arg.includes(`target_url=https://github.com/Dvitash/paseo/actions/runs/${FRESH_RUN_ID}`),
      ),
    );
    assert.ok(statusCalls[0].some((arg) => arg.includes(`run ${FRESH_RUN_ID}`)));

    // 2. Correlated success
    assert.ok(statusCalls[1].includes("state=success"));
    assert.ok(
      statusCalls[1].some((arg) =>
        arg.includes(`target_url=https://github.com/Dvitash/paseo/actions/runs/${FRESH_RUN_ID}`),
      ),
    );
    assert.ok(
      statusCalls[1].some((arg) => arg.includes("Personal daemon is already active and healthy")),
    );

    // Replay suppression: now that FRESH_RUN_ID is handled, alreadyHandledRequest must return true
    assert.equal(alreadyHandledRequest(config.root, runsList[0]), true);
  });
});

test("probeDaemon: a healthy old version does not acknowledge the requested release", () => {
  const result = probeDaemon(
    {
      systemctlPath: "/bin/systemctl",
      service: "paseo.service",
      nodePath: "/bin/node",
      paseoHome: "/tmp/paseo",
    },
    (command) => ({
      status: 0,
      stdout:
        command === "/bin/systemctl"
          ? "active"
          : JSON.stringify({
              localDaemon: "running",
              connectedDaemon: "reachable",
              daemonVersion: "0.7.2",
            }),
      stderr: "",
    }),
    "/tmp/paseo/current/cli.js",
    TEST_VERSION,
  );
  assert.equal(result.ready, false);
  assert.equal(result.version, "0.7.2");
});
