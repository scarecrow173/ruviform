//! Issue #390 driver boundary guard — 正負 fixture による検証。
//!
//! 各 fixture は `fixtures/driver-lab/boundary/` 配下の独立
//! mini-workspace（path dep のみ・`--offline` で解決可能）。
//! guard が ruleset に従って依存グラフ + public signature を検査し、
//! 期待する finding code を出すことを検証する。

use std::path::{Path, PathBuf};

use cargo_metadata::MetadataCommand;
use ruviform_ui_test::driver_boundary::{self, GuardReport};

fn fixture_dir(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures/driver-lab/boundary")
        .join(rel)
}

fn run_guard(rel: &str) -> GuardReport {
    let dir = fixture_dir(rel);
    let ruleset =
        driver_boundary::load_ruleset(&dir.join("boundary.json")).expect("ruleset が読めること");
    let metadata = MetadataCommand::new()
        .manifest_path(dir.join("Cargo.toml"))
        .other_options(vec!["--offline".to_string()])
        .exec()
        .expect("cargo metadata が解決できること");
    driver_boundary::run(&ruleset, &metadata)
}

fn codes(report: &GuardReport) -> Vec<&'static str> {
    report
        .checks
        .iter()
        .flat_map(|c| c.findings.iter().map(|f| f.code))
        .collect()
}

fn check_findings<'a>(report: &'a GuardReport, check: &str) -> Vec<&'a driver_boundary::Finding> {
    report
        .checks
        .iter()
        .find(|c| c.id == check)
        .map_or_default(|c| c.findings.iter().collect())
}

/// positive: allowlisted adapter が optional+feature 経由で
/// forbidden dep を持ち、common は clean — verdict pass。
#[test]
fn positive_allowlisted_adapter_passes() {
    let report = run_guard("positive");
    assert_eq!(report.verdict, "pass", "findings: {:?}", codes(&report));
    for check in &report.checks {
        assert_eq!(
            check.status,
            "pass",
            "check {}: {:?}",
            check.id,
            check.findings.len()
        );
    }
}

/// negative: protected crate の direct forbidden dep 宣言。
#[test]
fn negative_direct_dep_detected() {
    let report = run_guard("negative/direct-dep");
    assert_eq!(report.verdict, "fail");
    let codes = codes(&report);
    assert!(codes.contains(&"forbidden-dep-direct"), "{codes:?}");
    // common -> gpui は非 optional 辺なので transitive でも検出。
    assert!(codes.contains(&"forbidden-dep-transitive"), "{codes:?}");
}

/// 実 ruleset では GPUI の分割 crate も backend 専用。Cargo の
/// package 名はハイフンとアンダースコアを区別し、依存側で別名を
/// 与えても宣言検査・解決グラフ検査のどちらにも実名を使う。
#[test]
fn live_ruleset_covers_gpui_package_families() {
    let ruleset = driver_boundary::load_ruleset(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/driver-lab/boundary.json"),
    )
    .expect("repo ruleset");
    let fixture = MetadataCommand::new()
        .manifest_path(fixture_dir("negative/direct-dep").join("Cargo.toml"))
        .other_options(vec!["--offline".to_string()])
        .exec()
        .expect("direct-dep fixture");

    // 既存の common → gpui の辺と opaque ID を保ち、実 package 名だけを
    // 差し替える。依存キー・resolve node の crate 名は gpui のまま。
    for (name, forbidden) in [
        ("gpui_platform", true),
        ("gpui_util", true),
        ("gpui-macros", true),
        ("gpui", true),
        ("gpuitools", false),
        ("client_gpui", false),
    ] {
        let mut metadata = fixture.clone();
        for pkg in &mut metadata.packages {
            if pkg.name == "gpui" {
                pkg.name = name.to_owned();
            }
            for dep in &mut pkg.dependencies {
                if dep.name == "gpui" && name != "gpui" {
                    dep.rename = Some("gpui".to_owned());
                    dep.name = name.to_owned();
                }
            }
        }
        let findings = driver_boundary::check_dep_graph(&ruleset, &metadata);
        for code in ["forbidden-dep-direct", "forbidden-dep-transitive"] {
            assert_eq!(
                findings
                    .iter()
                    .any(|f| f.package == "common" && f.code == code),
                forbidden,
                "{name}: {code}: {findings:?}"
            );
        }
    }
}

