"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { execFileSync } = require("node:child_process");
const crypto = require("node:crypto");

const {
  PROVENANCE_SCHEMA_VERSION,
  fingerprintRecords,
  collectProvenance,
  compareProvenance
} = require("../shared/provenance-utils.cjs");

const { repositoryRoot } = require("../shared/paths.cjs");

const makeGitDir = () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "prov-test-"));
  execFileSync("git", ["init", "-q"], { cwd: dir });
  fs.writeFileSync(path.join(dir, "fixture-a.wav"), "fixture-a-bytes");
  execFileSync("git", ["add", "-A"], { cwd: dir });
  execFileSync("git", ["commit", "-q", "-m", "seed"], {
    cwd: dir,
    env: { ...process.env, GIT_AUTHOR_NAME: "t", GIT_AUTHOR_EMAIL: "t@t", GIT_COMMITTER_NAME: "t", GIT_COMMITTER_EMAIL: "t@t" }
  });
  return dir;
};

test("provenance block uses content protocol schema version 2", () => {
  assert.equal(PROVENANCE_SCHEMA_VERSION, 2);
});

test("collection is stable on an isolated checkout", () => {
  const repoDir = makeGitDir();
  const a = collectProvenance({ repoDir });
  const b = collectProvenance({ repoDir });
  fs.rmSync(repoDir, { recursive: true, force: true });
  assert.ok(a.source.dirty_fingerprint);
  assert.ok(a.source.git_head);
  assert.match(a.source.git_head, /^[0-9a-f]{40}$/);
  assert.equal(a.source.dirty_fingerprint, b.source.dirty_fingerprint);
  assert.equal(a.schemaVersion, 2);
});

test("binary and fixture paths are recorded repo-relative (privacy)", () => {
  const binary = path.join(repositoryRoot, ".tmp", "provenance-probe.bin");
  fs.mkdirSync(path.dirname(binary), { recursive: true });
  fs.writeFileSync(binary, "probe-bytes");
  const fixture = path.join(repositoryRoot, "tests", "fixtures-probe.wav");
  fs.mkdirSync(path.dirname(fixture), { recursive: true });
  fs.writeFileSync(fixture, "probe-fixture");
  try {
    const p = collectProvenance({ binaryPath: binary, fixturePaths: [fixture], profile: "release" });
    const json = JSON.stringify(p);
    assert.ok(!json.includes(binary.replace(/\\/g, "/")), "absolute binary path must not leak");
    assert.ok(!json.includes("probe-bytes"));
    assert.ok(p.build.binary.path.startsWith(".tmp/"), `binary recorded relative: ${p.build.binary.path}`);
    assert.ok(p.fixtures.length >= 1);
    assert.equal(p.fixtures[0].sha256.length, 64);
  } finally {
    fs.rmSync(binary, { force: true });
    fs.rmSync(fixture, { force: true });
  }
});

test("clean tree and dirty tree produce different fingerprints, same head", () => {
  const repoDir = makeGitDir();
  try {
    const clean = collectProvenance({ repoDir });
    assert.equal(clean.source.dirty, false);
    const cleanFp = clean.source.dirty_fingerprint;
    assert.ok(cleanFp);

    // Touch an untracked file to make the tree dirty.
    fs.writeFileSync(path.join(repoDir, "untracked.txt"), "hello");
    const dirty = collectProvenance({ repoDir });
    assert.equal(dirty.source.dirty, true);
    assert.notEqual(dirty.source.dirty_fingerprint, cleanFp);

    const cmp = compareProvenance(clean, dirty);
    assert.equal(cmp.comparable, false);
    assert.ok(cmp.mismatches.includes("dirty-tree-differs"));
  } finally {
    fs.rmSync(repoDir, { recursive: true, force: true });
  }
});

test("comparison rejects different git heads", () => {
  const repoDir = makeGitDir();
  try {
    const first = collectProvenance({ repoDir });
    fs.appendFileSync(path.join(repoDir, "tracked.txt"), "change");
    execFileSync("git", ["add", "-A"], { cwd: repoDir });
    execFileSync("git", ["commit", "-q", "-m", "second"], {
      cwd: repoDir,
      env: { ...process.env, GIT_AUTHOR_NAME: "t", GIT_AUTHOR_EMAIL: "t@t", GIT_COMMITTER_NAME: "t", GIT_COMMITTER_EMAIL: "t@t" }
    });
    const second = collectProvenance({ repoDir });
    const cmp = compareProvenance(first, second);
    assert.equal(cmp.comparable, false);
    assert.ok(cmp.mismatches.some((m) => m.startsWith("git-head")));
  } finally {
    fs.rmSync(repoDir, { recursive: true, force: true });
  }
});

