#import "../../crates/macos/src/system/launch_bridge.m"
#import <objc/runtime.h>

static void require(bool condition, const char *message) {
    if (!condition) {
        fprintf(stderr, "launch_display_name_test: %s\n", message);
        exit(1);
    }
}

static void testDisplayNames(void) {
    @autoreleasepool {
        NSString *spanish = applicationPathForDisplayName(@"calculadora");
        require([spanish isEqualToString:@"/System/Applications/Calculator.app"],
                "the translated name resolves in a Spanish locale");
        require(applicationPathForDisplayName(@"No Such Application Name") == nil,
                "an unknown name resolves to nothing");
        NSString *english = applicationPathForDisplayName(@"Calculator");
        require(english == nil || [english hasSuffix:@"/Calculator.app"],
                "the English name never resolves to another bundle");
    }
}

@interface DocumentTestApplication : NSRunningApplication
@property(nonatomic, copy) NSURL *testURL;
@property(nonatomic, copy) NSString *testBundleID;
@end

@implementation DocumentTestApplication
- (NSURL *)bundleURL { return self.testURL; }
- (NSString *)bundleIdentifier { return self.testBundleID; }
- (pid_t)processIdentifier { return 42; }
- (BOOL)isTerminated { return NO; }
- (NSDate *)launchDate { return [NSDate dateWithTimeIntervalSince1970:100]; }
@end

static DocumentTestApplication *selected;
static NSString *installedPath;
static NSUInteger resolutions;
static NSUInteger sends;
static NSURL *recipient;
static NSUInteger proofs;
static NSUInteger replies;
static NSUInteger releases;
static uint8_t errorKind;
static uint8_t deliveryStarted;

@interface NSRunningApplication (DocumentTargetTest)
+ (NSRunningApplication *)documentTestApplicationWithPID:(pid_t)pid;
@end

@implementation NSRunningApplication (DocumentTargetTest)
+ (NSRunningApplication *)documentTestApplicationWithPID:(pid_t)pid {
    require(pid == 42, "the inventory-selected process is addressed");
    return selected;
}
@end

@interface NSWorkspace (DocumentTargetTest)
- (NSString *)documentTestPathForApplication:(NSString *)name;
- (void)documentTestOpenURLs:(NSArray<NSURL *> *)urls
      withApplicationAtURL:(NSURL *)url
             configuration:(NSWorkspaceOpenConfiguration *)configuration
         completionHandler:(void (^)(NSRunningApplication *, NSError *))completion;
- (void)documentTestOpenApplicationAtURL:(NSURL *)url
                        configuration:(NSWorkspaceOpenConfiguration *)configuration
                    completionHandler:(void (^)(NSRunningApplication *, NSError *))completion;
@end

@implementation NSWorkspace (DocumentTargetTest)
- (NSString *)documentTestPathForApplication:(NSString *)name {
    require(name.length > 0, "the caller's name is resolved independently");
    resolutions++;
    return installedPath;
}
- (void)documentTestOpenURLs:(NSArray<NSURL *> *)urls
      withApplicationAtURL:(NSURL *)url
             configuration:(NSWorkspaceOpenConfiguration *)configuration
         completionHandler:(void (^)(NSRunningApplication *, NSError *))completion {
    require(urls.count == 1, "one document reaches Launch Services");
    require(!configuration.allowsRunningApplicationSubstitution, "substitution stays disabled");
    sends++;
    recipient = url;
    completion(selected, nil);
}
- (void)documentTestOpenApplicationAtURL:(NSURL *)url
                        configuration:(NSWorkspaceOpenConfiguration *)configuration
                    completionHandler:(void (^)(NSRunningApplication *, NSError *))completion {
    (void)configuration;
    sends++;
    recipient = url;
    completion(selected, nil);
}
@end

static uint8_t verify(void *context, int32_t pid, const char *path, const char *bundleID) {
    (void)context;
    require(pid == 42, "the selected PID is proved");
    require(strcmp(path, selected.bundleURL.URLByResolvingSymlinksInPath.path.fileSystemRepresentation) == 0,
            "the selected bundle path is proved");
    require(strcmp(bundleID, selected.bundleIdentifier.UTF8String) == 0,
            "even the impostor can prove its own bundle identifier");
    proofs++;
    return 0;
}

static void capture(void *context, const AgentDesktopLaunchResult *result) {
    (void)context;
    replies++;
    errorKind = result->errorKind;
    deliveryStarted = result->deliveryStarted;
}

static void release(void *context) {
    (void)context;
    releases++;
}

