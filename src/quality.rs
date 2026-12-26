//! What is known about a source, and what its decoded audio measures.
use serde::{Deserialize, Serialize};

use crate::model::{duration_label, regex};

/// The stream as the service describes it, before anything is decoded.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SourceQuality {
    pub codec: Option<String>,
    pub bitrate_kbps: Option<f64>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
    /// The artist's own uploaded file rather than a stream of it.
    pub original_file: bool,
}
impl SourceQuality {
    /// What tells one lossy upload from another.
    pub fn brief(&self) -> String {
        // "mp4a.40.2" means AAC to nobody.
        let codec = self.codec.as_deref().map(|codec| match codec.split('.').next().unwrap_or(codec) {
            "mp4a" => "AAC".into(),
            "opus" => "Opus".into(),
            name => name.to_uppercase(),
        });
        let bitrate = self.bitrate_kbps.map(|value| format!("{} kbps", value.round()));
        [codec, bitrate].into_iter().flatten().collect::<Vec<_>>().join(" · ")
    }
    pub fn label(&self) -> String {
        [
            Some(self.brief()).filter(|brief| !brief.is_empty()),
            self.sample_rate.map(|rate| format!("{} kHz", f64::from(rate) / 1000.0)),
            self.channels.map(|count| match count {
                1 => "mono".into(),
                2 => "stereo".into(),
                _ => format!("{count} channels"),
            }),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Measurement {
    pub file: SourceQuality,
    pub duration: Option<f64>,
    pub integrated_lufs: Option<f64>,
    pub loudness_range: Option<f64>,
    pub sample_peak: Option<f64>,
    pub true_peak: Option<f64>,
    pub attenuation_db: f64,
    /// The source's spectrum, when it could be measured.
    pub spectrum: Option<Spectrum>,
    pub source_codec: Option<String>,
}
/// Where the audio stops abruptly; None when it doesn't.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spectrum {
    pub cutoff_hz: Option<f64>,
}

regex!(DURATION, r"Duration: (\d+):(\d+):([\d.]+)");
regex!(STREAM, r"Audio: (\w+)[^\n]*?, (\d+) Hz, ([^,\n]+)");
regex!(BITRATE, r"Audio: [^\n]*?, ([\d.]+) kb/s");
regex!(CHANNELS, r"(\d+) channels");
regex!(LUFS, r"\bI:\s*(-?(?:[\d.]+|inf)) LUFS");
regex!(RANGE, r"\bLRA:\s*([\d.]+) LU");
regex!(TRUE_PEAK, r"Peak:\s*(-?(?:[\d.]+|inf)) dBFS");
regex!(SAMPLE_PEAK, r"Peak level dB:\s*(-?(?:[\d.]+|inf))");

/// Reads FFmpeg's log. `bytes` is the file's size, for an average bitrate when
/// the stream lists none.
pub fn parse_measurement(log: &str, bytes: u64) -> Measurement {
    // The output section describes FFmpeg's decoded PCM, not this file.
    let input = log.split("Output #").next().unwrap_or(log);
    let duration = DURATION.captures(input).and_then(|found| {
        let part = |index: usize| found[index].parse::<f64>().ok();
        Some(part(1)? * 3600.0 + part(2)? * 60.0 + part(3)?)
    });
    // Running values precede the summary; the last one is the verdict.
    let last =
        |pattern: &regex::Regex| pattern.captures_iter(log).last().and_then(|found| found[1].parse::<f64>().ok());
    let stream = STREAM.captures(input);
    let channels = stream.as_ref().and_then(|stream| match &stream[3] {
        layout if layout.contains("stereo") => Some(2),
        layout if layout.contains("mono") => Some(1),
        layout if layout.contains("5.1") => Some(6),
        layout if layout.contains("7.1") => Some(8),
        layout => CHANNELS.captures(layout)?[1].parse().ok(),
    });
    Measurement {
        file: SourceQuality {
            codec: stream.as_ref().map(|stream| stream[1].to_string()),
            sample_rate: stream.as_ref().and_then(|stream| stream[2].parse().ok()),
            channels,
            bitrate_kbps: BITRATE
                .captures(input)
                .and_then(|found| found[1].parse().ok())
                .or_else(|| duration.filter(|x| *x > 0.0).map(|x| bytes as f64 * 8.0 / x / 1000.0)),
            original_file: false,
        },
        duration,
        integrated_lufs: last(&LUFS),
        loudness_range: last(&RANGE),
        true_peak: last(&TRUE_PEAK),
        sample_peak: last(&SAMPLE_PEAK),
        ..Measurement::default()
    }
}
/// Gain that brings a peak down to `target`. Never boosts a quiet master.
pub fn headroom(true_peak: f64, target: f64) -> f64 {
    if true_peak.is_finite() { (target - true_peak).min(0.0) } else { 0.0 }
}
pub fn length_warning(expected: Option<f64>, actual: Option<f64>) -> Option<String> {
    let (expected, actual) = (expected?, actual?);
    ((expected - actual).abs() > f64::max(3.0, expected * 0.03)).then(|| {
        format!(
            "Expected {} but got {}. This may be a preview or a different version.",
            duration_label(Some(expected)),
            duration_label(Some(actual))
        )
    })
}

// Lossy encoders discard everything above a fixed frequency: Opus at 20 kHz by
// design, low-bitrate AAC and MP3 around 16 kHz. Music rolls off gradually, so
// a sudden drop to near silence is the signature lossless checkers look for.
const FFT_SIZE: usize = 4096;
const MAX_FRAMES: usize = 600;
const BAND_HZ: f64 = 250.0;
const CUTOFF_DROP_DB: f64 = 30.0;
const QUIETEST_BAND_DB: f64 = -125.0;
fn fft(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut size = 2;
    while size <= n {
        let half = size / 2;
        let angle = -2.0 * std::f64::consts::PI / size as f64;
        for k in 0..half {
            let (wi, wr) = (angle * k as f64).sin_cos();
            for a in (k..n).step_by(size) {
                let b = a + half;
                let tr = re[b] * wr - im[b] * wi;
                let ti = re[b] * wi + im[b] * wr;
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
            }
        }
        size *= 2;
    }
}
/// The frequency a mono signal stops at, judged on its louder half so a quiet
/// intro or outro can't suggest a limit the music itself doesn't have.
pub fn spectral_cutoff(samples: &[f32], sample_rate: u32) -> Option<f64> {
    if samples.len() < FFT_SIZE {
        return None;
    }
    let hann: Vec<f64> = (0..FFT_SIZE)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / (FFT_SIZE - 1) as f64).cos())
        .collect();
    let gain = hann.iter().sum::<f64>() / 2.0;
    let hop = FFT_SIZE.max((samples.len() - FFT_SIZE) / MAX_FRAMES);
    let bins = FFT_SIZE / 2;
    let mut frames: Vec<(f64, Vec<f64>)> = (0..=samples.len() - FFT_SIZE)
        .step_by(hop)
        .map(|at| {
            let mut re: Vec<f64> =
                samples[at..at + FFT_SIZE].iter().zip(&hann).map(|(x, w)| f64::from(*x) * w).collect();
            let mut im = vec![0.0; FFT_SIZE];
            fft(&mut re, &mut im);
            let power: Vec<f64> = (0..bins).map(|i| (re[i] * re[i] + im[i] * im[i]) / (gain * gain)).collect();
            (power.iter().sum(), power)
        })
        .collect();
    frames.sort_by(|a, b| b.0.total_cmp(&a.0));
    let loud = &frames[..frames.len().div_ceil(2)];
    let bin_hz = f64::from(sample_rate) / FFT_SIZE as f64;
    let band_count = (f64::from(sample_rate) / 2.0 / BAND_HZ) as usize;
    let levels: Vec<f64> = (0..band_count)
        .map(|band| {
            let from = (band as f64 * BAND_HZ / bin_hz) as usize;
            let to = (((band + 1) as f64 * BAND_HZ / bin_hz) as usize).max(from + 1);
            let sum: f64 = loud.iter().map(|(_, power)| power[from..to.min(bins)].iter().sum::<f64>()).sum();
            10.0 * (sum / (loud.len() * (to - from)) as f64 + 1e-30).log10()
        })
        .collect();
    // A kilohertz of transition is allowed; all of the spectrum beyond it must
    // stay far below the kilohertz before it.
    let span = (1000.0 / BAND_HZ) as usize;
    for edge in (8000.0 / BAND_HZ) as usize..band_count.saturating_sub(span) {
        let below = levels[edge - span..edge].iter().sum::<f64>() / span as f64;
        let above = levels[edge + span..].iter().copied().fold(f64::NEG_INFINITY, f64::max);
        if below < QUIETEST_BAND_DB || below - above < CUTOFF_DROP_DB {
            continue;
        }
        let mut top = edge - 1;
        while top + 1 < band_count && levels[top + 1] > below - 12.0 {
            top += 1;
        }
        return Some(top as f64 * BAND_HZ);
    }
    None
}
pub fn khz(hz: f64) -> String {
    format!("{} kHz", (hz / 100.0).round() / 10.0)
}
fn lossy(codec: &str) -> bool {
    ["opus", "vorbis", "aac", "mp4a", "mp3", "mp2", "ac3", "eac3", "wma"].iter().any(|x| codec.starts_with(x))
}
/// How good a source is likely to sound, up to 100: what its bitrate is worth in
/// its codec, and how much of the audible range survived. It ranks uploads of
/// one recording; it doesn't grade the recording.
pub fn score(quality: &SourceQuality, spectrum: Spectrum) -> f64 {
    const AUDIBLE: f64 = 20000.0;
    let codec = quality.codec.as_deref().unwrap_or("").to_lowercase();
    let range = spectrum.cutoff_hz.unwrap_or(AUDIBLE).min(AUDIBLE) / AUDIBLE;
    if !codec.is_empty() && !lossy(&codec) && spectrum.cutoff_hz.is_none() {
        return 100.0;
    }
    // Newer codecs keep more at the same size. MP3 is the yardstick.
    let worth = if codec.starts_with("opus") {
        1.6
    } else if codec.starts_with("mp4a") || codec.starts_with("aac") || codec.starts_with("vorbis") {
        1.35
    } else {
        1.0
    };
    // A lossless file with a cutoff holds a lossy one, whatever its size.
    let rate = quality.bitrate_kbps.unwrap_or(128.0).min(320.0) * worth;
    let kept = rate.min(320.0) / 320.0;
    // A generous bitrate with a low ceiling was encoded twice.
    let encoded_twice = if rate > 190.0 && range < 0.85 { 15.0 } else { 0.0 };
    kept * 55.0 + range * 40.0 - encoded_twice
}
/// Plain language for what the measurement does and doesn't show.
pub fn verdict(value: &Measurement) -> Option<String> {
    let cutoff = value.spectrum?.cutoff_hz;
    if let Some(codec) = value.source_codec.as_deref().filter(|codec| lossy(codec)) {
        let ends = cutoff.map(|hz| format!(" Its audio ends at {}.", khz(hz))).unwrap_or_default();
        return Some(format!(
            "Lossy source ({codec}).{ends} A lossless export keeps it from getting worse but can't restore what's missing."
        ));
    }
    Some(match cutoff {
        Some(hz) => format!(
            "Audio stops abruptly at {}. That usually means it came from a lossy file, even in a lossless format.",
            khz(hz)
        ),
        None => "No lossy cutoff found. That supports a genuine lossless source but doesn't prove one.".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Evenly spaced partials falling at about 3 dB per octave, like music.
    fn tones(rate: u32, top_hz: f64) -> Vec<f32> {
        let partials: Vec<(f64, f64)> = std::iter::successors(Some(200.0), |hz| Some(hz + 83.0))
            .take_while(|hz| *hz < top_hz)
            .map(|hz| (hz, 0.02 / f64::sqrt(hz / 200.0)))
            .collect();
        (0..rate as usize)
            .map(|i| {
                let time = i as f64 / f64::from(rate);
                partials.iter().map(|(hz, amp)| amp * (2.0 * std::f64::consts::PI * hz * time + hz).sin()).sum::<f64>()
                    as f32
            })
            .collect()
    }
    #[test]
    fn finds_the_wall_a_lossy_encoder_leaves() {
        assert!((spectral_cutoff(&tones(48000, 20000.0), 48000).unwrap() - 20000.0).abs() <= 500.0);
        assert!((spectral_cutoff(&tones(44100, 16000.0), 44100).unwrap() - 16000.0).abs() <= 500.0);
    }
    #[test]
    fn full_band_silence_and_scraps_have_no_cutoff() {
        assert_eq!(spectral_cutoff(&tones(44100, 22050.0), 44100), None);
        assert_eq!(spectral_cutoff(&vec![0.0; 48000], 48000), None);
        assert_eq!(spectral_cutoff(&[0.0; 100], 48000), None);
    }
    #[test]
    fn reads_the_input_not_the_decoded_output() {
        let log = "Input #0\n  Duration: 00:03:20.50, start: 0\n  Stream #0:0: Audio: opus, 48000 Hz, stereo, fltp\nOutput #0\n  Stream #0:0: Audio: pcm_s16le, 48000 Hz, stereo, s16, 1536 kb/s\n I: -70.0 LUFS\n I: -9.5 LUFS\n LRA: 4.1 LU\n Peak: 1.3 dBFS\nPeak level dB: 0.2";
        let value = parse_measurement(log, 3_200_000);
        assert_eq!(value.duration, Some(200.5));
        assert_eq!(value.file.bitrate_kbps.map(f64::round), Some(128.0));
        assert_eq!((value.integrated_lufs, value.true_peak, value.sample_peak), (Some(-9.5), Some(1.3), Some(0.2)));
        assert_eq!(parse_measurement("Peak: -inf dBFS", 0).true_peak, Some(f64::NEG_INFINITY));
    }
    #[test]
    fn better_sources_score_higher() {
        let grade = |codec: &str, kbps: f64, cutoff_hz: Option<f64>| {
            score(
                &SourceQuality { codec: Some(codec.into()), bitrate_kbps: Some(kbps), ..Default::default() },
                Spectrum { cutoff_hz },
            )
        };
        let best_first = [
            grade("flac", 900.0, None),
            grade("mp4a.40.2", 256.0, Some(20000.0)),
            grade("opus", 130.0, Some(20000.0)),
            grade("mp4a.40.2", 160.0, Some(16000.0)),
            grade("mp3", 128.0, Some(16000.0)),
        ];
        assert!(best_first.is_sorted_by(|a, b| a > b), "{best_first:?}");
        // FLAC made from a 128 kbps file is no better than a good stream.
        assert!(grade("flac", 900.0, Some(16000.0)) < grade("opus", 130.0, Some(20000.0)));
    }
    #[test]
    fn headroom_only_attenuates() {
        assert_eq!(headroom(-4.0, -1.0), 0.0);
        assert_eq!(headroom(1.0, -1.0), -2.0);
        assert_eq!(headroom(f64::NEG_INFINITY, -1.0), 0.0);
    }
    #[test]
    fn previews_are_noticed() {
        assert!(length_warning(Some(240.0), Some(30.0)).unwrap().contains("preview"));
        assert!(length_warning(Some(240.0), Some(239.0)).is_none());
    }
}
