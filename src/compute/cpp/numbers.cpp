// The mathematical functions of these compilers that are wrong for some numbers or lose many digits. Some of them know pi to
// 66 bits and no more, for example, so not one digit of sin(1e22) would be right. double and float come from ucrtbase.dll here,
// which is a part of Windows and which Python uses as well, and long double from libquadmath, which has far more digits. exp and
// log were not wrong. They are here because these are faster and give the same as in Python.
#include <errno.h>
#include <quadmath.h>
#include <stdlib.h>

// See start.cpp.
extern "C" void *lemma_of_windows(const char *name);
extern "C" [[noreturn]] void lemma_abort(void);
extern "C" [[noreturn]] void lemma_assert(const char *condition, const char *file, unsigned line);
extern "C" char *lemma_setlocale(int category, const char *name);
extern "C" int signgam;

namespace {

template <class T> T told(T result, bool is_number, bool is_finite) {
    if (__builtin_isnan(result) && is_number) errno = EDOM;
    if (__builtin_isinf(result) && is_finite) errno = ERANGE;
    return result;
}

template <class T> T told(T result, T x) { return told(result, !__builtin_isnan(x), __builtin_isfinite(x)); }

template <class T> T told(T result, T x, T y) {
    return told(result, !__builtin_isunordered(x, y), __builtin_isfinite(x) && __builtin_isfinite(y));
}

// It goes on below zero with -1, and -0 is there already.
template <class T> int sign_of_gamma(T x) {
    if (!__builtin_signbit(x) || !__builtin_isfinite(x)) return 1;
    return x == 0 || __builtin_fmodl(__builtin_floorl(x), 2) != 0 ? -1 : 1;
}

// A program can ask for results that are rounded up or down. Some functions of Windows then lose half of their digits or even
// the sign, so they get the usual way, as they do on Linux.
struct Nearest {
    static constexpr unsigned WAY = 0x6000;
    const unsigned before = __builtin_ia32_stmxcsr();
    Nearest() { if (before & WAY) __builtin_ia32_ldmxcsr(before & ~WAY); }
    ~Nearest() { if (before & WAY) __builtin_ia32_ldmxcsr(__builtin_ia32_stmxcsr() | (before & WAY)); }
};

// Whoever adds 0.5 and cuts off gets 1 for the number just below 0.5.
template <class T> T rounded(T x) {
    if (!__builtin_isfinite(x)) return x;
    const T whole = sizeof(T) > 8 ? __builtin_truncl(x) : __builtin_trunc(x);
    return x - whole >= 0.5f ? whole + 1 : x - whole <= -0.5f ? whole - 1 : whole;
}

// The real part of the logarithm. What is left of it next to 0 needs more digits than a double has. The larger part comes first,
// because if the other one is tiny, nothing of its square would be left beside the 1.
inline double logarithm_of_size(double x, double y, double about) {
    x = __builtin_fabs(x), y = __builtin_fabs(y);
    __float128 a = x > y ? x : y, b = x > y ? y : x;
    return __builtin_fabs(about) < 0.1 ? __builtin_log1p((a - 1) * (a + 1) + b * b) / 2 : about;
}

// Those of C23, which count in half turns. Whole turns are taken away without a rest, so what has to be exactly 0 is that.
const __float128 PI = 3.141592653589793116 + (__float128)1.2246467991473531772e-16;

inline __float128 sinpiq(__float128 x) {
    const __float128 rest = fmodq(fabsq(x), 2);
    const __float128 result = sinq(PI * (rest <= 0.5 ? rest : rest < 1.5 ? 1 - rest : rest - 2));
    return signbitq(x) ? -result : result;
}

inline __float128 cospiq(__float128 x) {
    const __float128 rest = fmodq(fabsq(x), 2);
    return sinq(PI * (rest <= 1 ? 0.5 - rest : rest - 1.5));
}

inline __float128 tanpiq(__float128 x) { return sinpiq(x) / cospiq(x); }

} // namespace

#define WINDOWS(name, type) static const auto name = reinterpret_cast<type>(lemma_of_windows(#name))
#define DOUBLE(name)                                                                                                       \
    extern "C" double name(double x) { WINDOWS(name, double (*)(double)); return told(name(x), x); }
#define NEAREST(name)                                                                                                      \
    extern "C" double name(double x) { WINDOWS(name, double (*)(double)); Nearest way; return told(name(x), x); }
#define FLOAT(name)                                                                                                        \
    extern "C" double name(double x);                                                                                      \
    extern "C" float name##f(float x) { return told<float>(name(x), x); }
