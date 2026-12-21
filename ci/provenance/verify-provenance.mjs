#!/usr/bin/env node
// verify-provenance.mjs — OBS-06 evidence provenance recompute check (Issue #281).
//
// Recomputes the committed provenance contract against a git head so the
// relation between the Verification Subject and the Evidence Commit is
// machine-verifiable without trusting the PR body. The verifier is
// fail-closed: a malformed manifest, a missing artifact, an incomplete
// input set, or an unverifiable git object can never produce a PASS.
//
// Modes:
//   repository-bound (default): --manifest must be a repo-relative path.
//     The manifest and the artifact-digests file are read from the git
//     objects of --head, never from the working tree, so the result
//     attests the evidence committed at --head.
//   external (--external): --manifest/--digests are filesystem paths. The
//     run is a diagnostic cross-check of the manifest's claims against
//     --head blobs and is labelled as such; it is not repository-bound
//     evidence for --head.
//
// Checks (each recorded PASS/FAIL; exit 0 only when every check passes):
//   manifest-schema    — required fields, types, SHA/path/pattern syntax,
//                        non-empty verificationInputs, no duplicate or
//                        contradictory patterns, required input coverage
//                        (including the contract document), the fixed
//                        command-lane set, provenanceContract reference,
//                        strict-ingest consumer set, command records, and
//                        a well-formed verificationEquivalence class.
//   subject-sha        — verificationSubject.commitSha is 40-hex and the
//                        commit object exists in the repository.
//   subject-tree       — verificationSubject.treeSha equals subject^{tree}.
//   subject-relation   — exact-head / ancestor-of-head / non-ancestor
//                        (squash, rebase, cherry-pick, same-tree-different-
//                        commit classes). Unrelated histories fail.
//   scope-equivalence  — `git diff --name-only <subject> <head>` must not
//                        intersect verificationInputs. Empty diff =>
//                        ExactHeadVerified (subject == head) or
//                        EquivalentToVerifiedSubject; any input hit =>
//                        NOT-EQUIVALENT.
//   recorded-classification — verificationEquivalence.recordedClassification
//                        must equal the classification recomputed above; a
//                        manifest cannot claim a stronger class than the
//                        recompute supports.
//   artifact-digests   — artifact-digests.json schema, the required
//                        artifact set (the fixed contract surfaces, the
//                        manifest, the fixed command-lane logs,
//                        strict-ingest inputs — derived from
//                        REQUIRED_COMMANDS/REQUIRED_CONTRACT_ARTIFACTS,
//                        never from the manifest's own command records,
//                        so deleting a record cannot shrink the set),
//                        and every entry's sha256 + git blob sha1
//                        recomputed from head blobs.
//   strict-ingest      — verificationResult.strictIngestInputs must name
//                        exactly the OBS-06 consumers (audiolens,
//                        synvelis); each entry's digests are recomputed
//                        from head blobs and cross-checked against the
//                        strict-ingest command record, which must not
//                        contain duplicate or contradictory input paths.
//
// Usage:
//   node ci/provenance/verify-provenance.mjs [--head <sha>] [--repo <path>]
//       [--manifest <repo-path>] [--digests <repo-path>]
//   node ci/provenance/verify-provenance.mjs --external --manifest <file>
//       [--digests <file>] [--head <sha>]
//
// Exit codes: 0 all checks pass, 1 at least one check failed, 2 usage/IO.

import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { resolve, posix } from "node:path";
import { execFileSync, spawn } from "node:child_process";

