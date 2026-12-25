//! The stage at rest, moving: where nothing is shown to judge, a world with
//! a clip of its stage plays it over the still, without a seam or a sound.
//! It moves only while someone is there, as the air does (`air`): it stops
//! once that sleeps, when the window is behind another or the stage is no
//! longer drawn, and stands at the frame it had. Then nothing is decoded or
//! drawn, and after a while only that frame is kept. Under reduced motion the
//! clip is never fetched.

use crate::app::DeskApp;
use crate::desk;
use crate::player::{Out, Player};
use crate::tokens;
use crate::video::Clip;
use crate::world::Loop;
use ahjo_app_kit::Error;
use gpui::{Context, Pixels, RenderImage, Size};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The clip of a stage at rest: one at a time.
#[derive(Default)]
pub struct Rest {
    /// The desk whose stage it is, and which of its clips.
    of: Option<(usize, Loop)>,
    /// None while it is fetched, or when it does not play.
    player: Option<Player>,
    /// When it did not come, or did not play.
    failed: Option<Instant>,
    /// The clip he was told does not play.
    told: Option<(usize, Loop)>,
    /// Frames shown since it began to come up over the still.
    risen: usize,
    /// The room it was last drawn in, until the next turn takes it.
    pub(crate) seen: Rc<Cell<Option<Size<Pixels>>>>,
    room: (f32, f32),
    unseen: usize,
    /// Which run of the clock is the present one.
    turn: u64,
}

impl DeskApp {
    /// Which clip desk `d`'s stage moves by in the room it has.
    fn stage_loop(&self, d: usize) -> Option<(usize, Loop)> {
        let room = self.rest.seen.get().map(sides).unwrap_or(self.rest.room);
        Some((d, self.world(d)?.loop_for(room)?))
    }

    /// Whether desk `d`'s stage moves by a clip, or will once it is here.
    pub(crate) fn stage_moves(&self, d: usize) -> bool {
        let of = self.stage_loop(d);
        of.is_some() && !(self.rest.failed.is_some() && self.rest.of == of)
    }

    /// The frame of desk `d`'s stage to draw over its still, and how much of
    /// it shows.
    pub(crate) fn moving_stage(
        &self,
        d: usize,
        cx: &Context<Self>,
    ) -> Option<(Arc<RenderImage>, f32)> {
        if cx.reduce_motion() || self.stage_loop(d) != self.rest.of {
            return None;
        }
        let player = self.rest.player.as_ref()?;
        let rise = (player.clip.fps * tokens::REST_RISE_S).max(1.);
        let shows = (self.rest.risen as f64 / rise).min(1.) as f32;
        Some((player.seen()?.clone(), shows))
    }

    /// Someone is at desk `d`'s stage at rest: it moves, from where it stood.
    pub(crate) fn wake_stage(&mut self, d: usize, cx: &mut Context<Self>) {
        let Some(of) = self.stage_loop(d).filter(|_| !cx.reduce_motion()) else {
            return;
        };
        let again = Duration::from_secs(tokens::REST_AGAIN_S);
        let now = cx.background_executor().now();
        let failed = self.rest.failed;
        if self.rest.of != Some(of) || failed.is_some_and(|at| now - at >= again) {
            return self.fetch_stage(of, cx);
        }
        self.move_stage(cx);
    }

