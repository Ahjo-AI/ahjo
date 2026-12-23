// A world's stage from its scene and painted layers. See README.md.
//   node render.js stills <scene.js> <dir>                     <dir>/stills.png: three widths, three moments
//   node render.js loop   <scene.js> <dir> [w] [h] [s] [fps]   <dir>/stage.mp4, a seamless loop, and its still stage.jpg
// <dir> holds back.webp and fore.webp. It draws in a headless browser without the graphics card.
const { chromium } = require(process.env.PLAYWRIGHT || "/srv/taste-loop/node_modules/playwright");
const { spawnSync } = require("child_process"), fs = require("fs"), path = require("path"), os = require("os");
const [what, scene, dir, ...rest] = process.argv.slice(2), WORKERS = 4;
if (!["stills", "loop"].includes(what) || !scene || !dir) { console.error(fs.readFileSync(__filename, "utf8").split("\n").slice(1, 4).join("\n").replace(/^\/\/ ?/gm, "")); process.exit(2); }
const run = args => { const r = spawnSync("ffmpeg", ["-v", "error", "-y", ...args], { stdio: "inherit" }); if (r.status !== 0) throw new Error("ffmpeg failed"); };

// Draws the frames, given as [width, height, second], and answers their files.
async function draw(tmp, frames) {
  const layers = Object.fromEntries(["back.webp", "fore.webp"].map(n => [n, "data:image/webp;base64," + fs.readFileSync(path.join(dir, n)).toString("base64")]));
  const code = "window.WORLDS={};window.LAYERS=" + JSON.stringify(layers) + ";" + ["parts.js", "painted.js", "engine.js"].map(f => fs.readFileSync(path.join(__dirname, f), "utf8")).join("\n") + "\n" + fs.readFileSync(scene, "utf8");
  const b = await chromium.launch({ args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader"] }), files = frames.map((_, i) => path.join(tmp, String(i).padStart(4, "0") + ".jpg")), todo = [...frames.keys()];
  try {
    await Promise.all([...Array(Math.min(WORKERS, frames.length))].map(async () => {
      const p = await b.newPage(); await p.addScriptTag({ content: code });
      await p.evaluate(async () => { window.E = new Engine(); await E.load("scene"); });
      for (let i; (i = todo.shift()) !== undefined;) {
        const s = await p.evaluate(([w, h, t]) => E.draw("scene", "stage", w, h, t, 0).toDataURL("image/jpeg", .94).split(",")[1], frames[i]);
        fs.writeFileSync(files[i], Buffer.from(s, "base64"));
      }
    }));
  } finally { await b.close(); }
  return files;
}

(async () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "world-"));
  try {
    if (what === "stills") {
      const files = await draw(tmp, [540, 640, 864].flatMap(w => [21, 24, 27].map(t => [w, 1000, t])));
      const out = path.join(dir, "stills.png");
      run([...files.flatMap(f => ["-i", f]), "-filter_complex", files.map((_, i) => `[${i}]`).join("") + `hstack=${files.length},scale=iw/2:-1`, "-frames:v", "1", out]); console.log(out);
    } else {
      // The end fades over the frames before the start, so the last frame leads into the first.
      const [w = 800, h = 960, s = 8, fps = 24] = rest.map(Number), N = s * fps, X = Math.round(fps * 1.5), out = path.join(dir, "stage.mp4");
      const files = await draw(tmp, [...Array(N + X).keys()].map(i => [w, h, 20 + i / fps]));
      const f = `[0]trim=start_frame=${X}:end_frame=${N},setpts=PTS-STARTPTS[mid];[0]trim=start_frame=${N},setpts=PTS-STARTPTS[tail];[0]trim=end_frame=${X},setpts=PTS-STARTPTS[head];[tail][head]blend=all_expr='A*(1-(N+1)/${X + 1})+B*((N+1)/${X + 1})'[x];[x][mid]concat=n=2,format=yuv420p[v]`;
      run(["-framerate", String(fps), "-i", path.join(tmp, "%04d.jpg"), "-filter_complex", f, "-map", "[v]", "-c:v", "libx264", "-preset", "medium", "-crf", "21", "-movflags", "+faststart", out]);
      fs.copyFileSync(files[X], path.join(dir, "stage.jpg")); console.log(out, (fs.statSync(out).size / 1024 | 0) + " KB");
    }
  } finally { fs.rmSync(tmp, { recursive: true, force: true }); }
})().catch(e => { console.error("render: " + e.message); process.exit(1); });