/// negative: 中間 crate 経由の transitive 到達（direct 宣言なし）。
#[test]
fn negative_transitive_dep_detected() {
    let report = run_guard("negative/transitive-dep");
    assert_eq!(report.verdict, "fail");
    let codes = codes(&report);
    assert!(codes.contains(&"forbidden-dep-transitive"), "{codes:?}");
    assert!(!codes.contains(&"forbidden-dep-direct"), "{codes:?}");
    let dep = check_findings(&report, "dep-graph");
    assert!(
        dep.iter()
            .any(|f| f.detail.contains("common -> middle -> gpui")),
        "witness path を含むこと: {dep:?}"
    );
}

/// negative: optional 辺のみ経由の conditional 到達。
#[test]
fn negative_conditional_dep_detected() {
    let report = run_guard("negative/conditional-dep");
    assert_eq!(report.verdict, "fail");
    let codes = codes(&report);
    assert!(codes.contains(&"forbidden-dep-conditional"), "{codes:?}");
    assert!(!codes.contains(&"forbidden-dep-transitive"), "{codes:?}");
}

/// negative: grant 外 feature による forbidden dep 有効化。
#[test]
fn negative_feature_leak_detected() {
    let report = run_guard("negative/feature-leak");
    assert_eq!(report.verdict, "fail");
    let dep = check_findings(&report, "dep-graph");
    assert!(
        dep.iter()
            .any(|f| f.code == "forbidden-dep-feature" && f.detail.contains("sneaky")),
        "{dep:?}"
    );
    // `dep:mygpui`（rename 後の dep key）は実 package 名 `gpui` へ
    // 解決して判定する — `dep:alias` の rename 迂回を見逃さない。
    assert!(
        dep.iter().any(|f| f.code == "forbidden-dep-feature"
            && f.detail.contains("forbidden dep `gpui`")),
        "rename 経由でも実名で検出されること: {dep:?}"
    );
    // `gpui` feature 自体は grant 済み — `sneaky` のみ違反。
    assert!(
        !dep.iter()
            .any(|f| f.code == "forbidden-dep-feature"
                && f.detail.contains("`gpui` が forbidden dep")),
        "{dep:?}"
    );
}

/// negative: allowlisted dep の非 optional 宣言。
#[test]
fn negative_not_optional_detected() {
    let report = run_guard("negative/not-optional");
    assert_eq!(report.verdict, "fail");
    let codes = codes(&report);
    assert!(codes.contains(&"forbidden-dep-not-optional"), "{codes:?}");
}

/// negative: dev-dependencies の forbidden 宣言も検出。
#[test]
fn negative_dev_dep_detected() {
    let report = run_guard("negative/dev-dep");
    assert_eq!(report.verdict, "fail");
    let dep = check_findings(&report, "dep-graph");
    assert!(
        dep.iter()
            .any(|f| f.code == "forbidden-dep-direct" && f.detail.contains("dev")),
        "dev-dep が kind=dev で検出されること: {dep:?}"
    );
}

/// negative: 公開 signature の forbidden path root 漏出。
/// dep 宣言なし（dep-graph は clean）でも signature 検査が検出する。
#[test]
fn negative_signature_leak_detected() {
    let report = run_guard("negative/signature-leak");
    assert_eq!(report.verdict, "fail");
    let dep = check_findings(&report, "dep-graph");
    assert!(dep.is_empty(), "dep 宣言違反なしのはず: {dep:?}");
    let sig = check_findings(&report, "signature");
    // pub fn 戻り型 / pub field / re-export trait bound / impl
    // method / pub type への forbidden trait impl header。
    for needle in [
        "gpui::Entity",
        "tao::Size",
        "wry::Into",
        "impl Pub",
        "gpui::Render",
    ] {
        assert!(
            sig.iter().any(|f| f.detail.contains(needle)),
            "`{needle}` を含む finding が必要: {sig:?}"
        );
    }
    // private type への impl は public API でないため検出しない。
    assert!(
        !sig.iter().any(|f| f.detail.contains("impl Priv")),
        "private type impl は対象外: {sig:?}"
    );
}