    fn fetch_stage(&mut self, of: (usize, Loop), cx: &mut Context<Self>) {
        if let Some(mut player) = self.rest.player.take() {
            for frame in player.release() {
                self.drop_picture(frame, cx);
            }
        }
        self.rest.of = Some(of);
        self.rest.failed = None;
        self.rest.risen = 0;
        self.rest.turn += 1;
        let fetch = self.rest.turn;
        let url = desk::painting_url(&self.desks[of.0].place.url, of.1.key());
        cx.spawn(async move |this, cx| {
            let opened = match desk::off(desk::media(url)).await {
                Ok(bytes) => {
                    let open = async move { Clip::open(&bytes) };
                    cx.background_executor().spawn(open).await
                }
                Err(e) => Err(e),
            };
            let started = opened.map(|clip| Player::start(Arc::new(clip)));
            let frames = this.update(cx, |app, cx| {
                // Another was wanted meanwhile.
                if app.rest.turn != fetch {
                    return None;
                }
                match started {
                    Ok((mut player, frames)) => {
                        let frame = player.clip.width as usize * player.clip.height as usize * 4;
                        player.cache = frame * tokens::REST_FRAMES;
                        app.rest.player = Some(player);
                        app.move_stage(cx);
                        Some(frames)
                    }
                    Err(e) => {
                        app.stage_failed(of, e, cx);
                        None
                    }
                }
            });
            let Ok(Some(frames)) = frames else { return };
            while let Ok(out) = frames.recv().await {
                let is_its = this.update(cx, |app, cx| {
                    let is_its = app.rest.of == Some(of);
                    let Some(player) = app.rest.player.as_mut().filter(|_| is_its) else {
                        return false;
                    };
                    match out {
                        Out::Frame(i, image) => {
                            for gone in player.keep(i, image) {
                                app.drop_picture(gone, cx);
                            }
                            true
                        }
                        Out::Failed(e) => {
                            app.stage_failed(of, e, cx);
                            false
                        }
                    }
                });
                if !matches!(is_its, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// The still stands there, and he is told once. It is tried again later.
    fn stage_failed(&mut self, of: (usize, Loop), why: Error, cx: &mut Context<Self>) {
        if let Some(mut player) = self.rest.player.take() {
            for frame in player.release() {
                self.drop_picture(frame, cx);
            }
        }
        self.rest.failed = Some(cx.background_executor().now());
        cx.notify();
        if self.rest.told.replace(of) == Some(of) {
            return;
        }
        let name = self.desks[of.0].name();
        self.fail(
            format!(
                "{name}'s world: its {} does not play: {}",
                of.1.key(),
                why.message
            ),
            cx,
        );
    }

    /// Lets go of the frames of a clip that has stopped a while.
    fn thin_stage(&self, cx: &mut Context<Self>) {
        let turn = self.rest.turn;
        cx.spawn(async move |this, cx| {
            loop {
                let while_kept = Duration::from_secs(tokens::REST_KEPT_S);
                cx.background_executor().timer(while_kept).await;
                let waits = this.update(cx, |app, cx| {
                    let Some(player) = app.rest.player.as_mut() else {
                        return false;
                    };
                    if app.rest.turn != turn || player.playing {
                        return false;
                    }
                    // As in `turn_stage`: the pictures going out come first.
                    if app.gesture.is_some() {
                        return true;
                    }
                    for frame in player.thin() {
                        app.drop_picture(frame, cx);
                    }
                    false
                });
                if !matches!(waits, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Runs the clock of the clip that is here, unless it runs.
    fn move_stage(&mut self, cx: &mut Context<Self>) {
        let Some(player) = self.rest.player.as_mut().filter(|p| !p.playing) else {
            return;
        };
        player.go_on();
        let fps = player.clip.fps.clamp(1., 60.);
        self.rest.unseen = 0;
        self.rest.turn += 1;
        let turn = self.rest.turn;
        cx.spawn(async move |this, cx| {
            loop {
                let tick = Duration::from_secs_f64(1. / fps);
                cx.background_executor().timer(tick).await;
                let goes_on = this.update(cx, |app, cx| {
                    app.rest.turn == turn && app.turn_stage(fps, cx)
                });
                if !matches!(goes_on, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// The next frame, or a rest when nobody is there to see it.
    fn turn_stage(&mut self, fps: f64, cx: &mut Context<Self>) -> bool {
        match self.rest.seen.take() {
            Some(room) => {
                self.rest.room = sides(room);
                self.rest.unseen = 0;
            }
            None => self.rest.unseen += 1,
        }
        let is_seen = self.rest.unseen as f64 <= fps * tokens::REST_UNSEEN_S;
        let is_there = is_seen && !self.behind && self.air.is_awake() && !cx.reduce_motion();
        let Some(player) = self.rest.player.as_mut() else {
            return false;
        };
        if !is_there {
            player.rest();
            self.thin_stage(cx);
            cx.notify();
            return false;
        }
        // The pictures of the ask before go out of sight first: a frame let
        // go would take them along (`drop_picture`).
        if self.gesture.is_none() {
            player.tick();
        }
        if player.image().is_some() {
            self.rest.risen += 1;
        }
        // The room became wide or narrow: its own clip takes over.
        let of = self.rest.of;
        if let Some((d, _)) = of
            && let Some(now) = self.stage_loop(d)
            && Some(now) != of
        {
            self.fetch_stage(now, cx);
            return false;
        }
        cx.notify();
        true
    }

    /// Whether a clip was ever asked for.
    pub fn stage_is_fetched(&self) -> bool {
        self.rest.of.is_some()
    }

    /// The clip on the stage at rest: which, the frame it is at, and whether
    /// it moves.
    pub fn stage_at_rest(&self) -> Option<(Loop, usize, bool)> {
        let player = self.rest.player.as_ref()?;
        Some((self.rest.of?.1, player.at, player.playing))
    }
}

fn sides(room: Size<Pixels>) -> (f32, f32) {
    (f32::from(room.width), f32::from(room.height))
}
