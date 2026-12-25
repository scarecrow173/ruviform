#!/usr/bin/env python3
"""GPUI #1600 dependency audit and historical replay. Use Python 3.11+, rustup run 1.100.0 python
tools/gpui/candidate.py <new-path> [--production | --fork] [--validate | --windows-dock].
--production audits the current locked checkout. Otherwise replay the original
rf2 vs release (or --fork) comparison in two disposable checkouts. Use a full
clone: the original sources and measured fork lock come from Git history.
Only --windows-dock opens native windows and sends input; use an isolated,
interactive Windows desktop. The checkout containing this script is never
patched. --windows-dock is only available for historical comparisons.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[2]
UI = "ruviform-ui-gpui"
DOCK = "ruviform-plugin-dock-test"
# Keep both A and B on the same source/fixture baseline, not a moving HEAD.
TRIAL_BASE = "1504f2c1497db6186568bad3a290a1e5da116100"
# Cargo.lock blob from the promotion. Resolving against today's registry
# instead would silently change the dependencies of the measured B lane.
TRIAL_LOCK = "2bad63234affd75425570d128011569e40fb9c29"
RF2 = "b3144f286b942fbb5f478da73db13a826cef054a"
FORK = "https://github.com/scarecrow173/gpui-standalone"
# The historical A/B replay retains its measured revision forever.
FORK_REV = "7a57eae3b0e2ea945b3692907a167c9d1bb492e4"
# Expected approved dependency for --production, independent of the measured trial.
PRODUCTION_REV = "b212661d65270fd98057520703c29b8463f66abe"
CHILD = "native-child-windows"
CHECKSUM = {
    "gpui": "92c8921628e3982138048a3f759d156040a440ca299c99977a8472e4c311035c",
    "gpui_platform": "7efcdfacb024cdf0e542353fb81900d74208ccf616cae844d9e7442a106d42d1",
    "gpui-macros": "162fc413a9240af4af03d54e03eb4d0f27854334243891dbcb53bf4a50662dfe",
    "gpui_renderer_d3d11": "45d177a9bb51b2ce8ec40209b89bee463d9571e4cb6844546ee8455512e07447",
    "gpui_platform_windows": "95287a8a84146797f782a341fabb59650cb433cb24c5b02711406c3a5b30b700",
}
TARGETS = ("x86_64-pc-windows-msvc", "x86_64-unknown-linux-gnu", "aarch64-apple-darwin")
PROFILES = ("", "gpui", "gpui-test", "real-scenario", "uitest")


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def run(cwd, *args, capture=False, extra=None):
    env = dict(os.environ, CARGO_TARGET_DIR=str(cwd / "target"))
    env.pop("GITHUB_SHA", None)
    env.update(extra or {})
    return subprocess.run(args, cwd=cwd, env=env, check=True, encoding="utf-8",
                          stdout=subprocess.PIPE if capture else None).stdout


def fork_pin(rev):
    require(re.fullmatch("[0-9a-f]{40}", rev) and rev != "0" * 40, "expected full fork SHA")
    return f'git = "{FORK}", rev = "{rev}"'


def pin_candidate(text, rev):
    # Only rewrite the two exact optional deps installed by adapter.patch in B.
    pin = fork_pin(rev)
    for name in ("gpui", "gpui_platform"):
        start = name + ' = { version = "=0.3.0", optional = true'
        before = start + (' }' if name == "gpui" else
                          ', default-features = false, features = ["x11", "wayland", "font-kit"] }')
        require(text.splitlines().count(before) == 1, f"unexpected {name} adapter manifest")
        after = before.replace("version =", pin + ", version =", 1)
        if name == "gpui_platform":
            after = after.replace('"]', '", "' + CHILD + '"]')
        text = text.replace(before, after, 1)
    return text


def lock_guard(packages, candidate, fork_rev=None):
    gpui = [p for p in packages if p["name"] == "gpui"]
    require(len(gpui) == 1, "expected exactly one gpui source")
    if not candidate:
        require(gpui[0]["version"] == "0.2.2" and gpui[0]["source"] ==
                "git+https://github.com/scarecrow173/gpui?tag=v0.2.2-rf2#" + RF2,
                "not the historical rf2 control")
        return
    source = "registry+https://github.com/rust-lang/crates.io-index"
    if fork_rev is not None:
        fork_pin(fork_rev)
        source = f"git+{FORK}?rev={fork_rev}#{fork_rev}"
    for name, sha in CHECKSUM.items():
        matches = [p for p in packages if p["name"] == name]
        require(len(matches) == 1, name)
        if fork_rev is None:
            require(matches[0].get("checksum") == sha, name)
    for p in packages:
        if p["name"] == "gpui" or p["name"].startswith(("gpui_", "gpui-")):
            require(p["version"] == "0.3.0" and p.get("source") == source,
                    f"mixed GPUI family: {p['name']}")


def feature_guard(tree, target, profile, fork=False, *, production=False):
    features = {}
    threading = False
    for line in tree.splitlines():
        package, flags = line.removesuffix(" (*)").split("|", 1)
        name = package.split()[0]
        if package.startswith("windows-sys v0.61."):
            threading |= "Win32_System_Threading" in flags.split(",")
        if name == "gpui" or name.startswith(("gpui_", "gpui-")):
            features.setdefault(name, set()).update(flags.split(","))
    if not profile:
        require(not features, "GPUI leaked into the default graph")
        return
    require({"gpui", "gpui_platform"} <= features.keys(), "missing adapter dependencies")
    require(("test-support" in features["gpui"]) == (profile == "gpui-test"),
            f"test-support isolation: {target}/{profile}")
    for name, flags in features.items():
        require(profile == "gpui-test" or "test-support" not in flags,
                f"test-support leaked via {name}")
        require(not flags.intersection({"multithreaded", "screen-capture"}),
                f"unexpected {name} features")
    require((CHILD in features["gpui_platform"]) == fork, "unexpected child feature selection")
    if target != TARGETS[0]:
        require(not {"gpui_platform_windows", "gpui_renderer_d3d11"}.intersection(features),
                f"Windows backend leaked into {target}")
    if target == TARGETS[0]:
        if fork:
            for name in ("gpui_platform_windows", "gpui_renderer_d3d11"):
                require(CHILD in features.get(name, ()), f"missing {name}/{CHILD}")
            require("d3d11" in features["gpui_platform_windows"], "missing Windows D3D11 edge")
        require(threading, "standalone IME path needs windows-sys/Win32_System_Threading")
        manifest_owner = "gpui_platform_windows" if production else "gpui"
        require("windows-manifest" in features.get(manifest_owner, ()) and "gpui_renderer_d3d11" in features,
                "missing manifest or D3D11")
    elif target == TARGETS[1]:
        require({"x11", "wayland"} <= features["gpui_platform_linux"], "missing Linux backend")
    else:
        require("font-kit" in features["gpui_platform_macos"], "missing macOS font backend")


def audit_graphs(out, cwd, label, candidate, fork_rev):
    lock = cwd / "Cargo.lock"
    lock_guard(tomllib.loads(lock.read_text("utf-8"))["package"], candidate, fork_rev)
    for target in TARGETS:
        for profile in PROFILES:
            args = ["--features", profile] if profile else []
            tree = run(cwd, "cargo", "tree", "--locked", "-p", UI, "--no-default-features",
                       "-e", "normal", "--prefix", "none", "--format", "{p}|{f}",
                       "--target", target, *args, capture=True)
            (out / f"{label}-{target}-{profile or 'off'}.tree").write_text(tree, "utf-8")
            if candidate or not profile:
                feature_guard(tree, target, profile, fork_rev is not None,
                              production=fork_rev == PRODUCTION_REV)
    return digest(lock)


def prepare(out, fork_rev=None):
    receipt = {"base": TRIAL_BASE, "control": "rf2", "mode": "historical"}
    try:
        run(ROOT, "git", "cat-file", "-e", TRIAL_BASE + "^{commit}")
        if fork_rev is not None:
            trial_lock = subprocess.check_output(["git", "cat-file", "blob", TRIAL_LOCK], cwd=ROOT)
    except subprocess.CalledProcessError as exc:
        raise ValueError("historical GPUI comparison requires full repository history") from exc
    if fork_rev is not None:
        fork_pin(fork_rev)
        receipt["candidate"] = {"git": FORK, "rev": fork_rev, "feature": CHILD}
    a, b = out / "A", out / "B"
    for cwd in (a, b):
        run(out, "git", "clone", "--no-checkout", ROOT, cwd)
        # TRIAL_BASE still has the retired ffi-poc workspace member.
        run(cwd, "git", "sparse-checkout", "set", "crates", "drivers", "ffi-poc",
            "tools", "ui", "vendor", "ci")
        run(cwd, "git", "-c", "core.autocrlf=false", "checkout", "--detach", TRIAL_BASE)
        if cwd == b:
            patch = cwd / "tools/gpui/adapter.patch"
            receipt["patch"] = digest(patch)
            run(cwd, "git", "apply", "--check", patch)
            run(cwd, "git", "apply", patch)
            if fork_rev is not None:
                manifest = cwd / "crates" / UI / "Cargo.toml"
                manifest.write_text(pin_candidate(manifest.read_text("utf-8"), fork_rev),
                                    encoding="utf-8", newline="\n")
                receipt["manifest"] = digest(manifest)
                (cwd / "Cargo.lock").write_bytes(trial_lock)
            else:
                run(cwd, "cargo", "tree", "-p", UI, "--features", "gpui", "--depth", "0")
        receipt[cwd.name] = audit_graphs(out, cwd, cwd.name, cwd == b, fork_rev)
    (out / "sources.json").write_text(json.dumps(receipt, indent=2), "utf-8")
    return a, b


def validate(cwd):
    def cargo(action, *args):
        run(cwd, "cargo", action, "--locked", "-p", UI, *args)

    cargo("check", "--no-default-features")
    # Materialize the locked graph before the guard: a clean host may
    # not have the inactive target-specific crates in Cargo's cache.
    metadata = cwd / "target/metadata.json"
    metadata.write_text(run(cwd, "cargo", "metadata", "--locked", "--format-version", "1",
                            capture=True), "utf-8")
    run(cwd, "cargo", "run", "--locked", "-p", "ruviform-ui-test", "--bin",
        "gui-boundary-guard", "--", "--metadata", metadata)
    run(cwd, "cargo", "test", "--locked", "-p", "ruviform-ui-test", "--test", "driver_boundary")
    cargo("clippy", "--no-deps", "--all-targets", "--features", "gpui", "--", "-D", "warnings")
    cargo("test", "--features", "gpui-test", "--lib", "--test", "consumer_observation",
          "--test", "painted_bounds", "--test", "scenario_contract")
    run(cwd, "cargo", "test", "--locked", "-p", "ruviform-ui-test", "--test", "scenario_contract")
    cargo("test", "--features", "gpui-test uitest")
    cargo("test", "--features", "real-scenario", "--test", "real_window", "--no-run")
    cargo("build", "--features", "uitest", "--bin", "windowed_test_app")
    run(cwd, "cargo", "test", "--locked", "-p", DOCK, "--example", "compare_gpui_dock")
    for fmt in ("vst3", "clap"):
        run(cwd, "cargo", "run", "--locked", "-p", DOCK, "--features", "real-dock",
            "--bin", "plugin-dock-real-scenario", "--", "--format", fmt, "--blocked-probe",
            "--out", cwd / f"target/blocked-{fmt}.jsonl")


def windows_dock(a, b):
    # Build the DLLs and their L1 siblings just once. Building them in
    # separate directories can change even byte-identical source's digest.
    for fmt in ("vst3", "clap"):
        run(a, "cargo", "build", "--locked", "-p", f"ruviform-plugin-test-{fmt}",
            "--features", "l1-runner")
    for cwd in (a, b):
        run(cwd, "cargo", "build", "--locked", "-p", DOCK, "--features", "real-dock",
            "--bin", "plugin-dock-real-scenario")
    run(a, "cargo", "build", "--locked", "-p", DOCK, "--example", "compare_gpui_dock")
    src = a / "target/debug"
    dst = b / "target/debug"
    fixtures = {}
    for fmt in ("vst3", "clap"):
        for name in (f"ruviform_plugin_test_{fmt}.dll", f"ruviform-plugin-test-{fmt}-l1-runner.exe"):
            fixtures[name] = digest(src / name)
            shutil.copyfile(src / name, dst / name)
    out = a.parent / "measurements"
    out.mkdir()
    (out / "fixtures.json").write_text(json.dumps(fixtures, indent=2), "utf-8")
    failures = []
    for label, cwd in (("A1", a), ("B", b), ("A2", a)):
        bindir = cwd / "target/debug"
        (out / label).mkdir()
        for fmt in ("vst3", "clap"):
            for name, sha in fixtures.items():
                require(digest(bindir / name) == sha, f"fixture changed: {name}")
            dll = bindir / f"ruviform_plugin_test_{fmt}.dll"
            try:
                run(cwd, bindir / "plugin-dock-real-scenario.exe", "--format", fmt,
                    "--out", out / label / f"{fmt}.jsonl",
                    extra={"RUVIFORM_DOCK_COMPARE_UNASSISTED": "1",
                           "RUVIFORM_PLUGIN_DOCK_TEST_" + fmt.upper(): str(dll)})
            except subprocess.CalledProcessError:
                # Still collect A2 when B is blocked or fails.
                failures.append(f"{label}/{fmt}")
    run(a, src / "examples/compare_gpui_dock.exe", "compare", out / "A1", out / "B", out / "A2")
    require(not failures, f"lane process failed: {failures}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("new_path", type=Path)
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--fork", action="store_true",
                        help=f"test {FORK} at {FORK_REV} in B instead of the registry release")
    source.add_argument("--production", action="store_true",
                        help="audit the current checkout instead of replaying A/B")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--validate", action="store_true", help="run adapter checks, no OS input")
    mode.add_argument("--windows-dock", action="store_true",
                      help="validate B, then run A/B/A native screen and input probes")
    args = parser.parse_args()
    if args.windows_dock:
        require(not args.production, "native comparison requires historical A and B")
        require(sys.platform == "win32", "requires an interactive Windows desktop")
        for name in ("GPUI_DISABLE_DIRECT_COMPOSITION", "GPUI_SHADERS_DIR",
                     "RUVIFORM_L1_REAL_PLUGIN_DIR", "CARGO_BUILD_TARGET"):
            require(name not in os.environ, f"remove override: {name}")
    out = args.new_path.resolve()
    require(not out.is_relative_to(ROOT), "choose a new path outside the source checkout")
    for tool in ("cargo", "rustc"):
        require(run(ROOT, tool, "--version", capture=True).split()[1] == "1.100.0",
                f"use isolated {tool} 1.100.0")
    out.mkdir(parents=True)
    if args.production:
        lock = audit_graphs(out, ROOT, "production", True, PRODUCTION_REV)
        receipt = {"mode": "production", "lock": lock, "git": FORK, "rev": PRODUCTION_REV}
        (out / "sources.json").write_text(json.dumps(receipt, indent=2), "utf-8")
        if args.validate:
            validate(ROOT)
        print("Production checks passed; results in", out)
        return
    a, b = prepare(out, FORK_REV if args.fork else None)
    if args.validate or args.windows_dock:
        validate(b)
    if args.windows_dock:
        windows_dock(a, b)
    print("Historical comparison; results in", out)


if __name__ == "__main__":
    main()
