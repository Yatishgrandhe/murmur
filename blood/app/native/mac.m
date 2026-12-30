/* What Murmur needs from macOS. Blood calls four functions (see host.blood): wait for the next event,
 * run one command given as JSON, take microphone samples, and post an event from a worker. No
 * decisions are made here; everything that could go wrong is reported back as an event or a result.
 *
 * Threads: `wait` and `call` run on the main thread only. Whatever takes time (child processes, web
 * requests, pasting, speech recognition) runs elsewhere and ends in exactly one event. */
#import <AVFoundation/AVFoundation.h>
#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <AudioToolbox/AudioToolbox.h>
#import <Carbon/Carbon.h>
#import <CoreAudio/CoreAudio.h>
#import <Security/Security.h>
#import <ServiceManagement/ServiceManagement.h>
#import <Speech/Speech.h>
#import <WebKit/WebKit.h>
#include <fcntl.h>
#include <os/lock.h>
#include <pthread.h>
#include <signal.h>
#include <spawn.h>
#include <sys/wait.h>
#include <unistd.h>

extern char **environ;
typedef NSDictionary<NSString *, id> Obj;

/* ── events ─────────────────────────────────────────────────────────────────────────────────── */

static os_unfair_lock queue_lock = OS_UNFAIR_LOCK_INIT;
static NSMutableArray<NSData *> *queue;
static bool mic_event_waiting;

static void wake_main(void) {
    CFRunLoopRef loop = CFRunLoopGetMain();
    CFRunLoopPerformBlock(loop, kCFRunLoopCommonModes, ^{
        /* nextEventMatchingMask only returns for an event */
        NSEvent *e = [NSEvent otherEventWithType:NSEventTypeApplicationDefined location:NSZeroPoint modifierFlags:0 timestamp:0
                                    windowNumber:0 context:nil subtype:0 data1:0 data2:0];
        [NSApp postEvent:e atStart:NO];
    });
    CFRunLoopWakeUp(loop);
}

static void post_data(NSData *d) {
    if (!d) return;
    os_unfair_lock_lock(&queue_lock);
    if (!queue) queue = [NSMutableArray new];
    [queue addObject:d];
    os_unfair_lock_unlock(&queue_lock);
    wake_main();
}

static void post(Obj *o) { post_data([NSJSONSerialization dataWithJSONObject:o options:0 error:nil]); }

static NSString *text(id v) { return [v isKindOfClass:NSString.class] ? v : @""; }
static double number(id v) { return [v isKindOfClass:NSNumber.class] ? [v doubleValue] : 0; }
static NSArray *list(id v) { return [v isKindOfClass:NSArray.class] ? v : @[]; }

/* From any thread: a UTF-8 JSON object. */
int32_t murmur_mac_post(const uint8_t *json, size_t n) {
    @autoreleasepool {
        if (n > 64u << 20) return -1;
        post_data([NSData dataWithBytes:json length:n]);
        return 0;
    }
}

/* ── windows ────────────────────────────────────────────────────────────────────────────────── */

@interface Panel : NSPanel
@end
@implementation Panel
- (BOOL)canBecomeKeyWindow { return NO; }
- (BOOL)canBecomeMainWindow { return NO; }
@end

@interface PillView : WKWebView
@end
@implementation PillView
- (BOOL)acceptsFirstMouse:(NSEvent *)e { return YES; }
@end

static NSString *resources;
static NSWindow *main_window;
static Panel *pill;
static WKWebView *main_view, *pill_view;
static NSStatusItem *tray;
static NSMutableDictionary<NSString *, NSMenuItem *> *menu_items;
static NSMutableDictionary<NSNumber *, void (^)(id, NSString *)> *replies;
static uint64_t next_reply;
static bool testing;

static WKWebView *view_of(NSString *w) { return [w isEqualToString:@"overlay"] ? pill_view : main_view; }

/* The pages' own files, by name: nothing else is ever served. */
@interface Files : NSObject <WKURLSchemeHandler>
@end
@implementation Files
- (void)webView:(WKWebView *)v startURLSchemeTask:(id<WKURLSchemeTask>)task {
    NSDictionary *types = @{@"index.html": @"text/html", @"overlay.html": @"text/html", @"app.js": @"text/javascript",
                            @"overlay.js": @"text/javascript", @"app.css": @"text/css", @"logo.png": @"image/png"};
    NSURL *url = task.request.URL;
    NSString *name = [url.path hasPrefix:@"/"] ? [url.path substringFromIndex:1] : @"";
    NSString *type = types[name];
    NSData *body = type ? [NSData dataWithContentsOfFile:[[resources stringByAppendingPathComponent:@"ui"] stringByAppendingPathComponent:name]] : nil;
    NSString *csp = @"default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; "
                    @"connect-src 'none'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'";
    NSHTTPURLResponse *r = [[NSHTTPURLResponse alloc] initWithURL:url statusCode:body ? 200 : 404 HTTPVersion:@"HTTP/1.1" headerFields:@{
        @"Content-Type": type ? [type stringByAppendingString:@"; charset=utf-8"] : @"text/plain", @"Content-Security-Policy": csp,
        @"X-Content-Type-Options": @"nosniff", @"Cache-Control": @"no-store"}];
    [task didReceiveResponse:r];
    [task didReceiveData:body ?: NSData.data];
    [task didFinish];
}
- (void)webView:(WKWebView *)v stopURLSchemeTask:(id<WKURLSchemeTask>)task {}
@end

static void kill_children(void);

/* Blood's JSON reader stops at a depth; an answer must come back all the same. */
static bool shallow(id v, int left) {
    if ([v isKindOfClass:NSDictionary.class]) v = [v allValues];
    if (![v isKindOfClass:NSArray.class]) return true;
    if (!left) return false;
    for (id x in v) if (!shallow(x, left - 1)) return false;
    return true;
}

@interface Delegate : NSObject <NSApplicationDelegate, NSWindowDelegate, WKNavigationDelegate, WKScriptMessageHandlerWithReply>
@end
@implementation Delegate
- (void)applicationDidFinishLaunching:(NSNotification *)n {
    NSAppleEventDescriptor *e = NSAppleEventManager.sharedAppleEventManager.currentAppleEvent;
    bool login = e.eventID == kAEOpenApplication && [e paramDescriptorForKeyword:keyAEPropData].enumCodeValue == keyAELaunchedAsLogInItem;
    post(@{@"ev": @"launched", @"ok": @(login)});
}
- (BOOL)applicationShouldHandleReopen:(NSApplication *)a hasVisibleWindows:(BOOL)v { post(@{@"ev": @"reopen"}); return NO; }
- (NSApplicationTerminateReply)applicationShouldTerminate:(NSApplication *)a {
    /* logging out or shutting down: saying "later" would stop that, so leave now. Settings, History and
     * the recording of a finished take are on disk already. */
    if ([NSAppleEventManager.sharedAppleEventManager.currentAppleEvent attributeDescriptorForKeyword:kAEQuitReason]) { kill_children(); _exit(0); }
    post(@{@"ev": @"menu", @"text": @"quit"});
    return NSTerminateCancel;
}
- (BOOL)windowShouldClose:(NSWindow *)w { [w orderOut:nil]; return NO; }
- (void)menu:(NSMenuItem *)i { post(@{@"ev": @"menu", @"text": text(i.representedObject)}); }

/* Only Murmur's own pages: a link or a redirect can't take a window that may give commands elsewhere. */
- (void)webView:(WKWebView *)v decidePolicyForNavigationAction:(WKNavigationAction *)a decisionHandler:(void (^)(WKNavigationActionPolicy))ok {
    ok([a.request.URL.scheme isEqualToString:@"murmur"] && a.targetFrame.isMainFrame ? WKNavigationActionPolicyAllow : WKNavigationActionPolicyCancel);
}
- (void)webViewWebContentProcessDidTerminate:(WKWebView *)v {
    post(@{@"ev": @"page_died", @"text": v == pill_view ? @"overlay" : @"main"});
    [v reload];
}
- (void)userContentController:(WKUserContentController *)c didReceiveScriptMessage:(WKScriptMessage *)m
                 replyHandler:(void (^)(id, NSString *))reply {
    Obj *b = [m.body isKindOfClass:NSDictionary.class] ? m.body : @{};
    if (!m.frameInfo.isMainFrame || ![m.frameInfo.securityOrigin.protocol isEqualToString:@"murmur"]) return reply(nil, @"not allowed");
    if ([b[@"cmd"] isEqual:@"__drag"]) {
        NSEvent *e = NSApp.currentEvent;
        if (m.webView == main_view && e.type == NSEventTypeLeftMouseDown) {
            if (e.clickCount == 2) [main_window performZoom:nil]; else [main_window performWindowDragWithEvent:e];
        }
        return reply(nil, nil);
    }
    if (!shallow(b, 24) || ![NSJSONSerialization isValidJSONObject:b]) return reply(nil, @"unreadable");
    uint64_t job = ++next_reply;
    /* text with half a character in it can't be written as JSON: say so rather than never answer */
    NSData *d = [NSJSONSerialization dataWithJSONObject:@{@"ev": @"invoke", @"id": @(job), @"win": m.webView == pill_view ? @"overlay" : @"main", @"text": text(b[@"cmd"]), @"args": b[@"args"] ?: @{}} options:0 error:nil];
    if (!d) return reply(nil, @"unreadable");
    replies[@(job)] = [reply copy];
    post_data(d);
}
@end

static Delegate *delegate;

