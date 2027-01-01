// Geometry without rounding.
#include <CGAL/Exact_predicates_exact_constructions_kernel.h>
#include <CGAL/convex_hull_2.h>
#include <boost/graph/adjacency_list.hpp>
#include <boost/graph/boyer_myrvold_planar_test.hpp>
#include <iostream>
#include <vector>

using Kernel = CGAL::Exact_predicates_exact_constructions_kernel;

bool is_planar(int n) {
    boost::adjacency_list<boost::vecS, boost::vecS, boost::undirectedS> all(n);
    for (int one = 0; one < n; ++one)
        for (int other = 0; other < one; ++other) add_edge(one, other, all);
    return boost::boyer_myrvold_planarity_test(all);
}

int main() {
    std::vector<Kernel::Point_2> points, hull;
    // All of these lie on one line, but for the last one, and by so little that a double cannot tell.
    for (int at = 0; at < 9; ++at) points.emplace_back(Kernel::FT(at) / 3, Kernel::FT(at) / 7);
    Kernel::FT little = 1;
    for (int at = 0; at < 90; ++at) little /= 2;
    points.emplace_back(Kernel::FT(1), Kernel::FT(3) / 7 + little);
    CGAL::convex_hull_2(points.begin(), points.end(), std::back_inserter(hull));
    std::cout << "hull " << hull.size() << " planar " << is_planar(4) << is_planar(5) << "\n";
}
