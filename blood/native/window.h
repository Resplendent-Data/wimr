// A pull-based AppKit host. The Blood loop owns the view state and hit testing.
#import <AppKit/AppKit.h>
#import <IOSurface/IOSurface.h>
#import <QuartzCore/QuartzCore.h>
#include "host.h"

static NSWindow *window;
static NSStatusItem *statusItem;
static BOOL showDisk;
static CGContextRef canvas;
static IOSurface *drawing;
static id frame; // Completed IOSurface, or a CGImage for PNG export / fallback.
static NSCache *icons, *fonts, *panels;
static uint64_t pending, deadline;
static Event input;
static BOOL closed, previewing;
static char search[1024];

@interface MonitorView : NSView<NSWindowDelegate>
@end
@implementation MonitorView
- (BOOL)isFlipped { return YES; }
- (BOOL)acceptsFirstResponder { return YES; }
- (BOOL)isOpaque { return YES; }
- (BOOL)wantsUpdateLayer { return YES; }
- (void)updateLayer { self.layer.contents=frame; }
- (void)viewDidChangeEffectiveAppearance { [icons removeAllObjects]; pending=2; }
- (void)windowDidResize:(NSNotification *)n { [panels removeAllObjects]; pending=2; }
- (void)windowDidChangeBackingProperties:(NSNotification *)n { pending=2; }
- (void)windowDidBecomeKey:(NSNotification *)n { pending=2; }
- (void)windowDidChangeOcclusionState:(NSNotification *)n {
    if (!(window.occlusionState & NSWindowOcclusionStateVisible)) {
        frame=nil;
        self.layer.contents=nil;
        [panels removeAllObjects];
        [icons removeAllObjects];
    }
    pending=2;
}
- (void)windowWillClose:(NSNotification *)n { closed=YES; }
- (void)showMonitor:(id)sender {
    if (NSApp.hidden) [NSApp unhide:nil];
    if (window.miniaturized) [window deminiaturize:nil];
    [NSApp activate];
    [window makeKeyAndOrderFront:nil];
}
- (void)toggleDisk:(NSMenuItem *)sender {
    showDisk=!showDisk;
    sender.state=showDisk?NSControlStateValueOn:NSControlStateValueOff;
    [NSUserDefaults.standardUserDefaults setBool:showDisk forKey:@"ShowDiskIO"];
}
- (void)pointer:(NSEvent *)e kind:(uint64_t)kind {
    NSPoint p=[self convertPoint:e.locationInWindow fromView:nil];
    input.x=p.x; input.y=p.y; pending=kind;
}
- (void)mouseDown:(NSEvent *)e {
    [self pointer:e kind:3];
    if (input.y<54 && input.x>145 && input.x<self.bounds.size.width-308) {
        pending=0;
        if (e.clickCount==2) [window zoom:nil]; else [window performWindowDragWithEvent:e];
    }
}
- (void)mouseDragged:(NSEvent *)e { [self pointer:e kind:4]; }
- (void)scrollWheel:(NSEvent *)e {
    [self pointer:e kind:5];
    input.scroll=-e.scrollingDeltaY*(e.hasPreciseScrollingDeltas?1:30);
}
- (BOOL)performKeyEquivalent:(NSEvent *)e {
    if (e.modifierFlags & NSEventModifierFlagCommand) {
        NSString *letter=e.charactersIgnoringModifiers.lowercaseString;
        if ([letter isEqual:@"f"] || [letter isEqual:@"v"] || e.keyCode==51) {
            [self keyDown:e];
            return YES;
        }
    }
    return [super performKeyEquivalent:e];
}
- (void)keyDown:(NSEvent *)e {
    BOOL cmd=(e.modifierFlags & NSEventModifierFlagCommand)!=0;
    NSString *value=e.characters ?: @"";
    NSString *letter=e.charactersIgnoringModifiers.lowercaseString;
    if (cmd && [letter isEqual:@"q"]) { closed=YES; return; }
    if (cmd && [letter isEqual:@"w"]) { [window close]; return; }
    input.key=8;
    if (cmd && [letter isEqual:@"f"]) input.key=5;
    else if (cmd && [letter isEqual:@"v"]) value=[NSPasteboard.generalPasteboard stringForType:NSPasteboardTypeString] ?: @"";
    else switch(e.keyCode) {
        case 49: input.key=1; break;
        case 53: input.key=2; break;
        case 123: input.key=3; break;
        case 124: input.key=4; break;
        case 51: input.key=cmd?7:6; break;
        case 36: input.key=9; break;
        default: if (cmd) return;
    }
    strlcpy(search,(input.key==1 || input.key==8)?value.UTF8String:"",sizeof(search));
    pending=6;
}
@end

