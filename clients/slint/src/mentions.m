#import <AppKit/AppKit.h>
#import <UserNotifications/UserNotifications.h>

@interface RbleMentions : NSObject <UNUserNotificationCenterDelegate>
@property(nonatomic, assign) void (*open)(uint64_t);
@end

@implementation RbleMentions
- (void)userNotificationCenter:(UNUserNotificationCenter *)center
       willPresentNotification:(UNNotification *)notification
         withCompletionHandler:(void (^)(UNNotificationPresentationOptions))complete {
    complete(UNNotificationPresentationOptionBanner | UNNotificationPresentationOptionList);
}
- (void)userNotificationCenter:(UNUserNotificationCenter *)center
 didReceiveNotificationResponse:(UNNotificationResponse *)response
         withCompletionHandler:(void (^)(void))complete {
    if ([response.actionIdentifier isEqualToString:UNNotificationDefaultActionIdentifier]) {
        NSNumber *key = response.notification.request.content.userInfo[@"route"];
        if (self.open && [key isKindOfClass:[NSNumber class]]) self.open(key.unsignedLongLongValue);
    }
    complete();
}
@end

static RbleMentions *delegate;
void rble_mentions_start(void (*open)(uint64_t)) {
    if (delegate || ![NSBundle.mainBundle.bundleIdentifier isEqualToString:@"top.trih.rble"]) return;
    delegate = [RbleMentions new];
    delegate.open = open;
    UNUserNotificationCenter *center = UNUserNotificationCenter.currentNotificationCenter;
    center.delegate = delegate;
    [center requestAuthorizationWithOptions:UNAuthorizationOptionAlert | UNAuthorizationOptionSound
                           completionHandler:^(BOOL allowed, NSError *error) { (void)allowed; (void)error; }];
}
void rble_mentions_post(uint64_t key, bool silent) {
    if (!delegate) return;
    UNMutableNotificationContent *content = [UNMutableNotificationContent new];
    content.title = @"Rble";
    content.body = @"有人在会话中提到了你";
    content.userInfo = @{@"route": @(key)};
    if (!silent) content.sound = UNNotificationSound.defaultSound;
    UNNotificationRequest *request = [UNNotificationRequest requestWithIdentifier:@(key).stringValue
        content:content trigger:nil];
    [UNUserNotificationCenter.currentNotificationCenter addNotificationRequest:request withCompletionHandler:nil];
}
void rble_mentions_clear(void) {
    if (!delegate) return;
    [UNUserNotificationCenter.currentNotificationCenter removeAllPendingNotificationRequests];
    [UNUserNotificationCenter.currentNotificationCenter removeAllDeliveredNotifications];
}
