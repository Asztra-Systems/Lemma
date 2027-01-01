/* The symmetries of the Petersen graph, whose vertices are the pairs of five things. */
#include <nauty/nauty.h>
#include <stdio.h>

int main(void) {
    static DEFAULTOPTIONS_GRAPH(options);
    graph g[10];
    int lab[10], ptn[10], orbits[10], pair[10][2], count = 0;
    statsblk stats;
    options.getcanon = FALSE;
    options.writeautoms = FALSE;
    EMPTYGRAPH(g, 1, 10);
    for (int a = 0; a < 5; ++a)
        for (int b = a + 1; b < 5; ++b) pair[count][0] = a, pair[count++][1] = b;
    for (int one = 0; one < 10; ++one)
        for (int other = one + 1; other < 10; ++other)
            if (pair[one][0] != pair[other][0] && pair[one][0] != pair[other][1] && pair[one][1] != pair[other][0] &&
                pair[one][1] != pair[other][1])
                ADDONEEDGE(g, one, other, 1);
    densenauty(g, lab, ptn, orbits, &options, &stats, 1, 10, NULL);
    printf("symmetries %.0f orbits %d\n", stats.grpsize1, stats.numorbits);
    return stats.errstatus;
}
