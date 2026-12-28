#import <AppKit/AppKit.h>
#include <stdbool.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
    void *application;
    int32_t pid;
    double launchTime;
    uint8_t terminated;
    uint8_t deliveryStarted;
    uint8_t errorKind;
    const char *error;
    size_t errorLength;
} AgentDesktopLaunchResult;

typedef void (*AgentDesktopLaunchCompletion)(void *, const AgentDesktopLaunchResult *);
typedef void (*AgentDesktopLaunchRelease)(void *);

typedef uint8_t (*AgentDesktopLaunchTargetVerify)(
    void *context,
    int32_t pid,
    const char *bundlePath,
    const char *bundleId
);

typedef struct {
    void *context;
    AgentDesktopLaunchRelease releaseContext;
    bool released;
} AgentDesktopLaunchReleaseBox;

static void releaseBox(AgentDesktopLaunchReleaseBox *box) {
    if (box == NULL) {
        return;
    }
    if (!box->released) {
        box->released = true;
        box->releaseContext(box->context);
    }
    free(box);
}

@interface AgentDesktopLaunchContext : NSObject {
@public
    AgentDesktopLaunchReleaseBox *_releaseBox;
    AgentDesktopLaunchCompletion _completion;
}
@end

@implementation AgentDesktopLaunchContext
- (void)dealloc {
    @try {
        releaseBox(_releaseBox);
        _releaseBox = NULL;
    } @catch (NSException *exception) {
        (void)exception;
    }
}
@end

static void completeError(
    AgentDesktopLaunchContext *holder,
    NSString *message,
    uint8_t kind,
    uint8_t deliveryStarted
) {
    const char *bytes = message.UTF8String;
    AgentDesktopLaunchResult result = {
        .application = NULL,
        .pid = 0,
        .launchTime = 0.0,
        .terminated = true,
        .deliveryStarted = deliveryStarted,
        .errorKind = kind,
        .error = bytes,
        .errorLength = bytes == NULL ? 0 : strlen(bytes),
    };
    holder->_completion(holder->_releaseBox->context, &result);
}

static BOOL isStringArray(id value) {
    if (![value isKindOfClass:[NSArray class]]) {
        return NO;
    }
    for (id item in (NSArray *)value) {
        if (![item isKindOfClass:[NSString class]]) {
            return NO;
        }
    }
    return YES;
}

static BOOL bundleIsShownAs(NSBundle *bundle, NSString *requested) {
    NSString *tablePath = [bundle pathForResource:@"InfoPlist" ofType:@"loctable"];
    NSDictionary *table = tablePath == nil ? nil : [NSDictionary dictionaryWithContentsOfFile:tablePath];
    NSArray<NSString *> *localizations =
        [NSBundle preferredLocalizationsFromArray:bundle.localizations
                                   forPreferences:[NSLocale preferredLanguages]];
    for (NSString *localization in localizations) {
        NSDictionary *strings = table[localization];
        if (![strings isKindOfClass:[NSDictionary class]]) {
            NSString *file = [bundle pathForResource:@"InfoPlist"
                                              ofType:@"strings"
                                         inDirectory:nil
                                     forLocalization:localization];
            strings = file == nil ? nil : [NSDictionary dictionaryWithContentsOfFile:file];
        }
        if (![strings isKindOfClass:[NSDictionary class]]) {
            continue;
        }
        for (NSString *key in @[@"CFBundleDisplayName", @"CFBundleName"]) {
            NSString *shown = strings[key];
            if ([shown isKindOfClass:[NSString class]] && shown.length > 0 &&
                [shown compare:requested
                       options:NSCaseInsensitiveSearch | NSDiacriticInsensitiveSearch] ==
                    NSOrderedSame) {
                return YES;
            }
        }
    }
    return NO;
}

