#import <AppKit/AppKit.h>
#import <stdbool.h>
#import <QuartzCore/QuartzCore.h>
#import <WebKit/WebKit.h>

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

// Cropping the chat viewport must not resize the video, reflow its controls
// or cause the embedded browser to reload. The clip view owns no player.
@interface RblePlayerClip : NSView
@end
@implementation RblePlayerClip
- (BOOL)isFlipped { return YES; }
- (BOOL)isOpaque { return YES; }
- (void)drawRect:(NSRect)rect {
    [[NSColor colorWithSRGBRed:28/255.0 green:31/255.0 blue:42/255.0 alpha:1] setFill];
    NSRectFill(rect);
}
@end

void rble_place_player(void *ptr, int left, int top, int width, int height, int cut, int visible) {
    NSView *view = (__bridge NSView *)ptr;
    NSView *box = view.superview;
    if (![box isKindOfClass:RblePlayerClip.class]) {
        NSView *parent = box;
        if (!parent) return;
        box = [[RblePlayerClip alloc] initWithFrame:view.frame];
        box.clipsToBounds = YES;
        box.wantsLayer = YES;
        box.layer.masksToBounds = YES;
        box.layer.opaque = YES;
        NSColor *base = [NSColor colorWithSRGBRed:28/255.0 green:31/255.0 blue:42/255.0 alpha:1];
        box.layer.backgroundColor = base.CGColor;
        if (@available(macOS 12.0, *)) ((WKWebView *)view).underPageBackgroundColor = base;
        box.autoresizingMask = NSViewMinYMargin;
        [parent addSubview:box];
        [box addSubview:view];
        view.autoresizingMask = NSViewNotSizable;
    }
    NSView *parent = box.superview;
    CGFloat y = parent.isFlipped ? top : parent.bounds.size.height - top - visible;
    NSRect outer = NSMakeRect(left, y, width, visible);
    NSRect inner = NSMakeRect(0, -cut, width, height);
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    if (!NSEqualRects(box.frame, outer)) box.frame = outer;
    if (!NSEqualRects(view.frame, inner)) view.frame = inner;
    box.hidden = NO;
    [CATransaction commit];
}

void rble_hide_player(void *ptr) {
    NSView *view = (__bridge NSView *)ptr;
    if ([view.superview isKindOfClass:RblePlayerClip.class]) view.superview.hidden = YES;
}

void rble_remove_player(void *ptr) {
    NSView *view = (__bridge NSView *)ptr;
    if ([view.superview isKindOfClass:RblePlayerClip.class])
        [view.superview removeFromSuperview];
}

#if RBLE_PREVIEW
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
