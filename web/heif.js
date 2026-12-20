// Lazy-loaded browser HEIC/HEIF codec wrapper over web/pkg-heif/heif.js
// (compiled from vendor/{libde265,x265,libheif} via web/build-heif.sh).
// Zero download cost until a user opens or exports a HEIC/HEIF file.

const HEIF_BRANDS = new Set([
  "heic", "heix", "hevc", "hevx", "mif1", "msf1", "heim", "heis", "hevm", "hevs",
]);

/** True if `bytes` begins with an ISO BMFF `ftyp` box declaring a HEIF/HEIC brand. */
export function isHeifBytes(bytes) {
  if (!bytes || bytes.length < 12) return false;
  if (bytes[4] !== 0x66 || bytes[5] !== 0x74 || bytes[6] !== 0x79 || bytes[7] !== 0x70) {
    return false;
  }
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const end = Math.min(view.getUint32(0, false), bytes.length);
  if (end < 12) return false;
  const brandAt = (off) => String.fromCharCode(bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]);
  if (HEIF_BRANDS.has(brandAt(8))) return true;
  for (let off = 16; off + 4 <= end; off += 4) {
    if (HEIF_BRANDS.has(brandAt(off))) return true;
  }
  return false;
}

let codecPromise = null;

async function loadCodec() {
  if (!codecPromise) {
    codecPromise = (async () => {
      let mod;
      try {
        mod = await import("./pkg-heif/heif.js");
      } catch (e) {
        throw new Error(
          "HEIC codec (web/pkg-heif/heif.wasm) is not built in this deployment. Build it with web/build-heif.sh (Emscripten).",
        );
      }
      const create = mod.default;
      const instance = await create();
      instance._negs_heif_init();
      return instance;
    })();
  }
  return codecPromise;
}

function readBytes(m, ptr, len) {
  if (!ptr || !len) return null;
  return new Uint8Array(m.HEAPU8.buffer.slice(ptr, ptr + len));
}

/**
 * Decode a HEIC/HEIF/HIF byte buffer into `{ pixels, width, height, bitDepth,
 * icc, nclx, exif, xmp }`. For >8-bit inputs, `pixels` holds little-endian u16
 * samples in `0..=((1 << bitDepth) - 1)`.
 */
export async function decodeHeif(bytes) {
  const m = await loadCodec();
  const inPtr = m._malloc(bytes.length);
  const structPtr = m._malloc(96); // NegsHeifDecoded (wasm32 layout, generously sized)
  try {
    m.HEAPU8.set(bytes, inPtr);
    m._negs_heif_decode_into(inPtr, bytes.length, 0, structPtr);
    // wasm32 NegsHeifDecoded layout:
    //  0: pixels*, 4: pixels_len, 8: width, 12: height, 16: full_width, 20: full_height,
    // 24: bit_depth, 25: is_u16, 26: has_alpha, 27: has_nclx, 28..31: nclx[4],
    // 32: icc*, 36: icc_len, 40: exif*, 44: exif_len, 48: xmp*, 52: xmp_len, 56: error*
    const errPtr = m.getValue(structPtr + 56, "i32");
    if (errPtr) {
      const msg = m.UTF8ToString(errPtr);
      m._negs_heif_free_decoded(structPtr);
      throw new Error(`HEIC decode failed: ${msg}`);
    }
    const pxPtr = m.getValue(structPtr + 0, "i32");
    const pxLen = m.getValue(structPtr + 4, "i32") >>> 0;
    const width = m.getValue(structPtr + 8, "i32") >>> 0;
    const height = m.getValue(structPtr + 12, "i32") >>> 0;
    const bitDepth = m.HEAPU8[structPtr + 24];
    const hasNclx = m.HEAPU8[structPtr + 27] !== 0;
    const nclx = hasNclx ? new Uint8Array(m.HEAPU8.slice(structPtr + 28, structPtr + 32)) : null;
    const icc = readBytes(m, m.getValue(structPtr + 32, "i32"), m.getValue(structPtr + 36, "i32") >>> 0);
    const exif = readBytes(m, m.getValue(structPtr + 40, "i32"), m.getValue(structPtr + 44, "i32") >>> 0);
    const xmp = readBytes(m, m.getValue(structPtr + 48, "i32"), m.getValue(structPtr + 52, "i32") >>> 0);
    const pixels = readBytes(m, pxPtr, pxLen);
    m._negs_heif_free_decoded(structPtr);
    return { pixels, width, height, bitDepth, icc, nclx, exif, xmp };
  } finally {
    m._free(inPtr);
    m._free(structPtr);
  }
}

/**
 * Encode 8-bit RGB (`bitDepth === 8`) or 10-bit LE u16 RGB (`bitDepth === 10`)
 * pixels into a HEIC `Uint8Array`.
 */
export async function encodeHeif({ pixels, width, height, bitDepth = 8, quality = 90, lossless = false, icc = null, nclx = null, exif = null, xmp = null }) {
  const m = await loadCodec();
  const allocCopy = (arr) => {
    if (!arr || !arr.length) return [0, 0];
    const ptr = m._malloc(arr.length);
    m.HEAPU8.set(arr, ptr);
    return [ptr, arr.length];
  };
  const [pxPtr, pxLen] = allocCopy(pixels);
  const [iccPtr, iccLen] = allocCopy(icc);
  const [exifPtr, exifLen] = allocCopy(exif);
  const [xmpPtr, xmpLen] = allocCopy(xmp);
  const paramsPtr = m._malloc(64);
  const outPtr = m._malloc(16);
  try {
    m.HEAPU8.fill(0, paramsPtr, paramsPtr + 64);
    m.setValue(paramsPtr + 0, pxPtr, "i32");
    m.setValue(paramsPtr + 4, pxLen, "i32");
    m.setValue(paramsPtr + 8, width, "i32");
    m.setValue(paramsPtr + 12, height, "i32");
    m.HEAPU8[paramsPtr + 16] = bitDepth === 10 ? 10 : 8;
    m.HEAPU8[paramsPtr + 17] = Math.max(1, Math.min(100, quality | 0));
    m.HEAPU8[paramsPtr + 18] = lossless ? 1 : 0;
    if (nclx && nclx.length === 4) {
      m.HEAPU8[paramsPtr + 19] = 1;
      m.HEAPU8.set(nclx, paramsPtr + 20);
    }
    m.setValue(paramsPtr + 24, iccPtr, "i32");
    m.setValue(paramsPtr + 28, iccLen, "i32");
    m.setValue(paramsPtr + 32, exifPtr, "i32");
    m.setValue(paramsPtr + 36, exifLen, "i32");
    m.setValue(paramsPtr + 40, xmpPtr, "i32");
    m.setValue(paramsPtr + 44, xmpLen, "i32");

    m._negs_heif_encode_into(paramsPtr, outPtr);
    const errPtr = m.getValue(outPtr + 8, "i32");
    if (errPtr) {
      const msg = m.UTF8ToString(errPtr);
      m._negs_heif_free_encoded(outPtr);
      throw new Error(`HEIC encode failed: ${msg}`);
    }
    const dataPtr = m.getValue(outPtr + 0, "i32");
    const dataLen = m.getValue(outPtr + 4, "i32") >>> 0;
    const out = readBytes(m, dataPtr, dataLen);
    m._negs_heif_free_encoded(outPtr);
    return out;
  } finally {
    if (pxPtr) m._free(pxPtr);
    if (iccPtr) m._free(iccPtr);
    if (exifPtr) m._free(exifPtr);
    if (xmpPtr) m._free(xmpPtr);
    m._free(paramsPtr);
    m._free(outPtr);
  }
}
