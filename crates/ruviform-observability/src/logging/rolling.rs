//! Fallible rolling writer. A failed open cannot advance the active
//! generation or fall through to a previously opened file.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use time::{Date, Month, OffsetDateTime, PrimitiveDateTime, Time};

use super::config::RotationPeriod;

type Clock = Box<dyn Fn() -> OffsetDateTime + Send>;

pub(super) struct RollingFile {
    directory: PathBuf,
    prefix: String,
    suffix: Option<String>,
    rotation: RotationPeriod,
    max_files: NonZeroUsize,
    clock: Clock,
    active_bucket: i64,
    active_path: PathBuf,
    file: File,
}

impl RollingFile {
    pub(super) fn new(
        directory: PathBuf,
        prefix: String,
        suffix: Option<String>,
        rotation: RotationPeriod,
        max_files: NonZeroUsize,
        clock: Clock,
    ) -> io::Result<Self> {
        fs::create_dir_all(&directory)?;
        let now = clock();
        let active_path =
            directory.join(generation_name(&prefix, suffix.as_deref(), rotation, now));
        let file = open_generation(&active_path)?;
        let sink = Self {
            directory,
            prefix,
            suffix,
            rotation,
            max_files,
            clock,
            active_bucket: bucket(rotation, now),
            active_path,
            file,
        };
        sink.prune();
        Ok(sink)
    }

    fn rotate_if_needed(&mut self) -> io::Result<()> {
        let now = (self.clock)();
        let next_bucket = bucket(self.rotation, now);
        if self.active_bucket == next_bucket {
            return Ok(());
        }
        let next = self.directory.join(generation_name(
            &self.prefix,
            self.suffix.as_deref(),
            self.rotation,
            now,
        ));
        // No change to the active file or bucket on failure. The worker
        // records this event's failure and tries again on the next event.
        let next_file = open_generation(&next)?;
        self.file.flush()?;
        self.file = next_file;
        self.active_path = next;
        self.active_bucket = next_bucket;
        self.prune();
        Ok(())
    }

    fn prune(&self) {
        // Retention remains best effort, matching the existing policy,
        // but a blocked new generation never prunes old logs.
        let entries = match fs::read_dir(&self.directory) {
            Ok(entries) => entries,
            Err(error) => {
                eprintln!("Error reading the log directory/files: {error}");
                return;
            }
        };
        let mut files: Vec<_> = entries
            .filter_map(|entry| {
                let entry = entry.ok()?;
                let path = entry.path();
                if path == self.active_path || !entry.file_type().ok()?.is_file() {
                    return None;
                }
                let filename = entry.file_name();
                let filename = filename.to_str()?;
                let suffix = self.suffix.as_deref().unwrap_or_default();
                if !filename.starts_with(&self.prefix) || !filename.ends_with(suffix) {
                    return None;
                }
                let date = named_generation(filename, &self.prefix, suffix, self.rotation);
                if self.prefix.is_empty() && suffix.is_empty() && date.is_none() {
                    return None;
                }
                let created = entry.metadata().ok()?.created().ok().or(date)?;
                Some((created, path))
            })
            .collect();
        files.sort_unstable();
        let excess = files.len().saturating_sub(self.max_files.get() - 1);
        for (_, path) in files.into_iter().take(excess) {
            if let Err(error) = fs::remove_file(&path) {
                eprintln!("Failed to remove old log file {}: {error}", path.display());
            }
        }
    }
}

impl Write for RollingFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.rotate_if_needed()?;
        self.file.write(buf)
    }

    fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
        // The bounded worker passes one formatted event per write_all:
        // even a partial OS write must stay in the selected generation.
        self.rotate_if_needed()?;
        self.file.write_all(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

fn open_generation(path: &Path) -> io::Result<File> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    OpenOptions::new().append(true).create(true).open(path)
}

fn bucket(period: RotationPeriod, now: OffsetDateTime) -> i64 {
    let seconds = now.unix_timestamp();
    match period {
        RotationPeriod::Never => 0,
        RotationPeriod::Daily => seconds.div_euclid(86_400),
        RotationPeriod::Hourly => seconds.div_euclid(3_600),
        RotationPeriod::Minutely => seconds.div_euclid(60),
    }
}

