//! What each step of negative Highlights' guide buys, against the published
//! methods it departs from, on the same scenes; the tables in docs/prep.md
//! ("Negative Highlights") are this test's output:
//!
//! `cargo test --release -p spektrafilm-core --lib highlights::ablation -- --ignored --nocapture`
//!
//! Scenes are log-luminance readings in stops over mid grey, varying across
//! a 6000 × 200 frame. Unless noted, a pixel is measured against the
//! shoulder at its own reading (a flat field at that level): what
//! base/detail tone mapping should give wherever the base is the signal
//! itself, either side of a hard edge and all along a soft one.

use super::*;

const H: f32 = -150.0;
const W: usize = 6000;
const ROWS: usize = 200;

/// The stops a method adds along the frame's middle row: at column `x`, for
/// a pixel there reading `r`. Asked at the scene's own reading it is the
/// output; asked at others it is the curve that place applies.
type Curves = Box<dyn Fn(usize, f32) -> f64>;
type Method = Box<dyn Fn(&[f32], Shoulder) -> Curves>;

fn per_pixel() -> Method {
    Box::new(|_, s| Box::new(move |_, r| s.stops(r as f64)))
}

fn grid(recipe: Recipe) -> Method {
    Box::new(move |r, s| {
        let guide = Guide::with(Cells::of_frame(r, W, ROWS), s, recipe).unwrap();
        Box::new(move |x, r| guide.at(x, ROWS / 2, r) as f64)
    })
}

/// A self-guided filter (He, Sun and Tang 2010) of the readings, the kind
/// of mask darktable's tone equaliser reads its curve off, with a box of
/// radius `cells` grid cells (1.35 matches the grid's spatial spread) and
/// edge threshold `eps` in stops². Its output at a place is affine in the
/// pixel's reading, so its curves rise by construction.
fn guided(cells: f64, eps: f64) -> Method {
    Box::new(move |r, s| {
        let radius = (cells * W as f64 / CELLS_ACROSS).round() as usize;
        let i: Vec<f64> = r.iter().map(|&g| g as f64).collect();
        let ii: Vec<f64> = i.iter().map(|g| g * g).collect();
        let (mean, mean2) = (box_mean(&i, radius), box_mean(&ii, radius));
        let a: Vec<f64> = (0..W * ROWS)
            .map(|k| {
                let var = (mean2[k] - mean[k] * mean[k]).max(0.0);
                var / (var + eps)
            })
            .collect();
        let b: Vec<f64> = (0..W * ROWS).map(|k| mean[k] * (1.0 - a[k])).collect();
        let (ma, mb) = (box_mean(&a, radius), box_mean(&b, radius));
        let row = ROWS / 2 * W;
        let (ma, mb) = (ma[row..row + W].to_vec(), mb[row..row + W].to_vec());
        Box::new(move |x, r| s.stops(ma[x] * r as f64 + mb[x]))
    })
}

/// The mean over a `(2r + 1)²` box, clipped to the frame.
fn box_mean(v: &[f64], r: usize) -> Vec<f64> {
    let (w, h) = (W, ROWS);
    let mut sat = vec![0.0f64; (w + 1) * (h + 1)];
    for y in 0..h {
        for x in 0..w {
            sat[(y + 1) * (w + 1) + x + 1] =
                v[y * w + x] + sat[y * (w + 1) + x + 1] + sat[(y + 1) * (w + 1) + x]
                    - sat[y * (w + 1) + x];
        }
    }
    (0..w * h)
        .map(|k| {
            let (x, y) = (k % w, k / w);
            let (x0, x1) = (x.saturating_sub(r), (x + r + 1).min(w));
            let (y0, y1) = (y.saturating_sub(r), (y + r + 1).min(h));
            let sum = sat[y1 * (w + 1) + x1] - sat[y0 * (w + 1) + x1] - sat[y1 * (w + 1) + x0]
                + sat[y0 * (w + 1) + x0];
            sum / ((x1 - x0) * (y1 - y0)) as f64
        })
        .collect()
}

struct Scene {
    row: Vec<f64>,
    curves: Curves,
}

impl Scene {
    fn new(method: &Method, s: Shoulder, level: impl Fn(usize) -> f64) -> Self {
        let row: Vec<f64> = (0..W).map(|x| level(x) as f32 as f64).collect();
        let readings: Vec<f32> = (0..W * ROWS).map(|i| row[i % W] as f32).collect();
        Self {
            curves: method(&readings, s),
            row,
        }
    }

    fn out(&self, x: usize) -> f64 {
        self.row[x] + (self.curves)(x, self.row[x] as f32)
    }

    /// How far a pixel's output is from the shoulder at its own reading.
    fn off(&self, s: Shoulder, x: usize) -> f64 {
        self.out(x) - (self.row[x] + s.stops(self.row[x]))
    }
}

