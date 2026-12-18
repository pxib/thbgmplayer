//! Create a level-matched listening reel from the four unmodified WAV pairs.
use hound::{SampleFormat, WavReader, WavSpec, WavWriter};
use std::{fs::OpenOptions, io::BufWriter, path::Path};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const RATE: usize = 44100;
const FRAMES: usize = 10 * RATE;
const SPEC: WavSpec = WavSpec {
    channels: 2,
    sample_rate: RATE as u32,
    bits_per_sample: 16,
    sample_format: SampleFormat::Int,
};

fn excerpt(path: &Path, second: u32) -> Result<Vec<f32>> {
    let mut input = WavReader::open(path)?;
    if input.spec() != SPEC {
        return Err(format!("Unexpected WAV format in {}", path.display()).into());
    }
    input.seek(second * RATE as u32)?;
    let mut audio = Vec::with_capacity(2 * FRAMES);
    let mut energy = 0.;
    for (n, s) in input.samples::<i16>().take(2 * FRAMES).enumerate() {
        let i = n / 2;
        let fade = (i.min(FRAMES - 1 - i) as f32 / 1323.).min(1.);
        let sample = f32::from(s?) * fade;
        energy += f64::from(sample).powi(2);
        audio.push(sample);
    }
    if audio.len() != 2 * FRAMES || energy == 0. {
        return Err(format!("Short or silent excerpt in {}", path.display()).into());
    }
    let rms = (energy / audio.len() as f64).sqrt() as f32;
    for s in &mut audio {
        *s /= rms;
    }
    Ok(audio)
}

fn main() -> Result<()> {
    let dir = Path::new("target/listen");
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dir.join("A-B.wav"))?;
    let mut writer = WavWriter::new(BufWriter::new(file), SPEC)?;
    for (name, start) in [
        ("BOSS1.M", 8),
        ("00MM.M", 23),
        ("ST02.M86", 20),
        ("ST01.M2", 15),
    ] {
        let a = excerpt(&dir.join(format!("{name}-current.wav")), start)?;
        let b = excerpt(&dir.join(format!("{name}-ym2608.wav")), start)?;
        let peak = a.iter().chain(&b).fold(0f32, |m, s| m.max(s.abs()));
        let gain = 3200f32.min(30000. / peak);
        for s in a.iter().chain(&b) {
            writer.write_sample((s * gain).round() as i16)?;
        }
    }
    writer.finalize()?;
    Ok(())
}