static WKWebView *web_view(Class cls, NSRect frame, NSString *page) {
    WKWebViewConfiguration *c = [WKWebViewConfiguration new];
    c.websiteDataStore = WKWebsiteDataStore.nonPersistentDataStore;
    [c setURLSchemeHandler:[Files new] forURLScheme:@"murmur"];
    /* the interface the pages were written for */
    NSString *js = @"(()=>{const on={};const send=m=>webkit.messageHandlers.murmur.postMessage(m);"
                   @"const T={core:{invoke:(cmd,args)=>send({cmd,args:args??{}}).then(r=>r==null?null:JSON.parse(r),e=>{throw e?.message??String(e)})},"
                   @"event:{listen:(ev,fn)=>{(on[ev]=on[ev]||[]).push(fn);return Promise.resolve(()=>{on[ev]=on[ev].filter(f=>f!==fn)})}}};"
                   @"Object.defineProperty(window,'__TAURI__',{value:T});"
                   @"Object.defineProperty(window,'__murmur',{value:(ev,payload)=>{for(const f of on[ev]??[])f({event:ev,payload})}});"
                   @"addEventListener('mousedown',e=>{if(e.button===0&&e.target?.hasAttribute?.('data-tauri-drag-region'))send({cmd:'__drag'})})})()";
    [c.userContentController addUserScript:[[WKUserScript alloc] initWithSource:js injectionTime:WKUserScriptInjectionTimeAtDocumentStart forMainFrameOnly:YES]];
    [c.userContentController addScriptMessageHandlerWithReply:delegate contentWorld:WKContentWorld.pageWorld name:@"murmur"];
    WKWebView *v = [[cls alloc] initWithFrame:frame configuration:c];
    v.navigationDelegate = delegate;
    v.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
    [v setValue:@NO forKey:@"drawsBackground"];
    if (@available(macOS 13.3, *)) v.inspectable = testing;
    [v loadRequest:[NSURLRequest requestWithURL:[NSURL URLWithString:[@"murmur://localhost/" stringByAppendingString:page]]]];
    return v;
}

static void place_pill(void) {
    NSPoint p = NSEvent.mouseLocation;
    NSScreen *s = NSScreen.mainScreen;
    for (NSScreen *x in NSScreen.screens) if (NSMouseInRect(p, x.frame, NO)) s = x;
    if (!s) return;
    NSRect a = s.visibleFrame;
    [pill setFrameOrigin:NSMakePoint(round(NSMidX(a) - pill.frame.size.width / 2), a.origin.y + 64)];
    [pill orderFrontRegardless];
}

static void build_menus(Obj *cmd) {
    /* a menu-bar app shows no main menu, but copy and paste in its windows come from here */
    NSMenu *bar = [NSMenu new];
    NSMenuItem *app = [bar addItemWithTitle:@"" action:nil keyEquivalent:@""], *edit = [bar addItemWithTitle:@"" action:nil keyEquivalent:@""];
    app.submenu = [NSMenu new];
    [app.submenu addItemWithTitle:@"Close" action:@selector(performClose:) keyEquivalent:@"w"];
    [app.submenu addItemWithTitle:@"Quit" action:@selector(terminate:) keyEquivalent:@"q"];
    edit.submenu = [[NSMenu alloc] initWithTitle:@"Edit"];
    [edit.submenu addItemWithTitle:@"Undo" action:@selector(undo:) keyEquivalent:@"z"];
    [edit.submenu addItemWithTitle:@"Redo" action:@selector(redo:) keyEquivalent:@"Z"];
    [edit.submenu addItemWithTitle:@"Cut" action:@selector(cut:) keyEquivalent:@"x"];
    [edit.submenu addItemWithTitle:@"Copy" action:@selector(copy:) keyEquivalent:@"c"];
    [edit.submenu addItemWithTitle:@"Paste" action:@selector(paste:) keyEquivalent:@"v"];
    [edit.submenu addItemWithTitle:@"Select All" action:@selector(selectAll:) keyEquivalent:@"a"];
    NSApp.mainMenu = bar;

    menu_items = [NSMutableDictionary new];
    NSMenu *menu = [NSMenu new];
    for (NSString *line in list(cmd[@"argv"])) { /* "id|Title", or "-" for a separator */
        NSRange cut = [text(line) rangeOfString:@"|"];
        if (cut.location == NSNotFound) { [menu addItem:NSMenuItem.separatorItem]; continue; }
        NSString *id = [line substringToIndex:cut.location];
        NSMenuItem *i = [menu addItemWithTitle:[line substringFromIndex:cut.location + 1] action:@selector(menu:) keyEquivalent:@""];
        i.target = delegate;
        i.representedObject = id;
        menu_items[id] = i;
    }
    tray = [NSStatusBar.systemStatusBar statusItemWithLength:NSSquareStatusItemLength];
    NSImage *icon = [[NSImage alloc] initWithContentsOfFile:[resources stringByAppendingPathComponent:@"tray.png"]];
    icon.size = NSMakeSize(18, 18);
    icon.template = YES;
    tray.button.image = icon;
    tray.button.toolTip = @"Murmur Blood";
    tray.menu = menu;
}

static void build_windows(void) {
    NSRect r = NSMakeRect(0, 0, 940, 640);
    main_window = [[NSWindow alloc] initWithContentRect:r
                                              styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable | NSWindowStyleMaskMiniaturizable |
                                                        NSWindowStyleMaskResizable | NSWindowStyleMaskFullSizeContentView
                                                backing:NSBackingStoreBuffered defer:NO];
    main_window.title = @"Murmur Blood";
    main_window.titleVisibility = NSWindowTitleHidden;
    main_window.titlebarAppearsTransparent = YES;
    main_window.minSize = NSMakeSize(780, 540);
    main_window.releasedWhenClosed = NO;
    main_window.delegate = delegate;
    NSVisualEffectView *glass = [[NSVisualEffectView alloc] initWithFrame:r];
    glass.material = NSVisualEffectMaterialSidebar;
    glass.state = NSVisualEffectStateActive;
    main_window.contentView = glass;
    main_view = web_view(WKWebView.class, r, @"index.html");
    [glass addSubview:main_view];
    [main_window center];

    NSRect o = NSMakeRect(0, 0, 520, 150);
    pill = [[Panel alloc] initWithContentRect:o styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel backing:NSBackingStoreBuffered defer:NO];
    pill.opaque = NO;
    pill.backgroundColor = NSColor.clearColor;
    pill.hasShadow = NO;
    pill.floatingPanel = YES;
    pill.hidesOnDeactivate = NO;
    pill.becomesKeyOnlyIfNeeded = YES;
    pill.level = NSScreenSaverWindowLevel; /* 1000: over other apps' full-screen Spaces */
    pill.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorStationary |
                              NSWindowCollectionBehaviorIgnoresCycle | NSWindowCollectionBehaviorFullScreenAuxiliary;
    pill.ignoresMouseEvents = YES;
    pill.releasedWhenClosed = NO;
    pill_view = web_view(PillView.class, o, @"overlay.html");
    pill.contentView = pill_view;
    place_pill();
}

/* ── keyboard shortcuts ─────────────────────────────────────────────────────────────────────── */

static EventHotKeyRef dictate_key, escape_key;

static OSStatus on_key(EventHandlerCallRef next, EventRef e, void *ctx) {
    EventHotKeyID id = {0};
    GetEventParameter(e, kEventParamDirectObject, typeEventHotKeyID, NULL, sizeof id, NULL, &id);
    bool down = GetEventKind(e) == kEventHotKeyPressed;
    if (id.id == 2) { if (down) post(@{@"ev": @"escape"}); }
    else post(@{@"ev": down ? @"press" : @"release"});
    return noErr;
}

/* Where the key is on the keyboard, from the name the settings page gives it (KeyA, Digit1, Space). */
static int key_code(NSString *k) {
    static NSDictionary *codes;
    if (!codes) {
        NSMutableDictionary *m = [@{
            @"space": @49, @"tab": @48, @"enter": @36, @"backspace": @51, @"delete": @117, @"home": @115, @"end": @119, @"pageup": @116,
            @"pagedown": @121, @"up": @126, @"down": @125, @"left": @123, @"right": @124, @"arrowup": @126, @"arrowdown": @125,
            @"arrowleft": @123, @"arrowright": @124, @"escape": @53, @"esc": @53,
            @"minus": @27, @"-": @27, @"equal": @24, @"=": @24, @"bracketleft": @33, @"[": @33, @"bracketright": @30, @"]": @30,
            @"backslash": @42, @"\\": @42, @"semicolon": @41, @";": @41, @"quote": @39, @"'": @39, @"comma": @43, @",": @43,
            @"period": @47, @".": @47, @"slash": @44, @"/": @44, @"backquote": @50, @"`": @50, @"intlbackslash": @10} mutableCopy];
        const char *letters = "abcdefghijklmnopqrstuvwxyz0123456789";
        const int at[] = {0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9, 13, 7, 16, 6, 29, 18, 19, 20, 21, 23, 22, 26, 28, 25};
        for (int i = 0; i < 36; i++) {
            m[[NSString stringWithFormat:@"%c", letters[i]]] = @(at[i]);
            m[[NSString stringWithFormat:i < 26 ? @"key%c" : @"digit%c", letters[i]]] = @(at[i]);
        }
        const int f[] = {122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 105, 107, 113, 106, 64, 79, 80, 90};
        for (int i = 0; i < 20; i++) m[[NSString stringWithFormat:@"f%d", i + 1]] = @(f[i]);
        codes = m;
    }
    NSNumber *n = codes[k.lowercaseString];
    return n ? n.intValue : -1;
}

