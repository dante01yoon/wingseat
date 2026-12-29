// Extra displays that do not exist, for bench/displays.mjs. Each display, the real one too, is covered by
// a window of one colour that notes the clicks it gets, and how far AppKit scrolled what is in it, in points.
//
// CGVirtualDisplay is a private part of CoreGraphics. That is fine here, but not in Wingseat. The displays
// go away with this process.
//
// Reads "add NAME WIDTH HEIGHT SCALE LEFT TOP", "size NAME WIDTH HEIGHT SCALE", "remove NAME", "state" and
// "forget" from standard input, and answers with one line of JSON each. Sizes and places are in points.

#import <Cocoa/Cocoa.h>

@interface CGVirtualDisplayMode : NSObject
- (instancetype)initWithWidth:(unsigned)width height:(unsigned)height refreshRate:(double)rate;
@end
@interface CGVirtualDisplaySettings : NSObject
@property(retain) NSArray *modes;
@property unsigned hiDPI;
@end
@interface CGVirtualDisplayDescriptor : NSObject
@property(retain) dispatch_queue_t queue;
@property(retain) NSString *name;
@property unsigned maxPixelsWide, maxPixelsHigh, productID, vendorID, serialNum;
@property CGSize sizeInMillimeters;
@end
@interface CGVirtualDisplay : NSObject
@property(readonly) CGDirectDisplayID displayID;
- (instancetype)initWithDescriptor:(CGVirtualDisplayDescriptor *)descriptor;
- (BOOL)applySettings:(CGVirtualDisplaySettings *)settings;
@end

static NSMutableArray *events;
static NSMutableDictionary<NSString *, CGVirtualDisplay *> *made;
static NSMutableArray<NSWindow *> *walls;
/// How far down the content of a wall starts.
static const CGFloat START = 20000;

@interface Wall : NSView
@end
@implementation Wall
- (BOOL)isFlipped { return YES; }
- (BOOL)acceptsFirstMouse:(NSEvent *)event { return YES; }
- (void)note:(NSEvent *)event as:(NSString *)kind {
    CGPoint at = CGEventGetLocation(event.CGEvent);
    [events addObject:@{ @"kind" : kind, @"x" : @(at.x), @"y" : @(at.y), @"wall" : self.window.title }];
}
- (void)mouseDown:(NSEvent *)event { [self note:event as:@"down"]; }
- (void)mouseUp:(NSEvent *)event { [self note:event as:@"up"]; }
- (void)mouseDragged:(NSEvent *)event { [self note:event as:@"drag"]; }
@end

static NSString *nameOf(CGDirectDisplayID id) {
    for (NSString *name in made) if (made[name].displayID == id) return name;
    return @"main";
}

static void cover(void) {
    for (NSWindow *wall in walls) [wall orderOut:nil];
    [walls removeAllObjects];
    NSDictionary *colors = @{ @"main" : NSColor.redColor, @"left" : NSColor.greenColor, @"above" : NSColor.blueColor };
    for (NSScreen *screen in NSScreen.screens) {
        CGDirectDisplayID id = [screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue];
        NSWindow *wall = [[NSWindow alloc] initWithContentRect:screen.frame styleMask:NSWindowStyleMaskBorderless backing:NSBackingStoreBuffered defer:NO];
        wall.releasedWhenClosed = NO;
        wall.title = nameOf(id);
        wall.backgroundColor = colors[wall.title];
        wall.level = CGShieldingWindowLevel();
        NSScrollView *scroller = [NSScrollView new];
        scroller.drawsBackground = NO;
        scroller.verticalScrollElasticity = NSScrollElasticityNone;
        scroller.documentView = [[Wall alloc] initWithFrame:NSMakeRect(0, 0, screen.frame.size.width, 2 * START)];
        wall.contentView = scroller;
        [wall setFrame:screen.frame display:YES];
        [scroller.documentView scrollPoint:NSMakePoint(0, START)];
        [wall orderFrontRegardless];
        [walls addObject:wall];
    }
}

static BOOL size(CGVirtualDisplay *display, NSArray<NSString *> *numbers) {
    CGVirtualDisplaySettings *settings = [NSClassFromString(@"CGVirtualDisplaySettings") new];
    settings.hiDPI = numbers[2].intValue == 2;
    // The mode is in points if it is HiDPI.
    settings.modes = @[ [[NSClassFromString(@"CGVirtualDisplayMode") alloc] initWithWidth:numbers[0].intValue height:numbers[1].intValue refreshRate:60] ];
    return [display applySettings:settings];
}

static NSString *add(NSArray<NSString *> *words) {
    CGVirtualDisplayDescriptor *descriptor = [NSClassFromString(@"CGVirtualDisplayDescriptor") new];
    if (!descriptor) return @"this macOS has no CGVirtualDisplay";
    descriptor.queue = dispatch_get_main_queue();
    descriptor.name = words[1];
    descriptor.maxPixelsWide = descriptor.maxPixelsHigh = 4096;
    descriptor.sizeInMillimeters = CGSizeMake(600, 340);
    descriptor.vendorID = 0x5753;
    descriptor.productID = 1;
    descriptor.serialNum = (unsigned)made.count + 1;
    CGVirtualDisplay *display = [[NSClassFromString(@"CGVirtualDisplay") alloc] initWithDescriptor:descriptor];
    if (!display || !size(display, [words subarrayWithRange:NSMakeRange(2, 3)])) return @"the display was not made";
    made[words[1]] = display;
    return nil;
}

