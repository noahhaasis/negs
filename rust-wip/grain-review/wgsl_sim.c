#include <stdint.h>
#include <math.h>
#include <stddef.h>

static inline uint32_t splitmix32(uint32_t x) {
    uint32_t z = x;
    z = (z ^ (z >> 16u)) * 0x85ebca6bu;
    z = (z ^ (z >> 13u)) * 0xc2b2ae35u;
    return z ^ (z >> 16u);
}

typedef struct {
    uint32_t state;
    uint32_t inc;
} Rng;

static inline Rng make_rng(uint32_t layer_seed, uint32_t gidx) {
    Rng r;
    r.state = splitmix32(layer_seed) ^ splitmix32(gidx);
    r.inc = (splitmix32(gidx ^ 0x9e3779b9u) << 1u) | 1u;
    return r;
}

static inline uint32_t next_u32(Rng *rng) {
    uint32_t s = rng->state;
    rng->state = s * 747796405u + rng->inc;
    uint32_t word = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (word >> 22u) ^ word;
}

static inline float uniform01(Rng *rng) {
    return ((float)(next_u32(rng) >> 8u) + 0.5f) * (1.0f / 16777216.0f);
}

static inline float log_factorial_f32(float k) {
    if (k < 8.0f) {
        float r = 1.0f;
        for (float i = 2.0f; i <= k; i += 1.0f) {
            r *= i;
        }
        return logf(r);
    }
    float x = k + 1.0f;
    return (x - 0.5f) * logf(x) - x + 0.91893853320467274f + 1.0f / (12.0f * x) - 1.0f / (360.0f * x * x * x);
}

static float sample_poisson_f32(float lam, Rng *rng) {
    if (lam <= 0.0f) {
        return 0.0f;
    }
    if (lam < 10.0f) {
        float enlam = expf(-lam);
        float x = 0.0f;
        float prod = 1.0f;
        for (;;) {
            prod *= uniform01(rng);
            if (prod > enlam) {
                x += 1.0f;
            } else {
                return x;
            }
        }
    }
    float slam = sqrtf(lam);
    float loglam = logf(lam);
    float b = 0.931f + 2.53f * slam;
    float a = -0.059f + 0.02483f * b;
    float invalpha = 1.1239f + 1.1328f / (b - 3.4f);
    float vr = 0.9277f - 3.6224f / (b - 2.0f);
    for (;;) {
        float u = uniform01(rng) - 0.5f;
        float v = uniform01(rng);
        float us = 0.5f - fabsf(u);
        float k = floorf((2.0f * a / us + b) * u + lam + 0.43f);
        if (us >= 0.07f && v <= vr) {
            return k;
        }
        if (k < 0.0f || (us < 0.013f && v > us)) {
            continue;
        }
        float lhs = logf(v) + logf(invalpha) - logf(a / (us * us) + b);
        float rhs = -lam + k * loglam - log_factorial_f32(k);
        if (lhs <= rhs) {
            return k;
        }
    }
}

static float binomial_inversion_f32(float n, float p, Rng *rng) {
    float q = 1.0f - p;
    float qn = expf(n * logf(q));
    float np = n * p;
    float bound = floorf(fminf(n, np + 10.0f * sqrtf(np * q + 1.0f)));
    float x = 0.0f;
    float px = qn;
    float u = uniform01(rng);
    while (u > px) {
        x += 1.0f;
        if (x > bound) {
            x = 0.0f;
            px = qn;
            u = uniform01(rng);
        } else {
            u -= px;
            px = ((n - x + 1.0f) * p * px) / (x * q);
        }
    }
    return x;
}

static inline float stirling_correction_f32(float x) {
    float x2 = x * x;
    return (13680.0f - (462.0f - (132.0f - (99.0f - 140.0f / x2) / x2) / x2) / x2) / x / 166320.0f;
}

static float binomial_btpe_f32(float n, float p, Rng *rng) {
    float r = p;
    float q = 1.0f - r;
    float fm = n * r + r;
    float m = floorf(fm);
    float p1 = floorf(2.195f * sqrtf(n * r * q) - 4.6f * q) + 0.5f;
    float xm = m + 0.5f;
    float xl = xm - p1;
    float xr = xm + p1;
    float c = 0.134f + 20.5f / (15.3f + m);
    float a1 = (fm - xl) / (fm - xl * r);
    float laml = a1 * (1.0f + a1 / 2.0f);
    float a2 = (xr - fm) / (xr * q);
    float lamr = a2 * (1.0f + a2 / 2.0f);
    float p2 = p1 * (1.0f + 2.0f * c);
    float p3 = p2 + c / laml;
    float p4 = p3 + c / lamr;
    float nrq = n * r * q;
    for (;;) {
        float u = uniform01(rng) * p4;
        float v = uniform01(rng);
        float y;
        if (u <= p1) {
            return floorf(xm - p1 * v + u);
        } else if (u <= p2) {
            float x = xl + (u - p1) / c;
            v = v * c + 1.0f - fabsf(m - x + 0.5f) / p1;
            if (v > 1.0f) continue;
            y = floorf(x);
        } else if (u <= p3) {
            y = floorf(xl + logf(v) / laml);
            if (y < 0.0f) continue;
            v *= (u - p2) * laml;
        } else {
            y = floorf(xr - logf(v) / lamr);
            if (y > n) continue;
            v *= (u - p3) * lamr;
        }
        float k = fabsf(y - m);
        if (k <= 20.0f || k >= nrq / 2.0f - 1.0f) {
            float s = r / q;
            float a = s * (n + 1.0f);
            float f = 1.0f;
            if (m < y) {
                for (float i = m + 1.0f; i <= y; i += 1.0f) f *= a / i - s;
            } else if (m > y) {
                for (float i = y + 1.0f; i <= m; i += 1.0f) f /= a / i - s;
            }
            if (v > f) continue;
            return y;
        }
        float rho = (k / nrq) * ((k * (k / 3.0f + 0.625f) + 0.16666666666666666f) / nrq + 0.5f);
        float t = -k * k / (2.0f * nrq);
        float a_log = logf(v);
        if (a_log < t - rho) return y;
        if (a_log > t + rho) continue;
        float x1 = y + 1.0f;
        float f1 = m + 1.0f;
        float z = n - m + 1.0f;
        float w = n - y + 1.0f;
        float bound = xm * logf(f1 / x1) + (n - m + 0.5f) * logf(z / w) + (y - m) * logf(w * r / (x1 * q))
            + stirling_correction_f32(f1) + stirling_correction_f32(z) + stirling_correction_f32(x1) + stirling_correction_f32(w);
        if (a_log > bound) continue;
        return y;
    }
}

