// verify-provenance.test.mjs — OBS-06 provenance verifier contract tests
// (Issue #281). Black-box tests: each case builds a real git repository
// fixture and runs ci/provenance/verify-provenance.mjs against it, so the
// checks cover git-object binding, merge-style subject relations and the
// fail-closed schema rules end to end. All tests are offline and
// deterministic.

import { test, before } from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { mkdtempInTestTmp } from "../../../tools/test-tmp.mjs";
import { execFileSync, spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { createHash } from "node:crypto";

const SCRIPT = fileURLToPath(new URL("../verify-provenance.mjs", import.meta.url));
const MANIFEST_REL = "evidence/rf281/final-head-validation/verification-manifest.json";
const DIGESTS_REL = "evidence/rf281/final-head-validation/artifact-digests.json";
const CONSUMERS = ["audiolens", "synvelis"];
const INGEST_RE = "evidence/inputs";

// Mirrors REQUIRED_INPUT_PATTERNS in verify-provenance.mjs plus the
// fixture's ingest-input directory.
const CONTRACT_DOC = "docs/designs/issue-281-obs-consumer-oracle-lanes.md";
const INPUT_PATTERNS = [
  "Cargo.toml",
  "Cargo.lock",
  "crates/",
  "ui/",
  "tools/",
  "drivers/",
  "docker/",
  "poc/",
  "ffi-poc/",
  "vendor/",
  "mise.toml",
  "mise.ci.toml",
  "mise.lock",
  "mise.ci.lock",
  "apm.yml",
  "apm.lock.yaml",
  ".github/",
  "ci/",
  ".pre-commit-config.yaml",
  ".gitattributes",
  ".gitignore",
  CONTRACT_DOC,
  "evidence/rf281/verify-provenance.mjs",
  `${INGEST_RE}/`,
];

const GIT_ENV = {
  ...process.env,
  GIT_AUTHOR_NAME: "fixture",
  GIT_AUTHOR_EMAIL: "fixture@example.com",
  GIT_COMMITTER_NAME: "fixture",
  GIT_COMMITTER_EMAIL: "fixture@example.com",
};

function git(dir, args, { buffer = false } = {}) {
  const out = execFileSync("git", args, {
    cwd: dir,
    encoding: buffer ? "buffer" : "utf8",
    env: GIT_ENV,
    maxBuffer: 64 * 1024 * 1024,
  });
  return buffer ? out : out.trim();
}

function writeFixtureFile(dir, rel, content) {
  const p = join(dir, rel);
  mkdirSync(dirname(p), { recursive: true });
  writeFileSync(p, content);
}

function sha256Hex(buf) {
  return createHash("sha256").update(buf).digest("hex");
}

// Blob bytes + ids for a path, resolved through a revision ("HEAD", a sha,
// or ":path" for the index).
function objectDigest(dir, revPath) {
  const blobSha = git(dir, ["rev-parse", revPath]);
  const bytes = git(dir, ["cat-file", "blob", blobSha], { buffer: true });
  return { sha256: sha256Hex(bytes), gitBlobSha1: blobSha, bytes: bytes.length };
}

function digestEntry(dir, revPath, path) {
  const d = objectDigest(dir, revPath);
  return { path, sha256: d.sha256, gitBlobSha1: d.gitBlobSha1, bytes: d.bytes };
}

const LOG_NAMES = [
  "setup.log",
  "fmt-check.log",
  "test-ci-consumer-verify.log",
  "strict-ingest.log",
  "strict-aggregate-compare.log",
  "prek.log",
];

// Subject-tree file set: everything scope-equivalence may treat as input.
const SUBJECT_FILES = {
  "Cargo.toml": "[workspace]\n",
  "Cargo.lock": "# lock\n",
  "crates/demo/src/lib.rs": "pub fn answer() -> u32 { 42 }\n",
  "ui/app.ts": "export const ui = 1;\n",
  "tools/tool.mjs": "console.log('tool');\n",
  "drivers/driver.rs": "// driver\n",
  "docker/Dockerfile": "FROM scratch\n",
  "poc/poc.rs": "// poc\n",
  "ffi-poc/ffi.c": "// ffi\n",
  "vendor/vendor.txt": "vendored\n",
  "mise.toml": "[tools]\nnode = \"26.12.1\"\n",
  "mise.ci.toml": "[tools]\n",
  "mise.lock": "{}\n",
  "mise.ci.lock": "{}\n",
  "apm.yml": "name: fixture\n",
  "apm.lock.yaml": "lock: 1\n",
  ".github/workflows/ci.yml": "name: ci\n",
  "ci/tool.mjs": "console.log('ci');\n",
  ".pre-commit-config.yaml": "repos: []\n",
  ".gitattributes": "* text=auto\n",
  ".gitignore": "target/\n",
  "evidence/rf281/verify-provenance.mjs": "// fixture verifier\n",
  [`${INGEST_RE}/consumer-evidence-audiolens.json`]:
    '{"kind":"consumer-evidence","consumer":"audiolens","cases":[]}\n',
  [`${INGEST_RE}/consumer-evidence-synvelis.json`]:
    '{"kind":"consumer-evidence","consumer":"synvelis","cases":[]}\n',
  [CONTRACT_DOC]: "# issue-281 obs consumer oracle lanes contract\n",
};

// Artifact paths the digests file covers: the required set (manifest,
// command logs, strict-ingest inputs) plus extras mirroring the real
// manifest. artifact-digests.json itself is intentionally absent — a
// digest file cannot embed its own digest (self-reference boundary).
const ARTIFACT_PATHS = [
  MANIFEST_REL,
  "evidence/rf281/final-head-validation/run-id.txt",
  ...LOG_NAMES.map((l) => `evidence/rf281/final-head-validation/${l}`),
  `${INGEST_RE}/consumer-evidence-audiolens.json`,
  `${INGEST_RE}/consumer-evidence-synvelis.json`,
  "evidence/rf281/verify-provenance.mjs",
  CONTRACT_DOC,
];

let TEMPLATE = null;
const SHAS = {};
let DEFAULT_BRANCH = "master";

function buildManifest(subjectSha, subjectTree, ingestDigests) {
  const inputArtifacts = CONSUMERS.map((c) => ({
    path: `${INGEST_RE}/consumer-evidence-${c}.json`,
    sha256: ingestDigests[c].sha256,
    gitBlobSha1: ingestDigests[c].gitBlobSha1,
  }));
  return {
    schemaVersion: 3,
    kind: "obs06-final-head-verification",
    provenanceContract: `${CONTRACT_DOC} (fixture contract)`,
    verificationSubject: {
      repository: "fixture/ruviform",
      commitSha: subjectSha,
      treeSha: subjectTree,
      verificationInputs: INPUT_PATTERNS,
    },
    verificationResult: {
      commands: [
        { name: "setup", command: "mise run setup", exitCode: 0, log: "setup.log" },
        { name: "fmt-check", command: "mise run fmt-check", exitCode: 0, log: "fmt-check.log" },
        {
          name: "test-ci-consumer-verify",
          command: "mise run test-ci-consumer-verify",
          exitCode: 0,
          log: "test-ci-consumer-verify.log",
        },
        {
          name: "strict-ingest",
          command: "node ci/consumer-verify/evidence.mjs aggregate --audiolens AL --synvelis SV",
          exitCode: 0,
          log: "strict-ingest.log",
          inputArtifacts,
        },
        {
          name: "strict-aggregate-compare",
          command: "node compare.mjs",
          exitCode: 0,
          log: "strict-aggregate-compare.log",
        },
        { name: "prek", command: "prek run --all-files", exitCode: 0, log: "prek.log" },
      ],
      strictIngestInputs: Object.fromEntries(
        CONSUMERS.map((c) => [`${c}`, {
          path: `${INGEST_RE}/consumer-evidence-${c}.json`,
          sha256: ingestDigests[c].sha256,
          gitBlobSha1: ingestDigests[c].gitBlobSha1,
        }]),
      ),
    },
    artifactDigests: DIGESTS_REL,
    verificationEquivalence: { recordedClassification: "EquivalentToVerifiedSubject" },
  };
}

before(() => {
  TEMPLATE = mkdtempInTestTmp("rf281-template-");
  git(TEMPLATE, ["init", "-q"]);
  git(TEMPLATE, ["config", "core.autocrlf", "false"]);
  git(TEMPLATE, ["config", "core.eol", "lf"]);

  // R: root commit — the common ancestor the squash-style head shares with
  // the subject without containing it.
  writeFixtureFile(TEMPLATE, "README.md", "# fixture repo\n");
  git(TEMPLATE, ["add", "-A"]);
  git(TEMPLATE, ["commit", "-qm", "root"]);
  SHAS.R = git(TEMPLATE, ["rev-parse", "HEAD"]);
  DEFAULT_BRANCH = git(TEMPLATE, ["branch", "--show-current"]);

  // S: verification subject carrying every declared input.
  for (const [rel, content] of Object.entries(SUBJECT_FILES)) {
    writeFixtureFile(TEMPLATE, rel, content);
  }
  git(TEMPLATE, ["add", "-A"]);
  git(TEMPLATE, ["commit", "-qm", "subject"]);
  SHAS.S = git(TEMPLATE, ["rev-parse", "HEAD"]);
  SHAS.S_TREE = git(TEMPLATE, ["rev-parse", "HEAD^{tree}"]);

  // Strict-ingest digests are computed over the subject blobs (the ingest
  // files are unchanged by the evidence commit).
  const ingestDigests = {};
  for (const c of CONSUMERS) {
    ingestDigests[c] = digestEntry(TEMPLATE, `HEAD:${INGEST_RE}/consumer-evidence-${c}.json`, `${INGEST_RE}/consumer-evidence-${c}.json`);
  }

  // E: evidence commit — manifest + validation outputs.
  const manifest = buildManifest(SHAS.S, SHAS.S_TREE, ingestDigests);
  writeFixtureFile(TEMPLATE, MANIFEST_REL, `${JSON.stringify(manifest, null, 2)}\n`);
  writeFixtureFile(TEMPLATE, "evidence/rf281/final-head-validation/run-id.txt", "rf281-fixture-run\n");
  for (const log of LOG_NAMES) {
    writeFixtureFile(TEMPLATE, `evidence/rf281/final-head-validation/${log}`, "ok\n");
  }
  git(TEMPLATE, ["add", "-A"]);
  const artifacts = ARTIFACT_PATHS.map((p) => digestEntry(TEMPLATE, `:${p}`, p));
  const digests = {
    schemaVersion: 3,
    kind: "obs06-validation-artifact-digests",
    digestAlgorithm: "sha256",
    gitBlobAlgorithm: "git blob sha1",
    verificationSubject: { commitSha: SHAS.S, treeSha: SHAS.S_TREE },
    artifacts,
  };
  writeFixtureFile(TEMPLATE, DIGESTS_REL, `${JSON.stringify(digests, null, 2)}\n`);
  git(TEMPLATE, ["add", "-A"]);
  git(TEMPLATE, ["commit", "-qm", "evidence"]);
  SHAS.E = git(TEMPLATE, ["rev-parse", "HEAD"]);
  SHAS.E_TREE = git(TEMPLATE, ["rev-parse", "HEAD^{tree}"]);

  // E2: non-input-only descendant (a documentation file that is neither an
  // input nor a digest-listed artifact).
  writeFixtureFile(TEMPLATE, "docs/release-notes.md", "# notes\n");
  git(TEMPLATE, ["add", "-A"]);
  git(TEMPLATE, ["commit", "-qm", "docs-only change"]);
  SHAS.E2 = git(TEMPLATE, ["rev-parse", "HEAD"]);

  // Side line: B is a child of R carrying a non-input change; Q replays the
  // evidence tree onto it — the squash/rebase/cherry-pick class where the
  // subject is not an ancestor but the tree content is identical.
  git(TEMPLATE, ["checkout", "-qb", "side", SHAS.R]);
  writeFixtureFile(TEMPLATE, "docs/side-note.md", "side line\n");
  git(TEMPLATE, ["add", "-A"]);
  git(TEMPLATE, ["commit", "-qm", "side base"]);
  SHAS.B = git(TEMPLATE, ["rev-parse", "HEAD"]);
  SHAS.Q = git(TEMPLATE, ["commit-tree", SHAS.E_TREE, "-p", SHAS.B, "-m", "squashed evidence"]);
  git(TEMPLATE, ["branch", "squash-q", SHAS.Q]);
  // T: same tree as E but an unrelated root — no merge base with S.
  SHAS.T = git(TEMPLATE, ["commit-tree", SHAS.E_TREE, "-m", "unrelated root"]);
  git(TEMPLATE, ["branch", "unrelated-t", SHAS.T]);
  git(TEMPLATE, ["checkout", "-q", DEFAULT_BRANCH]);
});

function freshClone(t) {
  const dir = mkdtempInTestTmp("rf281-clone-");
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  execFileSync("git", ["clone", "--quiet", TEMPLATE.replace(/\\/g, "/"), dir], {
    env: GIT_ENV,
  });
  git(dir, ["config", "core.autocrlf", "false"]);
  return dir;
}

function runVerifier(repoDir, args) {
  const r = spawnSync(process.execPath, [SCRIPT, ...args], {
    cwd: repoDir,
    encoding: "utf8",
  });
  return { code: r.status ?? -1, out: `${r.stdout ?? ""}${r.stderr ?? ""}` };
}

function commitWorktree(repoDir, message) {
  git(repoDir, ["add", "-A"]);
  git(repoDir, ["commit", "-qm", message]);
  return git(repoDir, ["rev-parse", "HEAD"]);
}

function readManifest(repoDir) {
  return JSON.parse(readFileSync(join(repoDir, MANIFEST_REL), "utf8"));
}

function readDigests(repoDir) {
  return JSON.parse(readFileSync(join(repoDir, DIGESTS_REL), "utf8"));
}

function rewriteJson(repoDir, rel, value) {
  writeFixtureFile(repoDir, rel, `${JSON.stringify(value, null, 2)}\n`);
}

// ---------------------------------------------------------------------------
// positive controls
// ---------------------------------------------------------------------------

test("repository-bound verification passes at the evidence head", (t) => {
  const repo = freshClone(t);
  const r = runVerifier(repo, ["--head", SHAS.E]);
  assert.equal(r.code, 0, r.out);
  assert.match(r.out, /PASS manifest-schema/);
  assert.match(r.out, /PASS subject-relation: subject .* is ancestor of head/);
  assert.match(r.out, /PASS recorded-classification/);
  assert.match(r.out, /PASS artifact-coverage/);
  assert.match(r.out, /EquivalentToVerifiedSubject/);
  assert.match(r.out, /PASS artifact-digests: \d+ artifact\(s\) match head/);
  assert.match(r.out, /PASS strict-ingest: 2 consumer input artifact\(s\)/);
  assert.match(r.out, /summary: PASS/);
});

test("non-input-only descendant remains equivalent", (t) => {
  const repo = freshClone(t);
  const r = runVerifier(repo, ["--head", SHAS.E2]);
  assert.equal(r.code, 0, r.out);
  assert.match(r.out, /EquivalentToVerifiedSubject/);
});

test("removing the retired ffi-poc is not equivalent to a historical subject containing it", (t) => {
  const repo = freshClone(t);
  git(repo, ["rm", "--", "ffi-poc/ffi.c"]);
  const head = commitWorktree(repo, "retire experimental source");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /ffi-poc\/ffi\.c/);
  assert.match(r.out, /NOT-EQUIVALENT/);
});

