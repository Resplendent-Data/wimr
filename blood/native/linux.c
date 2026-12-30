// Stay on the pre-C23 scanf/strtoull ABI when building on glibc 2.38+.
#define _DEFAULT_SOURCE
#include "gtk.h"
#include <dirent.h>
#include <dlfcn.h>
#include <math.h>
#include <glob.h>
#include <inttypes.h>

// Read a short procfs or sysfs attribute. Never follow a PID's executable
// as a file; only read the name of the /proc link.
static int read_attr(const char *dir,const char *attr,char *buf,size_t cap) {
    char path[PATH_MAX];
    if (snprintf(path,sizeof path,"%s/%s",dir,attr)>=(int)sizeof path) return 0;
    FILE *f=fopen(path,"re");
    if (!f) return 0;
    size_t n=fread(buf,1,cap-1,f);
    fclose(f);
    buf[n]=0;
    g_strchomp(buf);
    return n>0;
}
static double number(const char *dir,const char *attr) {
    char text[80], *end;
    if (!read_attr(dir,attr,text,sizeof text)) return NAN;
    double v=g_ascii_strtod(text,&end);
    return *end || end==text || !isfinite(v) ? NAN : v;
}
uint64_t wm_string(uint64_t kind,uint64_t pid,uint8_t *out,size_t cap) {
    char buf[4096]={0},path[64];
    snprintf(path,sizeof path,"/proc/%" PRIu64,pid);
    if (kind==0) {
        FILE *cpu=fopen("/proc/cpuinfo","re");
        if (cpu) {
            while (fgets(buf,sizeof buf,cpu)) {
                char *colon=strchr(buf,':');
                if (colon && g_str_has_prefix(buf,"model name")) {
                    fclose(cpu);
                    return copy_text(g_strstrip(colon+1),out,cap);
                }
            }
            fclose(cpu);
        }
        return copy_text("Linux",out,cap);
    }
    if (kind==1) read_attr(path,"comm",buf,sizeof buf);
    if (kind==2) {
        strcat(path,"/exe");
        ssize_t n=readlink(path,buf,sizeof buf-1);
        if (n<0) return 0;
        buf[n]=0;
    }
    if (kind==3) return copy_text(search,out,cap);
    if (kind==4) { time_t t=pid; strftime(buf,sizeof buf,"%H:%M:%S",localtime(&t)); }
    if (kind==5) return copy_text("linux",out,cap);
    return copy_text(buf,out,cap);
}

static uint64_t field(const char *s,const char *key) {
    const char *p=strstr(s,key);
    return p?strtoull(p+strlen(key),NULL,10):0;
}
// /sys/block lists whole devices. Exclude loop, device mapper and other
// virtual layers to avoid counting a transfer again above its backing disk.
static void disk_stats(const char *root, Machine *m) {
    DIR *dir=opendir(root);
    if (!dir) return;
    struct dirent *entry;
    while ((entry=readdir(dir))) {
        char path[PATH_MAX],buf[512];
        if (entry->d_name[0]=='.') continue;
        if (snprintf(path,sizeof path,"%s/%s/device",root,entry->d_name)>=(int)sizeof path || access(path,F_OK)) continue;
        *strrchr(path,'/')=0;
        uint64_t reads,writes;
        if (read_attr(path,"stat",buf,sizeof buf) &&
            sscanf(buf,"%*s %*s %" SCNu64 " %*s %*s %*s %" SCNu64,&reads,&writes)==2) {
            m->disk+=entry->d_ino;
            m->read_bytes+=reads*512;
            m->write_bytes+=writes*512;
        }
    }
    closedir(dir);
}

static void process_io(const char *buf,Proc *p) {
    const char *r=strstr(buf,"read_bytes:"), *w=strstr(buf,"write_bytes:");
    if (!r || !w || (w!=buf && w[-1]!='\n')) return;
    if (sscanf(r,"read_bytes: %" SCNu64,&p->read_bytes)==1 &&
        sscanf(w,"write_bytes: %" SCNu64,&p->write_bytes)==1) p->disk=1;
}

