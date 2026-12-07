#!/usr/bin/env node
"use strict";

/**
 * Performance artifact provenance (PERF-005 remediation).
 *
 * Node mirror of `crates/sumi-bench/src/bench_provenance.rs`: one versioned provenance block
 * shared by Electron reports, Sumi benchmarks and native probe artifacts.
 *
 * The block records source identity (git HEAD, a privacy-safe dirty-tree
 * fingerprint, branch), build identity (profile/toolchain/binary SHA-256),
 * host identity (OS / arch / CPU), runtime versions and fixture hashes so
 * artifacts from different dirty trees or binaries can be judged
 * incomparable even when their `gitHead` matches.
 *
 * Privacy contract: v2 hashes framed Git status, index blob identities and
 * working-tree content digests. Raw paths/content never enter the report.
 * File names are recorded relative to the repo root only; no tokens,
 * credentials or unrestricted user paths enter the block.
 */

const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { execFileSync } = require("node:child_process");

const PROVENANCE_SCHEMA_VERSION = 2;
const DIRTY_FINGERPRINT_PROTOCOL = "sumi-dirty-v2";

const { repositoryRoot: repoRoot } = require("./paths.cjs");

const runGit = (args, cwd = repoRoot) => {
  try {
    return execFileSync("git", args, { cwd, encoding: "utf8", windowsHide: true, stdio: ["ignore", "pipe", "ignore"] }).trim();
  } catch {
    return null;
  }
};

const sha256Hex = (input) => crypto.createHash("sha256").update(input).digest("hex");

const hashFile = (filePath) => {
  try {
    return crypto.createHash("sha256").update(fs.readFileSync(filePath)).digest("hex");
  } catch {
    return null;
  }
};

const repoRelative = (filePath, cwd = repoRoot) => {
  const root = runGit(["rev-parse", "--show-toplevel"], cwd) || cwd;
  const rel = path.relative(root, path.resolve(filePath));
  return rel && !rel.startsWith("..") && !path.isAbsolute(rel)
    ? rel.split(path.sep).join("/") : path.basename(filePath);
};

// Canonical v2 stream: ASCII "sumi-dirty-v2\0", then records sorted by
// UTF-8 path bytes. Each record has six u64-BE-length-prefixed byte fields:
// XY status, destination path, rename source (or empty), raw ls-files --stage -z,
// type (file/executable/symlink/deleted), lowercase content SHA-256 (or empty).
// Index blob OIDs preserve staged changes even if worktree is reset to HEAD.
const fingerprintRecords = (records) => {
  const hash = crypto.createHash("sha256").update(Buffer.from("sumi-dirty-v2\0"));
  for (const fields of [...records].sort((a, b) => Buffer.compare(a[1], b[1]))) {
    for (const field of fields) {
      const bytes = Buffer.isBuffer(field) ? field : Buffer.from(field);
      const size = Buffer.alloc(8);
      size.writeBigUInt64BE(BigInt(bytes.length));
      hash.update(size).update(bytes);
    }
  }
  return hash.digest("hex");
};

const sensitivePath = (name) => name.split("/").some((part) =>
  /^(?:\.env|\.ssh|\.aws|\.gnupg|credentials?|secrets?|id_(?:rsa|dsa|ecdsa|ed25519))(?:\..*)?$/i.test(part) ||
  /\.(?:pem|key|p12|pfx)$/i.test(part));

