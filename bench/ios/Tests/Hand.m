// The fingers of bench/ios.mjs. Fetches one command at a time, carries it out in the simulator and
// posts the answer. XCTest's own double tap and two-finger gestures do not arrive as such in
// Safari, so touches are made of the paths that XCTest itself builds them from. Those classes are
// not public: if Xcode changes them, this fails with their name.

#import <XCTest/XCTest.h>
#import <objc/runtime.h>

@interface XCPointerEventPath : NSObject
- (instancetype)initForTouchAtPoint:(CGPoint)point offset:(double)seconds;
- (void)moveToPoint:(CGPoint)point atOffset:(double)seconds;
- (void)liftUpAtOffset:(double)seconds;
@end
@interface XCSynthesizedEventRecord : NSObject
- (instancetype)initWithName:(NSString *)name interfaceOrientation:(NSInteger)orientation;
- (void)addPointerEventPath:(XCPointerEventPath *)path;
- (BOOL)synthesizeWithError:(NSError **)error;
@end
@interface XCUIDevice (Private)
- (void)pressLockButton;
@end

@interface Hand : XCTestCase
@end

@implementation Hand

- (NSDictionary *)exchange:(id)answer {
    NSMutableURLRequest *request = [NSMutableURLRequest requestWithURL:[NSURL URLWithString:NSProcessInfo.processInfo.environment[@"BENCH"]]];
    request.timeoutInterval = 600;
    request.HTTPMethod = @"POST";
    request.HTTPBody = [NSJSONSerialization dataWithJSONObject:@[ answer ?: NSNull.null ] options:0 error:nil];
    __block NSDictionary *command;
    dispatch_semaphore_t done = dispatch_semaphore_create(0);
    [[NSURLSession.sharedSession dataTaskWithRequest:request completionHandler:^(NSData *data, NSURLResponse *response, NSError *error) {
        command = data.length ? [NSJSONSerialization JSONObjectWithData:data options:0 error:nil] : nil;
        dispatch_semaphore_signal(done);
    }] resume];
    dispatch_semaphore_wait(done, DISPATCH_TIME_FOREVER);
    return command;
}

/// Upright. The glass does not turn with the page.
- (CGSize)glass {
    static CGSize size;
    if (!size.width) size = [[XCUIApplication alloc] initWithBundleIdentifier:@"com.apple.mobilesafari"].frame.size;
    return CGSizeMake(MIN(size.width, size.height), MAX(size.width, size.height));
}

- (BOOL)isSideways {
    return XCUIDevice.sharedDevice.orientation == UIDeviceOrientationLandscapeLeft;
}

/// Each finger is a list of [seconds, x, y]. It lifts at the last one. XCTest fills in the way.
- (void)touch:(NSArray<NSArray<NSArray<NSNumber *> *> *> *)fingers {
    XCSynthesizedEventRecord *record = [[NSClassFromString(@"XCSynthesizedEventRecord") alloc] initWithName:@"touch" interfaceOrientation:UIInterfaceOrientationPortrait];
    Class Path = NSClassFromString(@"XCPointerEventPath");
    XCTAssertNotNil(record);
    XCTAssertNotNil(Path);
    for (NSArray<NSArray<NSNumber *> *> *steps in fingers) {
        XCPointerEventPath *path;
        double last = 0;
        for (NSArray<NSNumber *> *step in steps) {
            CGPoint point = CGPointMake(step[1].doubleValue, step[2].doubleValue);
            if (self.isSideways) point = CGPointMake(self.glass.width - point.y, point.x);
            last = step[0].doubleValue;
            if (path) [path moveToPoint:point atOffset:last];
            else path = [[Path alloc] initForTouchAtPoint:point offset:last];
        }
        [path liftUpAtOffset:last];
        [record addPointerEventPath:path];
    }
    NSError *error;
    XCTAssertTrue([record synthesizeWithError:&error], @"%@", error);
}

static id frame(XCUIElement *element) {
    if (!element.exists) return NSNull.null;
    CGRect r = element.frame;
    return @{ @"x": @(r.origin.x), @"y": @(r.origin.y), @"width": @(r.size.width), @"height": @(r.size.height), @"label": element.label ?: @"" };
}

/// Turning and locking wait up to a minute for the page to be idle, which live video may never be.
/// bench/ios.mjs does its own waiting.
- (void)skipIdleWaits {
    for (NSString *name in @[ @"shouldSkipPreEventQuiescence", @"shouldSkipPostEventQuiescence" ]) {
        Method method = class_getInstanceMethod(NSClassFromString(@"XCUIApplicationProcess"), NSSelectorFromString(name));
        XCTAssert(method, @"%@", name);
        method_setImplementation(method, imp_implementationWithBlock(^BOOL(id process) { return YES; }));
    }
}

- (void)testHand {
    self.continueAfterFailure = NO;
    [self skipIdleWaits];
    XCUIApplication *safari = [[XCUIApplication alloc] initWithBundleIdentifier:@"com.apple.mobilesafari"];
    XCUIDevice *phone = XCUIDevice.sharedDevice;
    id answer = nil;
    for (NSDictionary *command; (command = [self exchange:answer]);) {
        NSString *what = command[@"do"];
        id with = command[@"with"];
        answer = NSNull.null;
        if ([what isEqual:@"touch"]) {
            // XCTest loses the second touch of the same place if one record holds both.
            for (id fingers in with) [self touch:fingers];
        }
        else if ([what isEqual:@"find"]) {
            answer = frame([[safari descendantsMatchingType:XCUIElementTypeAny] matchingPredicate:[NSPredicate predicateWithFormat:with]].firstMatch);
        } else if ([what isEqual:@"keys"]) {
            NSMutableArray *keys = NSMutableArray.array;
            id<XCUIElementSnapshot> keyboard = [safari.keyboards.firstMatch snapshotWithError:nil];
            NSMutableArray *open = [NSMutableArray arrayWithArray:keyboard ? @[ keyboard ] : @[]];
            while (open.count) {
                id<XCUIElementSnapshot> next = open.lastObject;
                [open removeLastObject];
                [open addObjectsFromArray:next.children];
                if (next.elementType != XCUIElementTypeKey && next.elementType != XCUIElementTypeButton) continue;
                CGPoint at = CGPointMake(CGRectGetMidX(next.frame), CGRectGetMidY(next.frame));
                // Unlike the page's elements, keys say where they are on the glass.
                if (self.isSideways) at = CGPointMake(at.y, self.glass.width - at.x);
                [keys addObject:@{ @"label": next.label ?: @"", @"id": next.identifier ?: @"", @"x": @(at.x), @"y": @(at.y) }];
            }
            answer = keys;
        } else if ([what isEqual:@"open"]) {
            [phone.system openURL:[NSURL URLWithString:with]];
            [safari waitForState:XCUIApplicationStateRunningForeground timeout:10];
        } else if ([what isEqual:@"rotate"]) phone.orientation = [with isEqual:@"side"] ? UIDeviceOrientationLandscapeLeft : UIDeviceOrientationPortrait;
        else if ([what isEqual:@"home"]) [phone pressButton:XCUIDeviceButtonHome];
        else if ([what isEqual:@"back"]) [safari activate];
        else if ([what isEqual:@"lock"]) [phone pressLockButton];
        else if ([what isEqual:@"tree"]) answer = safari.debugDescription;
        else XCTFail(@"unknown command %@", what);
    }
}

@end
