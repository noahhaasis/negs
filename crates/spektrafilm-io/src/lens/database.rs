//! Lens corrections from the lensfun database, for photographs whose file
//! carries none: Nikon, Canon, Pentax, adapted lenses and others.
//!
//! The data is `lensfun/lensfun.json` in the data folder (`data/lensfun`,
//! CC BY-SA 3.0, made by `scripts/lensfun_data.py`). The models and the
//! interpolation between calibrations follow lensfun's own code
//! (libs/lensfun/{lens,modifier,mod-coord,mod-subpix,mod-color}.cpp,
//! LGPL-3.0, Copyright (C) 2007 by Andrew Zabolotny and the lensfun
//! developers); the tests compare them with numbers from the C++ library.
//!
//! Which lens a photograph was made with is decided here, stricter than
//! lensfun's fuzzy search: a wrong profile is worse than none, so a lens is
//! used only when nothing that tells two lenses apart differs
//! ([`Names::differences`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

use rawler::decoders::RawDecodeParams;
use rawler::formats::tiff::Rational;
use rawler::rawsource::RawSource;
use rawler::tags::ExifTag;
use serde::Deserialize;

/// The diagonal of a 36 × 24 mm frame, which crop factors are relative to.
const FULL_FRAME: f64 = 43.266_615_305_567_87;
/// The distance vignetting is corrected for when the file doesn't say, in
/// metres: far away, as darktable assumes.
const FAR: f64 = 1000.0;
/// lensfun uses a calibration on sensors up to this much larger than the one
/// it was made on.
const LARGER_SENSOR: f64 = 0.96;

#[derive(Deserialize)]
struct Camera {
    makers: Vec<String>,
    models: Vec<String>,
    mount: String,
    crop: f64,
}

#[derive(Deserialize)]
struct Terms {
    model: String,
    /// Focal length, then the model's terms.
    rows: Vec<Vec<f64>>,
}

#[derive(Deserialize)]
struct Lens {
    makers: Vec<String>,
    models: Vec<String>,
    mounts: Vec<String>,
    crop: f64,
    #[serde(default = "three_to_two")]
    aspect: f64,
    focal: Option<[f64; 2]>,
    aperture: Option<[f64; 2]>,
    distortion: Option<Terms>,
    tca: Option<Terms>,
    /// Focal length, aperture, distance, k1, k2, k3.
    #[serde(default)]
    vignetting: Vec<[f64; 6]>,
}

fn three_to_two() -> f64 {
    1.5
}

#[derive(Deserialize)]
struct Data {
    /// A mount, then the mounts whose lenses fit it.
    mounts: Vec<Vec<String>>,
    cameras: Vec<Camera>,
    lenses: Vec<Lens>,
}

pub struct Database {
    data: Data,
    names: Vec<Names>,
    /// Cameras by [`squeezed`] model without its maker.
    cameras: HashMap<String, Vec<usize>>,
}

static DATA: RwLock<Option<Arc<Slot>>> = RwLock::new(None);

struct Slot {
    path: PathBuf,
    read: OnceLock<Option<Database>>,
}

/// Uses the database in the engine's data folder `data`. It is read when the
/// first photograph needs it. Without this call, or without the file, only
/// the corrections cameras record are available.
pub fn use_data_folder(data: &Path) {
    let path = data.join("lensfun").join("lensfun.json");
    let mut slot = DATA.write().unwrap_or_else(|e| e.into_inner());
    if slot.as_ref().is_none_or(|s| s.path != path) {
        *slot = Some(Arc::new(Slot { path, read: OnceLock::new() }));
    }
}

/// Uses the database in `json`, for browsers, which have no files.
pub fn use_bytes(json: &[u8]) -> anyhow::Result<()> {
    let read = OnceLock::from(Some(Database::parse(json)?));
    *DATA.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(Slot { path: PathBuf::new(), read }));
    Ok(())
}

/// The corrections for the photograph in `src`, developed to the sensor's
/// whole picture (or a smaller copy of it).
pub(super) fn find(src: &RawSource) -> Option<Calibration> {
    if baked_in(src) {
        return None;
    }
    with(|database| database.find(&Shot::read(src)?))
}

fn with<T>(ask: impl FnOnce(&Database) -> Option<T>) -> Option<T> {
    let slot = DATA.read().unwrap_or_else(|e| e.into_inner()).clone()?;
    let database = slot.read.get_or_init(|| {
        let read = std::fs::read(&slot.path).map_err(anyhow::Error::from).and_then(|b| Database::parse(&b));
        read.map_err(|e| eprintln!("WARN lens database {} can't be read: {e:#}", slot.path.display())).ok()
    });
    ask(database.as_ref()?)
}

/// How a photograph was made, as far as its file doesn't say (0: not said
/// either).
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Set {
    pub focal: f64,
    pub aperture: f64,
}

/// The corrections of the lens called `name`, picked by hand for the
/// photograph in `src`.
pub(super) fn find_chosen(src: &RawSource, name: &str, set: Set) -> Option<Calibration> {
    with(|database| database.find_chosen(&Shot::read(src)?.completed(set), name))
}

/// What a RAW says about its lens, and the database's lenses for it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PhotoLens {
    /// The lens as the file names it, or as its camera's owner did.
    pub named: Option<String>,
    /// The focal length in mm and the f-number, where the file has them.
    pub focal: Option<f64>,
    pub aperture: Option<f64>,
}

/// A lens to pick, with what correcting for it does to one photograph.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub name: String,
    /// As in [`Details`].
    pub focal: [f64; 2],
    pub widest: Option<f64>,
    /// How far out of place the corners are, as a fraction of their distance
    /// from the centre: below 0 barrel distortion, above it pincushion.
    pub distortion: Option<f64>,
    /// How many stops darker the corners are, at `at`.
    pub vignetting: Option<f64>,
    pub at: f64,
    /// Smaller for a lens more like the photograph's.
    pub unlike: f64,
}