const collectDirtyFingerprint = (repoDir) => {
  const gitBytes = (args) => execFileSync("git", args, {
    cwd: repoDir, windowsHide: true, stdio: ["ignore", "pipe", "ignore"], maxBuffer: 64 * 1024 * 1024
  });
  let dirty = true; // Unknown is never advertised as a clean checkout.
  try {
    const root = runGit(["rev-parse", "--show-toplevel"], repoDir);
    if (!root) throw new Error("no repository");
    const decoder = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
    const indexEntries = new Map();
    for (const entry of decoder.decode(gitBytes(["ls-files", "--stage", "-z"])).split("\0").filter(Boolean)) {
      const name = entry.slice(entry.indexOf("\t") + 1);
      indexEntries.set(name, (indexEntries.get(name) || "") + entry + "\0");
    }
    const fields = decoder.decode(gitBytes(["status", "--porcelain=v1", "-z", "--untracked-files=no"])).split("\0").filter(Boolean);
    const entries = [];
    for (let i = 0; i < fields.length; i++) {
      const status = fields[i].slice(0, 2);
      const name = fields[i].slice(3);
      const original = /[RC]/.test(status) ? fields[++i] : "";
      if (!name || original === undefined) throw new Error("invalid Git status");
      entries.push({ status, name, original });
    }
    // Git excludes prune these directories; no recursive filesystem walk.
    const untracked = gitBytes(["ls-files", "--others", "--exclude-standard", "--exclude=target/", "--exclude=node_modules/", "-z"]);
    for (const name of decoder.decode(untracked).split("\0").filter(Boolean)) {
      if (!sensitivePath(name)) entries.push({ status: "??", name, original: "" });
    }
    dirty = entries.length > 0;
    const records = entries.map(({ status, name, original }) => {
      if (sensitivePath(name) || (original && sensitivePath(original))) throw new Error("sensitive tracked change");
      // Git paths were decoded strictly above; no replacement characters.
      const parts = name.split("/");
      if (parts.some((part) => part === ".." || part === "target" || part === "node_modules")) throw new Error("excluded tracked change");
      let parent = root;
      for (const part of parts.slice(0, -1)) {
        parent = path.join(parent, part);
        try {
          if (!fs.lstatSync(parent).isDirectory()) throw new Error("unsafe parent");
        } catch (error) {
          if (error.code !== "ENOENT") throw error;
        }
      }
      const file = path.join(root, name);
      let type, digest = "";
      try {
        const stat = fs.lstatSync(file);
        if (stat.isSymbolicLink()) {
          type = "symlink";
          digest = sha256Hex(fs.readlinkSync(file, { encoding: "buffer" }));
        } else if (stat.isFile()) {
          type = process.platform !== "win32" && (stat.mode & 0o111) ? "executable" : "file";
          digest = sha256Hex(fs.readFileSync(file));
        } else throw new Error("unsupported file type");
      } catch (error) {
        if (error.code !== "ENOENT") throw error;
        // Only a Git-observed deletion is an intentional absence.
        if (!status.includes("D")) throw error;
        type = "deleted";
      }
      const index = Buffer.from(indexEntries.get(name) || "");
      return [Buffer.from(status), Buffer.from(name), Buffer.from(original), index, type, digest];
    });
    return { dirty, fingerprint: fingerprintRecords(records) };
  } catch {
    return { dirty, fingerprint: null };
  }
};

/**
 * Collect a provenance block for the current tree.
 *
 * @param {object} [options]
 * @param {string} [options.binaryPath]   Native executable to hash (relative or absolute).
 * @param {string[]} [options.fixturePaths] Input fixtures/artifacts to hash.
 * @param {string} [options.profile]      Build profile ("release", "dev").
 * @param {string[]} [options.attribution] Declared measurement limits, e.g. ["in-process", "no-device"].
 * @param {object} [options.workload]     Workload parameters (mode/trials/percentile...).
 * @param {string} [options.repoDir]      Git root to probe (defaults to repo root; test seam).
 */
const collectProvenance = (options = {}) => {
  const {
    binaryPath,
    fixturePaths = [],
    profile = null,
    attribution = [],
    workload = null,
    repoDir = repoRoot
  } = options;
  const { dirty, fingerprint: dirtyFingerprint } = collectDirtyFingerprint(repoDir);

  const binarySha = binaryPath ? hashFile(binaryPath) : null;
  const binary = binarySha ? { path: repoRelative(binaryPath, repoDir), sha256: binarySha } : null;
  const fixtures = fixturePaths
    .map((p) => {
      const sha256 = hashFile(p);
      return { name: repoRelative(p, repoDir), sha256 };
    })
    .filter(Boolean);

  return {
    schemaVersion: PROVENANCE_SCHEMA_VERSION,
    generatedAt: new Date().toISOString(),
    source: {
      git_head: runGit(["rev-parse", "HEAD"], repoDir),
      dirty,
      fingerprint_protocol: DIRTY_FINGERPRINT_PROTOCOL,
      dirty_fingerprint: dirtyFingerprint,
      branch: runGit(["branch", "--show-current"], repoDir)
    },
    build: {
      profile,
      toolchain: process.versions && process.versions.node ? `node ${process.versions.node}` : null,
      binary
    },
    runtime: {
      node: process.versions?.node || null,
      electron: process.versions?.electron || null,
      chrome: process.versions?.chrome || null,
      v8: process.versions?.v8 || null
    },
    host: {
      os: process.platform,
      arch: process.arch,
      cpu_class: os.cpus()[0]?.model || null
    },
    fixtures,
    workload: workload || null,
    attribution
  };
};

/**
 * Attach the provenance block to a report object (idempotent).
 * Keeps the legacy `generated_at` field untouched for back-compat.
 */
const attachReportProvenance = (report, options) => {
  if (!report.provenance) {
    report.provenance = collectProvenance(options);
  }
  return report;
};

