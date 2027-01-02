//! One kernel source for every CPU. A kernel is an `#[inline(always)]`
//! function generic over [`Madd`], written as plain loops over fixed-size
//! arrays that LLVM turns into SIMD; [`simd_kernel!`](crate::simd_kernel)
//! makes the function to call.
//!
//! - aarch64 (Apple silicon, phones, Windows on Arm) always has fused
//!   multiply-add.
//! - x86-64 builds target the 2003 baseline, so the kernel is compiled a
//!   second time for AVX2 + FMA and picked at run time.
//! - Elsewhere (older x86, WebAssembly) `madd` is a multiplication and an
//!   addition: `f64::mul_add` without the instruction is a slow library call.

/// `a · b + c`, rounded once ([`Fused`]) or twice ([`Unfused`]).
pub trait Madd: Copy + Send + Sync + 'static {
    fn f64(a: f64, b: f64, c: f64) -> f64;
    fn f32(a: f32, b: f32, c: f32) -> f32;
}

#[derive(Clone, Copy)]
pub struct Fused;
#[derive(Clone, Copy)]
pub struct Unfused;

impl Madd for Fused {
    #[inline(always)]
    fn f64(a: f64, b: f64, c: f64) -> f64 {
        a.mul_add(b, c)
    }
    #[inline(always)]
    fn f32(a: f32, b: f32, c: f32) -> f32 {
        a.mul_add(b, c)
    }
}

impl Madd for Unfused {
    #[inline(always)]
    fn f64(a: f64, b: f64, c: f64) -> f64 {
        a * b + c
    }
    #[inline(always)]
    fn f32(a: f32, b: f32, c: f32) -> f32 {
        a * b + c
    }
}

/// `simd_kernel!(pub fn name(x: T, ..) -> R = body);` defines `name`, which
/// runs `body::<Fused>` or `body::<Unfused>` as the CPU allows. Call it once
/// per block of work, not per pixel: it can't be inlined on x86-64.
#[macro_export]
macro_rules! simd_kernel {
    ($(#[$meta:meta])* $vis:vis fn $name:ident($($arg:ident: $ty:ty),* $(,)?) $(-> $ret:ty)? = $body:ident) => {
        $(#[$meta])*
        #[inline]
        #[allow(clippy::too_many_arguments)]
        $vis fn $name($($arg: $ty),*) $(-> $ret)? {
            #[cfg(target_arch = "x86_64")]
            {
                #[target_feature(enable = "avx2,fma")]
                #[allow(clippy::too_many_arguments)]
                fn wide($($arg: $ty),*) $(-> $ret)? {
                    $body::<$crate::simd::Fused>($($arg),*)
                }
                if std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma") {
                    // SAFETY: both features were just detected.
                    return unsafe { wide($($arg),*) };
                }
            }
            #[cfg(target_arch = "aarch64")]
            return $body::<$crate::simd::Fused>($($arg),*);
            #[cfg(not(target_arch = "aarch64"))]
            $body::<$crate::simd::Unfused>($($arg),*)
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[inline(always)]
    fn axpy_body<M: Madd>(k: f64, x: &[f64], y: &mut [f64]) -> f64 {
        for (y, x) in y.iter_mut().zip(x) {
            *y = M::f64(k, *x, *y);
        }
        y.iter().sum()
    }
    simd_kernel!(fn axpy(k: f64, x: &[f64], y: &mut [f64]) -> f64 = axpy_body);

    #[test]
    fn a_kernel_runs_on_this_cpu() {
        let mut y = vec![1.0; 37];
        assert_eq!(axpy(2.0, &[3.0; 37], &mut y), 7.0 * 37.0);
    }
}