impl Details {
    fn of(lenses: &[&Lens]) -> Self {
        let widest = lenses.iter().find_map(|l| l.models.iter().find_map(|m| Specification::parse(m).aperture).or(l.aperture).map(|a| a[0]));
        let mut focals: Vec<f64> = lenses.iter().flat_map(|l| l.focals()).collect();
        focals.sort_by(f64::total_cmp);
        focals.dedup();
        Self {
            focal: lenses[0].range(),
            widest,
            focals,
            distortion: lenses.iter().any(|l| l.distortion.is_some()),
            vignetting: lenses.iter().any(|l| !l.vignetting.is_empty()),
        }
    }
}

impl Choice {
    pub fn zoom(&self) -> bool {
        self.focal[1] > self.focal[0]
    }
}

/// What the RAW at `path` says about its lens: a few ms, no pixels.
pub fn photo_lens(path: &Path) -> Option<PhotoLens> {
    let src = RawSource::new(path).ok()?;
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Shot::read(&src))).ok().flatten().map(|shot| shot.lens())
}

/// What the database has of a lens, whatever the photograph.
#[derive(Clone, Debug, PartialEq)]
pub struct Details {
    /// The shortest and longest focal length.
    pub focal: [f64; 2],
    /// The smallest f-number, where the name or the data says.
    pub widest: Option<f64>,
    /// The focal lengths it was measured at.
    pub focals: Vec<f64>,
    pub distortion: bool,
    pub vignetting: bool,
}

impl Details {
    pub fn zoom(&self) -> bool {
        self.focal[1] > self.focal[0]
    }
}

/// [`Details`] of the lens called `name`. The first call reads the database.
pub fn details(name: &str) -> Option<Details> {
    with(|database| {
        let lenses = database.called(name);
        (!lenses.is_empty()).then(|| Details::of(&lenses))
    })
}

/// Every lens that can correct the RAW at `path`, by name. `focal` and
/// `aperture` stand in where the file has none (0: not said).
pub fn choices(path: &Path, focal: f64, aperture: f64) -> Vec<Choice> {
    let Ok(src) = RawSource::new(path) else { return Vec::new() };
    let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        with(|database| Some(database.choices(&Shot::read(&src)?.completed(Set { focal, aperture }))))
    }));
    found.ok().flatten().unwrap_or_default()
}

/// What a file says about the camera, the lens and how it was set.
#[derive(Clone, Debug, Default)]
pub(super) struct Shot {
    /// The camera's makers and models under every name known (the EXIF ones
    /// and rawler's).
    cameras: Vec<(String, String)>,
    /// The lens's maker and model, likewise: as the file has them, then as
    /// rawler resolves the maker's lens number.
    lenses: Vec<(Option<String>, String)>,
    /// The lens's shortest and longest focal length.
    range: Option<[f64; 2]>,
    /// Its widest aperture at each.
    widest: Option<[f64; 2]>,
    /// 0: not said, as by a lens without contacts.
    focal: f64,
    /// As a 35mm frame would need, from the camera (0: not said).
    focal_35mm: f64,
    aperture: Option<f64>,
    distance: Option<f64>,
}

fn number(r: Rational) -> Option<f64> {
    (r.d != 0 && r.n != 0 && r.n != u32::MAX).then(|| r.n as f64 / r.d as f64)
}

impl Shot {
    fn read(src: &RawSource) -> Option<Self> {
        let container = crate::metadata::raw_container_metadata(src.buf()).unwrap_or_default();
        let raw = rawler::get_decoder(src).and_then(|d| d.raw_metadata(src, &RawDecodeParams::default())).ok();
        let mut cameras = Vec::new();
        if let Some(model) = &container.model {
            cameras.push((container.make.clone().unwrap_or_default(), model.clone()));
        }
        if let Some(raw) = &raw {
            cameras.push((raw.make.clone(), raw.model.clone()));
        }
        let named = |exif: &rawler::exif::Exif| {
            let text = |s: &Option<String>| s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
            Some((text(&exif.lens_make), text(&exif.lens_model)?))
        };
        let mut lenses: Vec<_> = named(&container.exif).into_iter().collect();
        lenses.extend(raw.as_ref().and_then(|r| named(&r.exif)).filter(|l| !lenses.contains(l)));
        let exif = raw.map(|r| r.exif).unwrap_or(container.exif);
        let pair = |a: Rational, b: Rational| Some([number(a)?, number(b)?]);
        let spec = exif.lens_spec;
        let extra = |tag: ExifTag| container.extra.get(&u16::from(tag)).map(|v| v.force_u32(0) as f64);
        Some(Self {
            cameras,
            lenses,
            range: spec.and_then(|s| pair(s[0], s[1])),
            widest: spec.and_then(|s| pair(s[2], s[3])),
            focal: exif.focal_length.and_then(number).unwrap_or(0.0),
            focal_35mm: extra(ExifTag::FocalLengthIn35mmFormat).unwrap_or(0.0),
            aperture: exif.fnumber.and_then(number),
            distance: exif.subject_distance.and_then(number),
        })
    }

    fn completed(mut self, set: Set) -> Self {
        if self.focal <= 0.0 {
            self.focal = set.focal;
        }
        self.aperture = self.aperture.or((set.aperture > 0.0).then_some(set.aperture));
        self
    }

    fn lens(&self) -> PhotoLens {
        PhotoLens { named: self.lenses.first().map(|(_, name)| name.clone()), focal: (self.focal > 0.0).then_some(self.focal), aperture: self.aperture }
    }
}

