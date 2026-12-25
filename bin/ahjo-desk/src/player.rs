//! A clip on the stage: a decoding thread of its own and the frames it has
//! decoded, kept near the one shown so stepping and scrubbing answer at
//! once. The UI owns the frames (it alone may free them from the GPU);
//! the thread only decodes what it is asked for. While it plays with
//! sound, the sound is the clock ([`Sound::at`]).

use crate::sound::Sound;
use crate::tokens;
use crate::video::{Clip, Decoding};
use gpui::RenderImage;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

pub enum Want {
    /// Decode up to this frame and stop.
    Seek(usize),
    /// Decode from this frame on, a few ahead of the one shown.
    Play(usize),
    /// Decode nothing until asked again.
    Rest,
}

pub enum Out {
    Frame(usize, Arc<RenderImage>),
    Failed(ahjo_app_kit::Error),
}

pub struct Player {
    pub clip: Arc<Clip>,
    frames: BTreeMap<usize, Arc<RenderImage>>,
    bytes: usize,
    /// How many bytes of frames are kept.
    pub cache: usize,
    /// The frame wanted on screen.
    pub at: usize,
    /// The frame last drawn, shown while the wanted one decodes.
    pub drawn: Option<usize>,
    pub playing: bool,
    pub failed: Option<String>,
    shown: Arc<AtomicUsize>,
    want: mpsc::Sender<Want>,
    /// The clip's sound, where it has one and the Desk a speaker.
    pub sound: Option<Box<dyn Sound>>,
    /// Why a clip with sound plays without it, to say beside the frames.
    pub silent: Option<String>,
}

impl Player {
    /// Starts the clip's decoding thread; what it decodes arrives on the
    /// receiver, for the UI to [`Player::keep`].
    pub fn start(clip: Arc<Clip>) -> (Self, async_channel::Receiver<Out>) {
        let (want, wants) = mpsc::channel();
        let (out, outs) = async_channel::unbounded();
        let shown = Arc::new(AtomicUsize::new(0));
        let (c, s) = (clip.clone(), shown.clone());
        let started = std::thread::Builder::new()
            .name("desk-video".into())
            .spawn(move || decode(c, wants, out, s));
        let failed = started
            .err()
            .map(|e| format!("the video thread did not start: {e}"));
        let player = Self {
            clip,
            frames: BTreeMap::new(),
            bytes: 0,
            cache: tokens::VIDEO_CACHE,
            at: 0,
            drawn: None,
            playing: false,
            failed,
            shown,
            want,
            sound: None,
            silent: None,
        };
        let _ = player.want.send(Want::Seek(0));
        (player, outs)
    }

    pub fn frames(&self) -> usize {
        self.clip.frames()
    }

    pub fn seconds(&self, frame: usize) -> f64 {
        frame as f64 / self.clip.fps
    }

    /// The frame to draw: the wanted one when decoded, else the last drawn.
    pub fn image(&mut self) -> Option<Arc<RenderImage>> {
        if let Some(f) = self.frames.get(&self.at) {
            self.drawn = Some(self.at);
            return Some(f.clone());
        }
        self.drawn.and_then(|d| self.frames.get(&d).cloned())
    }

    pub fn has(&self, frame: usize) -> bool {
        self.frames.contains_key(&frame)
    }

    /// Keeps a decoded frame; answers the frames let go to stay in budget,
    /// which the caller frees from the GPU.
    pub fn keep(&mut self, index: usize, image: Arc<RenderImage>) -> Vec<Arc<RenderImage>> {
        let size = (self.clip.width * self.clip.height * 4) as usize;
        if let Some(old) = self.frames.insert(index, image) {
            return vec![old];
        }
        self.bytes += size;
        let mut gone = Vec::new();
        while self.bytes > self.cache && self.frames.len() > 1 {
            // The frame farthest from the one shown goes first.
            let (first, last) = (
                *self.frames.keys().next().unwrap_or(&0),
                *self.frames.keys().next_back().unwrap_or(&0),
            );
            let far = if self.at.abs_diff(first) > self.at.abs_diff(last) {
                first
            } else {
                last
            };
            if let Some(f) = self.frames.remove(&far) {
                gone.push(f);
                self.bytes -= size;
            }
        }
        gone
    }

    /// Every frame kept, to free when the clip leaves the stage.
    pub fn release(&mut self) -> Vec<Arc<RenderImage>> {
        self.bytes = 0;
        std::mem::take(&mut self.frames).into_values().collect()
    }

    /// Every frame but the one shown, to free while the clip rests.
    pub fn thin(&mut self) -> Vec<Arc<RenderImage>> {
        let seen = Some(self.at).filter(|at| self.has(*at)).or(self.drawn);
        let frames = std::mem::take(&mut self.frames).into_iter();
        let (kept, gone): (BTreeMap<_, _>, BTreeMap<_, _>) =
            frames.partition(|(index, _)| Some(*index) == seen);
        self.bytes = kept.len() * (self.clip.width * self.clip.height * 4) as usize;
        self.frames = kept;
        gone.into_values().collect()
    }

