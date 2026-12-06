// Count only this probe's on-screen document windows; optionally hide its own process.
#import <Cocoa/Cocoa.h>
int main(int argc, char **argv) {
    @autoreleasepool {
        if (argc < 2) return 1;
        int pid = atoi(argv[1]);
        NSRunningApplication *app = [NSRunningApplication runningApplicationWithProcessIdentifier:pid];
        if (argc == 3) { [app hide]; return 0; }
        NSArray *rows = CFBridgingRelease(CGWindowListCopyWindowInfo(kCGWindowListOptionOnScreenOnly, kCGNullWindowID));
        int count = 0;
        for (NSDictionary *row in rows) {
            if ([row[(id)kCGWindowOwnerPID] intValue] == pid && [row[(id)kCGWindowLayer] intValue] == 0 &&
                [row[(id)kCGWindowBounds][@"Width"] doubleValue] > 500) count++;
        }
        printf("%d %d\n", count, app.active);
    }
}
