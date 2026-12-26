//! The tooltips of the inspector's controls, keyed by parameter path, and of
//! its groups, keyed by title. The web app (`web/help.js`) has a test that
//! compares its table with these.
//! A control without an entry has no tooltip.

/// A control's tooltip. A grain lane (`film_render.grain.rms_granularity.1`)
/// shares its array's.
/// Prep › Backlight, on a negative (`NegativeScanRows`).
pub const SCAN_ILLUMINANT: &str = "The light behind the negative while it was photographed or scanned. Daylight suits most light pads and scanners.";

pub fn text(path: &str) -> Option<&'static str> {
    if path == crate::negative::SCAN_ILLUMINANT {
        return Some(SCAN_ILLUMINANT);
    }
    let lookup = |p: &str| PATHS.iter().find(|(key, _)| *key == p).map(|(_, text)| *text);
    lookup(path).or_else(|| crate::state::grain_lane(path).and_then(|(field, _)| lookup(&format!("film_render.grain.{field}"))))
}

pub fn group(title: &str) -> Option<&'static str> {
    GROUPS.iter().find(|(key, _)| *key == title).map(|(_, text)| *text)
}

pub const FILM: &str = "The film the photograph is shot on: its colour response, contrast, grain and halation, from the stock’s measured data.";
pub const PAPER: &str = "The paper the negative is printed on: its contrast, colour and blacks. Changing the film picks the paper it was made for, unless the lock on “printed on”, under the photograph, is closed.";
/// The paper lock, under the photograph and in the paper tray's foot: open, then closed.
pub const PAPER_LOCK: &str = "Keep this paper when you change film. Open, a new film brings the paper made for it.";
pub const PAPER_KEPT: &str = "This paper stays when you change film. Click to let a new film bring the paper made for it.";

