//! Journeys (the lead's ruling, 2026-11-27): a user's way through sites,
//! scripted, driven through the shipped browser's own window, its input
//! taken by the session as the window's is, its pages read by the
//! inspector's `console.evaluate`; each step timed, each check passed or
//! failed, the console's errors and screenshots kept. `tools/journeys`
//! runs the same journeys in the reference browser.
//!
//! `mirel-browser --journey <file.json> --journey-out <dir> [...]`: the
//! file is `{ "id": ..., "steps": [ ... ] }`, each step an object with
//! one of `open`, `newTab`, `switch`, `wait`, `click`, `type`, `key`,
//! `scroll`, `sleep`, `sample`, `shot`, `check`, `requests`, `painted`,
//! `keep`, `frames`, and a `name`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use devtools::Json;

/// The ids the journey's questions to the page go by, past any the
/// DevTools panel's reach.
pub(crate) const JOURNEY_IDS: u64 = 1 << 52;

/// What the command line asked of a journey.
pub(crate) struct Asked {
    pub(crate) file: PathBuf,
    pub(crate) out: PathBuf,
}

/// `--journey <file> --journey-out <dir>`, or `None` when the command
/// line is not a journey's.
pub(crate) fn asked(args: &[String]) -> Option<Result<Asked, String>> {
    let at = args.iter().position(|a| a == "--journey")?;
    let Some(file) = args.get(at + 1) else {
        return Some(Err("--journey takes a file".to_owned()));
    };
    let out = match args.iter().position(|a| a == "--journey-out") {
        Some(o) => match args.get(o + 1) {
            Some(out) => PathBuf::from(out),
            None => return Some(Err("--journey-out takes a folder".to_owned())),
        },
        None => return Some(Err("--journey needs --journey-out <folder>".to_owned())),
    };
    for (flag, path) in [
        ("--journey", file.as_str()),
        ("--journey-out", out.to_str().unwrap_or("")),
    ] {
        if crate::rooted_without_drive(path) {
            return Some(Err(crate::no_drive(flag, path)));
        }
    }
    Some(Ok(Asked {
        file: PathBuf::from(file),
        out,
    }))
}

/// One step of a journey.
#[derive(Debug, Clone)]
pub(crate) enum Step {
    /// The tab shown goes to `url`.
    Open(String),
    /// A tab opened at `url`, shown.
    NewTab(String),
    /// The tab at `index` shown.
    Switch(usize),
    /// Waits until `until`, an expression, is true, at most `timeout`.
    Wait { until: String, timeout: Duration },
    /// A left click at the middle of the first element `selector` finds.
    Click(String),
    /// `text` typed, as an input method commits it.
    Type(String),
    /// A key pressed and released: `Enter`, `Tab`, `Escape`, arrows.
    Key(String),
    /// The wheel turned `dy` CSS pixels down.
    Scroll(f32),
    /// Nothing for a while, the browser running.
    Sleep(Duration),
    /// `expression`'s value every `every` for `span`.
    Sample {
        expression: String,
        every: Duration,
        span: Duration,
    },
    /// The window's pixels, kept as `<name>.png`.
    Shot,
    /// Whether `expression` is true now.
    Check(String),
    /// The shown tab's requests so far, by its network log.
    Requests,
    /// Waits until the window draws a frame of the shown page again,
    /// at most `timeout`: the first paint after a tab is shown.
    Painted(Duration),
    /// The page's pixels kept under the step's name, the areas of the
    /// elements `mask` finds to be left out when they are compared.
    Keep { mask: String },
    /// The page's pixels at each of `at` after the step begins, each
    /// compared with those kept as `against`: passed if at most
    /// `tolerance` of the pixels left differ.
    Frames {
        at: Vec<Duration>,
        against: String,
        tolerance: f64,
    },
}

/// A step and its name.
#[derive(Debug, Clone)]
pub(crate) struct Named {
    pub(crate) name: String,
    pub(crate) step: Step,
}

/// A journey: its id, its prelude (script every expression is asked
/// after, its helpers), and its steps.
pub(crate) struct Parsed {
    pub(crate) id: String,
    pub(crate) prelude: String,
    pub(crate) steps: Vec<Named>,
}