    /// Shows `frame`, paused.
    pub fn seek(&mut self, frame: usize) {
        self.playing = false;
        if let Some(s) = &self.sound {
            s.pause();
        }
        self.at = frame.min(self.frames().saturating_sub(1));
        self.shown.store(self.at, Ordering::Relaxed);
        if !self.has(self.at) {
            let _ = self.want.send(Want::Seek(self.at));
        }
    }

    pub fn step(&mut self, by: i64) {
        let to = (self.at as i64 + by).clamp(0, self.frames() as i64 - 1);
        self.seek(to as usize);
    }

    pub fn play(&mut self) {
        if self.at + 1 >= self.frames() {
            self.at = 0;
        }
        self.playing = true;
        self.shown.store(self.at, Ordering::Relaxed);
        let _ = self.want.send(Want::Play(self.at));
        if let Some(s) = &self.sound {
            s.play(self.seconds(self.at));
        }
    }

    pub fn pause(&mut self) {
        self.playing = false;
        if let Some(s) = &self.sound {
            s.pause();
        }
        let _ = self.want.send(Want::Seek(self.at));
    }

    /// Stops where it is, for [`Player::go_on`]: what is decoded ahead is
    /// kept, and nothing more is.
    pub fn rest(&mut self) {
        self.playing = false;
        let _ = self.want.send(Want::Rest);
    }

    /// Plays on from where it rested, decoding on from the frames it has.
    pub fn go_on(&mut self) {
        let ahead = (self.at..self.frames()).find(|i| !self.has(*i));
        self.playing = true;
        self.shown.store(self.at, Ordering::Relaxed);
        if let Some(next) = ahead {
            let _ = self.want.send(Want::Play(next));
        }
    }

    /// The frame last drawn, or the wanted one once it is decoded.
    pub fn seen(&self) -> Option<&Arc<RenderImage>> {
        let drawn = || self.drawn.and_then(|d| self.frames.get(&d));
        self.frames.get(&self.at).or_else(drawn)
    }

    /// A tick of the clock while playing. With sound, the frame of the
    /// sound's moment, or the latest decoded before it while decoding is
    /// behind; without, the next frame if it is here. At the end the clip
    /// starts again.
    pub fn tick(&mut self) {
        if !self.playing {
            return;
        }
        if let Some(now) = self.sound.as_ref().and_then(|s| s.at()) {
            return self.follow(now);
        }
        let next = self.at + 1;
        if next >= self.frames() {
            self.at = 0;
            self.shown.store(0, Ordering::Relaxed);
            let _ = self.want.send(Want::Play(0));
        } else if self.has(next) {
            self.at = next;
            self.shown.store(next, Ordering::Relaxed);
        }
    }
}

impl Player {
    fn follow(&mut self, now: f64) {
        let due = (now.max(0.) * self.clip.fps) as usize;
        if due >= self.frames() {
            self.at = 0;
            self.shown.store(0, Ordering::Relaxed);
            let _ = self.want.send(Want::Play(0));
            if let Some(s) = &self.sound {
                s.play(0.);
            }
            return;
        }
        if let Some((&f, _)) = self.frames.range(self.at..=due).next_back() {
            self.at = f;
        }
        self.shown.store(due, Ordering::Relaxed);
        // A second behind, decoding skips to the sound's moment.
        if self.at + (self.clip.fps.ceil() as usize).max(1) < due {
            let _ = self.want.send(Want::Play(due));
        }
    }
}

/// The decoding thread: one wanted frame at a time, or a run ahead of the
/// one shown while playing. It ends when the player is dropped.
fn decode(
    clip: Arc<Clip>,
    wants: mpsc::Receiver<Want>,
    out: async_channel::Sender<Out>,
    shown: Arc<AtomicUsize>,
) {
    let mut decoding: Option<Decoding<'_>> = None;
    let mut target: Option<usize> = None;
    let mut playing = false;
    loop {
        // Take every request waiting; wait for one when there is no work.
        let next = if target.is_none() {
            wants.recv().ok()
        } else {
            match wants.try_recv() {
                Ok(w) => Some(w),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => return,
            }
        };
        match next {
            Some(Want::Seek(i)) => {
                target = Some(i);
                playing = false;
                continue;
            }
            Some(Want::Play(i)) => {
                target = Some(i);
                playing = true;
                continue;
            }
            Some(Want::Rest) => {
                target = None;
                playing = false;
                continue;
            }
            None if target.is_none() => return,
            None => {}
        }
        let Some(t) = target else { continue };
        if playing && t > shown.load(Ordering::Relaxed) + tokens::VIDEO_AHEAD {
            std::thread::sleep(Duration::from_millis(4));
            continue;
        }
        let fresh = match &decoding {
            None => true,
            Some(d) => d.position() > t || d.group_of(t) > d.group() + 1,
        };
        if fresh {
            match Decoding::at(&clip, t) {
                Ok(d) => decoding = Some(d),
                Err(e) => {
                    let _ = out.send_blocking(Out::Failed(e));
                    target = None;
                    continue;
                }
            }
        }
        let Some(d) = decoding.as_mut() else { continue };
        match d.next_frame() {
            Ok(Some(f)) => {
                if f.index + tokens::VIDEO_BEHIND >= t {
                    let image = picture(f.width, f.height, f.bgra);
                    if out.send_blocking(Out::Frame(f.index, image)).is_err() {
                        return;
                    }
                }
                if f.index >= t {
                    target = playing.then_some(f.index + 1);
                }
            }
            Ok(None) => {
                target = None;
                decoding = None;
            }
            Err(e) => {
                let _ = out.send_blocking(Out::Failed(e));
                target = None;
                decoding = None;
            }
        }
    }
}