// v3 paths below are immutable identifiers in the Git tree at --head, not
// checkout inputs. A revision without an attestation must fail, not fall back.
const MANIFEST_DEFAULT = "evidence/rf281/final-head-validation/verification-manifest.json";
const SCHEMA_VERSION = 3;
const KIND = "obs06-final-head-verification";
const DIGESTS_SCHEMA_VERSION = 3;
const DIGESTS_KIND = "obs06-validation-artifact-digests";
const DIGEST_ALGORITHM = "sha256";
const GIT_BLOB_ALGORITHM = "git blob sha1";
const REQUIRED_CONSUMERS = ["audiolens", "synvelis"];
// The provenance contract document the manifest must cite via
// provenanceContract. It is a verification input like any other contract
// surface: docs/** is not uniformly non-input.
const CONTRACT_DOC_PATH = "docs/designs/issue-281-obs-consumer-oracle-lanes.md";
// This verifier's own repo path. Like the contract document it is a
// required verificationInput whose digest entry is mandatory (see
// REQUIRED_CONTRACT_ARTIFACTS).
const VERIFIER_PATH = "evidence/rf281/verify-provenance.mjs";
// Equivalence classes a manifest may record; the verifier recomputes the
// class and rejects any other recorded value.
const EQUIVALENCE_CLASSES = [
  "ExactHeadVerified",
  "EquivalentToVerifiedSubject",
  "NOT-EQUIVALENT",
];
// Fixed contract for the OBS-06 final-head validation lanes: every
// manifest must contain exactly these command records, and each lane must
// produce the listed log artifact. The required artifact set is derived
// from this table — never from the manifest's own command records — so
// deleting a command record cannot shrink artifact coverage.
const REQUIRED_COMMANDS = [
  { name: "setup", log: "setup.log" },
  { name: "fmt-check", log: "fmt-check.log" },
  { name: "test-ci-consumer-verify", log: "test-ci-consumer-verify.log" },
  { name: "strict-ingest", log: "strict-ingest.log" },
  { name: "strict-aggregate-compare", log: "strict-aggregate-compare.log" },
  { name: "prek", log: "prek.log" },
];
// Contract minimum for verificationSubject.verificationInputs: the
// verification lanes depend on the build/dependency manifests, first-party
// sources, workflows, the verifier itself, the repo hygiene inputs, and
// the provenance contract document. Run-specific input artifacts (the
// consumer evidence JSONs) are covered separately through
// strictIngestInputs. A manifest whose inputs fail to cover this set
// cannot prove scope-equivalence.
const REQUIRED_INPUT_PATTERNS = [
  "Cargo.toml",
  "Cargo.lock",
  "crates/",
  "ui/",
  "tools/",
  "drivers/",
  "docker/",
  "poc/",
  "ffi-poc/", // Fixed historical OBS-06 inputs include the retired Luau experiment.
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
  CONTRACT_DOC_PATH,
  VERIFIER_PATH,
];
// Fixed contract surfaces that must appear in artifact-digests.json:
// the provenance contract document cited by provenanceContract and the
// verifier itself. Both are required verificationInputs; requiring their
// digest entries keeps a dropped entry from silently unbinding a file
// the manifest contract depends on.
const REQUIRED_CONTRACT_ARTIFACTS = [CONTRACT_DOC_PATH, VERIFIER_PATH];
const SHA_RE = /^[0-9a-f]{40}$/;
const SHA256_RE = /^[0-9a-f]{64}$/;

