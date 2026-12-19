#import <AppKit/AppKit.h>
#import <AVKit/AVKit.h>
#import <AVFoundation/AVFoundation.h>
#include <stdbool.h>

// Called on the AppKit thread. NSData copies the caller's temporary PNG.
void rble_dock_icon(const void *bytes, size_t length) {
    if (!bytes || !length) {
        NSApp.applicationIconImage = nil;
        return;
    }
    NSImage *icon = [[NSImage alloc] initWithData:[NSData dataWithBytes:bytes length:length]];
    if (icon) NSApp.applicationIconImage = icon;
}

bool rble_has_image(void) {
    return [NSPasteboard.generalPasteboard availableTypeFromArray:@[
        NSPasteboardTypeTIFF, NSPasteboardTypePNG
    ]] != nil;
}

void *rble_movie_open(void *parent, const char *file, bool muted) {
    NSView *window = (__bridge NSView *)parent;
    NSString *path = [NSString stringWithUTF8String:file];
    if (!path.isAbsolutePath || !window.window) return NULL;
    NSURL *url = [NSURL fileURLWithPath:path];
    AVURLAsset *asset = [AVURLAsset URLAssetWithURL:url options:@{
        AVURLAssetReferenceRestrictionsKey: @(AVAssetReferenceRestrictionForbidAll)
    }];
    AVPlayerItem *item = [AVPlayerItem playerItemWithAsset:asset];
    AVPlayer *player = [AVPlayer playerWithPlayerItem:item];
    player.allowsExternalPlayback = NO;
    player.muted = muted;
    NSRect rect = NSInsetRect(window.bounds, 0, 58);
    AVPlayerView *view = [[AVPlayerView alloc] initWithFrame:rect];
    view.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
    view.controlsStyle = muted ? AVPlayerViewControlsStyleNone : AVPlayerViewControlsStyleInline;
    view.showsFullScreenToggleButton = NO;
    view.allowsPictureInPicturePlayback = NO;
    view.player = player;
    [window addSubview:view];
    [player play];
    return (__bridge_retained void *)view;
}
void rble_movie_visible(void *handle, bool shown) {
    AVPlayerView *view = (__bridge AVPlayerView *)handle;
    if (!shown) [view.player pause];
    view.hidden = !shown;
}
void rble_movie_toggle(void *handle) {
    AVPlayer *player = ((__bridge AVPlayerView *)handle).player;
    if (player.rate == 0) {
        if (CMTimeCompare(player.currentTime, player.currentItem.duration) >= 0)
            [player seekToTime:kCMTimeZero];
        [player play];
    } else [player pause];
}
void rble_movie_mute(void *handle, bool muted) {
    AVPlayerView *view = (__bridge AVPlayerView *)handle;
    view.player.muted = muted;
    view.controlsStyle = muted ? AVPlayerViewControlsStyleNone : AVPlayerViewControlsStyleInline;
}
void rble_movie_close(void *handle) {
    AVPlayerView *view = (__bridge_transfer AVPlayerView *)handle;
    [view.player pause];
    [view.player replaceCurrentItemWithPlayerItem:nil];
    view.player = nil;
    [view removeFromSuperview];
}