test("squash-style non-ancestor head with identical inputs is equivalent", (t) => {
  const repo = freshClone(t);
  const r = runVerifier(repo, ["--head", SHAS.Q]);
  assert.equal(r.code, 0, r.out);
  assert.match(r.out, /non-ancestor/);
  assert.match(r.out, /EquivalentToVerifiedSubject/);
  assert.match(r.out, /summary: PASS/);
});

test("external manifest mode is labelled diagnostic and supports exact-head", (t) => {
  const repo = freshClone(t);
  const manifest = readManifest(repo);
  const digests = readDigests(repo);
  const eTree = git(repo, ["rev-parse", `${SHAS.E}^{tree}`]);
  manifest.verificationSubject.commitSha = SHAS.E;
  manifest.verificationSubject.treeSha = eTree;
  manifest.verificationEquivalence.recordedClassification = "ExactHeadVerified";
  digests.verificationSubject = { commitSha: SHAS.E, treeSha: eTree };
  const dir = mkdtempInTestTmp("rf281-external-");
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const mPath = join(dir, "manifest.json");
  const dPath = join(dir, "digests.json");
  writeFileSync(mPath, `${JSON.stringify(manifest, null, 2)}\n`);
  writeFileSync(dPath, `${JSON.stringify(digests, null, 2)}\n`);
  const r = runVerifier(repo, [
    "--external",
    "--manifest", mPath,
    "--digests", dPath,
    "--head", SHAS.E,
  ]);
  assert.equal(r.code, 0, r.out);
  assert.match(r.out, /external manifest \(diagnostic/);
  assert.match(r.out, /ExactHeadVerified/);
  assert.match(r.out, /summary: PASS/);
});

test("dirty worktree manifest does not affect repository-bound verification", (t) => {
  const repo = freshClone(t);
  const manifest = readManifest(repo);
  manifest.verificationSubject.commitSha = "0".repeat(40);
  rewriteJson(repo, MANIFEST_REL, manifest);
  // No commit: the working-tree manifest is corrupted but the git object at
  // --head is untouched.
  const r = runVerifier(repo, ["--head", SHAS.E]);
  assert.equal(r.code, 0, r.out);
  assert.match(r.out, /PASS subject-sha: verification subject/);
});

// ---------------------------------------------------------------------------
// negative controls — manifest schema (directive A)
// ---------------------------------------------------------------------------

test("missing verificationInputs is rejected, not defaulted", (t) => {
  const repo = freshClone(t);
  const manifest = readManifest(repo);
  delete manifest.verificationSubject.verificationInputs;
  rewriteJson(repo, MANIFEST_REL, manifest);
  const head = commitWorktree(repo, "drop verificationInputs");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /FAIL manifest-schema: .*verificationInputs must be a non-empty array/);
  assert.match(r.out, /FAIL scope-equivalence: verificationInputs missing or empty/);
});

