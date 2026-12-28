// macOS-only bridge. No Swift runtime, external helper or image file roundtrip.
#import <Foundation/Foundation.h>
#import <CoreImage/CoreImage.h>
#import <CoreGraphics/CoreGraphics.h>
#import <ImageIO/ImageIO.h>
#include <stdint.h>
#include <stdlib.h>
#include <stdio.h>
#include <math.h>
#include <dlfcn.h>
#include <pthread.h>
#include <sys/stat.h>

typedef struct {
    float *pixels; // RGBA float32, top row first, malloc-owned until release.
    uint32_t width, height, monochrome, lens_correction_supported;
    // The file's EXIF orientation (1-8), and whether the pixels have it applied.
    uint32_t orientation, oriented;
    // The size a whole read would have, in the pixels' own orientation; the
    // same as width and height unless the read was reduced.
    uint32_t full_width, full_height;
    // The generation decoded with (9 or 8), 0 if the file failed before one
    // was chosen. With `decoder_major` 0 and no RAW 9 for this file, `declined`
    // says why, as asking for 9 alone would have failed.
    int32_t major;
    // The `lens` given is this file's, and corrected it where it is enabled.
    uint32_t own_lens;
    // It corrects vignetting unasked, which `radial_share` scales.
    uint32_t vignettes;
    char declined[768];
    char version[32];
    char error[768];
} SFAppleRaw;

static int fail(SFAppleRaw *out, int code, NSString *message) {
    snprintf(out->error, sizeof(out->error), "%s", message.UTF8String ?: "Unknown Apple RAW error");
    return code;
}

// Some valid tiny/custom DNGs initialize a filter but expose no supported
// sensor image (1: let the portable backend handle them). Bounds are checked
// before conversion, arithmetic, or allocation.
// Cameras Apple RAW develops wrongly, which rawler develops as the camera
// does. The Panasonic DC-S1M2 comes out with red and blue below zero in the
// shadows: green shadows, the darkest third of the frame crushed (issue #15:
// RAW 8 on macOS 26.5; an M4 on macOS 26.6.2 and later shows it too, whichever
// generation it decodes with). Every generation is declined.
static BOOL apple_misdevelops(CIRAWFilter *raw) {
    NSDictionary *tiff = raw.properties[(NSString *)kCGImagePropertyTIFFDictionary];
    NSString *model = [tiff[(NSString *)kCGImagePropertyTIFFModel] description];
    model = [model stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceCharacterSet];
    return model && [@[@"DC-S1M2"] containsObject:model];
}

static int check_bounds(CGRect bounds, SFAppleRaw *out) {
    if (CGRectIsEmpty(bounds))
        return fail(out, 1, @"Apple RAW does not support this sensor image geometry");
    if (!isfinite(bounds.origin.x) || !isfinite(bounds.origin.y)
        || !isfinite(bounds.size.width) || !isfinite(bounds.size.height)
        || bounds.size.width < 1 || bounds.size.height < 1
        || bounds.size.width != floor(bounds.size.width) || bounds.size.height != floor(bounds.size.height)
        || bounds.size.width > 100000 || bounds.size.height > 100000
        || bounds.size.width * bounds.size.height > 200000000)
        return fail(out, 2, @"Invalid or excessive Apple RAW output dimensions (maximum 200 MP)");
    return 0;
}

// Core Image's identifiers for one decoder generation. Version 9's constants
// don't exist before macOS 15.4-era Core Image and carry no availability
// annotation, so a direct reference would be a strong import that stops the
// helper loading on older systems. Look them up instead: a missing symbol just
// means this macOS has no RAW 9, and the caller moves on to RAW 8.
static NSArray<CIRAWDecoderVersion> *decoder_versions(int major) {
    if (major != 9) return @[CIRAWDecoderVersion8, CIRAWDecoderVersion8DNG];
    NSMutableArray<CIRAWDecoderVersion> *found = [NSMutableArray array];
    const char *names[] = {"CIRAWDecoderVersion9", "CIRAWDecoderVersion9DNG"};
    for (size_t i = 0; i < 2; i++) {
        CIRAWDecoderVersion __unsafe_unretained *symbol =
            (CIRAWDecoderVersion __unsafe_unretained *)dlsym(RTLD_DEFAULT, names[i]);
        if (symbol && *symbol) [found addObject:*symbol];
    }
    return found;
}

// The steps of Apple's private filter chain, nil if they can't be read. They
// are built anew whenever a property changes.
static NSArray *chain_of(CIRAWFilter *raw) {
    @try {
        id implementation = [raw valueForKey:@"filterImplementation"];
        SEL selector = NSSelectorFromString(@"filters");
        if (!implementation || ![implementation respondsToSelector:selector]) return nil;
        id filters = ((id (*)(id, SEL))[implementation methodForSelector:selector])(implementation, selector);
        return [filters isKindOfClass:[NSArray class]] && [filters count] ? filters : nil;
    } @catch (NSException *exception) {
        return nil;
    }
}

