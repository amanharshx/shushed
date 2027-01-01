// The Intel instructions that Ceva's code is written with, for Apple chips. Part of Shushed, not of Ceva's code.
//
// A vector of 32 bytes is two NEON registers here. clang works with such vectors on every chip, so most instructions are
// plain arithmetic. They do what Ceva's code needs of them, and no more: no NaN, and no number too large for its type.
#pragma once
#include <arm_neon.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

typedef float __m128 __attribute__((vector_size(16)));
typedef int32_t __m128i __attribute__((vector_size(16)));
typedef float __m256 __attribute__((vector_size(32)));
typedef double __m256d __attribute__((vector_size(32)));
typedef int32_t __m256i __attribute__((vector_size(32)));

// The same 32 bytes as two registers.
typedef union {
    __m256 f; __m256d d; __m256i i;
    float32x4_t f32[2]; float64x2_t f64[2]; int32x4_t s32[2]; int16x8_t s16[2]; int8x16_t s8[2]; uint8x16_t u8[2];
} both;

#define OP static inline __attribute__((always_inline, unused))
// An instruction that does the same to both halves.
#define HALVES(type, name, part, half, expression) \
    OP type name { both r, x = {.part = a}, y = {.part = b}; for (int h = 0; h < 2; ++h) r.half[h] = expression; return r.part; }

// What an Intel chip is asked before its instructions are used.
#define __builtin_cpu_init() ((void)0)
#define __builtin_cpu_supports(what) 1

// Eight numbers with a point.
OP __m256 _mm256_loadu_ps(const float *p) { __m256 v; memcpy(&v, p, 32); return v; }
OP void _mm256_storeu_ps(float *p, __m256 v) { memcpy(p, &v, 32); }
OP __m256 _mm256_set1_ps(float x) { return (__m256){x, x, x, x, x, x, x, x}; }
OP __m256 _mm256_setzero_ps(void) { return (__m256){0}; }
#define _mm256_add_ps(a, b) ((__m256)(a) + (__m256)(b))
#define _mm256_sub_ps(a, b) ((__m256)(a) - (__m256)(b))
#define _mm256_mul_ps(a, b) ((__m256)(a) * (__m256)(b))
#define _mm256_div_ps(a, b) ((__m256)(a) / (__m256)(b))
#define _mm256_and_ps(a, b) ((__m256)((__m256i)(a) & (__m256i)(b)))
#define _mm256_andnot_ps(a, b) ((__m256)(~(__m256i)(a) & (__m256i)(b)))
#define _mm256_xor_ps(a, b) ((__m256)((__m256i)(a) ^ (__m256i)(b)))
#define _CMP_EQ_OQ 0
#define _mm256_cmp_ps(a, b, equal) ((__m256)((a) == (b)))
HALVES(__m256, _mm256_min_ps(__m256 a, __m256 b), f, f32, vminq_f32(x.f32[h], y.f32[h]))
HALVES(__m256, _mm256_max_ps(__m256 a, __m256 b), f, f32, vmaxq_f32(x.f32[h], y.f32[h]))
HALVES(__m256, _mm256_fmadd_ps(__m256 a, __m256 b, __m256 c), f, f32, vfmaq_f32(((both){.f = c}).f32[h], x.f32[h], y.f32[h]))
HALVES(__m256, _mm256_fnmadd_ps(__m256 a, __m256 b, __m256 c), f, f32, vfmsq_f32(((both){.f = c}).f32[h], x.f32[h], y.f32[h]))
#define _MM_FROUND_TO_NEAREST_INT 0
#define _MM_FROUND_NO_EXC 0
OP __m256 _mm256_round_ps(__m256 a, int nearest) { (void)nearest; both x = {.f = a}; for (int h = 0; h < 2; ++h) x.f32[h] = vrndnq_f32(x.f32[h]); return x.f; }
// `b` where the mask is set.
OP __m256 _mm256_blendv_ps(__m256 a, __m256 b, __m256 mask) { __m256i m = (__m256i)mask >> 31; return (__m256)(((__m256i)a & ~m) | ((__m256i)b & m)); }
#define PICK(k, which) ((which) >> (k) & 1 ? 8 + (k) : (k))
#define _mm256_blend_ps(a, b, w) __builtin_shufflevector(a, b, PICK(0, w), PICK(1, w), PICK(2, w), PICK(3, w), PICK(4, w), PICK(5, w), PICK(6, w), PICK(7, w))
#define _mm256_shuffle_ps(a, b, w) __builtin_shufflevector(a, b, (w) & 3, (w) >> 2 & 3, 8 + ((w) >> 4 & 3), 8 + ((w) >> 6 & 3), \
    4 + ((w) & 3), 4 + ((w) >> 2 & 3), 12 + ((w) >> 4 & 3), 12 + ((w) >> 6 & 3))