test("empty verificationInputs is rejected", (t) => {
  const repo = freshClone(t);
  const manifest = readManifest(repo);
  manifest.verificationSubject.verificationInputs = [];
  rewriteJson(repo, MANIFEST_REL, manifest);
  const head = commitWorktree(repo, "empty verificationInputs");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /FAIL manifest-schema/);
});

test("verificationInputs missing required coverage is rejected", (t) => {
  const repo = freshClone(t);
  const manifest = readManifest(repo);
  manifest.verificationSubject.verificationInputs = INPUT_PATTERNS.filter((p) => p !== "crates/");
  rewriteJson(repo, MANIFEST_REL, manifest);
  const head = commitWorktree(repo, "drop crates/ input");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /does not cover required input "crates\/"/);
});

test("duplicate and contradictory input patterns are rejected", (t) => {
  const repo = freshClone(t);
  const manifest = readManifest(repo);
  manifest.verificationSubject.verificationInputs = [...INPUT_PATTERNS, "crates/"];
  rewriteJson(repo, MANIFEST_REL, manifest);
  let head = commitWorktree(repo, "duplicate pattern");
  let r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /duplicate patterns/);

  const manifest2 = readManifest(repo);
  manifest2.verificationSubject.verificationInputs = [...INPUT_PATTERNS, "Cargo.toml/"];
  rewriteJson(repo, MANIFEST_REL, manifest2);
  head = commitWorktree(repo, "contradictory pattern");
  r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /contradictory/);
});

