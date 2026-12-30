// GTK dispatches native input. Cairo paints Blood's display list into a
// reusable surface, so expose events don't need another model update.
#include <gtk/gtk.h>
#include "host.h"

static GtkWidget *window, *view;
static cairo_surface_t *surface;
static cairo_t *canvas;
static PangoLayout *layout;
static Event input;
static char search[1024];
static unsigned pending, scale;
static gboolean closed, previewing, due;

static gboolean tick(gpointer unused) {
    due=TRUE;
    return G_SOURCE_CONTINUE;
}
static gboolean paint(GtkWidget *widget, cairo_t *cr, gpointer unused) {
    if (surface) {
        cairo_set_source_surface(cr,surface,0,0);
        cairo_paint(cr);
    }
    return TRUE;
}
static void resized(GtkWidget *widget, GtkAllocation *r, gpointer unused) {
    if (input.w != r->width || input.h != r->height) {
        input.w=r->width;
        input.h=r->height;
        pending=2;
    }
}
static void destroy(GtkWidget *widget, gpointer unused) { closed=TRUE; }
static gboolean changed(GtkWidget *widget, GdkEvent *ev, gpointer unused) {
    pending=2;
    return FALSE;
}
static gboolean pointer(GtkWidget *widget,GdkEvent *ev,gpointer unused) {
    gdk_event_get_coords(ev,&input.x,&input.y);
    if (ev->type==GDK_SCROLL) {
        GdkEventScroll *s=&ev->scroll;
        input.scroll=s->direction==GDK_SCROLL_SMOOTH?s->delta_y*40:
            s->direction==GDK_SCROLL_UP?-40:40;
        pending=5;
    } else if (ev->type==GDK_MOTION_NOTIFY) {
        if (ev->motion.state&GDK_BUTTON1_MASK) pending=4;
    } else if (ev->type==GDK_BUTTON_PRESS && ev->button.button==1) pending=3;
    return TRUE;
}
static gboolean keyboard(GtkWidget *widget,GdkEventKey *ev,gpointer unused) {
    gboolean ctrl=ev->state&GDK_CONTROL_MASK;
    search[0]=0;
    input.key=8;
    if (ctrl && ev->keyval==GDK_KEY_f) input.key=5;
    else if (ctrl && ev->keyval==GDK_KEY_v) {
        char *s=gtk_clipboard_wait_for_text(gtk_clipboard_get(GDK_SELECTION_CLIPBOARD));
        if (s) { g_strlcpy(search,s,sizeof search); g_free(s); }
    } else if (ctrl && (ev->keyval==GDK_KEY_w || ev->keyval==GDK_KEY_q)) closed=TRUE;
    else switch (ev->keyval) {
        case GDK_KEY_space: input.key=1; strcpy(search," "); break;
        case GDK_KEY_Escape: input.key=2; break;
        case GDK_KEY_Left: input.key=3; break;
        case GDK_KEY_Right: input.key=4; break;
        case GDK_KEY_BackSpace: input.key=ctrl?7:6; break;
        case GDK_KEY_Return: input.key=9; break;
        default: {
            gunichar c=gdk_keyval_to_unicode(ev->keyval);
            if (ctrl || !g_unichar_isprint(c)) return FALSE;
            search[g_unichar_to_utf8(c,search)]=0;
        }
    }
    pending=6;
    return TRUE;
}

uint64_t wm_open(uint64_t preview) {
    previewing=preview!=0;
    input.w=1080; input.h=760;
    if (previewing) return 1;
    if (!gtk_init_check(NULL,NULL)) return 0;
    window=gtk_window_new(GTK_WINDOW_TOPLEVEL);
    gtk_window_set_title(GTK_WINDOW(window),"WIMR");
    gtk_window_set_icon_name(GTK_WINDOW(window),"app.wimr.monitor");
    gtk_window_set_default_size(GTK_WINDOW(window),1080,760);
    view=gtk_drawing_area_new();
    gtk_widget_set_size_request(view,800,530);
    gtk_container_add(GTK_CONTAINER(window),view);
    gtk_widget_add_events(view,GDK_SCROLL_MASK|GDK_SMOOTH_SCROLL_MASK|GDK_BUTTON_PRESS_MASK|
        GDK_BUTTON_RELEASE_MASK|GDK_BUTTON1_MOTION_MASK);
    g_signal_connect(window,"destroy",G_CALLBACK(destroy),NULL);
    g_signal_connect(window,"key-press-event",G_CALLBACK(keyboard),NULL);
    g_signal_connect(window,"window-state-event",G_CALLBACK(changed),NULL);
    g_signal_connect(view,"size-allocate",G_CALLBACK(resized),NULL);
    g_signal_connect(view,"draw",G_CALLBACK(paint),NULL);
    g_signal_connect(view,"scroll-event",G_CALLBACK(pointer),NULL);
    g_signal_connect(view,"button-press-event",G_CALLBACK(pointer),NULL);
    g_signal_connect(view,"motion-notify-event",G_CALLBACK(pointer),NULL);
    gtk_widget_show_all(window);
    g_timeout_add(1000,tick,NULL);
    due=TRUE;
    return 1;
}
uint64_t wm_next(Event *out,size_t len) {
    if (!len) return 0;
    if (previewing) { *out=input; return 1; }
    while (!pending && !closed && !due) gtk_main_iteration_do(TRUE);
    if (closed) return 0;
    guint kind=pending;
    if (due) { due=FALSE; kind=1; }
    else pending=0;
    input.focused=gtk_window_is_active(GTK_WINDOW(window));
    input.visible=gtk_widget_get_mapped(view) &&
        !(gdk_window_get_state(gtk_widget_get_window(window)) & GDK_WINDOW_STATE_ICONIFIED);
    GtkSettings *settings=gtk_settings_get_default();
    gboolean dark=FALSE;
    char *theme=NULL;
    g_object_get(settings,"gtk-application-prefer-dark-theme",&dark,"gtk-theme-name",&theme,NULL);
    input.dark=dark || (theme && (strstr(theme,"dark") || strstr(theme,"Dark")));
    g_free(theme);
    *out=input;
    return kind;
}