#define _mm256_unpacklo_ps(a, b) __builtin_shufflevector(a, b, 0, 8, 1, 9, 4, 12, 5, 13)
#define _mm256_unpackhi_ps(a, b) __builtin_shufflevector(a, b, 2, 10, 3, 11, 6, 14, 7, 15)
#define QUARTER(w) 4 * ((w) & 3), 4 * ((w) & 3) + 1, 4 * ((w) & 3) + 2, 4 * ((w) & 3) + 3
#define _mm256_permute2f128_ps(a, b, w) __builtin_shufflevector(a, b, QUARTER(w), QUARTER((w) >> 4))
OP __m256i _mm256_permutevar8x32_epi32(__m256i a, __m256i at) {
    both x = {.i = a}, k = {.i = (at & 7) * 0x04040404 + 0x03020100};
    for (int h = 0; h < 2; ++h) k.u8[h] = vqtbl2q_u8((uint8x16x2_t){{x.u8[0], x.u8[1]}}, k.u8[h]);
    return k.i;
}
#define _mm256_permutevar8x32_ps(a, at) ((__m256)_mm256_permutevar8x32_epi32((__m256i)(a), at))
OP void _mm256_maskstore_ps(float *p, __m256i mask, __m256 v) { for (int k = 0; k < 8; ++k) if (mask[k]) p[k] = v[k]; }
OP __m256 _mm256_i32gather_ps(const float *p, __m256i at, int size) { (void)size; __m256 v; for (int k = 0; k < 8; ++k) v[k] = p[at[k]]; return v; }
#define _mm256_castps256_ps128(a) __builtin_shufflevector(a, a, 0, 1, 2, 3)
#define _mm256_extractf128_ps(a, upper) __builtin_shufflevector(a, a, 4, 5, 6, 7)
#define _mm256_castps128_ps256(a) __builtin_shufflevector(a, a, 0, 1, 2, 3, 0, 1, 2, 3)
#define _mm256_insertf128_ps(a, b, upper) __builtin_shufflevector(a, _mm256_castps128_ps256(b), 0, 1, 2, 3, 8, 9, 10, 11)

// Four of them with twice the digits.
OP __m256d _mm256_set1_pd(double x) { return (__m256d){x, x, x, x}; }
OP __m256d _mm256_setzero_pd(void) { return (__m256d){0}; }
#define _mm256_add_pd(a, b) ((a) + (b))
#define _mm256_sub_pd(a, b) ((a) - (b))
#define _mm256_mul_pd(a, b) ((a) * (b))
#define _mm256_div_pd(a, b) ((a) / (b))
OP __m256d _mm256_sqrt_pd(__m256d a) { both x = {.d = a}; for (int h = 0; h < 2; ++h) x.f64[h] = vsqrtq_f64(x.f64[h]); return x.d; }
#define _mm256_cvtps_pd(a) __builtin_convertvector(a, __m256d)
#define _mm256_cvtpd_ps(a) __builtin_convertvector(a, __m128)

// Whole numbers. Ceva's code reads and writes them at any place, and a pointer to __m256i would promise a round one.
OP __m256i _mm256_loadu_si256(const void *p) { __m256i v; memcpy(&v, p, 32); return v; }
OP void _mm256_storeu_si256(void *p, __m256i v) { memcpy(p, &v, 32); }
OP __m256i _mm256_set1_epi32(int32_t x) { return (__m256i){x, x, x, x, x, x, x, x}; }
OP __m256i _mm256_set1_epi8(char x) { __m256i v; memset(&v, x, 32); return v; }
#define _mm256_setr_epi32(a, b, c, d, e, f, g, h) ((__m256i){a, b, c, d, e, f, g, h})
OP __m256i _mm256_setzero_si256(void) { return (__m256i){0}; }
#define _mm256_add_epi32(a, b) ((a) + (b))
#define _mm256_mullo_epi32(a, b) ((a) * (b))
#define _mm256_slli_epi32(a, by) ((a) << (by))
#define _mm256_cmpgt_epi32(a, b) ((__m256i)((a) > (b)))
#define _mm256_and_si256(a, b) ((a) & (b))
#define _mm256_andnot_si256(a, b) (~(a) & (b))
#define _mm256_castps_si256(a) ((__m256i)(a))
#define _mm256_castsi256_ps(a) ((__m256)(a))
#define _mm256_castsi256_si128(a) __builtin_shufflevector(a, a, 0, 1, 2, 3)
#define _mm256_extracti128_si256(a, upper) __builtin_shufflevector(a, a, 4, 5, 6, 7)
#define _mm256_cvtepi32_ps(a) __builtin_convertvector(a, __m256)
#define _mm256_cvttps_epi32(a) __builtin_convertvector(a, __m256i)
OP __m256i _mm256_cvtps_epi32(__m256 a) { both x = {.f = a}; for (int h = 0; h < 2; ++h) x.s32[h] = vcvtnq_s32_f32(x.f32[h]); return x.i; }
HALVES(__m256i, _mm256_min_epi32(__m256i a, __m256i b), i, s32, vminq_s32(x.s32[h], y.s32[h]))
HALVES(__m256i, _mm256_max_epi32(__m256i a, __m256i b), i, s32, vmaxq_s32(x.s32[h], y.s32[h]))
HALVES(__m256i, _mm256_min_epu8(__m256i a, __m256i b), i, u8, vminq_u8(x.u8[h], y.u8[h]))
HALVES(__m256i, _mm256_packs_epi32(__m256i a, __m256i b), i, s16, vcombine_s16(vqmovn_s32(x.s32[h]), vqmovn_s32(y.s32[h])))
HALVES(__m256i, _mm256_packus_epi16(__m256i a, __m256i b), i, u8, vcombine_u8(vqmovun_s16(x.s16[h]), vqmovun_s16(y.s16[h])))
// Adds the products of four bytes each to every sum. Every Apple chip can do that in one step, if both have a sign.
HALVES(__m256i, add_products(__m256i a, __m256i b, __m256i sum), i, s32, vdotq_s32(((both){.i = sum}).s32[h], x.s8[h], y.s8[h]))

