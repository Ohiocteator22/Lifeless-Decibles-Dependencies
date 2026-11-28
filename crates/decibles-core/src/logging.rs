//! File-based structured logging.
//!
//! Logs are written as daily-rolling files under `~/.decibles/logs/` and
//! mirrored to stdout. The `RUST_LOG` environment variable overrides the
//! default `info` filter, e.g. `RUST_LOG=decibles=debug,warn`.

/// Re-exported so binaries can hold the guard without depending on
/// `tracing-appender` directly.
pub use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{prelude::*, EnvFilter};

use crate::paths::Paths;

/// Install the global tracing subscriber (file + stdout). Returns the
/// non-blocking writer guard which MUST be kept alive for the process
/// lifetime; dropping it drops buffered log lines.
///
/// Installation is best-effort: if a subscriber is already installed (e.g.
/// in tests) this returns `None` and leaves the existing subscriber alone.
pub fn init_logging(paths: &Paths) -> Option<WorkerGuard> {
    let appender = tracing_appender::rolling::daily(&paths.logs, "decibles.log");
    let (file_writer, guard) = tracing_appender::non_blocking(appender);

    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));

    tracing_subscriber::registry()
        .with(filter)
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(file_writer),
        )
        .with(tracing_subscriber::fmt::layer().with_writer(std::io::stdout))
        .try_init()
        .ok()
        .map(|()| guard)
}