test("compareProvenance identifies binary and fixture drift", () => {
  const binary = require.resolve("../shared/provenance-utils.cjs");
  const fixture = __filename;
  const repoDir = makeGitDir();
  const base = collectProvenance({ repoDir, binaryPath: binary, fixturePaths: [fixture], profile: "release" });
  fs.rmSync(repoDir, { recursive: true, force: true });
  assert.ok(base.build.binary, "baseline must carry a binary identity");
  assert.equal(base.fixtures.length, 1, "baseline must carry a fixture identity");
  const sameHead = JSON.parse(JSON.stringify(base));
  assert.equal(compareProvenance(base, sameHead).comparable, true);

  const binDiff = JSON.parse(JSON.stringify(sameHead));
  binDiff.build.binary = { path: "x", sha256: "aa".repeat(32) };
  assert.ok(compareProvenance(base, binDiff).mismatches.includes("binary-sha-differs"));

  const oneMissingBin = JSON.parse(JSON.stringify(sameHead));
  oneMissingBin.build.binary = null;
  assert.ok(compareProvenance(base, oneMissingBin).mismatches.includes("binary-identity-missing"));

  const fpDiff = JSON.parse(JSON.stringify(sameHead));
  fpDiff.source.dirty_fingerprint = "bb".repeat(32);
  assert.ok(compareProvenance(base, fpDiff).mismatches.includes("dirty-tree-differs"));

  const fixtureDiff = JSON.parse(JSON.stringify(sameHead));
  fixtureDiff.fixtures = [{ ...base.fixtures[0], sha256: "cc".repeat(32) }];
  assert.ok(compareProvenance(base, fixtureDiff).mismatches.includes("fixture-sha-differs"));
});

test("workload and attribution are recorded verbatim", () => {
  const p = collectProvenance({ profile: "release", attribution: ["no-device"], workload: { mode: "quick", trials: 3 } });
  assert.equal(p.build.profile, "release");
  assert.deepEqual(p.attribution, ["no-device"]);
  assert.deepEqual(p.workload, { mode: "quick", trials: 3 });
});

test("attachReportProvenance is idempotent per report", () => {
  const { attachReportProvenance } = require("../shared/provenance-utils.cjs");
  const report = { summary: { pass: true }, generated_at: "legacy-frozen" };
  attachReportProvenance(report, { attribution: ["a"] });
  const first = report.provenance;
  assert.equal(first.schemaVersion, 2);
  attachReportProvenance(report, { attribution: ["a"] });
  assert.equal(report.provenance, first, "re-attach must not replace the block");
  assert.equal(report.generated_at, "legacy-frozen", "legacy field must stay untouched");
});

test("same status keeps detecting tracked and untracked content edits", () => {
  const repoDir = makeGitDir();
  try {
    const file = path.join(repoDir, "fixture-a.wav");
    fs.writeFileSync(file, "first edit");
    const a = collectProvenance({ repoDir });
    fs.writeFileSync(file, "second edit");
    const b = collectProvenance({ repoDir });
    assert.ok(a.source.dirty_fingerprint);
    assert.notEqual(a.source.dirty_fingerprint, b.source.dirty_fingerprint);
    fs.writeFileSync(path.join(repoDir, "新 曲 [x].txt"), "untracked one");
    const c = collectProvenance({ repoDir });
    fs.writeFileSync(path.join(repoDir, "新 曲 [x].txt"), "untracked two");
    assert.notEqual(c.source.dirty_fingerprint, collectProvenance({ repoDir }).source.dirty_fingerprint);
  } finally { fs.rmSync(repoDir, { recursive: true, force: true }); }
});

test("index content participates when worktree returns to HEAD", () => {
  const repoDir = makeGitDir();
  try {
    const file = path.join(repoDir, "fixture-a.wav");
    const original = fs.readFileSync(file);
    const fingerprints = [];
    for (const content of ["stage one", "stage two"]) {
      fs.writeFileSync(file, content);
      execFileSync("git", ["add", "--", "fixture-a.wav"], { cwd: repoDir });
      fs.writeFileSync(file, original);
      const p = collectProvenance({ repoDir });
      assert.ok(p.source.dirty_fingerprint);
      fingerprints.push(p.source.dirty_fingerprint);
    }
    assert.notEqual(fingerprints[0], fingerprints[1]);
  } finally { fs.rmSync(repoDir, { recursive: true, force: true }); }
});

