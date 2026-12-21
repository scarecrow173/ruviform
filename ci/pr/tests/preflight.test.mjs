import assert from "node:assert/strict";
import test from "node:test";
import { plainProse, testDeltas, workingDiff } from "../preflight.mjs";

const sha="a".repeat(40);
test("local preflight includes committed/staged/worktree files and distinct untracked sources without running fetch", () => {
  const called=[];
  function git(args) {
    called.push(args);
    if(args[0]==="merge-base")return sha+"\n";
    if(args[0]==="diff"&&args.includes("--cached"))return "staged-reverted-in-worktree.rs\u0000";
    if(args[0]==="diff")return "crates/a/src/lib.rs\u0000deleted.rs\u0000";
    return "crates/a/src/lib.rs\u0000untracked.rs\u0000";
  }
  assert.deepEqual(workingDiff(git),{base:sha,changed:["crates/a/src/lib.rs","deleted.rs","staged-reverted-in-worktree.rs","untracked.rs"]});
  assert.deepEqual(called.map(args=>args[0]),["merge-base","diff","diff","ls-files"]);
  assert.ok(called[1].includes("--no-renames"));
});
test("missing/corrupt base or diff paths hold toward full; never return an empty green diff", () => {
  assert.deepEqual(workingDiff(()=>{throw Error("missing origin/main")}),{base:null,changed:null});
  assert.deepEqual(workingDiff(args=>args[0]==="merge-base"?sha:"../../external.rs\u0000"),{base:null,changed:null});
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