struct Row {
    hard: (f64, usize),
    small: f64,
    lines: f64,
    band: f64,
    turn: f64,
    ripple: f64,
    sky_back: f64,
    texture: (f64, f64),
    place: f64,
}

fn measure(method: &Method, h: f32) -> Row {
    let s = Shoulder::new(h).unwrap();
    let mid = W / 2;
    let step = |dark: f64, bright: f64| {
        Scene::new(method, s, move |x| if x < mid { dark } else { bright })
    };
    // Hard steps of three stops and more: each side must get its own
    // level's change, up to the edge.
    let mut hard = (0.0f64, 0usize);
    for (dark, bright) in [(-3.0, 4.0), (0.0, 4.0), (1.0, 6.0)] {
        let scene = step(dark, bright);
        let errs: Vec<f64> = (mid - 400..mid + 400)
            .map(|x| scene.off(s, x).abs())
            .collect();
        hard.0 = hard.0.max(errs.iter().copied().fold(0.0, f64::max));
        hard.1 = hard.1.max(errs.iter().filter(|&&e| e > 0.05).count());
    }
    // Steps of one and two stops, which a local operator keeps as texture.
    let mut small = 0.0f64;
    for (dark, bright) in [(2.0, 3.0), (-0.5, 1.5)] {
        let scene = step(dark, bright);
        small = (mid - 400..mid + 400)
            .map(|x| scene.off(s, x).abs())
            .fold(small, f64::max);
    }
    // Thin dark lines (branches, wires) on a bright sky.
    let scene = Scene::new(method, s, |x| if x % 150 < 3 { -3.0 } else { 4.0 });
    let lines = (1500..4500)
        .map(|x| scene.off(s, x).abs())
        .fold(0.0, f64::max);
    // Soft edges, a defocused ridge against a sky: must follow the shoulder
    // at each pixel's reading (no band) and keep rising.
    let (mut band, mut turn) = (0.0f64, 0.0f64);
    for (dark, bright, width) in [
        (-1.0, 3.0, 8.0),
        (-1.0, 3.0, 30.0),
        (0.0, 4.0, 12.0),
        (1.5, 3.5, 20.0),
        (-2.0, 5.0, 16.0),
        (0.5, 3.5, 60.0),
    ] {
        let scene = Scene::new(method, s, |x| {
            dark + (bright - dark) * (((x as f64 - mid as f64) / width).tanh() * 0.5 + 0.5)
        });
        for x in mid - 400..mid + 400 {
            band = band.max(scene.off(s, x).abs());
            turn = turn.max(scene.out(x) - scene.out(x + 1));
        }
    }
    // Slow sky gradients: ripple (the output less its mean over eight cells)
    // and the deepest turn back.
    let (mut ripple, mut sky_back) = (0.0f64, 0.0f64);
    for (lo, hi) in [(1.0, 3.0), (2.0, 6.0), (3.0, 4.5), (4.0, 5.0)] {
        let scene = Scene::new(method, s, |x| lo + (hi - lo) * x as f64 / (W - 1) as f64);
        let out: Vec<f64> = (0..W).map(|x| scene.out(x)).collect();
        let k = 375;
        let mut sum: f64 = out[..2 * k].iter().sum();
        for x in k..W - k {
            ripple = ripple.max((out[x] - sum / (2 * k) as f64).abs());
            if x + k < W {
                sum += out[x + k] - out[x - k];
            }
        }
        let mut top = f64::NEG_INFINITY;
        for &o in &out[50..W - 50] {
            top = top.max(o);
            sky_back = sky_back.max(top - o);
        }
    }
    // Texture on a +4 sky: the share of its contrast that survives.
    let kept = [(0.25, 24.0), (0.5, 300.0), (1.0, 300.0)].map(|(amp, period)| {
        let scene = Scene::new(method, s, |x| {
            4.0 + amp * (x as f64 * std::f64::consts::TAU / period).sin()
        });
        let span: Vec<f64> = (2400..2400 + 2 * period as usize)
            .map(|x| scene.out(x))
            .collect();
        let (lo, hi) = span
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), &v| {
                (l.min(v), h.max(v))
            });
        (hi - lo) / (2.0 * amp)
    });
    let texture = (
        kept.iter().copied().fold(f64::INFINITY, f64::min),
        kept.iter().copied().fold(0.0, f64::max),
    );
    // Each place's curve on busy skies: its least slope, from -4 to +12
    // stops. Under zero, a brighter speck prints darker than a dimmer one
    // beside it; near zero, a band of brightnesses prints as one grey.
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let noise: Vec<f64> = (0..W)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64 - 0.5
        })
        .collect();
    let busy: [Box<dyn Fn(usize) -> f64>; 4] = [
        Box::new(|x| if x < mid { 2.0 } else { 3.0 }),
        Box::new(|x| 4.0 + 2.0 * (x as f64 * std::f64::consts::TAU / 300.0).sin()),
        Box::new(|x| 3.0 + 3.0 * noise[x]),
        Box::new(|x| {
            if (x / 7) % 5 == 0 {
                -2.0
            } else {
                3.5 + 0.5 * (x as f64 * 0.05).sin()
            }
        }),
    ];
    let mut place = f64::INFINITY;
    for level in busy {
        let scene = Scene::new(method, s, level);
        for x in (0..W).step_by(7) {
            for i in 0..800 {
                let r = -4.0 + i as f32 * 0.02;
                let out = |r: f32| r as f64 + (scene.curves)(x, r);
                place = place.min((out(r + 0.02) - out(r)) / 0.02);
            }
        }
    }
    Row {
        hard,
        small,
        lines,
        band,
        turn,
        ripple,
        sky_back,
        texture,
        place,
    }
}