/// A DNG that holds a finished picture rather than the sensor's mosaic (DxO
/// PureRAW, panoramas, phone ProRAW) may have been corrected already, and
/// nothing in it says so. Adobe's Enhance and Denoise leave the lens's
/// projection as it was and are marked.
fn baked_in(src: &RawSource) -> bool {
    use rawler::formats::tiff::{GenericTiffReader, reader::TiffReader};
    const PHOTOMETRIC: u16 = 262;
    const LINEAR_RAW: u32 = 34892;
    const ENHANCE_PARAMS: u16 = 0xC7EE;
    if !crate::raw::is_dng(src.buf()) {
        return false;
    }
    let mut reader = src.reader();
    let Ok(tiff) = GenericTiffReader::new(&mut reader, 0, 0, None, &[]) else { return true };
    let mut linear = false;
    let mut waiting: Vec<_> = tiff.chains().iter().collect();
    while let Some(ifd) = waiting.pop() {
        if ifd.has_entry(ENHANCE_PARAMS) {
            return false;
        }
        linear |= ifd.get_entry(PHOTOMETRIC).is_some_and(|e| e.force_u32(0) == LINEAR_RAW);
        waiting.extend(ifd.sub.values().flatten());
    }
    linear
}

impl Database {
    pub(super) fn parse(json: &[u8]) -> anyhow::Result<Self> {
        let data: Data = serde_json::from_slice(json)?;
        let names = data.lenses.iter().map(Names::of).collect();
        let mut cameras: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, camera) in data.cameras.iter().enumerate() {
            for model in &camera.models {
                for maker in &camera.makers {
                    let found = cameras.entry(camera_key(maker, model)).or_default();
                    if !found.contains(&i) {
                        found.push(i);
                    }
                }
            }
        }
        Ok(Self { data, names, cameras })
    }

    fn camera(&self, shot: &Shot) -> Option<&Camera> {
        shot.cameras.iter().find_map(|(make, model)| {
            let maker = maker_key(make);
            self.cameras.get(&camera_key(make, model))?.iter().map(|&i| &self.data.cameras[i])
                .find(|c| c.makers.iter().any(|m| maker_key(m) == maker))
        })
    }

    pub(super) fn find(&self, shot: &Shot) -> Option<Calibration> {
        if shot.focal <= 0.0 {
            return None;
        }
        let camera = self.camera(shot);
        let crop = photo_crop(camera.map(|c| c.crop), shot)?;
        let lenses = match camera {
            Some(camera) if fixed(&camera.mount) => self.fixed_lenses(camera),
            _ => self.lenses(shot, camera),
        };
        // Zooms are calibrated within their range, primes at their length:
        // another one means a converter or a wrong name.
        let lenses: Vec<&Lens> = lenses.into_iter().filter(|l| l.reaches(shot.focal)).collect();
        let name = match camera {
            Some(camera) if fixed(&camera.mount) => camera.models[0].clone(),
            _ => lenses.first()?.display_name(),
        };
        self.calibration(name, &lenses, shot, camera, crop)
    }

    /// The entries of the lens [`Self::choices`] calls `name`.
    fn called(&self, name: &str) -> Vec<&Lens> {
        let all = || self.data.lenses.iter().filter(|l| !l.mounts.iter().all(|m| fixed(m)));
        let exact: Vec<&Lens> = all().filter(|l| l.display_name() == name).collect();
        if !exact.is_empty() {
            return exact;
        }
        // Another version of the database may put another of its names first.
        let wanted = squeezed(name);
        all().filter(|l| l.models.iter().any(|m| squeezed(m) == wanted || l.makers.iter().any(|maker| squeezed(maker) + &squeezed(m) == wanted))).collect()
    }

    /// The corrections of the lens called `name`, whatever the file says. One
    /// that doesn't reach the photograph's focal length stands in with the
    /// nearest it has.
    fn find_chosen(&self, shot: &Shot, name: &str) -> Option<Calibration> {
        let lenses = self.called(name);
        let [low, high] = lenses.first()?.range();
        let camera = self.camera(shot);
        let crop = photo_crop(camera.map(|c| c.crop), shot)?;
        // A prime says itself what a file without a focal length doesn't.
        let focal = if shot.focal > 0.0 { shot.focal.clamp(low, high) } else if low == high { low } else { return None };
        self.calibration(lenses[0].display_name(), &lenses, &Shot { focal, ..shot.clone() }, camera, crop)
    }

    fn choices(&self, shot: &Shot) -> Vec<Choice> {
        let camera = self.camera(shot);
        let Some(crop) = photo_crop(camera.map(|c| c.crop), shot) else { return Vec::new() };
        let mut entries: std::collections::BTreeMap<String, Vec<&Lens>> = Default::default();
        for lens in self.data.lenses.iter().filter(|l| !l.mounts.iter().all(|m| fixed(m)) && crop >= l.crop * LARGER_SENSOR) {
            entries.entry(lens.display_name()).or_default().push(lens);
        }
        let corner = FULL_FRAME / crop / 2.0;
        let each = entries.into_iter().filter_map(|(name, lenses)| {
            let Details { focal, widest, .. } = Details::of(&lenses);
            let measured = || lenses.iter().flat_map(|l| l.vignetting.iter().map(|r| r[1])).min_by(f64::total_cmp);
            let at = shot.aperture.or(widest).or_else(measured).unwrap_or(0.0);
            // Without a focal length a zoom shows none of its measurements.
            let known = shot.focal > 0.0 || focal[0] == focal[1];
            let used = if shot.focal > 0.0 { shot.focal.clamp(focal[0], focal[1]) } else { focal[0] };
            let set = Shot { focal: used, aperture: (at > 0.0).then_some(at), ..shot.clone() };
            let found = self.calibration(name.clone(), &lenses, &set, camera, crop).filter(|_| known);
            if known && found.is_none() {
                return None;
            }
            let distortion = found.as_ref().and_then(|c| c.distortion).map(|d| d.scale(corner) - 1.0);
            let vignetting = found.as_ref().and_then(|c| c.vignetting).map(|v| v.gain(corner).log2());
            let reach = if shot.focal > 0.0 { (used / shot.focal).log2().abs() * 40.0 } else { 0.0 };
            let speed = match (widest, shot.aperture) {
                (Some(widest), Some(aperture)) => (widest / aperture).log2().abs() * 2.0,
                _ => 0.0,
            };
            // Behind the lenses themselves: those with a converter on.
            let converted = if lenses[0].models.iter().any(|m| m.contains(" + ")) { 20.0 } else { 0.0 };
            let missing = if distortion.is_none() { 0.7 } else { 0.0 } + if vignetting.is_none() { 0.7 } else { 0.0 };
            Some(Choice { name, focal, widest, distortion, vignetting, at, unlike: reach + speed + converted + missing })
        });
        each.collect()
    }

    fn calibration(&self, name: String, lenses: &[&Lens], shot: &Shot, camera: Option<&Camera>, crop: f64) -> Option<Calibration> {
        // Each correction from the calibration made on the sensor closest in
        // size that isn't smaller than the photograph's, as lensfun chooses.
        let nearest = |has: &dyn Fn(&Lens) -> bool| {
            lenses.iter().copied()
                .filter(|l| has(l) && crop >= l.crop * LARGER_SENSOR)
                .max_by(|a, b| a.crop.total_cmp(&b.crop).then_with(|| self.fits(a, camera).cmp(&self.fits(b, camera))))
        };
        let distortion = nearest(&|l| l.distortion.is_some())
            .and_then(|l| Some((l, interpolated(l.distortion.as_ref()?, shot.focal, |_| true)?)))
            .and_then(|(l, (model, terms))| Distortion::new(model, &terms, l.hugin_radius()));
        let tca = nearest(&|l| l.tca.is_some())
            .and_then(|l| Some((l, interpolated(l.tca.as_ref()?, shot.focal, |term| term >= 2)?)))
            .and_then(|(l, (model, terms))| Tca::new(model, &terms, l.hugin_radius()));
        let vignetting = shot.aperture.and_then(|aperture| {
            let lens = nearest(&|l| !l.vignetting.is_empty())?;
            Some(Vignetting { terms: lens.vignetting_at(shot.focal, aperture, shot.distance.unwrap_or(FAR))?, radius: FULL_FRAME / lens.crop / 2.0 })
        });
        let aspect = match camera {
            Some(c) if fixed(&c.mount) => None,
            Some(c) if c.mount.contains("4/3") || c.crop < 0.9 => Some(4.0 / 3.0),
            None if crop < 0.9 || crop > 1.9 => Some(4.0 / 3.0),
            _ => Some(1.5),
        };
        let found = Calibration { name, crop, aspect, distortion, tca, vignetting };
        (found.distortion.is_some() || found.tca.is_some() || found.vignetting.is_some()).then_some(found)
    }

    /// The one lens of a compact camera. Entries for its converters are
    /// apart, and the file doesn't say one was on.
    fn fixed_lenses(&self, camera: &Camera) -> Vec<&Lens> {
        let all = self.data.lenses.iter().filter(|l| l.mounts.contains(&camera.mount));
        all.filter(|l| !l.models.iter().any(|m| {
            let m = m.to_lowercase();
            ["converter", "adapter", "wcl", "tcl", "macro mode", "underwater", "attachment"].iter().any(|w| m.contains(w))
        })).collect()
    }

    /// The entries (one per calibrated sensor size) of the lens the
    /// photograph names.
    fn lenses(&self, shot: &Shot, camera: Option<&Camera>) -> Vec<&Lens> {
        shot.lenses.iter().filter_map(|(make, model)| Names::wanted(make.as_deref(), model, shot))
            .map(|wanted| self.named(&wanted, camera)).find(|found| !found.is_empty()).unwrap_or_default()
    }

    fn named(&self, wanted: &Names, camera: Option<&Camera>) -> Vec<&Lens> {
        let mut found: Vec<(usize, &Lens, Option<&str>)> = self.names.iter().zip(&self.data.lenses)
            .filter(|(_, lens)| !lens.mounts.iter().all(|m| fixed(m)))
            .filter_map(|(names, lens)| {
                let (differences, code) = wanted.differences(names)?;
                Some((differences, lens, code))
            })
            .collect();
        if found.is_empty() {
            return Vec::new();
        }
        // A name without a product code takes the entries with one too, unless
        // the lens was sold under several.
        let mut codes: Vec<&str> = found.iter().filter_map(|(_, _, code)| *code).collect();
        codes.sort_unstable();
        codes.dedup();
        let coded = !wanted.words[0].codes.is_empty();
        if (coded || codes.len() > 1) && found.iter().any(|(differences, ..)| *differences == 0) {
            found.retain(|(differences, ..)| *differences == 0);
        } else if !coded && codes.len() > 1 {
            return Vec::new();
        }
        // Two makers' lenses under one name: the camera's mount decides, or
        // the photograph gets neither.
        let maker = |l: &Lens| maker_key(&l.makers[0]);
        if found.iter().any(|(_, l, _)| maker(l) != maker(found[0].1)) {
            found.retain(|(_, l, _)| self.fits(l, camera) == 2);
            if found.iter().any(|(_, l, _)| maker(l) != maker(found[0].1)) {
                return Vec::new();
            }
        }
        found.into_iter().map(|(_, l, _)| l).collect()
    }

    /// 2 when the lens has the camera's mount, 1 when it fits it, else 0
    /// (an adapter).
    fn fits(&self, lens: &Lens, camera: Option<&Camera>) -> u8 {
        let Some(camera) = camera else { return 0 };
        if lens.mounts.contains(&camera.mount) {
            return 2;
        }
        let compatible = self.data.mounts.iter().find(|m| m[0] == camera.mount);
        u8::from(compatible.is_some_and(|m| m[1..].iter().any(|m| lens.mounts.contains(m))))
    }
}