test("invalid input pattern syntax is rejected", (t) => {
  const repo = freshClone(t);
  const manifest = readManifest(repo);
  manifest.verificationSubject.verificationInputs = [...INPUT_PATTERNS, "../escape"];
  rewriteJson(repo, MANIFEST_REL, manifest);
  const head = commitWorktree(repo, "invalid pattern");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /not a valid path\/pattern/);
});

test("missing subject treeSha is rejected", (t) => {
  const repo = freshClone(t);
  const manifest = readManifest(repo);
  delete manifest.verificationSubject.treeSha;
  rewriteJson(repo, MANIFEST_REL, manifest);
  const head = commitWorktree(repo, "drop treeSha");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /FAIL manifest-schema: .*treeSha must be a string/);
  assert.match(r.out, /FAIL subject-tree/);
});

test("subject commitSha that does not resolve is rejected", (t) => {
  const repo = freshClone(t);
  const manifest = readManifest(repo);
  manifest.verificationSubject.commitSha = "0".repeat(40);
  rewriteJson(repo, MANIFEST_REL, manifest);
  const head = commitWorktree(repo, "bogus subject sha");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /FAIL subject-sha: .*not present in repository/);
  assert.match(r.out, /FAIL subject-relation: cannot determine/);
});

// ---------------------------------------------------------------------------
// negative controls — artifact set completeness (directive B)
// ---------------------------------------------------------------------------