fn picture(w: u32, h: u32, bgra: Vec<u8>) -> Arc<RenderImage> {
    let buffer = image::RgbaImage::from_raw(w, h, bgra)
        .unwrap_or_else(|| image::RgbaImage::new(w.max(1), h.max(1)));
    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    const RAMP: &[u8] = include_bytes!("../tests/fixtures/ramp.mp4");

    /// A sound without a device: its clock is set by the test, and it
    /// records what it was told.
    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<(Option<f64>, Vec<String>)>>);

    impl Fake {
        fn set(&self, at: f64) {
            self.0.lock().unwrap().0 = Some(at);
        }
        fn told(&self) -> Vec<String> {
            std::mem::take(&mut self.0.lock().unwrap().1)
        }
    }

    impl Sound for Fake {
        fn play(&self, from: f64) {
            let mut me = self.0.lock().unwrap();
            me.0 = Some(from);
            me.1.push(format!("play {from}"));
        }
        fn pause(&self) {
            self.0.lock().unwrap().1.push("pause".into());
        }
        fn at(&self) -> Option<f64> {
            self.0.lock().unwrap().0
        }
    }

    fn player(decoded: impl IntoIterator<Item = usize>) -> (Player, Fake) {
        let clip = Arc::new(Clip::open(RAMP).unwrap());
        let (mut p, _frames) = Player::start(clip);
        for i in decoded {
            let _ = p.keep(i, picture(1, 1, vec![0; 4]));
        }
        let fake = Fake::default();
        p.sound = Some(Box::new(fake.clone()));
        (p, fake)
    }

    #[test]
    fn while_playing_the_picture_follows_the_sound() {
        let (mut p, sound) = player(0..48);
        let fps = p.clip.fps;
        p.seek(10);
        assert_eq!(sound.told(), ["pause"]);
        p.play();
        assert_eq!(sound.told(), [format!("play {}", 10. / fps)]);
        // However often the frame clock ticks, the frame is the sound's.
        sound.set(20.5 / fps);
        p.tick();
        p.tick();
        assert_eq!(p.at, 20);
        sound.set(30.2 / fps);
        p.tick();
        assert_eq!(p.at, 30);
        // Past the end it starts again, sound and picture.
        sound.set(48.0 / fps);
        p.tick();
        assert_eq!((p.at, sound.told()), (0, vec!["play 0".to_string()]));
        p.pause();
        assert_eq!(sound.told(), ["pause"]);
    }

    #[test]
    fn a_frame_not_yet_decoded_shows_the_latest_before_it() {
        let (mut p, sound) = player((0..=12).chain(40..48));
        p.play();
        sound.set(25.0 / p.clip.fps);
        p.tick();
        assert_eq!(p.at, 12);
        // The decoder is told how far the sound has got.
        assert_eq!(p.shown.load(Ordering::Relaxed), 25);
    }

    #[test]
    fn one_that_rested_plays_on_from_the_frames_it_has() {
        let (mut p, _) = player([]);
        p.sound = None;
        let (want, wants) = mpsc::channel();
        p.want = want;
        for i in 5..9 {
            let _ = p.keep(i, picture(1, 1, vec![0; 4]));
        }
        p.at = 5;
        p.go_on();
        p.tick();
        assert_eq!(p.at, 6);
        p.rest();
        p.tick();
        assert_eq!(p.at, 6, "it stands still");
        let asked: Vec<Want> = wants.try_iter().collect();
        assert!(matches!(asked[..], [Want::Play(9), Want::Rest]));
    }

    #[test]
    fn one_that_rested_long_keeps_the_frame_shown_and_decodes_on_after_it() {
        let (mut p, _) = player(5..9);
        p.sound = None;
        let (want, wants) = mpsc::channel();
        p.want = want;
        p.at = 6;
        assert_eq!(p.thin().len(), 3);
        assert!(p.has(6) && p.seen().is_some());
        p.go_on();
        let asked: Vec<Want> = wants.try_iter().collect();
        assert!(matches!(asked[..], [Want::Play(7)]));
        // The wanted frame is not here yet: the one last drawn stays.
        p.image();
        p.at = 7;
        assert!(p.thin().is_empty() && p.seen().is_some());
    }

    #[test]
    fn without_a_clock_the_frames_step_one_a_tick() {
        let (mut p, _) = player(0..48);
        p.sound = None;
        p.play();
        p.tick();
        p.tick();
        assert_eq!(p.at, 2);
    }
}
