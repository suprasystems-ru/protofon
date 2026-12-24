#![no_std]
#![allow(clippy::all, dead_code)]
use core::panic::PanicInfo;
#[panic_handler] fn panic(_: &PanicInfo) -> ! { unsafe { abort(); } }
extern "C" { fn abort() -> !; }

#[no_mangle] pub extern "C" fn trunc(x: f64) -> f64 { let t = x as i64 as f64; if x >= 0.0 { t } else if t == x { t } else { t + 1.0 } }
#[no_mangle] pub extern "C" fn truncf(x: f32) -> f32 { trunc(x as f64) as f32 }
#[no_mangle] pub extern "C" fn floor(x: f64) -> f64 { let t = trunc(x); if x < 0.0 && t != x { t - 1.0 } else { t } }
#[no_mangle] pub extern "C" fn floorf(x: f32) -> f32 { floor(x as f64) as f32 }
#[no_mangle] pub extern "C" fn ceil(x: f64) -> f64 { let t = trunc(x); if x > 0.0 && t != x { t + 1.0 } else { t } }
#[no_mangle] pub extern "C" fn ceilf(x: f32) -> f32 { ceil(x as f64) as f32 }
#[no_mangle] pub extern "C" fn round(x: f64) -> f64 { let a = if x < 0.0 { -x } else { x }; let r = trunc(a + 0.5); if x < 0.0 { -r } else { r } }
#[no_mangle] pub extern "C" fn roundf(x: f32) -> f32 { round(x as f64) as f32 }
#[no_mangle] pub extern "C" fn rint(x: f64) -> f64 { round(x) }
#[no_mangle] pub extern "C" fn nearbyint(x: f64) -> f64 { round(x) }
#[no_mangle] pub extern "C" fn lrint(x: f64) -> i32 { round(x) as i32 }
#[no_mangle] pub extern "C" fn llrint(x: f64) -> i64 { round(x) as i64 }
#[no_mangle] pub extern "C" fn lround(x: f64) -> i32 { round(x) as i32 }
#[no_mangle] pub extern "C" fn llround(x: f64) -> i64 { round(x) as i64 }
#[no_mangle] pub extern "C" fn fabs(x: f64) -> f64 { if x < 0.0 { -x } else { x } }
#[no_mangle] pub extern "C" fn fabsf(x: f32) -> f32 { if x < 0.0 { -x } else { x } }
#[no_mangle] pub extern "C" fn sqrt(x: f64) -> f64 { if x <= 0.0 { return 0.0; } let mut g = x; let mut n = 0; while n < 60 { let ng = 0.5 * (g + x / g); if (ng - g).abs() < 1e-15 * g { g = ng; break; } g = ng; n += 1; } g }
#[no_mangle] pub extern "C" fn sqrtf(x: f32) -> f32 { sqrt(x as f64) as f32 }
#[no_mangle] pub extern "C" fn fmod(x: f64, y: f64) -> f64 { if y == 0.0 { return 0.0; } let q = trunc(x / y); x - q * y }
#[no_mangle] pub extern "C" fn fmodf(x: f32, y: f32) -> f32 { fmod(x as f64, y as f64) as f32 }
#[no_mangle] pub extern "C" fn pow(x: f64, y: f64) -> f64 { exp(y * ln(x)) }
#[no_mangle] pub extern "C" fn powf(x: f32, y: f32) -> f32 { pow(x as f64, y as f64) as f32 }
#[no_mangle] pub extern "C" fn exp(x: f64) -> f64 { let mut r = 1.0f64; let mut t = 1.0f64; let mut i = 1; while i < 40 { t *= x / i as f64; r += t; i += 1; } r }
#[no_mangle] pub extern "C" fn expf(x: f32) -> f32 { exp(x as f64) as f32 }
fn ln(x: f64) -> f64 { if x <= 0.0 { return f64::NAN; } let mut y = 0.0; let mut z = x; while z > 1.5 { z /= 2.0; y += 1.0; } while z < 0.75 { z *= 2.0; y -= 1.0; } let t = (z - 1.0) / (z + 1.0); let mut s = 0.0; let mut p = t; let mut k = 1; while k < 60 { s += p / k as f64; p *= t * t; k += 2; } 2.0 * s + y * core::f64::consts::LN_2 }
#[no_mangle] pub extern "C" fn log(x: f64) -> f64 { ln(x) }
#[no_mangle] pub extern "C" fn logf(x: f32) -> f32 { ln(x as f64) as f32 }
#[no_mangle] pub extern "C" fn log2(x: f64) -> f64 { ln(x) / core::f64::consts::LN_2 }
#[no_mangle] pub extern "C" fn log10(x: f64) -> f64 { ln(x) / core::f64::consts::LN_10 }
#[no_mangle] pub extern "C" fn log1p(x: f64) -> f64 { ln(1.0 + x) }
#[no_mangle] pub extern "C" fn expm1(x: f64) -> f64 { exp(x) - 1.0 }
#[no_mangle] pub extern "C" fn sinh(x: f64) -> f64 { (exp(x) - exp(-x)) / 2.0 }
#[no_mangle] pub extern "C" fn cosh(x: f64) -> f64 { (exp(x) + exp(-x)) / 2.0 }
#[no_mangle] pub extern "C" fn tanh(x: f64) -> f64 { let e = exp(2.0 * x); (e - 1.0) / (e + 1.0) }
#[no_mangle] pub extern "C" fn sin(x: f64) -> f64 { let mut r = x; let mut t = x; let x2 = x * x; let mut i = 1; while i < 30 { t *= -x2 / ((2 * i) as f64 * (2 * i + 1) as f64); r += t; i += 1; } r }
#[no_mangle] pub extern "C" fn cos(x: f64) -> f64 { let mut r = 1.0; let mut t = 1.0; let x2 = x * x; let mut i = 1; while i < 30 { t *= -x2 / ((2 * i - 1) as f64 * (2 * i) as f64); r += t; i += 1; } r }
#[no_mangle] pub extern "C" fn tan(x: f64) -> f64 { sin(x) / cos(x) }
#[no_mangle] pub extern "C" fn atan(x: f64) -> f64 { let sign = if x < 0.0 { -1.0 } else { 1.0 }; let mut z = x.abs(); if z > 1.0 { z = 1.0 / z; } let mut r = 0.0; let mut t = z; let z2 = z * z; let mut n = 0; while n < 60 { let term = t / (2 * n + 1) as f64; if n % 2 == 0 { r += term; } else { r -= term; } t *= z2; n += 1; } if x.abs() > 1.0 { r = core::f64::consts::FRAC_PI_2 - r; } sign * r }
#[no_mangle] pub extern "C" fn atan2(y: f64, x: f64) -> f64 { if x > 0.0 { atan(y / x) } else if x < 0.0 { if y >= 0.0 { atan(y / x) + core::f64::consts::PI } else { atan(y / x) - core::f64::consts::PI } } else if y > 0.0 { core::f64::consts::FRAC_PI_2 } else if y < 0.0 { -core::f64::consts::FRAC_PI_2 } else { 0.0 } }
#[no_mangle] pub extern "C" fn asin(x: f64) -> f64 { atan2(x, sqrt(1.0 - x * x)) }
#[no_mangle] pub extern "C" fn acos(x: f64) -> f64 { atan2(sqrt(1.0 - x * x), x) }
#[no_mangle] pub extern "C" fn hypot(x: f64, y: f64) -> f64 { sqrt(x * x + y * y) }
#[no_mangle] pub extern "C" fn frexp(x: f64, e: *mut i32) -> f64 { if x == 0.0 { unsafe { *e = 0; } return 0.0; } let mut m = x.abs(); let mut ex = 0; while m >= 1.0 { m /= 2.0; ex += 1; } while m < 0.5 { m *= 2.0; ex -= 1; } unsafe { *e = ex; } if x < 0.0 { -m } else { m } }
#[no_mangle] pub extern "C" fn ldexp(x: f64, e: i32) -> f64 { let mut r = x; let mut n = e; while n > 0 { r *= 2.0; n -= 1; } while n < 0 { r /= 2.0; n += 1; } r }
#[no_mangle] pub extern "C" fn fma(a: f64, b: f64, c: f64) -> f64 { a * b + c }
#[no_mangle] pub extern "C" fn copysign(x: f64, y: f64) -> f64 { if (y < 0.0) != (x < 0.0) { -x } else { x } }
#[no_mangle] pub extern "C" fn nextafter(x: f64, y: f64) -> f64 { if x == y { return y; } let bits = x.to_bits(); let up = (y > x) == (x > 0.0); if up { f64::from_bits(bits + 1) } else { f64::from_bits(bits - 1) } }