static float sample_binomial_f32(float n, float p, Rng *rng) {
    if (n <= 0.0f) return 0.0f;
    if (p <= 0.5f) {
        if (p * n <= 30.0f) return binomial_inversion_f32(n, p, rng);
        return binomial_btpe_f32(n, p, rng);
    }
    float q = 1.0f - p;
    if (q * n <= 30.0f) return n - binomial_inversion_f32(n, q, rng);
    return n - binomial_btpe_f32(n, q, rng);
}

// Exported batch functions

void sim_poisson_f32(float lam, uint32_t layer_seed, uint32_t start_gidx, uint32_t n, double *out) {
    for (uint32_t i = 0; i < n; i++) {
        Rng rng = make_rng(layer_seed, start_gidx + i);
        out[i] = (double)sample_poisson_f32(lam, &rng);
    }
}

void sim_today_f32(float npp, float p, float gu, uint32_t layer_seed, uint32_t start_gidx, uint32_t n, double *out) {
    float sat = 1.0f - p * gu * (1.0f - 1e-6f);
    float lam = npp / sat;
    for (uint32_t i = 0; i < n; i++) {
        Rng rng = make_rng(layer_seed, start_gidx + i);
        float ns = sample_poisson_f32(lam, &rng);
        out[i] = (double)sample_binomial_f32(ns, p, &rng);
    }
}

void sim_thin_f32(float npp, float p, float gu, uint32_t layer_seed, uint32_t start_gidx, uint32_t n, double *out) {
    float sat = 1.0f - p * gu * (1.0f - 1e-6f);
    float lam = (npp / sat) * p;
    for (uint32_t i = 0; i < n; i++) {
        Rng rng = make_rng(layer_seed, start_gidx + i);
        out[i] = (double)sample_poisson_f32(lam, &rng);
    }
}

void gen_pcg32_u32(uint32_t layer_seed, uint32_t start_gidx, uint32_t n_pixels, uint32_t draws_per_pixel, uint32_t *out) {
    for (uint32_t i = 0; i < n_pixels; i++) {
        Rng rng = make_rng(layer_seed, start_gidx + i);
        for (uint32_t d = 0; d < draws_per_pixel; d++) {
            out[(size_t)i * draws_per_pixel + d] = next_u32(&rng);
        }
    }
}

void gen_pcg32_u01(uint32_t layer_seed, uint32_t start_gidx, uint32_t n_pixels, uint32_t draws_per_pixel, float *out) {
    for (uint32_t i = 0; i < n_pixels; i++) {
        Rng rng = make_rng(layer_seed, start_gidx + i);
        for (uint32_t d = 0; d < draws_per_pixel; d++) {
            out[(size_t)i * draws_per_pixel + d] = uniform01(&rng);
        }
    }
}

// Track PTRS acceptance/rejection diagnostics at a given lambda
void ptrs_diag_f32(float lam, uint32_t layer_seed, uint32_t n, double *out_vals, uint32_t *n_squeeze, uint32_t *n_accept, uint32_t *n_reject, uint32_t *n_u_eq_1) {
    float slam = sqrtf(lam);
    float loglam = logf(lam);
    float b = 0.931f + 2.53f * slam;
    float a = -0.059f + 0.02483f * b;
    float invalpha = 1.1239f + 1.1328f / (b - 3.4f);
    float vr = 0.9277f - 3.6224f / (b - 2.0f);
    uint32_t sq = 0, ac = 0, rj = 0, u1 = 0;
    for (uint32_t i = 0; i < n; i++) {
        Rng rng = make_rng(layer_seed, i);
        for (;;) {
            float raw_u = uniform01(&rng);
            if (raw_u >= 1.0f) u1++;
            float u = raw_u - 0.5f;
            float v = uniform01(&rng);
            float us = 0.5f - fabsf(u);
            float k = floorf((2.0f * a / us + b) * u + lam + 0.43f);
            if (us >= 0.07f && v <= vr) {
                sq++;
                out_vals[i] = (double)k;
                break;
            }
            if (k < 0.0f || (us < 0.013f && v > us)) {
                rj++;
                continue;
            }
            float lhs = logf(v) + logf(invalpha) - logf(a / (us * us) + b);
            float rhs = -lam + k * loglam - log_factorial_f32(k);
            if (lhs <= rhs) {
                ac++;
                out_vals[i] = (double)k;
                break;
            }
            rj++;
        }
    }
    *n_squeeze = sq;
    *n_accept = ac;
    *n_reject = rj;
    *n_u_eq_1 = u1;
}