// The terms of a `RAWVignetteRadial` step, whose gain is 1 + K0 r² + K1 r⁴ + …
// up to r¹⁰, r being 1 in the corners; nil if they can't be read.
enum { RADIAL_TERMS = 5 };
static NSArray<NSNumber *> *radial_terms(id filter) {
    @try {
        NSMutableArray<NSNumber *> *terms = [NSMutableArray array];
        for (int i = 0; i < RADIAL_TERMS; i++) {
            id term = [filter valueForKey:[NSString stringWithFormat:@"inputVignetteK%d", i]];
            if (![term isKindOfClass:[NSNumber class]]) return nil;
            [terms addObject:term];
        }
        return terms;
    } @catch (NSException *exception) {
        return nil;
    }
}

// Whether Apple leaves the lens's vignetting for Negs to correct. With its lens
// correction off, too, it applies what a DNG (`FixVignetteRadial`) or a Nikon Z
// camera recorded, as a `RAWVignetteRadial` step. That is the photograph's own
// data and stays; Negs's gain on top would brighten the corners twice. YES only
// when the chain says so. A lens without contacts on a Nikon Z has the step
// with nothing in it, which corrects nothing.
static BOOL leaves_vignetting(CIRAWFilter *raw) {
    NSArray *filters = chain_of(raw);
    if (!filters) return NO;
    for (id filter in filters)
        if (![filter isKindOfClass:[CIFilter class]]) return NO;
        else if ([[filter name] isEqualToString:@"RAWVignetteRadial"]) {
            NSArray<NSNumber *> *terms = radial_terms(filter);
            if (!terms) return NO;
            for (NSNumber *term in terms)
                if (term.doubleValue != 0) return NO;
        }
    return YES;
}

// Whether that step is there and corrects something.
static BOOL has_radial(CIRAWFilter *raw) {
    @try {
        for (id filter in chain_of(raw))
            if ([filter isKindOfClass:[CIFilter class]] && [[filter name] isEqualToString:@"RAWVignetteRadial"])
                for (NSNumber *term in radial_terms(filter))
                    if (term.doubleValue != 0) return YES;
    } @catch (NSException *exception) {
    }
    return NO;
}

// Leaves `share` (in stops) of the vignetting that step corrects, whose own
// terms are `recorded`, or the filter's where that is nil. A gain changes no
// geometry. Returns the step's own terms, nil if there is nothing to change.
static NSArray<NSNumber *> *share_radial(CIRAWFilter *raw, double share, NSArray<NSNumber *> *recorded) {
    if (share == 1 && !recorded) return nil;
    @try {
        for (id filter in chain_of(raw)) {
            if (![filter isKindOfClass:[CIFilter class]] || ![[filter name] isEqualToString:@"RAWVignetteRadial"]) continue;
            NSArray<NSNumber *> *own = recorded ?: radial_terms(filter);
            if (!own) return nil;
            double terms[RADIAL_TERMS];
            BOOL any = NO;
            for (int i = 0; i < RADIAL_TERMS; i++) any = (terms[i] = own[i].doubleValue) != 0 || any;
            if (!any) return nil;
            if (share != 1) {
                // The polynomial through the wanted gain at as many radii.
                double rows[RADIAL_TERMS][RADIAL_TERMS + 1];
                for (int i = 0; i < RADIAL_TERMS; i++) {
                    double r2 = (i + 1.0) / RADIAL_TERMS, gain = 1, power = 1;
                    for (int j = 0; j < RADIAL_TERMS; j++) {
                        rows[i][j] = power *= r2;
                        gain += terms[j] * power;
                    }
                    rows[i][RADIAL_TERMS] = pow(MAX(gain, 1e-4), share) - 1;
                }
                for (int i = 0; i < RADIAL_TERMS; i++)
                    for (int k = 0; k < RADIAL_TERMS; k++) {
                        if (k == i) continue;
                        double times = rows[k][i] / rows[i][i];
                        for (int j = i; j <= RADIAL_TERMS; j++) rows[k][j] -= times * rows[i][j];
                    }
                for (int i = 0; i < RADIAL_TERMS; i++) terms[i] = rows[i][RADIAL_TERMS] / rows[i][i];
            }
            for (int i = 0; i < RADIAL_TERMS; i++)
                [filter setValue:@(terms[i]) forKey:[NSString stringWithFormat:@"inputVignetteK%d", i]];
            return own;
        }
    } @catch (NSException *exception) {
        // A missing key or class on another macOS: the chain stays Apple's.
    }
    return nil;
}

