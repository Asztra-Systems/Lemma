// What `-fsanitize=undefined` calls. This GCC comes without a library for that. Each of these gets a record that begins with
// the place in the source, and none of them returns.
#include <cstdio>
#include <cstdlib>
#include <unistd.h>

// See start.cpp.
extern "C" void lemma_alone(void);

struct Place {
    const char *file;
    unsigned line, column;
};

[[noreturn]] static void stop(const Place *at, const char *what) {
    lemma_alone();
    std::fflush(nullptr);
    std::fprintf(stderr, "%s:%u:%u: %s\n", at->file ? at->file : "?", at->line, at->column, what);
    std::fflush(stderr);
    _exit(3);
}

#define ONE(name, what)                                                                                                    \
    extern "C" void __ubsan_handle_##name(const Place *at, ...) { stop(at, what); }                                        \
    extern "C" void __ubsan_handle_##name##_abort(const Place *at, ...) { stop(at, what); }

ONE(add_overflow, "signed integer overflow in an addition")
ONE(sub_overflow, "signed integer overflow in a subtraction")
ONE(mul_overflow, "signed integer overflow in a multiplication")
ONE(negate_overflow, "signed integer overflow in a negation")
ONE(divrem_overflow, "division by zero, or its result does not fit")
ONE(shift_out_of_bounds, "shift by too much, or of a value that does not fit")
ONE(out_of_bounds, "index outside of an array")
ONE(type_mismatch_v1, "null pointer, or one that is not aligned, or not enough room for this type")
ONE(alignment_assumption, "pointer that is not aligned as promised")
ONE(pointer_overflow, "pointer outside of its object")
ONE(vla_bound_not_positive, "array of no positive length")
ONE(load_invalid_value, "a value that its type does not have")
ONE(float_cast_overflow, "a floating-point value does not fit the integer type")
ONE(nonnull_arg, "null pointer as an argument that must not be null")
ONE(invalid_builtin, "argument of zero for a count of leading or trailing zeros")

// This one is told the place on its own, and its record is about something else.
extern "C" void __ubsan_handle_nonnull_return_v1(const void *, const Place *at) { stop(at, "null pointer as a result that must not be null"); }
extern "C" void __ubsan_handle_nonnull_return_v1_abort(const void *, const Place *at) { stop(at, "null pointer as a result that must not be null"); }

// What the C++ library checks itself, see checked.h. The place is one in the library, because nobody has told it any other.
extern "C" [[noreturn]] void lemma_not_so(const char *file, int line, const char *condition) noexcept {
    lemma_alone();
    std::fflush(nullptr);
    std::fprintf(stderr, "%s:%d: the C++ library was used in a way that it does not allow, this is not so: %s\n", file, line, condition);
    std::fflush(stderr);
    _exit(3);
}

// GCC knows only one name for each of these, because nobody could go on after them.
extern "C" void __ubsan_handle_builtin_unreachable(const Place *at, ...) { stop(at, "a place that cannot be reached was reached"); }
extern "C" void __ubsan_handle_missing_return(const Place *at, ...) { stop(at, "a function ended without a value"); }
