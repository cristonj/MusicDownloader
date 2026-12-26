//! Conversion, measurement, and preview decoding, through FFmpeg.
#![allow(clippy::useless_vec)] // `args!` builds lists that are often extended.
use std::{
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};

use crate::{
    model::{Format, Preferences, Provider, Track},
    quality::{Measurement, Spectrum, headroom, parse_measurement, spectral_cutoff},
    tools,
    util::{Cancel, Error, Result, Slots, command, run},
};

/// Encoders use a core each. Leave some for everything else.
static CONVERSIONS: LazyLock<Slots> =
    LazyLock::new(|| Slots::new((std::thread::available_parallelism().map_or(2, usize::from) / 2).clamp(1, 6)));
// FFmpeg's default resampler leaves a 44.1-to-48 kHz image at -23 dB and rolls
// off by -3.6 dB at 21.5 kHz; these settings measure -61 dB and -0.04 dB.
fn resample(rate: u32) -> String {
    format!(
        "aresample={rate}:filter_size=256:phase_shift=14:linear_interp=1:cutoff=0.99:filter_type=kaiser:kaiser_beta=16:internal_sample_fmt=dblp"
    )
}
/// Runs FFmpeg and returns its log, or None if it failed.
fn ffmpeg(arguments: &[String], cancel: &Cancel, line: impl Fn(&str) -> bool + Sync) -> Result<Option<String>> {
    tools::ensure(cancel, |_, _| {})?;
    let mut ffmpeg = command(&tools::ffmpeg());
    ffmpeg.args(["-hide_banner", "-nostdin", "-y"]).args(arguments);
    let output = run(ffmpeg, cancel, None, line)?;
    Ok(output.status.success().then_some(output.stderr))
}
macro_rules! args {
    ($($value:expr),* $(,)?) => { vec![$($value.to_string()),*] };
}
fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn measure_file(path: &Path, cancel: &Cancel) -> Result<Measurement> {
    let log = ffmpeg(
        &args![
            "-nostats",
            "-i",
            text(path),
            "-map",
            "0:a:0",
            "-vn",
            "-af",
            "ebur128=peak=true:framelog=verbose,astats=metadata=0:reset=0",
            "-f",
            "null",
            "-"
        ],
        cancel,
        |_| false,
    )?
    .ok_or_else(|| Error::other("This audio could not be read. The file may be damaged."))?;
    Ok(parse_measurement(&log, fs::metadata(path)?.len()))
}
/// Two minutes from the middle is plenty to find a cutoff. It only ever adds
/// information, so a failure leaves the rest of a measurement untouched.
fn measure_spectrum(path: &Path, info: &Measurement, cancel: &Cancel) -> Option<Spectrum> {
    const SECONDS: f64 = 120.0;
    let start = info.duration.map_or(0.0, |length| ((length - SECONDS) / 2.0).max(0.0));
    let input = args!["-ss", format!("{start:.2}"), "-i", text(path)];
    decode_spectrum(input, SECONDS, info.file.sample_rate, cancel).ok()
}
fn decode_spectrum(mut arguments: Vec<String>, seconds: f64, rate: Option<u32>, cancel: &Cancel) -> Result<Spectrum> {
    let work = tools::work_folder()?;
    let pcm = work.path().join("spectrum.pcm");
    arguments.extend(args![
        "-map",
        "0:a:0",
        "-vn",
        "-t",
        seconds,
        "-ac",
        "1",
        "-c:a",
        "pcm_f32le",
        "-f",
        "f32le",
        text(&pcm)
    ]);
    let log = ffmpeg(&arguments, cancel, |_| false)?;
    let log = log.ok_or_else(|| Error::other("This source could not be sampled."))?;
    let rate = rate
        .or_else(|| parse_measurement(&log, 0).file.sample_rate)
        .ok_or_else(|| Error::other("This source could not be sampled."))?;
    let samples: Vec<f32> =
        fs::read(&pcm)?.as_chunks::<4>().0.iter().map(|x| f32::from_le_bytes([x[0], x[1], x[2], x[3]])).collect();
    if samples.len() < rate as usize {
        return Err(Error::other("This source could not be sampled."));
    }
    Ok(Spectrum { cutoff_hz: spectral_cutoff(&samples, rate) })
}
/// Judges a remote stream from its first minute, without downloading the rest.
pub fn sample_stream(info: &crate::extractor::Extracted, cancel: &Cancel) -> Result<Spectrum> {
    let url = info.url.clone().filter(|url| url.starts_with("https://") || url.starts_with("http://"));
    let url = url.ok_or_else(|| Error::other("This source could not be sampled."))?;
    // YouTube refuses a new stream until its stated time.
    if let Some(at) = info.available_at {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        let wait = (at + 0.25 - now.as_secs_f64()).clamp(0.0, 25.0);
        cancel.sleep(std::time::Duration::from_secs_f64(wait))?;
    }
    let headers: String = info
        .http_headers
        .iter()
        .flatten()
        .filter(|(name, value)| !name.contains(['\r', '\n']) && !value.contains(['\r', '\n']))
        .map(|(name, value)| format!("{name}: {value}\r\n"))
        .collect();
    // Fifteen seconds of silence from the server ends it, and a playlist can
    // only lead to other web addresses.
    let limits = args!["-rw_timeout", "15000000", "-protocol_whitelist", "http,https,httpproxy,tls,tcp,crypto"];
    decode_spectrum([limits, args!["-headers", headers, "-i", url]].concat(), 60.0, None, cancel)
}
pub fn measure(path: &Path, cancel: &Cancel) -> Result<Measurement> {
    let _slot = CONVERSIONS.take(cancel)?;
    let mut value = measure_file(path, cancel)?;
    value.spectrum = measure_spectrum(path, &value, cancel);
    value.source_codec = value.file.codec.clone();
    Ok(value)
}
/// Decodes anything FFmpeg reads into a WAV the player can stream from disk.
pub fn decode_preview(input: &Path, output: &Path, cancel: &Cancel) -> Result<()> {
    ffmpeg(
        &args![
            "-i",
            text(input),
            "-map",
            "0:a:0",
            "-vn",
            "-ac",
            "2",
            "-ar",
            "48000",
            "-c:a",
            "pcm_s16le",
            text(output)
        ],
        cancel,
        |_| false,
    )?
    .map(drop)
    .ok_or_else(|| Error::other("This audio can't be played. The file may be damaged."))
}

