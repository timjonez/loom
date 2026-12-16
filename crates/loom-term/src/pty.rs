use crate::backend::TermIo;
use anyhow::{Context, Result};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Default)]
pub struct PtyCommand {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
}

struct PtyIo {
    writer: Mutex<Box<dyn Write + Send>>,
    master: Mutex<Box<dyn MasterPty + Send>>,
}

impl TermIo for PtyIo {
    fn write(&self, data: Vec<u8>) {
        let mut w = self.writer.lock().expect("pty writer");
        let _ = w.write_all(&data);
        let _ = w.flush();
    }

    fn resize(&self, cols: u16, rows: u16, cell_width: u16, cell_height: u16) {
        let _ = self.master.lock().expect("pty master").resize(PtySize {
            rows,
            cols,
            pixel_width: cols.saturating_mul(cell_width),
            pixel_height: rows.saturating_mul(cell_height),
        });
    }
}

/// A process running in a local PTY.
pub struct PtyChild {
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
}

impl PtyChild {
    pub fn kill(&self) {
        let _ = self.killer.lock().expect("pty killer").kill();
    }
}

/// Starts `cmd` in a new PTY. Output is passed to `on_output` from a reader
/// thread, and `on_exit` gets the exit code once the process ends.
pub fn spawn_pty(
    cmd: &PtyCommand,
    mut on_output: impl FnMut(&[u8]) + Send + 'static,
    on_exit: impl FnOnce(i32) + Send + 'static,
) -> Result<(Arc<dyn TermIo>, PtyChild)> {
    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 40,
            cols: 120,
            pixel_width: 0,
            pixel_height: 0,
        })
        .context("open pty")?;
    let mut builder = CommandBuilder::new(&cmd.program);
    builder.args(&cmd.args);
    if let Some(cwd) = &cmd.cwd {
        builder.cwd(cwd);
    }
    builder.env("TERM", "xterm-256color");
    builder.env("COLORTERM", "truecolor");
    for (k, v) in &cmd.env {
        builder.env(k, v);
    }
    let mut child = pair
        .slave
        .spawn_command(builder)
        .with_context(|| format!("spawn {}", cmd.program))?;
    drop(pair.slave);

    let mut reader = pair.master.try_clone_reader().context("pty reader")?;
    let writer = pair.master.take_writer().context("pty writer")?;
    let killer = child.clone_killer();

    std::thread::Builder::new()
        .name("loom-pty-reader".into())
        .spawn(move || {
            let mut buf = [0u8; 16 * 1024];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => on_output(&buf[..n]),
                }
            }
            let code = child
                .wait()
                .map(|s| s.exit_code() as i32)
                .unwrap_or(1);
            on_exit(code);
        })
        .context("spawn pty reader")?;

    let io: Arc<dyn TermIo> = Arc::new(PtyIo {
        writer: Mutex::new(writer),
        master: Mutex::new(pair.master),
    });
    Ok((
        io,
        PtyChild {
            killer: Mutex::new(killer),
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn runs_command_and_reports_exit() {
        let (out_tx, out_rx) = mpsc::channel::<Vec<u8>>();
        let (exit_tx, exit_rx) = mpsc::channel::<i32>();
        let cmd = PtyCommand {
            program: "sh".into(),
            args: vec!["-c".into(), "read x; echo \"got $x $LOOM_T\"; exit 4".into()],
            cwd: None,
            env: vec![("LOOM_T".into(), "ok".into())],
        };
        let (io, _child) = spawn_pty(
            &cmd,
            move |b| {
                let _ = out_tx.send(b.to_vec());
            },
            move |code| {
                let _ = exit_tx.send(code);
            },
        )
        .unwrap();
        io.resize(100, 30, 8, 16);
        io.write(b"hi\r".to_vec());
        assert_eq!(exit_rx.recv_timeout(Duration::from_secs(5)).unwrap(), 4);
        let out: Vec<u8> = out_rx.try_iter().flatten().collect();
        assert!(String::from_utf8_lossy(&out).contains("got hi ok"));
    }
}