static void installStatus(MonitorView *view) {
    statusItem=[NSStatusBar.systemStatusBar statusItemWithLength:NSVariableStatusItemLength];
    statusItem.button.target=view;
    statusItem.button.action=@selector(showMonitor:);
    statusItem.button.accessibilityLabel=@"Show WIMR";
}

uint64_t wm_open(uint64_t preview) {
    @autoreleasepool {
        previewing=preview!=0;
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:previewing?NSApplicationActivationPolicyProhibited:NSApplicationActivationPolicyRegular];
        icons=[NSCache new]; icons.countLimit=160;
        fonts=[NSCache new]; fonts.countLimit=64;
        panels=[NSCache new]; panels.totalCostLimit=3*1024*1024;
        NSRect r=NSMakeRect(0,0,1080,760);
        window=[[NSWindow alloc] initWithContentRect:r styleMask:NSWindowStyleMaskTitled |
                NSWindowStyleMaskResizable | NSWindowStyleMaskClosable | NSWindowStyleMaskMiniaturizable |
                NSWindowStyleMaskFullSizeContentView backing:NSBackingStoreBuffered defer:NO];
        window.title=@"WIMR";
        window.titleVisibility=NSWindowTitleHidden;
        window.titlebarAppearsTransparent=YES;
        window.titlebarSeparatorStyle=NSTitlebarSeparatorStyleNone;
        window.releasedWhenClosed=NO;
        window.contentMinSize=NSMakeSize(800,530);
        MonitorView *view=[[MonitorView alloc] initWithFrame:r];
        view.wantsLayer=YES;
        window.contentView=view;
        window.delegate=view;
        [window makeFirstResponder:view];
        [window center];
        if (!previewing) {
            NSMenu *menu=[NSMenu new];
            NSMenuItem *app=[menu addItemWithTitle:@"WIMR" action:nil keyEquivalent:@""];
            app.submenu=[NSMenu new];
            showDisk=[NSUserDefaults.standardUserDefaults boolForKey:@"ShowDiskIO"];
            NSMenuItem *disk=[app.submenu addItemWithTitle:@"Show Disk I/O in Menu Bar" action:@selector(toggleDisk:) keyEquivalent:@""];
            disk.target=view;
            disk.state=showDisk?NSControlStateValueOn:NSControlStateValueOff;
            [app.submenu addItem:NSMenuItem.separatorItem];
            [app.submenu addItemWithTitle:@"Hide WIMR" action:@selector(hide:) keyEquivalent:@"h"];
            [app.submenu addItemWithTitle:@"Minimize" action:@selector(performMiniaturize:) keyEquivalent:@"m"];
            [app.submenu addItemWithTitle:@"Quit WIMR" action:@selector(terminate:) keyEquivalent:@"q"];
            NSApp.mainMenu=menu;
            [NSApp finishLaunching];
            installStatus(view);
            [window makeKeyAndOrderFront:nil];
            if (!NSBundle.mainBundle.bundleIdentifier) [NSApp activate];
        }
        pending=1;
        return 1;
    }
}

