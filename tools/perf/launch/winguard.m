// winguard <pid> <seconds>: watches process <pid>'s windows in the window server's own bounds,
// every 2 ms. Prints `window <epoch> <x> <y> <w> <h>` when the first on-screen window wider than
// 500 pt appears. A test window must sit fully inside the leftmost display against its left edge,
// or inside the rightmost display against its right edge; any window (40 pt or more) anywhere
// else gets the process killed at once (SIGKILL), prints `violation <x> <y> <w> <h>` and exits 3.
// Needs no screen-recording permission (bounds and owners only).
#import <Cocoa/Cocoa.h>
#import <signal.h>
#import <sys/time.h>
static double now(void) { struct timeval tv; gettimeofday(&tv, NULL); return tv.tv_sec + tv.tv_usec / 1e6; }
int main(int argc, char **argv) {
    @autoreleasepool {
        if (argc < 3) return 2;
        int pid = atoi(argv[1]);
        double end = now() + atof(argv[2]);
        CGDirectDisplayID ids[16]; uint32_t n = 0;
        CGGetActiveDisplayList(16, ids, &n);
        CGRect left = CGRectNull, right = CGRectNull;
        for (uint32_t i = 0; i < n; i++) {
            CGRect b = CGDisplayBounds(ids[i]);
            if (CGRectIsNull(left) || CGRectGetMinX(b) < CGRectGetMinX(left)) left = b;
            if (CGRectIsNull(right) || CGRectGetMaxX(b) > CGRectGetMaxX(right)) right = b;
        }
        BOOL shown = NO;
        while (now() < end && kill(pid, 0) == 0) {
            NSArray *rows = CFBridgingRelease(CGWindowListCopyWindowInfo(kCGWindowListOptionOnScreenOnly, kCGNullWindowID));
            double t = now();
            for (NSDictionary *row in rows) {
                if ([row[(id)kCGWindowOwnerPID] intValue] != pid || [row[(id)kCGWindowLayer] intValue] < 0) continue;
                CGRect w; CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)row[(id)kCGWindowBounds], &w);
                if (w.size.width < 40 || w.size.height < 40) continue;
                // Against the edge inside the display, or parked past it with at most 40 pt showing.
                BOOL rows_l = CGRectGetMinY(w) >= CGRectGetMinY(left) - 1 && CGRectGetMaxY(w) <= CGRectGetMaxY(left) + 1;
                BOOL rows_r = CGRectGetMinY(w) >= CGRectGetMinY(right) - 1 && CGRectGetMaxY(w) <= CGRectGetMaxY(right) + 1;
                BOOL ok = (CGRectContainsRect(CGRectInset(left, -1, -1), w) && fabs(CGRectGetMinX(w) - CGRectGetMinX(left)) <= 2) ||
                          (CGRectContainsRect(CGRectInset(right, -1, -1), w) && fabs(CGRectGetMaxX(w) - CGRectGetMaxX(right)) <= 2) ||
                          (rows_l && CGRectGetMinX(w) < CGRectGetMinX(left) && CGRectGetMaxX(w) <= CGRectGetMinX(left) + 40) ||
                          (rows_r && CGRectGetMaxX(w) > CGRectGetMaxX(right) && CGRectGetMinX(w) >= CGRectGetMaxX(right) - 40);
                if (!ok) {
                    kill(pid, SIGKILL);
                    printf("violation %.0f %.0f %.0f %.0f\n", w.origin.x, w.origin.y, w.size.width, w.size.height);
                    fflush(stdout);
                    return 3;
                }
                if (!shown && w.size.width > 500) {
                    shown = YES;
                    printf("window %.6f %.0f %.0f %.0f %.0f\n", t, w.origin.x, w.origin.y, w.size.width, w.size.height);
                    fflush(stdout);
                }
            }
            usleep(2000);
        }
    }
    return 0;
}
