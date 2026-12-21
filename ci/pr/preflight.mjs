#!/usr/bin/env node
// Local pre-push entry point: never fetch or modify upstream. Use the
// existing local origin/main tracking ref and the published PR rules.
import { execFileSync, spawnSync } from "node:child_process";
import { lstatSync, readFileSync, realpathSync } from "node:fs";
import { resolve, relative } from "node:path";
import { pathToFileURL } from "node:url";
import { cargoMetadata, resolveScope } from "./resolve-scope.mjs";

const sha = /^[0-9a-f]{40}$/;
const splitPaths = (s) => s.split("\0").filter(Boolean);
const prose = p => /^(?:README|CHANGELOG|CONTRIBUTING)(?:\.[a-z]{2}(?:-[A-Za-z]{2})?)?\.md$/.test(p) ||
  (/^docs\/[^]+?\.(?:md|rst|adoc)$/.test(p) && !/(?:^|\/)(?:AGENTS|CLAUDE|SKILL)\.md$/.test(p));
const pathSafe = p => typeof p === "string" && p.length && !p.startsWith("/") && !/[\\:\u0000-\u001f\u007f]/.test(p) &&
  p.split("/").every(part => part && part !== "." && part !== "..");

const unresolved = () => ({ base:null, changed:null, deleted:[], nonRegular:[], split:[] });
const regularModes = new Set(["000000","100644","100755"]);
function rawDiff(raw) {
  const items=splitPaths(raw);
  if (items.length%2!==0) throw new Error("Incomplete diff records.");
  const result=[];
  for (let i=0;i<items.length;i+=2) {
    const row=/^:([0-7]{6}) ([0-7]{6}) [0-9a-f]+ [0-9a-f]+ ([ADMT])$/.exec(items[i]);
    if (!row || !pathSafe(items[i+1])) throw new Error("Invalid diff record.");
    result.push({path:items[i+1],deleted:row[3]==="D",
      nonRegular:!regularModes.has(row[1]) || !regularModes.has(row[2])});
  }
  return result;
}

export function workingDiff(git) {
  const diff=(ref,options=[])=>rawDiff(git(["diff",...options,"--raw","--no-ext-diff","--no-textconv","--no-renames","-z",...(ref ? [ref] : []),"--"]));
  const unique=paths=>[...new Set(paths)].sort();
  const deletedPaths=rows=>rows.filter(row=>row.deleted).map(row=>row.path);
  const specialPaths=rows=>rows.filter(row=>row.nonRegular).map(row=>row.path);
  let stagedHead,unstaged;
  try {
    stagedHead=diff("HEAD",["--cached"]);
    unstaged=diff(null);
  } catch { return unresolved(); }
  const stagedPaths=new Set(stagedHead.map(row=>row.path));
  // These checks do not require origin/main. Losing that ref makes scope
  // unknown, but cannot make divergent index/worktree bytes acceptable.
  const checkoutSafety={
    deleted:unique(deletedPaths(stagedHead)),
    nonRegular:unique(specialPaths([...stagedHead,...unstaged])),
    split:unique(unstaged.filter(row=>stagedPaths.has(row.path)).map(row=>row.path)),
  };
  const fallback={...unresolved(),...checkoutSafety};
  try {
    const base=git(["merge-base","HEAD","refs/remotes/origin/main"]).trim();
    if (!sha.test(base)) return fallback;
    const against=diff(base),staged=diff(base,["--cached"]);
    const untracked=splitPaths(git(["ls-files","--others","--exclude-standard","-z","--"]));
    const changed=unique([...against,...staged,...stagedHead,...unstaged].map(row=>row.path).concat(untracked));
    const deleted=unique([...checkoutSafety.deleted,...deletedPaths(staged)]);
    const nonRegular=unique([...checkoutSafety.nonRegular,...specialPaths([...against,...staged])]);
    // Keep newly read staged-deletion safety evidence even when an
    // unrelated untracked path cannot be classified.
    return changed.every(pathSafe)
      ? {base,changed,deleted,nonRegular,split:checkoutSafety.split}
      : {...fallback,deleted,nonRegular};
  } catch { return fallback; }
}