/// lensfun's mounts of cameras with a built-in lens start in lower case.
fn fixed(mount: &str) -> bool {
    mount.starts_with(|c: char| c.is_lowercase())
}

/// The crop factor of the photograph's own frame: the camera's, or less of
/// the sensor in a crop mode (DX on a full frame body). `None` when nothing
/// says how large the sensor is.
fn photo_crop(camera: Option<f64>, shot: &Shot) -> Option<f64> {
    let said = (shot.focal_35mm > 0.0 && shot.focal > 0.0).then(|| shot.focal_35mm / shot.focal);
    match (camera, said) {
        // Whole millimetres make the ratio coarse, so only a clear step is a
        // crop mode, and then it is the usual 1.5.
        (Some(camera), Some(said)) if (1.4..1.65).contains(&(said / camera)) && camera < 1.1 => Some(camera * 1.5),
        (Some(camera), _) => Some(camera),
        (None, Some(said)) => [0.79, 1.0, 1.5, 1.6, 2.0].into_iter().find(|c| (said / c - 1.0).abs() < 0.03),
        (None, None) => None,
    }
}

impl Lens {
    fn display_name(&self) -> String {
        let model = self.models.last().unwrap_or(&self.models[0]);
        let maker = self.makers.last().unwrap_or(&self.makers[0]);
        if squeezed(model).contains(&squeezed(maker)) { model.clone() } else { format!("{maker} {model}") }
    }