static void system_stats(Machine *m) {
    disk_stats("/sys/block",m);
    char buf[8192];
    uint64_t v[8]={0};
    if (read_attr("/proc","stat",buf,sizeof buf)) {
        char *p=buf+3;
        for (int i=0;i<8;i++) {
            v[i]=strtoull(p,&p,10);
            m->total+=v[i];
        }
        m->user=v[0]+v[1];
        m->kernel=v[2]+v[5]+v[6]+v[7];
    }
    m->cores=sysconf(_SC_NPROCESSORS_ONLN);
    if (read_attr("/proc","meminfo",buf,sizeof buf)) {
        m->ram=field(buf,"MemTotal:")/1024.;
        m->a=field(buf,"MemAvailable:")/1024.;
        m->used=m->ram-m->a;
        m->b=field(buf,"Cached:")/1024.;
        m->swap=(field(buf,"SwapTotal:")-field(buf,"SwapFree:"))/1024.;
    }
    if (read_attr("/proc/pressure","memory",buf,sizeof buf) && g_str_has_prefix(buf,"some avg10="))
        m->pressure=g_ascii_strtod(buf+11,NULL);
}

static char *meter,*card;
static GPtrArray *batteries;
static void discover(const char *root) {
    glob_t g={0};
    char pattern[PATH_MAX];
    batteries=g_ptr_array_new_with_free_func(g_free);
    snprintf(pattern,sizeof pattern,"%s/power_supply/*",root);
    glob(pattern,0,NULL,&g);
    for (size_t i=0;i<g.gl_pathc;i++) {
        char *d=g.gl_pathv[i],s[64];
        if (read_attr(d,"type",s,sizeof s) && !strcmp(s,"Battery") &&
            !(read_attr(d,"scope",s,sizeof s) && !strcmp(s,"Device")))
            g_ptr_array_add(batteries,g_strdup(d));
    }
    globfree(&g);
    snprintf(pattern,sizeof pattern,"%s/hwmon/*/power*_label",root);
    glob(pattern,0,NULL,&g);
    for (size_t i=0;i<g.gl_pathc && !meter;i++) {
        char *label=g.gl_pathv[i],s[128];
        FILE *f=fopen(label,"re");
        if (!f) continue;
        int ok=fgets(s,sizeof s,f)!=NULL;
        fclose(f);
        if (!ok) continue;
        g_strstrip(s);
        if (strcasecmp(s,"psys") && strcasecmp(s,"system") && strcasecmp(s,"system power") &&
            strcasecmp(s,"total system power")) continue;
        *strrchr(label,'_')=0;
        char *p=g_strconcat(label,"_input",NULL);
        if (access(p,R_OK)) { g_free(p); p=g_strconcat(label,"_average",NULL); }
        if (access(p,R_OK)) g_free(p); else meter=p;
    }
    globfree(&g);
    snprintf(pattern,sizeof pattern,"%s/drm/card[0-9]*/device/gpu_busy_percent",root);
    glob(pattern,0,NULL,&g);
    for (size_t i=0;i<g.gl_pathc && !card;i++) {
        if (!strchr(strstr(g.gl_pathv[i],"/card"),'-')) card=g_path_get_dirname(g.gl_pathv[i]);
    }
    globfree(&g);
}
static void power(Machine *m) {
    if (meter) {
        double w=number("/",meter);
        if (w>0) m->watts=w/1e6;
    }
    if (!batteries->len) return;
    double now=0,full=0,flow=0;
    unsigned state=3;
    for (guint i=0;i<batteries->len;i++) {
        const char *d=batteries->pdata[i];
        char status[64];
        if (!read_attr(d,"status",status,sizeof status)) return;
        double v=number(d,"voltage_now")/1e6;
        if (!strcmp(status,"Charging") || !strcmp(status,"Discharging")) {
            unsigned dir=status[0]=='C'?2:1;
            if (state<=2 && state!=dir) return;
            state=dir;
            double p=number(d,"power_now");
            if (isnan(p)) p=number(d,"current_now")*v;
            flow+=fabs(p)/1e6;
        } else if (!strcmp(status,"Not charging")) {
            if (state==3) state=4;
        } else if (strcmp(status,"Full")) return;
        double a=number(d,"energy_now"),b=number(d,"energy_full");
        if (isnan(b)) { a=number(d,"charge_now")*v; b=number(d,"charge_full")*v; }
        now+=a/1e6; full+=b/1e6;
    }
    if (flow>0 && state<=2) {
        m->flow=state==1?-flow:flow;
        if (state==1 && m->watts<0) { m->watts=flow; m->source|=4; }
    }
    m->battery=state;
    if (full>0 && now>=0 && now<=full) {
        m->remaining=now; m->capacity=full; m->percent=100*now/full;
    } else if (batteries->len==1) {
        double pct=number(batteries->pdata[0],"capacity");
        if (pct>=0 && pct<=100) m->percent=pct;
    }
}