test("empty artifact list is rejected", (t) => {
  const repo = freshClone(t);
  const digests = readDigests(repo);
  digests.artifacts = [];
  rewriteJson(repo, DIGESTS_REL, digests);
  const head = commitWorktree(repo, "empty artifacts");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /FAIL artifact-digests-schema: .*artifacts must be a non-empty array/);
  assert.match(r.out, /FAIL artifact-coverage/);
});

test("missing required artifact (command log) is rejected", (t) => {
  const repo = freshClone(t);
  const digests = readDigests(repo);
  digests.artifacts = digests.artifacts.filter(
    (e) => e.path !== "evidence/rf281/final-head-validation/setup.log",
  );
  rewriteJson(repo, DIGESTS_REL, digests);
  const head = commitWorktree(repo, "drop setup.log digest");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /FAIL artifact-coverage: .*setup\.log/);
});

test("contract document digest entry deletion is rejected", (t) => {
  const repo = freshClone(t);
  const digests = readDigests(repo);
  digests.artifacts = digests.artifacts.filter((e) => e.path !== CONTRACT_DOC);
  rewriteJson(repo, DIGESTS_REL, digests);
  const head = commitWorktree(repo, "drop contract doc digest");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(
    r.out,
    /FAIL artifact-coverage: .*docs\/designs\/issue-281-obs-consumer-oracle-lanes\.md/,
  );
});