test("deletion, rename, Unicode and spaces stay distinct", () => {
  const repoDir = makeGitDir();
  try {
    const clean = collectProvenance({ repoDir });
    execFileSync("git", ["mv", "fixture-a.wav", "新 曲.wav"], { cwd: repoDir });
    const renamed = collectProvenance({ repoDir });
    assert.ok(renamed.source.dirty_fingerprint);
    fs.rmSync(path.join(repoDir, "新 曲.wav"));
    const deleted = collectProvenance({ repoDir });
    assert.ok(deleted.source.dirty_fingerprint);
    assert.notEqual(renamed.source.dirty_fingerprint, deleted.source.dirty_fingerprint);
    assert.notEqual(clean.source.dirty_fingerprint, deleted.source.dirty_fingerprint);

  } finally { fs.rmSync(repoDir, { recursive: true, force: true }); }
});

test("ignored output and untracked credentials never affect content identity", () => {
  const repoDir = makeGitDir();
  try {
    fs.writeFileSync(path.join(repoDir, ".gitignore"), "ignored/\n");
    const before = collectProvenance({ repoDir });
    for (const dir of ["target", "node_modules", "ignored"]) {
      fs.mkdirSync(path.join(repoDir, dir));
      fs.writeFileSync(path.join(repoDir, dir, "secret.key"), "not fingerprint input");
    }
    fs.writeFileSync(path.join(repoDir, ".env"), "never read this");
    fs.writeFileSync(path.join(repoDir, "id_ed25519"), "never read this either");
    const after = collectProvenance({ repoDir });
    assert.ok(before.source.dirty_fingerprint);
    assert.equal(after.source.dirty_fingerprint, before.source.dirty_fingerprint);
    execFileSync("git", ["add", "--", ".env"], { cwd: repoDir });
    assert.equal(collectProvenance({ repoDir }).source.dirty_fingerprint, null,
      "sensitive tracked change makes identity unavailable instead of reading its content");
  } finally { fs.rmSync(repoDir, { recursive: true, force: true }); }
});

test("full fixture set, CPU, compiler, profile and binary are mandatory for comparison", () => {
  const repoDir = makeGitDir();
  try {
    const file = path.join(repoDir, "fixture-a.wav");
    const base = collectProvenance({ repoDir, binaryPath: file, fixturePaths: [file], profile: "release" });
    assert.equal(compareProvenance(base, structuredClone(base)).comparable, true);
    for (const mutate of [
      p => { p.host.cpu_class = "different CPU"; },
      p => { p.build.toolchain = "different compiler"; },
      p => { p.build.profile = "debug"; },
      p => { p.fixtures = []; },
      p => { p.fixtures.push({ name: "extra", sha256: "a".repeat(64) }); },
      p => { p.fixtures[0].sha256 = null; },
      p => { p.fixtures.push(p.fixtures[0]); }
    ]) {
      const changed = structuredClone(base); mutate(changed);
      assert.equal(compareProvenance(base, changed).comparable, false);
      assert.equal(compareProvenance(changed, base).comparable, false);
    }
    const noBinary = structuredClone(base); noBinary.build.binary = null;
    assert.ok(compareProvenance(noBinary, noBinary).mismatches.includes("binary-identity-missing"));
    const missing = collectProvenance({ repoDir, binaryPath: file, fixturePaths: [path.join(repoDir, "absent")], profile: "release" });
    assert.equal(missing.fixtures.length, 1);
    assert.equal(missing.fixtures[0].sha256, null);
    assert.equal(compareProvenance(missing, missing).comparable, false);
  } finally { fs.rmSync(repoDir, { recursive: true, force: true }); }
});