// NVML v1 memory/utilization records; no driver dependency at startup.
typedef struct { unsigned gpu,memory; } Util;
typedef struct { uint64_t total,free,used; } Memory;
static void *gpu;
static int (*utilization)(void *,Util *);
static int (*vram)(void *,Memory *);
static void nvml(void) {
    void *lib=dlopen("libnvidia-ml.so.1",RTLD_LOCAL|RTLD_LAZY);
    if (!lib) return;
    int (*init)(void)=dlsym(lib,"nvmlInit_v2");
    int (*device)(unsigned,void **)=dlsym(lib,"nvmlDeviceGetHandleByIndex_v2");
    utilization=dlsym(lib,"nvmlDeviceGetUtilizationRates");
    vram=dlsym(lib,"nvmlDeviceGetMemoryInfo");
    if (init && device && !init() && device(0,&gpu)!=0) gpu=NULL;
}
static void graphics(Machine *m) {
    if (card) {
        double busy=number(card,"gpu_busy_percent");
        double used=number(card,"mem_info_vram_used"),total=number(card,"mem_info_vram_total");
        if (busy>=0 && busy<=100) m->gpu=busy;
        if (used>=0) m->render=used/1048576.;
        if (total>=0) m->tile=total/1048576.;
        m->source|=1;
    } else if (gpu) {
        Util u;
        Memory mem;
        if (utilization && !utilization(gpu,&u) && u.gpu<=100) m->gpu=u.gpu;
        if (vram && !vram(gpu,&mem)) { m->render=mem.used/1048576.; m->tile=mem.total/1048576.; }
        m->source|=2;
    }
}

