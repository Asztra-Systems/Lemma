// Compares functions with those of libquadmath, which have twice as many digits. The compiler knows none of these numbers, so
// it cannot find the results itself.
#include <cerrno>
#include <cfenv>
#include <clocale>
#include <cmath>
#include <complex>
#include <cstdio>
#include <cstdlib>
#include <limits>
#include <quadmath.h>

static int wrong = 0;

static double volatile_of(double x) { volatile double hidden = x; return hidden; }

// A few units in the last place.
template <class T> void near(const char *name, T x, T is, __float128 right) {
    __float128 step = (__float128)std::nextafter(std::abs((T)right), (T)INFINITY) - std::abs((T)right);
    if (is == (T)right || fabsq(is - right) <= 6 * step) return;
    ++wrong;
    std::printf("%s(%.21Lg) is %.21Lg here and %.21Lg elsewhere\n", name, (long double)x, (long double)is, (long double)right);
}

#define BOTH(name) near(#name, x, std::name(x), name##q(x))
#define PARTS(name)                                                                                                        \
    near(#name ".re", x, std::name(z).real(), crealq(c##name##q(quad)));                                                   \
    near(#name ".im", x, std::name(z).imag(), cimagq(c##name##q(quad)))

template <class T> void all() {
    for (double at : {0.4, 3.14159265, 710.0, 21053343141., -1068966896., 1e22}) {
        volatile T hidden = at;
        T x = hidden, s, c;
        BOTH(sin); BOTH(cos); BOTH(tan); BOTH(floor); BOTH(cbrt);
        if constexpr (sizeof(T) == 4) sincosf(x, &s, &c);
        else if constexpr (sizeof(T) == 8) sincos(x, &s, &c);
        else sincosl(x, &s, &c);
        near("sincos.sin", x, s, sinq(x));
        near("sincos.cos", x, c, cosq(x));
        near("polar", x, std::polar((T)1, x).real(), cosq(x));
        near("fmod", x, std::fmod(x, (T)0.7), fmodq(x, (T)0.7));
    }
    for (double at : {0.001, 0.3, 0.999999, 1.0000001, 1.5, 2.0001, 9.0}) {
        volatile T hidden = at;
        T x = hidden, y = 7 - x;
        BOTH(exp); BOTH(log); BOTH(log2); BOTH(log1p); BOTH(expm1); BOTH(lgamma); BOTH(erf); BOTH(erfc); BOTH(asinh); BOTH(atan);
        near("lgamma", -x - 1, std::lgamma(-x - 1), lgammaq(-x - 1));
        if (x > 1) BOTH(acosh);
        if (x < 1) { BOTH(acos); BOTH(atanh); }
        near("pow", x, std::pow(x, y), powq(x, y));
        T much = x > 1.1 ? 30 : 2e6;
        near("pow", x, std::pow(x, much), powq(x, much));
        near("fma", x, std::fma(x, x, -x * x), fmaq(x, x, -x * x));
        std::complex<T> z(x, y / 1000);
        __complex128 quad;
        __real__ quad = z.real(), __imag__ quad = z.imag();
        PARTS(log); PARTS(asin); PARTS(acos); PARTS(atan); PARTS(asinh); PARTS(acosh); PARTS(atanh); PARTS(sqrt); PARTS(exp);
        PARTS(sin); PARTS(tanh);
    }
}

// Where one of these had a mistake of its own.
template <class T> void edges() {
    typedef std::numeric_limits<T> L;
    T unit = L::epsilon() / 2;
    for (T at : {(T)0.999999999836179442728L, 1 - unit, 1 - 8 * unit, 1 - std::ldexp((T)1, -13), 1 - std::ldexp((T)1, -33)}) {
        volatile T hidden = at;
        T x = hidden;
        BOTH(asin); BOTH(acos);
        near("asin", -x, std::asin(-x), asinq(-x));
    }
    volatile T thousand = 1000, half = 0.5f - unit / 2, more = 2.5f, odd = 1 / unit - 1, large = 1000, below = -57.999999999999972L;
    if (std::log10((T)thousand) != 3) ++wrong, std::puts("log10(1000)");
    for (int sign : {1, -1}) {
        T a = sign * half, b = sign * more, c = sign * odd;
        bool is_right = std::round(a) == 0 && std::lround(a) == 0 && std::llround(a) == 0 && std::round(b) == 3 * sign && std::lround(b) == 3 * sign
            && std::llround(b) == 3 * sign && std::round(c) == c;
        if (!is_right || std::signbit(std::round(a)) != (sign < 0)) ++wrong, std::printf("round %.21Lg\n", (long double)a);
    }
    T x = below;
    if (x != -58) BOTH(tgamma);
    if (sizeof(T) < 16 && std::tgamma((T)large) != L::infinity()) ++wrong, std::puts("tgamma(1000)");
    if (volatile T most = L::max(); std::tgamma((T)most) != L::infinity()) ++wrong, std::puts("tgamma of the largest number");
    for (T of : {L::denorm_min(), L::min(), L::max() / 2}) {
        volatile T hidden = of;
        x = hidden;
        near("hypot", x, std::hypot(x, x * (T)1.5), hypotq(x, x * (T)1.5));
        near("abs", x, std::abs(std::complex<T>(x, x)), hypotq(x, x));
    }
    // Complex numbers of which only one part is large, that are as large as they can be, on the unit circle, or on an axis.
    volatile T large_part = L::max_exponent * (T)0.36;
    std::complex<T> one((T)large_part, 1), other(1, (T)large_part);
    if (std::tanh(one).real() != 1 || std::tan(other).imag() != 1) ++wrong, std::puts("tanh(400 + i)");
    const std::complex<T> all[] = {{(T)-0.054, (T)-1.5387}, {L::max() * (T)-0.48, L::max() * (T)0.0039}, {L::max() * (T)0.0011, L::max() * (T)0.48},
        {(T)-0.974452532519824, (T)-0.224593548139079}, {(T)0.6, (T)0.8},
        {(T)1e-20, 1}, {-1, (T)3e-21}, {2, 0}, {(T)-1.0001, (T)-0.0}, {0, 2}, {(T)-0.0, -1000}, {L::max(), L::max()}, {std::sqrt(L::max()), 0}, {(T)-0.0, std::sqrt(L::max()) * 9}, {L::max_exponent * (T)0.32, (T)1.57079632679489661923L}, {1, 17}, {(T)-3e8, 1},
        {L::denorm_min(), L::denorm_min()}, {L::min() * (T)-0.003, L::min() * (T)0.0007}};
    for (volatile std::complex<T> hidden : all) {
        std::complex<T> z(const_cast<std::complex<T> &>(hidden)), turned(z.imag(), z.real());
        __complex128 quad;
        __real__ quad = x = z.real(), __imag__ quad = z.imag();
        PARTS(tanh); PARTS(asin); PARTS(acos); PARTS(asinh); PARTS(acosh); PARTS(log); PARTS(sqrt);
        near("tan", z.real(), std::tan(turned).imag(), crealq(ctanhq(quad)));
        PARTS(atan); PARTS(atanh);
        near("tan", z.imag(), std::tan(turned).real(), cimagq(ctanhq(quad)));
    }
}

// Where exp(x) is infinite, but the result or a part of it is not.
template <class T> void beyond() {
    for (double above : {0.6, 5.0}) for (double at : {0.0, 1e-9, 3.14159265, -1.5707963}) {
        volatile T hidden = at, large = std::log(std::numeric_limits<T>::max()) + (T)above;
        T x = hidden;
        std::complex<T> z((T)large, (T)hidden);
        __complex128 quad;
        __real__ quad = z.real(), __imag__ quad = z.imag();
        PARTS(exp); PARTS(sinh); PARTS(cosh);
        z = {(T)hidden, (T)large};
        __real__ quad = z.real(), __imag__ quad = z.imag();
        PARTS(sin); PARTS(cos);
    }
}

// Whoever wants to know between which two numbers a result is asks for other ways of rounding.
template <class T> void ways() {
    for (int way : {FE_UPWARD, FE_DOWNWARD, FE_TOWARDZERO}) {
        for (double at : {3.0, 9.4253042880316399987, 493550.48949716548668, 4.7121198497347354106, 270.176968208722314557, 1e-12, 1.0}) {
            volatile T hidden = at;
            T x = hidden, s, c;
            __complex128 quad;
            __real__ quad = x, __imag__ quad = (T)0.7;
            // The number comes from a place that the compiler has to look at again, or it would compute this somewhere else.
#define ROUNDED(name, value, right)                                                                                        \
    {                                                                                                                      \
        std::fesetround(way);                                                                                              \
        T x = hidden;                                                                                                      \
        std::complex<T> z(x, (T)0.7);                                                                                      \
        volatile T is = value;                                                                                             \
        std::fesetround(FE_TONEAREST);                                                                                     \
        near(name, x, (T)is, right);                                                                                       \
    }
            ROUNDED("sin", std::sin(x), sinq(x)); ROUNDED("cos", std::cos(x), cosq(x)); ROUNDED("tan", std::tan(x), tanq(x));
            ROUNDED("asinh", std::asinh(x), asinhq(x)); ROUNDED("log1p", std::log1p(x), log1pq(x)); ROUNDED("lgamma", std::lgamma(x), lgammaq(x));
            if (x < 34) ROUNDED("tgamma", std::tgamma(x), tgammaq(x));
            if (x <= 1) { ROUNDED("acos", std::acos(-x), acosq(-x)); ROUNDED("asin", std::asin(-x), asinq(-x)); }
            ROUNDED("tan", std::tan(z).real(), crealq(ctanq(quad))); ROUNDED("atan", std::atan(z).imag(), cimagq(catanq(quad)));
            if (x < 80) ROUNDED("exp", std::exp(z).imag(), cimagq(cexpq(quad)));
            if constexpr (sizeof(T) == 8) {
                std::fesetround(way);
                sincos(x, &s, &c);
                std::fesetround(FE_TONEAREST);
                near("sincos.sin", x, s, sinq(x)); near("sincos.cos", x, c, cosq(x));
            }
        }
    }
}

// Only C23 declares these.
#define TURNS(name) extern "C" float name##f(float); extern "C" double name(double); extern "C" long double name##l(long double);
TURNS(sinpi) TURNS(cospi) TURNS(tanpi)

#define TURN(name, x) (sizeof(x) == 4 ? name##f(x) : sizeof(x) == 8 ? name(x) : name##l(x))

// Nothing is wrong with an infinite number here, so nobody is told so.
template <class T> void quiet() {
    volatile T large = INFINITY, result;
    std::feclearexcept(FE_ALL_EXCEPT);
    result = std::round((T)large), result = std::lgamma(-(T)large);
    if (std::fetestexcept(FE_INVALID) || result != INFINITY) ++wrong, std::puts("round or lgamma says that infinity is invalid");
    volatile T none = NAN;
    result = TURN(sinpi, (T)none), result = TURN(cospi, (T)none), result = TURN(tanpi, (T)none);
    if (std::fetestexcept(FE_INVALID) || result == result) ++wrong, std::puts("half turns say that NaN is invalid");
}

// lgamma leaves the sign of the gamma function in a variable.
template <class T> void signs() {
    const struct { double at; int sign; } all[] = {{2.5, 1}, {0, 1}, {-0.0, -1}, {-0.5, -1}, {-1.5, 1}, {-5.998770953383246, 1}};
    for (auto [at, sign] : all) {
        volatile T hidden = at;
        T x = hidden, result = std::lgamma(x);
        near("lgamma", x, result, x == 0 ? HUGE_VALQ : lgammaq(x));
        if (signgam != sign) ++wrong, std::printf("the sign of gamma(%g) is %d\n", at, signgam);
    }
}

template <class T> void turns() {
    volatile T one = 1, three_halves = 1.5f, large = 4194303.5f;
    const T zeros[] = {(T)TURN(sinpi, one), (T)-TURN(sinpi, -one), (T)TURN(cospi, three_halves), (T)TURN(cospi, large), (T)-TURN(tanpi, one)};
    for (T zero : zeros) if (zero != 0 || std::signbit(zero)) ++wrong, std::printf("%Lg half turns\n", (long double)zero);
    if (TURN(tanpi, three_halves) != -INFINITY || TURN(sinpi, large) != -1 || TURN(cospi, one) != -1) ++wrong, std::puts("half turns");
    for (double at : {1e-30, 0.2, 0.499999, 0.8, 1.4, 1.999999, 1000.1}) {
        volatile T hidden = at;
        T x = hidden;
        __float128 angle = fmodq(x, 2) * 2 * asinq(1);
        near("sinpi", x, (T)TURN(sinpi, x), sinq(angle)); near("cospi", x, (T)TURN(cospi, x), cosq(angle));
        near("tanpi", -x, (T)TURN(tanpi, -x), -tanq(angle));
    }
}

template <class F> int error_of(F f) {
    errno = 0;
    volatile double result = f();
    (void)result;
    return errno;
}

int main() {
    all<float>();
    all<double>();
    all<long double>();
    edges<float>(), edges<double>(), edges<long double>();
    beyond<float>(), beyond<double>(), beyond<long double>();
    for (int way : {FE_DOWNWARD, FE_TONEAREST}) std::fesetround(way), turns<float>(), turns<double>(), turns<long double>();
    quiet<float>(), quiet<double>(), quiet<long double>();
    signs<float>(), signs<double>(), signs<long double>();
    ways<float>(), ways<double>(), ways<long double>();
    std::printf("%d %.17g\n", std::atof("6.3868951994287846219e+2") == 638.68951994287846219, std::tgamma(volatile_of(-171.5)));
    volatile double x = 21053343141, y = 1e22, z = 1.0000001, less = -1, half = 0.5, large = 1e300, none = 0, a = 507015380443629;
    std::printf("%.17g %.17g %.17g\n", std::sin(x), std::sin(y), std::pow(z, 1e9));
    volatile long double u = 0x8p-67L, v = 0x8.000000000001p-3L, w = 0x8.c531cc47f6a1p-3L;
    if (std::fma(u, v, w) != 0x8.c531cc47f6a1001p-3L) ++wrong, std::puts("fma of long double");
    std::fesetround(FE_DOWNWARD);
    volatile long double one = 1, left = std::fma(one, one, -one);
    std::fesetround(FE_TONEAREST);
    if (left != 0 || !std::signbit(left)) ++wrong, std::puts("fma of long double, if nothing is left");
    std::printf("%.17g\n", std::fma(a, 2662961425701075., -6.75081200179269659644e+29));
    int nan = error_of([&] { return std::pow(less, half); }) + error_of([&] { return std::log(less); });
    int infinite = error_of([&] { return std::pow(large, large); }) + error_of([&] { return std::pow(none, less); });
    std::printf("errors %d %d and %d\n", nan == 2 * EDOM, infinite == 2 * ERANGE, error_of([&] { return std::pow(z, half); }));
    std::setlocale(LC_ALL, "");
    std::printf("wrong %d in %s\n", wrong, std::setlocale(LC_ALL, nullptr));
}
