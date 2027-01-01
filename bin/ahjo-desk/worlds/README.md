# Making a world for the Desk

A world is what Ahjo Desk wears around one project's asks: its colours, its
faces and six pictures. The large one, the stage, fills the room where the
pictures go when an ask has none, and it moves. It is made of two painted
layers that code lights and moves (desk AH195, 2026-12-23). The user picks a
world's look; the steps below bring them something to pick from.

Everything here is made without the graphics card. A picture takes one to
two minutes, and pictures are made side by side.

## Steps

1. **Say what the place is**, in one line from the project's own words and
   work: Korpi is the woods with Ahti, Totem the shaman with magical stones.
   Give it a hero and a moment of its story: every world the user has kept has
   both, and three neutral places (a shed, a bridge, a house) all came back.
   Name its one light (the low sun, an ember, a sign waking in a stone): it
   lights the painting and becomes the colour of action and focus. Look at the
   worlds there are, and choose a light and a ground none of them has.
   Then choose its colours and faces, the keys of `[world]`
   (`World` in `areas/desk/contract/src/world.rs`). The light must not be taken for a state: hold it
   beside `done`, `failed`, `needs` and `running` of every theme
   (`kit/app-kit/src/theme.rs`) and change it if you hesitate. Amber is
   taken: the default theme's `needs` is `#ffbf5a`. Text stands at
   least 4.5:1 on the world's grounds; the app lifts an ink that does not, so
   what you chose is not what shows. A face shows only where it is installed
   or carried by the app (`kit/app-kit/assets/fonts`); without it the theme's
   own face stands there, and nothing says so.
2. **Paint the stage** with image generation (skill `grok-imagine`), two
   takes of each idea, square. Give it a picture of the project as reference
   for the place, and another world's stage for the oil-paint hand. Rules
   below. Put the takes beside the stages of the worlds there are, in one
   picture, and keep one only if it holds up there, as `<dir>/stage.png`. This picture is
   the bar for everything after it: change it now, not after the split.
   For a project's first world, ask the user here, with two or three large
   pictures alone. Split and paint the rest only for the one they pick: a full
   set is seven pictures more. `paint` makes them with Grok, and only the
   foreground with Codex (gpt-6.1-terra), from the weekly allowance its reviews
   share: Grok makes no see-through picture.
3. **Split it**: `./paint split <dir> "<what stands in front>" "<what is seen
   behind it>"` makes `back.png`, opaque, and `fore.png`, transparent around
   the subject. Lay one over the other and look: they line up by themselves
   nearly always. Then hold `fore.png` beside `stage.png`: the cut-out sometimes
   ends a limb in mid-air or draws the subject too large. A limb that is
   missing can be put back from `stage.png` with a mask. To make one again, move it away and run the same command: the
   layer still there is kept. Lights stay painted **on**.
   Then `./paint finish <dir>`.
4. **Write the scene**, `scenes/<project>.js`, starting from the one nearest
   to it (every scene takes its helpers from `painted.js`): `totem-lights.js` has a sky and water, `totem-hand.js` mist and a
   light that spreads, `korpi.js` a sun, smoke and windows. See The scene.
5. **Look**: `node render.js stills scenes/<project>.js <dir>` draws three
   widths at three moments in one picture. Check that the subject and its
   light are in view at every width, that no edge of a layer shows, that
   light never swells into a flat neon shape, and that it still looks like
   `stage.png`.
6. **Paint the other places**, each for its own shape: `./paint places <dir>
   tile "…" band "…" row1 "…" row2 "…" row3 "…"`, then `./paint finish
   <dir>`. The script holds each place's rules; you say what is in it.
   Look at every picture before `finish`: Grok paints them 16:9, and now and
   then puts bars in one or pastes a strip on another picture. Make those
   again. `finish` cuts rows and band to their middle strip; look at
   `band.jpg`, and when the cut misses the subject, move it by hand with
   ffmpeg's `crop`.
