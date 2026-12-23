// Exercise the same parsers as the GTK host, without requiring a GPU or battery.
#include "linux.c"
#include <assert.h>

static void attribute(const char *root,const char *dir,const char *name,const char *value) {
    char *path=g_build_filename(root,dir,NULL);
    assert(!g_mkdir_with_parents(path,0700));
    char *file=g_build_filename(path,name,NULL);
    assert(g_file_set_contents(file,value,-1,NULL));
    g_free(path);
    g_free(file);
}

int main(int argc,char **argv) {
    assert(argc==2);
    const char *root=argv[1];
    const char *bat="power_supply/BAT0";
    attribute(root,bat,"type","Battery\n");
    attribute(root,bat,"status","Discharging\n");
    attribute(root,bat,"charge_now","3000000");
    attribute(root,bat,"charge_full","4000000");
    attribute(root,bat,"current_now","-1500000");
    attribute(root,bat,"voltage_now","12000000");
    attribute(root,"power_supply/mouse","type","Battery");
    attribute(root,"power_supply/mouse","scope","Device");
    attribute(root,"hwmon/cpu","power1_label","CPU Package");
    attribute(root,"hwmon/cpu","power1_input","10000000");
    attribute(root,"drm/card0/device","gpu_busy_percent","42\n");
    attribute(root,"drm/card0/device","mem_info_vram_used","1048576");
    discover(root);
    Machine m=fresh();
    graphics(&m);
    power(&m);
    assert(m.gpu==42 && m.render==1 && m.tile<0);
    assert(m.watts==18 && m.flow==-18 && m.battery==1 && m.percent==75);
    assert(m.remaining==36 && m.capacity==48 && m.source==5);
    attribute(root,bat,"status","Charging");
    attribute(root,bat,"power_now","9000000");
    m=fresh();
    power(&m);
    assert(m.watts<0 && m.flow==9 && m.battery==2);
    attribute(root,"hwmon/board","power2_label","PSYS");
    attribute(root,"hwmon/board","power2_average","26500000");
    g_ptr_array_free(batteries,TRUE);
    g_clear_pointer(&card,g_free);
    discover(root);
    power(&m);
    assert(m.watts==26.5);
    clients=g_array_new(FALSE,FALSE,sizeof(Client));
    drm_stats("drm-client-id: 8\ndrm-pdev: 0000:07:00.0\ndrm-engine-render: 762 ns\n"
              "drm-engine-capacity-render: 2\ndrm-engine-copy: 123 ns\n",74);
    assert(clients->len==2);
    Client c=g_array_index(clients,Client,0);
    assert(c.pid==74 && c.busy==762 && c.capacity==2);
    Proc p={0};
    assert(process("1 (test) name) S 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24",100,4096,&p));
    assert(p.bytes==24*4096 && p.cpu==290000000 && p.start==22);
    return 0;
}