// Four numbers.
OP __m128 _mm_loadu_ps(const float *p) { __m128 v; memcpy(&v, p, 16); return v; }
OP void _mm_storeu_ps(float *p, __m128 v) { memcpy(p, &v, 16); }
OP __m128 _mm_set1_ps(float x) { return (__m128){x, x, x, x}; }
OP __m128 _mm_setzero_ps(void) { return (__m128){0}; }
#define _mm_sub_ps(a, b) ((a) - (b))
#define _mm_div_ps(a, b) ((a) / (b))
#define _mm_min_ps(a, b) ((__m128)vminq_f32((float32x4_t)(a), (float32x4_t)(b)))
#define _mm_max_ps(a, b) ((__m128)vmaxq_f32((float32x4_t)(a), (float32x4_t)(b)))
#define _mm_min_ss _mm_min_ps
#define _mm_max_ss _mm_max_ps
#define _mm_cvtss_f32(a) ((a)[0])
#define _MM_SHUFFLE(d, c, b, a) ((d) << 6 | (c) << 4 | (b) << 2 | (a))
#define _mm_shuffle_ps(a, b, w) __builtin_shufflevector(a, b, (w) & 3, (w) >> 2 & 3, 4 + ((w) >> 4 & 3), 4 + ((w) >> 6 & 3))
#define _mm_movehl_ps(a, b) __builtin_shufflevector(a, b, 6, 7, 2, 3)
#define _MM_TRANSPOSE4_PS(a, b, c, d) do { \
    __m128 p = __builtin_shufflevector(a, b, 0, 4, 1, 5), q = __builtin_shufflevector(c, d, 0, 4, 1, 5); \
    __m128 r = __builtin_shufflevector(a, b, 2, 6, 3, 7), s = __builtin_shufflevector(c, d, 2, 6, 3, 7); \
    a = __builtin_shufflevector(p, q, 0, 1, 4, 5); b = __builtin_shufflevector(p, q, 2, 3, 6, 7); \
    c = __builtin_shufflevector(r, s, 0, 1, 4, 5); d = __builtin_shufflevector(r, s, 2, 3, 6, 7); } while (0)
OP __m128i _mm_set1_epi32(int32_t x) { return (__m128i){x, x, x, x}; }
OP __m128i _mm_set1_epi8(char x) { __m128i v; memset(&v, x, 16); return v; }
OP __m128i _mm_setzero_si128(void) { return (__m128i){0}; }
OP __m128i _mm_loadu_si128(const void *p) { __m128i v; memcpy(&v, p, 16); return v; }
OP void _mm_storeu_si128(void *p, __m128i v) { memcpy(p, &v, 16); }
OP void _mm_storel_epi64(void *p, __m128i v) { memcpy(p, &v, 8); }
#define _mm_cvtps_epi32(a) ((__m128i)vcvtnq_s32_f32((float32x4_t)(a)))
#define _mm_min_epi32(a, b) ((__m128i)vminq_s32((int32x4_t)(a), (int32x4_t)(b)))
#define _mm_max_epi32(a, b) ((__m128i)vmaxq_s32((int32x4_t)(a), (int32x4_t)(b)))
#define _mm_min_epu8(a, b) ((__m128i)vminq_u8((uint8x16_t)(a), (uint8x16_t)(b)))
#define _mm_packs_epi32(a, b) ((__m128i)vcombine_s16(vqmovn_s32((int32x4_t)(a)), vqmovn_s32((int32x4_t)(b))))
#define _mm_packus_epi16(a, b) ((__m128i)vcombine_u8(vqmovun_s16((int16x8_t)(a)), vqmovun_s16((int16x8_t)(b))))

// Numbers of half the size, which Ceva's code can also work with. Shushed never asks for it.
OP __m256 _mm256_cvtph_ps(__m128i a) { float16x8_t x = (float16x8_t)a; both r; r.f32[0] = vcvt_f32_f16(vget_low_f16(x)); r.f32[1] = vcvt_f32_f16(vget_high_f16(x)); return r.f; }
OP __m128i _mm256_cvtps_ph(__m256 a, int nearest) { (void)nearest; both x = {.f = a}; return (__m128i)vcombine_f16(vcvt_f16_f32(x.f32[0]), vcvt_f16_f32(x.f32[1])); }
OP uint16_t _cvtss_sh(float x, int nearest) { (void)nearest; __fp16 h = (__fp16)x; uint16_t bits; memcpy(&bits, &h, 2); return bits; }
