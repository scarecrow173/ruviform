//! Native C4 acquisition plan. No paced-endpoint observations are inputs.
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mode {
    Closed,
    Floating,
    Composed,
    Resize,
    Keys,
    Closed2,
    Floating2,
    Pair,
}

pub(crate) const PLAN: [Mode; 8] = [
    Mode::Closed,
    Mode::Floating,
    Mode::Composed,
    Mode::Resize,
    Mode::Keys,
    Mode::Closed2,
    Mode::Floating2,
    Mode::Pair,
];

impl Mode {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Closed => "closed",
            Self::Floating => "floating",
            Self::Composed => "composed",
            Self::Resize => "resize",
            Self::Keys => "keys",
            Self::Closed2 => "closed2",
            Self::Floating2 => "floating2",
            Self::Pair => "pair",
        }
    }

    pub(crate) fn two(self) -> bool {
        matches!(self, Self::Closed2 | Self::Floating2 | Self::Pair)
    }

    pub(crate) fn open(self) -> bool {
        !matches!(self, Self::Closed | Self::Closed2)
    }

    pub(crate) fn capture(self) -> bool {
        matches!(
            self,
            Self::Composed | Self::Resize | Self::Keys | Self::Pair
        )
    }
}

pub(crate) const SCHEMA: &str = "rf1242-native-v1";

pub(crate) struct Run {
    pub(crate) dir: PathBuf,
    pub(crate) id: String,
    pub(crate) seconds: u32,
    pub(crate) hz: i64,
    writer: BufWriter<File>,
}

impl Run {
    pub(crate) fn create(dir: &Path, seconds: u32, hz: i64) -> Result<Self, String> {
        crate::dock_bench::count(seconds)?;
        if hz <= 0 {
            return Err("missing QPC frequency".into());
        }
        let epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| e.to_string())?;
        let id = format!("{}-{}", std::process::id(), epoch.as_nanos());
        fs::create_dir(dir).map_err(|e| format!("new directory required: {e}"))?;
        let writer =
            BufWriter::new(File::create_new(dir.join("run.jsonl")).map_err(|e| e.to_string())?);
        Ok(Self {
            dir: dir.into(),
            id,
            seconds,
            hz,
            writer,
        })
    }

    pub(crate) fn row(&mut self, mut value: Value) -> Result<(), String> {
        value["run_id"] = json!(self.id);
        value["qpc_hz"] = json!(self.hz);
        serde_json::to_writer(&mut self.writer, &value).map_err(|e| e.to_string())?;
        self.writer
            .write_all(b"\n")
            .and_then(|()| self.writer.flush())
            .map_err(|e| e.to_string())
    }

    // Rename a complete file: another process should never see a torn status.
    pub(crate) fn publish(&self, info: Value, stage: &str, ticks: i64) -> Result<(), String> {
        self.publish_with_schema(info, stage, ticks, SCHEMA)
    }

    /// Same atomic live-row publication for a lane-specific schema. The
    /// RF#1733 oracle is not allowed to masquerade as the rf1242 plan.
    pub(crate) fn publish_with_schema(
        &self,
        mut info: Value,
        stage: &str,
        ticks: i64,
        schema: &str,
    ) -> Result<(), String> {
        info["kind"] = json!("live");
        info["schema"] = json!(schema);
        info["run_id"] = json!(self.id);
        info["seconds"] = json!(self.seconds);
        info["host_pid"] = json!(std::process::id());
        info["stage"] = json!(stage);
        info["qpc_hz"] = json!(self.hz);
        info["qpc"] = json!(ticks);
        let path = self.dir.join("live.partial");
        let mut file = File::create_new(&path).map_err(|e| e.to_string())?;
        serde_json::to_writer(&mut file, &info).map_err(|e| e.to_string())?;
        drop(file);
        let dest = self.dir.join("live.json");
        for _ in 0..5 {
            match fs::rename(&path, &dest) {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(e) => return Err(e.to_string()),
            }
        }
        Err("observer kept live.json locked".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_signal_controls_are_not_single_signal_controls() {
        assert_eq!(
            PLAN.map(Mode::name),
            [
                "closed",
                "floating",
                "composed",
                "resize",
                "keys",
                "closed2",
                "floating2",
                "pair"
            ]
        );
        assert_eq!(
            PLAN.map(Mode::two),
            [false, false, false, false, false, true, true, true]
        );
        assert_eq!(
            PLAN.map(Mode::open),
            [false, true, true, true, true, false, true, true]
        );
        assert_eq!(
            PLAN.map(Mode::capture),
            [false, false, true, true, true, false, false, true]
        );
    }

    #[test]
    fn records_are_bound_and_partial_runs_never_overwrite() {
        let dir = ruviform_test_support::test_tmp_dir().join(format!(
            "rf1242-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        assert!(Run::create(&dir, 59, 1).is_err());
        assert!(Run::create(&dir, 60, 0).is_err());
        assert!(!dir.exists());
        let mut run = Run::create(&dir, 60, 100).unwrap();
        run.row(json!({"kind":"run","schema":SCHEMA})).unwrap();
        run.publish(json!({"arm":"closed"}), "start", 1).unwrap();
        run.publish(json!({"arm":"closed"}), "stop", 6001).unwrap();
        assert!(Run::create(&dir, 1800, 100).is_err());
        let live: Value =
            serde_json::from_slice(&fs::read(dir.join("live.json")).unwrap()).unwrap();
        let header: Value =
            serde_json::from_slice(&fs::read(dir.join("run.jsonl")).unwrap()).unwrap();
        assert_eq!(live["stage"], "stop");
        assert_eq!(live["run_id"], header["run_id"]);
        assert_eq!(live["qpc_hz"], 100);
        assert_eq!(live["seconds"], 60);
        assert_eq!(live["schema"], SCHEMA);
        assert!(!dir.join("live.partial").exists());
        drop(run);
        fs::remove_dir_all(dir).unwrap();
    }
}
