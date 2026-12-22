#import <Foundation/Foundation.h>
#import <VideoToolbox/VideoToolbox.h>
#import <CoreVideo/CoreVideo.h>
#import <CoreMedia/CoreMedia.h>
#include <stdlib.h>

// Borrowed only for the duration of Completion. The parameter sets have
// Annex B start codes, while the sample still contains length-prefixed NALs.
typedef struct {
    const uint8_t *parameters, *bytes;
    size_t parameterSize, size, lengthField;
} EncodedSample;
typedef void (*Completion)(void *, int32_t, const EncodedSample *);
typedef struct {Completion done;void *context;CVPixelBufferRef image;} Pending;
typedef struct {
    VTCompressionSessionRef codec;
    VTPixelTransferSessionRef transfer;
    CVPixelBufferPoolRef bgra, nv12;
    bool skipNV12;
    int width, height, fps;
    int64_t sequence;
} Encoder;
static void finish(Pending *pending,OSStatus status,const EncodedSample *data) {
    pending->done(pending->context,status,data);
    CVPixelBufferRelease(pending->image);free(pending);
}
static void output(void *context,void *frame,OSStatus status,VTEncodeInfoFlags flags,CMSampleBufferRef sample) {
    (void)context;(void)flags;
    @autoreleasepool {
        Pending *pending=frame;
        if(status || !sample){finish(pending,status,NULL);return;}
        CMBlockBufferRef block=CMSampleBufferGetDataBuffer(sample);
        size_t size=block?CMBlockBufferGetDataLength(block):0;
        if(!size || size>16*1024*1024){finish(pending,-1,NULL);return;}
        // VideoToolbox usually supplies one contiguous block. Keep a
        // temporary copy alive through the callback only for split blocks.
        char *bytes = NULL;
        size_t contiguous = 0;
        __attribute__((objc_precise_lifetime)) NSMutableData *copy = nil;
        if (CMBlockBufferGetDataPointer(block,0,&contiguous,NULL,&bytes) ||
            !bytes || contiguous < size) {
            copy = [NSMutableData dataWithLength:size];
            if (!copy || CMBlockBufferCopyDataBytes(block,0,size,copy.mutableBytes)) {
                finish(pending,-1,NULL);
                return;
            }
            bytes = copy.mutableBytes;
        }
        CMVideoFormatDescriptionRef format=CMSampleBufferGetFormatDescription(sample);
        if(!format){finish(pending,-1,NULL);return;}
        size_t count=0,parameterSize=0;const uint8_t *parameter=NULL;int length=0;
        __auto_type parameterSet = CMFormatDescriptionGetMediaSubType(format)==kCMVideoCodecType_HEVC ? CMVideoFormatDescriptionGetHEVCParameterSetAtIndex : CMVideoFormatDescriptionGetH264ParameterSetAtIndex;
        if(parameterSet(format,0,&parameter,&parameterSize,&count,&length)||length<1||length>4){finish(pending,-1,NULL);return;}
        CFArrayRef attachments=CMSampleBufferGetSampleAttachmentsArray(sample,false);
        bool key=true;
        if(attachments&&CFArrayGetCount(attachments)){
            CFDictionaryRef info=CFArrayGetValueAtIndex(attachments,0);
            key=!CFDictionaryContainsKey(info,kCMSampleAttachmentKey_NotSync)||CFDictionaryGetValue(info,kCMSampleAttachmentKey_NotSync)==kCFBooleanFalse;
        }
        __attribute__((objc_precise_lifetime)) NSMutableData *prefix = nil;
        if(key){
            prefix = [NSMutableData dataWithCapacity:128];
            const uint8_t start[4]={0,0,0,1};
            for(size_t i=0;i<count;i++){
                if(parameterSet(format,i,&parameter,&parameterSize,NULL,NULL) ||
                   parameterSize > 16*1024*1024 || prefix.length+4+parameterSize > 16*1024*1024) {
                    finish(pending,-1,NULL);
                    return;
                }
                [prefix appendBytes:start length:4];
                [prefix appendBytes:parameter length:parameterSize];
            }
        }
        EncodedSample encoded = {prefix.bytes,(const uint8_t *)bytes,prefix.length,size,(size_t)length};
        finish(pending,0,&encoded);
    }
}
static OSStatus number(VTSessionRef session,CFStringRef key,int32_t value){
    CFNumberRef n=CFNumberCreate(NULL,kCFNumberSInt32Type,&value);OSStatus s=VTSessionSetProperty(session,key,n);CFRelease(n);return s;
}
int32_t lrd_vt_rate(Encoder *e,uint32_t bitrate,uint32_t fps){
    OSStatus s=number(e->codec,kVTCompressionPropertyKey_AverageBitRate,bitrate);
    if(!s && e->fps != (int)fps)
        s=number(e->codec,kVTCompressionPropertyKey_ExpectedFrameRate,fps);
    if(s)return s;
    e->fps=fps;
    // Retain the negotiated profile and periodic IDRs. Request a short
    // burst window in addition to the average rate. The optional property
    // is a codec hint here, not a replacement for the transport pacer.
    @autoreleasepool {
        double seconds = MAX(0.15, 1.0 / fps);
        uint32_t bytes = MAX(32768u, (uint32_t)(bitrate * 1.5 * seconds / 8.0));
        NSArray *limits = @[@(bytes), @(seconds)];
        if (VTSessionSetProperty(e->codec, kVTCompressionPropertyKey_DataRateLimits,
                                 (__bridge CFArrayRef)limits) != noErr) {
            // Do not retain a previously accepted cap after a rate change.
            (void)VTSessionSetProperty(e->codec, kVTCompressionPropertyKey_DataRateLimits, NULL);
        }
    }
    return noErr;
}
void lrd_vt_destroy(Encoder *e){
    if(!e)return;
    if(e->codec){VTCompressionSessionCompleteFrames(e->codec,kCMTimeInvalid);VTCompressionSessionInvalidate(e->codec);CFRelease(e->codec);}
    if(e->bgra)CFRelease(e->bgra);
    if(e->nv12)CFRelease(e->nv12);
    if(e->transfer)CFRelease(e->transfer);
    free(e);
}
Encoder *lrd_vt_create(uint32_t width,uint32_t height,uint32_t fps,uint32_t bitrate,bool hevc,int32_t *error){
    @autoreleasepool {
        Encoder *e=calloc(1,sizeof(*e));if(!e){*error=-1;return NULL;}e->width=width;e->height=height;
        NSDictionary *spec=@{(__bridge NSString *)kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder:@YES};
        OSStatus s=VTCompressionSessionCreate(NULL,width,height,hevc ? kCMVideoCodecType_HEVC : kCMVideoCodecType_H264,(__bridge CFDictionaryRef)spec,NULL,NULL,output,NULL,&e->codec);
        if(!s)s=VTSessionSetProperty(e->codec,kVTCompressionPropertyKey_RealTime,kCFBooleanTrue);
        if(!s)s=VTSessionSetProperty(e->codec,kVTCompressionPropertyKey_AllowFrameReordering,kCFBooleanFalse);
        if(!s)s=VTSessionSetProperty(e->codec,kVTCompressionPropertyKey_ProfileLevel,
            hevc ? kVTProfileLevel_HEVC_Main_AutoLevel : kVTProfileLevel_H264_ConstrainedBaseline_AutoLevel);
        if(!s)(void)number(e->codec,kVTCompressionPropertyKey_MaxFrameDelayCount,1);
        // Match the NVENC interval. Periodic large IDRs can block several
        // desktop updates. Forced IDRs on loss and resize remain immediate.
        if(!s)(void)number(e->codec,kVTCompressionPropertyKey_MaxKeyFrameInterval,5*fps);
        if(!s){s=lrd_vt_rate(e,bitrate,fps);if(s)fprintf(stderr,"VT rate failed: %d\n",s);}
        if(!s){s=VTCompressionSessionPrepareToEncodeFrames(e->codec);if(s)fprintf(stderr,"VT prepare failed: %d\n",s);}
        CFTypeRef hardware=NULL;
        if(!s){
            OSStatus query=VTSessionCopyProperty(e->codec,kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder,NULL,&hardware);
            // Apple's low-latency encoder does not expose this optional property
            // on every release. RequireHardwareAcceleratedVideoEncoder above is
            // mandatory selection: creation cannot silently choose software.
            if(query==0&&hardware!=kCFBooleanTrue)s=-1;
            else if(query!=0&&query!=kVTPropertyNotSupportedErr)s=query;
        }
        if(hardware)CFRelease(hardware);
        if(s){*error=s;lrd_vt_destroy(e);return NULL;}*error=0;return e;
    }
}