const PATHS: &[(&str, &str)] = &[
    // Prep: white balance and brightness
    ("io.raw_white_balance.mode", "How the RAW’s colours are balanced before the film. As Shot uses the camera’s setting; Daylight and Tungsten balance for that light; Custom sets temperature and tint. Presets set it too, as they do in the Python app."),
    ("io.raw_white_balance.temperature", "The colour of the light to balance for, in kelvin. Lower makes the photograph cooler, higher warmer; 6504 K is Daylight."),
    ("io.raw_white_balance.tint", "1 is neutral. Higher is greener, lower more magenta."),
    ("camera.auto_exposure_method", "Which part of the photograph the meter reads. Average and Median read the whole frame; Center-Weighted, Partial and Multi-Zone favour the centre; Matrix weighs a 5 × 5 grid; Highlight-Weighted favours bright areas, to keep them from clipping."),
    // Prep: tone, colour, detail. Applied to the scene before the film.
    ("prep.highlights", "Darkens (left) or brightens (right) the brightest parts of the scene before the film sees them. Far left recovers highlights that would otherwise crowd the film’s shoulder."),
    ("prep.shadows", "Brightens (right) or darkens (left) the darkest parts of the scene before the film sees them."),
    ("prep.contrast", "Spreads the scene’s tones apart or draws them together around the mid-tones, before the film adds its own contrast."),
    ("prep.lift", "Raises or lowers the scene’s blacks, with less effect on brighter tones."),
    ("prep.gain", "Brightens or darkens the scene’s brighter tones, with less effect on the blacks."),
    ("prep.color_boost", "Strengthens or mutes muted colours more than colours that are already strong, before the film."),
    ("prep.saturation", "Strengthens or mutes all colours evenly, before the film."),
    ("prep.midtone_detail", "Local contrast in the mid-tones: right adds texture and clarity, left softens it."),
    // Prep: how the file is read
    ("io.input_interpretation.linear", "The file holds linear values, without the colour space’s curve."),
    ("io.input_color_space", "The colour space the file’s values are in."),
    ("io.input_cctf_decoding", "Decodes the colour space’s curve (its gamma) to linear light. Turn it off for files that are already linear."),
    // Output: vignette (post-crop, carried in presets)
    ("vignette.amount", "Darkens (left) or lightens (right) the edges and corners of the cropped photograph, inside any border. 0 is off. Saved in presets."),
    ("vignette.midpoint", "How far the vignette reaches toward the centre: left pulls it closer in, right pushes it out to the corners."),
    ("vignette.roundness", "Shape of the vignette: left follows the rectangular edges, 0 is an ellipse matching the frame, right makes it circular."),
    ("vignette.feather", "How softly the vignette fades in: 0 gives a sharp edge, higher gives a broad, gradual falloff."),
    // Lab: camera
    ("camera.exposure_compensation_ev", "Over- or underexposes the film. With Enlarger › Exposure compensation on (the default), the print makes up for it: mid-tones keep their brightness while the negative’s density, grain and highlight and shadow detail change. To make the photograph brighter, use Prep › Exposure."),
    ("camera.film_format_mm", "The film the photograph was taken on, by the frame’s long edge. Grain, halation, scatter and diffusion are all sized on the film, so a smaller format shows them larger."),
    ("camera.lens_blur_um", "Softness of the taking lens, measured on the film. 0 is a perfect lens."),
    // Lens Diffusion
    ("camera.diffusion_filter.filter_family", "The filter in front of the lens. Glimmerglass is the subtlest and tightest; Black Pro-Mist a concentrated, warm halo that also lifts the shadows; Pro-Mist a wider glow; CineBloom the widest, warmest bloom."),
    ("camera.diffusion_filter.strength", "The filter’s grade, as sold: 1/8, 1/4, 1/2, 1 and 2. More spreads more light into the halo, which also lifts shadows and lowers contrast."),
    ("camera.diffusion_filter.spatial_scale", "How far the halo spreads from each highlight, without changing how much light it takes."),
    ("camera.diffusion_filter.halo_warmth", "Warms (right) or cools (left) the halo, on top of the filter’s own tint. 0 keeps the filter’s."),
    ("camera.diffusion_filter.core_intensity", "The share of diffused light kept close to each highlight. 1 is the filter’s own; the core, halo and bloom shares are balanced to add up."),
    ("camera.diffusion_filter.halo_intensity", "The share of diffused light in the mid-sized halo. 1 is the filter’s own."),
    ("camera.diffusion_filter.bloom_intensity", "The share of diffused light in the wide bloom. 1 is the filter’s own."),
    ("camera.diffusion_filter.halo_size", "The mid-sized halo’s radius. 1 is the filter’s own."),
    ("camera.diffusion_filter.bloom_size", "The wide bloom’s radius. 1 is the filter’s own."),
    // Full Spectrum
    ("camera.full_spectrum.source", "Estimated from RGB infers approximate UV and NIR reflectance from visible chromaticity cues (foliage, sky, water, skin) and cannot separate metameric materials with identical RGB (for example, green paint vs chlorophyll leaves). Full-Spectrum RAW applies only the optical filter and receiver curves to real unfiltered camera captures."),
    ("camera.full_spectrum.filter", "Optical glass mounted in front of a full-spectrum sensor or IR film (320–950 nm). UV 360 nm is a narrow UV bandpass; 550–850 nm are Schott/Hoya long-pass filters; IR Chrome pairs visible blue-green with NIR."),
    ("camera.full_spectrum.receiver", "Spectral sensitivity of the capture medium from 320–950 nm. Silicon CMOS models real Bayer dye convergence in deep NIR; Aerochrome 1443, Kodak HIE and Rollei IR 400 model infrared film emulsions."),
    ("camera.full_spectrum.channel_swap", "Swaps the red and blue channels after optical filtering — the classic digital IR swap for blue skies and warm foliage."),
    ("camera.full_spectrum.ir_white_balance", "Neutralizes the channel gains so a neutral broadband target stays grey through the chosen filter. Turn off to keep the filter’s raw colour cast."),
    ("camera.full_spectrum.ir_focus_shift_um", "Axial focus shift (µm) scaled by how far the transmitted mean wavelength sits from 550 nm. 0 is apochromatic focus."),
    ("camera.full_spectrum.wood_effect", "Strength of the estimated chlorophyll NIR red-edge lift on green foliage in Estimated from RGB mode. Has no effect on Full-Spectrum RAW."),
    ("camera.full_spectrum.sky_ir_darkening", "Strength of Rayleigh sky NIR darkening in Estimated from RGB mode. Higher values drop blue sky toward black in IR while keeping clouds neutral. Has no effect on Full-Spectrum RAW."),
    ("camera.full_spectrum.uv_melanin_contrast", "Strength of estimated UV skin melanin absorption in Estimated from RGB mode, darkening warm skin tones under UV 360 nm. Has no effect on Full-Spectrum RAW."),
    // Film Curves
    ("film_render.density_curves_morph.gamma_factor", "The film’s development contrast. 1 is normal development; higher is like pushing, lower like pulling."),
    ("film_render.density_curves_morph.gamma_factor_fast", "Contrast of the film’s fastest, most light-sensitive layer, which records the shadows."),
    ("film_render.density_curves_morph.gamma_factor_slow", "Contrast of the film’s medium and slow layers, which record the mid-tones and highlights."),
    ("film_render.density_curves_morph.gamma_factor_red", "Contrast of the film’s red-sensitive (cyan) layer alone. Uneven contrast between layers gives shadows and highlights opposite colour casts."),
    ("film_render.density_curves_morph.gamma_factor_green", "Contrast of the film’s green-sensitive (magenta) layer alone."),
    ("film_render.density_curves_morph.gamma_factor_blue", "Contrast of the film’s blue-sensitive (yellow) layer alone."),
    ("film_render.density_curves_morph.developer_exhaustion", "Developer running out in dense, brightly exposed areas: the highlights roll off more gently, mid-grey stays put. 0 is off."),
    // Grain
    ("film_render.grain.amount", "Overall grain strength without changing crystal size. 1 is the film’s own grain, 0 turns grain off."),
    ("film_render.grain.luma_grain", "Couples the red, green and blue grain layers so they share random draws instead of speckling independently. 0 is the film’s own colour grain; higher shifts it toward neutral brightness grain without softening colour edges. Unlike Scanner › Color noise reduction, it acts inside the grain generator."),
    ("film_render.grain.clumping", "Mixes medium and coarse clusters of the same grain into the fine grain while holding overall grain strength steady. 0 is the stock’s own fine grain; higher gives a looser, clumpier texture."),
    ("film_render.grain.clump_range", "How wide the largest clumps of Clump variation reach, as a multiple of the grain blur. 4 is the default; higher looks looser and blotchier, lower stays tighter. Has no effect while Clump variation is 0."),
    ("film_render.grain.sparkle", "Shifts a share of the grain into sparse bright neutral specks while dimming the rest so overall grain strength stays steady. 0 is off."),
    ("film_render.grain.rms_granularity", "How coarse the grain is, from the film’s datasheet (RMS granularity). Fine films measure about 4, coarse ones 40."),
    ("film_render.grain.uniformity", "How evenly the crystals are spread. Higher makes the grain peak in the mid-tones and ease off in the densest areas; lower lets it keep growing into them."),
    ("film_render.grain.particle_scale_sublayers", "The crystal size of one of the emulsion’s three sub-layers, relative to the film’s own. Larger crystals make coarser, stronger grain."),
    ("film_render.grain.blur_dye_clouds_um", "How far the dye cloud around each developed crystal spreads, on the film. Visible only at high magnification."),
    ("film_render.grain.blur", "Softens the grain after it’s drawn, in pixels. Raise it for large exports, where a crystal covers several pixels; lower it for small ones."),
    ("film_render.grain.mult_usm_amount", "Restores the sharpness the grain blur takes away, without adding noise. Too much looks crunchy; 0 is off."),
    ("film_render.grain.mult_usm_sigma", "The radius of that sharpening, in pixels."),
    ("film_render.grain.micro_structure.0", "Blur of the grain’s finest structure, in µm. Only for extreme magnification."),
    ("film_render.grain.micro_structure.1", "Size of the molecular clumps within the grain, in nm. Only for extreme magnification."),
    // Halation
    ("film_render.halation.halation_amount", "The red glow around bright highlights, from light reflecting off the back of the film base. 1 is the film’s own; films with little or no anti-halation layer glow most."),
    ("film_render.halation.halation_spatial_scale", "How far the halation glow spreads. 1 is the film’s own."),
    ("film_render.halation.scatter_amount", "Light scattering sideways inside the emulsion, which softens the whole frame slightly. 1 is the film’s own and the most; lower is sharper than the film."),
    ("film_render.halation.scatter_spatial_scale", "How far that scatter spreads. 1 is the film’s own; above it the whole frame softens quickly."),
    ("film_render.halation.halation_n_bounces", "How many times light bounces between the emulsion and the back of the base. Typically 2 or 3."),
    ("film_render.halation.halation_bounce_decay", "How much of the glow each bounce keeps. Lower fades the later bounces faster."),
    // DIR Couplers
    ("film_render.dir_couplers.amount", "Development inhibitor couplers: each colour layer holds back the others as it develops, which gives colour negative film its saturation and edge sharpness. 1 is the film’s own, 0 off."),
    ("film_render.dir_couplers.diffusion_size_um", "How far the inhibitor spreads in the emulsion, in µm. Wider makes bright areas hold back development past their edges, which reads as extra clarity; 5–20 µm is the useful range."),
    ("film_render.dir_couplers.diffusion_tail_um", "The length of a faint, long-range tail on that spread, in µm, which gives large bright areas a broad, gentle falloff."),
    ("film_render.dir_couplers.diffusion_tail_weight", "The share of the inhibitor in the long tail. 0 removes the tail."),
    // Film Base
    ("film_render.base.scale", "The density of the film base and fog (the orange mask of colour negatives). 1 is the film’s own. After changing it, use Balance Print."),
    ("film_render.base.tilt", "Tilts the base’s density across the spectrum: right adds density in the reds and takes it from the blues, left the reverse."),
    ("film_render.base.cyan", "Adds or removes cyan in the film base. 1 is neutral."),
    ("film_render.base.magenta", "Adds or removes magenta in the film base. 1 is neutral."),
    ("film_render.base.yellow", "Adds or removes yellow in the film base. 1 is neutral."),
    // Enlarger
    ("enlarger.print_exposure", "The enlarger’s exposure time. 1 is a normal print; higher prints darker, lower lighter, as with a real enlarger."),
    ("enlarger.m_filter_shift", "Magenta filtration of the enlarger, in Kodak CC units from neutral. More magenta in the light makes the print greener; less makes it more magenta."),
    ("enlarger.y_filter_shift", "Yellow filtration of the enlarger, in Kodak CC units from neutral. More yellow in the light makes the print bluer; less makes it more yellow."),
    ("enlarger.print_exposure_compensation", "Prints the negative to the same mid-grey whatever its Negative exposure, as a printer would. Off, Negative exposure changes the print’s brightness, as with a fixed enlarger setting."),
    ("enlarger.preflash_exposure", "A brief, even exposure of the paper before the print: lifts the deepest shadows and lowers contrast. 0 is off."),
    ("enlarger.preflash_m_filter_shift", "Magenta filtration for the preflash alone, in Kodak CC units, to tint the lifted shadows."),
    ("enlarger.preflash_y_filter_shift", "Yellow filtration for the preflash alone, in Kodak CC units, to tint the lifted shadows."),
    // Print Curves
    ("print_render.density_curves_morph.gamma_factor", "The paper’s contrast, like a paper grade. 1 is the paper’s own."),
    ("print_render.density_curves_morph.gamma_factor_fast", "Contrast of the paper’s fastest layer, which prints the photograph’s highlights."),
    ("print_render.density_curves_morph.gamma_factor_slow", "Contrast of the paper’s medium and slow layers, which print the mid-tones and shadows."),
    ("print_render.density_curves_morph.gamma_factor_red", "Contrast of the paper’s red-sensitive (cyan) layer alone. Uneven layers give shadows and highlights opposite casts that filtration can’t fix."),
    ("print_render.density_curves_morph.gamma_factor_green", "Contrast of the paper’s green-sensitive (magenta) layer alone."),
    ("print_render.density_curves_morph.gamma_factor_blue", "Contrast of the paper’s blue-sensitive (yellow) layer alone."),
    ("print_render.density_curves_morph.developer_exhaustion", "Developer running out in the print’s dense, dark areas: the shadows roll off more gently, mid-grey stays put. 0 is off."),
    // Print Base
    ("print_render.base.scale", "The density of the paper’s base, its whitest white. 1 is the paper’s own."),
    ("print_render.base.cyan", "Scales the cyan in the paper’s base. 1 is the paper’s own."),
    ("print_render.base.magenta", "Scales the magenta in the paper’s base. 1 is the paper’s own."),
    ("print_render.base.yellow", "Scales the yellow in the paper’s base. 1 is the paper’s own."),
    // Glare
    ("print_render.glare.percent", "A faint veil of room light reflecting off the print’s surface, which lifts the deepest blacks slightly."),
    ("print_render.glare.roughness", "How unevenly the veil falls across the print, as on a textured surface."),
    ("print_render.glare.blur", "Softens the veil’s unevenness, in pixels."),
    // Scanner
    ("scanner.lens_blur", "Softness of the scanner’s lens, in pixels. 0 is off."),
    ("scanner.chroma_noise_reduction", "Takes the colour out of the grain, as a lab scanner’s software does: the grain keeps its texture, but its red, green and blue specks turn neutral. Colour edges stay put. 0 is off."),
    ("scanner.unsharp_mask.0", "The radius of the scanner’s sharpening, in pixels."),
    ("scanner.unsharp_mask.1", "The strength of the scanner’s sharpening. 0 is off, for sharpening later in another app."),
    ("scanner.white_correction", "Sets the scan’s lightest tone to White level. Off, the highlights stay where the paper puts them. Mostly for slides."),
    ("scanner.white_level", "The lightest tone with White correction on. 1 is full white."),
    ("scanner.black_correction", "Sets the scan’s darkest tone to Black level. Off, the shadows stay where the paper puts them. Mostly for slides."),
    ("scanner.black_level", "The darkest tone with Black correction on. 0 is true black; higher lifts and fades the blacks."),
    // Lab Scanner
    ("lab_scan.scanner", "Which virtual minilab scanner renders the developed film: Frontier (punchy mids, creamy highlights), Noritsu (airy open shadows, natural colour), or Neutral (clean reference)."),
    ("lab_scan.auto", "Automatic per-frame metering on the scanner: Off keeps your exposure as-is, Density balances frame brightness, Color also trims overall colour cast. A real negative starts on Color."),
    ("lab_scan.contrast", "Overall midtone slope of the scanner curve, in clicks."),
    ("lab_scan.midtone_contrast", "Variable-gamma midtone punch pinned at middle grey: adds snap to midtones without crushing blacks or blowing highlights."),
    ("lab_scan.hypertone", "Local dynamic-range compression: softly pulls blocked shadows and hot highlights back toward mid-grey without haloing."),
    ("lab_scan.highlights", "Highlight shoulder hardness: softer rolls highlights off into creamy pastels; harder stays crisp longer."),
    ("lab_scan.shadows", "Shadow toe hardness: softer opens shadow detail; harder drops into firmer blacks."),
    ("lab_scan.tuning.gamma", "Override the scanner’s base midtone slope."),
    ("lab_scan.tuning.shoulder", "Override the scanner’s highlight shoulder exponent."),
    ("lab_scan.tuning.toe", "Override the scanner’s shadow toe exponent."),
    ("lab_scan.tuning.saturation", "Subtractive dye saturation: above 1 deepens colour density like richer film dyes; below 1 desaturates at constant brightness."),
    ("lab_scan.tuning.sat_damping", "Vibrance damping: tapers saturation boost on already-vivid colours while keeping muted colours rich. Applies when Saturation is above 1."),
    ("lab_scan.tuning.skin_protect", "Protects natural skin tones from over-saturating when Saturation is above 1."),
    ("lab_scan.tuning.blue_protect", "Protects blues and violets from over-saturating and clipping out of gamut when Saturation is above 1."),
    ("lab_scan.tuning.shadow_desat", "Gently drains colour cast toward neutral in the deepest shadows."),
    ("lab_scan.tuning.highlight_desat", "Gently drains colour cast toward neutral right below white."),
    ("lab_scan.tuning.white", "Upper linear brightness ceiling of the scanner curve."),
    ("lab_scan.tuning.black", "Lower linear black floor of the scanner curve."),
    // Real Negative Cast Removal
    ("film_render.convert.cast_removal", "Strength of automatic 3-band crossover correction on real negative scans: aligns shadow and highlight neutrals to match midtones."),
    // Color Management
    ("io.output_gamut_compress.algorithm", "Rolls colours the output colour space can’t hold back inside it, leaving colours within it untouched. ACES RGC is the industry standard; OKLCh, OKLrab and CAM16-UCS keep hue more evenly. Off clips them."),
    ("io.input_gamut_compress.algorithm", "Pulls the photograph’s colours that lie outside what eyes can see (possible in wide-gamut RAWs) inside, before they become spectra. Off passes them as they are."),
    ("settings.use_cat16", "Adapts the photograph’s white to the light the film was characterised in, with CAT16. Off uses CAT02."),
    ("settings.rgb_to_raw_method", "How each colour is turned into the spectrum of light the film is exposed to. Hanatos 2025 covers every visible colour; Mallett 2019 only sRGB, clipping the rest; Arctic 2026 is a newer method in testing; Athanor 2027 is built from measured colour charts and skin."),
];