uint64_t wm_next(Event *out, size_t len) {
    if (!len) return 0;
    while (!closed) {
        @autoreleasepool {
            uint64_t now=nanos(CLOCK_MONOTONIC);
            uint64_t kind=pending;
            if (!deadline || now>=deadline) {
                deadline=now+1000000000;
                // Preserve a concurrent input event, but sample the current
                // visibility before returning the tick. A stale visible flag
                // would recreate a surface just released by the window.
                kind=1;
                if (pending==1) pending=0;
            } else pending=0;
            if (kind) {
                input.w=window.contentView.bounds.size.width;
                input.h=window.contentView.bounds.size.height;
                input.focused=window.keyWindow;
                input.visible=previewing || (window.occlusionState & NSWindowOcclusionStateVisible)!=0;
                input.dark=[[window.effectiveAppearance bestMatchFromAppearancesWithNames:
                    @[NSAppearanceNameAqua,NSAppearanceNameDarkAqua]] isEqual:NSAppearanceNameDarkAqua];
                *out=input;
                if (kind==2 && !input.visible) continue;
                return kind;
            }
            NSDate *until=[NSDate dateWithTimeIntervalSinceNow:(deadline-now)/1e9];
            NSEvent *e=[NSApp nextEventMatchingMask:NSEventMaskAny untilDate:until inMode:NSDefaultRunLoopMode dequeue:YES];
            if (e) [NSApp sendEvent:e];
            [NSApp updateWindows];
        }
    }
    return 0;
}

static NSColor *color(uint32_t rgb) {
    return [NSColor colorWithSRGBRed:(rgb>>16&255)/255. green:(rgb>>8&255)/255. blue:(rgb&255)/255. alpha:1];
}
static NSString *decode(const uint8_t *s,size_t len) {
    return [[NSString alloc] initWithBytes:s length:len encoding:NSUTF8StringEncoding] ?: @"";
}

// Fixed columns keep the other menu bar items still as the readouts change.
static NSImage *statusImage(NSArray<NSString *> *values) {
    NSImage *image=[NSImage imageWithSize:NSMakeSize(values.count==6?250:154,20) flipped:NO drawingHandler:^BOOL(NSRect bounds) {
        NSArray *labels=@[@"CPU",@"GPU",@"RAM",@"PWR",@"RD",@"WR"];
        NSDictionary *label=@{NSFontAttributeName:[NSFont systemFontOfSize:9 weight:NSFontWeightSemibold],
                              NSForegroundColorAttributeName:[NSColor.blackColor colorWithAlphaComponent:0.8]};
        NSDictionary *value=@{NSFontAttributeName:[NSFont monospacedDigitSystemFontOfSize:10.5 weight:NSFontWeightMedium]};
        for (NSUInteger i=0;i<values.count;i++) {
            CGFloat y=i%2?0:10, right=i<2?66:i<4?154:bounds.size.width;
            [labels[i] drawAtPoint:NSMakePoint(i<2?0:i<4?76:164,y) withAttributes:label];
            CGFloat width=[values[i] sizeWithAttributes:value].width;
            [values[i] drawAtPoint:NSMakePoint(right-width,y-1) withAttributes:value];
        }
        return YES;
    }];
    image.template=YES;
    return image;
}

void wm_status(const uint8_t *cpu,size_t c,const uint8_t *gpu,size_t g,
               const uint8_t *ram,size_t r,const uint8_t *power,size_t p,
               const uint8_t *reads,size_t a,const uint8_t *writes,size_t b) {
    if (!statusItem) return;
    @autoreleasepool {
        NSStatusBarButton *button=statusItem.button;
        NSArray *values=@[decode(cpu,c),decode(gpu,g),decode(ram,r),decode(power,p)];
        NSString *summary=[NSString stringWithFormat:@"WIMR · CPU %@ · GPU %@ · RAM %@ · Power %@",
                           values[0],values[1],values[2],values[3]];
        if (showDisk) {
            values=[values arrayByAddingObjectsFromArray:@[decode(reads,a),decode(writes,b)]];
            summary=[summary stringByAppendingFormat:@" · Read %@ · Write %@",values[4],values[5]];
        }
        if ([summary isEqual:button.toolTip]) return;
        button.toolTip=summary;
        button.accessibilityValue=summary;
        button.image=statusImage(values);
    }
}