// Most sessions never resize. Allocate transfer resources only on the first
// resize and keep ScreenCaptureKit's video-range YUV format when supported.
static OSStatus scale(Encoder *e, CVPixelBufferRef input, OSType format,
                      CVPixelBufferPoolRef *pool, CVPixelBufferRef *image) {
    if (!e->transfer) {
        OSStatus status = VTPixelTransferSessionCreate(NULL, &e->transfer);
        if (status) return status;
    }
    if (!*pool) {
        NSDictionary *attributes = @{
            (__bridge NSString *)kCVPixelBufferWidthKey: @(e->width),
            (__bridge NSString *)kCVPixelBufferHeightKey: @(e->height),
            (__bridge NSString *)kCVPixelBufferPixelFormatTypeKey: @(format),
            (__bridge NSString *)kCVPixelBufferIOSurfacePropertiesKey: @{}
        };
        CVReturn status = CVPixelBufferPoolCreate(NULL, NULL,
            (__bridge CFDictionaryRef)attributes, pool);
        if (status) return status;
    }
    CVReturn status = CVPixelBufferPoolCreatePixelBuffer(NULL, *pool, image);
    if (status) return status;
    return VTPixelTransferSessionTransferImage(e->transfer, input, *image);
}

void lrd_vt_submit(Encoder *e,CVPixelBufferRef input,bool key,void *context,Completion done){
    @autoreleasepool {
        CVPixelBufferRef image=NULL;OSStatus status=0;
        if(CVPixelBufferGetWidth(input)==(size_t)e->width&&CVPixelBufferGetHeight(input)==(size_t)e->height)image=CVPixelBufferRetain(input);
        else {
            OSType format = CVPixelBufferGetPixelFormatType(input);
            if (!e->skipNV12 && format == kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange) {
                status = scale(e, input, format, &e->nv12, &image);
                if (status) {
                    if (image) CVPixelBufferRelease(image);
                    image = NULL;
                    e->skipNV12 = true;
                }
            }
            if (!image)
                status = scale(e, input, kCVPixelFormatType_32BGRA, &e->bgra, &image);
        }
        if(status){if(image)CVPixelBufferRelease(image);done(context,status,NULL);return;}
        Pending *pending=calloc(1,sizeof(*pending));if(!pending){CVPixelBufferRelease(image);done(context,-1,NULL);return;}
        pending->image=image;pending->done=done;pending->context=context;
        NSDictionary *options=key?@{(__bridge NSString *)kVTEncodeFrameOptionKey_ForceKeyFrame:@YES}:nil;
        status=VTCompressionSessionEncodeFrame(e->codec,image,CMTimeMake(e->sequence++,e->fps),CMTimeMake(1,e->fps),(__bridge CFDictionaryRef)options,pending,NULL);
        if(status)finish(pending,status,NULL);
    }
}
// Only JPEG thumbnails and software paths need a packed snapshot. Keep
// ScreenCaptureKit's original biplanar buffer for the hardware encoder.
CVPixelBufferRef lrd_vt_snapshot(CVPixelBufferRef input) {
    @autoreleasepool {
        VTPixelTransferSessionRef transfer = NULL;
        CVPixelBufferRef image = NULL;
        NSDictionary *attrs = @{(__bridge NSString *)kCVPixelBufferIOSurfacePropertiesKey:@{}};
        OSStatus s = VTPixelTransferSessionCreate(NULL, &transfer);
        if (!s) s = CVPixelBufferCreate(NULL, CVPixelBufferGetWidth(input),
            CVPixelBufferGetHeight(input), kCVPixelFormatType_32BGRA,
            (__bridge CFDictionaryRef)attrs, &image);
        if (!s) s = VTPixelTransferSessionTransferImage(transfer, input, image);
        if (transfer) CFRelease(transfer);
        if (s && image) CVPixelBufferRelease(image);
        return s ? NULL : image;
    }
}
CVPixelBufferRef lrd_vt_rgba(const uint8_t *rgba,uint32_t width,uint32_t height){
    @autoreleasepool {
        CVPixelBufferRef image=NULL;NSDictionary *attrs=@{(__bridge NSString *)kCVPixelBufferIOSurfacePropertiesKey:@{}};
        if(CVPixelBufferCreate(NULL,width,height,kCVPixelFormatType_32BGRA,(__bridge CFDictionaryRef)attrs,&image))return NULL;
        if(CVPixelBufferLockBaseAddress(image,0)){CVPixelBufferRelease(image);return NULL;}
        size_t stride=CVPixelBufferGetBytesPerRow(image);uint8_t *target=CVPixelBufferGetBaseAddress(image);
        for(size_t y=0;y<height;y++)for(size_t x=0;x<width;x++){const uint8_t *s=rgba+(y*width+x)*4;uint8_t *d=target+y*stride+x*4;d[0]=s[2];d[1]=s[1];d[2]=s[0];d[3]=s[3];}
        CVPixelBufferUnlockBaseAddress(image,0);return image;
    }
}
double lrd_capture_age(CMSampleBufferRef sample){
    CMTime delta=CMTimeSubtract(CMClockGetTime(CMClockGetHostTimeClock()),CMSampleBufferGetPresentationTimeStamp(sample));
    return CMTimeGetSeconds(delta);
}
