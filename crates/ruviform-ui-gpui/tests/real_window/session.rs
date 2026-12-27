//! A successful capture can hide a failed frame request. Observe GPUI's
//! errors before `RUST_LOG` filtering and report them on the test thread,
//! after the window thread has shut down.

use std::sync::{LazyLock, Mutex, MutexGuard};

use log::{Level, LevelFilter, Log, Metadata, Record};

static FIRST_FAILURE: Mutex<Option<String>> = Mutex::new(None);

struct FrameLogger(env_logger::Logger);

impl Log for FrameLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() == Level::Error || self.0.enabled(metadata)
    }

    fn log(&self, record: &Record<'_>) {
        if record.level() == Level::Error && record.target() == "gpui::window" {
            let message = record.args().to_string();
            if message.contains("RefCell already borrowed")
                || message.contains("reading power state for frame request")
                || message.contains("scheduling follow-up frame")
            {
                FIRST_FAILURE.lock().unwrap().get_or_insert(message);
            }
        }
        self.0.log(record);
    }

    fn flush(&self) {
        self.0.flush();
    }
}

pub(super) struct Session {
    _exclusive: MutexGuard<'static, ()>,
}

#[must_use]
pub(super) fn begin() -> Session {
    // All real windows share the process logger and can take input focus.
    static LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| {
        let logger = env_logger::builder().build();
        let level = logger.filter().max(LevelFilter::Error);
        log::set_boxed_logger(Box::new(FrameLogger(logger))).expect("install frame logger");
        log::set_max_level(level);
        Mutex::new(())
    });
    Session {
        _exclusive: LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let failure = FIRST_FAILURE.lock().unwrap().take();
        if let Some(message) = failure
            && !std::thread::panicking()
        {
            panic!("GPUI frame request failed: {message}");
        }
    }
}