/// negative: dep.features による adapter toolkit feature 起動 +
/// composition-root なしの adapter 依存。optional・dev・feature 表
/// `adapter/f` 経由の迂回も検出する（H1/H2）。
#[test]
fn negative_adapter_feature_activation_detected() {
    let report = run_guard("negative/adapter-feature");
    assert_eq!(report.verdict, "fail");
    let codes = codes(&report);
    assert!(
        codes.contains(&"forbidden-dep-adapter-feature"),
        "{codes:?}"
    );
    let dep = check_findings(&report, "dep-graph");
    // normal dep（common）+ optional dep（common2）+ dev-dep
    // （common2）の 3 経路全てで adapter-consumer が出る。
    for pkg in ["common", "common2"] {
        assert!(
            dep.iter()
                .any(|f| f.code == "adapter-consumer" && f.package == pkg),
            "{pkg} の adapter-consumer finding が必要: {dep:?}"
        );
    }
    assert!(
        dep.iter().any(|f| f.code == "adapter-consumer"
            && f.package == "common2"
            && f.detail.contains("optional=true")),
        "optional 宣言の adapter-consumer: {dep:?}"
    );
    assert!(
        dep.iter().any(|f| f.code == "adapter-consumer"
            && f.package == "common2"
            && f.detail.contains("dev")),
        "dev-dep の adapter-consumer: {dep:?}"
    );
    // feature 表 `adapter/gpui` 値による toolkit feature 起動。
    assert!(
        dep.iter().any(|f| f.code == "forbidden-dep-adapter-feature"
            && f.detail.contains("adapter/gpui")),
        "feature 表経由の起動: {dep:?}"
    );
}

/// Common Core / Theme を名指しで pin する（存在・allowlist 非例外）。
/// 欠落と allowlist 例外の両方を finding として検出できることも確認する。
#[test]
fn protected_packages_are_pinned_by_name() {
    let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("workspace root");
    let mut ruleset = driver_boundary::load_ruleset(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/driver-lab/boundary.json"),
    )
    .expect("repo ruleset");
    let metadata = MetadataCommand::new()
        .manifest_path(workspace_root.join("Cargo.toml"))
        .exec()
        .expect("workspace cargo metadata");

    assert!(
        driver_boundary::check_ruleset(&ruleset, &metadata).is_empty(),
        "live ruleset は protectedPackages を満たすこと"
    );

    ruleset
        .protected_packages
        .push("ruviform-missing-core".to_owned());
    ruleset
        .protected_packages
        .push("ruviform-ui-gpui".to_owned());
    let codes: Vec<&str> = driver_boundary::check_ruleset(&ruleset, &metadata)
        .iter()
        .map(|f| f.code)
        .collect();
    assert!(codes.contains(&"protected-missing"), "{codes:?}");
    assert!(codes.contains(&"protected-allowlisted"), "{codes:?}");
}

/// live workspace 自体が ruleset を pass すること（UI-DVR-01 の
/// driverless build 証拠の片側。`check-ui-driver-boundary` task の
/// 実実行と同一検査）。
#[test]
fn live_workspace_passes_boundary() {
    let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("workspace root");
    let ruleset = driver_boundary::load_ruleset(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/driver-lab/boundary.json"),
    )
    .expect("repo ruleset");
    let metadata = MetadataCommand::new()
        .manifest_path(workspace_root.join("Cargo.toml"))
        .exec()
        .expect("workspace cargo metadata");
    let report = driver_boundary::run(&ruleset, &metadata);
    assert_eq!(
        report.verdict, "pass",
        "live workspace が boundary ruleset を pass すること: {:?}",
        report.checks
    );
}

