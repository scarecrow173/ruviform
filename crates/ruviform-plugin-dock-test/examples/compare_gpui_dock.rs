//! Read-only screen-evidence gate for #1406. No feature flips, captures,
//! fallback to child DC, or mutation of the production pin.
//! ```text
//! cargo run --locked -p ruviform-plugin-dock-test --example compare_gpui_dock --
//! audit VST3.jsonl CLAP.jsonl  |  compare A1_DIR B_DIR A2_DIR
//! ```
//! Each directory contains vst3.jsonl + clap.jsonl in that order. Run both
//! native lanes with `RUVIFORM_DOCK_COMPARE_UNASSISTED=1` for comparison.
//! `real-dcomp-rasterfix` counts as an A control only when its hit test is
//! the editor child and the bounded read-only baseline wait confirms two
//! consecutive screen samples. A matching result only covers these catalog
//! rows. It never proves equal GPU/display sessions, pristine source,
//! fresh builds, the origin of each measurement, adapter/link readiness
//! or approval to migrate.
#[allow(dead_code)]
#[path = "../src/real_catalog.rs"]
mod real_catalog;

use real_catalog::{CLAP_RUN_ID, REAL_CATALOG, REAL_CLAP_CATALOG, RUN_ID, RealCatalogRow};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    process::ExitCode,
};

type Result<T> = std::result::Result<T, String>;
fn require(ok: bool, what: &str) -> Result<()> {
    if ok { Ok(()) } else { Err(what.to_owned()) }
}
fn digest(value: &Value, len: usize) -> Result<&str> {
    value
        .as_str()
        .filter(|v| {
            v.len() == len
                && v.bytes().all(|b| b.is_ascii_hexdigit())
                && !v.bytes().all(|b| b == b'0')
        })
        .ok_or_else(|| "missing or invalid digest".to_owned())
}
#[derive(Debug, PartialEq, Eq)]
struct Context {
    sha: String,
    arch: String,
    scale: u64,
    adapters: Value,
}
#[derive(Debug)]
struct Lane {
    context: Context,
    artifact: String,
    evidence: [u8; 32],
    geometry: Value,
    assisted: bool,
    idle: Option<[u64; 3]>,
}

fn step<'a>(observed: &'a Value, name: &str) -> Result<&'a Value> {
    let mut steps = observed["steps"]
        .as_array()
        .ok_or("missing steps")?
        .iter()
        .filter(|s| s["step"] == name);
    let m = steps.next().ok_or_else(|| format!("missing {name}"))?;
    require(steps.next().is_none(), &format!("duplicate {name}"))?;
    Ok(m)
}
fn redock(observed: &Value, clap: bool) -> Result<()> {
    let effect = step(observed, "editor_redock_effect")?;
    let (pre, post) = if clap {
        for expected in [
            "editor_redock_refusal",
            "begin_session_gen2",
            "editor_redock_reopen",
        ] {
            require(
                step(observed, expected)?["verdict"] == "pass",
                "missing refusal/recovery",
            )?;
        }
        ("pre_hwnds", "post_hwnds")
    } else {
        ("pre_titles", "post_titles")
    };
    let old = effect[pre].as_array().ok_or("missing old generation")?;
    let new = effect[post].as_array().ok_or("missing new generation")?;
    let valid = |id: &Value| {
        if clap {
            id.as_u64().is_some_and(|id| id != 0)
        } else {
            id.as_str().is_some_and(|name| !name.is_empty())
        }
    };
    require(
        effect["verdict"] == "pass"
            && !old.is_empty()
            && !new.is_empty()
            && old.iter().chain(new).all(valid)
            && old.iter().all(|id| !new.contains(id)),
        "missing or surviving old editor generation",
    )?;
    let detached = step(observed, "child_hwnd_detached")?;
    require(
        detached["verdict"] == "pass"
            && detached["children"].as_array().is_some_and(|children| {
                !children.is_empty() && children.iter().all(|c| c["destroyed"] == true)
            }),
        "child still attached",
    )
}

