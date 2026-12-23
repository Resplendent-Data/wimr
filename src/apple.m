// Thin bridge for IOKit's dynamically typed properties and AppKit's icon service.
#import <AppKit/AppKit.h>
#import <IOKit/IOKitLib.h>
#import <libproc.h>
#import <sys/sysctl.h>

// AppleSMC user-client layout. Only query the type and read the PSTR
// (system total) sensor. No writes, privileged helper or polling process.
typedef struct {
    uint32_t key;
    uint8_t version[6];
    uint32_t limits[4];
    struct { uint32_t size, type; uint8_t attributes; } info;
    uint8_t result, status, command;
    uint32_t data;
    uint8_t bytes[32];
} SmcRequest;
_Static_assert(sizeof(SmcRequest) == 80, "Unexpected SMC request layout");

static bool read_system_power(io_connect_t connection, uint8_t command, SmcRequest *output) {
    SmcRequest input = { .key = 'PSTR', .command = command };
    if (command == 5) input.info.size = sizeof(float);
    size_t size = sizeof(*output);
    return IOConnectCallStructMethod(connection, 2, &input, sizeof(input), output, &size)
        == KERN_SUCCESS && size == sizeof(*output) && output->result == 0;
}

io_connect_t wimr_power_open(void) {
    io_service_t service = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching("AppleSMC"));
    if (!service) return 0;
    io_connect_t connection = 0;
    kern_return_t result = IOServiceOpen(service, mach_task_self(), 0, &connection);
    IOObjectRelease(service);
    if (result != KERN_SUCCESS) return 0;
    SmcRequest output = {0};
    if (read_system_power(connection, 9, &output) && output.info.type == 'flt '
        && output.info.size == sizeof(float)) return connection;
    IOServiceClose(connection);
    return 0;
}

void wimr_power_close(io_connect_t connection) {
    if (connection) IOServiceClose(connection);
}

float wimr_watts(io_connect_t connection) {
    SmcRequest output = {0};
    if (connection && read_system_power(connection, 5, &output)) {
        float watts;
        memcpy(&watts, output.bytes, sizeof(watts));
        if (isfinite(watts) && watts > 0) return watts;
    }
    // Some laptops only publish a slower system load in milliwatts.
    // SystemPowerIn also includes battery charging, so never substitute it.
    @autoreleasepool {
        io_service_t battery = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching("AppleSmartBattery"));
        if (!battery) return -1;
        id data = CFBridgingRelease(IORegistryEntryCreateCFProperty(
            battery, CFSTR("PowerTelemetryData"), kCFAllocatorDefault, 0));
        IOObjectRelease(battery);
        if (![data isKindOfClass:NSDictionary.class]) return -1;
        id load = data[@"SystemLoad"];
        return [load isKindOfClass:NSNumber.class] ? [load longLongValue] / 1000.f : -1;
    }
}

// The BSD process table includes a start time even for processes whose resource
// counters are restricted. Pair it with the PID before reusing an RSS estimate.
struct ProcessId {
    int32_t pid;
    uint64_t start;
};

size_t wimr_processes(struct ProcessId *ids, size_t capacity) {
    int mib[] = {CTL_KERN, KERN_PROC, KERN_PROC_ALL, 0};
    size_t bytes = capacity * sizeof(struct kinfo_proc);
    struct kinfo_proc *table = malloc(bytes);
    if (!table) return 0;
    if (sysctl(mib, 4, table, &bytes, NULL, 0) != 0) {
        bool retry = errno == ENOMEM;
        free(table);
        return retry ? capacity + 1 : 0;
    }
    size_t count = bytes / sizeof(*table);
    for (size_t i = 0; i < count; ++i) {
        struct timeval t = table[i].kp_proc.p_starttime;
        ids[i].pid = table[i].kp_proc.p_pid;
        ids[i].start = (uint64_t)t.tv_sec * 1000000 + t.tv_usec;
    }
    free(table);
    return count;
}

