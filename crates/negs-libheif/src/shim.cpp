// C ABI shim over libheif (with built-in libde265 decoder and x265 8/10-bit
// encoder) shared by Rust (crates/negs-libheif) and WebAssembly (web/build-heif.sh).

#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <string>
#include <vector>

#include <libheif/heif.h>

extern "C" {

struct NegsHeifProbe {
    uint32_t width;
    uint32_t height;
    uint8_t bit_depth;
    uint8_t has_alpha;
    uint8_t has_thumbnail;
    uint8_t _pad;
};

struct NegsHeifDecoded {
    uint8_t* pixels;      // RGB8 or interleaved RRGGBB_LE (u16 in low `bit_depth` bits)
    size_t pixels_len;    // byte length of `pixels`
    uint32_t width;
    uint32_t height;
    uint32_t full_width;
    uint32_t full_height;
    uint8_t bit_depth;    // 8, 10, 12, ...
    uint8_t is_u16;       // 1 if `pixels` contains little-endian u16 samples
    uint8_t has_alpha;
    uint8_t has_nclx;
    uint8_t nclx[4];      // [primaries, transfer, matrix, full_range]
    uint8_t* icc;
    size_t icc_len;
    uint8_t* exif;        // raw TIFF block starting at II*\0 or MM\0*
    size_t exif_len;
    uint8_t* xmp;
    size_t xmp_len;
    char* error;
};

struct NegsHeifEncoded {
    uint8_t* data;
    size_t data_len;
    char* error;
};

struct NegsHeifEncodeParams {
    const uint8_t* pixels;
    size_t pixels_len;
    uint32_t width;
    uint32_t height;
    uint8_t bit_depth;    // 8 or 10
    uint8_t quality;      // 1..=100
    uint8_t lossless;     // 0 or 1
    uint8_t has_nclx;
    uint8_t nclx[4];      // [primaries, transfer, matrix, full_range]
    const uint8_t* icc;
    size_t icc_len;
    const uint8_t* exif;  // raw TIFF block starting at II*\0 or MM\0*
    size_t exif_len;
    const uint8_t* xmp;
    size_t xmp_len;
};

static char* dup_str(const char* s) {
    if (!s) return nullptr;
    size_t n = std::strlen(s);
    char* out = static_cast<char*>(std::malloc(n + 1));
    if (out) std::memcpy(out, s, n + 1);
    return out;
}

static uint8_t* dup_bytes(const uint8_t* src, size_t len) {
    if (!src || len == 0) return nullptr;
    uint8_t* out = static_cast<uint8_t*>(std::malloc(len));
    if (out) std::memcpy(out, src, len);
    return out;
}

static void strip_exif_header(std::vector<uint8_t>& raw, uint8_t** out, size_t* out_len) {
    *out = nullptr;
    *out_len = 0;
    if (raw.size() < 8) return;
    uint32_t offset = (static_cast<uint32_t>(raw[0]) << 24)
                    | (static_cast<uint32_t>(raw[1]) << 16)
                    | (static_cast<uint32_t>(raw[2]) << 8)
                    |  static_cast<uint32_t>(raw[3]);
    size_t start = 4 + static_cast<size_t>(offset);
    if (start + 4 > raw.size()) return;
    size_t len = raw.size() - start;
    // Sanity check for TIFF byte order magic.
    const uint8_t* tiff = raw.data() + start;
    bool valid_le = (tiff[0] == 'I' && tiff[1] == 'I' && tiff[2] == 0x2A && tiff[3] == 0x00);
    bool valid_be = (tiff[0] == 'M' && tiff[1] == 'M' && tiff[2] == 0x00 && tiff[3] == 0x2A);
    if (!valid_le && !valid_be) return;
    *out = dup_bytes(tiff, len);
    if (*out) *out_len = len;
}

static void read_handle_metadata(const heif_image_handle* handle,
                                 uint8_t** out_exif, size_t* out_exif_len,
                                 uint8_t** out_xmp, size_t* out_xmp_len) {
    if (out_exif) { *out_exif = nullptr; *out_exif_len = 0; }
    if (out_xmp) { *out_xmp = nullptr; *out_xmp_len = 0; }

    int count = heif_image_handle_get_number_of_metadata_blocks(handle, nullptr);
    if (count <= 0) return;
    std::vector<heif_item_id> ids(static_cast<size_t>(count));
    int n = heif_image_handle_get_list_of_metadata_block_IDs(handle, nullptr, ids.data(), count);
    for (int i = 0; i < n; ++i) {
        const char* type = heif_image_handle_get_metadata_type(handle, ids[i]);
        if (!type) continue;
        if (out_exif && *out_exif == nullptr && std::strcmp(type, "Exif") == 0) {
            size_t sz = heif_image_handle_get_metadata_size(handle, ids[i]);
            if (sz >= 8 && sz <= (64u << 20)) {
                std::vector<uint8_t> buf(sz);
                heif_error err = heif_image_handle_get_metadata(handle, ids[i], buf.data());
                if (err.code == heif_error_Ok) {
                    strip_exif_header(buf, out_exif, out_exif_len);
                }
            }
        } else if (out_xmp && *out_xmp == nullptr && std::strcmp(type, "mime") == 0) {
            const char* ctype = heif_image_handle_get_metadata_content_type(handle, ids[i]);
            if (ctype && std::strcmp(ctype, "application/rdf+xml") == 0) {
                size_t sz = heif_image_handle_get_metadata_size(handle, ids[i]);
                if (sz > 0 && sz <= (16u << 20)) {
                    std::vector<uint8_t> buf(sz);
                    heif_error err = heif_image_handle_get_metadata(handle, ids[i], buf.data());
                    if (err.code == heif_error_Ok) {
                        *out_xmp = dup_bytes(buf.data(), buf.size());
                        if (*out_xmp) *out_xmp_len = buf.size();
                    }
                }
            }
        }
    }
}

static void read_color_profiles(const heif_image_handle* handle,
                                const heif_image* img,
                                uint8_t** out_icc, size_t* out_icc_len,
                                uint8_t* out_has_nclx, uint8_t out_nclx[4]) {
    *out_icc = nullptr;
    *out_icc_len = 0;
    *out_has_nclx = 0;
    std::memset(out_nclx, 0, 4);

    // ICC profile: try handle first, then decoded image.
    size_t icc_sz = heif_image_handle_get_raw_color_profile_size(handle);
    if (icc_sz > 0 && icc_sz <= (16u << 20)) {
        uint8_t* buf = static_cast<uint8_t*>(std::malloc(icc_sz));
        if (buf) {
            heif_error err = heif_image_handle_get_raw_color_profile(handle, buf);
            if (err.code == heif_error_Ok) {
                *out_icc = buf;
                *out_icc_len = icc_sz;
            } else {
                std::free(buf);
            }
        }
    } else if (img) {
        icc_sz = heif_image_get_raw_color_profile_size(img);
        if (icc_sz > 0 && icc_sz <= (16u << 20)) {
            uint8_t* buf = static_cast<uint8_t*>(std::malloc(icc_sz));
            if (buf) {
                heif_error err = heif_image_get_raw_color_profile(img, buf);
                if (err.code == heif_error_Ok) {
                    *out_icc = buf;
                    *out_icc_len = icc_sz;
                } else {
                    std::free(buf);
                }
            }
        }
    }

    // NCLX profile: try handle first, then decoded image (bitstream VUI).
    heif_color_profile_nclx* nclx = nullptr;
    heif_error err = heif_image_handle_get_nclx_color_profile(handle, &nclx);
    if (err.code != heif_error_Ok && img) {
        err = heif_image_get_nclx_color_profile(img, &nclx);
    }
    if (err.code == heif_error_Ok && nclx) {
        out_nclx[0] = static_cast<uint8_t>(nclx->color_primaries & 0xFF);
        out_nclx[1] = static_cast<uint8_t>(nclx->transfer_characteristics & 0xFF);
        out_nclx[2] = static_cast<uint8_t>(nclx->matrix_coefficients & 0xFF);
        out_nclx[3] = nclx->full_range_flag ? 1 : 0;
        *out_has_nclx = 1;
        heif_nclx_color_profile_free(nclx);
    }
}

void negs_heif_init() {
    heif_init(nullptr);
}

int negs_heif_probe(const uint8_t* data, size_t len, NegsHeifProbe* out, char** out_err) {
    if (out_err) *out_err = nullptr;
    if (!data || len == 0 || !out) {
        if (out_err) *out_err = dup_str("empty HEIF input");
        return -1;
    }
    std::memset(out, 0, sizeof(*out));
    heif_context* ctx = heif_context_alloc();
    if (!ctx) {
        if (out_err) *out_err = dup_str("failed to allocate libheif context");
        return -1;
    }
    heif_error err = heif_context_read_from_memory_without_copy(ctx, data, len, nullptr);
    if (err.code != heif_error_Ok) {
        if (out_err) *out_err = dup_str(err.message);
        heif_context_free(ctx);
        return -1;
    }
    heif_image_handle* handle = nullptr;
    err = heif_context_get_primary_image_handle(ctx, &handle);
    if (err.code != heif_error_Ok) {
        if (out_err) *out_err = dup_str(err.message);
        heif_context_free(ctx);
        return -1;
    }
    int w = heif_image_handle_get_width(handle);
    int h = heif_image_handle_get_height(handle);
    int bpp = heif_image_handle_get_luma_bits_per_pixel(handle);
    out->width = w > 0 ? static_cast<uint32_t>(w) : 0;
    out->height = h > 0 ? static_cast<uint32_t>(h) : 0;
    out->bit_depth = bpp > 0 ? static_cast<uint8_t>(bpp) : 8;
    out->has_alpha = heif_image_handle_has_alpha_channel(handle) ? 1 : 0;
    out->has_thumbnail = heif_image_handle_get_number_of_thumbnails(handle) > 0 ? 1 : 0;
    heif_image_handle_release(handle);
    heif_context_free(ctx);
    return 0;
}

int negs_heif_read_exif(const uint8_t* data, size_t len, uint8_t** out_exif, size_t* out_len) {
    if (out_exif) *out_exif = nullptr;
    if (out_len) *out_len = 0;
    if (!data || len == 0 || !out_exif || !out_len) return -1;
    heif_context* ctx = heif_context_alloc();
    if (!ctx) return -1;
    heif_error err = heif_context_read_from_memory_without_copy(ctx, data, len, nullptr);
    if (err.code != heif_error_Ok) {
        heif_context_free(ctx);
        return -1;
    }
    heif_image_handle* handle = nullptr;
    err = heif_context_get_primary_image_handle(ctx, &handle);
    if (err.code != heif_error_Ok) {
        heif_context_free(ctx);
        return -1;
    }
    read_handle_metadata(handle, out_exif, out_len, nullptr, nullptr);
    heif_image_handle_release(handle);
    heif_context_free(ctx);
    return *out_exif ? 0 : 1;
}

NegsHeifDecoded negs_heif_decode(const uint8_t* data, size_t len, uint32_t thumb_min_long_side) {
    NegsHeifDecoded out;
    std::memset(&out, 0, sizeof(out));
    if (!data || len == 0) {
        out.error = dup_str("empty HEIF input");
        return out;
    }
    heif_context* ctx = heif_context_alloc();
    if (!ctx) {
        out.error = dup_str("failed to allocate libheif context");
        return out;
    }
    heif_error err = heif_context_read_from_memory_without_copy(ctx, data, len, nullptr);
    if (err.code != heif_error_Ok) {
        out.error = dup_str(err.message);
        heif_context_free(ctx);
        return out;
    }
    heif_image_handle* primary = nullptr;
    err = heif_context_get_primary_image_handle(ctx, &primary);
    if (err.code != heif_error_Ok) {
        out.error = dup_str(err.message);
        heif_context_free(ctx);
        return out;
    }

    int fw = heif_image_handle_get_width(primary);
    int fh = heif_image_handle_get_height(primary);
    out.full_width = fw > 0 ? static_cast<uint32_t>(fw) : 0;
    out.full_height = fh > 0 ? static_cast<uint32_t>(fh) : 0;
    out.has_alpha = heif_image_handle_has_alpha_channel(primary) ? 1 : 0;

    heif_image_handle* target = primary;
    heif_image_handle* thumb_handle = nullptr;

    if (thumb_min_long_side > 0) {
        int n_thumbs = heif_image_handle_get_number_of_thumbnails(primary);
        if (n_thumbs > 0) {
            std::vector<heif_item_id> tids(static_cast<size_t>(n_thumbs));
            int got = heif_image_handle_get_list_of_thumbnail_IDs(primary, tids.data(), n_thumbs);
            uint32_t best_side = 0;
            heif_image_handle* best = nullptr;
            for (int i = 0; i < got; ++i) {
                heif_image_handle* th = nullptr;
                if (heif_image_handle_get_thumbnail(primary, tids[i], &th).code == heif_error_Ok && th) {
                    uint32_t tw = static_cast<uint32_t>(std::max(0, heif_image_handle_get_width(th)));
                    uint32_t th_h = static_cast<uint32_t>(std::max(0, heif_image_handle_get_height(th)));
                    uint32_t side = std::max(tw, th_h);
                    if (side >= thumb_min_long_side && (best == nullptr || side < best_side)) {
                        if (best) heif_image_handle_release(best);
                        best = th;
                        best_side = side;
                    } else {
                        heif_image_handle_release(th);
                    }
                }
            }
            if (best) {
                thumb_handle = best;
                target = best;
            }
        }
    }

    int luma_bits = heif_image_handle_get_luma_bits_per_pixel(target);
    bool use_u16 = (luma_bits > 8);
    heif_chroma chroma = use_u16 ? heif_chroma_interleaved_RRGGBB_LE : heif_chroma_interleaved_RGB;

    heif_decoding_options* opts = heif_decoding_options_alloc();
    if (opts) {
        opts->ignore_transformations = 0;
        opts->convert_hdr_to_8bit = 0;
    }

    heif_image* img = nullptr;
    err = heif_decode_image(target, &img, heif_colorspace_RGB, chroma, opts);
    if (opts) heif_decoding_options_free(opts);

    if (err.code != heif_error_Ok || !img) {
        out.error = dup_str(err.message ? err.message : "HEIF decode failed");
        if (thumb_handle) heif_image_handle_release(thumb_handle);
        heif_image_handle_release(primary);
        heif_context_free(ctx);
        return out;
    }

    int w = heif_image_get_width(img, heif_channel_interleaved);
    int h = heif_image_get_height(img, heif_channel_interleaved);
    int stride = 0;
    const uint8_t* plane = heif_image_get_plane_readonly(img, heif_channel_interleaved, &stride);
    if (!plane || w <= 0 || h <= 0) {
        out.error = dup_str("invalid decoded HEIF plane");
        heif_image_release(img);
        if (thumb_handle) heif_image_handle_release(thumb_handle);
        heif_image_handle_release(primary);
        heif_context_free(ctx);
        return out;
    }

    int range_bits = heif_image_get_bits_per_pixel_range(img, heif_channel_interleaved);
    if (range_bits <= 0) range_bits = luma_bits > 0 ? luma_bits : (use_u16 ? 10 : 8);

    size_t row_bytes = static_cast<size_t>(w) * (use_u16 ? 6 : 3);
    size_t total_bytes = row_bytes * static_cast<size_t>(h);
    uint8_t* buf = static_cast<uint8_t*>(std::malloc(total_bytes));
    if (!buf) {
        out.error = dup_str("out of memory decoding HEIF");
        heif_image_release(img);
        if (thumb_handle) heif_image_handle_release(thumb_handle);
        heif_image_handle_release(primary);
        heif_context_free(ctx);
        return out;
    }
    for (int y = 0; y < h; ++y) {
        std::memcpy(buf + static_cast<size_t>(y) * row_bytes,
                    plane + static_cast<size_t>(y) * static_cast<size_t>(stride),
                    row_bytes);
    }

    out.pixels = buf;
    out.pixels_len = total_bytes;
    out.width = static_cast<uint32_t>(w);
    out.height = static_cast<uint32_t>(h);
    out.bit_depth = static_cast<uint8_t>(range_bits);
    out.is_u16 = use_u16 ? 1 : 0;

    read_color_profiles(primary, img, &out.icc, &out.icc_len, &out.has_nclx, out.nclx);
    read_handle_metadata(primary, &out.exif, &out.exif_len, &out.xmp, &out.xmp_len);

    heif_image_release(img);
    if (thumb_handle) heif_image_handle_release(thumb_handle);
    heif_image_handle_release(primary);
    heif_context_free(ctx);
    return out;
}

static heif_error memory_writer_write(heif_context*, const void* data, size_t size, void* userdata) {
    auto* vec = static_cast<std::vector<uint8_t>*>(userdata);
    const auto* bytes = static_cast<const uint8_t*>(data);
    vec->insert(vec->end(), bytes, bytes + size);
    heif_error ok = {heif_error_Ok, heif_suberror_Unspecified, "Success"};
    return ok;
}

NegsHeifEncoded negs_heif_encode(const NegsHeifEncodeParams* p) {
    NegsHeifEncoded out;
    std::memset(&out, 0, sizeof(out));
    if (!p || !p->pixels || p->width == 0 || p->height == 0) {
        out.error = dup_str("invalid HEIF encode input");
        return out;
    }
    if (p->bit_depth != 8 && p->bit_depth != 10) {
        out.error = dup_str("HEIF encode bit depth must be 8 or 10");
        return out;
    }
    size_t bpp_bytes = (p->bit_depth == 10) ? 6 : 3;
    size_t row_bytes = static_cast<size_t>(p->width) * bpp_bytes;
    size_t expected = row_bytes * static_cast<size_t>(p->height);
    if (p->pixels_len != expected) {
        out.error = dup_str("HEIF encode pixel buffer size mismatch");
        return out;
    }

    heif_context* ctx = heif_context_alloc();
    if (!ctx) {
        out.error = dup_str("failed to allocate libheif context");
        return out;
    }

    heif_chroma chroma = (p->bit_depth == 10) ? heif_chroma_interleaved_RRGGBB_LE : heif_chroma_interleaved_RGB;
    heif_image* img = nullptr;
    heif_error err = heif_image_create(static_cast<int>(p->width), static_cast<int>(p->height),
                                       heif_colorspace_RGB, chroma, &img);
    if (err.code != heif_error_Ok || !img) {
        out.error = dup_str(err.message ? err.message : "heif_image_create failed");
        heif_context_free(ctx);
        return out;
    }

    err = heif_image_add_plane(img, heif_channel_interleaved,
                               static_cast<int>(p->width), static_cast<int>(p->height),
                               static_cast<int>(p->bit_depth));
    if (err.code != heif_error_Ok) {
        out.error = dup_str(err.message);
        heif_image_release(img);
        heif_context_free(ctx);
        return out;
    }

    int stride = 0;
    uint8_t* dst = heif_image_get_plane(img, heif_channel_interleaved, &stride);
    if (!dst) {
        out.error = dup_str("failed to get HEIF destination plane");
        heif_image_release(img);
        heif_context_free(ctx);
        return out;
    }
    for (uint32_t y = 0; y < p->height; ++y) {
        std::memcpy(dst + static_cast<size_t>(y) * static_cast<size_t>(stride),
                    p->pixels + static_cast<size_t>(y) * row_bytes,
                    row_bytes);
    }

    if (p->icc && p->icc_len > 0) {
        heif_image_set_raw_color_profile(img, "prof", p->icc, p->icc_len);
    }

    heif_color_profile_nclx* nclx = nullptr;
    if (p->has_nclx) {
        nclx = heif_nclx_color_profile_alloc();
        if (nclx) {
            heif_nclx_color_profile_set_color_primaries(nclx, p->nclx[0]);
            heif_nclx_color_profile_set_transfer_characteristics(nclx, p->nclx[1]);
            heif_nclx_color_profile_set_matrix_coefficients(nclx, p->nclx[2]);
            nclx->full_range_flag = p->nclx[3] ? 1 : 0;
            heif_image_set_nclx_color_profile(img, nclx);
        }
    }

    heif_encoder* enc = nullptr;
    err = heif_context_get_encoder_for_format(ctx, heif_compression_HEVC, &enc);
    if (err.code != heif_error_Ok || !enc) {
        out.error = dup_str(err.message ? err.message : "no HEVC encoder available");
        if (nclx) heif_nclx_color_profile_free(nclx);
        heif_image_release(img);
        heif_context_free(ctx);
        return out;
    }

    if (p->lossless) {
        heif_encoder_set_lossless(enc, 1);
        heif_encoder_set_parameter_string(enc, "chroma", "444");
    } else {
        heif_encoder_set_lossless(enc, 0);
        int q = static_cast<int>(p->quality);
        if (q < 1) q = 1;
        if (q > 100) q = 100;
        heif_encoder_set_lossy_quality(enc, q);
        heif_encoder_set_parameter_string(enc, "chroma", "420");
    }
    // Still-image friendly preset for reliable, reasonably fast encoding.
    heif_encoder_set_parameter_string(enc, "preset", "fast");

    heif_encoding_options* opts = heif_encoding_options_alloc();
    if (opts) {
        opts->save_two_colr_boxes_when_ICC_and_nclx_available = 1;
        if (nclx) {
            opts->output_nclx_profile = nclx;
        }
    }

    heif_image_handle* handle = nullptr;
    err = heif_context_encode_image(ctx, img, enc, opts, &handle);
    if (opts) heif_encoding_options_free(opts);
    heif_encoder_release(enc);
    if (nclx) heif_nclx_color_profile_free(nclx);
    heif_image_release(img);

    if (err.code != heif_error_Ok || !handle) {
        out.error = dup_str(err.message ? err.message : "HEIF encode failed");
        heif_context_free(ctx);
        return out;
    }

    if (p->exif && p->exif_len > 0) {
        err = heif_context_add_exif_metadata(ctx, handle, p->exif, static_cast<int>(p->exif_len));
        if (err.code != heif_error_Ok) {
            out.error = dup_str(err.message);
            heif_image_handle_release(handle);
            heif_context_free(ctx);
            return out;
        }
    }
    if (p->xmp && p->xmp_len > 0) {
        err = heif_context_add_XMP_metadata(ctx, handle, p->xmp, static_cast<int>(p->xmp_len));
        if (err.code != heif_error_Ok) {
            out.error = dup_str(err.message);
            heif_image_handle_release(handle);
            heif_context_free(ctx);
            return out;
        }
    }

    heif_image_handle_release(handle);

    std::vector<uint8_t> buf;
    heif_writer writer = {1, memory_writer_write};
    err = heif_context_write(ctx, &writer, &buf);
    heif_context_free(ctx);

    if (err.code != heif_error_Ok) {
        out.error = dup_str(err.message);
        return out;
    }

    out.data = dup_bytes(buf.data(), buf.size());
    if (!out.data) {
        out.error = dup_str("out of memory writing HEIF");
        return out;
    }
    out.data_len = buf.size();
    return out;
}

void negs_heif_decode_into(const uint8_t* data, size_t len, uint32_t thumb_min_long_side, NegsHeifDecoded* out) {
    if (out) {
        *out = negs_heif_decode(data, len, thumb_min_long_side);
    }
}

void negs_heif_encode_into(const NegsHeifEncodeParams* p, NegsHeifEncoded* out) {
    if (out) {
        *out = negs_heif_encode(p);
    }
}

void negs_heif_free_decoded(NegsHeifDecoded* d) {
    if (!d) return;
    std::free(d->pixels);
    std::free(d->icc);
    std::free(d->exif);
    std::free(d->xmp);
    std::free(d->error);
    std::memset(d, 0, sizeof(*d));
}

void negs_heif_free_encoded(NegsHeifEncoded* e) {
    if (!e) return;
    std::free(e->data);
    std::free(e->error);
    std::memset(e, 0, sizeof(*e));
}

void negs_heif_free_bytes(uint8_t* ptr) {
    std::free(ptr);
}

void negs_heif_free_string(char* ptr) {
    std::free(ptr);
}

} // extern "C"