// The menu bar readout is macOS-only.
void wm_status(const uint8_t *cpu,size_t c,const uint8_t *gpu,size_t g,
               const uint8_t *ram,size_t r,const uint8_t *power,size_t p,
               const uint8_t *reads,size_t a,const uint8_t *writes,size_t b) {}

static void color(uint32_t c) {
    cairo_set_source_rgb(canvas,(c>>16&255)/255.,(c>>8&255)/255.,(c&255)/255.);
}
void wm_begin(void) {
    scale=previewing?2:gtk_widget_get_scale_factor(view);
    int w=input.w*scale,h=input.h*scale;
    if (surface && cairo_image_surface_get_width(surface)==w && cairo_image_surface_get_height(surface)==h) return;
    if (surface) {
        g_object_unref(layout);
        cairo_destroy(canvas);
        cairo_surface_destroy(surface);
    }
    surface=cairo_image_surface_create(CAIRO_FORMAT_RGB24,w,h);
    cairo_surface_set_device_scale(surface,scale,scale);
    canvas=cairo_create(surface);
    cairo_set_line_cap(canvas,CAIRO_LINE_CAP_ROUND);
    layout=pango_cairo_create_layout(canvas);
    pango_layout_set_single_paragraph_mode(layout,TRUE);
}
void wm_end(void) { if (!previewing) gtk_widget_queue_draw(view); }
uint64_t wm_save(const uint8_t *s,size_t n) {
    char *file=g_strndup((const char *)s,n);
    int ok=cairo_surface_write_to_png(surface,file)==CAIRO_STATUS_SUCCESS;
    g_free(file);
    return ok;
}
void wm_box(double x,double y,double w,double h,double r,uint32_t a,uint32_t b) {
    r=MIN(r,MIN(w,h)*.5);
    if (r<=0) cairo_rectangle(canvas,x,y,w,h);
    else {
        cairo_new_sub_path(canvas);
        cairo_arc(canvas,x+w-r,y+r,r,-G_PI_2,0);
        cairo_arc(canvas,x+w-r,y+h-r,r,0,G_PI_2);
        cairo_arc(canvas,x+r,y+h-r,r,G_PI_2,G_PI);
        cairo_arc(canvas,x+r,y+r,r,G_PI,G_PI*1.5);
        cairo_close_path(canvas);
    }
    if (a==b) color(a);
    else {
        cairo_pattern_t *p=cairo_pattern_create_linear(0,y,0,y+h);
        cairo_pattern_add_color_stop_rgb(p,0,(a>>16&255)/255.,(a>>8&255)/255.,(a&255)/255.);
        cairo_pattern_add_color_stop_rgb(p,1,(b>>16&255)/255.,(b>>8&255)/255.,(b&255)/255.);
        cairo_set_source(canvas,p);
        cairo_pattern_destroy(p);
    }
    cairo_fill(canvas);
}
void wm_text(double x,double y,double w,double size,uint64_t flags,uint32_t rgb,const uint8_t *s,size_t n) {
    PangoFontDescription *font=pango_font_description_new();
    pango_font_description_set_family(font,"Sans");
    pango_font_description_set_absolute_size(font,size*PANGO_SCALE*.94);
    pango_font_description_set_weight(font,flags&8?PANGO_WEIGHT_BOLD:flags&4?PANGO_WEIGHT_SEMIBOLD:PANGO_WEIGHT_NORMAL);
    pango_layout_set_font_description(layout,font);
    pango_font_description_free(font);
    pango_layout_set_width(layout,w*PANGO_SCALE);
    pango_layout_set_ellipsize(layout,flags&16?PANGO_ELLIPSIZE_MIDDLE:PANGO_ELLIPSIZE_END);
    pango_layout_set_alignment(layout,flags&1?PANGO_ALIGN_RIGHT:flags&2?PANGO_ALIGN_CENTER:PANGO_ALIGN_LEFT);
    pango_layout_set_text(layout,(const char *)s,n);
    int height;
    pango_layout_get_pixel_size(layout,NULL,&height);
    cairo_move_to(canvas,x,y-height*.5);
    color(rgb);
    pango_cairo_show_layout(canvas,layout);
}
void wm_line(double x,double y,double xx,double yy,double width,uint32_t rgb) {
    color(rgb);
    cairo_set_line_width(canvas,width);
    cairo_move_to(canvas,x,y);
    cairo_line_to(canvas,xx,yy);
    cairo_stroke(canvas);
}
void wm_icon(double x,double y,const uint8_t *s,size_t n) {}