static NSDictionary *properties(io_registry_entry_t entry) {
    CFMutableDictionaryRef result = NULL;
    if (IORegistryEntryCreateCFProperties(entry, &result, kCFAllocatorDefault, 0) != KERN_SUCCESS)
        return nil;
    return CFBridgingRelease(result);
}

// v6 extends the same prefix as v0. Keep a single libproc call per PID,
// including when access is denied. Older kernels may reject the flavor.
bool wimr_usage(int pid, struct rusage_info_v0 *info, uint64_t *energy) {
#ifdef RUSAGE_INFO_V6
    struct rusage_info_v6 usage = {0};
    if (proc_pid_rusage(pid, RUSAGE_INFO_V6, (rusage_info_t *)&usage) == 0) {
        memcpy(info, &usage, sizeof(*info));
        *energy = usage.ri_energy_nj;
        return true;
    }
    if (errno != EINVAL) return false;
#endif
    return proc_pid_rusage(pid, RUSAGE_INFO_V0, (rusage_info_t *)info) == 0;
}

// Read a consistent battery snapshot. On newer Macs the mAh fields live
// inside BatteryData, while the top-level capacities are percentages.
struct BatteryInfo {
    int32_t percent, remaining, full, mv, ma, charging, charged, external, minutes;
};

bool wimr_battery(struct BatteryInfo *out) {
    @autoreleasepool {
        io_service_t service = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching("AppleSmartBattery"));
        if (!service) return false;
        NSDictionary *p = properties(service);
        IOObjectRelease(service);
        if (!p[@"CurrentCapacity"] || [p[@"MaxCapacity"] intValue] <= 0) return false;
        NSDictionary *data = p[@"BatteryData"];
        if (![data isKindOfClass:NSDictionary.class]) data = nil;
        int max = [p[@"MaxCapacity"] intValue];
        int current = [p[@"CurrentCapacity"] intValue];
        out->percent = (int)lround(100. * current / max);
        out->full = [data[@"AppleRawMaxCapacity"] ?: p[@"AppleRawMaxCapacity"] ?: data[@"FullChargeCapacity"] intValue];
        NSNumber *remaining = data[@"AppleRawCurrentCapacity"] ?: p[@"AppleRawCurrentCapacity"] ?: data[@"RemainingCapacity"];
        out->remaining = remaining ? remaining.intValue : (int)lround(out->full * out->percent / 100.);
        if (!out->full && max > 100) {
            out->full = max;
            out->remaining = current;
        }
        out->mv = [p[@"Voltage"] intValue];
        out->ma = [p[@"Amperage"] intValue] ?: [p[@"InstantAmperage"] intValue];
        out->charging = [p[@"IsCharging"] boolValue];
        out->charged = [p[@"FullyCharged"] boolValue];
        out->external = [p[@"ExternalConnected"] boolValue];
        out->minutes = [p[@"TimeRemaining"] intValue];
        return true;
    }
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
        id cores = CFBridgingRelease(IORegistryEntryCreateCFProperty(
            gpu, CFSTR("gpu-core-count"), kCFAllocatorDefault, 0));
        if ([cores isKindOfClass:NSNumber.class]) stats[3] = [cores intValue];
        id metrics = CFBridgingRelease(IORegistryEntryCreateCFProperty(
            gpu, CFSTR("PerformanceStatistics"), kCFAllocatorDefault, 0));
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
                NSArray *usage = props[@"AppUsage"];
                bool valid = [usage isKindOfClass:NSArray.class] && usage.count &&
                    IORegistryEntryGetRegistryEntryID(client, &key) == KERN_SUCCESS;
                IOObjectRelease(client);
                NSString *owner = props[@"IOUserClientCreator"];
                if (!valid || ![owner isKindOfClass:NSString.class] || ![owner hasPrefix:@"pid "]) continue;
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
