use crate as pmd;
use std::{env, fs, io, path::PathBuf, time::Instant};
const CHUNK_FRAMES: usize = 2048;
const RATE: u32 = 44100;
#[derive(Debug, Clone, Copy)]
struct Timing {
    frames: u64,
    loop_frame: Option<u64>,
}
#[allow(dead_code)]
#[path = "../../../src/pc98.rs"]
mod pc98;
#[cfg(feature = "ym2608")]
#[allow(dead_code)] // Both builds take timing from the shared baseline sequence.
#[path = "../../../src/pmd/sequence.rs"]
mod production;
include!(concat!(env!("OUT_DIR"), "/modules.rs"));

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const USAGE: &str = "thbgm-ym2608 IMAGE.hdi [SCORE] [--seconds N] [--out DIR]\nOmit SCORE to benchmark the entire image. WAV output requires an explicit score.";

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let image = PathBuf::from(args.next().ok_or(USAGE)?);
    let dir = image.parent().ok_or(USAGE)?;
    let mut name = None;
    let mut out = None;
    let mut limit = u64::MAX;
    while let Some(arg) = args.next() {
        match arg.to_str().ok_or(USAGE)? {
            "--seconds" => {
                let seconds = args.next().ok_or(USAGE)?.to_string_lossy().parse::<u32>()?;
                if seconds == 0 {
                    return Err(USAGE.into());
                }
                limit = u64::from(seconds) * u64::from(RATE);
            }
            "--out" => out = Some(PathBuf::from(args.next().ok_or(USAGE)?)),
            s if !s.starts_with('-') && name.is_none() => name = Some(s.to_owned()),
            _ => return Err(USAGE.into()),
        }
    }
    if out.is_some() && name.is_none() {
        return Err(USAGE.into());
    }
    let scores = pc98::load_scores(&image)?;
    let mut total = 0;
    println!("score,engine,frames,loop_frame,first_ms,render_ms,peak,rms,clipped");
    for score in &scores {
        if score.is_mdt()
            || name
                .as_ref()
                .is_some_and(|n| !score.name.eq_ignore_ascii_case(n))
        {
            continue;
        }
        let timing = sequence::measure(&score.data).map_err(|e| format!("{}: {e}", score.name))?;
        let frames = timing.frames.min(limit);
        for engine in [
            "current",
            #[cfg(feature = "ym2608")]
            "ym2608",
        ] {
            let mut wav = if let Some(out) = &out {
                fs::create_dir_all(out)?;
                let stem: String = score
                    .name
                    .chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() || c == '.' {
                            c
                        } else {
                            '_'
                        }
                    })
                    .collect();
                let path = out.join(format!("{stem}-{engine}.wav"));
                let file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                Some(hound::WavWriter::new(
                    io::BufWriter::new(file),
                    hound::WavSpec {
                        channels: 2,
                        sample_rate: RATE,
                        bits_per_sample: 16,
                        sample_format: hound::SampleFormat::Int,
                    },
                )?)
            } else {
                None
            };
            let mut count = 0u64;
            let mut first = None;
            let mut peak = 0u16;
            let mut energy = 0f64;
            let mut clipped = 0;
            let now = Instant::now();
            let mut write = |samples: &[i16]| -> io::Result<()> {
                if first.is_none() {
                    first = Some(now.elapsed());
                }
                count += samples.len() as u64;
                for &s in samples {
                    peak = peak.max(s.unsigned_abs());
                    clipped += usize::from(s.unsigned_abs() >= 32767);
                    energy += f64::from(s) * f64::from(s);
                }
                if let Some(wav) = wav.as_mut() {
                    let mut writer = wav.get_i16_writer(samples.len() as u32);
                    for &s in samples {
                        writer.write_sample(s);
                    }
                    writer.flush().map_err(io::Error::other)?;
                }
                Ok(())
            };
            match engine {
                #[cfg(feature = "ym2608")]
                "ym2608" => production::render(&score.data, dir, frames, &mut write),
                _ => sequence::render(&score.data, dir, frames, &mut write),
            }
            .map_err(|e| format!("{} {engine}: {e}", score.name))?;
            let elapsed = now.elapsed();
            if count != frames * 2 {
                return Err(format!(
                    "{} {engine} produced {count} samples, expected {}",
                    score.name,
                    frames * 2
                )
                .into());
            }
            if let Some(wav) = wav {
                wav.finalize()?;
            }
            let rms = (energy / count as f64).sqrt();
            println!(
                "{},{engine},{frames},{},{:.3},{:.3},{peak},{rms:.2},{clipped}",
                score.name,
                timing.loop_frame.map_or(String::new(), |f| f.to_string()),
                first.unwrap_or_default().as_secs_f64() * 1000.,
                elapsed.as_secs_f64() * 1000.
            );
        }
        total += 1;
    }
    if total == 0 {
        return Err("No matching PMD score in this image".into());
    }
    Ok(())
}