fn idle_measured(observed: &Value, color: &str) -> Result<Option<[u64; 3]>> {
    let records = observed["steps"]
        .as_array()
        .ok_or("missing visibility steps")?
        .iter()
        .filter(|s| s["step"] == "idle_screen")
        .collect::<Vec<_>>();
    if records.is_empty() {
        return Ok(None);
    }
    require(
        records.len() == 3,
        "expected exactly three idle measurements",
    )?;
    let mut areas = [0; 3];
    for (i, (row, phase)) in records
        .into_iter()
        .zip(["before", "hidden", "shown"])
        .enumerate()
    {
        require(
            row["phase"] == phase
                && row["color"] == color
                && row["backend"] == "win32-bitblt-screen"
                && row["verdict"] == "pass",
            "wrong, failed or blocked idle phase",
        )?;
        let area = row["area"]
            .as_u64()
            .filter(|n| *n > 0)
            .ok_or("empty idle rectangle")?;
        areas[i] = area;
        let count = row["inside"]
            .as_u64()
            .filter(|n| *n <= area)
            .ok_or("invalid idle screen count")?;
        let attempts = row["attempts"]
            .as_u64()
            .filter(|n| (2..=16).contains(n))
            .ok_or("idle attempt count outside bound")?;
        require(
            row["consecutive"]
                .as_u64()
                .is_some_and(|n| (2..=attempts).contains(&n))
                && row["outside"] == 0,
            "unstable or spilled screen pixels",
        )?;
        if phase == "hidden" {
            require(
                area == areas[0] && count == 0,
                "stale pixels in the old editor rectangle",
            )?;
        } else {
            require(count >= area.div_ceil(2), "insufficient visible pixels")?;
        }
    }
    Ok(Some(areas))
}