/// The live workspace and grants have both retired the legacy adapter.
/// Check declarations too: optional dependencies (including aliases)
/// can disappear from the default resolved graph while still being usable.
#[test]
fn webview_is_retired_even_when_optional() {
    const LEGACY: &str = "ruviform-ui-webview";
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let rules =
        driver_boundary::load_ruleset(&root.join("fixtures/driver-lab/boundary.json")).unwrap();
    let meta = MetadataCommand::new()
        .manifest_path(root.join("../../Cargo.toml"))
        .no_deps()
        .other_options(vec!["--locked".into()])
        .exec()
        .expect("workspace metadata");
    assert!(!rules.allowlist.iter().any(|entry| entry.package == LEGACY));
    for dep in ["wry", "tao"] {
        assert!(rules.forbidden_dep_roots.iter().any(|root| root == dep));
        assert!(rules.forbidden_path_roots.iter().any(|root| root == dep));
    }
    for package in meta.workspace_packages() {
        assert_ne!(package.name, LEGACY);
        assert!(
            !package.features.contains_key("webview"),
            "{}",
            package.name
        );
        for dep in &package.dependencies {
            assert!(
                !matches!(dep.name.as_str(), LEGACY | "wry" | "tao"),
                "{} still declares {}",
                package.name,
                dep.name
            );
        }
    }
    assert_eq!(driver_boundary::run(&rules, &meta).verdict, "pass");
}

/// Keep testing removal ordering on the positive fixture (#465).
#[test]
fn adapter_removal_must_retire_its_exact_grant_atomically() {
    let root = fixture_dir("positive");
    let mut rules = driver_boundary::load_ruleset(&root.join("boundary.json")).unwrap();
    let mut meta = MetadataCommand::new()
        .manifest_path(root.join("Cargo.toml"))
        .no_deps()
        .other_options(vec!["--offline".into()])
        .exec()
        .expect("fixture metadata");
    assert_eq!(driver_boundary::run(&rules, &meta).verdict, "pass");
    let id = meta
        .workspace_packages()
        .into_iter()
        .find(|pkg| pkg.name == "adapter")
        .unwrap()
        .id
        .clone();
    meta.workspace_members.retain(|member| member != &id);
    meta.packages.retain(|pkg| pkg.id != id);
    let orphan = driver_boundary::run(&rules, &meta);
    assert_eq!(orphan.verdict, "fail");
    assert_eq!(codes(&orphan), ["allowlist-missing"]);
    rules.allowlist.retain(|entry| entry.package != "adapter");
    assert_eq!(driver_boundary::run(&rules, &meta).verdict, "pass");
}

/// #1680: permit the exact opt-in readback path, not a new production
/// route into the test stack. Work on metadata copies, not manifests.
#[test]
fn offscreen_permission_is_scoped_to_the_test_feature() {
    const ADAPTER: &str = "ruviform-ui-gpui";
    const OFFSCREEN: &str = "gpui-offscreen-test";
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut rules =
        driver_boundary::load_ruleset(&root.join("fixtures/driver-lab/boundary.json")).unwrap();
    let mut meta = MetadataCommand::new()
        .manifest_path(root.join("../../Cargo.toml"))
        .no_deps()
        .other_options(vec!["--locked".into()])
        .exec()
        .unwrap();
    let check = |rules: &driver_boundary::Ruleset, meta: &cargo_metadata::Metadata, name: &str| {
        let hits: Vec<_> = driver_boundary::check_dep_graph(rules, meta)
            .into_iter()
            .filter(|f| {
                f.package == ADAPTER
                    && f.code == "forbidden-dep-feature"
                    && f.detail.contains(&format!("`{name}`"))
            })
            .collect();
        for dependency in ["gpui", "gpui_platform", "raw-window-handle"] {
            assert!(
                hits.iter()
                    .any(|f| f.detail.contains(&format!("`{dependency}`"))),
                "{name} → {dependency}: {hits:?}"
            );
        }
    };
    let adapter = meta
        .packages
        .iter_mut()
        .find(|p| p.name == ADAPTER)
        .unwrap();
    assert_eq!(adapter.features["default"], Vec::<String>::new());
    for name in ["default", "production-alias"] {
        adapter
            .features
            .insert(name.to_owned(), vec![OFFSCREEN.into()]);
    }
    check(&rules, &meta, "default");
    check(&rules, &meta, "production-alias");
    rules
        .allowlist
        .iter_mut()
        .find(|g| g.package == ADAPTER)
        .unwrap()
        .via_features
        .retain(|f| f != OFFSCREEN);
    check(&rules, &meta, OFFSCREEN);
}