/// macOS may start a HiDPI display in a mode with one pixel for each point, so this picks the mode too.
static NSString *arrange(CGDirectDisplayID display, NSArray<NSString *> *numbers, NSArray<NSString *> *origin) {
    size_t width = numbers[0].intValue, height = numbers[1].intValue, scale = numbers[2].intValue;
    CGDisplayModeRef wanted = NULL;
    NSMutableString *seen = [NSMutableString new];
    NSArray *modes = CFBridgingRelease(CGDisplayCopyAllDisplayModes(display, (__bridge CFDictionaryRef)@{ (__bridge id)kCGDisplayShowDuplicateLowResolutionModes : @YES }));
    for (id each in modes) {
        CGDisplayModeRef mode = (__bridge CGDisplayModeRef)each;
        [seen appendFormat:@" %zux%zu@%zu", CGDisplayModeGetWidth(mode), CGDisplayModeGetHeight(mode), CGDisplayModeGetPixelWidth(mode) / CGDisplayModeGetWidth(mode)];
        if (CGDisplayModeGetWidth(mode) == width && CGDisplayModeGetHeight(mode) == height && CGDisplayModeGetPixelWidth(mode) == width * scale) wanted = mode;
    }
    if (!wanted) return [@"no such mode, only" stringByAppendingString:seen];
    CGDisplayConfigRef config;
    CGBeginDisplayConfiguration(&config);
    CGConfigureDisplayWithDisplayMode(config, display, wanted, NULL);
    if (origin.count) CGConfigureDisplayOrigin(config, display, origin[0].intValue, origin[1].intValue);
    return CGCompleteDisplayConfiguration(config, kCGConfigureForSession) ? @"the display was not arranged" : nil;
}

static void answer(NSString *problem) {
    NSMutableArray *displays = [NSMutableArray new];
    for (NSScreen *screen in NSScreen.screens) {
        CGDirectDisplayID id = [screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue];
        CGRect at = CGDisplayBounds(id);
        [displays addObject:@{ @"name" : nameOf(id), @"x" : @(at.origin.x), @"y" : @(at.origin.y), @"width" : @(at.size.width),
                               @"height" : @(at.size.height), @"scale" : @(screen.backingScaleFactor) }];
    }
    NSMutableDictionary *scrolled = [NSMutableDictionary new];
    for (NSWindow *wall in walls) scrolled[wall.title] = @(((NSScrollView *)wall.contentView).documentVisibleRect.origin.y - START);
    CGEventRef now = CGEventCreate(NULL);
    CGPoint cursor = CGEventGetLocation(now);
    CFRelease(now);
    NSMutableDictionary *state = [@{ @"displays" : displays, @"events" : events, @"scrolled" : scrolled, @"cursor" : @[ @(cursor.x), @(cursor.y) ] } mutableCopy];
    if (problem) state[@"problem"] = problem;
    NSData *json = [NSJSONSerialization dataWithJSONObject:state options:0 error:nil];
    printf("%.*s\n", (int)json.length, (char *)json.bytes);
    fflush(stdout);
}

static void after(double seconds, dispatch_block_t act) {
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(seconds * NSEC_PER_SEC)), dispatch_get_main_queue(), act);
}

static void obey(NSArray<NSString *> *words) {
    NSString *what = words[0];
    if ([what isEqual:@"state"]) return answer(nil);
    if ([what isEqual:@"forget"]) { [events removeAllObjects]; return answer(nil); }
    NSString *problem = nil;
    if ([what isEqual:@"add"]) problem = add(words);
    if ([what isEqual:@"size"] && !size(made[words[1]], [words subarrayWithRange:NSMakeRange(2, 3)])) problem = @"the size was refused";
    if ([what isEqual:@"remove"]) [made removeObjectForKey:words[1]];
    // The window server needs a moment for each step.
    after(1, ^{
        NSString *refused = nil;
        if (words.count > 4 && !problem)
            refused = arrange(made[words[1]].displayID, [words subarrayWithRange:NSMakeRange(2, 3)], [words subarrayWithRange:NSMakeRange(5, words.count - 5)]);
        after(1, ^{ cover(); after(0.3, ^{ answer(problem ?: refused); }); });
    });
}

int main(void) {
    @autoreleasepool {
        events = [NSMutableArray new];
        made = [NSMutableDictionary new];
        walls = [NSMutableArray new];
        [NSApplication.sharedApplication setActivationPolicy:NSApplicationActivationPolicyAccessory];
        after(0, ^{ cover(); });
        [NSThread detachNewThreadWithBlock:^{
            char line[256];
            while (fgets(line, sizeof line, stdin)) {
                NSString *text = [@(line) stringByTrimmingCharactersInSet:NSCharacterSet.newlineCharacterSet];
                dispatch_async(dispatch_get_main_queue(), ^{ obey([text componentsSeparatedByString:@" "]); });
            }
            exit(0);
        }];
        [NSApp run];
    }
}