/* "" when it worked, otherwise why not. */
static NSString *set_shortcut(NSString *accel) {
    if (dictate_key) { UnregisterEventHotKey(dictate_key); dictate_key = NULL; }
    if (!accel.length) return @"";
    UInt32 mods = 0;
    int code = -1;
    for (NSString *part in [accel componentsSeparatedByString:@"+"]) {
        NSString *p = [part stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceCharacterSet].lowercaseString;
        if ([@[@"alt", @"option"] containsObject:p]) mods |= optionKey;
        else if ([@[@"ctrl", @"control"] containsObject:p]) mods |= controlKey;
        else if ([p isEqualToString:@"shift"]) mods |= shiftKey;
        else if ([@[@"cmd", @"command", @"super", @"meta", @"cmdorctrl", @"commandorcontrol"] containsObject:p]) mods |= cmdKey;
        else if (code == -1) code = key_code(p);
        else return @"Invalid shortcut";
    }
    if (code < 0) return @"Invalid shortcut";
    OSStatus s = RegisterEventHotKey((UInt32)code, mods, (EventHotKeyID){'MRMR', 1}, GetApplicationEventTarget(), 0, &dictate_key);
    return s == noErr ? @"" : [NSString stringWithFormat:@"That shortcut is taken by another app (%d). Try a different one.", (int)s];
}

static void set_escape(bool on) {
    if (on && !escape_key) RegisterEventHotKey(53, 0, (EventHotKeyID){'MRMR', 2}, GetApplicationEventTarget(), 0, &escape_key);
    if (!on && escape_key) { UnregisterEventHotKey(escape_key); escape_key = NULL; }
}

/* ── microphone ─────────────────────────────────────────────────────────────────────────────── */

enum { MIC_MAX = 48000 * 60 * 3 }; /* unread samples; Blood takes them 30 times a second */
static os_unfair_lock mic_lock = OS_UNFAIR_LOCK_INIT;
static AudioQueueRef mic;
static float *mic_buf;
static size_t mic_len;
static UInt32 mic_channels;

static void on_audio(void *ctx, AudioQueueRef q, AudioQueueBufferRef b, const AudioTimeStamp *t, UInt32 np, const AudioStreamPacketDescription *d) {
    const float *x = b->mAudioData;
    size_t n = b->mAudioDataByteSize / sizeof(float) / mic_channels;
    bool tell = false;
    os_unfair_lock_lock(&mic_lock);
    if (q == mic && mic_buf) {
        for (size_t i = 0; i < n && mic_len < MIC_MAX; i++) {
            float s = 0;
            for (UInt32 c = 0; c < mic_channels; c++) s += x[i * mic_channels + c];
            mic_buf[mic_len++] = s / mic_channels;
        }
        tell = !mic_event_waiting;
        mic_event_waiting = true;
        AudioQueueEnqueueBuffer(q, b, 0, NULL);
    }
    os_unfair_lock_unlock(&mic_lock);
    if (tell) @autoreleasepool { post(@{@"ev": @"mic"}); }
}

static bool any_input(void) {
    return [AVCaptureDevice defaultDeviceWithMediaType:AVMediaTypeAudio] != nil;
}

static void mic_stop(void) {
    os_unfair_lock_lock(&mic_lock);
    AudioQueueRef q = mic;
    mic = NULL;
    os_unfair_lock_unlock(&mic_lock);
    if (q) { AudioQueueStop(q, true); AudioQueueDispose(q, true); }
}

/* {rate, name} or {error}. Samples already taken in stay readable after a stop. */
static Obj *mic_start(void) {
    mic_stop();
    os_unfair_lock_lock(&mic_lock);
    if (!mic_buf) mic_buf = malloc(MIC_MAX * sizeof(float));
    mic_len = 0;
    mic_event_waiting = false;
    bool ok = mic_buf != NULL;
    os_unfair_lock_unlock(&mic_lock);
    if (!ok) return @{@"error": @"There wasn't enough memory to record."};

    NSString *none = @"No microphone found. Connect one, or AirPods or a headset, and try again.";
    AudioDeviceID dev = kAudioObjectUnknown;
    UInt32 size = sizeof dev;
    AudioObjectPropertyAddress a = {kAudioHardwarePropertyDefaultInputDevice, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain};
    AudioObjectGetPropertyData(kAudioObjectSystemObject, &a, 0, NULL, &size, &dev);
    if (dev == kAudioObjectUnknown || !any_input()) return @{@"error": none};
    AudioStreamBasicDescription f = {0};
    size = sizeof f;
    a.mSelector = kAudioDevicePropertyStreamFormat;
    a.mScope = kAudioObjectPropertyScopeInput;
    if (AudioObjectGetPropertyData(dev, &a, 0, NULL, &size, &f) != noErr || f.mSampleRate < 8000 || f.mSampleRate > 192000 || !f.mChannelsPerFrame)
        return @{@"error": none};
    CFStringRef name = NULL;
    size = sizeof name;
    a.mSelector = kAudioObjectPropertyName;
    a.mScope = kAudioObjectPropertyScopeGlobal;
    AudioObjectGetPropertyData(dev, &a, 0, NULL, &size, &name);

    UInt32 ch = MIN(f.mChannelsPerFrame, 2u);
    AudioStreamBasicDescription want = {.mSampleRate = f.mSampleRate, .mFormatID = kAudioFormatLinearPCM, .mFormatFlags = kAudioFormatFlagsNativeFloatPacked,
        .mBytesPerPacket = 4 * ch, .mFramesPerPacket = 1, .mBytesPerFrame = 4 * ch, .mChannelsPerFrame = ch, .mBitsPerChannel = 32};
    AudioQueueRef q = NULL;
    OSStatus s = AudioQueueNewInput(&want, on_audio, NULL, NULL, NULL, 0, &q);
    if (s == noErr) {
        os_unfair_lock_lock(&mic_lock);
        mic = q;
        mic_channels = ch;
        os_unfair_lock_unlock(&mic_lock);
        UInt32 bytes = (UInt32)(f.mSampleRate / 30) * 4 * ch;
        for (int i = 0; i < 6 && s == noErr; i++) {
            AudioQueueBufferRef b;
            s = AudioQueueAllocateBuffer(q, bytes, &b);
            if (s == noErr) s = AudioQueueEnqueueBuffer(q, b, 0, NULL);
        }
        if (s == noErr) s = AudioQueueStart(q, NULL);
    }
    NSString *label = name ? CFBridgingRelease(name) : @"";
    if (s != noErr) { mic_stop(); return @{@"error": [NSString stringWithFormat:@"Microphone unavailable (%d)", (int)s]}; }
    return @{@"n": @((int)f.mSampleRate), @"text": [NSString stringWithFormat:@"%@ · %d Hz · %u ch", label, (int)f.mSampleRate, (unsigned)f.mChannelsPerFrame]};
}

/* Moves up to `cap` waiting samples into `out`. */
int32_t murmur_mac_audio(float *out, size_t cap, uint64_t *n) {
    os_unfair_lock_lock(&mic_lock);
    size_t take = MIN(cap, mic_len);
    if (take) memcpy(out, mic_buf, take * sizeof(float));
    mic_len -= take;
    if (mic_len) memmove(mic_buf, mic_buf + take, mic_len * sizeof(float));
    mic_event_waiting = false;
    os_unfair_lock_unlock(&mic_lock);
    *n = take;
    return 0;
}

/* The short chimes: two soft notes each. */
static void chime(NSString *kind) {
    static NSMutableDictionary<NSString *, NSSound *> *sounds;
    if (!sounds) sounds = [NSMutableDictionary new];
    NSSound *s = sounds[kind];
    if (!s) {
        double notes[2][2] = {{659.25, .07}, {987.77, .11}};
        if ([kind isEqualToString:@"stop"]) { notes[0][0] = 987.77; notes[0][1] = .06; notes[1][0] = 739.99; notes[1][1] = .10; }
        if ([kind isEqualToString:@"error"]) { notes[0][0] = 293.66; notes[0][1] = .09; notes[1][0] = 246.94; notes[1][1] = .16; }
        const int rate = 44100;
        NSMutableData *pcm = [NSMutableData new];
        for (int k = 0; k < 2; k++) for (int i = 0; i < (int)(notes[k][1] * rate); i++) {
            double t = (double)i / rate, env = MIN(t / .006, 1) * exp(-(t / notes[k][1]) * 4);
            double v = (sin(2 * M_PI * notes[k][0] * t) * .6 + sin(4 * M_PI * notes[k][0] * t) * .12) * env * .16;
            int16_t x = (int16_t)(v * 32767);
            [pcm appendBytes:&x length:2];
        }
        uint32_t n = (uint32_t)pcm.length;
        struct __attribute__((packed)) { char riff[4]; uint32_t size; char wave[8]; uint32_t fmt; uint16_t tag, ch; uint32_t rate, bps; uint16_t align, bits; char data[4]; uint32_t n; }
        h = {{0}, 36 + n, {0}, 16, 1, 1, rate, rate * 2, 2, 16, {0}, n};
        memcpy(h.riff, "RIFF", 4); memcpy(h.wave, "WAVEfmt ", 8); memcpy(h.data, "data", 4);
        NSMutableData *wav = [NSMutableData dataWithBytes:&h length:sizeof h];
        [wav appendData:pcm];
        s = [[NSSound alloc] initWithData:wav];
        if (!s) return;
        sounds[kind] = s;
    }
    [s stop];
    [s play];
}

