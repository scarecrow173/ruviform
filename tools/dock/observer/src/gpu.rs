//! PDH process instance names carry both PID and adapter identity. Do not
//! sum percentages from unrelated engines or silently drop a missing process.
use std::collections::{BTreeMap, BTreeSet};

pub type Counters = BTreeMap<String, f64>;

pub fn target(name: &str, pids: &[u32]) -> Option<u32> {
    let pid = name.strip_prefix("pid_")?.split_once('_')?.0.parse().ok()?;
    pids.contains(&pid).then_some(pid)
}

fn engine_totals(
    rows: &Counters,
    pids: &[u32],
    adapter: &str,
    scope: &[u32],
) -> Option<BTreeMap<(u32, u32), f64>> {
    let mut seen = BTreeSet::new();
    let mut engines = BTreeMap::new();
    for (key, &value) in rows {
        let pid = target(key, pids)?;
        if !scope.contains(&pid) {
            continue;
        }
        let instance = key.strip_prefix(&format!("pid_{pid}_{adapter}_phys_"))?;
        let (engine, kind) = instance.split_once("_engtype_")?;
        let (physical, id) = engine.split_once("_eng_")?;
        let unit = (physical.parse::<u32>().ok()?, id.parse::<u32>().ok()?);
        if kind.is_empty() || !seen.insert((pid, unit)) || !(0.0..=100.0).contains(&value) {
            return None;
        }
        let total = engines.entry(unit).or_insert(0.0);
        *total += value;
        if *total > 100.0 {
            return None;
        }
    }
    if !scope.iter().all(|p| seen.iter().any(|(pid, _)| pid == p)) {
        return None;
    }
    Some(engines)
}

pub fn busiest(rows: &Counters, pids: &[u32], adapter: &str) -> Option<f64> {
    engine_totals(rows, pids, adapter, pids)?
        .values()
        .copied()
        .reduce(f64::max)
}

/// Host-only GPU utilization for the separation oracle. A missing child row is
/// reported separately and is never converted into zero.
pub fn host_busiest(rows: &Counters, pids: &[u32], adapter: &str) -> Option<f64> {
    let host = *pids.first()?;
    engine_totals(rows, pids, adapter, &[host])?
        .values()
        .copied()
        .reduce(f64::max)
}

/// Host-only dedicated GPU bytes. Shared bytes remain raw-only because PDH
/// cannot prove exclusive attribution across processes.
pub fn host_dedicated(dedicated: &Counters, pids: &[u32], adapter: &str) -> Option<u64> {
    let host = *pids.first()?;
    let key = format!("pid_{host}_{adapter}_phys_0");
    let value = *dedicated.get(&key)?;
    if value.fract() != 0.0 || !(0.0..=9_007_199_254_740_991.0).contains(&value) {
        return None;
    }
    Some(value as u64)
}

// Shared allocations can be charged to several processes. Preserve raw
// readings but refuse to call them a deduplicated allocation measurement.
pub fn exclusive(
    dedicated: &Counters,
    shared: &Counters,
    pids: &[u32],
    adapter: &str,
) -> Option<u64> {
    if shared.len() != pids.len() || dedicated.len() != pids.len() {
        return None;
    }
    let mut total = 0u64;
    for pid in pids {
        let key = format!("pid_{pid}_{adapter}_phys_0");
        let value = *dedicated.get(&key)?;
        if *shared.get(&key)? != 0.0
            || value.fract() != 0.0
            || !(0.0..=9_007_199_254_740_991.0).contains(&value)
        {
            return None;
        }
        total = total.checked_add(value as u64)?;
    }
    (total <= 9_007_199_254_740_991).then_some(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn engine_utilization_is_not_a_sum_across_engines() {
        let mut c = Counters::from([
            ("pid_1_x_phys_0_eng_0_engtype_3d".into(), 24.0),
            ("pid_2_x_phys_0_eng_0_engtype_3d".into(), 9.0),
            ("pid_1_x_phys_0_eng_1_engtype_copy".into(), 21.0),
        ]);
        assert_eq!(busiest(&c, &[1, 2], "x"), Some(33.0));
        assert_eq!(busiest(&c, &[1, 2, 3], "x"), None);
        assert_eq!(busiest(&c, &[1, 2], "y"), None);
        assert_eq!(target("pid_12_x_phys_0", &[1, 2]), None);
        c.insert("pid_2_x_phys_0_eng_0_engtype_3d".into(), 90.0);
        assert_eq!(busiest(&c, &[1, 2], "x"), None);
    }
    #[test]
    fn host_scope_does_not_turn_a_missing_child_row_into_zero() {
        let c = Counters::from([
            ("pid_1_x_phys_0_eng_0_engtype_3d".into(), 24.0),
            ("pid_1_x_phys_0_eng_1_engtype_copy".into(), 21.0),
        ]);
        assert_eq!(host_busiest(&c, &[1, 2], "x"), Some(24.0));
        assert_eq!(host_busiest(&c, &[2, 1], "x"), None);
        let d = Counters::from([("pid_1_x_phys_0".into(), 42.0)]);
        assert_eq!(host_dedicated(&d, &[1, 2], "x"), Some(42));
        assert_eq!(host_dedicated(&d, &[2, 1], "x"), None);
    }

    #[test]
    fn missing_or_shared_bytes_are_not_zero() {
        let d = Counters::from([("pid_1_x_phys_0".into(), 42.0)]);
        let mut s = Counters::new();
        assert_eq!(exclusive(&d, &s, &[1], "x"), None);
        s.insert("pid_1_x_phys_0".into(), 1.0);
        assert_eq!(exclusive(&d, &s, &[1], "x"), None);
        s.insert("pid_1_x_phys_0".into(), 0.0);
        assert_eq!(exclusive(&d, &s, &[1], "x"), Some(42));
        assert_eq!(exclusive(&d, &s, &[1, 2], "x"), None);
    }
}
