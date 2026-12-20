// macOS and iOS bridge. No Swift runtime, external helper or image file roundtrip.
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
}

void sf_apple_raw_clear_cache(void) {
    pthread_mutex_lock(&g_filter_lock);
    @autoreleasepool {
        clear_filter_cache_locked();
    }
    pthread_mutex_unlock(&g_filter_lock);
}

int sf_apple_raw_decode(const char *path, int decoder_major, int orient, int as_shot,
                        int lens_correction, int defer_orientation, uint32_t max_long_side,
                        int own_lens_profile, SFAppleRaw *out) {
    pthread_mutex_lock(&g_filter_lock);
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

            if (have_stat && g_cached_filter != nil
                && [g_cached_path isEqualToString:key_path]
                && g_cached_size == st.st_size
                && g_cached_mtime_sec == st.st_mtimespec.tv_sec
                && g_cached_mtime_nsec == st.st_mtimespec.tv_nsec
                && (decoder_major == 0 || g_cached_major == decoder_major)
                && !(as_shot && g_cached_wb_mutated)) {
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
            if (defer_orientation && !raw.isLensCorrectionSupported) orient = 0;
            out->oriented = orient && out->orientation != 1;
            raw.orientation = orient ? (CGImagePropertyOrientation)orig_orientation : kCGImagePropertyOrientationUp;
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
            if (raw.isLuminanceNoiseReductionSupported) raw.luminanceNoiseReductionAmount = 0;
            if (raw.isColorNoiseReductionSupported) raw.colorNoiseReductionAmount = 0;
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
            out->full_width = (uint32_t)bounds.size.width;
            out->full_height = (uint32_t)bounds.size.height;
            uint32_t long_side = MAX(out->full_width, out->full_height);
            if (max_long_side > 0 && long_side > max_long_side
                && !(own_lens_profile && !raw.isLensCorrectionSupported)) {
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
            out->width = (uint32_t)bounds.size.width;
            out->height = (uint32_t)bounds.size.height;
            size_t row_bytes = (size_t)out->width * 4 * sizeof(float);
            out->pixels = calloc(out->height, row_bytes);
            if (!out->pixels) {
                rc = fail(out, 2, @"Cannot allocate Apple RAW output");
                goto done;
            }
            static CIContext *context;
            static CGColorSpaceRef linear;
            static dispatch_once_t once;
            dispatch_once(&once, ^{
                linear = CGColorSpaceCreateWithName(kCGColorSpaceExtendedLinearSRGB);
                context = [CIContext contextWithOptions:@{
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
            CIRenderTask *task = [context startTaskToRender:image fromRect:bounds
                toDestination:destination atPoint:CGPointZero error:&error];
            if (!task || ![task waitUntilCompletedAndReturnError:&error]) {
                rc = fail(out, 1, error.localizedDescription ?: @"Apple RAW rendering failed");
                goto done;
            }
            // Keep filter only after a successful read. Don't let a reduced
            // thumbnail of another file evict a cached full-size photograph.
            if (have_stat) {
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
    pthread_mutex_unlock(&g_filter_lock);
    return rc;
}

void sf_apple_raw_free(float *pixels) { free(pixels); }
