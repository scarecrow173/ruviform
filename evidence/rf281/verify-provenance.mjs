#!/usr/bin/env node
// verify-provenance.mjs — OBS-06 evidence provenance recompute check (Issue #281).
//
// Recomputes the committed provenance contract against a git head so the
// relation between the Verification Subject and the Evidence Commit is
// machine-verifiable without trusting the PR body:
//
//   1. subject-ancestry  — manifest verificationSubject.commitSha is an
//      ancestor of the checked head (or equal to it).
//   2. subject-tree      — verificationSubject.treeSha equals the subject
//      commit's tree object.
//   3. scope-equivalence — `git diff --name-only <subject> <head>` must not
//      intersect verificationInputs. Empty diff => ExactHeadVerified;
//      non-input-only diff => EquivalentToVerifiedSubject; any input hit
//      => FAIL (verification inputs changed after verification).
//   4. artifact-digests  — every artifact-digests.json entry matches the
//      head blob SHA-1 and the SHA-256 of the head blob bytes.
//   5. strict-ingest     — manifest verificationResult.strictIngestInputs
//      entries match the head blob SHA-1 and SHA-256 of blob bytes.
//
// The evidence commit is identified externally: this script prints the
// commit that last touched the manifest (`git log -1 -- <manifest>`), which
// is the Evidence Commit for the current binding. A commit never embeds
// its own hash.
//
// Usage:
//   node evidence/rf281/verify-provenance.mjs [--head <sha>] \
//       [--manifest <repo-relative-or-absolute-path>] [--digests <path>]
//
// Exit codes: 0 all checks pass, 1 at least one check failed, 2 usage/IO.

import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { isAbsolute, join, resolve } from "node:path";
import { execFileSync } from "node:child_process";

const MANIFEST_DEFAULT = "evidence/rf281/final-head-validation/verification-manifest.json";
const SCHEMA_VERSION = 3;
const KIND = "obs06-final-head-verification";
const SHA_RE = /^[0-9a-f]{40}$/;

function parseArgs(argv) {
  const args = { head: "HEAD", manifest: MANIFEST_DEFAULT, digests: null };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === "--head" || a === "--manifest" || a === "--digests") {
      const value = argv[i + 1];
      if (value === undefined || value.startsWith("--")) {
        console.error(`usage: ${a} requires a value`);
        process.exit(2);
      }
      args[a.slice(2)] = value;
      i += 1;
    } else {
      console.error(`unknown argument: ${a}`);
      process.exit(2);
    }
  }
  return args;
}

