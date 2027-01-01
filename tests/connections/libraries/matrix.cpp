// Matrices of numbers with and without rounding.
#include <Eigen/Dense>
#include <boost/multiprecision/cpp_int.hpp>
#include <cmath>
#include <iostream>
#include <numbers>

using boost::multiprecision::cpp_rational;

namespace Eigen {
template <> struct NumTraits<cpp_rational> : GenericNumTraits<cpp_rational> {
    using Real = cpp_rational;
    using NonInteger = cpp_rational;
    using Literal = cpp_rational;
    using Nested = cpp_rational;
    enum { IsComplex = 0, IsInteger = 0, IsSigned = 1, RequireInitialization = 1, ReadCost = 9, AddCost = 9, MulCost = 9 };
    static Real epsilon() { return 0; }
    static Real dummy_precision() { return 0; }
};
}

int main() {
    // The eigenvalues of a path with n vertices are 2 cos(pi k / (n + 1)).
    const int n = 40;
    Eigen::MatrixXd path = Eigen::MatrixXd::Zero(n, n);
    for (int at = 0; at + 1 < n; ++at) path(at, at + 1) = path(at + 1, at) = 1;
    auto values = Eigen::SelfAdjointEigenSolver<Eigen::MatrixXd>(path).eigenvalues();
    double worst = 0;
    for (int k = 1; k <= n; ++k) worst = std::max(worst, std::abs(values(n - k) - 2 * std::cos(std::numbers::pi * k / (n + 1))));
    std::cout << "path " << (worst < 1e-12 ? "right" : "wrong") << "\n";

    // The inverse of a Hilbert matrix has nothing but integers. With rounding it would not even be near.
    using Exact = Eigen::Matrix<cpp_rational, Eigen::Dynamic, Eigen::Dynamic>;
    Exact hilbert(12, 12);
    for (int row = 0; row < 12; ++row)
        for (int column = 0; column < 12; ++column) hilbert(row, column) = cpp_rational(1, row + column + 1);
    Exact inverse = hilbert.fullPivLu().inverse();
    bool is_whole = true;
    for (int at = 0; at < 144; ++at) is_whole &= denominator(inverse(at / 12, at % 12)) == 1;
    std::cout << "hilbert " << is_whole << " " << inverse(11, 11) << " " << (hilbert * inverse == Exact::Identity(12, 12)) << "\n";
}
