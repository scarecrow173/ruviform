import assert from "node:assert/strict";
import test from "node:test";
import { execFileSync, spawnSync } from "node:child_process";
import { writeFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { mkdtempInTestTmp } from "../../../tools/test-tmp.mjs";
import { plainProse, testDeltas, verifyScoped, workingDiff } from "../preflight.mjs";

const sha="a".repeat(40);
const raw=(path,status="M",from="100644",to="100644")=>":"+from+" "+to+" 0000000 1234abc "+status+"\0"+path+"\0";
test("local preflight includes committed, staged, worktree and untracked changes without running fetch", () => {
  const called=[];
  function git(args) {
    called.push(args);
    if(args[0]==="merge-base")return sha+"\n";
    if(args[0]==="diff"&&args.includes("HEAD"))return raw("feature-only.rs","D","100644","000000")+raw("staged-reverted.rs");
    if(args[0]==="diff"&&args.includes("--cached"))return raw("staged-reverted.rs")+raw("deleted.rs","D","100644","000000");
    if(args[0]==="diff"&&!args.includes(sha))return raw("staged-reverted.rs")+raw("unstaged-only.rs");
    if(args[0]==="diff")return raw("crates/a/src/lib.rs")+raw("after.rs","T","100644","120000");
    return "crates/a/src/lib.rs\0untracked.rs\0";
  }
  assert.deepEqual(workingDiff(git),{base:sha,changed:["after.rs","crates/a/src/lib.rs","deleted.rs",
    "feature-only.rs","staged-reverted.rs","unstaged-only.rs","untracked.rs"],deleted:["deleted.rs","feature-only.rs"],nonRegular:["after.rs"],split:["staged-reverted.rs"]});
  assert.deepEqual(called.map(args=>args[0]),["diff","diff","merge-base","diff","diff","ls-files"]);
  assert.ok(called[0].includes("--no-renames"));
});
test("missing/corrupt base or diff paths hold toward full; never return an empty green diff", () => {
  const unknown={base:null,changed:null,deleted:[],nonRegular:[],split:[]};
  assert.deepEqual(workingDiff(()=>{throw Error("missing origin/main")}),unknown);
  assert.deepEqual(workingDiff(args=>args[0]==="merge-base"?sha:raw("../../external.rs")),unknown);
});

test("loss of origin/main keeps local safety evidence but never qualifies adaptive scope", ()=>{
  const result=workingDiff(args=>{
    if (args[0]==="merge-base") throw new Error("no tracking ref");
    if (args.includes("--cached")) return raw("ignored.rs","D","100644","000000")+raw("split.rs");
    return raw("split.rs")+raw("symbolic.rs","T","100644","120000");
  });
  assert.deepEqual(result,{base:null,changed:null,deleted:["ignored.rs"],nonRegular:["symbolic.rs"],split:["split.rs"]});
});

for (const inBase of [true,false]) test("ignored recreated staged deletion is rejected: base="+inBase,(t)=>{
  const fixture=mkdtempInTestTmp("preflight-deletion-");
  t.after(()=>rmSync(fixture,{recursive:true,force:true}));
  const git=(...args)=>execFileSync("git",args,{cwd:fixture,encoding:"utf8"}).trim();
  const commit=(message)=>git("-c","user.name=Fixture","-c","user.email=fixture@example.invalid","-c","commit.gpgsign=false","commit","--allow-empty","-qm",message);
  const path="removed.rs";
  git("init","-q");
  if (inBase) { writeFileSync(join(fixture,path),"// tracked\n"); git("add","--",path); }
  commit("base");
  git("update-ref","refs/remotes/origin/main",git("rev-parse","HEAD"));
  if (!inBase) { writeFileSync(join(fixture,path),"// feature tracked\n"); git("add","--",path); commit("feature"); }
  git("rm","--cached","--",path);
  writeFileSync(join(fixture,path),"// ignored, not staged\n");
  writeFileSync(join(fixture,".git","info","exclude"),"/"+path+"\n");
  assert.equal(git("ls-files","--others","--exclude-standard"),"");
  const script=fileURLToPath(new URL("../preflight.mjs",import.meta.url));
  for(const withOrigin of [true,false]){
    if (!withOrigin) git("update-ref","-d","refs/remotes/origin/main");
    for(const args of [[],["--verify"]]){
      const result=spawnSync(process.execPath,[script,...args],{cwd:fixture,encoding:"utf8"});
      assert.equal(result.status,2,result.stderr);
      assert.match(result.stderr,/staged deletions still exist in the worktree/);
      assert.match(result.stderr,/removed\.rs/);
    }
  }
});
test("real staged edit plus another worktree version is rejected before either entry verifies", (t)=>{
  const fixture=mkdtempInTestTmp("preflight-staged-edits-");
  t.after(()=>rmSync(fixture,{recursive:true,force:true}));
  const git=(...args)=>execFileSync("git",args,{cwd:fixture,encoding:"utf8"}).trim();
  git("init","-q");
  const path="changed.rs";
  writeFileSync(join(fixture,path),"// original\n");
  writeFileSync(join(fixture,"other.rs"),"// separate\n");
  git("add","--",path,"other.rs");
  git("-c","user.name=Fixture","-c","user.email=fixture@example.invalid","-c","commit.gpgsign=false","commit","-qm","base");
  git("update-ref","refs/remotes/origin/main",git("rev-parse","HEAD"));
  writeFileSync(join(fixture,path),"// staged bytes\n");
  git("add","--",path);
  writeFileSync(join(fixture,path),"// original\n");
  writeFileSync(join(fixture,"other.rs"),"// unrelated worktree edit\n");
  const script=fileURLToPath(new URL("../preflight.mjs",import.meta.url));
  for(const withOrigin of [true,false]){
    if (!withOrigin) git("update-ref","-d","refs/remotes/origin/main");
    for(const args of [[],["--verify"]]){
      const result=spawnSync(process.execPath,[script,...args],{cwd:fixture,encoding:"utf8"});
      assert.equal(result.status,2,result.stderr);
      assert.match(result.stderr,/staged edits differ from the worktree: "changed\.rs"/);
      assert.doesNotMatch(result.stderr,/other\.rs/);
    }
  }
});

test("resolved Full runs structural verification first and never masks its failure", ()=>{
  const calls=[];
  const invoke=(command,args)=>{calls.push([command,...args]);return command==="mise"?8:0;};
  assert.equal(verifyScoped("full",invoke),8);
  assert.deepEqual(calls,[["mise","run","test-ci-static"]]);
  calls.length=0;
  assert.equal(verifyScoped("adaptive",invoke),0);
  assert.deepEqual(calls,[["bash","ci/pr/verify-fast.sh"]]);
  calls.length=0;
  assert.equal(verifyScoped("full",(command,args)=>{calls.push([command,...args]);return 0;}),0);
  assert.deepEqual(calls,[["mise","run","test-ci-static"],["bash","ci/pr/verify-fast.sh"]]);
});

test("fixture and unchanged body text cannot hide a test growth warning", () => {
  const files=["crates/one/tests/test.rs","crates/one/fixtures/fixtures.rs"];
  const body=Array.from({length:21},(_,i)=>"#[test]\nfn test"+i+"() {}\n").join("");
  const delta=testDeltas(files,()=>"",()=>body);
  assert.equal(delta.test,42);
  assert.equal(delta.cases,21);
  assert.equal(delta.warning,true);
});

test("only plain prose may skip; planner instructions, symlinks, and executable docs verify fully", () => {
  const file="docs/development-guidelines.md"; const id="b".repeat(40);
  const regular=(args)=>args.includes("ls-tree") ? "100644 blob "+id+"\t"+file+"\u0000" : "100644 "+id+" 0\t"+file+"\u0000";
  assert.equal(plainProse(file,sha,regular,()=> "plain"),true);
  assert.equal(plainProse("docs/AGENTS.md",sha,regular,()=> "plain"),false);
  assert.equal(plainProse(file,sha,regular,()=> "unsafe"),false);
  for(const mode of ["100755","120000","160000"]){
    const changed=args=>regular(args).replace(/^100644/,mode);
    assert.equal(plainProse(file,sha,changed,()=> "plain"),false);
  }
});