function git(args, { buffer = false } = {}) {
  return execFileSync("git", args, {
    encoding: buffer ? "buffer" : "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
}

function gitOk(args) {
  try {
    execFileSync("git", args, { stdio: "ignore" });
    return true;
  } catch {
    return false;
  }
}

function sha256Hex(buf) {
  return createHash("sha256").update(buf).digest("hex");
}

// verificationInputs pattern semantics:
//   "dir/"            -> repo-relative prefix match
//   "path"            -> exact match
//   "a*b/c*d.json"    -> glob where * matches within one path segment ([^/]*)
function patternToRegex(pattern) {
  if (pattern.endsWith("/")) {
    const prefix = pattern.slice(0, -1);
    return (p) => p === prefix || p.startsWith(pattern);
  }
  if (!pattern.includes("*")) {
    return (p) => p === pattern;
  }
  const re = new RegExp(
    `^${pattern.split("*").map((s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("[^/]*")}$`,
  );
  return (p) => re.test(p);
}

function pathIsInput(path, patterns) {
  return patterns.some((pattern) => patternToRegex(pattern)(path));
}

const results = [];
function record(ok, check, detail) {
  results.push({ ok, check, detail });
  console.log(`${ok ? "PASS" : "FAIL"} ${check}: ${detail}`);
}
function info(check, detail) {
  console.log(`INFO ${check}: ${detail}`);
}

function readJson(path, label) {
  try {
    return JSON.parse(readFileSync(path, "utf8"));
  } catch (e) {
    console.error(`error: cannot read ${label} ${path}: ${e.message}`);
    process.exit(2);
  }
}

function blobSha1(head, path) {
  try {
    return git(["rev-parse", `${head}:${path}`]).trim();
  } catch {
    return null;
  }
}

function blobBytes(head, path) {
  try {
    return git(["show", `${head}:${path}`], { buffer: true });
  } catch {
    return null;
  }
}

function verifyDigestEntry(head, entry) {
  const { path, sha256, gitBlobSha1 } = entry;
  if (typeof path !== "string" || typeof sha256 !== "string" || typeof gitBlobSha1 !== "string") {
    return { ok: false, detail: `${path ?? "?"}: malformed digest entry` };
  }
  const actualBlob = blobSha1(head, path);
  if (actualBlob === null) return { ok: false, detail: `${path}: missing at ${head}` };
  if (actualBlob !== gitBlobSha1) {
    return { ok: false, detail: `${path}: git blob sha1 mismatch (recorded ${gitBlobSha1}, actual ${actualBlob})` };
  }
  const bytes = blobBytes(head, path);
  const actualSha = sha256Hex(bytes);
  if (actualSha !== sha256) {
    return { ok: false, detail: `${path}: sha256 mismatch (recorded ${sha256}, actual ${actualSha})` };
  }
  return { ok: true, detail: `${path}: sha256=${sha256.slice(0, 12)}… blob=${actualBlob.slice(0, 12)}…` };
}

function main() {
  const args = parseArgs(process.argv.slice(2));
  const head = git(["rev-parse", "--verify", `${args.head}^{commit}`]).trim();
  const manifestPath = isAbsolute(args.manifest) ? args.manifest : resolve(args.manifest);
  const manifest = readJson(manifestPath, "manifest");

  if (manifest.schemaVersion !== SCHEMA_VERSION || manifest.kind !== KIND) {
    console.error(
      `error: unsupported manifest (schemaVersion=${manifest.schemaVersion}, kind=${manifest.kind}); expected schemaVersion=${SCHEMA_VERSION} kind=${KIND}`,
    );
    process.exit(2);
  }

  const subject = manifest.verificationSubject;
  const subjectSha = subject?.commitSha;
  if (!SHA_RE.test(subjectSha ?? "")) {
    record(false, "subject-sha", `verificationSubject.commitSha is not a 40-hex SHA (${subjectSha})`);
  } else {
    record(true, "subject-sha", `verification subject ${subjectSha}`);
  }
  const subjectTree = subject?.treeSha;
  if (SHA_RE.test(subjectSha ?? "") && SHA_RE.test(subjectTree ?? "")) {
    const actualTree = git(["rev-parse", `${subjectSha}^{tree}`]).trim();
    record(
      actualTree === subjectTree,
      "subject-tree",
      `subject tree ${subjectTree} vs actual ${actualTree}`,
    );
  } else {
    record(false, "subject-tree", "subject treeSha missing or not 40-hex");
  }

  if (SHA_RE.test(subjectSha ?? "")) {
    const isAncestor = gitOk(["merge-base", "--is-ancestor", subjectSha, head]);
    record(
      isAncestor,
      "subject-ancestry",
      isAncestor
        ? `subject ${subjectSha} is ancestor of head ${head}`
        : `subject ${subjectSha} is NOT an ancestor of head ${head}`,
    );

    const changed = git(["diff", "--name-only", `${subjectSha}..${head}`])
      .split("\n")
      .filter((l) => l.length > 0);
    const inputs = Array.isArray(subject.verificationInputs) ? subject.verificationInputs : [];
    const violations = changed.filter((p) => pathIsInput(p, inputs));
    const exact = subjectSha === head;
    const classification = violations.length > 0
      ? "NOT-EQUIVALENT"
      : exact
        ? "ExactHeadVerified"
        : "EquivalentToVerifiedSubject";
    record(
      violations.length === 0,
      "scope-equivalence",
      `${classification}: ${changed.length} changed path(s) vs subject, ${violations.length} verification-input hit(s)`,
    );
    if (violations.length > 0) {
      for (const v of violations) console.log(`FAIL scope-equivalence: input touched ${v}`);
    }
    info("changed-paths", changed.length === 0 ? "(none)" : changed.join(", "));
  }

  const digestsRel = manifest.artifactDigests;
  if (typeof digestsRel !== "string") {
    record(false, "artifact-digests", "manifest.artifactDigests missing");
  } else {
    const digestsPath = args.digests
      ? (isAbsolute(args.digests) ? args.digests : resolve(args.digests))
      : resolve(digestsRel);
    const digests = readJson(digestsPath, "artifact digests");
    const artifacts = Array.isArray(digests.artifacts) ? digests.artifacts : [];
    let bad = 0;
    for (const entry of artifacts) {
      const r = verifyDigestEntry(head, entry);
      if (!r.ok) {
        bad += 1;
        record(false, "artifact-digests", r.detail);
      }
    }
    if (bad === 0) {
      record(true, "artifact-digests", `${artifacts.length} artifact(s) match head ${head.slice(0, 12)}…`);
    } else {
      record(false, "artifact-digests", `${bad}/${artifacts.length} artifact(s) failed`);
    }
  }

  const strictInputs = manifest.verificationResult?.strictIngestInputs;
  if (strictInputs && typeof strictInputs === "object") {
    let bad = 0;
    let count = 0;
    for (const [name, entry] of Object.entries(strictInputs)) {
      count += 1;
      const r = verifyDigestEntry(head, entry);
      if (!r.ok) {
        bad += 1;
        record(false, `strict-ingest:${name}`, r.detail);
      }
    }
    if (bad === 0) {
      record(true, "strict-ingest", `${count} input artifact(s) match recorded sha256/git blob sha1`);
    } else {
      record(false, "strict-ingest", `${bad}/${count} input artifact(s) failed`);
    }
  } else {
    record(false, "strict-ingest", "manifest.verificationResult.strictIngestInputs missing");
  }

  try {
    const evidenceCommit = git(["log", "-1", "--format=%H", "--", args.manifest]).trim();
    info(
      "evidence-commit",
      evidenceCommit
        ? `${evidenceCommit} (commit that last touched ${args.manifest})`
        : `unresolved (no commit touches ${args.manifest})`,
    );
  } catch {
    info("evidence-commit", "unresolved");
  }
  info("head", head);

  const failed = results.filter((r) => !r.ok);
  console.log(`summary: ${failed.length === 0 ? "PASS" : "FAIL"} (${results.length - failed.length}/${results.length} checks)`);
  process.exit(failed.length === 0 ? 0 : 1);
}

main();
