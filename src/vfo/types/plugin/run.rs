//! `shellsdr plugin-run` (spec 47.13): a plugin run headless on a baseband
//! recording: the plan and the grant, the proc fed block by block on the
//! recording's clock, its audio (optionally to a WAV), meters and frames,
//! and the CPU time per second of signal. For a plugin's own tests.

use std::io::Write;
use std::path::{Path, PathBuf};

use num_complex::Complex32;

use super::PluginType;
use super::processor::PluginProcessor;
use crate::source::file::IqReader;
use crate::vfo::types::{Settings, VfoProcessor, VfoType};

/// What `plugin-run` was asked to do.
#[derive(Debug, Clone)]
pub struct RunArgs {
    pub plugin: PathBuf,
    pub iq: PathBuf,
    pub vfo_hz: f64,
    /// The recording's center when its name and comment do not give it.
    pub center_hz: Option<f64>,
    pub settings: Option<String>,
    pub audio: Option<PathBuf>,
}

/// What a run found.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunSummary {
    pub seconds: f64,
    pub cpu_seconds: f64,
    pub audio_samples: usize,
    pub frames: usize,
    pub level_db: f32,
    pub failure: Option<String>,
}

/// Load the plugin file alone (not from the plugin folders).
pub fn load_one(file: &Path) -> Result<&'static PluginType, String> {
    let builtin: Vec<&str> = crate::vfo::types::builtin()
        .iter()
        .map(|t| t.id())
        .collect();
    match super::loader::load(file, &builtin, &[]) {
        None => Err(format!("{} is not a ShellSDR plugin", file.display())),
        Some(e) => e.state,
    }
}

/// Run `args`, writing the report to `out`.
pub fn run(args: &RunArgs, out: &mut impl Write) -> Result<RunSummary, String> {
    let ty = load_one(&args.plugin)?;
    let mut reader = IqReader::open(&args.iq)?;
    let rate = f64::from(reader.meta().sample_rate);
    let center = args
        .center_hz
        .or(reader.meta().center_hz.map(|c| c as f64))
        .ok_or("the recording's center frequency is unknown: give --center")?;
    let mut settings: Settings = match &args.settings {
        Some(s) => serde_json::from_str(s).map_err(|e| format!("--settings: {e}"))?,
        None => Settings::new(),
    };
    ty.normalize(&mut settings, None);
    let base = crate::dsc::decoder::file_base_time(&args.iq, &crate::dsc_app::local_tz()).0 as f64;
    let w = |out: &mut dyn Write, s: String| {
        let _ = writeln!(out, "{s}");
    };
    w(
        out,
        format!(
            "plugin {} {} ({})",
            ty.id(),
            ty.describe.version,
            ty.describe.name
        ),
    );
    w(
        out,
        format!(
            "recording {}: {rate:.0} Hz, center {center:.0} Hz, VFO {:.0} Hz",
            args.iq.display(),
            args.vfo_hz
        ),
    );
    w(
        out,
        format!("settings {}", serde_json::Value::Object(settings.clone())),
    );
    let mut p = PluginProcessor::new(ty, &settings, args.vfo_hz, center, rate)?;
    w(
        out,
        format!(
            "grant {}",
            serde_json::to_string(p.grant()).unwrap_or_default()
        ),
    );
    let channels = if p.grant().audio && p.grant().stereo {
        2
    } else {
        1
    };
    let mut wav = match &args.audio {
        Some(path) => {
            let f = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
            Some(
                crate::record::wav::WavWriter::new(std::io::BufWriter::new(f), channels, 48_000)
                    .map_err(|e| e.to_string())?,
            )
        }
        None => None,
    };
    let block = ((rate / 200.0) as usize).max(1);
    let mut buf = vec![Complex32::new(0.0, 0.0); block];
    let mut sum = RunSummary::default();
    let mut cpu = std::time::Duration::ZERO;
    loop {
        let utc = base + reader.position() as f64 / rate;
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        let t = std::time::Instant::now();
        p.mark(utc, false);
        let a = p.process(&buf[..n]);
        cpu += t.elapsed();
        sum.seconds += n as f64 / rate;
        sum.audio_samples += a.len();
        if let Some(wv) = wav.as_mut() {
            wv.write_f32(&a).map_err(|e| e.to_string())?;
        }
        if ty.failure().is_some() {
            break;
        }
    }
    let t = std::time::Instant::now();
    p.finish();
    cpu += t.elapsed();
    sum.cpu_seconds = cpu.as_secs_f64();
    sum.frames = p.frames_seen();
    sum.level_db = p.meters().level_db;
    sum.failure = ty.failure().map(str::to_string);
    if let Some(wv) = wav {
        wv.finish("").map_err(|e| e.to_string())?;
    }
    w(
        out,
        format!(
            "{:.1} s of signal, {} audio samples, {} frames, level {:.1} dB",
            sum.seconds, sum.audio_samples, sum.frames, sum.level_db
        ),
    );
    let per = if sum.seconds > 0.0 {
        sum.cpu_seconds / sum.seconds
    } else {
        0.0
    };
    w(
        out,
        format!(
            "CPU {:.3} s ({:.1} ms per second of signal, {:.1} % of one core)",
            sum.cpu_seconds,
            per * 1000.0,
            per * 100.0
        ),
    );
    if let Some(f) = &sum.failure {
        w(out, format!("FAILED: {f}"));
    }
    Ok(sum)
}