fn generation_name(
    prefix: &str,
    suffix: Option<&str>,
    rotation: RotationPeriod,
    now: OffsetDateTime,
) -> String {
    let mut parts = Vec::new();
    if !prefix.is_empty() {
        parts.push(prefix.to_owned());
    }
    if rotation != RotationPeriod::Never || (prefix.is_empty() && suffix.is_none_or(str::is_empty))
    {
        let date = format!(
            "{:04}-{:02}-{:02}",
            now.year(),
            u8::from(now.month()),
            now.day()
        );
        parts.push(match rotation {
            RotationPeriod::Daily | RotationPeriod::Never => date,
            RotationPeriod::Hourly => format!("{date}-{:02}", now.hour()),
            RotationPeriod::Minutely => format!("{date}-{:02}-{:02}", now.hour(), now.minute()),
        });
    }
    if let Some(suffix) = suffix.filter(|s| !s.is_empty()) {
        parts.push(suffix.to_owned());
    }
    parts.join(".")
}

// On filesystems without creation timestamps, preserve the existing
// dated-name fallback rather than pretending an arbitrary file's age
// is known. Empty prefix/suffix only match actual generation names.
fn named_generation(
    name: &str,
    prefix: &str,
    suffix: &str,
    rotation: RotationPeriod,
) -> Option<SystemTime> {
    let mut name = name;
    if !prefix.is_empty() {
        name = name.strip_prefix(prefix)?.strip_prefix('.')?;
    }
    if !suffix.is_empty() {
        name = name.strip_suffix(suffix)?.strip_suffix('.')?;
    }
    let widths: &[usize] = match rotation {
        RotationPeriod::Daily | RotationPeriod::Never => &[4, 2, 2],
        RotationPeriod::Hourly => &[4, 2, 2, 2],
        RotationPeriod::Minutely => &[4, 2, 2, 2, 2],
    };
    let mut fields = name.split('-');
    if fields.clone().count() != widths.len()
        || !fields
            .clone()
            .zip(widths)
            .all(|(field, &width)| field.len() == width && field.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let year = fields.next()?.parse().ok()?;
    let month = Month::try_from(fields.next()?.parse::<u8>().ok()?).ok()?;
    let day = fields.next()?.parse().ok()?;
    let date = Date::from_calendar_date(year, month, day).ok()?;
    let hour = match rotation {
        RotationPeriod::Hourly | RotationPeriod::Minutely => fields.next()?.parse().ok()?,
        _ => 0,
    };
    let minute = if rotation == RotationPeriod::Minutely {
        fields.next()?.parse().ok()?
    } else {
        0
    };
    if fields.next().is_some() {
        return None;
    }
    let time = Time::from_hms(hour, minute, 0).ok()?;
    Some(PrimitiveDateTime::new(date, time).assume_utc().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    use crate::logging::health::{SinkKind, SinkMetrics};
    use crate::logging::writer::{self, BoundedSender};

    fn send(sender: &BoundedSender, bytes: &[u8]) {
        sender.event_writer().write_all(bytes).unwrap();
    }

    fn await_counts(metrics: &SinkMetrics, written: u64, failures: u64) {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            let snapshot = metrics.snapshot();
            if (snapshot.events_written, snapshot.write_failures) == (written, failures) {
                assert_eq!(snapshot.partial_writes, 0);
                assert_eq!(snapshot.dropped_queue_full, 0);
                return;
            }
            assert!(Instant::now() < until, "unexpected counters: {snapshot:?}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn exercise_failed_rollover(block: impl FnOnce(&Path) -> Box<dyn FnOnce()>) {
        let dir = tempfile::tempdir_in(ruviform_test_support::test_tmp_dir()).unwrap();
        let current = Arc::new(AtomicI64::new(1_767_225_600));
        let sink = RollingFile::new(
            dir.path().to_path_buf(),
            "rvf".to_owned(),
            Some("log".to_owned()),
            RotationPeriod::Minutely,
            NonZeroUsize::new(4).unwrap(),
            Box::new({
                let current = Arc::clone(&current);
                move || {
                    OffsetDateTime::from_unix_timestamp(current.load(Ordering::Relaxed)).unwrap()
                }
            }),
        )
        .unwrap();
        let old = dir.path().join("rvf.2026-01-01-00-00.log");
        let next = dir.path().join("rvf.2026-01-01-00-01.log");
        let metrics = Arc::new(SinkMetrics::new(0, SinkKind::RollingFile));
        let (sender, guard) = writer::spawn(
            Box::new(sink),
            NonZeroUsize::new(64).unwrap(),
            Arc::clone(&metrics),
        );

        send(&sender, b"A\n");
        await_counts(&metrics, 1, 0);
        assert_eq!(fs::read(&old).unwrap(), b"A\n");
        let release = block(&next);
        // Raw filesystem oracle: the next generation truly cannot
        // be opened while the fault is present.
        assert!(OpenOptions::new().append(true).open(&next).is_err());
        current.fetch_add(60, Ordering::Relaxed);
        for _ in 0..32 {
            send(&sender, b"B\n");
        }
        await_counts(&metrics, 1, 32);
        assert_eq!(fs::read(&old).unwrap(), b"A\n");
        release();
        send(&sender, b"C\n");
        await_counts(&metrics, 2, 32);
        drop(guard);
        assert_eq!(fs::read(&old).unwrap(), b"A\n");
        assert_eq!(fs::read(&next).unwrap(), b"C\n");
        let snapshot = metrics.snapshot();
        assert_eq!(snapshot.channel_disconnected, 0);
        assert_eq!(snapshot.flush_failures, 0);
        assert_eq!(snapshot.events_written, 2);
        assert_eq!(snapshot.write_failures, 32);
    }

    #[test]
    fn rolling_failure_drops_only_failed_events_and_retries_current_generation() {
        exercise_failed_rollover(|path| {
            fs::create_dir(path).unwrap();
            let path = path.to_path_buf();
            Box::new(move || fs::remove_dir(path).unwrap())
        });
    }

    #[cfg(windows)]
    #[test]
    fn rolling_sharing_violation_is_counted_and_recovers_after_unlock() {
        use std::os::windows::fs::OpenOptionsExt;

        exercise_failed_rollover(|path| {
            let held = OpenOptions::new()
                .write(true)
                .create_new(true)
                .share_mode(0)
                .open(path)
                .unwrap();
            Box::new(move || drop(held))
        });
    }

    #[test]
    fn retention_without_prefix_or_suffix_never_prunes_non_generation_files() {
        let dir = tempfile::tempdir_in(ruviform_test_support::test_tmp_dir()).unwrap();
        let old = dir.path().join("2025-12-31");
        let unrelated = dir.path().join("2026-1-1");
        let notes = dir.path().join("notes.txt");
        for path in [&old, &unrelated, &notes] {
            fs::write(path, b"keep identity").unwrap();
        }
        let sink = RollingFile::new(
            dir.path().to_path_buf(),
            String::new(),
            None,
            RotationPeriod::Daily,
            NonZeroUsize::new(1).unwrap(),
            Box::new(|| OffsetDateTime::from_unix_timestamp(1_767_225_600).unwrap()),
        )
        .unwrap();
        assert!(!old.exists(), "old valid generation must be pruned");
        assert_eq!(fs::read(unrelated).unwrap(), b"keep identity");
        assert_eq!(fs::read(notes).unwrap(), b"keep identity");
        assert!(dir.path().join("2026-01-01").is_file());
        drop(sink);
    }

    #[test]
    fn rolling_generation_names_and_buckets_match_utc_calendar() {
        let now = OffsetDateTime::from_unix_timestamp(1_767_225_600).unwrap();
        for (period, expect) in [
            (RotationPeriod::Daily, "log.2026-01-01.txt"),
            (RotationPeriod::Hourly, "log.2026-01-01-00.txt"),
            (RotationPeriod::Minutely, "log.2026-01-01-00-00.txt"),
            (RotationPeriod::Never, "log.txt"),
        ] {
            assert_eq!(generation_name("log", Some("txt"), period, now), expect);
        }
        assert_eq!(
            generation_name("", Some("txt"), RotationPeriod::Daily, now),
            "2026-01-01.txt"
        );
        assert_eq!(
            generation_name("log", Some(""), RotationPeriod::Never, now),
            "log"
        );
        assert_eq!(
            named_generation(
                "log.2026-01-01-00-00.txt",
                "log",
                "txt",
                RotationPeriod::Minutely
            ),
            Some(now.into())
        );
        assert_eq!(bucket(RotationPeriod::Minutely, now), 29_453_760);
    }
}