/* ── the app in front ───────────────────────────────────────────────────────────────────────── */

static bool trusted(void) { return CGPreflightPostEventAccess() || AXIsProcessTrusted(); }

static id ax(AXUIElementRef el, CFStringRef name) {
    CFTypeRef out = NULL;
    if (AXUIElementCopyAttributeValue(el, name, &out) != kAXErrorSuccess || !out) return nil;
    if (CFGetTypeID(out) == AXUIElementGetTypeID()) AXUIElementSetMessagingTimeout((AXUIElementRef)out, .05f);
    return CFBridgingRelease(out);
}
static bool is_element(id v) { return v && CFGetTypeID((__bridge CFTypeRef)v) == AXUIElementGetTypeID(); }
#define EL(v) ((__bridge AXUIElementRef)(v))
static NSString *role_of(id el) { return text(ax(EL(el), kAXRoleAttribute)); }

/* The process that has the keyboard, as of now. NSWorkspace is only refreshed by the main run loop,
 * so sources that answer for this moment are asked first. */
static pid_t front_pid(void) {
    if (trusted()) {
        id sys = CFBridgingRelease(AXUIElementCreateSystemWide());
        AXUIElementSetMessagingTimeout(EL(sys), .05f);
        id app = ax(EL(sys), kAXFocusedApplicationAttribute);
        AXUIElementSetMessagingTimeout(EL(sys), .25f);
        pid_t pid = 0;
        if (is_element(app) && AXUIElementGetPid(EL(app), &pid) == kAXErrorSuccess && pid > 0) return pid;
    }
    /* the frontmost ordinary window; needs no permission, titles aren't asked for */
    NSArray *windows = CFBridgingRelease(CGWindowListCopyWindowInfo(kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID));
    for (NSDictionary *w in windows)
        if (number(w[(id)kCGWindowLayer]) == 0 && number(w[(id)kCGWindowAlpha]) > 0) return (pid_t)number(w[(id)kCGWindowOwnerPID]);
    return NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier;
}

/* Electron and Chromium apps only build their accessibility tree when asked. True the first time. */
static bool ask_for_tree(AXUIElementRef app, pid_t pid) {
    static os_unfair_lock lock = OS_UNFAIR_LOCK_INIT;
    static NSMutableSet *asked;
    os_unfair_lock_lock(&lock);
    if (!asked) asked = [NSMutableSet new];
    bool first = ![asked containsObject:@(pid)];
    [asked addObject:@(pid)];
    os_unfair_lock_unlock(&lock);
    if (first) AXUIElementSetAttributeValue(app, CFSTR("AXManualAccessibility"), kCFBooleanTrue);
    return first;
}

static Obj *front(void) {
    pid_t pid = front_pid();
    NSRunningApplication *a = pid > 0 && pid != getpid() ? [NSRunningApplication runningApplicationWithProcessIdentifier:pid] : nil;
    if (!a) return @{};
    NSDictionary *info = a.bundleURL ? [NSBundle bundleWithURL:a.bundleURL].infoDictionary : nil;
    NSMutableArray *schemes = [NSMutableArray new];
    for (id t in list(info[@"CFBundleURLTypes"]))
        if ([t isKindOfClass:NSDictionary.class]) for (id s in list(t[@"CFBundleURLSchemes"])) if ([s isKindOfClass:NSString.class]) [schemes addObject:s];
    return @{@"id": a.bundleIdentifier ?: @"", @"name": a.localizedName ?: @"", @"pid": @(pid), @"schemes": schemes, @"category": text(info[@"LSApplicationCategoryType"])};
}

static NSString *page_url(id area) {
    id v = ax(EL(area), kAXURLAttribute);
    if ([v isKindOfClass:NSURL.class]) return [v absoluteString];
    return text(v);
}

/* Addresses of the page in front, best first: the page the keyboard is in, else a search of the
 * front window for the page or the address field. Blood keeps the host only. */
static NSArray *page_addresses(id app, CFAbsoluteTime deadline) {
    id el = ax(EL(app), kAXFocusedUIElementAttribute), top = nil;
    for (int i = 0; i < 48 && is_element(el) && CFAbsoluteTimeGetCurrent() < deadline; i++) {
        NSString *r = role_of(el);
        if ([r isEqualToString:@"AXWebArea"]) top = el;
        if ([r isEqualToString:@"AXWindow"] || [r isEqualToString:@"AXApplication"]) break;
        el = ax(EL(el), kAXParentAttribute);
    }
    if (top) { NSString *u = page_url(top); if ([u hasPrefix:@"http"]) return @[u]; }
    id win = ax(EL(app), kAXFocusedWindowAttribute) ?: ax(EL(app), kAXMainWindowAttribute);
    if (!is_element(win)) return @[];
    NSMutableArray *out = [NSMutableArray new], *todo = [NSMutableArray arrayWithObject:@[win, @0, @NO]];
    for (NSUInteger at = 0; at < todo.count && at < 400 && CFAbsoluteTimeGetCurrent() < deadline; at++) {
        id e = todo[at][0];
        int depth = [todo[at][1] intValue];
        bool bar = [todo[at][2] boolValue];
        NSString *r = role_of(e);
        if ([r isEqualToString:@"AXWebArea"]) {
            NSString *u = page_url(e);
            if ([u hasPrefix:@"http"]) { [out addObject:u]; return out; }
            continue; /* not inside a page */
        }
        if (bar && ([r isEqualToString:@"AXTextField"] || [r isEqualToString:@"AXComboBox"])) {
            NSString *u = text(ax(EL(e), kAXValueAttribute));
            if (u.length && [u containsString:@"."]) [out addObject:u];
            continue;
        }
        if (depth >= 14) continue;
        for (id k in list(ax(EL(e), kAXChildrenAttribute)))
            if (is_element(k)) { AXUIElementSetMessagingTimeout(EL(k), .05f); [todo addObject:@[k, @(depth + 1), @(bar || [r isEqualToString:@"AXToolbar"])]]; }
    }
    return out;
}

/* {urls (browsers only), title (when asked for), single_line} */
static Obj *front_more(pid_t pid, bool browser, bool title) {
    if (!trusted() || pid <= 0) return @{};
    id app = CFBridgingRelease(AXUIElementCreateApplication(pid));
    AXUIElementSetMessagingTimeout(EL(app), .05f);
    CFAbsoluteTime start = CFAbsoluteTimeGetCurrent();
    bool first = ask_for_tree(EL(app), pid);
    CFAbsoluteTime deadline = start + (first && browser ? .2 : .05);
    NSMutableDictionary *out = [NSMutableDictionary new];
    if (browser) {
        NSArray *u = page_addresses(app, deadline);
        while (!u.count && first && CFAbsoluteTimeGetCurrent() + .03 < deadline) { usleep(30000); u = page_addresses(app, deadline); }
        out[@"urls"] = u;
    } else if (title) {
        id w = ax(EL(app), kAXFocusedWindowAttribute);
        out[@"title"] = is_element(w) ? text(ax(EL(w), kAXTitleAttribute)) : @"";
    }
    if (CFAbsoluteTimeGetCurrent() - start < .2) {
        id el = ax(EL(app), kAXFocusedUIElementAttribute);
        NSString *r = is_element(el) ? role_of(el) : @"";
        out[@"single_line"] = @([@[@"AXTextField", @"AXSearchField", @"AXComboBox"] containsObject:r]);
    }
    return out;
}

static id focused_app(pid_t *pid) {
    if (!trusted()) return nil;
    id sys = CFBridgingRelease(AXUIElementCreateSystemWide());
    AXUIElementSetMessagingTimeout(EL(sys), .25f);
    id app = ax(EL(sys), kAXFocusedApplicationAttribute);
    if (!is_element(app) || AXUIElementGetPid(EL(app), pid) != kAXErrorSuccess || *pid == getpid()) return nil;
    AXUIElementSetMessagingTimeout(EL(app), .25f);
    return app;
}

/* The selected text, "" for none. Never from a password field. */
static NSString *selection(void) {
    pid_t pid = 0;
    id app = focused_app(&pid);
    if (!app) return @"";
    int tries = ask_for_tree(EL(app), pid) ? 5 : 1; /* kept short: recording starts after this */
    for (int i = 0; i < tries; i++) {
        if (i) usleep(10000);
        id el = ax(EL(app), kAXFocusedUIElementAttribute);
        if (!is_element(el)) continue;
        AXUIElementSetMessagingTimeout(EL(el), .25f);
        if ([role_of(el) isEqualToString:@"AXSecureTextField"] || [text(ax(EL(el), kAXSubroleAttribute)) isEqualToString:@"AXSecureTextField"]) return @"";
        id t = ax(EL(el), kAXSelectedTextAttribute);
        if ([t isKindOfClass:NSString.class]) return t;
    }
    return @"";
}

static Obj *read_focus(id app) {
    CFTypeRef raw = NULL;
    AXError e = AXUIElementCopyAttributeValue(EL(app), kAXFocusedUIElementAttribute, &raw);
    if (e == kAXErrorNoValue) return @{@"state": @"nothing"};
    id el = raw ? CFBridgingRelease(raw) : nil;
    if (e != kAXErrorSuccess || !is_element(el)) return @{@"state": @"unreadable"};
    AXUIElementSetMessagingTimeout(EL(el), .25f);
    id editable = ax(EL(el), CFSTR("AXEditable"));
    Boolean settable = false;
    AXUIElementIsAttributeSettable(EL(el), kAXSelectedTextRangeAttribute, &settable);
    return @{@"state": @"element", @"role": role_of(el), @"editable": [editable isKindOfClass:NSNumber.class] ? @([editable boolValue]) : @-1,
             @"selection_settable": @((bool)settable)};
}