/// A journey file's steps.
pub(crate) fn parse(text: &str) -> Result<Parsed, String> {
    let json = Json::parse(text).map_err(|e| format!("not JSON: {e}"))?;
    let id = json
        .get("id")
        .and_then(Json::as_str)
        .ok_or("no id")?
        .to_owned();
    let Some(Json::Array(steps)) = json.get("steps") else {
        return Err("no steps".to_owned());
    };
    let ms = |step: &Json, key: &str, default: f64| {
        Duration::from_millis(step.get(key).and_then(Json::as_f64).unwrap_or(default) as u64)
    };
    let text_of = |step: &Json, key: &str| step.get(key).and_then(Json::as_str).map(str::to_owned);
    let mut out = Vec::new();
    for (at, step) in steps.iter().enumerate() {
        let parsed = if let Some(url) = text_of(step, "open") {
            Step::Open(url)
        } else if let Some(url) = text_of(step, "newTab") {
            Step::NewTab(url)
        } else if let Some(index) = step.get("switch").and_then(Json::as_f64) {
            Step::Switch(index as usize)
        } else if let Some(until) = text_of(step, "wait") {
            Step::Wait {
                until,
                timeout: ms(step, "timeout", 15_000.0),
            }
        } else if let Some(selector) = text_of(step, "click") {
            Step::Click(selector)
        } else if let Some(text) = text_of(step, "type") {
            Step::Type(text)
        } else if let Some(key) = text_of(step, "key") {
            Step::Key(key)
        } else if let Some(dy) = step.get("scroll").and_then(Json::as_f64) {
            Step::Scroll(dy as f32)
        } else if step.get("sleep").is_some() {
            Step::Sleep(ms(step, "sleep", 1000.0))
        } else if let Some(expression) = text_of(step, "sample") {
            Step::Sample {
                expression,
                every: ms(step, "every", 500.0),
                span: ms(step, "for", 10_000.0),
            }
        } else if step.get("shot").is_some() {
            Step::Shot
        } else if let Some(expression) = text_of(step, "check") {
            Step::Check(expression)
        } else if step.get("requests").is_some() {
            Step::Requests
        } else if step.get("painted").is_some() {
            Step::Painted(ms(step, "timeout", 10_000.0))
        } else if step.get("keep").is_some() {
            Step::Keep {
                mask: text_of(step, "mask").unwrap_or_else(|| "video".to_owned()),
            }
        } else if let Some(Json::Array(times)) = step.get("frames") {
            Step::Frames {
                at: times
                    .iter()
                    .map(|ms| Duration::from_millis(ms.as_f64().unwrap_or(0.0) as u64))
                    .collect(),
                against: text_of(step, "against")
                    .ok_or(format!("step {at}: frames against what"))?,
                tolerance: step.get("tolerance").and_then(Json::as_f64).unwrap_or(0.02),
            }
        } else {
            return Err(format!("step {at}: no action"));
        };
        let name = text_of(step, "name").unwrap_or_else(|| format!("step{at}"));
        out.push(Named { name, step: parsed });
    }
    let prelude = text_of(&json, "prelude").unwrap_or_default();
    Ok(Parsed {
        id,
        prelude,
        steps: out,
    })
}

/// What became of a step.
#[derive(Debug, Clone)]
pub(crate) struct Done {
    pub(crate) name: String,
    pub(crate) ok: bool,
    pub(crate) ms: f64,
    pub(crate) value: Json,
}

/// What the driver wants of the session: the browser's part.
pub(crate) trait Driven {
    fn navigate(&mut self, url: &str);
    fn new_tab(&mut self, url: &str);
    /// Shows tab `index`; the switch's time by its parts.
    fn switch_to(&mut self, index: usize) -> Json;
    /// Asks the page shown `expression`, as request `id`.
    fn ask(&mut self, id: u64, expression: &str);
    /// The page's answers to the journey's requests: (id, value or why not).
    fn answers(&mut self) -> Vec<(u64, Result<Json, String>)>;
    /// A left click at `(x, y)`, CSS pixels in the page's viewport.
    fn click(&mut self, x: f32, y: f32);
    fn type_text(&mut self, text: &str);
    fn key(&mut self, key: &str);
    fn scroll(&mut self, dy: f32);
    /// The window's pixels as a PNG.
    fn shot(&mut self) -> Option<Vec<u8>>;
    /// The shown page's pixels now, drawn from the session's frames.
    fn pixels(&mut self) -> Option<Pixels>;
    /// The page's part of the frame the window last presented, and
    /// when: what the screen showed.
    fn presented(&mut self) -> Option<(Pixels, Instant)>;
    /// The page's console errors since the journey began.
    fn errors(&mut self) -> Vec<String>;
    /// The shown tab's requests so far.
    fn requests(&mut self) -> f64;
    /// Whether the window drew a frame of the shown page after `at`.
    fn drawn_since(&mut self, at: Instant) -> bool;
}

/// A page's pixels: `0xRRGGBB` each, a row at a time, from the page's
/// top; and how many device pixels a CSS pixel is.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Pixels {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) scale: f32,
    pub(crate) pixels: Vec<u32>,
}

/// Pixels kept, drawn and as last presented, and the areas to leave
/// out, device pixels `[x, y, w, h]`.
struct Kept {
    pixels: Pixels,
    presented: Option<Pixels>,
    masks: Vec<[f32; 4]>,
}

/// A frame taken: when, the page drawn, and the frame last presented
/// with how long before it was, and whether that was before the step
/// began: a frame of the tab shown before the switch, not yet followed.
struct Frame {
    ms: f64,
    drawn: Pixels,
    presented: Option<(Pixels, f64, bool)>,
}

/// How far apart a channel may be and the pixel still count the same.
const CHANNEL: u32 = 24;

/// What part of `kept`'s pixels outside its masks differ in `now`;
/// all of them when the sizes differ.
fn differing(kept: &Kept, now: &Pixels) -> f64 {
    differing_from(kept, &kept.pixels, now)
}

/// What part of `then`'s pixels outside `kept`'s masks differ in `now`.
fn differing_from(kept: &Kept, then: &Pixels, now: &Pixels) -> f64 {
    if then.width != now.width || then.height != now.height {
        return 1.0;
    }
    let masked = |x: u32, y: u32| {
        let (x, y) = (x as f32, y as f32);
        kept.masks
            .iter()
            .any(|[mx, my, w, h]| x >= *mx && x < mx + w && y >= *my && y < my + h)
    };
    let (mut seen, mut differ) = (0u64, 0u64);
    for y in 0..then.height {
        for x in 0..then.width {
            if masked(x, y) {
                continue;
            }
            let at = (y * then.width + x) as usize;
            let (a, b) = (then.pixels[at], now.pixels[at]);
            seen += 1;
            if [16, 8, 0]
                .iter()
                .any(|shift| ((a >> shift) & 0xff).abs_diff((b >> shift) & 0xff) > CHANNEL)
            {
                differ += 1;
            }
        }
    }
    if seen == 0 {
        0.0
    } else {
        differ as f64 / seen as f64
    }
}

