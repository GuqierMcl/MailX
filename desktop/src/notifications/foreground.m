// macOS does not present a banner for a notification sent by the app that is
// in front; it asks the notification center's delegate first. The delegate
// mac-notification-sys installs (shared by new-mail, send-result, test and
// verification-code notifications) does not implement that callback, so a
// banner never appears while MailX is focused, even after the user turned on
// "notify while using MailX".
//
// MailX already decides in Rust when a notification may be sent while the
// window is in front, so the delegate can answer yes for every notification
// that reaches it. This is added to the class at runtime instead of forking
// the dependency; the method is inherited by the delegate instance the crate
// installs later.

#import <Foundation/Foundation.h>
#import <objc/runtime.h>

static BOOL MailXPresentWhileForeground(id self, SEL _cmd, id center, id notification) {
    (void)self;
    (void)_cmd;
    (void)center;
    (void)notification;
    return YES;
}

// ObjC BOOL is `bool` on Apple Silicon and `signed char` on Intel.
static const char *MailXShouldPresentEncoding(void) {
#if defined(__arm64__) || defined(__aarch64__)
    return "B@:@@";
#else
    return "c@:@@";
#endif
}

// Idempotent. Returns NO only when the delegate class cannot be found, which
// leaves the ordinary macOS behavior untouched. The class is registered when
// the process loads, so this can run before the first notification.
BOOL mailx_notifications_show_when_foreground(void) {
    Class delegate_class = NSClassFromString(@"NotificationCenterDelegate");
    if (delegate_class == Nil) {
        // The class name is an implementation detail; fall back to whatever
        // object the crate has already installed as the delegate.
        NSUserNotificationCenter *center =
            [NSUserNotificationCenter defaultUserNotificationCenter];
        id delegate = center.delegate;
        if (delegate == nil) {
            return NO;
        }
        delegate_class = object_getClass(delegate);
    }

    SEL selector = @selector(userNotificationCenter:shouldPresentNotification:);
    if (class_getInstanceMethod(delegate_class, selector) != NULL) {
        return YES;
    }
    return class_addMethod(delegate_class, selector,
                           (IMP)MailXPresentWhileForeground,
                           MailXShouldPresentEncoding());
}
