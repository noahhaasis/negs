//! The engine helper: [`spektrafilm_native::Engine`] over stdin/stdout.
//! stdout is protocol-only; diagnostics go to stderr. EOF releases all caches.
use anyhow::{Result, bail};
use spektrafilm_native::Engine;
use std::io::{BufRead, Write};
use std::path::PathBuf;

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let args: Vec<_> = std::env::args_os().collect();
    if args.len() != 3 || args[1] != "--data-dir" {
        bail!("Usage: spektrafilm-native --data-dir PATH");
    }
    let mut engine = Engine::new(PathBuf::from(&args[2]));
    let mut stdout = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        let mut written = Ok(());
        engine.handle_line(&line, &mut |message| {
            if written.is_ok() {
                written = serde_json::to_writer(&mut stdout, message)
                    .map_err(anyhow::Error::from)
                    .and_then(|()| Ok(writeln!(stdout)?))
                    .and_then(|()| Ok(stdout.flush()?));
            }
        });
        written?;
    }
    Ok(())
}
