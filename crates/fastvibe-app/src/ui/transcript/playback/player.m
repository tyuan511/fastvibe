#import <AVFoundation/AVFoundation.h>
#import <CoreVideo/CoreVideo.h>
#import <VideoToolbox/VideoToolbox.h>

// The row owns this player. Video frames go through GPUI's Metal surface so
// scrolling, clipping and overlays use the same renderer as the conversation.
@interface FVInlinePlayer : NSObject
@property(nonatomic, strong) AVPlayer *player;
@property(nonatomic, strong) AVPlayerItemVideoOutput *output;
@property(nonatomic) NSUInteger seekGeneration;
@property(nonatomic) BOOL seeking;
@property(nonatomic) BOOL unsupportedFrame;
@end
@implementation FVInlinePlayer
@end

void *fv_media_open(const char *path, bool video) {
    NSURL *url = [NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil];
    AVURLAsset *asset = [AVURLAsset URLAssetWithURL:url options:@{
        AVURLAssetReferenceRestrictionsKey: @(AVAssetReferenceRestrictionForbidAll)
    }];
    AVPlayerItem *item = [AVPlayerItem playerItemWithAsset:asset];
    FVInlinePlayer *media = [FVInlinePlayer new];
    media.player = [AVPlayer new];
    media.player.muted = video;
    if (video) {
        media.output = [[AVPlayerItemVideoOutput alloc] initWithPixelBufferAttributes:@{
            (id)kCVPixelBufferPixelFormatTypeKey: @(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange),
            (id)kCVPixelBufferMetalCompatibilityKey: @YES,
            (id)kCVPixelBufferIOSurfacePropertiesKey: @{}
        }];
        [item addOutput:media.output];
        // Pixel-buffer output alone returns the encoded landscape frame even for
        // portrait or mirrored footage. Apply the track's display transform first.
        __weak FVInlinePlayer *owner = media;
        void (^ready)(AVVideoComposition *, NSError *) = ^(AVVideoComposition *composition, NSError *error) {
            (void)error;
            dispatch_async(dispatch_get_main_queue(), ^{
                FVInlinePlayer *active = owner;
                if (!active) return;
                item.videoComposition = composition;
                [active.player replaceCurrentItemWithPlayerItem:item];
            });
        };
        if (@available(macOS 13.0, *)) {
            [AVVideoComposition videoCompositionWithPropertiesOfAsset:asset completionHandler:ready];
        } else {
            dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
                ready([AVVideoComposition videoCompositionWithPropertiesOfAsset:asset], nil);
            });
        }
    } else {
        [media.player replaceCurrentItemWithPlayerItem:item];
    }
    return (__bridge_retained void *)media;
}

void fv_media_close(void *handle) {
    FVInlinePlayer *media = (__bridge_transfer FVInlinePlayer *)handle;
    [media.player pause];
    [media.player replaceCurrentItemWithPlayerItem:nil];
}

typedef struct {
    double position, duration, width, height;
    int status;
    bool playing, seeking;
} FVMediaState;

FVMediaState fv_media_state(void *handle) {
    FVInlinePlayer *media = (__bridge FVInlinePlayer *)handle;
    AVPlayerItem *item = media.player.currentItem;
    if (!item) return (FVMediaState){0};
    CGSize size = item.presentationSize;
    int status = media.unsupportedFrame || item.status == AVPlayerItemStatusFailed || media.player.status == AVPlayerStatusFailed
        ? -1 : (item.status == AVPlayerItemStatusReadyToPlay ? 1 : 0);
    return (FVMediaState){
        CMTimeGetSeconds(item.currentTime), CMTimeGetSeconds(item.duration),
        size.width, size.height, status,
        media.player.timeControlStatus != AVPlayerTimeControlStatusPaused, media.seeking
    };
}

void fv_media_error(void *handle, char *text, size_t capacity) {
    FVInlinePlayer *media = (__bridge FVInlinePlayer *)handle;
    NSError *error = media.player.currentItem.error ?: media.player.error;
    snprintf(text, capacity, "%s", media.unsupportedFrame ? "视频像素格式不受支持" : (error.localizedDescription.UTF8String ?: ""));
}

void fv_media_rate(void *handle, float rate) {
    FVInlinePlayer *media = (__bridge FVInlinePlayer *)handle;
    media.player.rate = rate;
}

void fv_media_mute(void *handle, bool muted) {
    FVInlinePlayer *media = (__bridge FVInlinePlayer *)handle;
    media.player.muted = muted;
}

void fv_media_seek(void *handle, double seconds) {
    FVInlinePlayer *media = (__bridge FVInlinePlayer *)handle;
    NSUInteger request = ++media.seekGeneration;
    media.seeking = YES;
    [media.player seekToTime:CMTimeMakeWithSeconds(seconds, 60000)
             toleranceBefore:kCMTimeZero toleranceAfter:kCMTimeZero
           completionHandler:^(BOOL finished) {
        (void)finished;
        dispatch_async(dispatch_get_main_queue(), ^{
            if (request == media.seekGeneration) media.seeking = NO;
        });
    }];
}

// copyPixelBuffer returns a retained frame. Rust adopts its +1 reference.
CVPixelBufferRef fv_media_copy_frame(void *handle) {
    FVInlinePlayer *media = (__bridge FVInlinePlayer *)handle;
    if (!media.output || !media.player.currentItem) return NULL;
    CMTime time = media.player.currentItem.currentTime;
    if (!CMTIME_IS_NUMERIC(time) || ![media.output hasNewPixelBufferForItemTime:time]) return NULL;
    CVPixelBufferRef frame = [media.output copyPixelBufferForItemTime:time itemTimeForDisplay:NULL];
    if (frame && (CVPixelBufferGetPixelFormatType(frame) != kCVPixelFormatType_420YpCbCr8BiPlanarFullRange ||
                  CVPixelBufferGetPlaneCount(frame) != 2)) {
        CFRelease(frame);
        media.unsupportedFrame = YES;
        [media.player pause];
        return NULL;
    }
    return frame;
}

// A Metal video surface has no opacity channel in GPUI. Supply a BGRA frame for the
// short crossfade, using the decoder's color attachments for the YCbCr conversion.
bool fv_media_bgra(CVPixelBufferRef source, size_t width, size_t height, uint8_t *bytes) {
    if (!source || !bytes || width == 0 || height == 0 || width > 1536 || height > 1536) return false;
    CVPixelBufferRef dest = NULL;
    if (CVPixelBufferCreateWithBytes(NULL, width, height, kCVPixelFormatType_32BGRA,
            bytes, width * 4, NULL, NULL, NULL, &dest) != kCVReturnSuccess) return false;
    VTPixelTransferSessionRef transfer = NULL;
    OSStatus status = VTPixelTransferSessionCreate(NULL, &transfer);
    if (status == noErr) {
        status = VTPixelTransferSessionTransferImage(transfer, source, dest);
        VTPixelTransferSessionInvalidate(transfer);
        CFRelease(transfer);
    }
    CVPixelBufferRelease(dest);
    return status == noErr;
}
