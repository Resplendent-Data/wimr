// Thin bridge for IOKit's dynamically typed properties and AppKit's icon service.
#import <AppKit/AppKit.h>
#import <IOKit/IOKitLib.h>

static NSDictionary *properties(io_registry_entry_t entry) {
    CFMutableDictionaryRef result = NULL;
    if (IORegistryEntryCreateCFProperties(entry, &result, kCFAllocatorDefault, 0) != KERN_SUCCESS)
        return nil;
    return CFBridgingRelease(result);
}

static int32_t number(NSDictionary *stats, NSString *name) {
    id value = stats[name];
    return [value isKindOfClass:NSNumber.class] ? [value intValue] : -1;
}

// AppUsage and PerformanceStatistics are optional driver properties. A missing
// property is different from a counter reporting zero.
void wimr_gpu(int32_t *stats, void *context,
              void (*record)(void *, int32_t, uint64_t, uint64_t)) {
    @autoreleasepool {
        io_service_t gpu = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching("IOAccelerator"));
        if (!gpu) return;
        NSDictionary *device = properties(gpu);
        stats[3] = number(device, @"gpu-core-count");
        id metrics = device[@"PerformanceStatistics"];
        if ([metrics isKindOfClass:NSDictionary.class]) {
            stats[0] = number(metrics, @"Device Utilization %");
            stats[1] = number(metrics, @"Renderer Utilization %");
            stats[2] = number(metrics, @"Tiler Utilization %");
        }
        io_iterator_t children = 0;
        if (IORegistryEntryGetChildIterator(gpu, kIOServicePlane, &children) == KERN_SUCCESS) {
            io_registry_entry_t client;
            while ((client = IOIteratorNext(children))) {
                NSDictionary *props = properties(client);
                uint64_t key;
                bool valid = IORegistryEntryGetRegistryEntryID(client, &key) == KERN_SUCCESS;
                IOObjectRelease(client);
                NSString *owner = props[@"IOUserClientCreator"];
                NSArray *usage = props[@"AppUsage"];
                if (!valid || ![owner isKindOfClass:NSString.class] || ![owner hasPrefix:@"pid "] ||
                    ![usage isKindOfClass:NSArray.class]) continue;
                int32_t pid = [owner substringFromIndex:4].intValue;
                uint64_t time = 0;
                bool found = false;
                for (id item in usage) {
                    if (![item isKindOfClass:NSDictionary.class]) continue;
                    id ns = item[@"accumulatedGPUTime"];
                    if ([ns isKindOfClass:NSNumber.class]) {
                        time += [ns unsignedLongLongValue];
                        found = true;
                    }
                }
                if (found && pid > 0) record(context, pid, key, time);
            }
            IOObjectRelease(children);
        }
        IOObjectRelease(gpu);
    }
}

// AppKit draws into premultiplied RGBA. Rune expects straight alpha.
bool wimr_icon(const char *path, unsigned char *rgba, int32_t side) {
    @autoreleasepool {
        NSString *file = [NSString stringWithUTF8String:path];
        if (!file) return false;
        NSImage *image = [NSWorkspace.sharedWorkspace iconForFile:file];
        if (!image) return false;
        NSBitmapImageRep *rep = [[NSBitmapImageRep alloc]
            initWithBitmapDataPlanes:NULL pixelsWide:side pixelsHigh:side
            bitsPerSample:8 samplesPerPixel:4 hasAlpha:YES isPlanar:NO
            colorSpaceName:NSDeviceRGBColorSpace bitmapFormat:0
            bytesPerRow:side*4 bitsPerPixel:32];
        NSGraphicsContext *ctx = [NSGraphicsContext graphicsContextWithBitmapImageRep:rep];
        if (!ctx) return false;
        [NSGraphicsContext saveGraphicsState];
        NSGraphicsContext.currentContext = ctx;
        [image drawInRect:NSMakeRect(0, 0, side, side) fromRect:NSZeroRect
                operation:NSCompositingOperationCopy fraction:1.0];
        [NSGraphicsContext restoreGraphicsState];
        memcpy(rgba, rep.bitmapData, side * side * 4);
        for (int i = 0; i < side * side * 4; i += 4) {
            int a = rgba[i + 3];
            if (a > 0 && a < 255) {
                for (int j = i; j < i + 3; j++) rgba[j] = MIN(255, rgba[j] * 255 / a);
            }
        }
        return true;
    }
}
