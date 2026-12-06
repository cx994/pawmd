// cover <x> <y> <w> <h>: an opaque window over that rectangle (window-server coordinates, top-left
// origin, as winguard prints them) at the floating level plus one, so a window idle_compare.py pinned
// there counts as covered (occluded). Takes no focus; stays until killed.
#import <Cocoa/Cocoa.h>
int main(int argc, char **argv) {
    @autoreleasepool {
        if (argc < 5) return 2;
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
        CGFloat x = atof(argv[1]), y = atof(argv[2]), w = atof(argv[3]), h = atof(argv[4]);
        CGFloat top = NSMaxY(NSScreen.screens[0].frame);  // the menu-bar screen: window-server y = 0
        NSPanel *p = [[NSPanel alloc] initWithContentRect:NSMakeRect(x - 8, top - y - h - 8, w + 16, h + 16)
                                                styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
                                                  backing:NSBackingStoreBuffered defer:NO];
        p.level = NSFloatingWindowLevel + 1;
        p.opaque = YES;
        p.backgroundColor = NSColor.windowBackgroundColor;
        p.hidesOnDeactivate = NO;
        p.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorStationary;
        [p orderFrontRegardless];
        [NSApp run];
    }
}
