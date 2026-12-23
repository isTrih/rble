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
@property(nonatomic) BOOL blocked;
@end
@implementation RblePlayerClip
- (BOOL)isFlipped { return YES; }
- (BOOL)isOpaque { return YES; }
- (NSView *)hitTest:(NSPoint)point {
    if (self.blocked) return nil;
    return [super hitTest:point];
}
- (void)drawRect:(NSRect)rect {
    [[NSColor colorWithSRGBRed:28/255.0 green:31/255.0 blue:42/255.0 alpha:1] setFill];
    NSRectFill(rect);
}
@end

typedef struct { int left, top, right, bottom, radius; } RblePlayerCut;

void rble_place_player(void *ptr, int left, int top, int width, int height, int cut, int visible,
                       const RblePlayerCut *cuts, size_t count, bool modal) {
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
    RblePlayerClip *clip = (RblePlayerClip *)box;
    if (modal && !clip.blocked && [view.window.firstResponder isKindOfClass:NSView.class] &&
        [(NSView *)view.window.firstResponder isDescendantOf:view])
        [view.window makeFirstResponder:parent];
    clip.blocked = modal;
    CAShapeLayer *mask = nil;
    if (count) {
        CGPathRef path = CGPathCreateWithRect(box.bounds, NULL);
        for (size_t i = 0; i < count && path; ++i) {
            RblePlayerCut panel = cuts[i];
            CGRect rect = CGRectMake(panel.left - left, panel.top - top,
                                     panel.right - panel.left, panel.bottom - panel.top);
            if (!CGRectIntersectsRect(rect, box.bounds)) continue;
            // Both Slint and the flipped clip view measure from the top.
            CGPathRef hole = CGPathCreateWithRoundedRect(rect, panel.radius, panel.radius, NULL);
            CGPathRef next = NULL;
            if (@available(macOS 13.0, *))
                next = CGPathCreateCopyBySubtractingPath(path, hole, false);
            CGPathRelease(hole);
            CGPathRelease(path);
            path = next;
        }
        mask = [CAShapeLayer layer];
        mask.frame = box.bounds;
        mask.path = path;
        if (path) CGPathRelease(path);
    }
    box.layer.mask = mask;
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
bool rble_check_player(WKWebView *view, bool hidden, bool modal) {
    RblePlayerClip *box = (RblePlayerClip *)view.superview;
    return [box isKindOfClass:RblePlayerClip.class] && box.window &&
        box.hidden == hidden && view.hidden == hidden && box.blocked == modal &&
        (box.layer.mask != nil) == modal;
}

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
