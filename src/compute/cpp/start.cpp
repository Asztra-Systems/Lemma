// Linked into every program that Lemma compiles. A crash says what it was, what was printed is not lost if a program gives up by
// itself, files have exactly the bytes that a program writes, and whoever asks how many processors there are hears of those that
// it may use.
#include <atomic>
#include <cassert>
#include <clocale>
#include <csignal>
#include <cstdio>
#include <cstdlib>
#include <cxxabi.h>
#include <exception>
#include <fcntl.h>
#include <io.h>
#include <typeinfo>
#include <windows.h>

// The linker puts this in the place of the one of the library, see cpp.rs.
extern "C" int __wrap_pthread_num_processors_np(void) { return 2; }

// A function of the C library that belongs to Windows, see numbers.cpp.
extern "C" void *lemma_of_windows(const char *name) {
    static const HMODULE library = LoadLibraryExA("ucrtbase.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
    return reinterpret_cast<void *>(GetProcAddress(library, name));
}

// What a number looks like must not depend on the country that somebody has chosen in Windows, so an empty name means "C" here.
// This is what a program gets as setlocale, if it does not define one itself. The same goes for abort and _assert below. The
// libraries of the compiler call these through the pointers, as they would with functions of a DLL.
extern "C" char *lemma_setlocale(int category, const char *name) {
#ifdef _UCRT
    static const HMODULE library = GetModuleHandleA("ucrtbase.dll");
#else
    static const HMODULE library = GetModuleHandleA("msvcrt.dll");
#endif
    static const auto real = reinterpret_cast<decltype(&setlocale)>(reinterpret_cast<void *>(GetProcAddress(library, "setlocale")));
    return real(category, name && !*name ? "C" : name);
}
extern "C" {
decltype(&setlocale) __imp_setlocale = lemma_setlocale;
}

static void say(const char *text) {
    DWORD written;
    WriteFile(GetStdHandle(STD_ERROR_HANDLE), text, lstrlenA(text), &written, nullptr);
}

// The first thread that has to end the program says why. Any other one waits until that is done. If the first one comes by here
// again, saying it has failed. It can also wait for something that this one holds, such as the lock of stdout, so nobody waits
// for ever.
extern "C" void lemma_alone(void) {
    static std::atomic<DWORD> first = 0;
    DWORD known = 0;
    if (first.compare_exchange_strong(known, GetCurrentThreadId())) return;
    if (known != GetCurrentThreadId()) {
        Sleep(5000);
        say("ended by two threads at once, so some of what it has printed can be missing\n");
    }
    _exit(3);
}

namespace {

// Nothing in here may need the heap or a lock: the program can have stopped in the middle of anything.
LONG WINAPI crashed(EXCEPTION_POINTERS *at) {
    DWORD code = at->ExceptionRecord->ExceptionCode;
    // A C++ exception that nobody catches comes by here in every thread but the first. If it may go on, it ends in `ended`.
    if ((code & 0x20ffffff) == 0x20474343 && !(at->ExceptionRecord->ExceptionFlags & EXCEPTION_NONCONTINUABLE)) {
        return EXCEPTION_CONTINUE_EXECUTION;
    }
    switch (code) {
    case EXCEPTION_ACCESS_VIOLATION: say("crashed: access violation\n"); break;
    case EXCEPTION_STACK_OVERFLOW: say("crashed: stack overflow\n"); break;
    case EXCEPTION_INT_DIVIDE_BY_ZERO: say("crashed: integer division by zero\n"); break;
    case EXCEPTION_INT_OVERFLOW: say("crashed: the result of an integer division does not fit\n"); break;
    case EXCEPTION_ILLEGAL_INSTRUCTION: say("crashed: a trap, or an instruction that this processor does not have\n"); break;
    default: say("crashed\n");
    }
    TerminateProcess(GetCurrentProcess(), code);
    return EXCEPTION_EXECUTE_HANDLER;
}

[[noreturn]] void ended() {
    lemma_alone();
    std::fflush(nullptr);
    if (std::type_info *type = abi::__cxa_current_exception_type()) {
        int status;
        char *name = abi::__cxa_demangle(type->name(), nullptr, nullptr, &status);
        std::fprintf(stderr, "ended by an exception that nobody has caught: %s\n", name ? name : type->name());
        try {
            throw;
        } catch (const std::exception &error) {
            std::fprintf(stderr, "what(): %s\n", error.what());
        } catch (...) {
        }
    } else {
        std::fputs("ended by std::terminate\n", stderr);
    }
    std::fflush(stderr);
    _exit(3);
}

// One of the two C libraries would take abort() for a crash and lose what was printed.
[[noreturn]] void given_up(int) {
    lemma_alone();
    std::fflush(nullptr);
    say("ended by abort()\n");
    _exit(3);
}

// Before anything of the program and of the libraries that it uses.
__attribute__((constructor(101))) void start() {
    // Otherwise Windows takes a second or two to look into a crash.
    SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX);
    SetUnhandledExceptionFilter(crashed);
    std::set_terminate(ended);
    std::signal(SIGABRT, given_up);
    _putenv("OMP_NUM_THREADS=2");
    // A library can have brought another OpenMP with it, which has looked for that before anything in here could run.
    if (HMODULE other = GetModuleHandleA("libgomp-1.dll")) {
        auto set = reinterpret_cast<void (*)(int)>(reinterpret_cast<void *>(GetProcAddress(other, "omp_set_num_threads")));
        if (set) set(2);
    }
    // Nothing turns a line feed into two characters, or takes a character for the end of a file.
    _fmode = _O_BINARY;
    for (int file = 0; file < 3; ++file) _setmode(file, _O_BINARY);
}

} // namespace

// The C libraries forget this handler as soon as they have called it. Then a second thread that gives up would end the program
// before the first one has said anything, so a program comes by here instead.
extern "C" [[noreturn]] void lemma_abort(void) {
    if (auto handler = std::signal(SIGABRT, given_up); handler != given_up && handler != SIG_DFL) {
        std::signal(SIGABRT, handler);
        std::raise(SIGABRT);
    }
    given_up(SIGABRT);
}
extern "C" [[noreturn]] void lemma_assert(const char *condition, const char *file, unsigned line) {
    char text[1000];
    std::snprintf(text, sizeof text, "Assertion failed: %s, file %s, line %u\n", condition, file, line);
    say(text);
    lemma_abort();
}
extern "C" {
decltype(&abort) __imp_abort = lemma_abort;
decltype(&_assert) __imp__assert = lemma_assert;
}
