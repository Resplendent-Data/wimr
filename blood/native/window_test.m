// Exercise the AppKit presentation path. Saving the source bitmap (as the
// screenshot command does) would miss a stale image in the view.
#import "window.h"
#include <assert.h>

static void checkFrame(uint32_t color) {
    wm_begin();
    wm_box(0,0,input.w,input.h,0,0,0);
    wm_box(0,0,input.w,input.h/2,0,color,color);
    wm_end();

    NSView *view=window.contentView;
    NSBitmapImageRep *pixels=[view bitmapImageRepForCachingDisplayInRect:view.bounds];
    [view cacheDisplayInRect:view.bounds toBitmapImageRep:pixels];
    NSColor *top=[[pixels colorAtX:pixels.pixelsWide/2 y:pixels.pixelsHigh/4]
                  colorUsingColorSpace:NSColorSpace.sRGBColorSpace];
    assert(top);
    // Compare the dominant channel so the test tolerates display profiles.
    if (color==0xff0000) assert(top.redComponent>MAX(top.greenComponent,top.blueComponent));
    if (color==0x00ff00) assert(top.greenComponent>MAX(top.redComponent,top.blueComponent));
    if (color==0x0000ff) assert(top.blueComponent>MAX(top.redComponent,top.greenComponent));
}

int main(void) {
    @autoreleasepool {
        wm_open(1);
        window.contentMinSize=NSMakeSize(100,100);
        [window setContentSize:NSMakeSize(160,120)];
        Event event;
        wm_next(&event,1);
        checkFrame(0xff0000);
        checkFrame(0x00ff00);
        checkFrame(0x0000ff);
    }
    return 0;
}
