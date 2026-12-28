// Loaded only by the macOS bundle. All Sparkle calls and state transitions run on AppKit's main thread.
#import <AppKit/AppKit.h>
#import <Sparkle/Sparkle.h>

// Matches the wire values in sparkle.rs. The download-only mode must never
// prepare an installer: Sparkle's automatic download also installs on quit.
typedef NS_ENUM(int, NGMode) { NGOff, NGNotify, NGDownload, NGOnQuit };

@interface NGUpdater : NSObject <SPUUpdaterDelegate, SPUStandardUserDriverDelegate, NSURLSessionDownloadDelegate>
@property(nonatomic) SPUStandardUpdaterController *controller;
@property(nonatomic) NGMode mode;
@property(nonatomic) BOOL blocked;
@property(nonatomic) BOOL started;
@property(nonatomic) NSURLSessionDownloadTask *prefetch;
@property(nonatomic) NSURL *source;
@property(nonatomic) NSURL *cached;
@property(nonatomic) NSURLRequest *reuseRequest;
@property(nonatomic) NSUInteger previousCapacity;
@property(nonatomic) int64_t expectedSize;
@property(nonatomic,copy) void (^installNow)(void);
@property(nonatomic,copy) void (^deferred)(void);
@property(nonatomic,copy) NSString *version;
@end

