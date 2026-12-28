//! Alert sounds. Tones are synthesised into small WAV files and played with
//! whichever player is installed (pw-play, paplay, aplay, play, ffplay).

use std::f64::consts::TAU;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::thread;

use crate::util::which;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Info,
    Warn,
    Bad,
    /// walking-mode beep, 0 (poor signal, low pitch) ..= 4 (excellent, high pitch)
    Blip(u8),
}

const RATE: u32 = 22_050;

/// (frequency Hz, duration ms); frequency 0 is silence.
fn notes(t: Tone) -> Vec<(f64, f64)> {
    match t {
        Tone::Info => vec![(880.0, 90.0), (1175.0, 120.0)],
        Tone::Warn => vec![(740.0, 140.0), (0.0, 40.0), (520.0, 220.0)],
        Tone::Bad => vec![(960.0, 120.0), (0.0, 50.0), (960.0, 120.0), (0.0, 50.0), (640.0, 320.0)],
        Tone::Blip(l) => vec![([330.0, 440.0, 587.0, 784.0, 1047.0][l.min(4) as usize], 70.0)],
    }
}

pub fn wav_bytes(notes: &[(f64, f64)]) -> Vec<u8> {
    let mut pcm: Vec<i16> = Vec::new();
    for &(hz, ms) in notes {
        let n = (RATE as f64 * ms / 1000.0) as usize;
        for i in 0..n {
            let t = i as f64 / RATE as f64;
            let fade = (i.min(n - i) as f64 / (RATE as f64 * 0.006)).min(1.0);
            let v = if hz == 0.0 { 0.0 } else { (TAU * hz * t).sin() * 0.35 * fade };
            pcm.push((v * i16::MAX as f64) as i16);
        }
    }
    let data_len = (pcm.len() * 2) as u32;
    let mut w = Vec::with_capacity(44 + pcm.len() * 2);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data_len).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes()); // PCM
    w.extend_from_slice(&1u16.to_le_bytes()); // mono
    w.extend_from_slice(&RATE.to_le_bytes());
    w.extend_from_slice(&(RATE * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data_len.to_le_bytes());
    for s in pcm {
        w.extend_from_slice(&s.to_le_bytes());
    }
    w
}

fn file_name(t: Tone) -> String {
    match t {
        Tone::Info => "info.wav".into(),
        Tone::Warn => "warn.wav".into(),
        Tone::Bad => "bad.wav".into(),
        Tone::Blip(l) => format!("blip{}.wav", l.min(4)),
    }
}

fn sound_dir() -> &'static PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("netspeed-sounds-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        for t in [Tone::Info, Tone::Warn, Tone::Bad, Tone::Blip(0), Tone::Blip(1), Tone::Blip(2), Tone::Blip(3), Tone::Blip(4)] {
            let _ = fs::write(dir.join(file_name(t)), wav_bytes(&notes(t)));
        }
        dir
    })
}

pub fn cleanup() {
    let _ = fs::remove_dir_all(std::env::temp_dir().join(format!("netspeed-sounds-{}", std::process::id())));
}

const PLAYERS: [(&str, &[&str]); 5] = [
    ("pw-play", &[]),
    ("paplay", &[]),
    ("aplay", &["-q"]),
    ("play", &["-q"]),
    ("ffplay", &["-nodisp", "-autoexit", "-loglevel", "quiet"]),
];

fn player() -> Option<&'static (&'static str, &'static [&'static str])> {
    static P: OnceLock<Option<usize>> = OnceLock::new();
    P.get_or_init(|| PLAYERS.iter().position(|(c, _)| which(c))).map(|i| &PLAYERS[i])
}

pub fn available() -> bool {
    player().is_some()
}

/// Play a tone in the background. Returns false when no audio player exists
/// (the caller then falls back to the terminal bell).
pub fn play(t: Tone) -> bool {
    let Some((cmd, args)) = player() else { return false };
    let path = sound_dir().join(file_name(t));
    thread::spawn(move || {
        let _ = Command::new(cmd).args(*args).arg(path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_header_is_valid() {
        let w = wav_bytes(&[(440.0, 100.0), (0.0, 50.0)]);
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(&w[8..16], b"WAVEfmt ");
        let samples = (RATE as f64 * 0.15) as usize;
        assert_eq!(w.len(), 44 + samples * 2);
        let data_len = u32::from_le_bytes([w[40], w[41], w[42], w[43]]) as usize;
        assert_eq!(data_len, samples * 2);
    }

    #[test]
    fn tones_differ() {
        assert_ne!(wav_bytes(&notes(Tone::Warn)), wav_bytes(&notes(Tone::Bad)));
        assert_ne!(wav_bytes(&notes(Tone::Blip(0))), wav_bytes(&notes(Tone::Blip(4))));
    }
}