void wm_begin(void) {
    @autoreleasepool {
        if (!input.visible) return;
        CGFloat scale=previewing?2:window.backingScaleFactor;
        NSInteger w=ceil(input.w*scale), h=ceil(input.h*scale);
        if (w<=0 || h<=0) return;
        // Give Core Animation a fresh surface per frame. The compositor can
        // retain the previous one until it has finished reading its pixels.
        if (!previewing) {
            drawing=[[IOSurface alloc] initWithProperties:@{
                IOSurfacePropertyKeyWidth:@(w), IOSurfacePropertyKeyHeight:@(h),
                IOSurfacePropertyKeyBytesPerElement:@4,
                IOSurfacePropertyKeyPixelFormat:@((uint32_t)'BGRA')
            }];
            if ([drawing lockWithOptions:0 seed:NULL]!=KERN_SUCCESS) drawing=nil;
        }
        // With no surface, Core Graphics allocates the bitmap itself.
        CGColorSpaceRef space=CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        canvas=CGBitmapContextCreate(drawing.baseAddress,w,h,8,drawing.bytesPerRow,
                space,kCGImageAlphaPremultipliedFirst|kCGBitmapByteOrder32Little);
        CGColorSpaceRelease(space);
        if (!canvas) {
            [drawing unlockWithOptions:0 seed:NULL];
            drawing=nil;
            return;
        }
        [NSGraphicsContext saveGraphicsState];
        CGContextTranslateCTM(canvas,0,h);
        CGContextScaleCTM(canvas,scale,-scale);
        NSGraphicsContext.currentContext=[NSGraphicsContext graphicsContextWithCGContext:canvas flipped:YES];
    }
}
void wm_end(void) {
    @autoreleasepool {
        if (!canvas) return;
        [NSGraphicsContext restoreGraphicsState];
        if (!drawing) frame=CFBridgingRelease(CGBitmapContextCreateImage(canvas));
        CGContextRelease(canvas);
        canvas=NULL;
        if (drawing) {
            if ([drawing unlockWithOptions:0 seed:NULL]==KERN_SUCCESS) frame=drawing;
            drawing=nil;
        }
        if (!previewing) {
            for (int i=0;i<3;i++) {
                NSButton *b=[window standardWindowButton:i];
                NSRect r=b.frame;
                r.origin.x=20+i*20;
                r.origin.y=b.superview.isFlipped?22:b.superview.bounds.size.height-22-r.size.height;
                b.frame=r;
            }
            [window.contentView setNeedsDisplay:YES];
        }
    }
}
// Rasterize only the repeated artwork at its display resolution. Readouts,
// charts and controls are painted separately on every frame.
static void paintCached(NSCache *cache,NSString *key,NSRect rect,void (^paint)(NSRect)) {
    CGFloat scale=CGContextGetCTM(canvas).a;
    size_t w=lround(rect.size.width*scale),h=lround(rect.size.height*scale);
    id tile=[cache objectForKey:key];
    if (!tile || CGImageGetWidth((__bridge CGImageRef)tile)!=w ||
                 CGImageGetHeight((__bridge CGImageRef)tile)!=h) {
        CGContextRef c=CGBitmapContextCreate(NULL,w,h,8,0,CGBitmapContextGetColorSpace(canvas),
                kCGImageAlphaPremultipliedFirst|kCGBitmapByteOrder32Little);
        if (!c) { paint(rect); return; }
        CGContextClearRect(c,CGRectMake(0,0,w,h));
        CGContextTranslateCTM(c,0,h);
        CGContextScaleCTM(c,scale,-scale);
        [NSGraphicsContext saveGraphicsState];
        NSGraphicsContext.currentContext=[NSGraphicsContext graphicsContextWithCGContext:c flipped:YES];
        paint((NSRect){NSZeroPoint,rect.size});
        [NSGraphicsContext restoreGraphicsState];
        tile=CFBridgingRelease(CGBitmapContextCreateImage(c));
        CGContextRelease(c);
        if (!tile) { paint(rect); return; }
        [cache setObject:tile forKey:key cost:w*h*4];
    }
    CGContextSaveGState(canvas);
    CGContextTranslateCTM(canvas,NSMinX(rect),NSMaxY(rect));
    CGContextScaleCTM(canvas,1,-1);
    CGContextDrawImage(canvas,(NSRect){NSZeroPoint,rect.size},(__bridge CGImageRef)tile);
    CGContextRestoreGState(canvas);
}
void wm_box(double x,double y,double w,double h,double r,uint32_t a,uint32_t b) {
    if (!canvas) return;
    @autoreleasepool {
        NSRect rect=NSMakeRect(x,y,w,h);
        if (a==b) {
            [color(a) setFill];
            [[NSBezierPath bezierPathWithRoundedRect:rect xRadius:r yRadius:r] fill];
            return;
        }
        void (^paint)(NSRect)=^(NSRect bounds) {
            NSBezierPath *p=[NSBezierPath bezierPathWithRoundedRect:bounds xRadius:r yRadius:r];
            [[[NSGradient alloc] initWithStartingColor:color(a) endingColor:color(b)] drawInBezierPath:p angle:90];
        };
        CGFloat scale=CGContextGetCTM(canvas).a;
        // Only large, pixel-aligned backgrounds amortize a cached copy.
        if (w*h>=16000 && !window.inLiveResize && round(x*scale)==x*scale && round(w*scale)==w*scale &&
            round(y*scale)==y*scale && round(h*scale)==h*scale) {
            NSString *key=[NSString stringWithFormat:@"%g,%g,%g,%x,%x",w,h,r,a,b];
            paintCached(panels,key,rect,paint);
        } else paint(rect);
    }
}
void wm_text(double x,double y,double w,double size,uint64_t flags,uint32_t rgb,const uint8_t *s,size_t n) {
    if (!canvas) return;
    @autoreleasepool {
        NSNumber *key=@(size*10+((flags&12)>>2)*1000);
        NSFont *font=[fonts objectForKey:key];
        if (!font) {
            CGFloat weight=flags&8?NSFontWeightBold:flags&4?NSFontWeightSemibold:NSFontWeightMedium;
            font=[NSFont monospacedDigitSystemFontOfSize:size weight:weight];
            [fonts setObject:font forKey:key];
        }
        NSMutableParagraphStyle *p=[NSMutableParagraphStyle new];
        p.lineBreakMode=flags&16?NSLineBreakByTruncatingMiddle:NSLineBreakByTruncatingTail;
        p.alignment=flags&1?NSTextAlignmentRight:flags&2?NSTextAlignmentCenter:NSTextAlignmentLeft;
        [decode(s,n) drawInRect:NSMakeRect(x,y-size*.63,w,size*1.5+3)
            withAttributes:@{NSFontAttributeName:font,NSForegroundColorAttributeName:color(rgb),NSParagraphStyleAttributeName:p}];
    }
}
void wm_line(double x,double y,double xx,double yy,double width,uint32_t rgb) {
    CGContextRef cg=canvas;
    if (!cg) return;
    CGContextSetRGBStrokeColor(cg,(rgb>>16&255)/255.,(rgb>>8&255)/255.,(rgb&255)/255.,1);
    CGContextSetLineWidth(cg,width);
    CGContextSetLineCap(cg,kCGLineCapRound);
    CGContextMoveToPoint(cg,x,y);
    CGContextAddLineToPoint(cg,xx,yy);
    CGContextStrokePath(cg);
}
void wm_icon(double x,double y,const uint8_t *s,size_t n) {
    if (!canvas) return;
    @autoreleasepool {
        NSString *path=decode(s,n);
        paintCached(icons,path,NSMakeRect(x,y,25,25),^(NSRect bounds) {
            NSImage *icon=[NSWorkspace.sharedWorkspace iconForFile:path];
            [icon drawInRect:bounds fromRect:NSZeroRect operation:NSCompositingOperationSourceOver
                fraction:1 respectFlipped:YES hints:nil];
        });
    }
}
uint64_t wm_save(const uint8_t *s,size_t n) {
    @autoreleasepool {
        if (!previewing || !frame) return 0;
        NSBitmapImageRep *image=[[NSBitmapImageRep alloc] initWithCGImage:(__bridge CGImageRef)frame];
        return [[image representationUsingType:NSBitmapImageFileTypePNG properties:@{}] writeToFile:decode(s,n) atomically:YES];
    }
}
