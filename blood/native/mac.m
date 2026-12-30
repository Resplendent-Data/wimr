#import "apple.m"
#import "host.h"
#include <mach/mach_time.h>
#import "window.h"

uint64_t wm_string(uint64_t kind, uint64_t pid, uint8_t *out, size_t cap) {
    char text[PROC_PIDPATHINFO_MAXSIZE] = {0};
    size_t size = sizeof(text);
    switch (kind) {
        case 0: sysctlbyname("machdep.cpu.brand_string",text,&size,NULL,0); break;
        case 1: proc_name((int)pid,text,sizeof(text)); break;
        case 2: proc_pidpath((int)pid,text,sizeof(text)); break;
        case 3: return copy_text(search,out,cap);
        case 4: { time_t t = pid; strftime(text,size,"%H:%M:%S",localtime(&t)); break; }
    }
    return copy_text(text,out,cap);
}

static Client *clients;
static size_t nclients, capacity;
static void record(void *unused, int32_t pid, uint64_t id, uint64_t busy) {
    if (nclients == capacity) {
        size_t next = capacity + 128;
        Client *p = realloc(clients,next*sizeof(Client));
        if (!p) return;
        clients=p; capacity=next;
    }
    clients[nclients++] = (Client){id,pid,busy,0,1};
}
uint64_t wm_clients(Client *out, size_t cap) {
    if (nclients && cap>=nclients) memcpy(out,clients,nclients*sizeof(Client));
    return nclients;
}

// Use whole-device counters independently of process visibility. Changing
// the set of drives invalidates the previous aggregate for one interval.
static void disk_stats(Machine *m) {
    io_iterator_t iter;
    if (IOServiceGetMatchingServices(kIOMainPortDefault,IOServiceMatching("IOBlockStorageDriver"),&iter)) return;
    io_object_t driver;
    while ((driver=IOIteratorNext(iter))) {
        io_registry_entry_t device;
        if (!IORegistryEntryGetParentEntry(driver,kIOServicePlane,&device)) {
            NSDictionary *info=CFBridgingRelease(IORegistryEntryCreateCFProperty(
                device,CFSTR("Protocol Characteristics"),kCFAllocatorDefault,0));
            IOObjectRelease(device);
            if ([info[@"Physical Interconnect"] isEqual:@"Virtual Interface"]) {
                IOObjectRelease(driver);
                continue;
            }
        }
        NSDictionary *stats=CFBridgingRelease(IORegistryEntryCreateCFProperty(
            driver,CFSTR("Statistics"),kCFAllocatorDefault,0));
        uint64_t ident;
        if ([stats[@"Bytes (Read)"] isKindOfClass:NSNumber.class] &&
            [stats[@"Bytes (Write)"] isKindOfClass:NSNumber.class] &&
            !IORegistryEntryGetRegistryEntryID(driver,&ident)) {
            m->disk+=ident;
            m->read_bytes+=[stats[@"Bytes (Read)"] unsignedLongLongValue];
            m->write_bytes+=[stats[@"Bytes (Write)"] unsignedLongLongValue];
        }
        IOObjectRelease(driver);
    }
    IOObjectRelease(iter);
}