// Apple also corrects a Fujifilm RAF's vignetting unasked, even one it reports
// as not lens-correctable: a `RAWVignetteTable` step whose table is 100 / the
// RAF's VignettingParams on evenly spaced radii (not the RAF's own knots, as
// darktable and Negs place them). Where Negs corrects the lens itself, this
// sets the table's gains to 1, which leaves that step's input exactly as it is.
// Without a well-formed table nothing changes. Call it after the last property
// change; YES if outputImage must be read again.
static BOOL unshade(CIRAWFilter *raw) {
    BOOL changed = NO;
    @try {
        for (id filter in chain_of(raw)) {
            if (![filter isKindOfClass:[CIFilter class]] || ![[filter name] isEqualToString:@"RAWVignetteTable"]) continue;
            NSArray<NSString *> *keys = [filter inputKeys];
            if (![keys containsObject:@"inputVignetteTableData"] || ![keys containsObject:@"inputVignetteTableDataSize"]) continue;
            id data = [filter valueForKey:@"inputVignetteTableData"];
            id size = [filter valueForKey:@"inputVignetteTableDataSize"];
            if (![data isKindOfClass:[NSData class]] || ![size isKindOfClass:[NSNumber class]]) continue;
            // `size` float gains, then unused (zero) entries.
            NSInteger count = [size integerValue];
            if (count < 1 || (NSUInteger)count > [data length] / sizeof(float)) continue;
            NSMutableData *unit = [data mutableCopy];
            float *gains = unit.mutableBytes;
            for (NSInteger i = 0; i < count; i++) gains[i] = 1.0f;
            [filter setValue:unit forKey:@"inputVignetteTableData"];
            changed = YES;
        }
    } @catch (NSException *exception) {
        // A missing key or class on another macOS: the chain stays Apple's.
    }
    return changed;
}

// Negs's own lens correction (crate::lens) as part of the render. The table
// holds, over the corrected picture's radius, what to multiply it by for the
// radius each colour was recorded at, and the vignetting's gain at a radius.
// Distances are pixels of the picture the table was made for, from its bottom
// left as Core Image counts; the picture may be a smaller copy.
typedef struct {
    const float *entries; // red, green, blue, gain
    uint32_t count, enabled;
    // Whether it goes before Apple's correction of the file, and whether it is
    // for any picture of this shape rather than of this size.
    uint32_t over_apple, any_size;
    double width, height, centre_x, centre_y, zoom, reach;
} SFLens;

static NSString *const lens_source = @"#include <CoreImage/CoreImage.h>\n"
"using namespace metal;\n"
"static float4 weights(float t) {\n"
"    float t2 = t * t, t3 = t2 * t;\n"
"    return 0.5 * float4(2.0 * t2 - t3 - t, 3.0 * t3 - 5.0 * t2 + 2.0, 4.0 * t2 - 3.0 * t3 + t, t3 - t2);\n"
"}\n"
"static float4 entry(coreimage::sampler table, float at, float last) {\n"
"    at = clamp(at, 0.0, last);\n"
"    float i = min(floor(at), last - 1.0);\n"
"    return mix(table.sample(table.transform(float2(i + 0.5, 0.5))), table.sample(table.transform(float2(i + 1.5, 0.5))), at - i);\n"
"}\n"
"static float3 cubic(coreimage::sampler image, float2 at, float2 size) {\n"
"    float2 f = clamp(at - 0.5, 0.0, size - 1.0), base = floor(f);\n"
"    float4 wx = weights(f.x - base.x), wy = weights(f.y - base.y);\n"
"    float3 sum = 0.0;\n"
"    for (int j = 0; j < 4; j++) {\n"
"        float3 row = 0.0;\n"
"        for (int i = 0; i < 4; i++) {\n"
"            float2 tap = clamp(base + float2(i - 1, j - 1), 0.0, size - 1.0) + 0.5;\n"
"            row += wx[i] * image.sample(image.transform(tap)).rgb;\n"
"        }\n"
"        sum += wy[j] * row;\n"
"    }\n"
"    return sum;\n"
"}\n"
"[[ stitchable ]] float4 negs_lens(coreimage::sampler image, coreimage::sampler table, float4 frame, float4 lens, float2 kind, coreimage::destination to) {\n"
"    float2 size = frame.xy, scale = size / frame.zw, middle = 0.5 * frame.zw, centre = lens.xy;\n"
"    float last = kind.x;\n"
"    float2 off = middle + (to.coord() / scale - middle) * lens.z - centre;\n"
"    float r = length(off);\n"
"    float4 e = entry(table, r * lens.w, last);\n"
"    float3 out;\n"
"    if (kind.y > 0.5) {\n"
"        out = cubic(image, (centre + off * e.g) * scale, size) * entry(table, r * e.g * lens.w, last).a;\n"
"    } else {\n"
"        for (int c = 0; c < 3; c++)\n"
"            out[c] = cubic(image, (centre + off * e[c]) * scale, size)[c] * entry(table, r * e[c] * lens.w, last).a;\n"
"    }\n"
"    return float4(out, 1.0);\n"
"}\n";