#define LONG(name) extern "C" long double name##l(long double x) { return told<long double>(name##q(x), x); }
// If results are rounded down, 1 - 1 is -0.
#define TURNS(name, end, type)                                                                                             \
    extern "C" type name##end(type x) { Nearest way; return __builtin_isnan(x) ? x : told<type>(name##q(x), x); }
#define SINCOS(end, type)                                                                                                  \
    extern "C" void sincos##end(type x, type *s, type *c) {                                                                \
        WINDOWS(sin, double (*)(double)); WINDOWS(cos, double (*)(double)); Nearest way; *s = sin(x), *c = cos(x); }
#define SINCOSL                                                                                                            \
    extern "C" void sincosl(long double x, long double *s, long double *c) { __float128 a, b; sincosq(x, &a, &b); *s = a, *c = b; }
#define POW                                                                                                                \
    extern "C" double pow(double x, double y) { WINDOWS(pow, double (*)(double, double)); return told(pow(x, y), x, y); }
#define POWL                                                                                                               \
    extern "C" long double powl(long double x, long double y) { return told<long double>(powq(x, y), x, y); }
#define HYPOTL                                                                                                             \
    extern "C" long double hypotl(long double x, long double y) { return told<long double>(hypotq(x, y), x, y); }
#define FMA(name, type)                                                                                                    \
    extern "C" type name(type x, type y, type z) { WINDOWS(name, type (*)(type, type, type)); return name(x, y, z); }
// Rounding to 113 bits and then to 64 is not always the same as rounding once. So the first time the rest is cut off, and the
// last bit says that there was one. Which 0 it is if nothing is left depends on the way of rounding.
#define FMAL                                                                                                               \
    extern "C" long double fmal(long double x, long double y, long double z) {                                             \
        const unsigned before = __builtin_ia32_stmxcsr();                                                                  \
        __builtin_ia32_ldmxcsr((before | 0x6000) & ~0x3fu);                                                                \
        union { __float128 number; unsigned long long half[2]; } sum = {fmaq(x, y, z)};                                    \
        const unsigned after = __builtin_ia32_stmxcsr() & 0x3f;                                                            \
        __builtin_ia32_ldmxcsr(before | after);                                                                            \
        if (sum.number == 0) return fmaq(x, y, z);                                                                         \
        if (after & 0x20 && finiteq(sum.number)) sum.half[0] |= 1;                                                         \
        return sum.number; }
#define ROUND(name, type, result) extern "C" result name(type x) { return rounded(x); }
// From about -40 downwards, the one of Windows is wrong just above and below whole numbers.
#define TGAMMA                                                                                                             \
    extern "C" double tgamma(double x) {                                                                                   \
        WINDOWS(tgamma, double (*)(double)); Nearest way; return told<double>(x < -30 ? tgammaq(x) : tgamma(x), x); }
// The one of Windows is right except below zero.
#define LGAMMA                                                                                                             \
    extern "C" double lgamma(double x) {                                                                                   \
        WINDOWS(lgamma, double (*)(double)); Nearest way;                                                                  \
        signgam = sign_of_gamma(x);                                                                                        \
        return told<double>(x < 0 ? lgammaq(x) : lgamma(x), x);                                                            \
    }
#define LGAMMAL                                                                                                            \
    extern "C" long double lgammal(long double x) { signgam = sign_of_gamma(x); return told<long double>(lgammaq(x), x); }