    /// Half the short side of the calibration's frame in mm: the unit of
    /// radius of the distortion and fringing models.
    fn hugin_radius(&self) -> f64 {
        FULL_FRAME / self.crop / self.aspect.hypot(1.0) / 2.0
    }

    fn focals(&self) -> impl Iterator<Item = f64> {
        let terms = self.distortion.iter().chain(&self.tca).flat_map(|t| t.rows.iter().map(|r| r[0]));
        terms.chain(self.vignetting.iter().map(|r| r[0]))
    }

    /// The shortest and longest focal length. A name with a teleconverter
    /// gives the lens's own, so those come from the calibrations.
    fn range(&self) -> [f64; 2] {
        let converted = self.models.iter().any(|m| m.contains(" + "));
        let named = self.models.iter().find_map(|m| Specification::parse(m).focal).filter(|_| !converted);
        self.focal.or(named).unwrap_or_else(|| [self.focals().fold(f64::MAX, f64::min), self.focals().fold(0.0, f64::max)])
    }

    fn reaches(&self, focal: f64) -> bool {
        let [low, high] = self.range();
        // Cameras round, and a zoom's real ends lie a little off its name.
        focal >= low * 0.93 - 0.5 && focal <= high * 1.07 + 0.5
    }

    /// `lfLens::InterpolateVignetting`: inverse distance weighting over focal
    /// length, aperture and distance; nothing when no calibration is near.
    fn vignetting_at(&self, focal: f64, aperture: f64, distance: f64) -> Option<[f64; 3]> {
        let [low, high] = self.range();
        let span = if high > low { high - low } else { 1.0 };
        let (mut total, mut nearest, mut sum) = (0.0, f64::MAX, [0.0; 3]);
        for &[f, a, d, k1, k2, k3] in &self.vignetting {
            let off = [(f - focal) / span, 4.0 / a - 4.0 / aperture, 0.1 / d - 0.1 / distance];
            let off = off.iter().map(|v| v * v).sum::<f64>().sqrt();
            if off < 1e-4 {
                return Some([k1, k2, k3]);
            }
            nearest = nearest.min(off);
            let weight = off.powf(-3.5);
            total += weight;
            for (s, k) in sum.iter_mut().zip([k1, k2, k3]) {
                *s += weight * k;
            }
        }
        (nearest <= 1.0).then(|| sum.map(|s| s / total))
    }
}

/// `lfLens::InterpolateDistortion`/`InterpolateTCA`: the model's terms at
/// `focal`, by a Hermite spline through the neighbouring calibrations, the
/// end ones beyond them. Terms `scaled` says fall as 1/f are interpolated
/// multiplied by f.
fn interpolated(terms: &Terms, focal: f64, scaled: impl Fn(usize) -> bool) -> Option<(&str, Vec<f64>)> {
    let mut rows: Vec<&Vec<f64>> = terms.rows.iter().collect();
    rows.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let model = terms.model.as_str();
    let at = rows.partition_point(|r| r[0] < focal);
    let Some(after) = rows.get(at) else { return Some((model, rows.last()?[1..].to_vec())) };
    if after[0] == focal || at == 0 {
        return Some((model, after[1..].to_vec()));
    }
    let before = rows[at - 1];
    let t = (focal - before[0]) / (after[0] - before[0]);
    let out = (1..before.len()).map(|i| {
        let scale = |f: f64| if scaled(i - 1) { f } else { 1.0 };
        let y = |r: &Vec<f64>| r[i] * scale(r[0]);
        let (y2, y3) = (y(before), y(after));
        let tg2 = if at >= 2 { (y3 - y(rows[at - 2])) * 0.5 } else { y3 - y2 };
        let tg3 = rows.get(at + 1).map_or(y3 - y2, |r| (y(r) - y2) * 0.5);
        let (t2, t3) = (t * t, t * t * t);
        ((2.0 * t3 - 3.0 * t2 + 1.0) * y2 + (t3 - 2.0 * t2 + t) * tg2 + (-2.0 * t3 + 3.0 * t2) * y3 + (t3 - t2) * tg3) / scale(focal)
    });
    Some((model, out.collect()))
}

/// The corrections for one photograph: its lens at the focal length,
/// aperture and distance it was made with. Radii are in mm on the sensor, so
/// it applies to any reduced copy of the picture.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Calibration {
    pub name: String,
    /// The crop factor of the photograph's frame.
    crop: f64,
    /// The sensor's own shape, where known: a picture of another shape is a
    /// part of it (the 1:1 and 16:9 modes of a 3:2 camera).
    aspect: Option<f64>,
    pub distortion: Option<Distortion>,
    pub tca: Option<Tca>,
    pub vignetting: Option<Vignetting>,
}

