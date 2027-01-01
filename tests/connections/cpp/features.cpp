#include "graph.hpp"

#include <algorithm>
#include <atomic>
#include <bit>
#include <bitset>
#include <chrono>
#include <cmath>
#include <complex>
#include <filesystem>
#include <format>
#include <fstream>
#include <iostream>
#include <map>
#include <numeric>
#include <random>
#include <ranges>
#include <regex>
#include <span>
#include <thread>
#include <vector>

extern "C" unsigned long long twice(unsigned long long);

// Numbers of 128 bits, beside those of the standard library.
using namespace std::literals;
static_assert(1.5Q + 1.5Q == 3.0Q && 1h == 60min && 90s > 1min && (2.0i).imag() == 2);

__int128 factorial(int n) { return n ? n * factorial(n - 1) : 1; }

std::string digits(__int128 number) {
    std::string text;
    for (; number; number /= 10) text += char('0' + int(number % 10));
    std::ranges::reverse(text);
    return text;
}

int main(int count, char **) {
    // Exact numbers beyond 64 bits.
    std::cout << "30! = " << digits(factorial(30)) << "\n";
    // The Petersen graph has no triangle, girth 5 and 12 cycles of length 5.
    Graph petersen(10);
    for (int i = 0; i < 5; ++i) {
        petersen.join(i, (i + 1) % 5);
        petersen.join(i, i + 5);
        petersen.join(i + 5, (i + 2) % 5 + 5);
    }
    std::cout << "petersen " << petersen.edges() << " " << petersen.cycles(3) << " " << petersen.cycles(5) << "\n";
    // Threads, atomics and OpenMP do the same sum.
    std::atomic<long long> sum = 0;
    {
        std::vector<std::jthread> threads;
        for (int part = 0; part < 2; ++part)
            threads.emplace_back([&, part] { for (long long n = part; n < 100'000; n += 2) sum += n; });
    }
    long long same = 0;
#pragma omp parallel for reduction(+ : same)
    for (long long n = 0; n < 100'000; ++n) same += n;
    std::cout << "sums " << sum << " " << same << " processors " << std::thread::hardware_concurrency() << "\n";
    // Dynamic programming: the partitions of 100.
    std::vector<unsigned long long> ways(101);
    ways[0] = 1;
    for (int part = 1; part <= 100; ++part)
        for (int n = part; n <= 100; ++n) ways[n] += ways[n - part];
    std::cout << std::format("p(100) = {} popcount {} C {}\n", ways[100], std::popcount(0xffu), twice(21));
    std::mt19937_64 random(5489);
    random.discard(9'999);
    std::cout << "mt " << random() << " regex " << std::regex_match("K_3,3", std::regex("K_[0-9],[0-9]")) << " zeta "
              << std::riemann_zeta(2.0) << "\n";
    std::cout << "arguments " << count << " files "
              << std::distance(std::filesystem::directory_iterator("."), std::filesystem::directory_iterator()) << "\n";
    std::ofstream("left.txt") << "a\nb\n";
    std::cout << "bytes " << std::filesystem::file_size("left.txt") << "\n";
}
