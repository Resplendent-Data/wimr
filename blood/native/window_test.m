// Inspect what AppKit actually hands to the compositor. Saving the source
// bitmap would miss a stale image in the view.
#import "window.h"
#include <assert.h>

static void checkFrame(uint32_t color) {
    wm_begin();
    wm_box(0,0,input.w,input.h,0,0,0);
    wm_box(0,0,input.w,input.h/2,0,color,color);
    wm_end();

    NSView *view=window.contentView;
    [view displayIfNeeded];
    IOSurface *pixels=view.layer.contents;
    assert([pixels isKindOfClass:IOSurface.class]);
    assert(pixels.width==ceil(view.bounds.size.width*window.backingScaleFactor));
    assert(pixels.height==ceil(view.bounds.size.height*window.backingScaleFactor));
    kern_return_t result=[pixels lockWithOptions:kIOSurfaceLockReadOnly seed:NULL];
    assert(result==KERN_SUCCESS);
    size_t x=pixels.width/2, y=pixels.height/4, stride=pixels.bytesPerRow/4;
    const uint32_t *data=pixels.baseAddress;
    assert(data[y*stride+x]==(0xff000000|color));
    assert(data[3*y*stride+x]==0xff000000);
    [pixels unlockWithOptions:kIOSurfaceLockReadOnly seed:NULL];
}

static void checkPanel(uint32_t top,uint32_t bottom) {
    wm_begin();
    wm_box(0,0,input.w,input.h,0,top,bottom);
    wm_end();
    [window.contentView displayIfNeeded];
    IOSurface *pixels=window.contentView.layer.contents;
    kern_return_t result=[pixels lockWithOptions:kIOSurfaceLockReadOnly seed:NULL];
    assert(result==KERN_SUCCESS);
    const uint32_t *data=pixels.baseAddress;
    size_t x=pixels.width/2, y=pixels.height/4, stride=pixels.bytesPerRow/4;
    uint32_t a=data[y*stride+x], b=data[3*y*stride+x];
    assert((a & top)>(b & top));
    assert((a & bottom)<(b & bottom));
    [pixels unlockWithOptions:kIOSurfaceLockReadOnly seed:NULL];
}

static void checkStatus(void) {
    installStatus((MonitorView *)window.contentView);
    NSStatusBarButton *button=statusItem.button;
    assert(button.target==window.contentView && button.action==@selector(showMonitor:));
    const uint8_t dash[]="—", ram[]="12.3 GB", busy[]="100.0%", power[]="15.2 W";
    wm_status(dash,3,dash,3,ram,7,dash,3,dash,3,dash,3);
    NSImage *first=button.image;
    assert(first.template && [button.toolTip containsString:@"CPU —"]);
    wm_status(busy,6,dash,3,ram,7,power,6,dash,3,dash,3);
    assert([button.accessibilityValue isEqual:@"WIMR · CPU 100.0% · GPU — · RAM 12.3 GB · Power 15.2 W"]);
    assert(button.image!=first && NSEqualSizes(first.size,button.image.size));
    showDisk=YES;
    const uint8_t rate[]="1023.9 MB/s";
    wm_status(busy,6,dash,3,ram,7,power,6,rate,sizeof(rate)-1,dash,3);
    assert([button.accessibilityValue hasSuffix:@"Read 1023.9 MB/s · Write —"]);
    assert(button.image.size.width>first.size.width);
    assert(button.image.TIFFRepresentation.length>0);
    assert(!frame && !window.contentView.layer.contents);
    [NSStatusBar.systemStatusBar removeStatusItem:statusItem];
}

int main(void) {
    @autoreleasepool {
        wm_open(1);
        assert(!statusItem);
        window.contentMinSize=NSMakeSize(100,100);
        [window setContentSize:NSMakeSize(160,120)];
        Event event;
        wm_next(&event,1);
        // Use the live rendering path without bringing a test window forward.
        previewing=NO;
        checkFrame(0xff0000);
        IOSurface *first=window.contentView.layer.contents;
        checkFrame(0x00ff00);
        assert(window.contentView.layer.contents!=first);
        checkPanel(0xff0000,0x0000ff);
        checkPanel(0xff0000,0x0000ff);
        checkPanel(0x0000ff,0xff0000);
        previewing=YES;
        [window setContentSize:NSMakeSize(197,151)];
        wm_next(&event,1);
        previewing=NO;
        checkFrame(0x0000ff);
        NSNotification *hidden=[NSNotification notificationWithName:NSWindowDidChangeOcclusionStateNotification
                                                            object:window];
        [(MonitorView *)window.contentView windowDidChangeOcclusionState:hidden];
        assert(!frame && !window.contentView.layer.contents);
        // An expired timer must not return the last visible event while
        // the occlusion change is waiting to be dispatched.
        deadline=1;
        uint64_t kind=wm_next(&event,1);
        assert(kind==1 && !event.visible);
        wm_begin();
        assert(!canvas && !drawing);
        checkStatus();
    }
    return 0;
}
