"""python -m unittest discover -s tools/gpui"""
import unittest
from pathlib import Path
from unittest.mock import patch
from tempfile import TemporaryDirectory

import candidate


class CandidateTests(unittest.TestCase):
    def test_no_feature_leak_or_fake_platform(self):
        win, linux, mac = candidate.TARGETS
        tree = "gpui v0.3.0|windows-manifest\ngpui_platform v0.3.0|x11,wayland,font-kit\n"
        d3d = "gpui_renderer_d3d11 v0.3.0|\n"
        with self.assertRaisesRegex(ValueError, "Win32_System_Threading"):
            candidate.feature_guard(tree + d3d, win, "real-scenario")
        d3d += "windows-sys v0.61.2|Win32_System_Threading\n"
        candidate.feature_guard("", linux, "")
        candidate.feature_guard(tree + d3d, win, "real-scenario")
        candidate.feature_guard(tree + "gpui_platform_linux v0.3.0|x11,wayland", linux, "uitest")
        candidate.feature_guard(tree + "gpui_platform_macos v0.3.0|font-kit", mac, "gpui")
        for data, target, profile in [
            (tree, win, ""),
            (tree, win, "gpui"),
            (tree + d3d, win, "gpui-test"),
            (tree + d3d + "gpui_platform_linux v0.3.0|x11,wayland", linux, "gpui"),
            (tree + d3d + "gpui_platform_macos v0.3.0|font-kit", mac, "uitest"),
            (tree + d3d + "gpui v0.3.0|test-support (*)", win, "real-scenario"),
            (tree + d3d + "gpui v0.3.0|screen-capture", win, "uitest"),
            (tree + d3d + "gpui_platform v0.3.0|multithreaded", win, "gpui"),
            (tree + "gpui_platform_linux v0.3.0|x11", linux, "gpui"),
            (tree + "gpui_platform_macos v0.3.0|default", mac, "gpui")
        ]:
            with self.subTest(profile=profile, target=target), self.assertRaises(ValueError):
                candidate.feature_guard(data, target, profile)

    def test_mixed_sources_or_wrong_hash_are_not_upstream(self):
        registry = "registry+https://github.com/rust-lang/crates.io-index"
        packages = [dict(name=name, version="0.3.0", source=registry, checksum=sha)
                    for name, sha in candidate.CHECKSUM.items()]
        candidate.lock_guard(packages, True)
        for change in (dict(version="0.2.2"), dict(source="git+mirror"), dict(checksum="bad")):
            with self.assertRaises(ValueError):
                candidate.lock_guard([dict(packages[0], **change), *packages[1:]], True)
        with self.assertRaises(ValueError):
            candidate.lock_guard(packages + packages[:1], True)
        with self.assertRaises(ValueError):
            candidate.lock_guard(packages, False)

    def test_trial_pins_both_optional_adapter_dependencies_only(self):
        manifest = ('gpui = { version = "=0.3.0", optional = true }\n'
                    'gpui_platform = { version = "=0.3.0", optional = true, '
                    'default-features = false, features = ["x11", "wayland", "font-kit"] }')
        rev = candidate.FORK_REV
        deps = candidate.tomllib.loads(candidate.pin_candidate(manifest, rev))
        self.assertEqual(set(deps), {"gpui", "gpui_platform"})
        for dep in deps.values():
            self.assertTrue(dep["optional"])
            self.assertEqual((dep["git"], dep["rev"], dep["version"]),
                             (candidate.FORK, rev, "=0.3.0"))
        self.assertFalse(deps["gpui_platform"]["default-features"])
        self.assertEqual(deps["gpui_platform"]["features"],
                         ["x11", "wayland", "font-kit", "native-child-windows"])
        for bad in ("", "0" * 40, "main", rev[:8], rev + "0", rev.upper(), rev + '"'):
            with self.subTest(bad=bad), self.assertRaisesRegex(ValueError, "full fork SHA"):
                candidate.pin_candidate(manifest, bad)
        with self.assertRaisesRegex(ValueError, "adapter manifest"):
            candidate.pin_candidate(manifest.replace("wayland", "other"), rev)

    def test_production_manifest_and_locked_family_match_the_fork(self):
        path = candidate.ROOT / "crates" / candidate.UI / "Cargo.toml"
        manifest = candidate.tomllib.loads(path.read_text("utf-8"))
        self.assertEqual(manifest["features"]["default"], [])
        for name in ("gpui", "gpui_platform"):
            dep = manifest["dependencies"][name]
            self.assertTrue(dep["optional"])
            self.assertIn("dep:" + name, manifest["features"]["gpui"])
            self.assertEqual((dep["git"], dep["rev"], dep["version"]),
                             (candidate.FORK, candidate.PRODUCTION_REV, "=0.3.0"))
        platform = manifest["dependencies"]["gpui_platform"]
        self.assertFalse(platform["default-features"])
        self.assertCountEqual(platform["features"], ["x11", "wayland", "font-kit", candidate.CHILD])
        lock = candidate.tomllib.loads((candidate.ROOT / "Cargo.lock").read_text("utf-8"))
        candidate.lock_guard(lock["package"], True, candidate.PRODUCTION_REV)

    def test_trial_requires_a_single_exact_fork_source_across_the_family(self):
        rev = "b2" * 20
        source = f"git+{candidate.FORK}?rev={rev}#{rev}"
        packages = [dict(name=name, version="0.3.0", source=source)
                    for name in (*candidate.CHECKSUM, "gpui_scheduler")]
        candidate.lock_guard(packages, True, rev)
        for bad in (source.replace("gpui-standalone", "gpui"), source[:-1] + "f",
                    "registry+https://github.com/rust-lang/crates.io-index", None):
            with self.subTest(bad=bad), self.assertRaisesRegex(ValueError, "gpui_scheduler"):
                candidate.lock_guard([*packages[:-1], dict(packages[-1], source=bad)], True, rev)
        with self.assertRaises(ValueError):
            candidate.lock_guard(packages[1:], True, rev)
        with self.assertRaises(ValueError):
            candidate.lock_guard(packages, True)

    def test_windows_fork_requires_the_manifest_owner_and_child_features(self):
        tree = ("gpui v0.3.0|windows-manifest\nwindows-sys v0.61.2|Win32_System_Threading\n"
                "gpui_platform v0.3.0|native-child-windows\n"
                "gpui_platform_windows v0.3.0|d3d11,native-child-windows\n"
                "gpui_renderer_d3d11 v0.3.0|native-child-windows")
        target = candidate.TARGETS[0]
        candidate.feature_guard(tree, target, "real-scenario", True)
        missing = tree.replace("windows-manifest", "")
        current = missing.replace("|d3d11,", "|windows-manifest,d3d11,")
        candidate.feature_guard(current, target, "real-scenario", True, production=True)
        for production, wrong_owner in ((True, tree), (False, current)):
            for invalid in (wrong_owner, missing):
                with self.subTest(production=production, tree=invalid), self.assertRaisesRegex(
                        ValueError, "missing manifest"):
                    candidate.feature_guard(invalid, target, "real-scenario", True,
                                            production=production)
        with self.assertRaises(ValueError):
            candidate.feature_guard(tree, target, "real-scenario")
        for line in (2, 3, 4):
            lines = tree.splitlines()
            lines[line] = lines[line].replace("native-child-windows", "")
            with self.subTest(line=line), self.assertRaises(ValueError):
                candidate.feature_guard("\n".join(lines), target, "real-scenario", True)

    def test_serial_unassisted_comparison_still_runs_a2_after_b_fails(self):
        with TemporaryDirectory() as tmp:
            out = Path(tmp) / "measurements"
            a, b = Path(tmp) / "A", Path(tmp) / "B"
            for cwd in (a, b):
                (cwd / "target/debug").mkdir(parents=True)
            for fmt in ("vst3", "clap"):
                for name in (f"ruviform_plugin_test_{fmt}.dll",
                             f"ruviform-plugin-test-{fmt}-l1-runner.exe"):
                    (a / "target/debug" / name).write_bytes(name.encode())
            seen = []

            def fake(cwd, cmd, *args, extra=None):
                if cmd == "cargo":
                    return
                if cmd.name == "compare_gpui_dock.exe":
                    self.assertEqual(args, ("compare", out / "A1", out / "B", out / "A2"))
                    seen.append("compare")
                    return
                self.assertEqual(cmd.name, "plugin-dock-real-scenario.exe")
                self.assertEqual(extra["RUVIFORM_DOCK_COMPARE_UNASSISTED"], "1")
                fmt, path = args[1], args[3]
                seen.append(path.parent.name + "/" + fmt)
                if cwd == b and fmt == "vst3":
                    raise candidate.subprocess.CalledProcessError(1, str(cmd))

            with patch.object(candidate, "run", fake), self.assertRaisesRegex(ValueError, "B/vst3"):
                candidate.windows_dock(a, b)
            self.assertEqual(seen, ["A1/vst3", "A1/clap", "B/vst3", "B/clap",
                                    "A2/vst3", "A2/clap", "compare"])