impl Calibration {
    /// mm on the sensor per pixel of a `w` × `h` copy of the whole picture.
    pub fn pitch(&self, w: f64, h: f64) -> f64 {
        let diagonal = FULL_FRAME / self.crop;
        match self.aspect {
            Some(aspect) if (w / h / aspect - 1.0).abs() > 0.04 => {
                let height = diagonal / aspect.hypot(1.0);
                if w / h < aspect { height / h } else { height * aspect / w }
            }
            _ => diagonal / w.hypot(h),
        }
    }

    /// What to multiply a corrected radius of `r` mm by for the radius
    /// `plane` (0 red, 1 green, 2 blue) was recorded at.
    #[inline]
    pub fn source_scale(&self, plane: usize, r: f64) -> f64 {
        let distorted = self.distortion.map_or(1.0, |d| d.scale(r));
        match &self.tca {
            Some(tca) if plane != 1 => distorted * tca.scale(plane / 2, r * distorted),
            _ => distorted,
        }
    }

    /// [`Self::source_scale`] of the three planes.
    #[inline]
    pub fn source_scales(&self, r: f64) -> [f64; 3] {
        let distorted = self.distortion.map_or(1.0, |d| d.scale(r));
        match &self.tca {
            Some(tca) => [distorted * tca.scale(0, r * distorted), distorted, distorted * tca.scale(1, r * distorted)],
            None => [distorted; 3],
        }
    }

    /// The gain at a recorded radius of `r` mm.
    #[inline]
    pub fn gain(&self, r: f64) -> f64 {
        self.vignetting.map_or(1.0, |v| v.gain(r))
    }
}

/// `1 + a r + b r² + c r³ + d r⁴`, r in mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Distortion([f64; 4]);

impl Distortion {
    /// lensfun scales the poly3 and ptlens models so the picture's centre
    /// keeps its size (`rescale_polynomial_coefficients`).
    fn new(model: &str, terms: &[f64], radius: f64) -> Option<Self> {
        let [a, b, c, d] = match *terms {
            [k1] if model == "poly3" => [0.0, k1 / (1.0 - k1).powi(3), 0.0, 0.0],
            [k1, k2] if model == "poly5" => [0.0, k1, 0.0, k2],
            [a, b, c] if model == "ptlens" => {
                let d = 1.0 - a - b - c;
                [c / d.powi(2), b / d.powi(3), a / d.powi(4), 0.0]
            }
            _ => return None,
        };
        let terms = [a / radius, b / radius.powi(2), c / radius.powi(3), d / radius.powi(4)];
        terms.iter().any(|&t| t != 0.0).then_some(Self(terms))
    }

    #[inline]
    fn scale(&self, r: f64) -> f64 {
        let [a, b, c, d] = self.0;
        1.0 + r * (a + r * (b + r * (c + r * d)))
    }
}

/// Lateral chromatic aberration: `v + c r + b r²` for red and for blue.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Tca([[f64; 3]; 2]);

impl Tca {
    fn new(model: &str, terms: &[f64], radius: f64) -> Option<Self> {
        let planes = match *terms {
            [kr, kb] if model == "linear" => [[kr, 0.0, 0.0], [kb, 0.0, 0.0]],
            [vr, vb, cr, cb, br, bb] if model == "poly3" => [[vr, cr, br], [vb, cb, bb]],
            _ => return None,
        };
        let planes = planes.map(|[v, c, b]| [v, c / radius, b / radius.powi(2)]);
        (planes != [[1.0, 0.0, 0.0]; 2]).then_some(Self(planes))
    }

    #[inline]
    fn scale(&self, plane: usize, r: f64) -> f64 {
        let [v, c, b] = self.0[plane];
        v + r * (c + r * b)
    }
}

/// `1 + k1 r² + k2 r⁴ + k3 r⁶` of the centre's light reaches radius r, in
/// units of the calibration's half diagonal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Vignetting {
    terms: [f64; 3],
    radius: f64,
}

impl Vignetting {
    #[inline]
    fn gain(&self, r: f64) -> f64 {
        let r2 = (r / self.radius).powi(2);
        let [k1, k2, k3] = self.terms;
        // No lens loses more than about four stops; past that the polynomial
        // has left its data.
        1.0 / (1.0 + r2 * (k1 + r2 * (k2 + r2 * k3))).max(0.05)
    }
}

// MARK: Names

/// The letters and digits of `text`, lower case, without accents.
fn squeezed(text: &str) -> String {
    plain(text).chars().filter(|c| c.is_alphanumeric()).collect()
}

fn plain(text: &str) -> String {
    text.to_lowercase().chars().map(|c| match c {
        'ä' | 'á' | 'à' => 'a',
        'ö' | 'ó' => 'o',
        'ü' => 'u',
        'é' | 'è' => 'e',
        c => c,
    }).collect()
}

/// One word for each maker, whatever its files call it.
fn maker_key(maker: &str) -> String {
    let maker = squeezed(maker);
    for (known, key) in [
        ("nikon", "nikon"), ("canon", "canon"), ("fuji", "fujifilm"), ("olympus", "olympus"), ("omdigital", "olympus"),
        ("omsystem", "olympus"), ("ricoh", "pentax"), ("pentax", "pentax"), ("asahi", "pentax"), ("lumix", "panasonic"), ("panasonic", "panasonic"),
        ("leica", "leica"), ("sony", "sony"), ("hasselblad", "hasselblad"), ("samsung", "samsung"), ("samyang", "samyang"),
        ("rokinon", "samyang"), ("walimex", "samyang"), ("zeiss", "zeiss"), ("carlzeiss", "zeiss"), ("cosina", "voigtlander"),
        ("voigtlander", "voigtlander"), ("venus", "laowa"), ("laowa", "laowa"),
    ] {
        if maker.contains(known) {
            return key.into();
        }
    }
    maker
}

fn camera_key(make: &str, model: &str) -> String {
    let (key, model) = (maker_key(make), squeezed(model));
    let first = squeezed(make.split_whitespace().next().unwrap_or(""));
    let model = model.strip_prefix(&key).or_else(|| model.strip_prefix(&first).filter(|_| !first.is_empty())).unwrap_or(&model);
    model.to_string()
}