static NSString *app_kind(pid_t pid, bool browser) {
    NSRunningApplication *a = [NSRunningApplication runningApplicationWithProcessIdentifier:pid];
    NSString *id = a.bundleIdentifier ?: @"", *path = a.bundleURL.path ?: @"";
    if ([id isEqualToString:@"com.apple.finder"]) return @"finder";
    NSFileManager *fm = NSFileManager.defaultManager;
    NSString *fw = [path stringByAppendingPathComponent:@"Contents/Frameworks"];
    bool web = browser || !id.length || [id hasPrefix:@"com.apple.Safari.WebApp"] || [id isEqualToString:@"com.apple.MobileSMS"] ||
               [fm fileExistsAtPath:[fw stringByAppendingPathComponent:@"Electron Framework.framework"]] ||
               [fm fileExistsAtPath:[fw stringByAppendingPathComponent:@"Chromium Embedded Framework.framework"]] ||
               [NSBundle bundleWithPath:path].infoDictionary[@"UIDeviceFamily"]; /* Catalyst */
    return web ? @"web" : @"native";
}

/* ── pasting ────────────────────────────────────────────────────────────────────────────────── */

static dispatch_queue_t typing; /* one thing at a time, off the main thread */

/* Brings `pid` back to the front: true when it is there. */
static bool refocus(pid_t pid) {
    NSRunningApplication *a = [NSRunningApplication runningApplicationWithProcessIdentifier:pid];
    if (!a || a.terminated) return false;
    if (front_pid() == pid) return true;
    if (trusted()) {
        id app = CFBridgingRelease(AXUIElementCreateApplication(pid));
        AXUIElementSetMessagingTimeout(EL(app), .25f);
        AXUIElementSetAttributeValue(EL(app), kAXFrontmostAttribute, kCFBooleanTrue);
    }
    [a activateWithOptions:0];
    for (int i = 0; i < 35; i++) {
        if (front_pid() == pid) { usleep(60000); return true; }
        usleep(20000);
    }
    return false;
}

static void prepare(uint64_t job, pid_t pid, bool browser) {
    dispatch_async(typing, ^{ @autoreleasepool {
        if (pid > 0 && !refocus(pid)) return post(@{@"ev": @"prepared", @"id": @(job), @"ok": @NO});
        pid_t now = 0;
        id app = focused_app(&now);
        NSMutableDictionary *f = [@{@"state": @"unreadable"} mutableCopy];
        NSString *kind = app ? app_kind(now, browser) : @"web";
        if (app) {
            bool first = ask_for_tree(EL(app), now);
            f = [read_focus(app) mutableCopy];
            /* a tree only just asked for may still be building: look again for a moment */
            for (int i = 0; first && [kind isEqualToString:@"native"] && i < 10; i++) {
                if ([f[@"selection_settable"] boolValue] || [@[@"AXTextField", @"AXTextArea", @"AXComboBox", @"AXSearchField"] containsObject:text(f[@"role"])]) break;
                usleep(40000);
                f = [read_focus(app) mutableCopy];
            }
        }
        f[@"app"] = kind;
        post(@{@"ev": @"prepared", @"id": @(job), @"ok": @YES, @"focus": f});
    } });
}

static bool copy_text(NSString *t) {
    NSPasteboard *pb = NSPasteboard.generalPasteboard;
    for (int i = 0; i < 5; i++) {
        if (i) usleep(40000);
        [pb clearContents];
        if ([pb setString:t forType:NSPasteboardTypeString]) return true;
    }
    return false;
}

static NSString *press(CGKeyCode key, CGEventFlags flags) {
    /* the shortcut may still be held: some apps look at the keyboard itself */
    for (int i = 0; i < 26; i++) {
        if (!(CGEventSourceFlagsState(kCGEventSourceStateHIDSystemState) & (kCGEventFlagMaskShift | kCGEventFlagMaskControl | kCGEventFlagMaskAlternate))) break;
        usleep(15000);
    }
    CGEventSourceRef src = CGEventSourceCreate(kCGEventSourceStatePrivate);
    CGEventRef down = CGEventCreateKeyboardEvent(src, key, true), up = CGEventCreateKeyboardEvent(src, key, false);
    if (src) CFRelease(src);
    bool ok = down && up;
    if (ok) {
        CGEventSetFlags(down, flags);
        CGEventSetFlags(up, flags);
        CGEventPost(kCGHIDEventTap, down);
        usleep(8000);
        CGEventPost(kCGHIDEventTap, up);
    }
    if (down) CFRelease(down);
    if (up) CFRelease(up);
    return ok ? @"" : @"Keyboard access unavailable";
}

static NSArray *saved_board;   /* what to put back; touched on `typing` only */
static NSInteger saved_stamp, saved_for;

static NSArray *read_board(NSPasteboard *pb) {
    NSMutableArray *out = [NSMutableArray new];
    for (NSPasteboardItem *i in pb.pasteboardItems) {
        NSPasteboardItem *c = [NSPasteboardItem new];
        for (NSPasteboardType t in i.types) { NSData *d = [i dataForType:t]; if (d) [c setData:d forType:t]; }
        if (c.types.count) [out addObject:c];
    }
    return pb.pasteboardItems.count && !out.count ? nil : out;
}

/* ⌘V with the text on the clipboard; with `restore`, the old clipboard comes back 1.5 s later unless
 * something else was copied meanwhile. `error` is empty when the keys were sent. */
static void paste(uint64_t job, NSString *t, bool restore) {
    dispatch_async(typing, ^{ @autoreleasepool {
        NSPasteboard *pb = NSPasteboard.generalPasteboard;
        /* two pastes in a row: bring back what was there before the first */
        NSArray *old = !restore ? nil : saved_board && saved_stamp == pb.changeCount ? saved_board : read_board(pb);
        saved_board = nil;
        NSString *err = copy_text(t) ? @"" : @"the clipboard is busy";
        NSInteger stamp = pb.changeCount;
        if (!err.length) { usleep(30000); err = press(kVK_ANSI_V, kCGEventFlagMaskCommand); }
        if (!err.length && old) {
            saved_board = old;
            saved_stamp = stamp;
            NSInteger mine = ++saved_for;
            dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 1500 * NSEC_PER_MSEC), typing, ^{
                if (mine != saved_for || !saved_board) return;
                NSArray *back = saved_board;
                saved_board = nil;
                NSPasteboard *b = NSPasteboard.generalPasteboard;
                if (b.changeCount != stamp) return;
                [b clearContents];
                if (back.count) [b writeObjects:back];
            });
        }
        post(@{@"ev": @"pasted", @"id": @(job), @"error": err});
    } });
}

/* ── child processes ────────────────────────────────────────────────────────────────────────── */

@interface Child : NSObject {
  @public
    pid_t pid;
    int in;
    bool reaped;
}
@end
@implementation Child
@end
static NSMutableDictionary<NSNumber *, Child *> *children; /* guarded by itself */

static char **c_strings(NSArray *a) {
    char **out = calloc(a.count + 1, sizeof *out);
    for (NSUInteger i = 0; out && i < a.count; i++) out[i] = strdup(text(a[i]).UTF8String ?: "");
    return out;
}
static void free_strings(char **s) {
    if (!s) return;
    for (char **p = s; *p; p++) free(*p);
    free(s);
}

/* The whole group: a wrapper such as the npm `codex` launcher runs the real program as a child. Only
 * while it hasn't been reaped, so a reused process number is never hit. */
static void kill_child(uint64_t job) {
    @synchronized(children) {
        Child *c = children[@(job)];
        if (c && !c->reaped) { killpg(c->pid, SIGKILL); kill(c->pid, SIGKILL); }
    }
}

static void kill_children(void) {
    @synchronized(children) { for (Child *c in children.allValues) if (!c->reaped) killpg(c->pid, SIGKILL); }
}

/* argv[0] is a full path. Each line it prints is an event; `exit` comes last, with the end of what it
 * wrote to its error output. Its input stays open until `child_write`. */