static void launch(NSString *identifier, BOOL bundleID, BOOL documents, BOOL addressed) {
    resolutions = sends = proofs = replies = releases = 0;
    recipient = nil;
    errorKind = deliveryStarted = 255;
    @autoreleasepool {
        NSMutableDictionary *request = [@{
            @"identifier": identifier,
            @"bundle_id": @(bundleID),
            @"documents": documents ? @[@"/tmp/private-document"] : @[],
            @"arguments": @[],
            @"environment": @{},
            @"activates": @YES,
            @"substitution": @NO,
        } mutableCopy];
        if (addressed) {
            request[@"target"] = @{@"pid": @42};
        }
        NSData *data = [NSJSONSerialization dataWithJSONObject:request options:0 error:nil];
        require(data != nil, "the launch request encodes");
        require(agent_desktop_open_application(data.bytes, data.length, NULL, capture, release, verify),
                "the bridge accepts the request");
    }
    require(replies == 1, "the bridge replies exactly once");
    require(releases == 1, "the bridge releases the context exactly once");
}

static void requireRefused(void) {
    require(proofs == 1, "the selected process passed its own identity proof");
    require(resolutions == 1, "the installed name was independently resolved");
    require(sends == 0, "no document was dispatched");
    require(errorKind == 9, "the bundle mismatch is reported");
    require(deliveryStarted == 0, "the refusal reports no delivery");
}

int main(void) {
    @autoreleasepool {
        testDisplayNames();
        method_exchangeImplementations(
            class_getClassMethod(NSRunningApplication.class, @selector(runningApplicationWithProcessIdentifier:)),
            class_getClassMethod(NSRunningApplication.class, @selector(documentTestApplicationWithPID:)));
        method_exchangeImplementations(
            class_getInstanceMethod(NSWorkspace.class, @selector(fullPathForApplication:)),
            class_getInstanceMethod(NSWorkspace.class, @selector(documentTestPathForApplication:)));
        method_exchangeImplementations(
            class_getInstanceMethod(NSWorkspace.class, @selector(openURLs:withApplicationAtURL:configuration:completionHandler:)),
            class_getInstanceMethod(NSWorkspace.class, @selector(documentTestOpenURLs:withApplicationAtURL:configuration:completionHandler:)));
        method_exchangeImplementations(
            class_getInstanceMethod(NSWorkspace.class, @selector(openApplicationAtURL:configuration:completionHandler:)),
            class_getInstanceMethod(NSWorkspace.class, @selector(documentTestOpenApplicationAtURL:configuration:completionHandler:)));
        NSFileManager *files = [NSFileManager defaultManager];
        NSString *root = [NSTemporaryDirectory() stringByAppendingPathComponent:NSUUID.UUID.UUIDString];
        NSString *genuine = [root stringByAppendingPathComponent:@"Editor.app"];
        NSString *impostor = [root stringByAppendingPathComponent:@"Different.app"];
        NSString *alias = [root stringByAppendingPathComponent:@"Alias.app"];
        for (NSString *path in @[genuine, impostor]) {
            require([files createDirectoryAtPath:path withIntermediateDirectories:YES attributes:nil error:nil],
                    "the fixture bundle directory exists");
        }
        require([files createSymbolicLinkAtPath:alias withDestinationPath:genuine error:nil],
                "the alias points at the genuine bundle");
        selected = [DocumentTestApplication new];
        selected.testURL = [NSURL fileURLWithPath:impostor];
        selected.testBundleID = @"com.example.impostor";
        installedPath = genuine;
        launch(@"Editor", NO, YES, YES);
        requireRefused();
        selected.testBundleID = @"com.example.editor";
        launch(@"Editor.app", NO, YES, YES);
        requireRefused();
        installedPath = nil;
        launch(@"Missing-Document-Recipient-709C00D7", NO, YES, YES);
        requireRefused();
        selected.testURL = [NSURL fileURLWithPath:genuine];
        installedPath = alias;
        launch(@"Editor", NO, YES, YES);
        require(proofs == 1 && resolutions == 1, "both independent checks ran");
        require(sends == 1 && errorKind == 0 && deliveryStarted == 1,
                "the genuine named recipient still receives documents through an alias");
        require([recipient isEqual:selected.bundleURL.URLByResolvingSymlinksInPath],
                "dispatch uses the verified canonical bundle");
        installedPath = impostor;
        launch(@"Editor", NO, NO, YES);
        require(resolutions == 0 && sends == 1 && errorKind == 0,
                "document-free activation retains its addressed behavior");
        launch(@"com.example.editor", YES, YES, YES);
        require(resolutions == 0 && sends == 1 && errorKind == 0,
                "explicit bundle identifiers retain their existing identity proof");
        installedPath = genuine;
        launch(@"Editor", NO, YES, NO);
        require(proofs == 0 && resolutions == 1 && sends == 1 && errorKind == 0,
                "fresh document launches still resolve the installed application");
        require([files removeItemAtPath:root error:nil], "the fixture is removed");
        puts("Named document recipient regression tests passed");
    }
    return 0;
}