/// Focal lengths and widest apertures, as lens names spell them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Specification {
    focal: Option<[f64; 2]>,
    aperture: Option<[f64; 2]>,
}

/// Runs of letters, of digits (with a decimal point), and single signs.
fn pieces(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let chars: Vec<char> = plain(text).chars().collect();
    let kind = |i: usize| match chars.get(i) {
        Some(c) if c.is_ascii_digit() => 1,
        Some('.') if i > 0 && chars[i - 1].is_ascii_digit() && chars.get(i + 1).is_some_and(char::is_ascii_digit) => 1,
        Some(c) if c.is_alphabetic() => 2,
        _ => 0,
    };
    let mut last = 0;
    for (i, c) in chars.iter().enumerate() {
        let k = kind(i);
        match out.last_mut() {
            Some(piece) if k != 0 && k == last => piece.push(*c),
            _ if c.is_whitespace() => {}
            _ => out.push(c.to_string()),
        }
        last = k;
    }
    out
}

impl Specification {
    fn parse(name: &str) -> Self {
        let pieces = pieces(name);
        let value = |i: usize| pieces.get(i).and_then(|p| p.parse::<f64>().ok());
        let mut found = Self::default();
        for (i, piece) in pieces.iter().enumerate() {
            // "24-70mm", "50mm", also "24mm-70mm".
            if piece == "mm" && i >= 1 && found.focal.is_none()
                && let Some(high) = value(i - 1)
            {
                let ranged = i >= 3 && pieces[i - 2] == "-";
                found.focal = Some([if ranged { value(i - 3).unwrap_or(high) } else { high }, high]);
            }
            // "f/2.8", "F2.8", "1:2.8", with "-4" after.
            let start = match piece.as_str() {
                "f" if pieces.get(i + 1).is_some_and(|p| p == "/") => i + 2,
                "f" => i + 1,
                ":" if i >= 1 && pieces[i - 1] == "1" => i + 1,
                _ => continue,
            };
            if found.aperture.is_none()
                && let Some(low) = value(start).filter(|v| (0.7..=32.0).contains(v))
            {
                let high = pieces.get(start + 1).filter(|p| *p == "-").and_then(|_| value(start + 2));
                found.aperture = Some([low, high.unwrap_or(low)]);
            }
        }
        found
    }
}

/// Words that say nothing about which lens it is: units, and series, glass
/// and coating names that are left out as often as not.
const SILENT: &[&str] = &[
    "mm", "f", "lens", "nikkor", "zoom", "objektiv", "if", "ed", "asph", "asp", "aspherical", "power", "digital", "smc", "hd", "the", "for",
    "zuiko", "lumix", "g", "with", "t",
];

/// The same for one maker's names: Sigma's Art line, autofocus where all are,
/// and the mount a lens was bought for.
fn silent_for(maker: &str) -> &'static [&'static str] {
    match maker {
        "sigma" => &["a"],
        "tamron" => &["af", "sp", "e"],
        "tokina" => &["af"],
        "viltrox" => &["af", "e", "fe", "z", "xf"],
        "zeiss" => &["ze"],
        _ => &[],
    }
}

/// A name's words that tell its lens apart, sorted, and its product codes
/// ("A025", Sigma's "021"), which count only where both names have one.
#[derive(Clone, Debug, Default, PartialEq)]
struct Words {
    telling: Vec<String>,
    codes: Vec<String>,
}

impl Words {
    fn of(name: &str, makers: &[String]) -> Self {
        // A teleconverter follows a plus: "+ 1.4x", "+ EF 2x II extender".
        // Its factor is told apart, its own name isn't the lens's.
        let (name, added) = name.split_once(" + ").map_or((name, None), |(name, added)| (name, Some(plain(added))));
        // Sony's order numbers.
        let name = name.split_once("(SEL").map_or(name, |(name, _)| name);
        let specification = Specification::parse(name);
        let known: Vec<f64> = specification.focal.into_iter().chain(specification.aperture).flatten().collect();
        // Olympus's mirrorless lenses, not the older SLR ones.
        let pieces = pieces(&plain(name).replace("m.zuiko", "mzuiko"));
        let whole = |p: &str| p.chars().all(|c| c.is_ascii_digit());
        // "A025", "F016", but not "S 50mm" or "F11".
        let code = |letter: &str, number: &str| {
            let lengths = match letter {
                "f" => 3..=3,
                l if l.len() == 1 && l.chars().all(char::is_alphabetic) => 2..=3,
                _ => return false,
            };
            whole(number) && lengths.contains(&number.len()) && !number.parse().is_ok_and(|v: f64| known.contains(&v))
        };
        let mut words = Self::default();
        let mut i = 0;
        while i < pieces.len() {
            let piece = pieces[i].as_str();
            i += 1;
            if let Some(next) = pieces.get(i).filter(|n| code(piece, n)) {
                words.codes.push(next.clone());
                i += 1;
                // "A063Z", "A035E": the mount.
                i += usize::from(pieces.get(i).is_some_and(|p| p.len() == 1 && ["e", "z", "x", "n", "s", "p"].contains(&p.as_str())));
                continue;
            }
            let number = piece.parse::<f64>().ok();
            if !piece.chars().any(char::is_alphanumeric) || number.is_some_and(|v| known.contains(&v)) {
                continue;
            }
            if whole(piece) && (2..=3).contains(&piece.len()) {
                words.codes.push(piece.into());
                continue;
            }
            let word = match piece {
                "art" => "a",
                "contemporary" => "c",
                "sports" | "sport" => "s",
                word => word,
            };
            let is_maker = makers.iter().any(|m| m == word || *m == maker_key(word));
            if SILENT.contains(&word) || is_maker || makers.iter().any(|m| silent_for(m).contains(&word)) {
                continue;
            }
            words.telling.push(word.into());
        }
        if let Some(added) = added {
            let factor: String = added.chars().skip_while(|c| !c.is_ascii_digit()).take_while(|c| c.is_ascii_digit() || *c == '.').collect();
            // Sigma's MC-11 and the like only adapt the mount.
            if !added.starts_with("mc") {
                words.telling.push(format!("+{factor}"));
            }
        }
        words.telling.sort();
        words.telling.dedup();
        words
    }
}