function inspectPath(root,path) {
  const name=resolve(root,path);
  try {
    const item=lstatSync(name);
    if (!item.isFile() || item.isSymbolicLink() || relative(name,realpathSync(name))!=="") return "unsafe";
    return process.platform!=="win32" && (item.mode & 0o111)!==0 ? "executable" : "plain";
  } catch (error) { return error?.code==="ENOENT" ? "absent" : "unsafe"; }
}

function splitIndexConflicts(snapshot, inspect) {
  const present=snapshot.deleted.filter(path=>inspect(path)!=="absent");
  const announce=(detail,paths)=>console.error("Preflight stopped: "+detail+": " +
    paths.slice(0,5).map(path=>JSON.stringify(path)).join(", ") +
    (paths.length>5 ? " and "+(paths.length-5)+" more." : ".") +
    " Reconcile the index and worktree before verifying.");
  if (present.length) announce("staged deletions still exist in the worktree",present);
  const remaining=snapshot.split.filter(path=>!present.includes(path));
  if (remaining.length) announce("staged edits differ from the worktree",remaining);
  return present.length>0 || remaining.length>0;
}

// Preflight only warns about test growth; it does not summarize Cargo timing
// artifacts or require a hosted Action/runner dependency to be installed.
function sourceCounts(path, text) {
  if (!text || /^version https:\/\/git-lfs\.github\.com\/spec\/v1\r?\n/.test(text) || text.includes("\0")) {
    return {test:0,body:0,cases:0};
  }
  let inTest = /(?:^|\/)tests\/.*\.rs$|_test\.rs$/.test(path);
  const lines = text.split(/\r?\n/);
  if (lines.at(-1)==="") lines.pop();
  const result={test:0,body:0,cases:0};
  for (const line of lines) {
    if (/^\s*#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]/.test(line)) inTest=true;
    if (/^\s*#\s*\[\s*test\s*\]/.test(line)) result.cases++;
    if (inTest) result.test++;
    else result.body++;
  }
  return result;
}

// Never skip for executable docs, a symlink, a submodule or an unresolved index.
export function plainProse(path, base, git, inspect) {
  if (!prose(path)) return false;
  try {
    const old = splitPaths(git(["--literal-pathspecs","ls-tree","-z",base,"--",path]));
    const next = splitPaths(git(["--literal-pathspecs","ls-files","--stage","-z","--",path]));
    if (old.length > 1 || next.length > 1 || old.some(x=>!x.startsWith("100644 blob ")) ||
        next.some(x=>!/^100644 [0-9a-f]{40} 0\t/.test(x))) return false;
    const evidence=inspect(path);
    return evidence==="plain" || evidence==="absent";
  } catch { return false; }
}

export function testDeltas(changed, before, after) {
  const totals={test:0,body:0,cases:0};
  for (const path of changed??[]) {
    if (!path.endsWith(".rs") || /(?:^|\/)(?:fixtures?|goldens?|vendor)(?:\/|$)/.test(path)) continue;
    const original=before(path), edited=after(path);
    const b=sourceCounts(path,original), a=sourceCounts(path,edited);
    totals.test+=a.test-b.test; totals.body+=a.body-b.body; totals.cases+=a.cases-b.cases;
  }
  return {...totals, warning: totals.test>Math.max(400,totals.body*1.2)||totals.cases>20};
}

export function verifyScoped(mode, invoke) {
  if (mode!=="adaptive") {
    const status=invoke("mise",["run","test-ci-static"]);
    if (status!==0) return status;
  }
  return invoke("bash",["ci/pr/verify-fast.sh"]);
}

function main() {
  const git=(args,maxBuffer=8*1024*1024)=>execFileSync("git",args,{encoding:"utf8",maxBuffer,stdio:["ignore","pipe","ignore"]});
  const root=git(["rev-parse","--show-toplevel"]).trim();
  process.chdir(root);
  const inspect=path=>inspectPath(root,path);
  if (process.argv[2]==="--verify") {
    let changed;
    try { changed=JSON.parse(process.env.RVF_PREFLIGHT_DIFF??"null"); }catch { changed=null; }
    const current=workingDiff(git);
    if (splitIndexConflicts(current,inspect)) return 2;
    const mode=Array.isArray(changed) && changed.every(pathSafe) &&
      JSON.stringify(changed)===JSON.stringify(current.changed) &&
      current.nonRegular.length===0 && changed.every(path=>inspect(path)!=="unsafe") ? "adaptive" : "full";
    const scoped=resolveScope({mode,changedFiles:changed,metadata:mode==="adaptive"?cargoMetadata(root):null});
    const env={...process.env,VERIFY_MODE:scoped.mode,
      PACKAGE_ARGS:scoped.packages.map(name=>"-p "+name).join(" "),NEED_PLUGIN_ABI:String(scoped.needPluginAbi),RVF_PREFLIGHT_LOCAL:"1"};
    return verifyScoped(scoped.mode,(command,args)=>spawnSync(command,args,{cwd:root,stdio:"inherit",env}).status??1);
  }
  if (process.argv[2]!==undefined) throw new Error("Invalid preflight invocation.");
  const snapshot=workingDiff(git);
  const {base,changed,nonRegular}=snapshot;
  if (splitIndexConflicts(snapshot,inspect)) return 2;
  if (changed?.length===0) { console.log("Preflight: no changes relative to local origin/main."); return 0; }
  const safeToScope=nonRegular.length===0 && changed?.every(path=>inspect(path)!=="unsafe");
  if (safeToScope && changed.length<=100 && changed.every(path=>plainProse(path,base,git,inspect))) {
    const files=["ci/summary/tests/instruction-routes.test.mjs","ci/summary/tests/doc-paths.test.mjs"];
    return spawnSync(process.execPath,["--test",...files],{stdio:"inherit"}).status??1;
  }
  if (!base) console.warn("No dependable local origin/main baseline; running full verification.");
  // Keep docs-only genuinely cheap even on a cold developer machine.
  // Once code checks are necessary, provision precisely the locked tools.
  const serialized=JSON.stringify(safeToScope ? changed : null);
  const status=spawnSync("mise",["-E","ci","--locked","exec","node","rust","cargo-nextest","--","node","ci/pr/preflight.mjs","--verify"],{
    cwd:root,stdio:"inherit",env:{...process.env,MISE_ENABLE_TOOLS:"node,rust,cargo-nextest",
      MISE_ACTIVATE_AGGRESSIVE:"1",CARGO_INCREMENTAL:"0",RVF_PREFLIGHT_DIFF:Buffer.byteLength(serialized)<=12*1024?serialized:"null"},
  }).status??1;
  try {
    const readBase=path=>{try{return git(["show",base+":"+path],2*1024*1024);}catch{return "";}};
    const readWork=path=>{
      const name=resolve(root,path);
      if (!["plain","executable"].includes(inspect(path))) return "";
      try{const file=lstatSync(name);return file.size<2*1024*1024?readFileSync(name,"utf8"):"";}catch{return "";}
    };
    const delta=testDeltas(changed,readBase,readWork);
    if(delta.warning)console.warn("Test growth (estimate): "+delta.test+" lines / "+delta.cases+" tests. Keep coverage; prefer shared helpers or table tests.");
  }catch{
    console.warn("Test-size estimate unavailable; normal verification continues.");
  }
  return status;
}
if(process.argv[1]!=null&&import.meta.url===pathToFileURL(resolve(process.argv[1])).href)process.exitCode=main();