static NSString *spawn(uint64_t job, Obj *cmd) {
    NSArray *argv = list(cmd[@"argv"]);
    if (!argv.count) return @"nothing to run";
    int in[2] = {-1, -1}, out[2] = {-1, -1}, err[2] = {-1, -1};
    if (pipe(in) || pipe(out) || pipe(err)) {
        for (int i = 0; i < 2; i++) { if (in[i] >= 0) close(in[i]); if (out[i] >= 0) close(out[i]); if (err[i] >= 0) close(err[i]); }
        return @"too many open files";
    }
    posix_spawn_file_actions_t fa;
    posix_spawn_file_actions_init(&fa);
    posix_spawn_file_actions_adddup2(&fa, in[0], 0);
    posix_spawn_file_actions_adddup2(&fa, out[1], 1);
    posix_spawn_file_actions_adddup2(&fa, err[1], 2);
    NSString *cwd = text(cmd[@"path"]);
    if (cwd.length) posix_spawn_file_actions_addchdir_np(&fa, cwd.fileSystemRepresentation);
    posix_spawnattr_t at;
    posix_spawnattr_init(&at);
    /* everything else stays closed in the child; it leads its own process group */
    posix_spawnattr_setflags(&at, POSIX_SPAWN_CLOEXEC_DEFAULT | POSIX_SPAWN_SETPGROUP | POSIX_SPAWN_SETSIGDEF | POSIX_SPAWN_SETSIGMASK);
    posix_spawnattr_setpgroup(&at, 0);
    sigset_t sigs;
    sigfillset(&sigs);
    posix_spawnattr_setsigdefault(&at, &sigs);
    sigemptyset(&sigs);
    posix_spawnattr_setsigmask(&at, &sigs);
    NSMutableDictionary *env = [NSProcessInfo.processInfo.environment mutableCopy];
    for (NSString *e in list(cmd[@"env"])) {
        NSRange eq = [text(e) rangeOfString:@"="];
        if (eq.location != NSNotFound) env[[e substringToIndex:eq.location]] = [e substringFromIndex:eq.location + 1];
    }
    NSMutableArray *pairs = [NSMutableArray new];
    [env enumerateKeysAndObjectsUsingBlock:^(NSString *k, NSString *v, BOOL *stop) { [pairs addObject:[NSString stringWithFormat:@"%@=%@", k, v]]; }];
    char **args = c_strings(argv), **envp = c_strings(pairs);
    pid_t pid = 0;
    int rc = args && envp ? posix_spawn(&pid, args[0], &fa, &at, args, envp) : ENOMEM;
    free_strings(args);
    free_strings(envp);
    posix_spawn_file_actions_destroy(&fa);
    posix_spawnattr_destroy(&at);
    close(in[0]); close(out[1]); close(err[1]);
    if (rc) { close(in[1]); close(out[0]); close(err[0]); return @(strerror(rc)); }
    fcntl(in[1], F_SETFD, FD_CLOEXEC);
    fcntl(in[1], F_SETNOSIGPIPE, 1);

    Child *c = [Child new];
    c->pid = pid;
    c->in = in[1];
    @synchronized(children) { children[@(job)] = c; }

    int o = out[0], e = err[0];
    NSMutableData *tail = [NSMutableData new];
    dispatch_group_t done = dispatch_group_create();
    dispatch_queue_t q = dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0);
    dispatch_group_enter(done);
    [NSThread detachNewThreadWithBlock:^{ /* errors: only the end is kept */
        char buf[4096];
        ssize_t n;
        while ((n = read(e, buf, sizeof buf)) > 0) @synchronized(tail) {
            [tail appendBytes:buf length:(NSUInteger)n];
            if (tail.length > 8192) [tail replaceBytesInRange:NSMakeRange(0, tail.length - 8192) withBytes:NULL length:0];
        }
        close(e);
    }];
    [NSThread detachNewThreadWithBlock:^{ /* output, by line */
        NSMutableData *line = [NSMutableData new];
        char buf[65536];
        ssize_t n;
        void (^send)(void) = ^{ @autoreleasepool {
            NSString *s = [[NSString alloc] initWithData:line encoding:NSUTF8StringEncoding] ?: [[NSString alloc] initWithData:line encoding:NSISOLatin1StringEncoding];
            post(@{@"ev": @"line", @"id": @(job), @"text": s ?: @""});
            line.length = 0;
        } };
        while ((n = read(o, buf, sizeof buf)) > 0) {
            for (char *p = buf, *end = buf + n; p < end;) {
                char *nl = memchr(p, '\n', (size_t)(end - p));
                [line appendBytes:p length:(NSUInteger)((nl ?: end) - p)];
                if (nl || line.length > 16u << 20) send();
                p = nl ? nl + 1 : end;
            }
        }
        if (line.length) send();
        close(o);
        dispatch_group_leave(done);
    }];
    [NSThread detachNewThreadWithBlock:^{ @autoreleasepool {
        siginfo_t si;
        while (waitid(P_PID, (id_t)pid, &si, WEXITED | WNOWAIT) == -1 && errno == EINTR) {}
        int st = 0;
        @synchronized(children) {
            waitpid(pid, &st, 0);
            c->reaped = true;
            if (c->in >= 0) { close(c->in); c->in = -1; }
            [children removeObjectForKey:@(job)];
        }
        /* something it started may hold the pipe open: take what has arrived */
        dispatch_group_wait(done, dispatch_time(DISPATCH_TIME_NOW, 500 * NSEC_PER_MSEC));
        usleep(20000);
        NSString *t;
        @synchronized(tail) { t = [[NSString alloc] initWithData:tail encoding:NSUTF8StringEncoding] ?: [[NSString alloc] initWithData:tail encoding:NSISOLatin1StringEncoding]; }
        post(@{@"ev": @"exit", @"id": @(job), @"n": @(WIFEXITED(st) ? WEXITSTATUS(st) : 128 + WTERMSIG(st)), @"text": t ?: @""});
    } }];
    (void)q;
    return @"";
}

/* Writes everything, then closes the input. On its own thread: a program that isn't reading must not block Murmur. */
static void child_write(uint64_t job, NSString *t) {
    int fd = -1;
    @synchronized(children) {
        Child *c = children[@(job)];
        if (c) { fd = c->in; c->in = -1; }
    }
    if (fd < 0) return;
    NSData *d = [t dataUsingEncoding:NSUTF8StringEncoding];
    [NSThread detachNewThreadWithBlock:^{
        const char *p = d.bytes;
        size_t left = d.length;
        while (left) {
            ssize_t n = write(fd, p, left);
            if (n < 0 && errno == EINTR) continue;
            if (n <= 0) break;
            p += n;
            left -= (size_t)n;
        }
        close(fd);
    }];
}

/* ── web requests ───────────────────────────────────────────────────────────────────────────── */

/* Never follows a redirect: the requests carry keys and logins meant for one address. */
@interface NoRedirect : NSObject <NSURLSessionTaskDelegate>
@end
@implementation NoRedirect
- (void)URLSession:(NSURLSession *)s task:(NSURLSessionTask *)t willPerformHTTPRedirection:(NSHTTPURLResponse *)r newRequest:(NSURLRequest *)n
    completionHandler:(void (^)(NSURLRequest *))done { done(nil); }
@end

static void http(uint64_t job, Obj *cmd) {
    static NSURLSession *session;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        NSURLSessionConfiguration *c = NSURLSessionConfiguration.ephemeralSessionConfiguration;
        c.HTTPShouldSetCookies = NO;
        c.URLCache = nil;
        c.TLSMinimumSupportedProtocolVersion = tls_protocol_version_TLSv12;
        session = [NSURLSession sessionWithConfiguration:c delegate:[NoRedirect new] delegateQueue:nil];
    });
    NSURL *url = [NSURL URLWithString:text(cmd[@"url"])];
    if (![url.scheme isEqualToString:@"https"]) return post(@{@"ev": @"http", @"id": @(job), @"error": @"not a secure address"});
    NSMutableURLRequest *r = [NSMutableURLRequest requestWithURL:url];
    r.HTTPMethod = text(cmd[@"method"]).length ? cmd[@"method"] : @"GET";
    r.timeoutInterval = MAX(1, number(cmd[@"ms"]) / 1000);
    for (NSString *h in list(cmd[@"env"])) { /* "Name: value" */
        NSRange c = [text(h) rangeOfString:@": "];
        if (c.location != NSNotFound) [r setValue:[h substringFromIndex:c.location + 2] forHTTPHeaderField:[h substringToIndex:c.location]];
    }
    NSString *file = text(cmd[@"path"]);
    if (file.length) { /* one file, as a form */
        NSData *d = [NSData dataWithContentsOfFile:file];
        if (!d) return post(@{@"ev": @"http", @"id": @(job), @"error": @"the recording couldn't be read"});
        NSString *b = [@"murmur-" stringByAppendingString:NSUUID.UUID.UUIDString];
        NSMutableData *m = [NSMutableData new];
        [m appendData:[[NSString stringWithFormat:@"--%@\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\nContent-Type: audio/wav\r\n\r\n", b] dataUsingEncoding:NSUTF8StringEncoding]];
        [m appendData:d];
        [m appendData:[[NSString stringWithFormat:@"\r\n--%@--\r\n", b] dataUsingEncoding:NSUTF8StringEncoding]];
        [r setValue:[@"multipart/form-data; boundary=" stringByAppendingString:b] forHTTPHeaderField:@"Content-Type"];
        r.HTTPBody = m;
    } else if (text(cmd[@"text"]).length) r.HTTPBody = [cmd[@"text"] dataUsingEncoding:NSUTF8StringEncoding];
    [[session dataTaskWithRequest:r completionHandler:^(NSData *d, NSURLResponse *resp, NSError *e) { @autoreleasepool {
        if (e) return post(@{@"ev": @"http", @"id": @(job), @"error": e.code == NSURLErrorTimedOut ? @"timed out" : e.localizedDescription ?: @"no connection"});
        NSString *body = d.length < 32u << 20 ? [[NSString alloc] initWithData:d encoding:NSUTF8StringEncoding] : nil;
        post(@{@"ev": @"http", @"id": @(job), @"n": @(((NSHTTPURLResponse *)resp).statusCode), @"text": body ?: @""});
    } }] resume];
}

/* ── Apple's speech recognition ─────────────────────────────────────────────────────────────── */

static SFSpeechRecognizer *recognizer(NSString *tag) {
    SFSpeechRecognizer *r = tag.length ? [[SFSpeechRecognizer alloc] initWithLocale:[NSLocale localeWithLocaleIdentifier:tag]] : nil;
    return r ?: [SFSpeechRecognizer new];
}