test("verifier digest entry deletion is rejected", (t) => {
  const repo = freshClone(t);
  const digests = readDigests(repo);
  digests.artifacts = digests.artifacts.filter(
    (e) => e.path !== "evidence/rf281/verify-provenance.mjs",
  );
  rewriteJson(repo, DIGESTS_REL, digests);
  const head = commitWorktree(repo, "drop verifier digest");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /FAIL artifact-coverage: .*verify-provenance\.mjs/);
});

test("artifact content tampering is detected", (t) => {
  const repo = freshClone(t);
  writeFixtureFile(repo, "evidence/rf281/final-head-validation/setup.log", "tampered\n");
  const head = commitWorktree(repo, "tamper log");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /FAIL artifact-digests: .*setup\.log: sha256 mismatch/);
});

// ---------------------------------------------------------------------------
// negative controls — strict-ingest inputs (directive C)
// ---------------------------------------------------------------------------

test("empty strictIngestInputs is rejected", (t) => {
  const repo = freshClone(t);
  const manifest = readManifest(repo);
  manifest.verificationResult.strictIngestInputs = {};
  rewriteJson(repo, MANIFEST_REL, manifest);
  const head = commitWorktree(repo, "empty strictIngestInputs");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /missing required consumer "audiolens"/);
  assert.match(r.out, /missing required consumer "synvelis"/);
});

test("missing synvelis consumer input is rejected", (t) => {
  const repo = freshClone(t);
  const manifest = readManifest(repo);
  delete manifest.verificationResult.strictIngestInputs.synvelis;
  rewriteJson(repo, MANIFEST_REL, manifest);
  const head = commitWorktree(repo, "drop synvelis ingest");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /missing required consumer "synvelis"/);
});