/// A lens's names, taken apart for comparison.
#[derive(Clone, Debug)]
pub(super) struct Names {
    makers: Vec<String>,
    specification: Specification,
    words: Vec<Words>,
}

impl Names {
    fn of(lens: &Lens) -> Self {
        let makers: Vec<String> = lens.makers.iter().map(|m| maker_key(m)).collect();
        let mut specification = lens.models.iter().map(|m| Specification::parse(m)).fold(Specification::default(), |a, b| {
            Specification { focal: a.focal.or(b.focal), aperture: a.aperture.or(b.aperture) }
        });
        specification.focal = specification.focal.or(lens.focal);
        specification.aperture = specification.aperture.or(lens.aperture);
        let mut words: Vec<Words> = Vec::new();
        for model in &lens.models {
            // One entry for a lens and its second version, which has the same glass.
            if let Some((name, _)) = model.split_once(" I/II") {
                words.push(Words::of(name, &makers));
                words.push(Words::of(&format!("{name} II"), &makers));
            } else {
                words.push(Words::of(model, &makers));
            }
        }
        Self { makers, specification, words }
    }

    /// The lens a photograph names; `None` when it only gives a focal length
    /// ("50.0 mm f/1.8", "35mm"), which any maker's lens may have.
    fn wanted(make: Option<&str>, model: &str, shot: &Shot) -> Option<Self> {
        let named = Specification::parse(model);
        let specification = Specification { focal: named.focal.or(shot.range), aperture: named.aperture.or(shot.widest) };
        let pieces = pieces(model);
        if !pieces.iter().any(|p| p.chars().any(char::is_alphabetic) && p != "mm" && p != "f") {
            return None;
        }
        let mut makers: Vec<String> = make.iter().map(|m| maker_key(m)).collect();
        // Many lenses name their maker in the model alone. A camera maker's
        // "make" beside it may be the camera's.
        const IN_NAMES: [&str; 11] = ["tamron", "sigma", "tokina", "samyang", "zeiss", "voigtlander", "laowa", "viltrox", "sirui", "nikon", "canon"];
        if let Some(maker) = pieces.iter().map(|p| maker_key(p)).find(|p| IN_NAMES.contains(&p.as_str())) {
            makers = vec![maker];
        }
        let words = vec![Words::of(model, &makers)];
        Some(Self { makers, specification, words })
    }

    /// Whether `known` is this lens: `None` when it isn't, else 0, or 1 when
    /// only one of the two names has a product code; and `known`'s code.
    fn differences<'a>(&self, known: &'a Self) -> Option<(usize, Option<&'a str>)> {
        if !self.makers.is_empty() && !self.makers.iter().any(|m| known.makers.contains(m)) {
            return None;
        }
        let near = |a: Option<[f64; 2]>, b: Option<[f64; 2]>, by: f64| match (a, b) {
            (Some(a), Some(b)) => a.iter().zip(b).all(|(a, b)| (a / b - 1.0).abs() < by),
            _ => false,
        };
        if !near(self.specification.focal, known.specification.focal, 0.02)
            || !near(self.specification.aperture, known.specification.aperture, 0.05)
        {
            return None;
        }
        let mine = &self.words[0];
        known.words.iter().filter(|theirs| mine.telling == theirs.telling).filter_map(|theirs| {
            let differences = match (mine.codes.is_empty(), theirs.codes.is_empty()) {
                (true, true) => 0,
                (false, false) if mine.codes.iter().any(|c| theirs.codes.contains(c)) => 0,
                (false, false) => return None,
                _ => 1,
            };
            Some((differences, theirs.codes.first().map(String::as_str)))
        }).max_by_key(|&(differences, code)| (code.is_some(), std::cmp::Reverse(differences)))
    }
}

/// The database's lens for a name, or the closest ones and what differs, for
/// the `lens_probe` example.
#[doc(hidden)]
pub fn match_name(make: &str, model: &str, range: [f64; 2], widest: [f64; 2]) -> String {
    let slot = DATA.read().unwrap().clone().unwrap();
    let database = slot.read.get_or_init(|| Some(Database::parse(&std::fs::read(&slot.path).unwrap()).unwrap()));
    let database = database.as_ref().unwrap();
    let shot = Shot { lenses: vec![(Some(make.into()), model.into())], range: Some(range), widest: Some(widest), ..Default::default() };
    let found = database.lenses(&shot, None);
    if !found.is_empty() {
        let mut names: Vec<String> = found.iter().map(|l| l.models.join(" = ")).collect();
        names.dedup();
        return format!("OK {}", names.join(" ; "));
    }
    let Some(wanted) = Names::wanted(Some(make), model, &shot) else { return "BARE".into() };
    let mut near: Vec<(usize, String)> = Vec::new();
    for (names, lens) in database.names.iter().zip(&database.data.lenses) {
        let words = &wanted.words[0].telling;
        if !wanted.makers.iter().any(|m| names.makers.contains(m)) || lens.mounts.iter().all(|m| fixed(m)) { continue }
        let mut open = wanted.clone();
        for theirs in &names.words {
            open.words = vec![theirs.clone()];
            if open.differences(names).is_some() {
                let theirs = &theirs.telling;
                let extra: Vec<_> = words.iter().filter(|w| !theirs.contains(w)).collect();
                let missing: Vec<_> = theirs.iter().filter(|w| !words.contains(w)).collect();
                near.push((extra.len() + missing.len(), format!("{} +{extra:?} -{missing:?}", lens.models[0])));
            }
        }
    }
    near.sort();
    near.dedup();
    near.first().map_or("NONE".into(), |(_, n)| format!("NEAR {n}"))
}

#[cfg(test)]
pub(super) mod tests;