/// The application the user knows by `requested` in their own language, such as
/// `Calculadora` for `Calculator.app`: `fullPathForApplication:` knows only the
/// bundle file name, so translated names are read from each bundle's `InfoPlist`.
/// Two distinct bundles that share the name resolve to nothing; a symlink to the same bundle resolves to it.
static NSString *applicationPathForDisplayName(NSString *requested) {
    NSFileManager *files = [NSFileManager defaultManager];
    NSString *found = nil;
    for (NSString *directory in @[
             [NSHomeDirectory() stringByAppendingPathComponent:@"Applications"],
             @"/Applications", @"/Applications/Utilities", @"/System/Applications",
             @"/System/Applications/Utilities",
         ]) {
        for (NSString *entry in [[files contentsOfDirectoryAtPath:directory error:nil]
                 sortedArrayUsingSelector:@selector(compare:)]) {
            @autoreleasepool {
                if ([entry.pathExtension caseInsensitiveCompare:@"app"] != NSOrderedSame) {
                    continue;
                }
                NSString *path = [directory stringByAppendingPathComponent:entry];
                NSBundle *bundle = [NSBundle bundleWithPath:path];
                if (bundle == nil || !bundleIsShownAs(bundle, requested)) {
                    continue;
                }
                NSString *resolved = bundle.bundleURL.URLByResolvingSymlinksInPath.path ?: path;
                if (found != nil && ![found isEqualToString:resolved]) {
                    return nil;
                }
                found = resolved;
            }
        }
    }
    return found;
}

static BOOL isStringDictionary(id value) {
    if (![value isKindOfClass:[NSDictionary class]]) {
        return NO;
    }
    for (id key in (NSDictionary *)value) {
        if (![key isKindOfClass:[NSString class]] ||
            ![value[key] isKindOfClass:[NSString class]]) {
            return NO;
        }
    }
    return YES;
}

/// The bundle of an application instance the caller already chose.
///
/// Everything here happens before anything is sent: the instance is looked up
/// by process id, its bundle URL is resolved through symlinks so the path the
/// proof sees is the path Launch Services will use, and, through `verifyTarget`,
/// it is proved against the kernel process generation, the bundle identifier the
/// application advertises and the executable's place inside the bundle. Only
/// then is that same resolved URL returned. No name or bundle-identifier
/// resolution runs on this path, so no other application can answer for the
/// instance that was addressed. A refusal completes as an error with delivery
/// still not started.
static NSURL *addressedApplicationURL(
    NSDictionary *target,
    AgentDesktopLaunchTargetVerify verifyTarget,
    void *verifyContext,
    AgentDesktopLaunchContext *holder
) {
    id pidValue = target[@"pid"];
    if (![pidValue isKindOfClass:[NSNumber class]]) {
        completeError(holder, @"Invalid launch target fields", 2, 0);
        return nil;
    }
    int32_t pid = [pidValue intValue];
    if (pid <= 0) {
        completeError(holder, @"The addressed application instance is not a live process", 6, 0);
        return nil;
    }
    NSRunningApplication *addressed =
        [NSRunningApplication runningApplicationWithProcessIdentifier:pid];
    if (addressed == nil || addressed.terminated) {
        completeError(holder, @"The addressed application instance is no longer running", 6, 0);
        return nil;
    }
    NSURL *bundleURL = addressed.bundleURL;
    if (bundleURL == nil) {
        completeError(holder, @"The addressed application has no bundle", 8, 0);
        return nil;
    }
    if (verifyTarget == NULL) {
        completeError(holder, @"The addressed application instance could not be proved", 11, 0);
        return nil;
    }
    NSURL *resolvedURL = [bundleURL URLByResolvingSymlinksInPath];
    const char *bundlePath = resolvedURL.path.fileSystemRepresentation;
    if (bundlePath == NULL) {
        completeError(holder, @"The addressed application instance could not be proved", 11, 0);
        return nil;
    }
    const char *bundleId = addressed.bundleIdentifier.UTF8String;
    uint8_t status = verifyTarget(verifyContext, pid, bundlePath, bundleId);
    switch (status) {
        case 0:
            return resolvedURL;
        case 1:
            completeError(holder, @"The addressed application instance changed", 7, 0);
            return nil;
        case 2:
            completeError(
                holder,
                @"The addressed application is not running the bundle it would receive from",
                10,
                0
            );
            return nil;
        case 4:
            completeError(
                holder,
                @"The addressed application does not carry the requested bundle identifier",
                9,
                0
            );
            return nil;
        default:
            completeError(holder, @"The addressed application instance could not be proved", 11, 0);
            return nil;
    }
}

