//! A clip's sound: its audio track decoded whole when the clip opens, and
//! played while the clip plays. The sound is the clock then: the player
//! shows the frame of the moment the speaker has reached ([`Sound::at`]), so
//! picture and sound stay together however fast frames decode. Paused,
//! stepping and scrubbing are silent.
//!
//! The speaker is Windows' (WASAPI, through cpal). Elsewhere there is none
//! and the clip plays silent, on the frame clock. Where there is one, a clip
//! whose sound does not play says why ([`hear`]).

use ahjo_app_kit::Error;
use std::io::Cursor;
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as Bad;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

/// Decoded sound: samples interleaved by channel.
pub struct Pcm {
    pub samples: Vec<f32>,
    pub rate: u32,
    pub channels: usize,
}

impl Pcm {
    /// Sample frames: one sample from each channel.
    pub fn frames(&self) -> usize {
        self.samples.len() / self.channels.max(1)
    }
}

/// What plays a clip's sound and says how far it has got.
pub trait Sound {
    /// Plays from `from` seconds on.
    fn play(&self, from: f64);
    fn pause(&self);
    /// Where the sound is, in seconds from the clip's start, while it
    /// plays; `None` when it cannot say (no device), and the player keeps
    /// its own clock.
    fn at(&self) -> Option<f64>;
}

/// The clip's first audio track, decoded; `None` when it has none.
pub fn decode(bytes: Vec<u8>) -> Result<Option<Pcm>, Error> {
    let bad = |e: Bad| match e {
        Bad::Unsupported(_) => Error::new(
            "sound_unsupported",
            "its sound is of a kind the Desk does not play (it plays AAC)",
        ),
        e => Error::new("sound_unreadable", format!("its sound does not read: {e}")),
    };
    let source = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
    let mut format = symphonia::default::get_probe()
        .probe(
            &Hint::new(),
            source,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(bad)?;
    let Some(track) = format.default_track(TrackType::Audio) else {
        return Ok(None);
    };
    let Some(params) = track.codec_params.as_ref().and_then(|p| p.audio()) else {
        return Ok(None);
    };
    let id = track.id;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(bad)?;
    let mut pcm = Pcm {
        samples: Vec::new(),
        rate: params.sample_rate.unwrap_or(0),
        channels: params.channels.as_ref().map_or(0, |c| c.count()),
    };
    let mut buf = Vec::new();
    while let Some(packet) = format.next_packet().map_err(bad)? {
        if packet.track_id != id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(audio) => {
                pcm.rate = audio.spec().rate();
                pcm.channels = audio.spec().channels().count();
                audio.copy_to_vec_interleaved(&mut buf);
                pcm.samples.extend_from_slice(&buf);
            }
            // A packet that does not decode is a moment of silence.
            Err(Bad::DecodeError(_)) => {}
            Err(e) => return Err(bad(e)),
        }
    }
    if pcm.rate == 0 || pcm.channels == 0 || pcm.samples.is_empty() {
        return Err(Error::new("sound_unreadable", "none of its sound decoded"));
    }
    Ok(Some(pcm))
}

/// Whether the Desk plays sound here.
pub const SPEAKS: bool = cfg!(windows);

/// What a clip plays its sound with, from its decoded sound and the
/// speaker: the sound, or, where the Desk plays sound and the clip has a
/// track that will not play, why it plays without. A clip with no sound
/// track is silent and says nothing.
pub fn hear(
    decoded: Result<Option<Pcm>, Error>,
    speaks: bool,
    speaker: impl FnOnce(Pcm) -> Result<Box<dyn Sound>, String>,
) -> (Option<Box<dyn Sound>>, Option<String>) {
    if !speaks {
        return (None, None);
    }
    let why = match decoded {
        Ok(None) => return (None, None),
        Ok(Some(pcm)) => match speaker(pcm) {
            Ok(s) => return (Some(s), None),
            Err(why) => why,
        },
        Err(e) => e.message,
    };
    log::warn!("the clip plays without sound: {why}");
    (None, Some(why))
}

/// The system's speaker for `pcm`, where the Desk has one.
#[cfg(windows)]
pub fn speaker(pcm: Pcm) -> Result<Box<dyn Sound>, String> {
    Ok(Box::new(windows::Speaker::open(pcm)?))
}

#[cfg(not(windows))]
pub fn speaker(_: Pcm) -> Result<Box<dyn Sound>, String> {
    Err("this Desk plays no sound".into())
}

#[cfg(windows)]
mod windows {
    use super::{Pcm, Sound};
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{FromSample, SampleFormat, SizedSample};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::mpsc;

    /// Positions are in source sample frames with 16 bits of fraction, so
    /// a device at another rate steps through the sound evenly.
    const ONE: u64 = 1 << 16;

    struct Shared {
        pcm: Pcm,
        playing: AtomicBool,
        at: AtomicU64,
    }

    /// A thread of its own holds the device's stream (which may not move
    /// between threads) until the speaker is dropped.
    pub struct Speaker {
        shared: Arc<Shared>,
        _stop: mpsc::Sender<()>,
    }

    impl Speaker {
        pub fn open(pcm: Pcm) -> Result<Self, String> {
            let shared = Arc::new(Shared {
                pcm,
                playing: AtomicBool::new(false),
                at: AtomicU64::new(0),
            });
            let (stop, stopped) = mpsc::channel::<()>();
            let (ready, opened) = mpsc::channel::<Result<(), String>>();
            let s = shared.clone();
            std::thread::Builder::new()
                .name("desk-sound".into())
                .spawn(move || match stream(s) {
                    Ok(stream) => {
                        let _ = ready.send(Ok(()));
                        let _ = stopped.recv();
                        drop(stream);
                    }
                    Err(e) => {
                        let _ = ready.send(Err(e));
                    }
                })
                .map_err(|e| format!("the speaker did not start: {e}"))?;
            opened
                .recv()
                .map_err(|_| "the speaker stopped before it started".to_string())??;
            Ok(Self {
                shared,
                _stop: stop,
            })
        }
    }

