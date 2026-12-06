// thumbdiff <w> <h> <reference.rgb> <frame.rgb>...: for each frame, two shares of pixels (0..1)
// whose largest channel differs by more than 32 levels: from the reference, and from the frame
// before it (nan for the first).
#include <stdio.h>
#include <stdlib.h>
static unsigned char *load(const char *p, size_t n) {
    FILE *f = fopen(p, "rb"); if (!f) return NULL;
    unsigned char *b = malloc(n); size_t got = fread(b, 1, n, f); fclose(f);
    if (got != n) { free(b); return NULL; }
    return b;
}
static double diff(const unsigned char *a, const unsigned char *b, size_t n) {
    size_t d = 0;
    for (size_t p = 0; p < n; p += 3) {
        int m = 0;
        for (int c = 0; c < 3; c++) { int x = abs(a[p + c] - b[p + c]); if (x > m) m = x; }
        if (m > 32) d++;
    }
    return (double)d / (n / 3);
}
int main(int argc, char **argv) {
    if (argc < 4) return 2;
    size_t n = (size_t)atoi(argv[1]) * atoi(argv[2]) * 3;
    unsigned char *ref = load(argv[3], n), *prev = NULL;
    if (!ref) { fprintf(stderr, "bad reference\n"); return 1; }
    for (int i = 4; i < argc; i++) {
        unsigned char *b = load(argv[i], n);
        if (!b) { printf("nan nan\n"); continue; }
        printf("%.6f %.6f\n", diff(b, ref, n), prev ? diff(b, prev, n) : 1.0);
        free(prev); prev = b;
    }
    return 0;
}