fn codec(prefs: &Preferences) -> Vec<String> {
    let bitrate = format!("{}k", prefs.bitrate);
    let deep = prefs.bit_depth == 24;
    match prefs.format {
        Format::Original => args!["-c:a", "copy"],
        Format::Mp3 => args!["-c:a", "libmp3lame", "-b:a", bitrate, "-compression_level", "0", "-id3v2_version", "3"],
        Format::M4a => args!["-c:a", "aac", "-b:a", bitrate, "-movflags", "+faststart"],
        Format::Flac => {
            args!["-c:a", "flac", "-sample_fmt", if deep { "s32" } else { "s16" }, "-compression_level", "8"]
        }
        Format::Wav => args!["-c:a", if deep { "pcm_s24le" } else { "pcm_s16le" }],
        Format::Aiff => args!["-c:a", if deep { "pcm_s24be" } else { "pcm_s16be" }, "-write_id3v2", "1"],
        Format::Ogg => {
            let quality = match prefs.bitrate {
                128 => 4,
                192 => 6,
                256 => 8,
                _ => 10,
            };
            args!["-c:a", "libvorbis", "-q:a", quality]
        }
        Format::Opus => {
            args!["-c:a", "libopus", "-b:a", bitrate, "-vbr", "on", "-compression_level", "10", "-application", "audio"]
        }
    }
}
/// The rate to resample to, if the format or the listener asks for one.
fn target_rate(prefs: &Preferences, source: Option<u32>) -> Option<u32> {
    let wanted = match (prefs.format, prefs.sample_rate.or(source)) {
        (Format::Opus, _) => Some(48000),
        // MP3 stops at 48 kHz.
        (Format::Mp3, Some(rate)) if rate > 48000 => Some(48000),
        (_, rate) => rate,
    };
    wanted.filter(|rate| source != Some(*rate))
}
pub struct Converted {
    pub path: PathBuf,
    pub measurement: Option<Measurement>,
}
/// Converts into `folder`. Conversions are measured after encoding, and peak
/// protection is checked against the finished file rather than assumed.
#[allow(clippy::too_many_arguments)]
pub fn convert(
    input: &Path,
    remux_to: Option<&str>,
    track: &Track,
    lyrics: Option<&str>,
    prefs: &Preferences,
    folder: &Path,
    cancel: &Cancel,
    progress: impl Fn(f32) + Sync,
) -> Result<Converted> {
    let original = prefs.format == Format::Original;
    let given = input.extension().and_then(|extension| extension.to_str()).unwrap_or("");
    let extension = match (original, remux_to) {
        // Names and a cover go in beside the audio, which is copied as it is.
        (true, None) if track.provider != Provider::Local && ["mp3", "m4a", "flac"].contains(&given) => given,
        (true, None) => return Ok(Converted { path: input.into(), measurement: None }),
        (true, Some(extension)) => extension,
        _ => prefs.format.extension(),
    };
    let _slot = CONVERSIONS.take(cancel)?;
    let output = folder.join(format!("output.{extension}"));
    let mut tags = args!["-map_metadata", "0"];
    if track.provider != Provider::Local {
        tags.extend(args!["-metadata", format!("title={}", track.title)]);
        if !track.artist.is_empty() {
            tags.extend(args!["-metadata", format!("artist={}", track.artist)]);
        }
        if let Some(album) = &track.collection {
            tags.extend(args!["-metadata", format!("album={album}")]);
        }
        if let Some(number) = track.number {
            tags.extend(args!["-metadata", format!("track={number}")]);
        }
        if let Some(license) = &track.license {
            tags.extend(args!["-metadata", format!("copyright={license}")]);
        }
        if let Some(lyrics) = lyrics {
            tags.extend(args!["-metadata", format!("lyrics={lyrics}")]);
        }
    }
    // Other containers hold pictures in ways FFmpeg doesn't write.
    let cover = folder.join("cover.jpg");
    let covered = ["mp3", "m4a", "flac"].contains(&extension)
        && track.artwork.as_deref().is_some_and(|url| crate::art::save_cover(url, &cover).is_some());
    let pictures = if covered {
        args!["-i", text(&cover), "-map", "0:a:0", "-map", "1:v:0", "-c:v", "copy", "-disposition:v", "attached_pic"]
    } else {
        args!["-map", "0:a:0", "-vn"]
    };
    let unconverted = || Error::other("This audio could not be converted. Try Original or another format.");
    if original {
        let mut arguments = args!["-i", text(input)];
        arguments.extend(pictures);
        arguments.extend(args!["-c:a", "copy"]);
        arguments.extend(tags);
        arguments.push(text(&output));
        return match (ffmpeg(&arguments, cancel, |_| false)?, remux_to) {
            (Some(_), _) => Ok(Converted { path: output, measurement: None }),
            (None, None) => Ok(Converted { path: input.into(), measurement: None }),
            (None, Some(_)) => Err(unconverted()),
        };
    }
    let source = measure_file(input, cancel)?;
    let spectrum = measure_spectrum(input, &source, cancel);
    progress(0.2);
    if prefs.format == Format::Opus && source.file.channels.is_some_and(|count| count > 2) {
        return Err(Error::other("Opus export supports mono or stereo. Choose Original to keep surround audio."));
    }
    let protect = prefs.protect_peaks;
    let unmeasured =
        || Error::other("This source's peaks could not be measured. Try another source, or turn off peak protection.");
    let mut gain = if protect { headroom(source.true_peak.ok_or_else(unmeasured)?, -1.2) } else { 0.0 };
    const PASSES: usize = 3;
    for pass in 1..=PASSES {
        let mut filters = Vec::new();
        if gain < 0.0 {
            filters.push(format!("volume={gain:.6}dB:precision=double"));
        }
        filters.extend(target_rate(prefs, source.file.sample_rate).map(resample));
        // Quantization comes last, after any resampling.
        if prefs.format.lossless() {
            filters.push(format!("aresample=dither_method=triangular:output_sample_bits={}", prefs.bit_depth));
        }
        let mut arguments = args!["-i", text(input)];
        arguments.extend(pictures.iter().cloned());
        arguments.extend(codec(prefs));
        if !filters.is_empty() {
            arguments.extend(args!["-af", filters.join(",")]);
        }
        arguments.extend(tags.iter().cloned());
        // Lets players even out loudness without touching the audio.
        if let Some(loudness) = source.integrated_lufs.filter(|value| *value > -60.0) {
            arguments.extend(args!["-metadata", format!("REPLAYGAIN_TRACK_GAIN={:.2} dB", -18.0 - (loudness + gain))]);
        }
        arguments.extend(args!["-nostats", "-progress", "pipe:1", text(&output)]);
        ffmpeg(&arguments, cancel, |line| {
            if let (Some(time), Some(total)) = (line.strip_prefix("out_time_us="), source.duration) {
                let done = time.parse::<f64>().unwrap_or(0.0) / 1e6 / total.max(0.1);
                progress(0.2 + 0.6 * done.clamp(0.0, 1.0) as f32);
            }
            true
        })?
        .ok_or_else(unconverted)?;
        let mut measured = measure_file(&output, cancel)?;
        if protect {
            let peak = measured.true_peak.ok_or_else(unmeasured)?;
            if peak > -1.0 {
                if pass == PASSES {
                    return Err(Error::other(
                        "Peak protection could not reach its target. Choose Original or another format.",
                    ));
                }
                // Encoders overshoot; correct by what this one actually did.
                gain += headroom(peak, -1.2);
                continue;
            }
        }
        measured.attenuation_db = gain;
        measured.spectrum = spectrum;
        measured.source_codec = source.file.codec.clone();
        progress(1.0);
        return Ok(Converted { path: output, measurement: Some(measured) });
    }
    Err(unconverted())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_resamples_when_something_asks() {
        let prefs = |format, sample_rate| Preferences { format, sample_rate, ..Preferences::default() };
        assert_eq!(target_rate(&prefs(Format::Flac, None), Some(44100)), None);
        assert_eq!(target_rate(&prefs(Format::Flac, Some(48000)), Some(48000)), None);
        assert_eq!(target_rate(&prefs(Format::Flac, Some(48000)), Some(44100)), Some(48000));
        assert_eq!(target_rate(&prefs(Format::Opus, None), Some(44100)), Some(48000));
        assert_eq!(target_rate(&prefs(Format::Mp3, Some(96000)), Some(44100)), Some(48000));
    }
    /// Converts a deliberately clipping tone to every format, as listeners do.
    #[test]
    #[ignore = "needs the audio converter"]
    fn every_format_protects_peaks_and_keeps_its_length() {
        let cancel = Cancel::default();
        let work = tempfile::tempdir().unwrap();
        let input = work.path().join("in.wav");
        // Full scale at an awkward phase: its true peak is above its samples.
        ffmpeg(
            &args![
                "-f",
                "lavfi",
                "-i",
                "aevalsrc=0.999*sin(2*PI*11025*t+PI/4)*1.4|0.5*sin(440*2*PI*t):s=44100:d=5",
                "-c:a",
                "pcm_f32le",
                text(&input)
            ],
            &cancel,
            |_| false,
        )
        .unwrap()
        .unwrap();
        let formats: Vec<Format> = Format::ALL.into_iter().filter(|format| *format != Format::Original).collect();
        crate::util::parallel(&formats, 4, |_, format| {
            let folder = tempfile::tempdir().unwrap();
            let mut track = Track::new("Tïtle", "Artist", Provider::YouTube);
            track.collection = Some("Album".into());
            let prefs = Preferences { format: *format, ..Preferences::default() };
            let done = convert(&input, None, &track, Some("la la"), &prefs, folder.path(), &cancel, |_| {}).unwrap();
            let value = done.measurement.unwrap();
            assert!(value.true_peak.unwrap() <= -1.0, "{format:?} {:?}", value.true_peak);
            assert!(value.attenuation_db < 0.0);
            assert!((value.duration.unwrap() - 5.0).abs() < 0.1, "{format:?} {:?}", value.duration);
            let log = ffmpeg(&args!["-i", text(&done.path), "-f", "null", "-"], &cancel, |_| false).unwrap().unwrap();
            assert!(log.contains("Tïtle") && log.contains("Album"), "{format:?} lost its tags: {log}");
        });
    }
}