// Those of Windows are wrong for some numbers. Each line below says for which, and these come from libquadmath, which takes longer.
#define COMPLEX(name, is_wrong)                                                                                            \
    extern "C" _Complex double name(_Complex double z) {                                                                   \
        WINDOWS(name, _Complex double (*)(_Complex double)); Nearest way;                                                  \
        [[maybe_unused]] const double x = __builtin_fabs(__real__ z), y = __builtin_fabs(__imag__ z);                      \
        return is_wrong ? (_Complex double)name##q(z) : name(z); }
// Here the sign can be wrong, for atanh from 3e153 on.
#define LARGE (x > 1e150 || y > 1e150)
#define CLOG                                                                                                               \
    extern "C" _Complex double clog(_Complex double z) {                                                                   \
        WINDOWS(clog, _Complex double (*)(_Complex double)); Nearest way;                                                  \
        _Complex double result = clog(z);                                                                                  \
        __real__ result = logarithm_of_size(__real__ z, __imag__ z, __real__ result);                                      \
        return result; }
#define FLOAT_COMPLEX(name)                                                                                                \
    extern "C" _Complex double name(_Complex double z);                                                                    \
    extern "C" _Complex float name##f(_Complex float z) { return name(z); }
#define LONG_COMPLEX(name) extern "C" _Complex long double name##l(_Complex long double z) { return name##q(z); }

// The compiler for libraries has these from ucrtbase.dll anyway.
#ifdef _UCRT
#define PLAIN(...)
#else
#define PLAIN(...) __VA_ARGS__
#endif

// Lemma makes an object of each line below, so a program gets nothing but what it calls. There is one function in each, so that
// what a program defines itself counts and nothing else goes with it.
NEAREST(sin)
NEAREST(cos)
NEAREST(tan)
SINCOS(, double)
SINCOS(f, float)
PLAIN(DOUBLE(exp))
PLAIN(DOUBLE(log))
PLAIN(POW)
PLAIN(FMA(fma, double))
PLAIN(FMA(fmaf, float))
PLAIN(ROUND(round, double, double))
PLAIN(ROUND(roundf, float, float))
PLAIN(ROUND(lround, double, long))
PLAIN(ROUND(lroundf, float, long))
PLAIN(ROUND(llround, double, long long))
PLAIN(ROUND(llroundf, float, long long))
PLAIN(DOUBLE(acosh))
TGAMMA
LGAMMA
FLOAT(acos)
FLOAT(acosh)
FLOAT(asinh)
FLOAT(log1p)
FLOAT(erf)
FLOAT(erfc)
FLOAT(tgamma)
FLOAT(lgamma)
LONG(sin)
LONG(cos)
LONG(tan)
SINCOSL
POWL
HYPOTL
FMAL
ROUND(roundl, long double, long double)
ROUND(lroundl, long double, long)
ROUND(llroundl, long double, long long)
LONG(asin)
LONG(acos)
LONG(acosh)
LONG(log10)
LONG(erf)
LONG(erfc)
LONG(tgamma)
LGAMMAL
TURNS(sinpi, , double)
TURNS(sinpi, f, float)
TURNS(sinpi, l, long double)
TURNS(cospi, , double)
TURNS(cospi, f, float)
TURNS(cospi, l, long double)
TURNS(tanpi, , double)
TURNS(tanpi, f, float)
TURNS(tanpi, l, long double)
CLOG
COMPLEX(cacos, LARGE)
COMPLEX(cacosh, LARGE)
// asin(2) has two parts, although 2 has only one.
COMPLEX(casin, LARGE || y == 0)
COMPLEX(casinh, LARGE || x == 0)
// Next to a part of 1 or -1, the smaller one gets less and less digits the larger the other one is.
COMPLEX(catan, LARGE || y == 1)
COMPLEX(catanh, LARGE || x == 1)
// The smaller part would be 0 although it is not.
COMPLEX(ctan, y > 300)
COMPLEX(ctanh, x > 300)
COMPLEX(csqrt, false)
// Here exp(x) alone is infinite, and then so is what would fit, or 0 times that is not a number.
COMPLEX(cexp, x > 700)
COMPLEX(csin, y > 700)
COMPLEX(ccos, y > 700)
COMPLEX(csinh, x > 700)
COMPLEX(ccosh, x > 700)
FLOAT_COMPLEX(clog)
FLOAT_COMPLEX(cacos)
FLOAT_COMPLEX(cacosh)
FLOAT_COMPLEX(casin)
FLOAT_COMPLEX(casinh)
FLOAT_COMPLEX(catan)
FLOAT_COMPLEX(catanh)
FLOAT_COMPLEX(ctan)
FLOAT_COMPLEX(ctanh)
FLOAT_COMPLEX(csqrt)
FLOAT_COMPLEX(cexp)
FLOAT_COMPLEX(csin)
FLOAT_COMPLEX(ccos)
FLOAT_COMPLEX(csinh)
FLOAT_COMPLEX(ccosh)
LONG_COMPLEX(clog)
LONG_COMPLEX(cacos)
LONG_COMPLEX(cacosh)
LONG_COMPLEX(casin)
LONG_COMPLEX(casinh)
LONG_COMPLEX(catan)
LONG_COMPLEX(catanh)
LONG_COMPLEX(ctan)
LONG_COMPLEX(ctanh)
LONG_COMPLEX(csqrt)
LONG_COMPLEX(cexp)
LONG_COMPLEX(csin)
LONG_COMPLEX(ccos)
LONG_COMPLEX(csinh)
LONG_COMPLEX(ccosh)
// The one of Windows is not always the nearest double.
extern "C" double atof(const char *text) { return strtod(text, nullptr); }
// A program can have one of these itself.
extern "C" void abort(void) { lemma_abort(); }
extern "C" void _assert(const char *condition, const char *file, unsigned line) { lemma_assert(condition, file, line); }
extern "C" char *setlocale(int category, const char *name) { return lemma_setlocale(category, name); }