const GROUPS: &[(&str, &str)] = &[
    ("Lens Diffusion", "A diffusion filter on the camera lens: highlights bloom into a soft halo."),
    ("Full Spectrum", "Full-spectrum optical filter and receiver simulation (320–950 nm), for real unfiltered UV/IR captures or standard RGB photos with an estimated UV/NIR prior."),
    ("Color Filter", "A coloured glass in front of the lens for black-and-white film. It changes which colours turn light or dark grey, from the film’s own spectral sensitivity, not as a tint."),
    ("Film Curves", "Shapes how the film develops: its contrast, per layer and per colour."),
    ("Grain", "The film’s silver grain, drawn from the stock’s measured granularity."),
    ("Halation", "Light scattering inside the film and bouncing back off its base: a red glow around bright highlights."),
    ("DIR Couplers", "Chemical crosstalk between the film’s colour layers: saturation and edge sharpness."),
    ("Film Base", "The colour and density of the clear film, the orange mask of colour negatives."),
    ("Enlarger", "Prints the negative: exposure time, colour filtration and preflash."),
    ("Print Curves", "Shapes how the paper develops: its contrast, per layer and per colour."),
    ("Print Base", "The colour and density of the paper itself, its whitest white."),
    ("Glare", "Room light reflecting off the print’s surface."),
    ("Scanner", "Scans the finished print: sharpness, colour noise, and black and white points."),
    ("Color Management", "How colours enter and leave the spectral simulation."),
    ("Input Colour", "How the file’s values are read: its colour space and curve."),
    ("Output", "The colour space the preview develops in."),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{ADJUSTMENT_GROUPS, Adjustment, PREP_COLOR, PREP_DETAIL, PREP_TONE};

    /// Every inspector control and group explains itself.
    #[test]
    fn every_control_and_group_has_a_tooltip() {
        let controls = ADJUSTMENT_GROUPS.iter().flat_map(|g| g.controls.iter()).chain(PREP_TONE).chain(PREP_COLOR).chain(PREP_DETAIL);
        let mut missing: Vec<&str> = vec![];
        for control in controls {
            match control {
                Adjustment::BalancePrint { help, .. } | Adjustment::FilterLink { help } => assert!(!help.is_empty()),
                other if text(other.path()).is_none() => missing.push(other.path()),
                _ => {}
            }
        }
        for path in [
            "io.raw_white_balance.mode", "io.raw_white_balance.temperature", "io.raw_white_balance.tint", "camera.auto_exposure_method",
            "camera.exposure_compensation_ev", "camera.film_format_mm", "camera.lens_blur_um", "io.input_color_space",
            "io.input_cctf_decoding", "io.input_interpretation.linear",
        ] {
            if text(path).is_none() {
                missing.push(path);
            }
        }
        assert_eq!(missing, Vec::<&str>::new(), "Controls without a tooltip");
        for title in ADJUSTMENT_GROUPS.iter().map(|g| g.title).chain(["Input Colour", "Output"]) {
            assert!(group(title).is_some(), "{title}");
        }
        assert_eq!(text("film_render.grain.uniformity.2"), text("film_render.grain.uniformity"));
    }
}