static CIKernel *lens_kernel(void) {
    static CIKernel *kernel;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        NSError *error = nil;
        kernel = [CIKernel kernelsWithMetalString:lens_source error:&error].firstObject;
        if (!kernel) fprintf(stderr, "WARN lens correction kernel: %s\n", error.localizedDescription.UTF8String ?: "none");
    });
    return kernel;
}

// Whether a picture of this size, unoriented, is the one `lens` is for.
static BOOL lens_fits(const SFLens *lens, CGSize size) {
    if (!lens->any_size) return size.width == lens->width && size.height == lens->height;
    return fabs(size.width / size.height / (lens->width / lens->height) - 1) < 0.02;
}

// `image`, unoriented and at the origin, corrected, for its colour fringes and
// vignetting where that is asked for. nil if it can't be.
static CIImage *correct_lens(CIImage *image, const SFLens *lens, BOOL fringes, BOOL vignetting) {
    CGSize size = image.extent.size;
    NSMutableData *entries = [NSMutableData dataWithBytes:lens->entries length:lens->count * 4 * sizeof(float)];
    if (!vignetting)
        for (uint32_t i = 0; i < lens->count; i++) ((float *)entries.mutableBytes)[i * 4 + 3] = 1;
    CIImage *table = [CIImage imageWithBitmapData:entries bytesPerRow:entries.length
        size:CGSizeMake(lens->count, 1) format:kCIFormatRGBAf colorSpace:nil];
    const float *values = entries.bytes;
    // One warp for the three colours where theirs are the same.
    BOOL shared = YES;
    for (uint32_t i = 0; i < lens->count && shared; i++)
        shared = values[i * 4] == values[i * 4 + 1] && values[i * 4 + 2] == values[i * 4 + 1];
    shared = shared || !fringes;
    double last = lens->count - 1, per_pixel = last / lens->reach;
    double w = lens->width, h = lens->height, sx = size.width / w, sy = size.height / h;
    double cx = lens->centre_x, cy = h - lens->centre_y, zoom = 1 / lens->zoom;
    uint32_t count = lens->count;
    // What a piece is made from: a correction moves neighbours together, so its
    // border's reach encloses its inside's.
    CGRect (^reach)(int, CGRect) = ^CGRect(int index, CGRect piece) {
        if (index == 1) return CGRectMake(0, 0, count, 1);
        const float *table_values = entries.bytes;
        double lo[2] = {INFINITY, INFINITY}, hi[2] = {-INFINITY, -INFINITY};
        for (int side = 0; side < 4; side++) for (int step = 0; step <= 32; step++) {
            double t = step / 32.0;
            double x = CGRectGetMinX(piece) + piece.size.width * (side == 0 ? 0 : side == 1 ? 1 : t);
            double y = CGRectGetMinY(piece) + piece.size.height * (side == 2 ? 0 : side == 3 ? 1 : t);
            double dx = w / 2 + (x / sx - w / 2) * zoom - cx, dy = h / 2 + (y / sy - h / 2) * zoom - cy;
            uint32_t at = (uint32_t)fmin(fmax(hypot(dx, dy) * per_pixel, 0), last);
            for (int c = 0; c < 3; c++) {
                double px = (cx + dx * table_values[at * 4 + c]) * sx, py = (cy + dy * table_values[at * 4 + c]) * sy;
                lo[0] = fmin(lo[0], px); hi[0] = fmax(hi[0], px);
                lo[1] = fmin(lo[1], py); hi[1] = fmax(hi[1], py);
            }
        }
        // The bicubic's taps, and room between the steps. The edge repeats, so
        // a piece that reaches past it needs the pixels just inside.
        double x0 = fmin(fmax(floor(lo[0]) - 8, 0), size.width - 1), y0 = fmin(fmax(floor(lo[1]) - 8, 0), size.height - 1);
        double x1 = fmax(fmin(ceil(hi[0]) + 8, size.width), x0 + 1), y1 = fmax(fmin(ceil(hi[1]) + 8, size.height), y0 + 1);
        return CGRectMake(x0, y0, x1 - x0, y1 - y0);
    };
    return [lens_kernel() applyWithExtent:image.extent roiCallback:reach arguments:@[image, table,
        [CIVector vectorWithX:size.width Y:size.height Z:w W:h],
        [CIVector vectorWithX:cx Y:cy Z:zoom W:per_pixel],
        [CIVector vectorWithX:last Y:shared ? 1 : 0]]];
}

