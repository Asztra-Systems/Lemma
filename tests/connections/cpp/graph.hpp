#pragma once
#include <bit>
#include <cstdint>
#include <vector>

// Up to 64 vertices, a row of bits for each.
class Graph {
    std::vector<std::uint64_t> rows;

    std::int64_t walks(int at, int start, std::uint64_t seen, int left) const {
        if (left == 0) return rows[at] >> start & 1;
        std::int64_t found = 0;
        for (std::uint64_t next = rows[at] & ~seen; next; next &= next - 1) {
            int to = std::countr_zero(next);
            if (to > start) found += walks(to, start, seen | 1ull << to, left - 1);
        }
        return found;
    }

  public:
    explicit Graph(int size) : rows(size) {}
    void join(int a, int b) { rows[a] |= 1ull << b, rows[b] |= 1ull << a; }
    int edges() const {
        int ends = 0;
        for (auto row : rows) ends += std::popcount(row);
        return ends / 2;
    }
    // Each cycle is found once in each direction from its smallest vertex.
    std::int64_t cycles(int length) const {
        std::int64_t found = 0;
        for (int start = 0; start < int(rows.size()); ++start) found += walks(start, start, 1ull << start, length - 1);
        return found / 2;
    }
};
