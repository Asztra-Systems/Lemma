// The compiler reads this before every C++ source that is to be checked. Without it, the library of w64devkit ends a program at a
// wrong index of a string or an empty optional and says nothing. See checks.cpp.
#ifdef __cplusplus
#include <bits/c++config.h>
extern "C" __attribute__((noreturn, cold)) void lemma_not_so(const char *file, int line, const char *condition) noexcept;
// The library calls this itself in some headers, and only declares it where it has words of its own.
#ifndef _GLIBCXX_VERBOSE_ASSERT
namespace std {
[[noreturn]] inline void __glibcxx_assert_fail(const char *file, int line, const char *function, const char *condition) noexcept {
    lemma_not_so(file ? file : function, line, condition ? condition : "a place that cannot be reached");
}
}
#endif
#undef _GLIBCXX_ASSERT_FAIL
#define _GLIBCXX_ASSERT_FAIL(condition) lemma_not_so(__FILE__, __LINE__, #condition)
#endif