@implementation NGUpdater
- (void)clearCache {
    if (self.reuseRequest) {
        NSURLCache *cache = NSURLCache.sharedURLCache;
        [cache removeCachedResponseForRequest:self.reuseRequest];
        cache.diskCapacity = self.previousCapacity;
        self.reuseRequest = nil;
    }
    [self.prefetch cancel];
    self.prefetch = nil;
    if (self.cached) {
        [NSFileManager.defaultManager removeItemAtURL:self.cached error:nil];
        [NSFileManager.defaultManager removeItemAtURL:self.cached.URLByDeletingLastPathComponent error:nil];
    }
    self.cached = nil;
    self.source = nil;
}
- (BOOL)configure:(NGMode)mode blocked:(BOOL)blocked {
    self.blocked = blocked;
    if (!self.controller) {
        self.controller = [[SPUStandardUpdaterController alloc] initWithStartingUpdater:NO updaterDelegate:self userDriverDelegate:self];
        [self.controller.updater clearFeedURLFromUserDefaults];
    }
    SPUUpdater *updater = self.controller.updater;
    if (!self.started || self.mode != mode) {
        self.mode = mode;
        if (mode != NGDownload) [self clearCache];
        if (updater.automaticallyChecksForUpdates != (mode != NGOff))
            updater.automaticallyChecksForUpdates = mode != NGOff;
        if (updater.automaticallyDownloadsUpdates != (mode == NGOnQuit))
            updater.automaticallyDownloadsUpdates = mode == NGOnQuit;
    }
    if (!self.started) {
        NSError *error = nil;
        if (![updater startUpdater:&error]) {
            NSLog(@"NiceGit: Sparkle could not start: %@", error.localizedDescription);
            return NO;
        }
        self.started = YES;
    }
    if (!blocked && self.deferred) {
        void (^resume)(void) = self.deferred;
        self.deferred = nil;
        dispatch_async(dispatch_get_main_queue(), resume);
    }
    return YES;
}
- (BOOL)updater:(SPUUpdater *)updater shouldProceedWithUpdate:(SUAppcastItem *)item
    updateCheck:(SPUUpdateCheck)check error:(NSError **)error {
    if (item.signingValidationStatus == SPUAppcastSigningValidationStatusSucceeded &&
        (check == SPUUpdateCheckUpdates || (self.mode != NGOff && !self.blocked))) return YES;
    if (error) *error = [NSError errorWithDomain:NSCocoaErrorDomain code:NSUserCancelledError userInfo:nil];
    return NO;
}
- (BOOL)updater:(SPUUpdater *)updater shouldPostponeRelaunchForUpdate:(SUAppcastItem *)item
    untilInvokingBlock:(void (^)(void))installHandler {
    if (!self.blocked) return NO;
    self.deferred = installHandler;
    return YES;
}
- (BOOL)updater:(SPUUpdater *)updater willInstallUpdateOnQuit:(SUAppcastItem *)item
    immediateInstallationBlock:(void (^)(void))handler {
    self.version = item.displayVersionString;
    self.installNow = handler;
    return YES;
}
- (BOOL)supportsGentleScheduledUpdateReminders { return YES; }
- (BOOL)standardUserDriverShouldHandleShowingScheduledUpdate:(SUAppcastItem *)item andInImmediateFocus:(BOOL)focus {
    return self.mode != NGDownload && !self.blocked;
}
- (void)standardUserDriverWillHandleShowingUpdate:(BOOL)show forUpdate:(SUAppcastItem *)item state:(SPUUserUpdateState *)state {
    if (show || state.userInitiated) return;
    self.version = item.displayVersionString;
    if (self.mode != NGDownload || !item.fileURL || item.contentLength == 0 ||
        item.contentLength > 128ULL * 1024 * 1024 ||
        item.signingValidationStatus != SPUAppcastSigningValidationStatusSucceeded ||
        ![item.fileURL.scheme isEqualToString:@"https"]) return;
    [self clearCache];
    self.source = item.fileURL;
    self.expectedSize = (int64_t)item.contentLength;
    NSURLSessionConfiguration *config = NSURLSessionConfiguration.ephemeralSessionConfiguration;
    config.timeoutIntervalForResource = 300;
    NSURLSession *session = [NSURLSession sessionWithConfiguration:config delegate:self delegateQueue:NSOperationQueue.mainQueue];
    self.prefetch = [session downloadTaskWithURL:item.fileURL];
    [self.prefetch resume];
    [session finishTasksAndInvalidate];
}
- (void)URLSession:(NSURLSession *)session task:(NSURLSessionTask *)task willPerformHTTPRedirection:(NSHTTPURLResponse *)response
    newRequest:(NSURLRequest *)request completionHandler:(void (^)(NSURLRequest *))completion {
    completion([request.URL.scheme isEqualToString:@"https"] ? request : nil);
}
- (void)URLSession:(NSURLSession *)session downloadTask:(NSURLSessionDownloadTask *)task
    didWriteData:(int64_t)bytes totalBytesWritten:(int64_t)written totalBytesExpectedToWrite:(int64_t)total {
    if (task == self.prefetch && written > self.expectedSize) [task cancel];
}
- (void)URLSession:(NSURLSession *)session downloadTask:(NSURLSessionDownloadTask *)task
    didFinishDownloadingToURL:(NSURL *)location {
    if (task != self.prefetch || self.mode != NGDownload || task.countOfBytesReceived != self.expectedSize ||
        [(NSHTTPURLResponse *)task.response statusCode] != 200) return;
    NSFileManager *fm = NSFileManager.defaultManager;
    NSURL *dir = [fm.temporaryDirectory URLByAppendingPathComponent:NSUUID.UUID.UUIDString isDirectory:YES];
    if (![fm createDirectoryAtURL:dir withIntermediateDirectories:NO attributes:@{NSFilePosixPermissions:@0700} error:nil]) return;
    NSURL *file = [dir URLByAppendingPathComponent:@"NiceGit.dmg"];
    if ([fm moveItemAtURL:location toURL:file error:nil]) self.cached = file;
    else [fm removeItemAtURL:dir error:nil];
}
- (void)URLSession:(NSURLSession *)session task:(NSURLSessionTask *)task didCompleteWithError:(NSError *)error {
    if (task == self.prefetch) self.prefetch = nil;
}
- (void)updater:(SPUUpdater *)updater willDownloadUpdate:(SUAppcastItem *)item withRequest:(NSMutableURLRequest *)request {
    // The download-only cache is untrusted. Sparkle still checks the signed
    // appcast and archive before extracting it, then validates the new app.
    if (!self.cached || ![request.URL isEqual:self.source] || ![item.fileURL isEqual:self.source] || self.reuseRequest) return;
    NSData *data = [NSData dataWithContentsOfURL:self.cached options:NSDataReadingMappedIfSafe error:nil];
    if (data.length != item.contentLength || data.length > 128 * 1024 * 1024) return;
    // Sparkle requires HTTP(S). Preserve the original HTTPS URL and serve
    // these bytes through Foundation's cache, falling back to that same URL
    // if the OS evicts them. NSURLCache limits individual entry sizes.
    NSURLCache *cache = NSURLCache.sharedURLCache;
    self.previousCapacity = cache.diskCapacity;
    cache.diskCapacity = MAX(cache.diskCapacity, data.length * 24);
    self.reuseRequest = [request copy];
    NSDictionary *headers = @{@"Content-Type":@"application/octet-stream",
                              @"Content-Length":@(data.length).stringValue,
                              @"Cache-Control":@"private, max-age=300"};
    NSHTTPURLResponse *response = [[NSHTTPURLResponse alloc] initWithURL:request.URL statusCode:200
                                                           HTTPVersion:@"HTTP/1.1" headerFields:headers];
    NSCachedURLResponse *entry = [[NSCachedURLResponse alloc] initWithResponse:response data:data];
    [cache storeCachedResponse:entry forRequest:request];
    request.cachePolicy = NSURLRequestReturnCacheDataElseLoad;
}
- (void)standardUserDriverWillFinishUpdateSession {
    [self clearCache];
    self.version = nil;
}
@end

static NGUpdater *service;
// Commands: sync, show native check, remove temporary files on shutdown.
int nicegit_sparkle(int mode, int blocked, int command) {
    if (![NSThread isMainThread] || mode < NGOff || mode > NGOnQuit) return -1;
    if (command == 2) { [service clearCache]; return 0; }
    if (!service) service = [NGUpdater new];
    if (![service configure:(NGMode)mode blocked:blocked != 0]) return -1;
    if (command == 1 && !blocked) {
        if (service.installNow) service.installNow();
        else if (service.controller.updater.canCheckForUpdates) [service.controller checkForUpdates:nil];
    }
    if (service.installNow) return 4;
    if (service.cached) return 3;
    if (service.prefetch) return 2;
    if (service.version) return 1;
    return 0;
}
