//! Per-run diagnostics. Keep stderr usable when a log write fails.
use std::backtrace::Backtrace;
use std::fs::File;
use std::io::{self, Write};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static LOG: OnceLock<File> = OnceLock::new();
const LIMIT: usize = 16 * 1024 * 1024;
static BYTES: AtomicUsize = AtomicUsize::new(0);

pub fn enabled() -> bool {
    LOG.get().is_some()
}

pub fn start() -> io::Result<()> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let path = std::env::current_dir()?.join(format!("clausvm-{stamp}-{}.log", std::process::id()));
    let file = File::create_new(&path)?;
    LOG.set(file)
        .map_err(|_| io::Error::other("logging already started"))?;
    eprintln!("Debug log: {}", path.display());
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        record(format_args!(
            "panic on {:?}: {info}\n{}",
            thread.name(),
            Backtrace::force_capture()
        ));
        previous(info);
    }));
    record(format_args!(
        "clausvm build={} arch={} UTC-ms={stamp}",
        option_env!("GITHUB_SHA").unwrap_or("local"),
        std::env::consts::ARCH
    ));
    Ok(())
}

// Reserve fatal diagnostics even if routine tracing has reached the limit.
// Avoid taking tracing locks inside a panic hook.
pub fn record(args: std::fmt::Arguments<'_>) {
    if let Some(mut file) = LOG.get() {
        let _ = writeln!(file, "{args}");
    }
}

pub struct Writer;

impl Write for Writer {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if let Some(mut file) = LOG.get() {
            let used = BYTES.fetch_add(buf.len(), Ordering::Relaxed);
            if used < LIMIT {
                let _ = file.write_all(&buf[..buf.len().min(LIMIT - used)]);
                if used + buf.len() >= LIMIT {
                    let _ = writeln!(file, "\nTrace limit reached (16 MiB)");
                }
            }
        }
        io::stderr().write_all(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        io::stderr().flush()
    }
}