7. **Render the loop**: `node render.js loop scenes/<project>.js <dir>` makes
   `stage.mp4`, eight seconds without a seam, at the stage's size in a 1920 x
   1080 window, and its still `stage.jpg`. Width, height, seconds and frames a
   second can follow; a larger window enlarges it. Then the same with `540 1036`
   after `<dir>` makes `stage-narrow.mp4`, for a narrow room: the scene is
   composed anew for it, which a clip cannot do.
8. **Show it** in the whole Desk with real asks of the project, at 1920 and
   1600 wide. Totem's page is the example to copy into your own folder:
   `/srv/data/ahjo-desk/evidence/ahjo-oncw/worlds/totem/build.py` writes one
   `desk.html` of the whole Desk, drawn live from `scenes/`. Change its asks
   (`ASKS`, `TQ11`), its `looks` (colours, faces, sizes) and the names
   `totem`, `lights` and `hand`. Keep private work out of the page. Have another agent look at it cold. Then put it on the
   desk, the loop as a clip.
9. **After the pick**, put the pictures in the project's work folder under
   `desk-world/` and name them, with the colours and faces, in its
   `[desk.desks.<key>.world]` in the desk server's settings. Keep the `.png` originals there too.

The app shows `stage.jpg`, and plays the clips over it while someone is there:
`loop` and `loop-narrow` beside `stage` in the world's `paintings` name them.
Without a clip it moves its own specks over the still (`air`). Under reduced
motion the still stands alone.

## What every painting keeps to

- Painterly key art: oil paint with visible brush texture, dusk or night, one
  key light against deep shadow, three or four clear groups of value. Shadows
  stay above black, so the fade into the window's ground does not band.
- A figure is seen from behind or in profile, never looking out.
- No text, UI, border or vignette: the app adds its own fade.
- The stage: the subject stands inside the middle half; the left 15 % is
  dark and calm, because the answer's shadow falls there.
- A painted light has a colour nothing else in its layer has, since the
  scene finds it by its colour.

| Place | Shown at 1920 × 1080 | File |
|---|---|---|
| Stage | 864 × 1036, down to about 540 wide | `back.webp`, `fore.webp`; `stage.mp4`, `stage-narrow.mp4`, `stage.jpg` |
| Band, at the answer's head | 660 × 92; the world's name over its left third | `band.jpg`, 7.2:1 |
| Rows, one per ask in the list | 324 × 74 to 110; the title over the left 55 %, where no long bright edge such as a rail or beam may cross it | `row1.jpg` to `row3.jpg`, 3:1 |
| Tile, in the rail | 40 × 40; a count over the bottom right | `tile-256.png` |

## The scene

A scene is one GLSL function, `vec3 scene(vec2 p)`, over the helpers in
`painted.js` (layers, narrow rooms, drift, ripples, mist) and `parts.js`
(noise, stars). `u` is a place in the back layer and `w` in the foreground,
0 to 1 with y up; read positions off `back.png` and `fore.png`.

- **Narrow rooms.** `rooms(p, bx, fx, s, u, w)` slides each layer to its own
  centre and draws the foreground at size `s`, so a narrow window keeps both
  the subject and the light. Even a full room cuts about 8 % off each side: a
  subject away from the middle loses its edge there, so shift `w.x` until it
  is whole. A shrunk foreground no longer reaches the top:
  fade out what touched it, as `totem-lights.js` does with its big spruce.
- **Light.** Find the painted light by its colour (`cyan`, `fox`), multiply
  it by a slow breath, and add a small halo from a blurred read
  (`foreLod`). Keep the brightest moment close to the painting: about 1.0
  times it, never far over. The light it throws on the ground breathes too.
- **Movement.** Things move as they would there: clouds and northern lights
  drift (`drift`), water ripples (`ripple`), mist lies in banks (`bank`),
  cloth and ferns stir by a few thousandths. Mask what moves by its colour or
  place, or shores and stars are dragged along. Nothing blinks or darts.
- **Depth.** Put mist or haze between the two layers; it is what makes them
  stand apart. Where the split hid the ground something stands on, look at
  where the back's far ground meets the foreground's: draw the back higher
  and cover its foot if they do not meet.