// 0 success, 1 incompatible decoder, 2 fatal I/O/resource failure. The caller always frees
// pixels, including on exceptions. No exception crosses the C ABI.
// `defer_orientation` leaves a file Apple cannot lens-correct unoriented, so the
// caller can correct it in sensor coordinates first and orient it afterwards.
// `decoder_major` (9 or 8) selects that Core Image decoder generation; 0 takes 9
// if this file's filter offers it, else 8, from the one filter (no second open
// of the file just to find 9 missing).
// `max_long_side`, when not 0, has Apple develop no larger than that on the long
// side, through the same processing, which is far quicker for a small copy. A file
// Apple can't lens-correct while Negs has a profile for it (`own_lens_profile`) is
// read whole, since Negs corrects it in sensor pixels.
// `lens`, when not null, replaces Apple's correction and the caller's.
// `first_view`, with `decoder_major` 8, is a photograph's first view while its RAW 9
// develop is on its way (ticket 61): RAW 8 with its noise reduction all the way up,
// which RAW 9 does by itself even at 0, so the view has the noise of what replaces it.
// A file without RAW 9 gains nothing and is declined (1) before it's developed. It
// leaves the cache alone, so it doesn't wait for a develop that runs beside it.
// Single-entry cache of the most recently decoded CIRAWFilter, keyed by
// path, file size, and mtime. Inspired by Qlick Lab (GPL-3.0).
// A filter whose neutralChromaticity was mutated is never reused for As Shot
// (Core Image does not return bit-identically to As Shot after WB mutation).
// Reduced/thumbnail reads of other files do not evict a cached full-size filter.
static pthread_mutex_t g_filter_lock = PTHREAD_MUTEX_INITIALIZER;
static CIRAWFilter *g_cached_filter = nil;
static NSString *g_cached_path = nil;
static off_t g_cached_size = 0;
static time_t g_cached_mtime_sec = 0;
static long g_cached_mtime_nsec = 0;
static uint32_t g_cached_orig_orientation = 1;
static int g_cached_major = 0;
static BOOL g_cached_wb_mutated = NO;
static BOOL g_cached_is_full = NO;
// Its vignetting tables were taken out (`unshade`), which only a read with
// Negs's own lens correction may see.
static BOOL g_cached_unshaded = NO;
// What its `RAWVignetteRadial` step had before `share_radial` changed it; nil
// if nothing did.
static NSArray<NSNumber *> *g_cached_radial = nil;

static void clear_filter_cache_locked(void) {
    g_cached_filter = nil;
    g_cached_path = nil;
    g_cached_size = 0;
    g_cached_mtime_sec = 0;
    g_cached_mtime_nsec = 0;
    g_cached_orig_orientation = 1;
    g_cached_major = 0;
    g_cached_wb_mutated = NO;
    g_cached_is_full = NO;
    g_cached_unshaded = NO;
    g_cached_radial = nil;
}

// While a decode runs there's nothing to clear: it replaces the filter as it ends.
void sf_apple_raw_clear_cache(void) {
    if (pthread_mutex_trylock(&g_filter_lock) != 0) return;
    @autoreleasepool {
        clear_filter_cache_locked();
    }
    pthread_mutex_unlock(&g_filter_lock);
}