test("swapped consumer identity is rejected", (t) => {
  const repo = freshClone(t);
  const manifest = readManifest(repo);
  const ingest = manifest.verificationResult.strictIngestInputs;
  const al = ingest.audiolens;
  ingest.audiolens = { ...ingest.synvelis };
  ingest.synvelis = al;
  rewriteJson(repo, MANIFEST_REL, manifest);
  const head = commitWorktree(repo, "swap consumer paths");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /identity mismatch/);
});

test("ingest input artifact tampering is detected", (t) => {
  const repo = freshClone(t);
  writeFixtureFile(
    repo,
    `${INGEST_RE}/consumer-evidence-audiolens.json`,
    '{"kind":"consumer-evidence","consumer":"audiolens","cases":["forged"]}\n',
  );
  const head = commitWorktree(repo, "forge audiolens evidence");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /FAIL strict-ingest:audiolens: .*sha256 mismatch/);
  assert.match(r.out, /NOT-EQUIVALENT/);
});

// ---------------------------------------------------------------------------
// negative controls — git object binding, scope, merge classes (B/D/E/F)
// ---------------------------------------------------------------------------

test("input change between subject and head is not equivalent", (t) => {
  const repo = freshClone(t);
  writeFixtureFile(repo, "crates/demo/src/lib.rs", "pub fn answer() -> u32 { 43 }\n");
  const head = commitWorktree(repo, "change input");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /NOT-EQUIVALENT/);
  assert.match(r.out, /input touched crates\/demo\/src\/lib\.rs/);
});

test("non-ancestor head with input drift is not equivalent", (t) => {
  const repo = freshClone(t);
  git(repo, ["checkout", "-q", "--detach", SHAS.Q]);
  writeFixtureFile(repo, "crates/demo/src/lib.rs", "pub fn answer() -> u32 { 44 }\n");
  const head = commitWorktree(repo, "drift on squashed line");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /NOT-EQUIVALENT/);
});

test("unrelated head without merge base is rejected", (t) => {
  const repo = freshClone(t);
  const r = runVerifier(repo, ["--head", SHAS.T]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /FAIL subject-relation: .*no common ancestor/);
  assert.match(r.out, /FAIL scope-equivalence/);
});

test("head without the manifest at its git objects is rejected", (t) => {
  const repo = freshClone(t);
  const r = runVerifier(repo, ["--head", SHAS.S]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /FAIL manifest: .*missing at head/);
});

test("manifest tampered in a later commit is detected via git objects", (t) => {
  const repo = freshClone(t);
  const manifest = readManifest(repo);
  manifest.verificationSubject.verificationInputs = INPUT_PATTERNS.filter((p) => p !== "ci/");
  rewriteJson(repo, MANIFEST_REL, manifest);
  const head = commitWorktree(repo, "shrink ci/ input");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /does not cover required input "ci\/"/);
});

test("strict-ingest command record inconsistency is rejected", (t) => {
  const repo = freshClone(t);
  const manifest = readManifest(repo);
  const cmd = manifest.verificationResult.commands.find((c) => c.name === "strict-ingest");
  cmd.inputArtifacts = cmd.inputArtifacts.filter((e) => !e.path.includes("synvelis"));
  rewriteJson(repo, MANIFEST_REL, manifest);
  const head = commitWorktree(repo, "drop synvelis from command record");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /FAIL strict-ingest-consistency: .*synvelis/);
});

test("non-zero command exit code is rejected", (t) => {
  const repo = freshClone(t);
  const manifest = readManifest(repo);
  manifest.verificationResult.commands.find((c) => c.name === "prek").exitCode = 1;
  rewriteJson(repo, MANIFEST_REL, manifest);
  const head = commitWorktree(repo, "record failed command");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /exitCode must be 0/);
});

// ---------------------------------------------------------------------------
// negative controls — fixed required lanes/artifacts, strict-ingest record
// integrity, recordedClassification, contract-doc scope
// ---------------------------------------------------------------------------