/// Pixels as a PNG.
fn png(pixels: &Pixels) -> Option<Vec<u8>> {
    let rgba: Vec<u8> = pixels
        .pixels
        .iter()
        .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, 255])
        .collect();
    canvas::encode_png(&rgba, pixels.width, pixels.height)
}

/// A journey being driven.
pub(crate) struct Driver {
    pub(crate) id: String,
    prelude: String,
    steps: Vec<Named>,
    at: usize,
    began: Instant,
    step_began: Instant,
    out: PathBuf,
    next_id: u64,
    /// The request waited on, and what it is for.
    asking: Option<(u64, Asking)>,
    /// When the step may next act (a wait's next ask, a sample's).
    next_at: Instant,
    samples: Vec<Json>,
    pub(crate) done: Vec<Done>,
    finished: bool,
    /// How long a check or a click waits for an answer.
    no_answer: Duration,
    /// Pixels kept by name.
    kept: HashMap<String, Kept>,
    /// A frames step's frames so far.
    frames: Vec<Frame>,
}

/// What a request in flight is for.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Asking {
    Condition,
    Box,
    Sample,
}

/// How often a wait asks again.
const POLL: Duration = Duration::from_millis(100);

/// How long a check or a click waits for the page to answer: a page
/// whose script never yields fails the step, not the journey.
const NO_ANSWER: Duration = Duration::from_secs(15);

impl Driver {
    pub(crate) fn new(parsed: Parsed, out: PathBuf) -> Driver {
        let now = Instant::now();
        Driver {
            id: parsed.id,
            prelude: parsed.prelude,
            steps: parsed.steps,
            at: 0,
            began: now,
            step_began: now,
            out,
            next_id: JOURNEY_IDS,
            asking: None,
            next_at: now,
            samples: Vec::new(),
            done: Vec::new(),
            finished: false,
            no_answer: NO_ANSWER,
            kept: HashMap::new(),
            frames: Vec::new(),
        }
    }

    pub(crate) fn finished(&self) -> bool {
        self.finished
    }

    fn ask(&mut self, driven: &mut dyn Driven, expression: &str, what: Asking) {
        let id = self.next_id;
        self.next_id += 1;
        let expression = format!("(() => {{ {}; return ({expression}); }})()", self.prelude);
        driven.ask(id, &expression);
        self.asking = Some((id, what));
    }

    fn finish_step(&mut self, ok: bool, value: Json) {
        let step = &self.steps[self.at];
        self.done.push(Done {
            name: step.name.clone(),
            ok,
            ms: self.step_began.elapsed().as_secs_f64() * 1000.0,
            value,
        });
        self.at += 1;
        self.step_began = Instant::now();
        self.next_at = self.step_began;
        self.asking = None;
        self.samples.clear();
        self.frames.clear();
    }