static Machine counters(void) {
    static io_connect_t power;
    static mach_port_t host;
    if (!host) { host = mach_host_self(); power = wimr_power_open(); }
    Machine m = fresh();
    m.mac=1;
    disk_stats(&m);
    m.cores = NSProcessInfo.processInfo.processorCount;
    m.ram = NSProcessInfo.processInfo.physicalMemory / 1048576.;
    host_cpu_load_info_data_t cpu = {0};
    mach_msg_type_number_t n = HOST_CPU_LOAD_INFO_COUNT;
    host_statistics(host,HOST_CPU_LOAD_INFO,(host_info_t)&cpu,&n);
    m.user = (uint64_t)cpu.cpu_ticks[CPU_STATE_USER]+cpu.cpu_ticks[CPU_STATE_NICE];
    m.kernel = cpu.cpu_ticks[CPU_STATE_SYSTEM];
    m.total = m.user + m.kernel + cpu.cpu_ticks[CPU_STATE_IDLE];
    vm_statistics64_data_t vm = {0};
    n=HOST_VM_INFO64_COUNT;
    host_statistics64(host,HOST_VM_INFO64,(host_info64_t)&vm,&n);
    double scale = vm_page_size / 1048576.;
    m.a = vm.wire_count * scale;
    m.b = vm.compressor_page_count * scale;
    m.used = m.a + m.b + MAX(0., (double)vm.internal_page_count-vm.purgeable_count)*scale;
    struct xsw_usage swap;
    size_t size=sizeof(swap);
    if (!sysctlbyname("vm.swapusage",&swap,&size,NULL,0)) m.swap=swap.xsu_used/1048576.;
    int pressure;
    size=sizeof(pressure);
    if (!sysctlbyname("kern.memorystatus_vm_pressure_level",&pressure,&size,NULL,0)) m.pressure=pressure;
    int32_t stats[4]={-1,-1,-1,0};
    nclients=0;
    wimr_gpu(stats,NULL,record);
    m.gpu=stats[0]; m.render=stats[1]; m.tile=stats[2]; m.gpu_cores=MAX(0,stats[3]);
    m.watts=wimr_watts(power);
    struct BatteryInfo b;
    if (wimr_battery(&b)) {
        m.percent=b.percent;
        m.remaining=(double)b.remaining*b.mv/1e6;
        m.capacity=(double)b.full*b.mv/1e6;
        m.flow=(double)b.ma*b.mv/1e6;
        m.battery= b.ma<0 || !b.external ? 1 : b.charged ? 3 : b.charging ? 2 : 4;
        if (b.minutes>0 && b.minutes<65535) m.minutes=b.minutes;
    }
    return m;
}

// Keep the last RSS sample only for the same PID and BSD launch time.
static Proc *restricted;
static size_t count;
static uint64_t refreshed;
static void refresh(uint64_t now) {
    refreshed=now;
    count=0;
    FILE *ps=popen("LC_ALL=C /bin/ps -A -o pid=,rss=,time=", "r");
    if (!ps) return;
    char line[200];
    while (fgets(line,sizeof line,ps)) {
        unsigned pid,rss,mins;
        double secs;
        if (sscanf(line,"%u %u %u:%lf",&pid,&rss,&mins,&secs)!=4) continue;
        if (count%128==0) {
            Proc *p=realloc(restricted,(count+128)*sizeof(Proc));
            if (!p) break;
            restricted=p;
        }
        restricted[count++]=(Proc){pid,0,(mins*60.+secs)*1e9,0,(uint64_t)rss*1024,now,1};
    }
    pclose(ps);
}

uint64_t wm_read(Machine *m, size_t len, Proc *out, size_t cap) {
    @autoreleasepool {
        if (!len) return 0;
        *m=counters();
        struct ProcessId *ids=calloc(cap,sizeof(*ids));
        if (!ids) return 0;
        size_t n=wimr_processes(ids,cap), written=0;
        if (n>cap) { free(ids); return n; }
        mach_timebase_info_data_t scale;
        mach_timebase_info(&scale);
        for (size_t i=0;i<n;i++) {
            int pid=ids[i].pid;
            struct rusage_info_v0 r;
            Proc p={.pid=pid,.stamp=m->time};
            if (wimr_usage(pid,&r,&p)) {
                uint64_t ns=(r.ri_user_time+r.ri_system_time)*(double)scale.numer/scale.denom;
                uint64_t uuid;
                memcpy(&uuid,r.ri_uuid,sizeof(uuid));
                p.start=r.ri_proc_start_abstime^uuid;
                p.cpu=ns;
                p.bytes=r.ri_phys_footprint;
                out[written++]=p;
            } else if (pid>0) {
                if (!refreshed || m->time-refreshed>=10000000000ull) refresh(m->time);
                for (size_t j=0;j<count;j++) {
                    Proc *p=restricted+j;
                    if (p->pid!=pid) continue;
                    if (p->stamp==m->time) p->start=ids[i].start;
                    if (p->start==ids[i].start) out[written++]=*p;
                    break;
                }
            }
        }
        free(ids);
        m->missing=n-written;
        return written;
    }
}