static GArray *clients;
static void drm_stats(char *text,uint64_t pid) {
    char *id=strstr(text,"drm-client-id:");
    char *dev=strstr(text,"drm-pdev:");
    if (!dev) dev=strstr(text,"drm-driver:");
    if (!dev || !id) return;
    uint64_t client=strtoull(id+14,NULL,10);
    char device[128];
    if (sscanf(strchr(dev,':')+1,"%127s",device)!=1) return;
    for (char *p=text;(p=strstr(p,"drm-engine-"));p+=11) {
        char name[64],unit[16],key[100];
        uint64_t busy;
        if (sscanf(p+11,"%63[^:\n]: %" SCNu64 " %15s",name,&busy,unit)!=3 || strcmp(unit,"ns")) continue;
        snprintf(key,sizeof key,"drm-engine-capacity-%s:",name);
        uint64_t capacity=field(text,key);
        uint64_t engine=((uint64_t)g_str_hash(device)<<32)|g_str_hash(name);
        Client c={engine^(client*UINT64_C(11400714819323198485)),pid,busy,engine,capacity?capacity:1};
        g_array_append_val(clients,c);
    }
}
typedef struct { uint64_t start; GArray *fds; } Handles;
static void release(gpointer p) {
    Handles *h=p;
    g_array_free(h->fds,TRUE);
    g_free(h);
}
static GHashTable *handles;
static unsigned phase;
static void drm_process(GHashTable *next,const Proc *p) {
    gpointer key=GUINT_TO_POINTER((unsigned)p->pid);
    Handles *h=g_hash_table_lookup(handles,key);
    if (h && h->start==p->start && p->pid%5!=phase) g_hash_table_steal(handles,key);
    else {
        h=g_new0(Handles,1);
        h->start=p->start;
        h->fds=g_array_new(FALSE,FALSE,sizeof(int));
        char path[64];
        snprintf(path,sizeof path,"/proc/%" PRIu64 "/fd",p->pid);
        DIR *dir=opendir(path);
        if (dir) {
            struct dirent *entry;
            while ((entry=readdir(dir))) {
                char link[64];
                ssize_t n=readlinkat(dirfd(dir),entry->d_name,link,sizeof link);
                if (n<9 || memcmp(link,"/dev/dri/",9)) continue;
                int fd=atoi(entry->d_name);
                g_array_append_val(h->fds,fd);
            }
            closedir(dir);
        }
    }
    g_hash_table_insert(next,key,h);
    for (guint i=0;i<h->fds->len;i++) {
        char file[64],buf[16384];
        snprintf(file,sizeof file,"%" PRIu64 "/fdinfo/%d",p->pid,g_array_index(h->fds,int,i));
        if (read_attr("/proc",file,buf,sizeof buf)) drm_stats(buf,p->pid);
    }
}
uint64_t wm_clients(Client *out,size_t cap) {
    if (clients->len && clients->len<=cap) memcpy(out,clients->data,sizeof(Client)*clients->len);
    return clients->len;
}

static int process(char *buf,uint64_t hz,uint64_t page,Proc *p) {
    // comm can itself contain spaces, ')' and newlines.
    char *s=strrchr(buf,')');
    if (!s || strlen(s)<5) return 0;
    s+=4;
    uint64_t ticks=0;
    for (int i=4;i<=24;i++) {
        char *end;
        uint64_t n=strtoull(s,&end,10);
        if (s==end) return 0;
        s=end;
        if (i==14 || i==15) ticks+=n;
        if (i==22) p->start=n;
        if (i==24) p->bytes=n*page;
    }
    p->cpu=(ticks/hz)*1000000000+(ticks%hz)*1000000000/hz;
    return 1;
}
uint64_t wm_read(Machine *m,size_t len,Proc *out,size_t cap) {
    if (!len) return 0;
    if (!batteries) {
        discover("/sys/class");
        if (!card) nvml();
        clients=g_array_new(FALSE,FALSE,sizeof(Client));
        if (!access("/dev/dri",F_OK)) handles=g_hash_table_new_full(NULL,NULL,NULL,release);
    }
    *m=fresh();
    system_stats(m);
    graphics(m);
    power(m);
    g_array_set_size(clients,0);
    DIR *dir=opendir("/proc");
    if (!dir) return 0;
    GHashTable *next=handles?g_hash_table_new_full(NULL,NULL,NULL,release):NULL;
    uint64_t hz=sysconf(_SC_CLK_TCK),page=sysconf(_SC_PAGESIZE);
    struct dirent *entry;
    size_t n=0;
    while ((entry=readdir(dir))) {
        if (!g_ascii_isdigit(entry->d_name[0])) continue;
        char path[64],buf[4096];
        Proc p={.pid=strtoull(entry->d_name,NULL,10),.stamp=m->time};
        snprintf(path,sizeof path,"%" PRIu64 "/stat",p.pid);
        if (!read_attr("/proc",path,buf,sizeof buf) || !process(buf,hz,page,&p)) { m->missing++; continue; }
        snprintf(path,sizeof path,"%" PRIu64 "/io",p.pid);
        if (read_attr("/proc",path,buf,sizeof buf)) process_io(buf,&p);
        if (handles) drm_process(next,&p);
        if (n<cap) out[n]=p;
        n++;
    }
    closedir(dir);
    if (handles) { g_hash_table_destroy(handles); handles=next; phase=(phase+1)%5; }
    return n;
}
