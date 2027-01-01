// Numbers without rounding, in three libraries that build on each other.
#include <gmpxx.h>
#include <iostream>
#include <mpfr.h>
#include <flint/fmpz.h>
#include <flint/fmpz_mat.h>
#include <flint/fmpz_poly.h>
#include <flint/fmpz_poly_factor.h>
#include <string>

int main() {
    mpz_class product = 1;
    for (int n = 2; n <= 1000; ++n) product *= n;
    long long sum = 0;
    for (char digit : product.get_str()) sum += digit - '0';
    std::cout << "digits of 1000! " << product.get_str().size() << " sum " << sum << "\n";
    mpq_class harmonic = 0;
    for (int n = 1; n <= 30; ++n) harmonic += mpq_class(1, n);
    std::cout << "H(30) = " << harmonic << "\n";

    mpfr_t pi;
    mpfr_init2(pi, 256);
    mpfr_const_pi(pi, MPFR_RNDN);
    char text[80];
    mpfr_snprintf(text, sizeof text, "%.60Rf", pi);
    std::cout << "pi = " << text << "\n";
    mpfr_clear(pi);

    fmpz_poly_t poly;
    fmpz_poly_init(poly);
    fmpz_poly_set_coeff_si(poly, 105, 1);
    fmpz_poly_set_coeff_si(poly, 0, -1);
    fmpz_poly_factor_t factors;
    fmpz_poly_factor_init(factors);
    fmpz_poly_factor(factors, poly);
    std::cout << "factors of x^105 - 1: " << factors->num << "\n";
    fmpz_poly_factor_clear(factors);
    fmpz_poly_clear(poly);

    // 2 I + J has the determinant 2^(n-1) (n + 2).
    fmpz_mat_t all;
    fmpz_mat_init(all, 60, 60);
    for (int row = 0; row < 60; ++row)
        for (int column = 0; column < 60; ++column) fmpz_set_si(fmpz_mat_entry(all, row, column), row == column ? 3 : 1);
    fmpz_t det;
    fmpz_init(det);
    fmpz_mat_det(det, all);
    mpz_class expected = (mpz_class(1) << 59) * 62, found;
    fmpz_get_mpz(found.get_mpz_t(), det);
    std::cout << "det " << found << " " << (found == expected ? "right" : "wrong") << "\n";
    fmpz_clear(det);
    fmpz_mat_clear(all);
}