    /// Drives the journey on; when it wants to be woken next.
    pub(crate) fn tick(&mut self, driven: &mut dyn Driven) -> Option<Instant> {
        if self.finished {
            return None;
        }
        let answers = driven.answers();
        loop {
            let Some(step) = self.steps.get(self.at).cloned() else {
                self.end(driven);
                return None;
            };
            let now = Instant::now();
            // An answer waited on.
            let answer = match self.asking {
                Some((id, _)) => match answers.iter().find(|(got, _)| *got == id) {
                    Some((_, answer)) => Some(answer.clone()),
                    None => {
                        let waited = self.step_began.elapsed();
                        match step.step {
                            Step::Wait { timeout, .. } if waited > timeout => {
                                self.finish_step(false, Json::from("timed out"));
                                continue;
                            }
                            Step::Sample { span, .. } if waited >= span => {
                                let samples = Json::Array(std::mem::take(&mut self.samples));
                                self.finish_step(true, samples);
                                continue;
                            }
                            Step::Check(_) | Step::Click(_) | Step::Keep { .. }
                                if waited > self.no_answer =>
                            {
                                self.finish_step(false, Json::from("no answer"));
                                continue;
                            }
                            _ => {}
                        }
                        return Some(now + POLL);
                    }
                },
                None => None,
            };
            match step.step {
                Step::Open(url) => {
                    driven.navigate(&url);
                    self.finish_step(true, Json::Null);
                }
                Step::NewTab(url) => {
                    driven.new_tab(&url);
                    self.finish_step(true, Json::Null);
                }
                Step::Switch(index) => {
                    let parts = driven.switch_to(index);
                    self.finish_step(true, parts);
                }
                Step::Type(text) => {
                    driven.type_text(&text);
                    self.finish_step(true, Json::Null);
                }
                Step::Key(key) => {
                    driven.key(&key);
                    self.finish_step(true, Json::Null);
                }
                Step::Scroll(dy) => {
                    driven.scroll(dy);
                    self.finish_step(true, Json::Null);
                }
                Step::Sleep(span) => {
                    if self.step_began.elapsed() >= span {
                        self.finish_step(true, Json::Null);
                    } else {
                        return Some(self.step_began + span);
                    }
                }
                Step::Requests => {
                    let count = driven.requests();
                    self.finish_step(true, Json::from(count));
                }
                Step::Painted(timeout) => {
                    if driven.drawn_since(self.step_began) {
                        self.finish_step(true, Json::Null);
                    } else if self.step_began.elapsed() > timeout {
                        self.finish_step(false, Json::from("no frame"));
                    } else {
                        return Some(now + Duration::from_millis(8));
                    }
                }
                Step::Keep { mask } => match answer {
                    None => {
                        let expression = format!(
                            "[...document.querySelectorAll({})].map(e => {{ const r = \
                             e.getBoundingClientRect(); return [r.x, r.y, r.width, r.height]; }})",
                            Json::from(mask.as_str()).write()
                        );
                        self.ask(driven, &expression, Asking::Box);
                        return Some(now + POLL);
                    }
                    Some(Ok(Json::Array(rects))) => match driven.pixels() {
                        Some(pixels) => {
                            let scale = pixels.scale;
                            let masks: Vec<[f32; 4]> = rects
                                .iter()
                                .filter_map(|rect| match rect {
                                    Json::Array(r) if r.len() == 4 => {
                                        let at =
                                            |i: usize| r[i].as_f64().unwrap_or(0.0) as f32 * scale;
                                        Some([at(0), at(1), at(2), at(3)])
                                    }
                                    _ => None,
                                })
                                .collect();
                            let count = masks.len() as f64;
                            let presented = driven.presented().map(|(presented, _)| presented);
                            self.kept.insert(
                                step.name.clone(),
                                Kept {
                                    pixels,
                                    presented,
                                    masks,
                                },
                            );
                            self.finish_step(true, Json::from(count));
                        }
                        None => self.finish_step(false, Json::from("no pixels")),
                    },
                    Some(Ok(_)) => self.finish_step(false, Json::from("no masks")),
                    Some(Err(why)) => self.finish_step(false, Json::from(why)),
                },
                Step::Frames {
                    at,
                    against,
                    tolerance,
                } => {
                    if let Some(next) = at.get(self.frames.len()) {
                        let wanted = self.step_began + *next;
                        if now < wanted {
                            return Some(wanted);
                        }
                        let taken = self.step_began.elapsed().as_secs_f64() * 1000.0;
                        let began = self.step_began;
                        let presented = driven.presented().map(|(pixels, at)| {
                            (pixels, at.elapsed().as_secs_f64() * 1000.0, at < began)
                        });
                        match driven.pixels() {
                            Some(drawn) => self.frames.push(Frame {
                                ms: taken,
                                drawn,
                                presented,
                            }),
                            None => {
                                self.finish_step(false, Json::from("no pixels"));
                                continue;
                            }
                        }
                        continue;
                    }
                    let Some(kept) = self.kept.get(&against) else {
                        self.finish_step(false, Json::from("nothing kept"));
                        continue;
                    };
                    let mut ok = true;
                    let mut out = Vec::new();
                    let round = |x: f64| Json::from((x * 10_000.0).round() / 10_000.0);
                    for (n, frame) in self.frames.iter().enumerate() {
                        let differ = differing(kept, &frame.drawn);
                        ok &= differ <= tolerance;
                        if let Some(bytes) = png(&frame.drawn) {
                            let path = self.out.join(format!("mirel-{}-{n}.png", step.name));
                            let _ = std::fs::write(path, bytes);
                        }
                        let mut fields = vec![
                            ("ms", Json::from((frame.ms * 10.0).round() / 10.0)),
                            ("differ", round(differ)),
                        ];
                        // What the screen showed, against the page as
                        // it was presented before the tab was left.
                        if let Some((_, age, true)) = &frame.presented {
                            fields.push(("presented", Json::Null));
                            fields.push(("presentedAgo", Json::from(age.round())));
                            fields.push(("presentedStale", Json::Bool(true)));
                        } else if let Some((presented, age, _)) = &frame.presented {
                            let then = kept.presented.as_ref().unwrap_or(&kept.pixels);
                            let shown = differing_from(kept, then, presented);
                            ok &= shown <= tolerance;
                            if let Some(bytes) = png(presented) {
                                let path = self
                                    .out
                                    .join(format!("mirel-{}-{n}-presented.png", step.name));
                                let _ = std::fs::write(path, bytes);
                            }
                            fields.push(("presented", round(shown)));
                            fields.push(("presentedAgo", Json::from(age.round())));
                        }
                        out.push(Json::object(fields));
                    }
                    if let Some(bytes) = png(&kept.pixels) {
                        let _ =
                            std::fs::write(self.out.join(format!("mirel-{against}.png")), bytes);
                    }
                    self.finish_step(ok, Json::Array(out));
                }
                Step::Shot => {
                    let ok = driven.shot().is_some_and(|png| {
                        let path = self.out.join(format!("mirel-{}.png", step.name));
                        std::fs::write(path, png).is_ok()
                    });
                    self.finish_step(ok, Json::Null);
                }
                Step::Check(expression) => match answer {
                    None => {
                        let expression = format!("!!({expression})");
                        self.ask(driven, &expression, Asking::Condition);
                        return Some(now + POLL);
                    }
                    Some(Ok(value)) => {
                        let ok = value == Json::Bool(true);
                        self.finish_step(ok, value);
                    }
                    Some(Err(why)) => self.finish_step(false, Json::from(why)),
                },
                Step::Wait { until, timeout } => match answer {
                    None => {
                        if now < self.next_at {
                            return Some(self.next_at);
                        }
                        let expression = format!("!!({until})");
                        self.ask(driven, &expression, Asking::Condition);
                        return Some(now + POLL);
                    }
                    Some(Ok(Json::Bool(true))) => self.finish_step(true, Json::Bool(true)),
                    Some(answer) => {
                        self.asking = None;
                        if self.step_began.elapsed() > timeout {
                            let why = match answer {
                                Ok(value) => value,
                                Err(why) => Json::from(why),
                            };
                            self.finish_step(false, why);
                        } else {
                            self.next_at = now + POLL;
                            return Some(self.next_at);
                        }
                    }
                },
                Step::Click(selector) => match answer {
                    None => {
                        let expression = format!(
                            "(() => {{ const e = document.querySelector({}); if (!e) return null; \
                             e.scrollIntoView({{block: 'center'}}); const r = e.getBoundingClientRect(); \
                             return [r.x + r.width / 2, r.y + r.height / 2]; }})()",
                            Json::from(selector.as_str()).write()
                        );
                        self.ask(driven, &expression, Asking::Box);
                        return Some(now + POLL);
                    }
                    Some(Ok(Json::Array(point))) if point.len() == 2 => {
                        let x = point[0].as_f64().unwrap_or(0.0) as f32;
                        let y = point[1].as_f64().unwrap_or(0.0) as f32;
                        driven.click(x, y);
                        self.finish_step(true, Json::Array(point));
                    }
                    Some(Ok(_)) => self.finish_step(false, Json::from("no such element")),
                    Some(Err(why)) => self.finish_step(false, Json::from(why)),
                },
                Step::Sample {
                    expression,
                    every,
                    span,
                } => {
                    if let Some(answer) = answer {
                        let at = self.step_began.elapsed().as_secs_f64() * 1000.0;
                        self.samples.push(Json::object([
                            ("ms", Json::from(at)),
                            ("value", answer.unwrap_or_else(Json::from)),
                        ]));
                        self.asking = None;
                        self.next_at = now + every;
                    }
                    if self.step_began.elapsed() >= span {
                        let samples = Json::Array(std::mem::take(&mut self.samples));
                        self.finish_step(true, samples);
                        continue;
                    }
                    if now < self.next_at {
                        return Some(self.next_at);
                    }
                    self.ask(driven, &expression, Asking::Sample);
                    return Some(now + POLL);
                }
            }
        }
    }