/// File › Export Contact Sheet's card (ticket 37): its rows, by the card's
/// ids, then each of their words. The web app has no contact sheet.
pub const SHEET: &[(&str, &str)] = &[
    ("sheet-paper", "The paper the sheet is laid out for. Printed at 100 %, without fitting to the page, frames come out at their size."),
    ("sheet-size", "How large the frames are."),
    ("sheet-size-actual", "Frames at their real size, 36 × 24 mm: five to a strip, seven strips to an upright page, 35 a sheet, as an 8 × 10 contact print."),
    ("sheet-size-roll", "A roll of 36 on one sideways page, six strips of six, at about 90 % of their real size."),
    ("sheet-ground", "What’s round the strips: black, as on a contact print, or white paper, which takes less ink."),
    ("sheet-upright", "Upright photographs on their side in the frame, as they are on the film, or standing in its middle."),
    ("sheet-format", "PDF: one file, a page a sheet, with the film, the words and the marks sharp at any size. JPEG: a file a sheet, at 300 dpi."),
    ("sheet-include", "What goes on the sheet besides the photographs."),
    ("sheet-rejects", "Photographs marked rejected go on the sheet too. Left off, they aren’t developed."),
    ("sheet-flags", "The grid’s pick boxes and reject crosses, in red pencil over the frames."),
    ("sheet-stars", "Each photograph’s stars, in red pencil by its frame number."),
    ("sheet-names", "Each photograph’s file name along the bottom edge of the film, where a film has its DX code."),
];

/// A contact sheet card's row or word's tooltip.
pub fn sheet(id: &str) -> Option<&'static str> {
    SHEET.iter().find(|(key, _)| *key == id).map(|(_, text)| *text)
}