/**
 * Compare two provenance blocks for comparison eligibility.
 * Pure: no I/O, no process probes.
 */
const compareProvenance = (left, right) => {
  const mismatches = [];
  const hasIdentity = (value) => typeof value === "string" && value.trim().length > 0;
  if (left.schemaVersion !== PROVENANCE_SCHEMA_VERSION || right.schemaVersion !== PROVENANCE_SCHEMA_VERSION) {
    return { comparable: false, mismatches: ["unsupported-provenance-schema: expected v2; recollect legacy status-only v1 reports"] };
  }
  if (left.schemaVersion !== right.schemaVersion) {
    mismatches.push(`schema-version ${left.schemaVersion} != ${right.schemaVersion}`);
  }
  if (!hasIdentity(left.source?.git_head) || !hasIdentity(right.source?.git_head)) {
    mismatches.push("missing-git-head");
  } else if (left.source.git_head !== right.source.git_head) {
    mismatches.push(`git-head ${left.source.git_head} != ${right.source.git_head}`);
  }
  if (left.source?.fingerprint_protocol !== DIRTY_FINGERPRINT_PROTOCOL || right.source?.fingerprint_protocol !== DIRTY_FINGERPRINT_PROTOCOL) mismatches.push("unsupported-dirty-fingerprint-protocol");
  if (hasIdentity(left.source?.dirty_fingerprint) && hasIdentity(right.source?.dirty_fingerprint)) {
    if (left.source.dirty_fingerprint !== right.source.dirty_fingerprint) {
      mismatches.push("dirty-tree-differs");
    }
  } else {
    mismatches.push("missing-dirty-fingerprint");
  }
  if (hasIdentity(left.build?.binary?.sha256) && hasIdentity(right.build?.binary?.sha256)) {
    if (left.build.binary.sha256 !== right.build.binary.sha256) {
      mismatches.push("binary-sha-differs");
    }
  } else {
    mismatches.push("binary-identity-missing");
  }
  if (![left.host?.os, left.host?.arch, right.host?.os, right.host?.arch].every(hasIdentity)) {
    mismatches.push("host-identity-missing");
  } else if (left.host.os !== right.host.os || left.host.arch !== right.host.arch) {
    mismatches.push(`host-identity ${left.host.os} ${left.host.arch} != ${right.host.os} ${right.host.arch}`);
  }
  for (const [label, l, r] of [
    ["cpu-class", left.host?.cpu_class, right.host?.cpu_class],
    ["build-profile", left.build?.profile, right.build?.profile],
    ["toolchain", left.build?.toolchain, right.build?.toolchain]
  ]) {
    if (!hasIdentity(l) || !hasIdentity(r)) mismatches.push(label + "-missing");
    else if (l !== r) mismatches.push(label + "-differs");
  }
  const fixtureSet = (fixtures) => {
    if (!Array.isArray(fixtures)) return null;
    const names = new Set();
    const entries = [];
    for (const fixture of fixtures) {
      const { name, sha256 } = fixture ?? {};
      if (!hasIdentity(name) || !hasIdentity(sha256) || names.has(name)) {
        return null;
      }
      names.add(name);
      entries.push([name, sha256]);
    }
    entries.sort((a, b) => Buffer.compare(Buffer.from(a[0]), Buffer.from(b[0])));
    return JSON.stringify(entries);
  };
  const leftFixtures = fixtureSet(left.fixtures);
  const rightFixtures = fixtureSet(right.fixtures);
  if (leftFixtures === null || rightFixtures === null) mismatches.push("fixture-identity-missing-or-duplicate");
  else if (leftFixtures !== rightFixtures) mismatches.push("fixture-sha-differs");
  return { comparable: mismatches.length === 0, mismatches };
};

module.exports = {
  PROVENANCE_SCHEMA_VERSION,
  DIRTY_FINGERPRINT_PROTOCOL,
  fingerprintRecords,
  collectProvenance,
  attachReportProvenance,
  compareProvenance,
  repoRelative,
  hashFile
};

// CLI seam for non-Node callers (e.g. PowerShell launch scripts) that need the
// exact same git identity fields without duplicating the algorithm.
if (require.main === module && process.argv.includes("--emit-git-fields")) {
  const prov = collectProvenance({ profile: "native-launch-meta" });
  process.stdout.write(
    JSON.stringify({
      git_head: prov.source.git_head,
      dirty: prov.source.dirty,
      dirty_fingerprint: prov.source.dirty_fingerprint,
      branch: prov.source.branch,
      schema_version: prov.schemaVersion
    })
  );
}