    impl Sound for Speaker {
        fn play(&self, from: f64) {
            let frame = (from.max(0.) * self.shared.pcm.rate as f64) as u64;
            self.shared.at.store(frame * ONE, Ordering::Relaxed);
            self.shared.playing.store(true, Ordering::Release);
        }

        fn pause(&self) {
            self.shared.playing.store(false, Ordering::Release);
        }

        fn at(&self) -> Option<f64> {
            let at = self.shared.at.load(Ordering::Relaxed) as f64 / ONE as f64;
            Some(at / self.shared.pcm.rate as f64)
        }
    }

    fn stream(shared: Arc<Shared>) -> Result<cpal::Stream, String> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or("there is no speaker")?;
        let config = device
            .default_output_config()
            .map_err(|e| format!("the speaker has no settings: {e}"))?;
        let stream = match config.sample_format() {
            SampleFormat::F32 => run::<f32>(&device, config.into(), shared),
            SampleFormat::I16 => run::<i16>(&device, config.into(), shared),
            SampleFormat::I32 => run::<i32>(&device, config.into(), shared),
            other => return Err(format!("the speaker wants {other} samples")),
        }
        .map_err(|e| format!("the speaker did not open: {e}"))?;
        stream
            .play()
            .map_err(|e| format!("the speaker did not start: {e}"))?;
        Ok(stream)
    }

    fn run<T: SizedSample + FromSample<f32>>(
        device: &cpal::Device,
        config: cpal::StreamConfig,
        shared: Arc<Shared>,
    ) -> Result<cpal::Stream, cpal::Error> {
        let out_channels = config.channels as usize;
        let step = (shared.pcm.rate as u64 * ONE) / config.sample_rate.max(1) as u64;
        device.build_output_stream(
            config,
            move |data: &mut [T], _| {
                let pcm = &shared.pcm;
                if !shared.playing.load(Ordering::Acquire) {
                    data.fill(T::from_sample(0.));
                    return;
                }
                let start = shared.at.load(Ordering::Relaxed);
                let mut at = start;
                let (frames, channels) = (pcm.frames(), pcm.channels);
                for out in data.chunks_mut(out_channels) {
                    let i = (at / ONE) as usize;
                    for (c, s) in out.iter_mut().enumerate() {
                        // Past its end the sound is silence, and its clock
                        // goes on for the picture.
                        let v = if i < frames {
                            pcm.samples[i * channels + c.min(channels - 1)]
                        } else {
                            0.
                        };
                        *s = T::from_sample(v);
                    }
                    at += step;
                }
                // A play from elsewhere meanwhile wins.
                let _ = shared
                    .at
                    .compare_exchange(start, at, Ordering::Relaxed, Ordering::Relaxed);
            },
            |e| log::warn!("the speaker: {e}"),
            None,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Half a second of a 440 Hz tone, AAC in MP4, beside a 64x48 picture.
    const TONE: &[u8] = include_bytes!("../tests/fixtures/tone.mp4");
    const RAMP: &[u8] = include_bytes!("../tests/fixtures/ramp.mp4");

    #[test]
    fn a_clips_aac_decodes_to_its_tone() {
        let pcm = decode(TONE.to_vec()).unwrap().expect("a sound");
        assert_eq!((pcm.rate, pcm.channels), (48_000, 2));
        let seconds = pcm.frames() as f64 / pcm.rate as f64;
        assert!((0.45..0.6).contains(&seconds), "{seconds} s");
        // Its pitch, away from its quiet edges: a 440 Hz tone crosses zero
        // 880 times a second.
        let rate = pcm.rate as usize;
        let middle: Vec<f32> = (pcm.samples.iter().step_by(2).copied())
            .skip(rate / 10)
            .take(rate * 3 / 10)
            .collect();
        let crossings = (middle.windows(2))
            .filter(|w| (w[0] < 0.) != (w[1] < 0.))
            .count();
        let hz = crossings as f64 / 2. / 0.3;
        assert!((420.0..460.0).contains(&hz), "{hz} Hz");
    }

    #[test]
    fn a_clip_without_sound_has_none() {
        assert!(decode(RAMP.to_vec()).unwrap().is_none());
        let (sound, why) = hear(decode(RAMP.to_vec()), true, |_| panic!("no speaker"));
        assert!(sound.is_none() && why.is_none());
    }

    /// The tone's track in MP3, which the Desk does not decode.
    const MP3: &[u8] = include_bytes!("../tests/fixtures/tone-mp3.mp4");

    #[test]
    fn a_sound_that_does_not_decode_reaches_the_player_as_its_reason() {
        let (sound, why) = hear(decode(MP3.to_vec()), true, |_| panic!("no speaker"));
        assert!(sound.is_none());
        let why = why.expect("a reason");
        assert_eq!(
            why,
            "its sound is of a kind the Desk does not play (it plays AAC)"
        );
        // And a speaker that does not open says so in its words.
        let (_, why) = hear(decode(TONE.to_vec()), true, |_| {
            Err("there is no speaker".into())
        });
        assert_eq!(why.as_deref(), Some("there is no speaker"));
        // Where the Desk plays no sound, nothing is said.
        let (_, why) = hear(decode(MP3.to_vec()), false, |_| panic!("no speaker"));
        assert_eq!(why, None);
    }
}