int sf_apple_raw_decode(const char *path, int decoder_major, int orient, int as_shot,
                        int lens_correction, int defer_orientation, uint32_t max_long_side,
                        int own_lens_profile, const SFLens *lens, int first_view,
                        double radial_share, SFAppleRaw *out) {
    const int orient_asked = orient;
    if (!first_view) pthread_mutex_lock(&g_filter_lock);
    int rc = 2;
    BOOL reused = NO;
    @autoreleasepool {
        @try {
            NSURL *url = CFBridgingRelease(CFURLCreateFromFileSystemRepresentation(
                kCFAllocatorDefault, (const UInt8 *)path, strlen(path), false));
            if (!url || ![[NSFileManager defaultManager] isReadableFileAtPath:url.path]) {
                rc = fail(out, 2, @"Cannot read RAW file");
                goto done;
            }
            struct stat st;
            BOOL have_stat = (stat(path, &st) == 0);
            NSString *key_path = url.path;

            CIRAWFilter *raw = nil;
            uint32_t orig_orientation = 1;
            BOOL wb_mutated = NO;

            if (first_view && decoder_versions(9).count == 0) {
                rc = fail(out, 1, @"This macOS has no Apple RAW 9");
                goto done;
            }
            if (!first_view && have_stat && g_cached_filter != nil
                && [g_cached_path isEqualToString:key_path]
                && g_cached_size == st.st_size
                && g_cached_mtime_sec == st.st_mtimespec.tv_sec
                && g_cached_mtime_nsec == st.st_mtimespec.tv_nsec
                && (decoder_major == 0 || g_cached_major == decoder_major)
                && !(as_shot && g_cached_wb_mutated)
                && !(g_cached_unshaded && !lens)) {
                raw = g_cached_filter;
                orig_orientation = g_cached_orig_orientation;
                wb_mutated = g_cached_wb_mutated;
                reused = YES;
            } else {
                raw = [CIRAWFilter filterWithImageURL:url];
                if (!raw) {
                    rc = fail(out, 1, @"Apple RAW does not support this file on this macOS version");
                    goto done;
                }
                orig_orientation = (uint32_t)raw.orientation;
                if (orig_orientation < 1 || orig_orientation > 8) orig_orientation = 1;
            }

            if (first_view) {
                BOOL has_nine = NO;
                for (CIRAWDecoderVersion candidate in decoder_versions(9))
                    has_nine = has_nine || [raw.supportedDecoderVersions containsObject:candidate];
                if (!has_nine) {
                    rc = fail(out, 1, @"Apple RAW 9 is not supported for this file");
                    goto done;
                }
            }

            // Query this file, not an extension/camera allowlist. DNG uses its
            // own version identifiers, selected from the filter's actual list.
            int major = decoder_major ? decoder_major : 9;
            CIRAWDecoderVersion selected = nil;
            for (CIRAWDecoderVersion candidate in decoder_versions(major)) {
                if ([raw.supportedDecoderVersions containsObject:candidate]) {
                    selected = candidate;
                    break;
                }
            }
            if (!selected && decoder_major == 0) {
                snprintf(out->declined, sizeof(out->declined), "%s", [NSString stringWithFormat:
                    @"Apple RAW %d is not supported for this file (available: %@)",
                    major, [raw.supportedDecoderVersions componentsJoinedByString:@", "]].UTF8String ?: "Unknown Apple RAW error");
                major = 8;
                for (CIRAWDecoderVersion candidate in decoder_versions(major)) {
                    if ([raw.supportedDecoderVersions containsObject:candidate]) {
                        selected = candidate;
                        break;
                    }
                }
            }
            out->major = major;
            if (!selected) {
                rc = fail(out, 1, [NSString stringWithFormat:
                    @"Apple RAW %d is not supported for this file (available: %@)",
                    major, [raw.supportedDecoderVersions componentsJoinedByString:@", "]]);
                goto done;
            }
            if (apple_misdevelops(raw)) {
                rc = fail(out, 1, [NSString stringWithFormat:
                    @"Apple RAW %d develops this camera's shadows wrongly", major]);
                goto done;
            }
            raw.decoderVersion = selected;
            if (![raw.decoderVersion isEqualToString:selected]) {
                rc = fail(out, 1, @"Apple RAW did not accept the requested decoder version");
                goto done;
            }
            raw.draftModeEnabled = NO;
            raw.scaleFactor = 1;
            out->orientation = orig_orientation;
            if (lens && raw.isLensCorrectionSupported && !lens->over_apple) lens = NULL;
            if (lens && !lens_kernel()) lens = NULL;
            // Nothing may ask the filter for its image or size before all of
            // it is set: RAW 9 then runs its model again, for seconds, the
            // next time this file is read.
            const int apple_lens = lens_correction, apple_defers = defer_orientation;
        settle:
            if (lens) lens_correction = defer_orientation = 0;
            orient = orient_asked;
            if (defer_orientation && !raw.isLensCorrectionSupported) orient = 0;
            out->oriented = orient && out->orientation != 1;
            raw.orientation = orient && !lens ? (CGImagePropertyOrientation)orig_orientation : kCGImagePropertyOrientationUp;
            // Explicit scene-linear development: no automatic photographic look.
            raw.exposure = 0;
            raw.baselineExposure = 0;
            raw.shadowBias = 0;
            raw.boostAmount = 0;
            raw.boostShadowAmount = 0;
            raw.gamutMappingEnabled = NO;
            raw.extendedDynamicRangeAmount = 0;
            if (raw.isLocalToneMapSupported) raw.localToneMapAmount = 0;
            // The vendor's distortion and vignetting corrections, applied
            // together and scaled to fill the same extent. Off also leaves a
            // DNG's own warp/vignette opcodes unapplied.
            out->lens_correction_supported = raw.isLensCorrectionSupported;
            if (raw.isLensCorrectionSupported) raw.lensCorrectionEnabled = lens_correction ? YES : NO;
            if (raw.isLuminanceNoiseReductionSupported) raw.luminanceNoiseReductionAmount = first_view ? 1 : 0;
            if (raw.isColorNoiseReductionSupported) raw.colorNoiseReductionAmount = first_view ? 1 : 0;
            if (raw.isSharpnessSupported) raw.sharpnessAmount = 0;
            if (raw.isContrastSupported) raw.contrastAmount = 0;
            if (raw.isDetailSupported) raw.detailAmount = 0;
            if (raw.isMoireReductionSupported) raw.moireReductionAmount = 0;
            // Selector checks avoid a dependency on a new OS availability
            // runtime when the Rust caller was built with an older toolchain.
            if ([raw respondsToSelector:NSSelectorFromString(@"isHighlightRecoverySupported")]
                && [[raw valueForKey:@"highlightRecoverySupported"] boolValue])
                [raw setValue:@YES forKey:@"highlightRecoveryEnabled"];
            NSDictionary *properties = raw.properties;
            NSDictionary *tiff = properties[(__bridge NSString *)kCGImagePropertyTIFFDictionary];
            int photometric = [tiff[(__bridge NSString *)kCGImagePropertyTIFFPhotometricInterpretation] intValue];
            BOOL is_dng = properties[(__bridge NSString *)kCGImagePropertyDNGDictionary] != nil;
            // BlackIsZero marks a monochrome DNG. Olympus/OM ORFs tag their
            // colour CFA image the same way, so trust it only in a DNG.
            out->monochrome = [properties[(__bridge NSString *)kCGImagePropertyColorModel]
                                isEqual:(__bridge NSString *)kCGImagePropertyColorModelGray]
                || (is_dng && photometric == 1);
            // Other modes develop at D65, then use the same CAT02/ACES tint
            // operation as rawler. Apple's unrelated -150..150 tint is unused.
            if (!as_shot && !out->monochrome) {
                raw.neutralChromaticity = CGPointMake(0.3127, 0.3290);
                wb_mutated = YES;
            }
            snprintf(out->version, sizeof(out->version), "%s", raw.decoderVersion.UTF8String);
            CIImage *image = raw.outputImage;
            if (!image) {
                rc = fail(out, 1, @"Apple RAW produced no image for this file");
                goto done;
            }
            CGRect bounds = image.extent;
            int status = check_bounds(bounds, out);
            if (status) {
                rc = status;
                goto done;
            }
            if (lens && !lens_fits(lens, bounds.size)) {
                // Not the picture the correction is for: Apple's own, then.
                lens = NULL;
                lens_correction = apple_lens;
                defer_orientation = apple_defers;
                goto settle;
            }
            out->full_width = (uint32_t)bounds.size.width;
            out->full_height = (uint32_t)bounds.size.height;
            uint32_t long_side = MAX(out->full_width, out->full_height);
            BOOL scaled_here = NO;
            if (max_long_side > 0 && long_side > max_long_side
                && !(own_lens_profile && !lens && !raw.isLensCorrectionSupported)) {
                double scale = (double)max_long_side / long_side;
                // Apple RAW 9's DNG path (9.dng, macOS 27.2.1) assumes
                // RAWDemosaicProcessorV9 halved the image whenever
                // scaleFactor <= 0.5. Non-CFA DNGs (LinearRaw 34892,
                // Monochrome 1) bypass demosaic and output full-resolution
                // RGB directly, so 9.dng inserts `crop [0 0 W/2 H/2]` +
                // `affine 2*scale` and returns a 2x-zoomed bottom-left quarter.
                // Scale the full-resolution outputImage in Core Image instead.
                if (major == 9 && is_dng && photometric != 32803 && scale <= 0.5) {
                    if (bounds.origin.x != 0 || bounds.origin.y != 0) {
                        image = [image imageByApplyingTransform:
                            CGAffineTransformMakeTranslation(-bounds.origin.x, -bounds.origin.y)];
                    }
                    double tw = (out->full_width == long_side)
                        ? (double)max_long_side : ceil(bounds.size.width * scale);
                    double th = (out->full_height == long_side)
                        ? (double)max_long_side : ceil(bounds.size.height * scale);
                    CGRect target = CGRectMake(0, 0, tw, th);
                    image = [[image imageByClampingToExtent]
                        imageByApplyingFilter:@"CILanczosScaleTransform"
                          withInputParameters:@{kCIInputScaleKey: @(scale),
                                                kCIInputAspectRatioKey: @1.0}];
                    image = [image imageByCroppingToRect:target];
                    scaled_here = YES;
                } else {
                    raw.scaleFactor = scale;
                    image = raw.outputImage;
                }
                if (!image) {
                    rc = fail(out, 1, @"Apple RAW produced no reduced image for this file");
                    goto done;
                }
                // A scaled extent can fall between pixels.
                bounds = CGRectIntegral(image.extent);
                if ((status = check_bounds(bounds, out))) {
                    rc = status;
                    goto done;
                }
            }
            // After the last property change, and before the image is read for
            // good.
            out->vignettes = (reused && g_cached_radial) || has_radial(raw);
            NSArray<NSNumber *> *radial = share_radial(raw, radial_share, reused ? g_cached_radial : nil);
            if (radial && !scaled_here) {
                image = raw.outputImage;
                if (!image || !CGRectEqualToRect(CGRectIntegral(image.extent), CGRectIntegral(bounds))) {
                    rc = fail(out, 1, @"Apple RAW changed the image when its vignetting correction was changed");
                    goto done;
                }
            }
            BOOL unshaded = NO;
            if (lens) {
                // After the last property change, and before the image is read
                // for good. A gain changes no geometry.
                unshaded = unshade(raw);
                if (unshaded && !scaled_here) {
                    image = raw.outputImage;
                    if (!image || !CGRectEqualToRect(CGRectIntegral(image.extent), bounds)) {
                        rc = fail(out, 1, @"Apple RAW changed the image when its vignetting correction was removed");
                        goto done;
                    }
                }
                image = [[image imageByClampingToExtent] imageByCroppingToRect:bounds];
                if (bounds.origin.x != 0 || bounds.origin.y != 0)
                    image = [image imageByApplyingTransform:
                        CGAffineTransformMakeTranslation(-bounds.origin.x, -bounds.origin.y)];
                // Core Image may correct a large picture in pieces, which
                // must not each develop it again.
                if (lens->enabled) image = correct_lens([image imageByInsertingIntermediate:YES], lens,
                    // RAW 9 undoes lateral colour fringing itself, lens
                    // correction on or off; doing it again brings it back the
                    // other way round (2-3 px in a Sony's corners).
                    major != 9 && !out->monochrome, leaves_vignetting(raw));
                if (image && out->oriented) image = [image imageByApplyingCGOrientation:(CGImagePropertyOrientation)out->orientation];
                if (!image) {
                    rc = fail(out, 1, @"The lens correction could not be applied to Apple RAW's image");
                    goto done;
                }
                bounds = image.extent;
                if (out->oriented && out->orientation >= 5) {
                    uint32_t width = out->full_width;
                    out->full_width = out->full_height;
                    out->full_height = width;
                }
                out->own_lens = 1;
            }
            out->width = (uint32_t)bounds.size.width;
            out->height = (uint32_t)bounds.size.height;
            size_t row_bytes = (size_t)out->width * 4 * sizeof(float);
            out->pixels = calloc(out->height, row_bytes);
            if (!out->pixels) {
                rc = fail(out, 2, @"Cannot allocate Apple RAW output");
                goto done;
            }
            // A context renders one image at a time: a first view has its own, or
            // it would wait for the RAW 9 develop beside it (0.4 s against 2.2).
            static CIContext *contexts[2];
            static CGColorSpaceRef linear;
            static dispatch_once_t once;
            dispatch_once(&once, ^{
                linear = CGColorSpaceCreateWithName(kCGColorSpaceExtendedLinearSRGB);
                for (int i = 0; i < 2; i++)
                    contexts[i] = [CIContext contextWithOptions:@{
                        kCIContextWorkingColorSpace: (__bridge id)linear,
                        kCIContextWorkingFormat: @(kCIFormatRGBAf),
                        kCIContextCacheIntermediates: @NO
                    }];
            });
            CIRenderDestination *destination = [[CIRenderDestination alloc]
                initWithBitmapData:out->pixels width:out->width height:out->height
                bytesPerRow:row_bytes format:kCIFormatRGBAf];
            destination.colorSpace = linear;
            destination.alphaMode = CIRenderDestinationAlphaNone;
            destination.flipped = YES;
            destination.clamped = NO;
            destination.dithered = NO;
            NSError *error = nil;
            CIRenderTask *task = [contexts[first_view ? 1 : 0] startTaskToRender:image fromRect:bounds
                toDestination:destination atPoint:CGPointZero error:&error];
            if (!task || ![task waitUntilCompletedAndReturnError:&error]) {
                rc = fail(out, 1, error.localizedDescription ?: @"Apple RAW rendering failed");
                goto done;
            }
            // Keep filter only after a successful read. Don't let a reduced
            // thumbnail of another file evict a cached full-size photograph.
            if (have_stat && !first_view) {
                BOOL is_full = (max_long_side == 0);
                BOOL same_file = g_cached_path != nil && [g_cached_path isEqualToString:key_path];
                if (is_full || same_file || g_cached_filter == nil || !g_cached_is_full) {
                    g_cached_filter = raw;
                    g_cached_path = [key_path copy];
                    g_cached_size = st.st_size;
                    g_cached_mtime_sec = st.st_mtimespec.tv_sec;
                    g_cached_mtime_nsec = st.st_mtimespec.tv_nsec;
                    g_cached_orig_orientation = orig_orientation;
                    g_cached_major = major;
                    g_cached_wb_mutated = wb_mutated;
                    g_cached_unshaded = unshaded;
                    g_cached_radial = radial;
                    g_cached_is_full = g_cached_is_full && same_file ? YES : is_full;
                }
            }
            rc = 0;
        } @catch (NSException *exception) {
            rc = fail(out, 1, exception.reason ?: @"Apple RAW raised an exception");
        }
    done:
        if (reused && rc != 0) clear_filter_cache_locked();
    }
    if (!first_view) pthread_mutex_unlock(&g_filter_lock);
    return rc;
}

void sf_apple_raw_free(float *pixels) { free(pixels); }