/* "heard" with text, or an error. `private`: only ever on this Mac. */
static void apple_hear(uint64_t job, NSString *path, NSString *tag, NSArray *vocab, bool private, bool retry) {
    SFSpeechRecognizer *r = recognizer(tag);
    bool local = r.supportsOnDeviceRecognition;
    void (^fail)(NSString *) = ^(NSString *e) { post(@{@"ev": @"heard", @"id": @(job), @"error": e}); };
    if (SFSpeechRecognizer.authorizationStatus != SFSpeechRecognizerAuthorizationStatusAuthorized)
        return fail(@"Allow Speech Recognition for Murmur in System Settings → Privacy & Security.");
    if (!r) return fail(@"Speech recognition doesn't support this language");
    if (private && !local) return fail(@"This Mac can't recognize speech on-device, so the wake word is off");
    if (!r.available) return fail(@"Speech recognition is unavailable right now");
    SFSpeechURLRecognitionRequest *q = [[SFSpeechURLRecognitionRequest alloc] initWithURL:[NSURL fileURLWithPath:path]];
    q.shouldReportPartialResults = NO;
    q.addsPunctuation = YES;
    q.requiresOnDeviceRecognition = private || (local && !retry);
    if (vocab.count) q.contextualStrings = [vocab subarrayWithRange:NSMakeRange(0, MIN(vocab.count, 100u))];
    __block bool over = false; /* handlers and the timer below all run on the main queue */
    void (^end)(NSString *, NSString *) = ^(NSString *t, NSString *e) {
        if (over) return;
        over = true;
        /* heard nothing on this Mac: once more with Apple's online recognizer */
        if (local && !retry && !private && !t.length) return apple_hear(job, path, tag, vocab, false, true);
        if (e) fail(e); else post(@{@"ev": @"heard", @"id": @(job), @"text": t ?: @""});
    };
    SFSpeechRecognitionTask *task = [r recognitionTaskWithRequest:q resultHandler:^(SFSpeechRecognitionResult *res, NSError *err) {
        if (err) end(@"", err.code == 1110 || err.code == 203 ? nil : [@"Speech recognition failed: " stringByAppendingString:err.localizedDescription ?: @""]);
        else if (res.isFinal) end(res.bestTranscription.formattedString, nil);
    }];
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 45 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
        if (!over) { [task cancel]; over = true; fail(@"Speech recognition timed out"); }
    });
}

/* ── permissions, keychain, the rest ────────────────────────────────────────────────────────── */

static NSString *mic_state(void) {
    switch ([AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio]) {
        case AVAuthorizationStatusAuthorized: return @"granted";
        case AVAuthorizationStatusNotDetermined: return @"not_asked";
        default: return @"denied";
    }
}

static Obj *permissions(void) {
    SFSpeechRecognizerAuthorizationStatus s = SFSpeechRecognizer.authorizationStatus;
    NSString *exe = NSBundle.mainBundle.bundlePath;
    return @{@"mic": mic_state(), @"accessibility": @(trusted()), @"on_device": @([SFSpeechRecognizer new].supportsOnDeviceRecognition),
             @"speech": s == SFSpeechRecognizerAuthorizationStatusAuthorized ? @"granted" : s == SFSpeechRecognizerAuthorizationStatusNotDetermined ? @"not_asked" :
                        s == SFSpeechRecognizerAuthorizationStatusRestricted ? @"restricted" : @"denied",
             @"not_installed": @((bool)([exe hasPrefix:@"/Volumes/"] || [exe containsString:@"/AppTranslocation/"]))};
}

static void open_pane(NSString *which) {
    NSString *a = [which isEqualToString:@"mic"] ? @"Privacy_Microphone" : [which isEqualToString:@"speech"] ? @"Privacy_SpeechRecognition" : @"Privacy_Accessibility";
    [NSWorkspace.sharedWorkspace openURL:[NSURL URLWithString:[@"x-apple.systempreferences:com.apple.preference.security?" stringByAppendingString:a]]];
}

/* macOS's own prompt, which also puts Murmur in the Accessibility list. */
static bool request_accessibility(void) {
    if (CGRequestPostEventAccess()) return true;
    return AXIsProcessTrustedWithOptions((__bridge CFDictionaryRef)@{(__bridge id)kAXTrustedCheckOptionPrompt: @YES});
}

/* Ends in a "permission" event once the person has answered. */
static void request(uint64_t job, NSString *which) {
    void (^done)(void) = ^{ post(@{@"ev": @"permission", @"id": @(job)}); };
    if ([which isEqualToString:@"mic"]) {
        if ([mic_state() isEqualToString:@"denied"]) open_pane(which);
        [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio completionHandler:^(BOOL ok) { done(); }];
    } else if ([which isEqualToString:@"speech"]) {
        SFSpeechRecognizerAuthorizationStatus s = SFSpeechRecognizer.authorizationStatus;
        if (s != SFSpeechRecognizerAuthorizationStatusAuthorized && s != SFSpeechRecognizerAuthorizationStatusNotDetermined) open_pane(which);
        [SFSpeechRecognizer requestAuthorization:^(SFSpeechRecognizerAuthorizationStatus x) { done(); }];
    } else {
        if (!request_accessibility()) open_pane(@"accessibility");
        done();
    }
}

static NSMutableDictionary *key_query(NSString *name) {
    return [@{(id)kSecClass: (id)kSecClassGenericPassword, (id)kSecAttrService: NSBundle.mainBundle.bundleIdentifier ?: @"app.murmur.blood", (id)kSecAttrAccount: name} mutableCopy];
}
static NSString *secret(NSString *name) {
    NSMutableDictionary *q = key_query(name);
    q[(id)kSecReturnData] = @YES;
    CFTypeRef out = NULL;
    if (SecItemCopyMatching((__bridge CFDictionaryRef)q, &out) != errSecSuccess) return @"";
    return [[NSString alloc] initWithData:CFBridgingRelease(out) encoding:NSUTF8StringEncoding] ?: @"";
}
static NSString *set_secret(NSString *name, NSString *value) {
    NSMutableDictionary *q = key_query(name);
    if (!value.length) { SecItemDelete((__bridge CFDictionaryRef)q); return @""; }
    NSDictionary *v = @{(id)kSecValueData: [value dataUsingEncoding:NSUTF8StringEncoding], (id)kSecAttrAccessible: (id)kSecAttrAccessibleWhenUnlockedThisDeviceOnly};
    /* replaced in place: if that fails, the old key is still there */
    OSStatus s = SecItemUpdate((__bridge CFDictionaryRef)q, (__bridge CFDictionaryRef)v);
    if (s == errSecItemNotFound) { [q addEntriesFromDictionary:v]; s = SecItemAdd((__bridge CFDictionaryRef)q, NULL); }
    return s == errSecSuccess ? @"" : [NSString stringWithFormat:@"The keychain refused the key (%d).", (int)s];
}

/* Runs `command` in a visible Terminal window, from a file at `path` that only this user can touch.
 * Telling Terminal by Apple events instead would need one more permission. */
static NSString *open_terminal(NSString *command, NSString *path) {
    NSData *d = [[NSString stringWithFormat:@"#!/bin/zsh -l\nclear\n%@\necho\necho 'You can close this window and go back to Murmur.'\n", command] dataUsingEncoding:NSUTF8StringEncoding];
    unlink(path.fileSystemRepresentation);
    int fd = open(path.fileSystemRepresentation, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0700);
    bool ok = fd >= 0 && write(fd, d.bytes, d.length) == (ssize_t)d.length;
    if (fd >= 0) close(fd);
    NSURL *app = [NSWorkspace.sharedWorkspace URLForApplicationWithBundleIdentifier:@"com.apple.Terminal"];
    if (!ok || !app) return @"Terminal couldn't be opened.";
    [NSWorkspace.sharedWorkspace openURLs:@[[NSURL fileURLWithPath:path]] withApplicationAtURL:app configuration:[NSWorkspaceOpenConfiguration configuration]
                        completionHandler:^(NSRunningApplication *a, NSError *e) { if (e) post(@{@"ev": @"trouble", @"text": @"Terminal couldn't be opened"}); }];
    return @"";
}

static void emit(NSString *win, NSString *ev, NSString *json) {
    NSString *js = [NSString stringWithFormat:@"window.__murmur?.(\"%@\",%@)", ev, json.length ? json : @"null"];
    if (!win.length || [win isEqualToString:@"main"]) [main_view evaluateJavaScript:js completionHandler:nil];
    if (!win.length || [win isEqualToString:@"overlay"]) [pill_view evaluateJavaScript:js completionHandler:nil];
}

/* ── the two calls ──────────────────────────────────────────────────────────────────────────── */

static Obj *start(Obj *cmd) {
    signal(SIGPIPE, SIG_IGN);
    testing = [cmd[@"flag"] boolValue];
    NSString *id = NSBundle.mainBundle.bundleIdentifier;
    if (id && !testing) for (NSRunningApplication *a in [NSRunningApplication runningApplicationsWithBundleIdentifier:id])
        if (a.processIdentifier != getpid()) { [a activateWithOptions:0]; return @{@"error": @"already running"}; }
    resources = text(cmd[@"path"]).length ? cmd[@"path"] : NSBundle.mainBundle.resourcePath;
    children = [NSMutableDictionary new];
    replies = [NSMutableDictionary new];
    typing = dispatch_queue_create("app.murmur.typing", DISPATCH_QUEUE_SERIAL);
    delegate = [Delegate new];
    [NSApplication sharedApplication];
    NSApp.delegate = delegate;
    /* a menu-bar app for good: only those may show windows over other apps' full-screen Spaces */
    NSApp.activationPolicy = NSApplicationActivationPolicyAccessory;
    EventTypeSpec kinds[] = {{kEventClassKeyboard, kEventHotKeyPressed}, {kEventClassKeyboard, kEventHotKeyReleased}};
    InstallApplicationEventHandler(NewEventHandlerUPP(on_key), 2, kinds, NULL, NULL);
    build_menus(cmd);
    build_windows();
    [NSApp finishLaunching];
    return @{@"text": resources, @"name": NSBundle.mainBundle.executablePath ?: @""};
}