function parseArgs(argv) {
  const args = {
    head: "HEAD",
    repo: null,
    manifest: MANIFEST_DEFAULT,
    digests: null,
    external: false,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === "--external") {
      args.external = true;
      continue;
    }
    if (a === "--head" || a === "--repo" || a === "--manifest" || a === "--digests") {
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

let REPO = null;
function git(args, { buffer = false } = {}) {
  return execFileSync("git", args, {
    cwd: REPO,
    encoding: buffer ? "buffer" : "utf8",
    maxBuffer: 128 * 1024 * 1024,
  });
}

function gitOk(args) {
  try {
    execFileSync("git", args, { cwd: REPO, stdio: "ignore" });
    return true;
  } catch {
    return false;
  }
}

function gitOut(args) {
  try {
    return git(args).trim();
  } catch {
    return null;
  }
}

function discoverRepo(explicit) {
  if (explicit) return resolve(explicit);
  try {
    return execFileSync("git", ["rev-parse", "--show-toplevel"], {
      encoding: "utf8",
    }).trim();
  } catch {
    console.error("error: not inside a git repository (use --repo <path>)");
    process.exit(2);
  }
}

function sha256Hex(buf) {
  return createHash("sha256").update(buf).digest("hex");
}

// git blob id = SHA-1 over "blob <size>\0<content>" (sha1 repositories only;
// the object format is checked once at startup).
function gitBlobSha1(buf) {
  return createHash("sha1")
    .update(`blob ${buf.length}\0`, "utf8")
    .update(buf)
    .digest("hex");
}

const isObj = (v) => v !== null && typeof v === "object" && !Array.isArray(v);
const isStr = (v) => typeof v === "string";

// Repo-relative path syntax shared by manifest paths, artifact paths and
// digest entries: relative, "/" separated, no "."/".." segments, no drive
// letters, backslashes, colons or control characters.
function validRepoPath(p) {
  if (!isStr(p) || p.length === 0) return false;
  if (
    p.startsWith("/") ||
    /^[a-zA-Z]:/.test(p) ||
    p.includes("\\") ||
    p.includes(":") ||
    /[\n\r\0]/.test(p)
  ) {
    return false;
  }
  return p.split("/").every((s) => s.length > 0 && s !== "." && s !== "..");
}

// verificationInputs pattern syntax:
//   "dir/"         -> repo-relative prefix match (recursive)
//   "path"         -> exact match
//   "a*b/c*d.json" -> glob where * matches within one path segment ([^/]*)
// Only "*" is a supported glob metacharacter; directory prefixes are
// literal and may not contain "*".
function validInputPattern(p) {
  if (!isStr(p) || p.length === 0) return false;
  if (/[?#\[\]{}]/.test(p)) return false;
  if (
    p.startsWith("/") ||
    p.includes("\\") ||
    p.includes(":") ||
    /[\n\r\0]/.test(p)
  ) {
    return false;
  }
  if (p.endsWith("/")) {
    const prefix = p.slice(0, -1);
    return prefix.length > 0 && !prefix.includes("*") && validRepoPath(prefix);
  }
  return p.split("/").every((s) => s.length > 0 && s !== "." && s !== "..");
}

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

// Conservative coverage: `cover` matches every path `required` matches.
// Glob patterns cover only themselves (exact string equality); directory
// prefixes cover themselves and everything beneath them.
function patternCoversPattern(cover, required) {
  if (cover === required) return true;
  if (cover.includes("*")) return false;
  if (!cover.endsWith("/")) return false;
  return required.startsWith(cover);
}

function validDigestEntryShape(e) {
  return (
    isObj(e) &&
    validRepoPath(e.path) &&
    isStr(e.sha256) &&
    SHA256_RE.test(e.sha256) &&
    isStr(e.gitBlobSha1) &&
    SHA_RE.test(e.gitBlobSha1) &&
    (e.bytes === undefined ||
      (typeof e.bytes === "number" && Number.isInteger(e.bytes) && e.bytes >= 0))
  );
}

// Reads "<rev>:<path>" objects in a single `git cat-file --batch` process.
// Returns Map<request, {sha,type,content} | {missing:true}>.
function catFileBatch(requests) {
  return new Promise((resolvePromise, rejectPromise) => {
    const child = spawn("git", ["cat-file", "--batch"], { cwd: REPO });
    child.stdin.on("error", () => {});
    const chunks = [];
    child.stdout.on("data", (c) => chunks.push(c));
    child.on("error", rejectPromise);
    child.on("close", () => {
      try {
        resolvePromise(parseCatFileBatch(Buffer.concat(chunks), requests));
      } catch (e) {
        rejectPromise(e);
      }
    });
    child.stdin.write(`${requests.join("\n")}\n`);
    child.stdin.end();
  });
}

function parseCatFileBatch(buf, requests) {
  const out = new Map();
  let pos = 0;
  for (const req of requests) {
    const nl = buf.indexOf(0x0a, pos);
    if (nl < 0) throw new Error(`git cat-file --batch: truncated header for ${req}`);
    const header = buf.toString("utf8", pos, nl);
    pos = nl + 1;
    if (header.endsWith(" missing") || header.endsWith(" ambiguous")) {
      out.set(req, { missing: true });
      continue;
    }
    const m = /^([0-9a-f]+) ([A-Za-z]+) (\d+)$/.exec(header);
    if (!m) {
      throw new Error(`git cat-file --batch: unexpected header "${header}" for ${req}`);
    }
    const size = Number(m[3]);
    if (pos + size + 1 > buf.length) {
      throw new Error(`git cat-file --batch: truncated content for ${req}`);
    }
    const content = buf.subarray(pos, pos + size);
    pos += size;
    if (buf[pos] !== 0x0a) {
      throw new Error(`git cat-file --batch: missing terminator for ${req}`);
    }
    pos += 1;
    out.set(req, { sha: m[1], type: m[2], content });
  }
  return out;
}

// Fetches "<head>:<path>" for every path in one batch. Returns
// Map<path, {sha,type,content} | {missing:true}>.
async function fetchObjects(head, paths) {
  const uniq = [...new Set(paths)];
  const requests = uniq.map((p) => `${head}:${p}`);
  const results = await catFileBatch(requests);
  const map = new Map();
  uniq.forEach((p, i) => map.set(p, results.get(requests[i])));
  return map;
}

const results = [];
function record(ok, check, detail) {
  results.push({ ok, check, detail });
  console.log(`${ok ? "PASS" : "FAIL"} ${check}: ${detail}`);
}
function info(check, detail) {
  console.log(`INFO ${check}: ${detail}`);
}
function finish() {
  const failed = results.filter((r) => !r.ok);
  console.log(
    `summary: ${failed.length === 0 ? "PASS" : "FAIL"} (${results.length - failed.length}/${results.length} checks)`,
  );
  process.exit(failed.length === 0 ? 0 : 1);
}

function readJsonFs(path, label) {
  let text;
  try {
    text = readFileSync(path, "utf8");
  } catch (e) {
    console.error(`error: cannot read ${label} ${path}: ${e.message}`);
    process.exit(2);
  }
  try {
    return JSON.parse(text);
  } catch (e) {
    console.error(`error: ${label} ${path} is not valid JSON: ${e.message}`);
    process.exit(2);
  }
}

// Structural contract for verification-manifest.json (schemaVersion 3,
// kind obs06-final-head-verification). Returns a list of problems; an
// empty list means the manifest satisfies the required schema. Nothing
// here is defaulted or repaired — malformed input is reported, never
// silently completed.
function validateManifest(manifest) {
  const problems = [];
  if (!isObj(manifest)) return ["manifest is not a JSON object"];
  if (manifest.schemaVersion !== SCHEMA_VERSION) {
    problems.push(`schemaVersion must be ${SCHEMA_VERSION} (got ${JSON.stringify(manifest.schemaVersion)})`);
  }
  if (manifest.kind !== KIND) {
    problems.push(`kind must be "${KIND}" (got ${JSON.stringify(manifest.kind)})`);
  }
  if (
    !isStr(manifest.provenanceContract) ||
    !manifest.provenanceContract.includes(CONTRACT_DOC_PATH)
  ) {
    problems.push(
      `provenanceContract must reference the contract document "${CONTRACT_DOC_PATH}"`,
    );
  }

  const subject = manifest.verificationSubject;
  let validInputs = [];
  if (!isObj(subject)) {
    problems.push("verificationSubject missing or not an object");
  } else {
    if (!isStr(subject.repository) || subject.repository.length === 0) {
      problems.push("verificationSubject.repository must be a non-empty string");
    }
    if (!isStr(subject.commitSha)) {
      problems.push("verificationSubject.commitSha must be a string");
    }
    if (!isStr(subject.treeSha)) {
      problems.push("verificationSubject.treeSha must be a string");
    }
    const inputs = subject.verificationInputs;
    if (!Array.isArray(inputs) || inputs.length === 0) {
      problems.push("verificationSubject.verificationInputs must be a non-empty array");
    } else {
      inputs.forEach((p, i) => {
        if (!validInputPattern(p)) {
          problems.push(`verificationInputs[${i}] is not a valid path/pattern: ${JSON.stringify(p)}`);
        }
      });
      if (new Set(inputs).size !== inputs.length) {
        problems.push("verificationInputs contains duplicate patterns");
      }
      const dirPatterns = new Set(inputs.filter((p) => isStr(p) && p.endsWith("/")));
      for (const p of inputs) {
        if (isStr(p) && !p.endsWith("/") && dirPatterns.has(`${p}/`)) {
          problems.push(
            `verificationInputs contradictory: "${p}" and "${p}/" cannot both match real paths`,
          );
        }
      }
      validInputs = inputs.filter((p) => validInputPattern(p));
      for (const required of REQUIRED_INPUT_PATTERNS) {
        if (!validInputs.some((p) => patternCoversPattern(p, required))) {
          problems.push(`verificationInputs does not cover required input "${required}"`);
        }
      }
    }
  }

  const result = manifest.verificationResult;
  if (!isObj(result)) {
    problems.push("verificationResult missing or not an object");
  } else {
    const commands = result.commands;
    if (!Array.isArray(commands) || commands.length === 0) {
      problems.push("verificationResult.commands must be a non-empty array");
    } else {
      commands.forEach((c, i) => {
        if (!isObj(c)) {
          problems.push(`commands[${i}] is not an object`);
          return;
        }
        if (!isStr(c.name) || c.name.length === 0) {
          problems.push(`commands[${i}].name must be a non-empty string`);
        }
        if (!isStr(c.command) || c.command.length === 0) {
          problems.push(`commands[${i}].command must be a non-empty string`);
        }
        if (typeof c.exitCode !== "number" || c.exitCode !== 0) {
          problems.push(`commands[${i}].exitCode must be 0 (got ${JSON.stringify(c.exitCode)})`);
        }
        if (!isStr(c.log) || !validRepoPath(c.log)) {
          problems.push(`commands[${i}].log must be a repo-relative path`);
        }
        if (c.inputArtifacts !== undefined) {
          if (!Array.isArray(c.inputArtifacts)) {
            problems.push(`commands[${i}].inputArtifacts must be an array`);
          } else {
            c.inputArtifacts.forEach((e, j) => {
              if (!validDigestEntryShape(e)) {
                problems.push(`commands[${i}].inputArtifacts[${j}] is malformed`);
              }
            });
          }
        }
      });
      // The command set is fixed by the contract (REQUIRED_COMMANDS): a
      // missing, duplicated or unexpected lane — or a lane pointing at a
      // different log artifact — is a schema violation, not a smaller
      // required set.
      const byName = new Map();
      for (const c of commands) {
        if (isObj(c) && isStr(c.name)) {
          if (byName.has(c.name)) {
            problems.push(`commands duplicate lane "${c.name}"`);
          }
          byName.set(c.name, c);
        }
      }
      for (const req of REQUIRED_COMMANDS) {
        const c = byName.get(req.name);
        if (c === undefined) {
          problems.push(`commands missing required lane "${req.name}"`);
        } else if (isObj(c) && isStr(c.log) && c.log !== req.log) {
          problems.push(
            `commands lane "${req.name}" log must be "${req.log}" (got ${JSON.stringify(c.log)})`,
          );
        }
      }
      for (const name of byName.keys()) {
        if (!REQUIRED_COMMANDS.some((r) => r.name === name)) {
          problems.push(`commands unexpected lane "${name}"`);
        }
      }
    }

    const ingest = result.strictIngestInputs;
    if (!isObj(ingest)) {
      problems.push("verificationResult.strictIngestInputs must be an object");
    } else {
      const keys = Object.keys(ingest);
      for (const consumer of REQUIRED_CONSUMERS) {
        if (!keys.includes(consumer)) {
          problems.push(`strictIngestInputs missing required consumer "${consumer}"`);
        }
      }
      for (const key of keys) {
        if (!REQUIRED_CONSUMERS.includes(key)) {
          problems.push(`strictIngestInputs unexpected consumer "${key}"`);
        }
      }
      const seenPaths = new Set();
      for (const [key, entry] of Object.entries(ingest)) {
        if (!validDigestEntryShape(entry)) {
          problems.push(`strictIngestInputs.${key} is malformed (needs path/sha256/gitBlobSha1)`);
          continue;
        }
        if (!entry.path.includes(key)) {
          problems.push(
            `strictIngestInputs.${key} identity mismatch: path "${entry.path}" does not name consumer "${key}"`,
          );
        }
        if (seenPaths.has(entry.path)) {
          problems.push(`strictIngestInputs duplicate input path "${entry.path}"`);
        }
        seenPaths.add(entry.path);
        if (validInputs.length > 0 && !pathIsInput(entry.path, validInputs)) {
          problems.push(`strictIngestInputs.${key}.path "${entry.path}" is not covered by verificationInputs`);
        }
      }
    }
  }

  const equivalence = manifest.verificationEquivalence;
  if (!isObj(equivalence)) {
    problems.push("verificationEquivalence missing or not an object");
  } else if (
    !isStr(equivalence.recordedClassification) ||
    !EQUIVALENCE_CLASSES.includes(equivalence.recordedClassification)
  ) {
    problems.push(
      `verificationEquivalence.recordedClassification must be one of ${EQUIVALENCE_CLASSES.join("/")}`,
    );
  }

  if (!isStr(manifest.artifactDigests) || !validRepoPath(manifest.artifactDigests)) {
    problems.push("artifactDigests must be a repo-relative path string");
  }
  return problems;
}

// Structural contract for artifact-digests.json.
function validateDigests(digests) {
  const problems = [];
  if (!isObj(digests)) return ["artifact digests is not a JSON object"];
  if (digests.schemaVersion !== DIGESTS_SCHEMA_VERSION) {
    problems.push(`schemaVersion must be ${DIGESTS_SCHEMA_VERSION} (got ${JSON.stringify(digests.schemaVersion)})`);
  }
  if (digests.kind !== DIGESTS_KIND) {
    problems.push(`kind must be "${DIGESTS_KIND}" (got ${JSON.stringify(digests.kind)})`);
  }
  if (digests.digestAlgorithm !== DIGEST_ALGORITHM) {
    problems.push(`digestAlgorithm must be "${DIGEST_ALGORITHM}" (got ${JSON.stringify(digests.digestAlgorithm)})`);
  }
  if (digests.gitBlobAlgorithm !== GIT_BLOB_ALGORITHM) {
    problems.push(`gitBlobAlgorithm must be "${GIT_BLOB_ALGORITHM}" (got ${JSON.stringify(digests.gitBlobAlgorithm)})`);
  }
  const artifacts = digests.artifacts;
  if (!Array.isArray(artifacts) || artifacts.length === 0) {
    problems.push("artifacts must be a non-empty array");
  } else {
    artifacts.forEach((e, i) => {
      if (!validDigestEntryShape(e)) problems.push(`artifacts[${i}] is malformed`);
    });
    const paths = artifacts.filter(validDigestEntryShape).map((e) => e.path);
    if (new Set(paths).size !== paths.length) {
      problems.push("artifacts contains duplicate paths");
    }
  }
  const subject = digests.verificationSubject;
  if (!isObj(subject) || !isStr(subject.commitSha) || !isStr(subject.treeSha)) {
    problems.push("verificationSubject.commitSha/treeSha missing");
  }
  return problems;
}

// Recomputes sha256 + git blob sha1 (+ optional byte size) of a head blob
// against a digest entry. The blob content comes from `git cat-file`, so
// verification is bound to the object store of --head, not the worktree.
function checkDigestEntry(entry, blob) {
  const { path } = entry;
  if (!blob || blob.missing) {
    return { ok: false, detail: `${path}: missing at head` };
  }
  if (blob.type !== "blob") {
    return { ok: false, detail: `${path}: not a blob (${blob.type}) at head` };
  }
  const content = blob.content;
  const actualSha = sha256Hex(content);
  if (actualSha !== entry.sha256) {
    return {
      ok: false,
      detail: `${path}: sha256 mismatch (recorded ${entry.sha256}, actual ${actualSha})`,
    };
  }
  const actualBlob = gitBlobSha1(content);
  if (actualBlob !== entry.gitBlobSha1) {
    return {
      ok: false,
      detail: `${path}: git blob sha1 mismatch (recorded ${entry.gitBlobSha1}, actual ${actualBlob})`,
    };
  }
  if (entry.bytes !== undefined && entry.bytes !== content.length) {
    return { ok: false, detail: `${path}: byte size mismatch (recorded ${entry.bytes}, actual ${content.length})` };
  }
  return {
    ok: true,
    detail: `${path}: sha256=${entry.sha256.slice(0, 12)}… blob=${entry.gitBlobSha1.slice(0, 12)}…`,
  };
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  REPO = discoverRepo(args.repo);
  try {
    git(["rev-parse", "--git-dir"]);
  } catch {
    console.error(`error: not a git repository: ${REPO}`);
    process.exit(2);
  }
  const objectFormat = gitOut(["rev-parse", "--show-object-format"]);
  if (objectFormat !== "sha1") {
    console.error(`error: unsupported git object format "${objectFormat}" (sha1 repositories required)`);
    process.exit(2);
  }
  const head = git(["rev-parse", "--verify", `${args.head}^{commit}`]).trim();

  if (args.external) {
    info("mode", "external manifest (diagnostic — not repository-bound evidence for --head)");
  } else {
    info("mode", "repository-bound (manifest and digests read from git objects at --head)");
  }

  // ---- load manifest ----
  let manifest = null;
  let manifestRepoPath = null;
  if (args.external) {
    const fsPath = resolve(args.manifest);
    manifest = readJsonFs(fsPath, "manifest");
    info("manifest-source", `external file ${fsPath}`);
  } else {
    manifestRepoPath = args.manifest;
    if (!validRepoPath(manifestRepoPath)) {
      console.error(
        "error: --manifest must be a repo-relative path in repository-bound mode (use --external for filesystem paths)",
      );
      process.exit(2);
    }
    const blob = (await fetchObjects(head, [manifestRepoPath])).get(manifestRepoPath);
    if (!blob || blob.missing || blob.type !== "blob") {
      record(false, "manifest", `${manifestRepoPath} missing at head ${head}`);
      finish();
    }
    try {
      manifest = JSON.parse(blob.content.toString("utf8"));
    } catch (e) {
      record(false, "manifest", `${manifestRepoPath} at head is not valid JSON: ${e.message}`);
      finish();
    }
    info("manifest-source", `git object ${head}:${manifestRepoPath}`);
  }
  const m = isObj(manifest) ? manifest : {};

  // ---- manifest schema ----
  const schemaProblems = validateManifest(manifest);
  record(
    schemaProblems.length === 0,
    "manifest-schema",
    schemaProblems.length === 0
      ? "required fields, types, SHA/path/pattern syntax, input coverage and consumer set present"
      : schemaProblems.join("; "),
  );

  // ---- verification subject ----
  const subject = isObj(m.verificationSubject) ? m.verificationSubject : {};
  const subjectSha = isStr(subject.commitSha) ? subject.commitSha : null;
  const subjectTree = isStr(subject.treeSha) ? subject.treeSha : null;
  const rawInputs = Array.isArray(subject.verificationInputs)
    ? subject.verificationInputs.filter(isStr)
    : null;
  const commands = isObj(m.verificationResult) && Array.isArray(m.verificationResult.commands)
    ? m.verificationResult.commands
    : [];
  const ingest = isObj(m.verificationResult) && isObj(m.verificationResult.strictIngestInputs)
    ? m.verificationResult.strictIngestInputs
    : null;

  let subjectCommitOk = false;
  if (subjectSha === null || !SHA_RE.test(subjectSha)) {
    record(false, "subject-sha", `verificationSubject.commitSha is not a 40-hex SHA (${subjectSha})`);
  } else {
    subjectCommitOk = gitOk(["cat-file", "-e", `${subjectSha}^{commit}`]);
    record(
      subjectCommitOk,
      "subject-sha",
      subjectCommitOk
        ? `verification subject ${subjectSha}`
        : `subject commit object ${subjectSha} not present in repository`,
    );
  }

  if (
    subjectCommitOk &&
    subjectTree !== null &&
    SHA_RE.test(subjectTree)
  ) {
    const actualTree = gitOut(["rev-parse", `${subjectSha}^{tree}`]);
    record(
      actualTree === subjectTree,
      "subject-tree",
      `subject tree ${subjectTree} vs actual ${actualTree}`,
    );
  } else {
    record(false, "subject-tree", "subject treeSha missing/not 40-hex or subject commit unavailable");
  }

  // Subject→head relation. Ancestry is provenance, not equivalence:
  // squash/rebase/cherry-pick and same-tree-different-commit heads are not
  // ancestors yet can still be content-equivalent; only unrelated
  // histories (no merge base) fail here.
  let relation = null;
  if (subjectCommitOk) {
    if (subjectSha === head) {
      relation = "exact-head";
    } else if (gitOk(["merge-base", "--is-ancestor", subjectSha, head])) {
      relation = "ancestor-of-head";
    } else {
      const mergeBase = gitOut(["merge-base", subjectSha, head]);
      relation = mergeBase ? "non-ancestor" : "unrelated-histories";
    }
    record(
      relation !== "unrelated-histories",
      "subject-relation",
      relation === "exact-head"
        ? "head equals the verification subject"
        : relation === "ancestor-of-head"
          ? `subject ${subjectSha} is ancestor of head ${head}`
          : relation === "non-ancestor"
            ? `subject is not an ancestor of head (squash/rebase/cherry-pick class); content equivalence decided by scope-equivalence`
            : `no common ancestor between subject ${subjectSha} and head ${head}`,
    );
  } else {
    record(false, "subject-relation", "cannot determine: subject commit object unavailable");
  }

  // ---- scope equivalence ----
  let classification = null;
  if (subjectCommitOk && relation !== null && relation !== "unrelated-histories") {
    if (rawInputs === null || rawInputs.length === 0) {
      record(false, "scope-equivalence", "verificationInputs missing or empty");
    } else {
      const changed = git(["diff", "--name-only", subjectSha, head])
        .split("\n")
        .filter((l) => l.length > 0);
      const violations = changed.filter((p) => pathIsInput(p, rawInputs));
      classification = violations.length > 0
        ? "NOT-EQUIVALENT"
        : relation === "exact-head"
          ? "ExactHeadVerified"
          : "EquivalentToVerifiedSubject";
      record(
        violations.length === 0,
        "scope-equivalence",
        `${classification}: ${changed.length} changed path(s) vs subject, ${violations.length} verification-input hit(s) [relation=${relation}]`,
      );
      for (const v of violations) console.log(`FAIL scope-equivalence: input touched ${v}`);
      info("changed-paths", changed.length === 0 ? "(none)" : changed.join(", "));
    }
  } else {
    record(
      false,
      "scope-equivalence",
      relation === "unrelated-histories"
        ? "cannot compute equivalence across unrelated histories"
        : "cannot compute: subject commit or relation unavailable",
    );
  }

  // ---- recorded classification ----
  // The manifest's recordedClassification is a claim about the
  // subject→head relation; it must equal what the verifier just
  // recomputed, so a manifest cannot record ExactHeadVerified (or any
  // other class) that the evidence does not support.
  const recordedClassification =
    isObj(m.verificationEquivalence) &&
    isStr(m.verificationEquivalence.recordedClassification)
      ? m.verificationEquivalence.recordedClassification
      : null;
  if (
    recordedClassification === null ||
    !EQUIVALENCE_CLASSES.includes(recordedClassification)
  ) {
    record(
      false,
      "recorded-classification",
      "verificationEquivalence.recordedClassification missing or not a known class",
    );
  } else if (classification === null) {
    record(
      false,
      "recorded-classification",
      `cannot recompute subject→head classification to check recorded "${recordedClassification}"`,
    );
  } else {
    record(
      recordedClassification === classification,
      "recorded-classification",
      recordedClassification === classification
        ? `recorded "${recordedClassification}" matches recomputed classification`
        : `recorded "${recordedClassification}" != recomputed "${classification}"`,
    );
  }

  // ---- artifact digests ----
  let digests = null;
  let digestsRepoPath = null;
  if (isStr(m.artifactDigests) && validRepoPath(m.artifactDigests)) {
    if (args.external) {
      const fsPath = args.digests
        ? resolve(args.digests)
        : resolve(m.artifactDigests);
      digests = readJsonFs(fsPath, "artifact digests");
      info("digests-source", `external file ${fsPath}`);
    } else {
      digestsRepoPath = args.digests ? args.digests : m.artifactDigests;
      if (!validRepoPath(digestsRepoPath)) {
        record(false, "artifact-digests", "--digests must be a repo-relative path in repository-bound mode");
      } else {
        const blob = (await fetchObjects(head, [digestsRepoPath])).get(digestsRepoPath);
        if (!blob || blob.missing || blob.type !== "blob") {
          record(false, "artifact-digests", `${digestsRepoPath} missing at head ${head}`);
        } else {
          try {
            digests = JSON.parse(blob.content.toString("utf8"));
          } catch (e) {
            record(false, "artifact-digests", `${digestsRepoPath} at head is not valid JSON: ${e.message}`);
          }
        }
        info("digests-source", `git object ${head}:${digestsRepoPath}`);
      }
    }
  } else {
    record(false, "artifact-digests", "manifest.artifactDigests missing or not a repo-relative path");
  }

  if (digests !== null) {
    const digestProblems = validateDigests(digests);
    record(
      digestProblems.length === 0,
      "artifact-digests-schema",
      digestProblems.length === 0
        ? "digests schema, algorithms and artifact list present"
        : digestProblems.join("; "),
    );

    const artifacts = isObj(digests) && Array.isArray(digests.artifacts)
      ? digests.artifacts.filter(validDigestEntryShape)
      : [];
    const artifactPaths = new Set(artifacts.map((e) => e.path));

    // Required artifact set: the fixed contract surfaces
    // (REQUIRED_CONTRACT_ARTIFACTS), the manifest itself
    // (repository-bound mode), the fixed command-lane logs from
    // REQUIRED_COMMANDS, and every strict-ingest input. The lane logs
    // come from the verifier's fixed contract table — not from the
    // manifest's command records — so a manifest cannot shrink the
    // required set by deleting a record.
    const requiredArtifacts = [...REQUIRED_CONTRACT_ARTIFACTS];
    if (!args.external && manifestRepoPath !== null) {
      requiredArtifacts.push(manifestRepoPath);
      const manifestDir = posix.dirname(manifestRepoPath);
      for (const req of REQUIRED_COMMANDS) {
        requiredArtifacts.push(posix.join(manifestDir, req.log));
      }
    }
    if (ingest !== null) {
      for (const entry of Object.values(ingest)) {
        if (validDigestEntryShape(entry)) requiredArtifacts.push(entry.path);
      }
    }
    const missingArtifacts = [...new Set(requiredArtifacts)].filter((p) => !artifactPaths.has(p));
    record(
      missingArtifacts.length === 0,
      "artifact-coverage",
      missingArtifacts.length === 0
        ? `${requiredArtifacts.length} required artifact(s) present in digest list`
        : `required artifact(s) missing from digest list: ${missingArtifacts.join(", ")}`,
    );

    if (isObj(digests.verificationSubject) && subjectSha !== null && subjectTree !== null) {
      const ds = digests.verificationSubject;
      record(
        ds.commitSha === subjectSha && ds.treeSha === subjectTree,
        "artifact-subject",
        ds.commitSha === subjectSha && ds.treeSha === subjectTree
          ? "digests verificationSubject matches manifest subject"
          : `digests subject ${ds.commitSha}/${ds.treeSha} != manifest subject ${subjectSha}/${subjectTree}`,
      );
    } else {
      record(false, "artifact-subject", "digests.verificationSubject or manifest subject unavailable");
    }

    if (artifacts.length === 0) {
      record(false, "artifact-digests", "no well-formed artifact entries to verify");
    } else {
      const blobs = await fetchObjects(head, artifacts.map((e) => e.path));
      let bad = 0;
      for (const entry of artifacts) {
        const r = checkDigestEntry(entry, blobs.get(entry.path));
        if (!r.ok) {
          bad += 1;
          record(false, "artifact-digests", r.detail);
        }
      }
      record(
        bad === 0,
        "artifact-digests",
        bad === 0
          ? `${artifacts.length} artifact(s) match head ${head.slice(0, 12)}…`
          : `${bad}/${artifacts.length} artifact(s) failed digest recompute`,
      );
    }
  } else {
    record(false, "artifact-digests", "artifact digests unavailable");
  }

  // ---- strict-ingest inputs ----
  if (ingest !== null) {
    const entries = Object.entries(ingest).filter(
      ([key, entry]) => REQUIRED_CONSUMERS.includes(key) && validDigestEntryShape(entry),
    );
    let bad = 0;
    if (entries.length > 0) {
      const blobs = await fetchObjects(head, entries.map(([, e]) => e.path));
      for (const [name, entry] of entries) {
        const r = checkDigestEntry(entry, blobs.get(entry.path));
        if (!r.ok) {
          bad += 1;
          record(false, `strict-ingest:${name}`, r.detail);
        }
      }
    }

    const ingestCmd = commands.find((c) => isObj(c) && c.name === "strict-ingest");
    if (!ingestCmd || !Array.isArray(ingestCmd.inputArtifacts)) {
      record(false, "strict-ingest-consistency", "no strict-ingest command record with inputArtifacts");
    } else {
      // Duplicate or contradictory inputArtifacts entries are rejected
      // outright: a repeated path must not silently overwrite an earlier
      // record, and every recorded path must correspond to a
      // strictIngestInputs entry.
      const cmdEntries = new Map();
      const problems = [];
      for (const e of ingestCmd.inputArtifacts) {
        if (!validDigestEntryShape(e)) continue;
        if (cmdEntries.has(e.path)) {
          problems.push(`strict-ingest inputArtifacts duplicate path "${e.path}"`);
          continue;
        }
        cmdEntries.set(e.path, e);
      }
      const ingestPaths = new Set(entries.map(([, e]) => e.path));
      for (const p of cmdEntries.keys()) {
        if (!ingestPaths.has(p)) {
          problems.push(`strict-ingest inputArtifacts path "${p}" has no strictIngestInputs entry`);
        }
      }
      for (const [key, entry] of entries) {
        const recorded = cmdEntries.get(entry.path);
        if (!recorded) {
          problems.push(`${key}: path ${entry.path} absent from strict-ingest command inputArtifacts`);
        } else if (recorded.sha256 !== entry.sha256 || recorded.gitBlobSha1 !== entry.gitBlobSha1) {
          problems.push(`${key}: digests disagree with strict-ingest command inputArtifacts`);
        }
      }
      record(
        problems.length === 0,
        "strict-ingest-consistency",
        problems.length === 0
          ? "strictIngestInputs match the strict-ingest command record"
          : problems.join("; "),
      );
    }

    record(
      bad === 0 && entries.length > 0,
      "strict-ingest",
      entries.length === 0
        ? "no well-formed consumer input entries to verify"
        : bad === 0
          ? `${entries.length} consumer input artifact(s) match recorded sha256/git blob sha1`
          : `${bad}/${entries.length} consumer input artifact(s) failed`,
    );
  } else {
    record(false, "strict-ingest", "verificationResult.strictIngestInputs missing or not an object");
  }

  // ---- evidence commit (informational; bound to --head, not checkout) ----
  if (!args.external && manifestRepoPath !== null) {
    const evidenceCommit = gitOut(["log", "-1", "--format=%H", head, "--", manifestRepoPath]);
    info(
      "evidence-commit",
      evidenceCommit
        ? `${evidenceCommit} (commit that last touched ${manifestRepoPath} at ${head})`
        : `unresolved (no commit at ${head} touches ${manifestRepoPath})`,
    );
  } else {
    info("evidence-commit", "not applicable (external manifest)");
  }
  info("head", head);

  finish();
}

await main();