test("comparison rejects missing or blank required identities on either or both sides", () => {
  const repoDir = makeGitDir();
  try {
    const file = path.join(repoDir, "fixture-a.wav");
    const base = collectProvenance({ repoDir, binaryPath: file, fixturePaths: [file], profile: "release" });
    assert.deepEqual(compareProvenance(base, structuredClone(base)), { comparable: true, mismatches: [] });
    for (const [keys, reason] of [
      [["host", "os"], "host-identity-missing"],
      [["host", "arch"], "host-identity-missing"],
      [["host", "cpu_class"], "cpu-class-missing"],
      [["build", "profile"], "build-profile-missing"],
      [["build", "toolchain"], "toolchain-missing"],
      [["build", "binary", "sha256"], "binary-identity-missing"],
      [["source", "git_head"], "missing-git-head"],
      [["source", "dirty_fingerprint"], "missing-dirty-fingerprint"],
      [["fixtures", 0, "name"], "fixture-identity-missing-or-duplicate"],
      [["fixtures", 0, "sha256"], "fixture-identity-missing-or-duplicate"]
    ]) {
      const field = keys.at(-1);
      for (const value of [undefined, null, "", " \t\r\n", "\u2003", false, 0, 42, {}, []]) {
        const changed = structuredClone(base);
        const owner = keys.slice(0, -1).reduce((object, key) => object[key], changed);
        if (value === undefined) delete owner[field];
        else owner[field] = value;
        for (const [left, right] of [[changed, base], [base, changed], [changed, changed]]) {
          assert.deepEqual(compareProvenance(left, right), { comparable: false, mismatches: [reason] },
            `${keys.join(".")} = ${JSON.stringify(value)}`);
        }
      }
      const padded = structuredClone(base);
      const owner = keys.slice(0, -1).reduce((object, key) => object[key], padded);
      owner[field] += " ";
      assert.equal(compareProvenance(padded, padded).comparable, true, keys.join("."));
      assert.equal(compareProvenance(base, padded).comparable, false, keys.join("."));
      assert.equal(compareProvenance(padded, base).comparable, false, keys.join("."));
    }
    const emptyFixtures = structuredClone(base); emptyFixtures.fixtures = [];
    assert.equal(compareProvenance(emptyFixtures, emptyFixtures).comparable, true);
    for (const fixtures of [undefined, null, {}, "fixture.wav", [null]]) {
      const invalid = { ...emptyFixtures, fixtures };
      if (fixtures === undefined) delete invalid.fixtures;
      const expected = { comparable: false, mismatches: ["fixture-identity-missing-or-duplicate"] };
      assert.deepEqual(compareProvenance(emptyFixtures, invalid), expected);
      assert.deepEqual(compareProvenance(invalid, emptyFixtures), expected);
      assert.deepEqual(compareProvenance(invalid, invalid), expected);
    }
    for (const field of ["source", "host", "build"]) {
      for (const value of [undefined, null]) {
        const changed = structuredClone(base);
        if (value === undefined) delete changed[field];
        else changed[field] = value;
        for (const [left, right] of [[changed, base], [base, changed], [changed, changed]]) {
          const result = compareProvenance(left, right);
          assert.equal(result.comparable, false, field);
          assert.ok(result.mismatches.some(reason => reason.includes("missing")), field);
        }
      }
    }
  } finally { fs.rmSync(repoDir, { recursive: true, force: true }); }
});

test("legacy v1 reports are readable but explicitly not comparable", () => {
  const old = { schemaVersion: 1 };
  const result = compareProvenance(old, old);
  assert.equal(result.comparable, false);
  assert.match(result.mismatches[0], /unsupported-provenance-schema.*v2/);
});

test("failed Git probe is unavailable, never equal clean identity", () => {
  const repoDir = fs.mkdtempSync(path.join(os.tmpdir(), "prov-no-git-"));
  try {
    const p = collectProvenance({ repoDir });
    assert.equal(p.source.dirty_fingerprint, null);
    assert.equal(p.source.dirty, true);
    assert.equal(compareProvenance(p, p).comparable, false);
  } finally { fs.rmSync(repoDir, { recursive: true, force: true }); }
});

test("canonical v2 golden covers newline, Unicode, empty files and deletion", () => {
  const rows = [
    [" M", "新 曲\n.wav", "", "100644 " + "a".repeat(40) + " 0\t新 曲\n.wav\0", "file", "b".repeat(64)],
    [" D", "gone.wav", "", "", "deleted", ""],
    ["??", "empty.wav", "", "", "file", crypto.createHash("sha256").update("").digest("hex")]
  ].map(row => row.map(field => Buffer.from(field)));
  const actual = fingerprintRecords(rows);
  assert.equal(actual, "6c0bf0b1562e1d826cc2e5ad22a46cf7f39e4fe66484ee1814fc905cdabc7c6f");
  assert.equal(fingerprintRecords(rows.toReversed()), actual);
  rows[2][4] = Buffer.from("deleted");
  assert.notEqual(fingerprintRecords(rows), actual);
});