static Obj *run(Obj *c) {
    NSString *op = text(c[@"op"]), *t = text(c[@"text"]), *path = text(c[@"path"]);
    uint64_t job = (uint64_t)number(c[@"id"]);
    bool flag = [c[@"flag"] isKindOfClass:NSNumber.class] && [c[@"flag"] boolValue];
    int64_t n = (int64_t)number(c[@"n"]);
    if ([op isEqualToString:@"emit"]) { emit(text(c[@"win"]), text(c[@"name"]), t); return nil; }
    if ([op isEqualToString:@"reply"]) {
        void (^r)(id, NSString *) = replies[@(job)];
        [replies removeObjectForKey:@(job)];
        if (r) { if (flag) r(t.length ? t : nil, nil); else r(nil, t.length ? t : @"failed"); }
        return nil;
    }
    if ([op isEqualToString:@"mic"]) { if (flag) return mic_start(); mic_stop(); return nil; }
    if ([op isEqualToString:@"front"]) return front();
    if ([op isEqualToString:@"front_more"]) return front_more((pid_t)n, flag, [t isEqualToString:@"title"]);
    if ([op isEqualToString:@"selection"]) return @{@"text": selection()};
    if ([op isEqualToString:@"prepare"]) { prepare(job, (pid_t)n, flag); return nil; }
    if ([op isEqualToString:@"paste"]) { paste(job, t, flag); return nil; }
    if ([op isEqualToString:@"return"]) return @{@"error": press(kVK_Return, 0)};
    if ([op isEqualToString:@"copy"]) return @{@"ok": @(copy_text(t))};
    if ([op isEqualToString:@"spawn"]) return @{@"error": spawn(job, c)};
    if ([op isEqualToString:@"write"]) { child_write(job, t); return nil; }
    if ([op isEqualToString:@"kill"]) { kill_child(job); return nil; }
    if ([op isEqualToString:@"http"]) { http(job, c); return nil; }
    if ([op isEqualToString:@"hear"]) { apple_hear(job, path, t, list(c[@"argv"]), flag, false); return nil; }
    if ([op isEqualToString:@"permissions"]) return permissions();
    if ([op isEqualToString:@"request"]) { request(job, t); return nil; }
    if ([op isEqualToString:@"pane"]) { open_pane(t); return nil; }
    if ([op isEqualToString:@"shortcut"]) return @{@"error": set_shortcut(t)};
    if ([op isEqualToString:@"escape"]) { set_escape(flag); return nil; }
    if ([op isEqualToString:@"chime"]) { chime(t); return nil; }
    if ([op isEqualToString:@"pill"]) { if (flag) place_pill(); return nil; }
    if ([op isEqualToString:@"pill_clicks"]) { pill.ignoresMouseEvents = !flag; return nil; }
    if ([op isEqualToString:@"show"]) {
        [main_window deminiaturize:nil];
        [NSApp activateIgnoringOtherApps:YES];
        [main_window makeKeyAndOrderFront:nil];
        return nil;
    }
    if ([op isEqualToString:@"menu"]) {
        NSMenuItem *i = menu_items[text(c[@"name"])];
        if (t.length) i.title = t;
        i.state = flag ? NSControlStateValueOn : NSControlStateValueOff;
        return nil;
    }
    if ([op isEqualToString:@"secret"]) return @{@"text": secret(t)};
    if ([op isEqualToString:@"set_secret"]) return @{@"error": set_secret(text(c[@"name"]), t)};
    if ([op isEqualToString:@"login_item"]) return @{@"ok": @((bool)(SMAppService.mainAppService.status == SMAppServiceStatusEnabled))};
    if ([op isEqualToString:@"set_login_item"]) {
        NSError *e = nil;
        BOOL ok = flag ? [SMAppService.mainAppService registerAndReturnError:&e] : [SMAppService.mainAppService unregisterAndReturnError:&e];
        return @{@"error": ok ? @"" : e.localizedDescription ?: @"macOS refused."};
    }
    if ([op isEqualToString:@"trouble"]) { post(@{@"ev": @"trouble", @"text": t}); return nil; }
    if ([op isEqualToString:@"running"]) return @{@"ok": @((bool)([NSRunningApplication runningApplicationsWithBundleIdentifier:t].count > 0))};
    if ([op isEqualToString:@"find"]) { /* the first of argv (folders) that has an executable `text` */
        for (NSString *d in list(c[@"argv"])) {
            NSString *p = [text(d) stringByAppendingPathComponent:t];
            BOOL dir = NO;
            if ([p hasPrefix:@"/"] && [NSFileManager.defaultManager fileExistsAtPath:p isDirectory:&dir] && !dir && access(p.fileSystemRepresentation, X_OK) == 0) return @{@"text": p};
        }
        return @{@"text": @""};
    }
    if ([op isEqualToString:@"trash"]) {
        NSError *e = nil;
        return @{@"error": [NSFileManager.defaultManager trashItemAtURL:[NSURL fileURLWithPath:path] resultingItemURL:nil error:&e] ? @"" : e.localizedDescription ?: @"failed"};
    }
    if ([op isEqualToString:@"terminal"]) return @{@"error": open_terminal(t, path)};
    if ([op isEqualToString:@"open"]) { if ([t hasPrefix:@"https://"]) [NSWorkspace.sharedWorkspace openURL:[NSURL URLWithString:t]]; return nil; }
    if (testing && [op isEqualToString:@"eval"]) { [view_of(text(c[@"win"])) evaluateJavaScript:t completionHandler:nil]; return nil; }
    if (testing && [op isEqualToString:@"snapshot"]) {
        [view_of(text(c[@"win"])) takeSnapshotWithConfiguration:nil completionHandler:^(NSImage *i, NSError *e) {
            NSBitmapImageRep *b = i ? [NSBitmapImageRep imageRepWithData:i.TIFFRepresentation] : nil;
            [[b representationUsingType:NSBitmapImageFileTypePNG properties:@{}] writeToFile:path atomically:YES];
        }];
        return nil;
    }
    if ([op isEqualToString:@"start"]) return start(c);
    return @{@"error": [@"unknown operation " stringByAppendingString:op]};
}

static NSData *pending_answer; /* an answer that didn't fit: fetched with an empty call */

static int32_t hand_over(NSData *d, uint8_t *out, size_t cap, uint64_t *n) {
    *n = d.length;
    if (d.length > cap) return 2;
    if (d.length) memcpy(out, d.bytes, d.length);
    return 1;
}

/* One command. 1: `n` bytes of JSON are in `out` (0 = no answer). 2: `out` must hold `n` bytes; call
 * again with no command. */
int32_t murmur_mac_call(const uint8_t *json, size_t len, uint8_t *out, size_t cap, uint64_t *n) {
    *n = 0;
    if (!pthread_main_np()) return -1;
    @autoreleasepool {
        NSData *d = pending_answer;
        pending_answer = nil;
        if (len) {
            id c = [NSJSONSerialization JSONObjectWithData:[NSData dataWithBytes:json length:len] options:0 error:nil];
            if (![c isKindOfClass:NSDictionary.class]) return -1;
            @try {
                Obj *r = run(c);
                d = r ? [NSJSONSerialization dataWithJSONObject:r options:0 error:nil] : NSData.data;
            } @catch (NSException *e) {
                d = [NSJSONSerialization dataWithJSONObject:@{@"error": e.reason ?: e.name} options:0 error:nil];
            }
        }
        int32_t rc = hand_over(d ?: NSData.data, out, cap, n);
        if (rc == 2) pending_answer = d;
        return rc;
    }
}

/* Runs the app until there is an event, or for `ms`. 0: nothing. 1: `n` bytes of JSON in `out`.
 * 2: `out` must hold `n` bytes; the event is still waiting. */
int32_t murmur_mac_wait(uint8_t *out, size_t cap, uint64_t *n, uint32_t ms) {
    *n = 0;
    if (!pthread_main_np()) return -1;
    CFAbsoluteTime end = CFAbsoluteTimeGetCurrent() + ms / 1000.0;
    for (;;) @autoreleasepool {
        os_unfair_lock_lock(&queue_lock);
        NSData *d = queue.firstObject;
        if (d && d.length <= cap) [queue removeObjectAtIndex:0];
        os_unfair_lock_unlock(&queue_lock);
        if (d) return hand_over(d, out, cap, n);
        CFAbsoluteTime left = end - CFAbsoluteTimeGetCurrent();
        if (left <= 0) return 0;
        NSEvent *e = [NSApp nextEventMatchingMask:NSEventMaskAny untilDate:[NSDate dateWithTimeIntervalSinceNow:left] inMode:NSDefaultRunLoopMode dequeue:YES];
        /* whatever is waiting for the screen or the pointer goes first, but never holds an event up */
        for (int i = 0; e && i < 64; i++) {
            @try { [NSApp sendEvent:e]; } @catch (NSException *x) { post(@{@"ev": @"trouble", @"text": x.reason ?: x.name}); }
            e = [NSApp nextEventMatchingMask:NSEventMaskAny untilDate:nil inMode:NSDefaultRunLoopMode dequeue:YES];
        }
    }
}