fn unassisted(observed: &Value, steps: &[Value]) -> bool {
    let Ok(mode) = step(observed, "deocclusion_unassisted") else {
        return false;
    };
    let Ok(style) = step(observed, "occlusion_exstyle") else {
        return false;
    };
    mode["mutation"] == false
        && mode["root"] == style["root"]
        && mode["root"].as_u64().is_some_and(|root| root != 0)
        && style["exstyle"]["topmost"] == false
        && style["exstyle"]["layered"] == false
        && !steps.iter().any(|s| {
            s["step"]
                .as_str()
                .is_some_and(|name| name.starts_with("deocclusion_apply_"))
        })
}
fn screen(observed: &Value, color: &str) -> Result<()> {
    let summary = &observed["screen_pixels"];
    require(
        summary[format!("{color}_observed")] == true,
        "missing screen observation",
    )?;
    let sample = step(observed, "screen_pixels")?;
    let hit = step(observed, "occlusion_hit_test")?;
    require(
        sample["hwnd"].as_u64().is_some_and(|n| n != 0)
            && hit["hwnd"] == sample["hwnd"]
            && hit["points"].as_array().is_some_and(|pts| {
                !pts.is_empty() && pts.iter().all(|p| p["hwnd"] == sample["hwnd"])
            }),
        "screen occluded or hit test missing",
    )?;
    require(
        sample["backend"] == "win32-bitblt-screen" && sample["verdict"] == "pass",
        "not a passing screen capture",
    )?;
    digest(&sample["capture_sha256"], 64)?;
    let total = sample["total_pixels"]
        .as_u64()
        .filter(|n| *n > 0)
        .ok_or("empty raster")?;
    let size = sample["width"]
        .as_u64()
        .zip(sample["height"].as_u64())
        .and_then(|(w, h)| w.checked_mul(h));
    require(size == Some(total), "inconsistent raster dimensions")?;
    let hits = sample[format!("{color}_pixels")]
        .as_u64()
        .filter(|n| *n <= total)
        .ok_or("invalid pixel count")?;
    let actual = f64::from(u32::try_from(hits).map_err(|_| "pixel count overflow")?)
        / f64::from(u32::try_from(total).map_err(|_| "raster too large")?);
    let fraction = sample[format!("{color}_fraction")]
        .as_f64()
        .ok_or("missing fraction")?;
    require(
        sample["threshold"] == 0.5 && actual >= 0.5 && (actual - fraction).abs() < 1e-9,
        "screen color below threshold or inconsistent count",
    )
}
fn oracle(case: &str, observed: &Value) -> Result<()> {
    match case {
        "real-editor-redock" => redock(observed, false),
        "real-clap-editor-redock" => redock(observed, true),
        "real-dcomp-pixel" => screen(observed, "green"),
        "real-clap-dcomp-pixel" => screen(observed, "blue"),
        "real-dcomp-rasterfix" => {
            let raster = &observed["rasterfix_oracle"];
            let baseline = raster["screen_green"]["baseline"]
                .as_f64()
                .ok_or("missing raster baseline fraction")?;
            require(
                raster["fix_arm"] == "baseline"
                    && raster["screen_green_threshold"] == 0.5
                    && (0.5..=1.).contains(&baseline),
                "unassisted raster baseline missing",
            )?;
            let initial = step(observed, "rf_observe_baseline")?;
            let child = initial["hwnd"]
                .as_u64()
                .filter(|hwnd| *hwnd != 0)
                .ok_or("missing raster baseline child hwnd")?;
            require(
                initial["hits"].as_array().is_some_and(|hits| {
                    !hits.is_empty() && hits.iter().all(|hit| hit["hwnd"] == child)
                }),
                "raster baseline hit test is not the editor child",
            )?;
            let wait = step(observed, "rf_baseline_wait")?;
            let attempts = wait["attempts"]
                .as_u64()
                .ok_or("missing raster baseline wait attempts")?;
            let fractions = wait["fractions"]
                .as_array()
                .ok_or("missing raster baseline sample series")?;
            let final_fraction = fractions
                .last()
                .and_then(Value::as_f64)
                .ok_or("missing final raster baseline sample")?;
            require(
                wait["ready"] == true
                    && wait["max_attempts"] == 48
                    && wait["interval_ms"] == 25
                    && wait["deadline_ms"] == 1200
                    && wait["confirmed_samples"] == 2
                    && wait["consecutive"].as_u64().is_some_and(|n| n >= 2)
                    && (2..=48).contains(&attempts)
                    && fractions.len() as u64 == attempts
                    && (final_fraction - baseline).abs() < 1e-9,
                "raster baseline was not bounded first-frame evidence",
            )
        }
        _ => Ok(()),
    }
}
fn validate_case(row: &Value, decl: &RealCatalogRow, run: &str, context: &Context) -> Result<()> {
    let env = &row["environment"];
    require(
        row["type"] == "case"
            && row["run_id"] == run
            && row["scenario"] == decl.scenario
            && row["driver"] == "real-os",
        "wrong identity or driver",
    )?;
    require(
        env["environment_kind"] == "real-window"
            && env["os"] == "windows"
            && env["arch"] == context.arch
            && env["repo_sha"] == context.sha,
        "mixed or simulated environment",
    )?;
    require(
        env["scale_factor"].as_f64().map(f64::to_bits) == Some(context.scale)
            && env
                .get("gpui_disable_direct_composition")
                .is_some_and(Value::is_null),
        "mixed scale or missing/overridden DComp state",
    )?;
    require(
        row["verdict"] == "pass",
        "not a pass (blocked, unsupported, failed or absent)",
    )?;
    require(
        env["display_adapters"] == context.adapters
            && context.adapters["supported"] == true
            && context.adapters["truncated"] == false
            && context.adapters["adapters"]
                .as_array()
                .is_some_and(|a| !a.is_empty()),
        "missing or mixed display inventory",
    )?;
    let required = json!(decl.required);
    let asserted = row["required"].as_array().ok_or("missing required list")?;
    let caps = row["capabilities"]
        .as_array()
        .ok_or("missing capabilities")?;
    require(
        asserted.len() == decl.required.len()
            && required.as_array().is_some_and(|r| {
                r.iter()
                    .all(|cap| asserted.contains(cap) && caps.contains(cap))
            }),
        "missing required capabilities",
    )?;
    oracle(decl.case, &row["observed"])
}
fn lane(data: &str, run: &str, catalog: &[RealCatalogRow]) -> Result<Lane> {
    let mut lines = data.lines().enumerate().map(|(n, line)| {
        serde_json::from_str::<Value>(line).map_err(|e| format!("line {}: {e}", n + 1))
    });
    let header = lines.next().ok_or("missing header")??;
    require(
        header["type"] == "run"
            && header["run_id"] == run
            && header["os"] == "windows"
            && header["lane"] == "test-ui-plugin-dock-real",
        "wrong run/OS/lane",
    )?;
    let sha = digest(&header["repo"]["sha"], 40)?;
    let arch = header["arch"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("missing arch")?;
    let mut pending = catalog.iter().map(|d| d.case).collect::<BTreeSet<_>>();
    require(pending.len() == catalog.len(), "duplicate catalog identity")?;
    let mut context = None;
    let mut artifact = None;
    let mut geometry = Value::Null;
    let mut assisted = false;
    let mut idle = None;
    // Re-exporting a ledger with CRLF, shuffled rows or a fresh run note
    // cannot turn the same observations into an independent capture.
    let mut observations = BTreeMap::new();
    for item in lines {
        let row = item?;
        let case = row["case"].as_str().ok_or("missing case")?;
        let decl = catalog
            .iter()
            .find(|d| d.case == case)
            .ok_or_else(|| format!("unknown case: {case}"))?;
        require(pending.remove(case), &format!("duplicate case: {case}"))?;
        let env = &row["environment"];
        let scale = env["scale_factor"]
            .as_f64()
            .filter(|n| *n > 0. && n.is_finite())
            .ok_or_else(|| format!("{case}: no real scale"))?;
        let ctx = context.get_or_insert_with(|| Context {
            sha: sha.into(),
            arch: arch.into(),
            scale: scale.to_bits(),
            adapters: env["display_adapters"].clone(),
        });
        validate_case(&row, decl, run, ctx).map_err(|err| format!("{case}: {err}"))?;
        if matches!(
            case,
            "real-editor-visibility" | "real-clap-editor-visibility"
        ) {
            idle = idle_measured(
                &row["observed"],
                if run == RUN_ID { "green" } else { "blue" },
            )
            .map_err(|e| format!("{case}: {e}"))?;
        }
        if case.ends_with("dcomp-pixel") {
            geometry = env["window_identities"][0]["geometry"].clone();
            require(
                geometry["width"].as_f64().is_some_and(|w| w > 0.)
                    && geometry["height"].as_f64().is_some_and(|h| h > 0.)
                    && geometry["scale_factor"].as_f64() == Some(scale),
                "missing pixel window placement",
            )?;
            let steps = row["observed"]["steps"].as_array().ok_or("missing steps")?;
            assisted = !unassisted(&row["observed"], steps);
        }
        // Non-editor probes may omit the fixture. Never silently mix
        // another binary into resize, redock, input or visibility rows.
        if case.contains("-editor-")
            || case.contains("-dcomp-")
            || env.get("plugin_artifact").is_some()
        {
            let fixture = &env["plugin_artifact"];
            let id = digest(&fixture["sha256"], 64)?;
            require(
                fixture["name"] == "test_editor"
                    && artifact.get_or_insert_with(|| id.to_string()) == id,
                "wrong/mixed editor binary",
            )?;
        }
        let mut observation = row["observed"].clone();
        observation.sort_all_objects();
        let bytes = serde_json::to_vec(&observation).map_err(|err| err.to_string())?;
        observations.insert(decl.case, Sha256::digest(bytes));
    }
    let mut evidence = Sha256::new();
    evidence.update(run.as_bytes());
    for hash in observations.values() {
        evidence.update(hash);
    }
    require(pending.is_empty(), &format!("missing cases: {pending:?}"))?;
    Ok(Lane {
        context: context.ok_or("empty lane")?,
        artifact: artifact.ok_or("missing editor")?,
        evidence: evidence.finalize().into(),
        geometry,
        assisted,
        idle,
    })
}

#[derive(Debug)]
struct Pair {
    vst: Lane,
    clap: Lane,
}
impl Pair {
    fn read(vst: &Path, clap: &Path) -> Result<Self> {
        let read = |p: &Path| fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()));
        let vst = lane(&read(vst)?, RUN_ID, REAL_CATALOG).map_err(|e| format!("VST3: {e}"))?;
        let clap =
            lane(&read(clap)?, CLAP_RUN_ID, REAL_CLAP_CATALOG).map_err(|e| format!("CLAP: {e}"))?;
        require(
            vst.context == clap.context,
            "different RF commits, architecture or DPI across formats",
        )?;
        Ok(Self { vst, clap })
    }
    fn dir(dir: &str) -> Result<Self> {
        let p = Path::new(dir);
        Self::read(&p.join("vst3.jsonl"), &p.join("clap.jsonl"))
    }
    fn same_inputs(&self, other: &Self) -> bool {
        self.vst.context == other.vst.context
            && self.vst.geometry == other.vst.geometry
            && self.clap.geometry == other.clap.geometry
            && self.vst.idle == other.vst.idle
            && self.clap.idle == other.clap.idle
            && self.vst.artifact == other.vst.artifact
            && self.clap.artifact == other.clap.artifact
    }
}
fn compare(a1: Result<Pair>, b: Result<Pair>, a2: Result<Pair>) -> Result<&'static str> {
    let a1 = a1.map_err(|e| format!("inconclusive A1: {e}"))?;
    let a2 = a2.map_err(|e| format!("inconclusive A2: {e}"))?;
    require(a1.same_inputs(&a2), "inconclusive: baseline inputs changed")?;
    let b = b.map_err(|e| format!("B not established: {e}"))?;
    require(a1.same_inputs(&b), "inconclusive: candidate inputs differ")?;
    require(
        [&a1, &b, &a2]
            .iter()
            .all(|p| !p.vst.assisted && !p.clap.assisted),
        "topmost or layered intervention; not an unassisted comparison",
    )?;
    require(
        [&a1, &b, &a2]
            .iter()
            .all(|p| p.vst.idle.is_some() && p.clap.idle.is_some()),
        "idle hide/show measurements missing",
    )?;
    let distinct = [&a1, &b, &a2]
        .into_iter()
        .flat_map(|p| [p.vst.evidence, p.clap.evidence])
        .collect::<BTreeSet<_>>();
    require(
        distinct.len() == 6,
        "reused ledger; independent runs required",
    )?;
    Ok("catalog_screen_match_only")
}
fn run(args: &[String]) -> Result<&'static str> {
    match args {
        [cmd, vst, clap] if cmd == "audit" => {
            let pair = Pair::read(Path::new(vst), Path::new(clap))?;
            if pair.vst.assisted || pair.clap.assisted {
                return Ok("single_pair_only_assisted_not_migration_evidence");
            }
            Ok("single_pair_only")
        }
        [cmd, a1, b, a2] if cmd == "compare" => compare(Pair::dir(a1), Pair::dir(b), Pair::dir(a2)),
        _ => Err("expected audit VST3.jsonl CLAP.jsonl or compare A1_DIR B_DIR A2_DIR".into()),
    }
}
fn main() -> ExitCode {
    let outcome = run(&std::env::args().skip(1).collect::<Vec<_>>());
    let code = if outcome.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    };
    println!(
        "{}",
        json!({"catalog":outcome.as_ref().ok(),"problem":outcome.as_ref().err(),"pin":"not-evaluated","windows_executed_by_this_tool":false,"vst3_expected":REAL_CATALOG.len(),"clap_expected":REAL_CLAP_CATALOG.len()})
    );
    code
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rows(run: &str, catalog: &[RealCatalogRow], nonce: &str) -> Vec<Value> {
        let sha = "a".repeat(40);
        let mut out = vec![
            json!({"type":"run","run_id":run,"os":"windows","lane":"test-ui-plugin-dock-real","repo":{"sha":sha},"arch":"x86_64"}),
        ];
        for d in catalog {
            let color = if d.case.starts_with("real-clap-") {
                "blue"
            } else {
                "green"
            };
            let mut observed = json!({
                "measurement_nonce":nonce,
                "screen_pixels":{(format!("{color}_observed")):true},
                "steps":[
                    {"step":"occlusion_hit_test","hwnd":9,"points":[{"hwnd":9}]},
                    {"step":"editor_redock_effect","verdict":"pass","pre_titles":["old"],"post_titles":["new"],"pre_hwnds":[1],"post_hwnds":[2]},
                    {"step":"child_hwnd_detached","verdict":"pass","children":[{"destroyed":true}]},
                    {"step":"editor_redock_refusal","verdict":"pass"},{"step":"begin_session_gen2","verdict":"pass"},{"step":"editor_redock_reopen","verdict":"pass"},
                    {"step":"screen_pixels","hwnd":9,"backend":"win32-bitblt-screen","verdict":"pass","width":2,"height":2,"total_pixels":4,"capture_sha256":"b".repeat(64),"threshold":0.5,(format!("{color}_pixels")):3,(format!("{color}_fraction")):0.75},
                    {"step":"deocclusion_unassisted","root":11,"mutation":false},
                    {"step":"occlusion_exstyle","root":11,"exstyle":{"topmost":false,"layered":false}},
                    {"step":"rf_observe_baseline","hwnd":9,"root":11,"hits":[{"x":1,"y":1,"hwnd":9,"role":"editor_child"}]},
                    {"step":"rf_baseline_wait","verdict":"note","ready":true,"attempts":2,"max_attempts":48,"interval_ms":25,"deadline_ms":1200,"confirmed_samples":2,"consecutive":2,"fractions":[0.75,0.75],"elapsed_ms":25}],
                "rasterfix_oracle":{"fix_arm":"baseline","screen_green_threshold":0.5,"screen_green":{"baseline":0.75}}
            });
            if d.case.ends_with("editor-visibility") {
                observed["steps"]=json!(["before","hidden","shown"].map(|phase|json!({"step":"idle_screen","phase":phase,"color":color,"backend":"win32-bitblt-screen","verdict":"pass","attempts":2,"consecutive":2,"area":4,"inside":if phase=="hidden"{0}else{3},"outside":0})));
            }
            out.push(json!({"type":"case","case":d.case,"run_id":run,"scenario":d.scenario,"driver":"real-os","verdict":"pass","observed":observed,"required":d.required,"capabilities":d.required,
            "environment":{"gpui_disable_direct_composition":null,"display_adapters":{"supported":true,"truncated":false,"adapters":["fixture"]},"window_identities":[{"geometry":{"width":2,"height":2,"scale_factor":1.0}}],"os":"windows","arch":"x86_64","repo_sha":sha,"scale_factor":1.0,"environment_kind":"real-window","plugin_artifact":{"sha256":"c".repeat(64),"name":"test_editor"}}}));
        }
        out
    }
    fn encode(rows: &[Value]) -> String {
        rows.iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    }
    fn vst(rows: &[Value]) -> Result<Lane> {
        lane(&encode(rows), RUN_ID, REAL_CATALOG)
    }
    fn pair(nonce: &str) -> Result<Pair> {
        let vst = vst(&rows(RUN_ID, REAL_CATALOG, nonce))?;
        let clap = lane(
            &encode(&rows(CLAP_RUN_ID, REAL_CLAP_CATALOG, nonce)),
            CLAP_RUN_ID,
            REAL_CLAP_CATALOG,
        )?;
        Ok(Pair { vst, clap })
    }
    #[test]
    fn require_complete_unique_catalog_and_real_environment() {
        let base = rows(RUN_ID, REAL_CATALOG, "a");
        assert!(vst(&base).is_ok());
        assert!(vst(&base[0..base.len() - 1]).is_err());
        let mut extra = base.clone();
        extra.push(base[1].clone());
        assert!(vst(&extra).is_err());
        for (path, value) in [
            ("/case", json!("unexpected")),
            ("/environment/environment_kind", json!("mock")),
            ("/driver", json!("fake")),
            ("/environment/scale_factor", json!(2)),
            ("/environment/repo_sha", json!("f".repeat(40))),
            ("/environment/gpui_disable_direct_composition", json!("1")),
            ("/verdict", json!("unsupported")),
            ("/verdict", json!("not_run")),
            ("/verdict", json!("blocked")),
        ] {
            let mut altered = base.clone();
            if path == "/environment/gpui_disable_direct_composition" {
                altered[1]["environment"]["gpui_disable_direct_composition"] = value;
            } else {
                *altered[1].pointer_mut(path).unwrap() = value;
            }
            assert!(vst(&altered).is_err(), "{path}");
        }
    }
    #[test]
    fn screen_cannot_be_substituted_by_dc_or_rescue() {
        let base = rows(RUN_ID, REAL_CATALOG, "b");
        for (case, path, v) in [
            (
                "real-dcomp-pixel",
                "/screen_pixels/green_observed",
                json!(false),
            ),
            (
                "real-dcomp-pixel",
                "/steps/6/backend",
                json!("win32-windowdc"),
            ),
            ("real-dcomp-pixel", "/steps/6/green_pixels", json!(0)),
            ("real-dcomp-pixel", "/steps/6/green_fraction", json!(0.)),
            (
                "real-dcomp-rasterfix",
                "/rasterfix_oracle/fix_arm",
                json!("reparent"),
            ),
            (
                "real-dcomp-rasterfix",
                "/rasterfix_oracle/screen_green/baseline",
                json!(0.49),
            ),
            ("real-dcomp-rasterfix", "/steps/9/hits/0/hwnd", json!(99)),
            ("real-dcomp-rasterfix", "/steps/10/ready", json!(false)),
            ("real-dcomp-rasterfix", "/steps/10/attempts", json!(1)),
            (
                "real-dcomp-rasterfix",
                "/steps/10/fractions",
                json!([0.75, 0.0]),
            ),
        ] {
            let mut changed = base.clone();
            let row = changed.iter_mut().find(|r| r["case"] == case).unwrap();
            *row["observed"].pointer_mut(path).unwrap() = v;
            assert!(vst(&changed).is_err(), "{case} {path}");
        }
        let mut stale = base.clone();
        let row = stale
            .iter_mut()
            .find(|r| r["case"] == "real-editor-redock")
            .unwrap();
        row["observed"]["steps"][1]["post_titles"] = json!(["old"]);
        assert!(vst(&stale).is_err());
        let mut covered = base.clone();
        let row = covered
            .iter_mut()
            .find(|r| r["case"] == "real-dcomp-pixel")
            .unwrap();
        row["observed"]["steps"][0]["points"][0]["hwnd"] = json!(12);
        assert!(vst(&covered).is_err());
        let mut clap = rows(CLAP_RUN_ID, REAL_CLAP_CATALOG, "b");
        clap.iter_mut()
            .find(|r| r["case"] == "real-clap-dcomp-pixel")
            .unwrap()["observed"]["screen_pixels"]["blue_observed"] = json!(false);
        assert!(lane(&encode(&clap), CLAP_RUN_ID, REAL_CLAP_CATALOG).is_err());
    }
    #[test]
    fn changed_or_incomplete_idle_observations_fail_closed() {
        for (index, field, bad) in [
            (0, "inside", json!(0)),
            (1, "inside", json!(1)),
            (1, "area", json!(1)),
            (2, "outside", json!(1)),
            (2, "verdict", json!("not_run")),
            (1, "phase", json!("shown")),
            (2, "attempts", json!(17)),
        ] {
            let mut ledger = rows(RUN_ID, REAL_CATALOG, "b");
            let visibility = ledger
                .iter_mut()
                .find(|r| r["case"] == "real-editor-visibility")
                .unwrap();
            visibility["observed"]["steps"][index][field] = bad;
            assert!(vst(&ledger).is_err());
        }
        let mut legacy = pair("a2").unwrap();
        legacy.vst.idle = None;
        assert!(compare(pair("a1"), pair("b"), Ok(legacy)).is_err());
    }
    #[test]
    fn missing_dcomp_receipt_or_mixed_visibility_fixture_is_not_a_valid_control() {
        let base = rows(RUN_ID, REAL_CATALOG, "a");
        let mut missing = base.clone();
        missing[1]["environment"]
            .as_object_mut()
            .unwrap()
            .remove("gpui_disable_direct_composition");
        assert!(vst(&missing).is_err());
        for fixture in [
            Value::Null,
            json!({"name":"test_editor","sha256":"e".repeat(64)}),
        ] {
            let mut altered = base.clone();
            let visibility = altered
                .iter_mut()
                .find(|r| r["case"] == "real-editor-visibility")
                .unwrap();
            visibility["environment"]["plugin_artifact"] = fixture;
            assert!(vst(&altered).is_err());
        }
    }
    #[test]
    fn changing_metadata_row_order_and_line_endings_does_not_make_a_fresh_capture() {
        let mut ledger = rows(CLAP_RUN_ID, REAL_CLAP_CATALOG, "a1");
        ledger[0]["note"] = json!("B");
        ledger[1..].reverse();
        let encoded = encode(&ledger).replace('\n', "  \r\n");
        let mut b = pair("b").unwrap();
        b.clap = lane(&encoded, CLAP_RUN_ID, REAL_CLAP_CATALOG).unwrap();
        assert!(
            compare(pair("a1"), Ok(b), pair("a2"))
                .unwrap_err()
                .contains("reused ledger")
        );
    }
    #[test]
    fn equal_pixel_window_does_not_prove_equal_idle_editor_size() {
        let mut ledger = rows(RUN_ID, REAL_CATALOG, "b");
        let visibility = ledger
            .iter_mut()
            .find(|r| r["case"] == "real-editor-visibility")
            .unwrap();
        visibility["observed"]["steps"][2]["area"] = json!(1);
        visibility["observed"]["steps"][2]["inside"] = json!(1);
        let mut b = pair("b").unwrap();
        b.vst = vst(&ledger).unwrap();
        assert!(
            compare(pair("a1"), Ok(b), pair("a2"))
                .unwrap_err()
                .contains("inputs differ")
        );
    }
    #[test]
    fn candidate_alone_cannot_recommend_a_pin_change() {
        assert_eq!(
            compare(pair("a1"), pair("b"), pair("a2")).unwrap(),
            "catalog_screen_match_only"
        );
        assert!(compare(pair("a1"), pair("b"), pair("a1")).is_err());
        assert!(compare(pair("a1"), Err("blocked".into()), pair("a2")).is_err());
        assert!(
            compare(pair("a1"), Err("blocked".into()), Err("occluded".into()))
                .unwrap_err()
                .contains("inconclusive A2")
        );
        let mut promoted = rows(RUN_ID, REAL_CATALOG, "b");
        let pixel = promoted
            .iter_mut()
            .find(|r| r["case"] == "real-dcomp-pixel")
            .unwrap();
        pixel["observed"]["steps"][8]["exstyle"]["topmost"] = json!(true);
        assert!(vst(&promoted).unwrap().assisted);
        let mut rescued = pair("b").unwrap();
        rescued.clap.assisted = true;
        assert!(compare(pair("a1"), Ok(rescued), pair("a2")).is_err());
        let mut changed = pair("b").unwrap();
        changed.vst.artifact = "f".repeat(64);
        assert!(compare(pair("a1"), Ok(changed), pair("a2")).is_err());
    }
}
