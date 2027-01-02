//! Synthesized "ding" notification sound played when a session asks a question.

use std::f64::consts::TAU;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

const SAMPLE_RATE: u32 = 44_100;
const DURATION_SECS: f64 = 0.42;
const WAV_FILENAME: &str = "loom-question-ding-v1.wav";

static CACHED_WAV_PATH: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Synthesizes a short, pleasant chime ("ding") as a 44.1 kHz 16-bit mono PCM WAV.
pub fn ding_wav_bytes() -> Vec<u8> {
    let num_samples = (SAMPLE_RATE as f64 * DURATION_SECS) as usize;
    let data_bytes = (num_samples * 2) as u32;
    let riff_size = 36 + data_bytes;

    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");

    // fmt chunk (PCM, mono, 16-bit)
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // 1 channel
    out.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample

    // data chunk
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());

    let attack_secs = 0.006;
    let release_start = DURATION_SECS - 0.025;

    for i in 0..num_samples {
        let t = i as f64 / SAMPLE_RATE as f64;
        let attack = (t / attack_secs).min(1.0);
        let release = if t > release_start {
            ((DURATION_SECS - t) / (DURATION_SECS - release_start)).clamp(0.0, 1.0)
        } else {
            1.0
        };

        // Soft A5 bell chime with E6 fifth and A6 octave overtones.
        let fundamental = (TAU * 880.0 * t).sin() * (-t * 8.5).exp() * 0.58;
        let fifth = (TAU * 1318.51 * t).sin() * (-t * 13.0).exp() * 0.24;
        let octave = (TAU * 1760.0 * t).sin() * (-t * 18.0).exp() * 0.14;

        let sample = (fundamental + fifth + octave) * attack * release * 0.38;
        let pcm = (sample.clamp(-1.0, 1.0) * i16::MAX as f64).round() as i16;
        out.extend_from_slice(&pcm.to_le_bytes());
    }

    out
}

/// Ensures the synthesized ding WAV exists on disk and returns its path.
fn ensure_ding_wav() -> Option<&'static Path> {
    CACHED_WAV_PATH
        .get_or_init(|| {
            let wav = ding_wav_bytes();
            let path = std::env::temp_dir().join(WAV_FILENAME);
            let needs_write = std::fs::metadata(&path)
                .map(|m| m.len() != wav.len() as u64)
                .unwrap_or(true);
            if needs_write {
                let tmp = std::env::temp_dir().join(format!(
                    "{WAV_FILENAME}.{}.tmp",
                    std::process::id()
                ));
                if std::fs::write(&tmp, &wav).is_ok() {
                    if std::fs::rename(&tmp, &path).is_err() {
                        let _ = std::fs::remove_file(&tmp);
                        if std::fs::write(&path, &wav).is_err() {
                            return None;
                        }
                    }
                } else {
                    return None;
                }
            }
            Some(path)
        })
        .as_deref()
}

/// Plays the question ding asynchronously on a background thread.
///
/// Fails silently if no audio player or sound server is available.
pub fn play_ding() {
    std::thread::spawn(|| {
        play_ding_blocking();
    });
}

fn play_ding_blocking() {
    let Some(path) = ensure_ding_wav() else {
        return;
    };
    play_wav_file(path);
}

#[cfg(target_os = "linux")]
fn play_wav_file(path: &Path) {
    let path_str = path.as_os_str();
    let players: &[(&str, &[&std::ffi::OsStr])] = &[
        ("pw-play", &[path_str]),
        ("paplay", &[path_str]),
        ("aplay", &[std::ffi::OsStr::new("-q"), path_str]),
        (
            "ffplay",
            &[
                std::ffi::OsStr::new("-nodisp"),
                std::ffi::OsStr::new("-autoexit"),
                std::ffi::OsStr::new("-loglevel"),
                std::ffi::OsStr::new("quiet"),
                path_str,
            ],
        ),
        (
            "canberra-gtk-play",
            &[
                std::ffi::OsStr::new("-i"),
                std::ffi::OsStr::new("message-new-instant"),
            ],
        ),
    ];

    for (bin, args) in players {
        if run_player(bin, args) {
            return;
        }
    }
}

#[cfg(target_os = "macos")]
fn play_wav_file(path: &Path) {
    let _ = run_player("afplay", &[path.as_os_str()]);
}

#[cfg(target_os = "windows")]
fn play_wav_file(path: &Path) {
    let escaped = path.to_string_lossy().replace('\'', "''");
    let script = format!("(New-Object Media.SoundPlayer '{escaped}').PlaySync()");
    let _ = run_player(
        "powershell",
        &[
            std::ffi::OsStr::new("-NoProfile"),
            std::ffi::OsStr::new("-Command"),
            std::ffi::OsStr::new(&script),
        ],
    );
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn play_wav_file(_path: &Path) {}

fn run_player(bin: &str, args: &[&std::ffi::OsStr]) -> bool {
    Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ding_wav_has_valid_header_and_nonzero_audio() {
        let wav = ding_wav_bytes();
        assert!(wav.len() > 44);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(&wav[36..40], b"data");

        let riff_size = u32::from_le_bytes(wav[4..8].try_into().unwrap()) as usize;
        assert_eq!(riff_size + 8, wav.len());

        let data_size = u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize;
        assert_eq!(data_size + 44, wav.len());

        let sample_rate = u32::from_le_bytes(wav[24..28].try_into().unwrap());
        assert_eq!(sample_rate, SAMPLE_RATE);

        let peak = wav[44..]
            .chunks_exact(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]).unsigned_abs())
            .max()
            .unwrap_or(0);
        assert!(peak > 1000, "expected audible non-silent PCM signal, got peak={peak}");
    }
}