bool agent_desktop_open_application(
    const uint8_t *requestBytes,
    size_t requestLength,
    void *context,
    AgentDesktopLaunchCompletion completion,
    AgentDesktopLaunchRelease releaseContext,
    AgentDesktopLaunchTargetVerify verifyTarget
) {
    AgentDesktopLaunchReleaseBox *box = calloc(1, sizeof(*box));
    if (box == NULL) {
        releaseContext(context);
        return false;
    }
    box->context = context;
    box->releaseContext = releaseContext;
    AgentDesktopLaunchContext *holder = nil;
    BOOL deliveryAttempted = NO;
    @try {
        holder = [AgentDesktopLaunchContext new];
        if (holder == nil) {
            releaseBox(box);
            return false;
        }
        holder->_releaseBox = box;
        holder->_completion = completion;
        box = NULL;
        NSData *data = [NSData dataWithBytes:requestBytes length:requestLength];
        NSError *jsonError = nil;
        id decoded = [NSJSONSerialization JSONObjectWithData:data options:0 error:&jsonError];
        if (![decoded isKindOfClass:[NSDictionary class]]) {
            completeError(holder, jsonError.localizedDescription ?: @"Invalid launch request", 2, 0);
            return true;
        }
        NSDictionary *request = (NSDictionary *)decoded;
        NSString *identifier = request[@"identifier"];
        NSArray *arguments = request[@"arguments"];
        NSDictionary *environment = request[@"environment"];
        NSArray *documents = request[@"documents"];
        if (![identifier isKindOfClass:[NSString class]] ||
            !isStringArray(arguments) || !isStringArray(documents) ||
            !isStringDictionary(environment)) {
            completeError(holder, @"Invalid launch request fields", 2, 0);
            return true;
        }
        NSWorkspace *workspace = [NSWorkspace sharedWorkspace];
        NSURL *url = nil;
        id addressed = request[@"target"];
        if ([addressed isKindOfClass:[NSDictionary class]]) {
            url = addressedApplicationURL(
                (NSDictionary *)addressed,
                verifyTarget,
                context,
                holder
            );
            if (url == nil) {
                return true;
            }
            if (documents.count > 0 && ![request[@"bundle_id"] boolValue]) {
                NSString *path = [workspace fullPathForApplication:identifier]
                    ?: applicationPathForDisplayName(identifier);
                NSURL *installed = path == nil ? nil :
                    [[NSURL fileURLWithPath:path] URLByResolvingSymlinksInPath];
                if (installed == nil || ![installed isEqual:url]) {
                    completeError(
                        holder,
                        @"The addressed application is not the installed application named by the request",
                        9,
                        0
                    );
                    return true;
                }
            }
        } else {
            if ([request[@"bundle_id"] boolValue]) {
                url = [workspace URLForApplicationWithBundleIdentifier:identifier];
            } else {
                NSString *path = [workspace fullPathForApplication:identifier]
                    ?: applicationPathForDisplayName(identifier);
                if (path != nil) {
                    url = [NSURL fileURLWithPath:path];
                }
            }
            if (url == nil) {
                completeError(holder, @"Application bundle was not found", 1, 0);
                return true;
            }
            NSString *resolvedId = [NSBundle bundleWithURL:url].bundleIdentifier;
            if ([request[@"require_fresh"] boolValue] && resolvedId.length > 0) {
                for (NSRunningApplication *app in
                     [NSRunningApplication runningApplicationsWithBundleIdentifier:resolvedId]) {
                    if (!app.terminated) {
                        completeError(holder, @"Application bundle is already running", 5, 0);
                        return true;
                    }
                }
            }
        }
        NSWorkspaceOpenConfiguration *configuration =
            [NSWorkspaceOpenConfiguration configuration];
        configuration.activates = [request[@"activates"] boolValue];
        configuration.promptsUserIfNeeded = [request[@"prompts"] boolValue];
        configuration.allowsRunningApplicationSubstitution =
            [request[@"substitution"] boolValue];
        configuration.createsNewApplicationInstance = NO;
        configuration.arguments = arguments;
        configuration.environment = environment;
        void (^completion)(NSRunningApplication *, NSError *) =
            ^(NSRunningApplication *app, NSError *error) {
            @try {
                if (error != nil || app == nil) {
                    completeError(
                        holder,
                        error.localizedDescription ?: @"Launch Services returned no application",
                        4,
                        1
                    );
                    return;
                }
                NSDate *launchDate = app.launchDate;
                AgentDesktopLaunchResult result = {
                    .application = (__bridge void *)app,
                    .pid = app.processIdentifier,
                    .launchTime = launchDate == nil ? 0.0 : launchDate.timeIntervalSince1970,
                    .terminated = app.isTerminated,
                    .deliveryStarted = 1,
                    .errorKind = 0,
                    .error = NULL,
                    .errorLength = 0,
                };
                holder->_completion(holder->_releaseBox->context, &result);
            } @catch (NSException *exception) {
                completeError(holder, exception.reason ?: @"Launch callback exception", 3, 1);
            }
        };
        deliveryAttempted = YES;
        if (documents.count > 0) {
            NSMutableArray<NSURL *> *urls = [NSMutableArray arrayWithCapacity:documents.count];
            for (NSString *path in documents) {
                [urls addObject:[NSURL fileURLWithPath:path]];
            }
            [workspace openURLs:urls
                withApplicationAtURL:url
                       configuration:configuration
                   completionHandler:completion];
        } else {
            [workspace openApplicationAtURL:url
                              configuration:configuration
                          completionHandler:completion];
        }
    } @catch (NSException *exception) {
        if (holder != nil && holder->_releaseBox != NULL) {
            @try {
                completeError(
                    holder,
                    exception.reason ?: @"Launch bridge exception",
                    3,
                    deliveryAttempted ? 1 : 0
                );
            } @catch (NSException *completionException) {
                (void)completionException;
            }
            return true;
        }
        releaseBox(box);
        return false;
    }
    return true;
}

uint8_t agent_desktop_running_application_is_live(void *application, int32_t expectedPID) {
    @try {
        NSRunningApplication *app = (__bridge NSRunningApplication *)application;
        return app != nil && !app.isTerminated && app.processIdentifier == expectedPID;
    } @catch (NSException *exception) {
        (void)exception;
        return 0;
    }
}

/// Whether Launch Services resolves `identifier` to an installed application.
/// This is the same question the addressed path answers when it decides that a
/// request names a bundle rather than a display name.
bool agent_desktop_has_installed_bundle_id(const char *identifier) {
    @try {
        @autoreleasepool {
            if (identifier == NULL) {
                return false;
            }
            NSString *bundleIdentifier = [NSString stringWithUTF8String:identifier];
            if (bundleIdentifier == nil || bundleIdentifier.length == 0) {
                return false;
            }
            return [[NSWorkspace sharedWorkspace]
                       URLForApplicationWithBundleIdentifier:bundleIdentifier] != nil;
        }
    } @catch (NSException *exception) {
        (void)exception;
        return false;
    }
}