test("deleted command record is rejected and its log stays required", (t) => {
  const repo = freshClone(t);
  const manifest = readManifest(repo);
  manifest.verificationResult.commands = manifest.verificationResult.commands.filter(
    (c) => c.name !== "prek",
  );
  rewriteJson(repo, MANIFEST_REL, manifest);
  const digests = readDigests(repo);
  digests.artifacts = digests.artifacts.filter(
    (e) => e.path !== "evidence/rf281/final-head-validation/prek.log",
  );
  rewriteJson(repo, DIGESTS_REL, digests);
  const head = commitWorktree(repo, "drop prek lane and log digest");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /FAIL manifest-schema: .*missing required lane "prek"/);
  assert.match(r.out, /FAIL artifact-coverage: .*prek\.log/);
});

test("unexpected command lane is rejected", (t) => {
  const repo = freshClone(t);
  const manifest = readManifest(repo);
  manifest.verificationResult.commands.push({
    name: "extra-lane",
    command: "true",
    exitCode: 0,
    log: "extra-lane.log",
  });
  rewriteJson(repo, MANIFEST_REL, manifest);
  const head = commitWorktree(repo, "add unexpected lane");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /FAIL manifest-schema: .*unexpected lane "extra-lane"/);
});

test("lane pointing at a different log artifact is rejected", (t) => {
  const repo = freshClone(t);
  const manifest = readManifest(repo);
  manifest.verificationResult.commands.find((c) => c.name === "setup").log = "fmt-check.log";
  rewriteJson(repo, MANIFEST_REL, manifest);
  const head = commitWorktree(repo, "repoint setup log");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /commands lane "setup" log must be "setup\.log"/);
});

test("duplicate strict-ingest inputArtifacts path is rejected", (t) => {
  const repo = freshClone(t);
  const manifest = readManifest(repo);
  const cmd = manifest.verificationResult.commands.find((c) => c.name === "strict-ingest");
  cmd.inputArtifacts.push({ ...cmd.inputArtifacts[0] });
  rewriteJson(repo, MANIFEST_REL, manifest);
  const head = commitWorktree(repo, "duplicate ingest input");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /FAIL strict-ingest-consistency: .*duplicate path/);
});

test("strict-ingest inputArtifacts entry without strictIngestInputs is rejected", (t) => {
  const repo = freshClone(t);
  const manifest = readManifest(repo);
  const cmd = manifest.verificationResult.commands.find((c) => c.name === "strict-ingest");
  cmd.inputArtifacts.push({
    path: `${INGEST_RE}/untracked-input.json`,
    sha256: "0".repeat(64),
    gitBlobSha1: "0".repeat(40),
  });
  rewriteJson(repo, MANIFEST_REL, manifest);
  const head = commitWorktree(repo, "add untracked ingest input");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /FAIL strict-ingest-consistency: .*no strictIngestInputs entry/);
});

test("recordedClassification stronger than recomputed is rejected", (t) => {
  const repo = freshClone(t);
  const manifest = readManifest(repo);
  manifest.verificationEquivalence.recordedClassification = "ExactHeadVerified";
  rewriteJson(repo, MANIFEST_REL, manifest);
  const head = commitWorktree(repo, "falsely record exact-head");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /FAIL recorded-classification: .*!= recomputed "EquivalentToVerifiedSubject"/);
  assert.match(r.out, /PASS scope-equivalence: EquivalentToVerifiedSubject/);
});

test("contract document missing from verificationInputs is rejected", (t) => {
  const repo = freshClone(t);
  const manifest = readManifest(repo);
  manifest.verificationSubject.verificationInputs = INPUT_PATTERNS.filter(
    (p) => p !== CONTRACT_DOC,
  );
  rewriteJson(repo, MANIFEST_REL, manifest);
  const head = commitWorktree(repo, "drop contract doc input");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(
    r.out,
    /does not cover required input "docs\/designs\/issue-281-obs-consumer-oracle-lanes\.md"/,
  );
});

test("provenanceContract not referencing the contract doc is rejected", (t) => {
  const repo = freshClone(t);
  const manifest = readManifest(repo);
  manifest.provenanceContract = "docs/designs/unrelated.md";
  rewriteJson(repo, MANIFEST_REL, manifest);
  const head = commitWorktree(repo, "repoint contract doc");
  const r = runVerifier(repo, ["--head", head]);
  assert.equal(r.code, 1, r.out);
  assert.match(r.out, /provenanceContract must reference the contract document/);
});