    /// The journey's record written, and the driver finished.
    fn end(&mut self, driven: &mut dyn Driven) {
        self.finished = true;
        let steps = self
            .done
            .iter()
            .map(|done| {
                Json::object([
                    ("name", Json::from(done.name.as_str())),
                    ("ok", Json::from(done.ok)),
                    ("ms", Json::from((done.ms * 10.0).round() / 10.0)),
                    ("value", done.value.clone()),
                ])
            })
            .collect();
        let errors = driven.errors().into_iter().map(Json::from).collect();
        let record = Json::object([
            ("id", Json::from(self.id.as_str())),
            ("browser", Json::from("mirel")),
            ("ok", Json::from(self.done.iter().all(|done| done.ok))),
            ("ms", Json::from(self.began.elapsed().as_millis() as f64)),
            ("steps", Json::Array(steps)),
            ("errors", Json::Array(errors)),
        ]);
        let _ = std::fs::create_dir_all(&self.out);
        let _ = std::fs::write(self.out.join("mirel.json"), record.write());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// A browser that answers from a script and records what it was told.
    /// A page's answer to a question, or none.
    type Answer = Option<Result<Json, String>>;

    #[derive(Default)]
    struct Fake {
        /// The answers the page gives, in order; `None` never answers.
        script: VecDeque<Answer>,
        asked: Vec<(u64, String)>,
        ready: Vec<(u64, Result<Json, String>)>,
        told: Vec<String>,
        drawn: bool,
        /// Answers by the question instead, when given.
        rule: Option<fn(&str) -> Answer>,
        /// The page's pixels each time they are taken.
        frames: VecDeque<Pixels>,
        /// The frame presented each time it is asked for, and whether
        /// it was presented a while ago; none when there are no more.
        shown: VecDeque<(Pixels, bool)>,
    }

    impl Driven for Fake {
        fn navigate(&mut self, url: &str) {
            self.told.push(format!("open {url}"));
        }
        fn new_tab(&mut self, url: &str) {
            self.told.push(format!("tab {url}"));
        }
        fn switch_to(&mut self, index: usize) -> Json {
            self.told.push(format!("switch {index}"));
            Json::Null
        }
        fn ask(&mut self, id: u64, expression: &str) {
            self.asked.push((id, expression.to_owned()));
            if let Some(rule) = self.rule {
                if let Some(answer) = rule(expression) {
                    self.ready.push((id, answer));
                }
            } else if let Some(Some(answer)) = self.script.pop_front() {
                self.ready.push((id, answer));
            }
        }
        fn answers(&mut self) -> Vec<(u64, Result<Json, String>)> {
            std::mem::take(&mut self.ready)
        }
        fn click(&mut self, x: f32, y: f32) {
            self.told.push(format!("click {x} {y}"));
        }
        fn type_text(&mut self, text: &str) {
            self.told.push(format!("type {text}"));
        }
        fn key(&mut self, key: &str) {
            self.told.push(format!("key {key}"));
        }
        fn scroll(&mut self, dy: f32) {
            self.told.push(format!("scroll {dy}"));
        }
        fn shot(&mut self) -> Option<Vec<u8>> {
            Some(b"png".to_vec())
        }
        fn pixels(&mut self) -> Option<Pixels> {
            self.frames.pop_front()
        }
        fn presented(&mut self) -> Option<(Pixels, Instant)> {
            self.shown.pop_front().map(|(pixels, stale)| {
                let now = Instant::now();
                (
                    pixels,
                    if stale {
                        now - Duration::from_secs(1)
                    } else {
                        now
                    },
                )
            })
        }
        fn errors(&mut self) -> Vec<String> {
            vec!["boom".to_owned()]
        }
        fn requests(&mut self) -> f64 {
            7.0
        }
        fn drawn_since(&mut self, _at: Instant) -> bool {
            self.drawn
        }
    }

    /// Ticks the driver until it finishes, sleeping to each wake-up; a
    /// journey still going after a minute has hung.
    fn drive(driver: &mut Driver, fake: &mut Fake) {
        let began = Instant::now();
        while let Some(at) = driver.tick(fake) {
            assert!(
                began.elapsed() < Duration::from_secs(60),
                "the journey hung"
            );
            // A wait on a channel nothing sends on: a sleep until `at`.
            let (_kept, waited) = std::sync::mpsc::channel::<()>();
            let _ = waited.recv_timeout(at.saturating_duration_since(Instant::now()));
        }
        assert!(driver.finished());
    }

    fn out(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("mirel-journey-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_command_line_names_a_journey_and_where_its_record_goes() {
        let args = |list: &[&str]| list.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        assert!(asked(&args(&["mirel-browser", "https://example.com/"])).is_none());
        let Some(Ok(journey)) = asked(&args(&["x", "--journey", "j.json", "--journey-out", "o"]))
        else {
            panic!("a journey asked");
        };
        assert_eq!(journey.file, PathBuf::from("j.json"));
        assert_eq!(journey.out, PathBuf::from("o"));
        assert!(matches!(
            asked(&args(&["x", "--journey", "j.json"])),
            Some(Err(_))
        ));
        assert!(matches!(asked(&args(&["x", "--journey"])), Some(Err(_))));
        // A path with no drive, as Git Bash writes one, is refused on
        // Windows, named (2026-12-05).
        if cfg!(windows) {
            for (file, out) in [("/d/j.json", "o"), ("j.json", "/d/o")] {
                let Some(Err(why)) = asked(&args(&["x", "--journey", file, "--journey-out", out]))
                else {
                    panic!("{file} {out} taken");
                };
                assert!(why.contains("/d/"), "{why}");
            }
        }
    }

    #[test]
    fn every_step_a_journey_file_names_is_read_with_its_defaults() {
        let parsed = parse(
            r##"{"id": "j", "prelude": "const p = 1", "steps": [
                {"open": "https://a.test/", "name": "go"},
                {"newTab": "https://b.test/"}, {"switch": 1},
                {"wait": "true"}, {"wait": "x", "timeout": 50},
                {"click": "#b"}, {"type": "hi"}, {"key": "Enter"},
                {"scroll": 300}, {"sleep": 20},
                {"sample": "1", "every": 5, "for": 40}, {"shot": true},
                {"check": "1"}, {"requests": true}, {"painted": true}]}"##,
        )
        .unwrap();
        assert_eq!(parsed.id, "j");
        assert_eq!(parsed.prelude, "const p = 1");
        assert_eq!(parsed.steps.len(), 15);
        assert_eq!(parsed.steps[0].name, "go");
        assert_eq!(parsed.steps[1].name, "step1");
        assert!(
            matches!(parsed.steps[3].step, Step::Wait { timeout, .. } if timeout == Duration::from_secs(15))
        );
        assert!(
            matches!(parsed.steps[4].step, Step::Wait { timeout, .. } if timeout == Duration::from_millis(50))
        );
        assert!(
            matches!(parsed.steps[9].step, Step::Sleep(span) if span == Duration::from_millis(20))
        );
        assert!(
            matches!(parsed.steps[14].step, Step::Painted(span) if span == Duration::from_secs(10))
        );
        assert!(parse(r##"{"id": "j", "steps": [{"name": "nothing"}]}"##).is_err());
        assert!(parse(r##"{"steps": []}"##).is_err());
        assert!(parse("not json").is_err());
    }

    #[test]
    fn a_journey_driven_through_records_each_step_and_the_pages_errors() {
        let dir = out("through");
        let parsed = parse(
            r##"{"id": "through", "prelude": "const p = 1", "steps": [
                {"open": "https://a.test/"},
                {"wait": "ready", "name": "ready"},
                {"click": "#go", "name": "go"},
                {"type": "hi"}, {"key": "Enter"}, {"scroll": 120},
                {"check": "done", "name": "done"},
                {"requests": true, "name": "requests"},
                {"painted": true, "name": "painted"},
                {"shot": true, "name": "shot"}]}"##,
        )
        .unwrap();
        let mut fake = Fake {
            drawn: true,
            ..Fake::default()
        };
        // The wait is answered no, then yes; the click's box; the check.
        fake.script.extend([
            Some(Ok(Json::Bool(false))),
            Some(Ok(Json::Bool(true))),
            Some(Ok(Json::Array(vec![Json::from(10.0), Json::from(20.0)]))),
            Some(Ok(Json::Bool(true))),
        ]);
        let mut driver = Driver::new(parsed, dir.clone());
        drive(&mut driver, &mut fake);
        assert_eq!(
            fake.told,
            [
                "open https://a.test/",
                "click 10 20",
                "type hi",
                "key Enter",
                "scroll 120"
            ]
        );
        // Every question goes after the prelude, by its own id.
        assert_eq!(fake.asked.len(), 4);
        assert!(
            fake.asked
                .iter()
                .all(|(_, e)| e.starts_with("(() => { const p = 1; return ("))
        );
        assert_eq!(fake.asked[0].0, JOURNEY_IDS);
        assert_eq!(fake.asked[3].0, JOURNEY_IDS + 3);
        assert!(driver.done.iter().all(|done| done.ok), "{:?}", driver.done);
        assert_eq!(driver.done[7].value, Json::from(7.0));
        assert_eq!(std::fs::read(dir.join("mirel-shot.png")).unwrap(), b"png");
        let record =
            Json::parse(&std::fs::read_to_string(dir.join("mirel.json")).unwrap()).unwrap();
        assert_eq!(record.get("ok"), Some(&Json::Bool(true)));
        assert_eq!(record.get("browser").and_then(Json::as_str), Some("mirel"));
        let Some(Json::Array(steps)) = record.get("steps") else {
            panic!("steps")
        };
        assert_eq!(steps.len(), 10);
        let Some(Json::Array(errors)) = record.get("errors") else {
            panic!("errors")
        };
        assert_eq!(errors, &[Json::from("boom")]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_step_the_page_fails_fails_alone_and_the_journey_goes_on() {
        let dir = out("fails");
        let parsed = parse(
            r##"{"id": "fails", "steps": [
                {"wait": "never", "timeout": 30, "name": "never"},
                {"click": "#gone", "name": "gone"},
                {"check": "thrown", "name": "thrown"},
                {"check": "silent", "name": "silent"},
                {"painted": true, "timeout": 20, "name": "painted"},
                {"open": "https://after.test/", "name": "after"}]}"##,
        )
        .unwrap();
        // The wait is answered no each time it asks; then no element,
        // a thrown check, and a check the page never answers.
        let mut fake = Fake {
            rule: Some(|expression| {
                if expression.contains("never") {
                    Some(Ok(Json::Bool(false)))
                } else if expression.contains("#gone") {
                    Some(Ok(Json::Null))
                } else if expression.contains("thrown") {
                    Some(Err("ReferenceError".to_owned()))
                } else {
                    None
                }
            }),
            ..Fake::default()
        };
        let mut driver = Driver::new(parsed, dir.clone());
        driver.no_answer = Duration::from_millis(30);
        drive(&mut driver, &mut fake);
        let outcome: Vec<(&str, bool, Json)> = driver
            .done
            .iter()
            .map(|done| (done.name.as_str(), done.ok, done.value.clone()))
            .collect();
        assert_eq!(
            outcome,
            [
                ("never", false, Json::Bool(false)),
                ("gone", false, Json::from("no such element")),
                ("thrown", false, Json::from("ReferenceError")),
                ("silent", false, Json::from("no answer")),
                ("painted", false, Json::from("no frame")),
                ("after", true, Json::Null),
            ]
        );
        assert_eq!(fake.told, ["open https://after.test/"]);
        let record =
            Json::parse(&std::fs::read_to_string(dir.join("mirel.json")).unwrap()).unwrap();
        assert_eq!(record.get("ok"), Some(&Json::Bool(false)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_sample_keeps_what_it_got_when_its_span_ends_with_a_question_unanswered() {
        let dir = out("sample");
        let parsed = parse(
            r##"{"id": "s", "steps": [{"sample": "n", "every": 5, "for": 1000, "name": "n"}]}"##,
        )
        .unwrap();
        let mut fake = Fake::default();
        fake.script
            .extend([Some(Ok(Json::from(1.0))), Some(Ok(Json::from(2.0)))]);
        // Every later question goes unanswered.
        fake.script.extend((0..100).map(|_| None));
        let mut driver = Driver::new(parsed, dir.clone());
        drive(&mut driver, &mut fake);
        assert!(driver.done[0].ok);
        let Json::Array(samples) = &driver.done[0].value else {
            panic!("samples")
        };
        let values: Vec<_> = samples
            .iter()
            .filter_map(|s| s.get("value").cloned())
            .collect();
        assert_eq!(values, [Json::from(1.0), Json::from(2.0)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A 10 by 10 page of one colour, with `marked` pixels another.
    fn page(colour: u32, marked: &[(u32, u32)]) -> Pixels {
        let mut pixels = vec![colour; 100];
        for &(x, y) in marked {
            pixels[(y * 10 + x) as usize] = 0x00ff_00ff;
        }
        Pixels {
            width: 10,
            height: 10,
            scale: 2.0,
            pixels,
        }
    }

    #[test]
    fn a_frame_differs_by_the_part_of_its_unmasked_pixels_changed() {
        let kept = Kept {
            pixels: page(0x0080_8080, &[]),
            presented: None,
            masks: vec![[0.0, 0.0, 10.0, 5.0]],
        };
        // Within the channel's slack: the same.
        assert_eq!(differing(&kept, &page(0x0090_8a80, &[])), 0.0);
        // Changes under the mask do not count; of the 50 pixels left,
        // 5 changed.
        let marked: Vec<(u32, u32)> = (0..10)
            .map(|x| (x, 2))
            .chain((0..5).map(|x| (x, 7)))
            .collect();
        assert_eq!(differing(&kept, &page(0x0080_8080, &marked)), 0.1);
        // A blank page differs everywhere outside the mask.
        assert_eq!(differing(&kept, &page(0x00ff_ffff, &[])), 1.0);
        let mut other = page(0x0080_8080, &[]);
        other.width = 5;
        assert_eq!(differing(&kept, &other), 1.0);
    }

    #[test]
    fn frames_after_a_switch_pass_only_if_each_matches_the_kept_page() {
        let dir = out("frames");
        let parsed = parse(
            r##"{"id": "frames", "steps": [
                {"keep": true, "mask": "video", "name": "before"},
                {"switch": 1},
                {"frames": [0, 20, 40], "against": "before", "tolerance": 0.05, "name": "same"},
                {"frames": [0, 20], "against": "before", "tolerance": 0.05, "name": "blanked"},
                {"frames": [0], "against": "nothing", "name": "unkept"}]}"##,
        )
        .unwrap();
        let shown = page(0x0080_8080, &[]);
        // A video's square: masked, so its changes do not count.
        let playing = page(0x0080_8080, &[(0, 0), (1, 0), (0, 1), (1, 1)]);
        let blank = page(0x00ff_ffff, &[]);
        let mut fake = Fake {
            rule: Some(|_| {
                Some(Ok(Json::Array(vec![Json::Array(vec![
                    Json::from(0.0),
                    Json::from(0.0),
                    Json::from(1.0),
                    Json::from(1.0),
                ])])))
            }),
            ..Fake::default()
        };
        fake.frames.extend([
            shown.clone(),
            shown.clone(),
            playing,
            shown.clone(),
            shown.clone(),
            blank,
            shown,
        ]);
        let mut driver = Driver::new(parsed, dir.clone());
        drive(&mut driver, &mut fake);
        let outcome: Vec<(&str, bool)> = driver
            .done
            .iter()
            .map(|done| (done.name.as_str(), done.ok))
            .collect();
        assert_eq!(
            outcome,
            [
                ("before", true),
                ("step1", true),
                ("same", true),
                ("blanked", false),
                ("unkept", false)
            ]
        );
        // The masks kept, in device pixels: one.
        assert_eq!(driver.done[0].value, Json::from(1.0));
        let Json::Array(frames) = &driver.done[3].value else {
            panic!("frames")
        };
        let differ: Vec<_> = frames
            .iter()
            .filter_map(|f| f.get("differ").cloned())
            .collect();
        assert_eq!(differ, [Json::from(0.0), Json::from(1.0)]);
        // Each frame taken no sooner than asked.
        let Json::Array(frames) = &driver.done[2].value else {
            panic!("frames")
        };
        let taken: Vec<f64> = frames
            .iter()
            .filter_map(|f| f.get("ms").and_then(Json::as_f64))
            .collect();
        assert!(taken[1] >= 20.0 && taken[2] >= 40.0, "{taken:?}");
        assert!(dir.join("mirel-blanked-1.png").exists());
        assert!(dir.join("mirel-before.png").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_frame_drawn_right_but_presented_blank_fails_and_says_which() {
        let dir = out("presented");
        let parsed = parse(
            r##"{"id": "presented", "steps": [
                {"keep": true, "name": "before"},
                {"frames": [0, 20], "against": "before", "tolerance": 0.05, "name": "back"}]}"##,
        )
        .unwrap();
        let shown = page(0x0080_8080, &[]);
        let blank = page(0x00ff_ffff, &[]);
        let mut fake = Fake {
            rule: Some(|_| Some(Ok(Json::Array(Vec::new())))),
            ..Fake::default()
        };
        // The session draws the page each time; the screen showed it,
        // then a blank frame.
        fake.frames
            .extend([shown.clone(), shown.clone(), shown.clone()]);
        fake.shown.extend([
            (shown.clone(), false),
            (shown.clone(), false),
            (blank.clone(), false),
        ]);
        let mut driver = Driver::new(parsed, dir.clone());
        drive(&mut driver, &mut fake);
        assert!(driver.done[0].ok);
        assert!(!driver.done[1].ok, "{:?}", driver.done[1]);
        let Json::Array(frames) = &driver.done[1].value else {
            panic!("frames")
        };
        let pick = |key: &str| -> Vec<Json> {
            frames.iter().filter_map(|f| f.get(key).cloned()).collect()
        };
        assert_eq!(pick("differ"), [Json::from(0.0), Json::from(0.0)]);
        assert_eq!(pick("presented"), [Json::from(0.0), Json::from(1.0)]);
        assert!(dir.join("mirel-back-1-presented.png").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_frame_presented_before_the_switch_is_stale_not_failed() {
        let dir = out("stale");
        let parsed = parse(
            r##"{"id": "stale", "steps": [
                {"keep": true, "name": "before"},
                {"frames": [0, 20], "against": "before", "tolerance": 0.05, "name": "back"}]}"##,
        )
        .unwrap();
        let shown = page(0x0080_8080, &[]);
        let other = page(0x00ff_ffff, &[]);
        let mut fake = Fake {
            rule: Some(|_| Some(Ok(Json::Array(Vec::new())))),
            ..Fake::default()
        };
        fake.frames
            .extend([shown.clone(), shown.clone(), shown.clone()]);
        // At once after the switch, the screen still shows the tab left.
        fake.shown
            .extend([(shown.clone(), false), (other, true), (shown, false)]);
        let mut driver = Driver::new(parsed, dir.clone());
        drive(&mut driver, &mut fake);
        assert!(driver.done[1].ok, "{:?}", driver.done[1]);
        let Json::Array(frames) = &driver.done[1].value else {
            panic!("frames")
        };
        let stale: Vec<_> = frames
            .iter()
            .map(|f| f.get("presentedStale").cloned())
            .collect();
        assert_eq!(stale, [Some(Json::Bool(true)), None]);
        assert_eq!(frames[1].get("presented"), Some(&Json::from(0.0)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