fn table(methods: Vec<(&str, Method)>, h: f32) {
    println!(
        "| | halo, steps ≥ 3 st (px > 0.05) | steps of 1–2 st | thin lines | soft edge: band | soft edge: turns back | sky gradient: ripple | sky gradient: turns back | texture kept | least slope at a place |"
    );
    println!("|---|---|---|---|---|---|---|---|---|---|");
    for (name, method) in &methods {
        let r = measure(method, h);
        println!(
            "| {name} | {:.3} ({}) | {:.3} | {:.3} | {:.3} | {:.4} | {:.4} | {:.4} | {:.0}–{:.0} % | {:+.2} |",
            r.hard.0,
            r.hard.1,
            r.small,
            r.lines,
            r.band,
            r.turn,
            r.ripple,
            r.sky_back,
            100.0 * r.texture.0,
            100.0 * r.texture.1,
            r.place
        );
    }
}

#[test]
#[ignore = "prints the ablation tables for docs/prep.md"]
fn ablation() {
    let negs = |f: &dyn Fn(&mut Recipe)| {
        let mut r = Recipe::NEGS;
        f(&mut r);
        grid(r)
    };
    let chen = Recipe {
        read: Read::Wide,
        rising: None,
        ..Recipe::NEGS
    };
    println!("Highlights {H}, stops. Published methods and the steps Negs adds:\n");
    table(vec![
        ("per-pixel curve", per_pixel()),
        ("guided filter, eps 0.01", guided(1.35, 0.01)),
        ("guided filter, eps 0.1", guided(1.35, 0.1)),
        ("guided filter, eps 1", guided(1.35, 1.0)),
        ("bilateral grid, sigma_r 0.58 st", grid(chen)),
        (
            "bilateral grid, sigma_r 1.33 st",
            grid(Recipe {
                range_passes: 28,
                ..chen
            }),
        ),
        (
            "bilateral grid, narrow only",
            grid(Recipe {
                read: Read::Narrow,
                ..chen
            }),
        ),
        (
            "+ rising, no share",
            grid(Recipe {
                rising: Some(RISE_FLOOR),
                ..chen
            }),
        ),
        ("+ share, no rising", negs(&|r| r.rising = None)),
        ("Negs: + share + rising", grid(Recipe::NEGS)),
    ], H);
    println!("\nNegs with one constant changed:\n");
    table(vec![
        ("Negs", grid(Recipe::NEGS)),
        ("rising floor 0", negs(&|r| r.rising = Some(0.0))),
        ("rising floor 0.25", negs(&|r| r.rising = Some(0.25))),
        ("rising floor 1", negs(&|r| r.rising = Some(1.0))),
        ("hold 0.0001", negs(&|r| r.hold = 0.0001)),
        ("hold 0.01", negs(&|r| r.hold = 0.01)),
        ("range passes 3", negs(&|r| r.range_passes = 3)),
        ("range passes 8", negs(&|r| r.range_passes = 8)),
        ("share 0.4–0.8", negs(&|r| r.read = Read::Share((0.4, 0.8)))),
        ("share 0.9–1.8", negs(&|r| r.read = Read::Share((0.9, 1.8)))),
    ], H);
    println!("\nHighlights +100, stops:\n");
    table(vec![
        ("per-pixel curve", per_pixel()),
        ("bilateral grid, sigma_r 0.58 st", grid(chen)),
        ("+ share, no rising", negs(&|r| r.rising = None)),
        ("Negs: + share + rising", grid(Recipe::NEGS)),
        ("Negs, rising floor 1", negs(&|r| r.rising = Some(1.0))),
    ], 100.0);
}
