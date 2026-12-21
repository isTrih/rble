#import <AppKit/AppKit.h>
#import <stdbool.h>

// AppKit owns the view. Called synchronously on the window thread, once
// per newly created panel, including after a destroy-on-hide cycle.
void rble_voice_panel(void *view) {
    NSWindow *panel = ((__bridge NSView *)view).window;
    if (!panel) return;
    panel.excludedFromWindowsMenu = YES;
    panel.hidesOnDeactivate = NO;
    panel.hasShadow = YES;
    panel.collectionBehavior = NSWindowCollectionBehaviorTransient |
        NSWindowCollectionBehaviorIgnoresCycle |
        NSWindowCollectionBehaviorCanJoinAllSpaces |
        NSWindowCollectionBehaviorFullScreenAuxiliary;
    [panel invalidateShadow];
}

// The Dock represents the application, not a particular NSWindow. Only
// switch to an accessory after all normal windows have been hidden.
void rble_desktop_visible(bool visible) {
    NSApplicationActivationPolicy policy = visible
        ? NSApplicationActivationPolicyRegular : NSApplicationActivationPolicyAccessory;
    if (NSApp.activationPolicy != policy) [NSApp setActivationPolicy:policy];
}

#if RBLE_PREVIEW
#import <WebKit/WebKit.h>
void rble_frame_snapshot(WKWebView *view) {
    NSString *directory = NSProcessInfo.processInfo.environment[@"RBLE_PREVIEW_DIR"];
    if (!directory.length) return;
    [view takeSnapshotWithConfiguration:nil completionHandler:^(NSImage *image, NSError *error) {
        if (!image || error) return;
        NSBitmapImageRep *rep = [NSBitmapImageRep imageRepWithData:image.TIFFRepresentation];
        NSData *png = [rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
        [png writeToFile:[directory stringByAppendingPathComponent:@"native-player.png"] atomically:YES];
    }];
}
#endif
