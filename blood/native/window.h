// A pull-based AppKit host. The Blood loop owns the view state and hit testing.
#import <AppKit/AppKit.h>
#include "host.h"

static NSWindow *window;
static NSBitmapImageRep *image;
static NSGraphicsContext *context;
static NSCache *icons, *fonts;
static uint64_t pending, deadline;
static Event input;
static CGFloat scale;
static BOOL closed, previewing;
static char search[1024];

@interface MonitorView : NSView<NSWindowDelegate>
@end
@implementation MonitorView
- (BOOL)isFlipped { return YES; }
- (BOOL)acceptsFirstResponder { return YES; }
- (BOOL)isOpaque { return YES; }
- (void)drawRect:(NSRect)rect {
    if (!context) return;
    // AppKit can cache the first draw of a reused NSBitmapImageRep. Take a
    // fresh snapshot of the backing context for each presentation.
    CGImageRef frame=CGBitmapContextCreateImage(context.CGContext);
    if (!frame) return;
    CGContextRef dst=NSGraphicsContext.currentContext.CGContext;
    CGContextSaveGState(dst);
    CGContextTranslateCTM(dst,0,NSHeight(self.bounds));
    CGContextScaleCTM(dst,1,-1);
    CGContextDrawImage(dst,self.bounds,frame);
    CGContextRestoreGState(dst);
    CGImageRelease(frame);
}
- (void)viewDidChangeEffectiveAppearance { pending=2; }
- (void)windowDidResize:(NSNotification *)n { pending=2; }
- (void)windowDidBecomeKey:(NSNotification *)n { pending=2; }
- (void)windowDidChangeOcclusionState:(NSNotification *)n { pending=2; }
- (void)windowWillClose:(NSNotification *)n { closed=YES; }
- (void)pointer:(NSEvent *)e kind:(uint64_t)kind {
    NSPoint p=[self convertPoint:e.locationInWindow fromView:nil];
    input.x=p.x; input.y=p.y; pending=kind;
}
- (void)mouseDown:(NSEvent *)e {
    [self pointer:e kind:3];
    if (input.y<58 && input.x>145 && input.x<self.bounds.size.width-308) {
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

uint64_t wm_open(uint64_t preview) {
    @autoreleasepool {
        previewing=preview!=0;
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:previewing?NSApplicationActivationPolicyProhibited:NSApplicationActivationPolicyRegular];
        icons=[NSCache new]; icons.countLimit=160;
        fonts=[NSCache new]; fonts.countLimit=64;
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
        window.contentView=view;
        window.delegate=view;
        [window makeFirstResponder:view];
        [window center];
        if (!previewing) {
            NSMenu *menu=[NSMenu new];
            NSMenuItem *app=[menu addItemWithTitle:@"WIMR" action:nil keyEquivalent:@""];
            app.submenu=[NSMenu new];
            [app.submenu addItemWithTitle:@"Hide WIMR" action:@selector(hide:) keyEquivalent:@"h"];
            [app.submenu addItemWithTitle:@"Minimize" action:@selector(performMiniaturize:) keyEquivalent:@"m"];
            [app.submenu addItemWithTitle:@"Quit WIMR" action:@selector(terminate:) keyEquivalent:@"q"];
            NSApp.mainMenu=menu;
            [NSApp finishLaunching];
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
            if (!deadline || now>=deadline) {
                BOOL initial=!deadline;
                deadline=now+1000000000;
                if (initial || !pending) pending=1;
                else { *out=input; return 1; }
            }
            if (pending) {
                input.w=window.contentView.bounds.size.width;
                input.h=window.contentView.bounds.size.height;
                input.focused=window.keyWindow;
                input.visible=previewing || (window.occlusionState & NSWindowOcclusionStateVisible)!=0;
                input.dark=[[window.effectiveAppearance bestMatchFromAppearancesWithNames:
                    @[NSAppearanceNameAqua,NSAppearanceNameDarkAqua]] isEqual:NSAppearanceNameDarkAqua];
                *out=input;
                uint64_t kind=pending;
                pending=0;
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
void wm_begin(void) {
    @autoreleasepool {
        scale=previewing?2:window.backingScaleFactor;
        NSInteger w=ceil(input.w*scale), h=ceil(input.h*scale);
        if (!image || image.pixelsWide!=w || image.pixelsHigh!=h) {
            image=[[NSBitmapImageRep alloc] initWithBitmapDataPlanes:NULL pixelsWide:w pixelsHigh:h
                bitsPerSample:8 samplesPerPixel:4 hasAlpha:YES isPlanar:NO colorSpaceName:NSDeviceRGBColorSpace
                bytesPerRow:0 bitsPerPixel:32];
            context=[NSGraphicsContext graphicsContextWithBitmapImageRep:image];
        }
        [NSGraphicsContext saveGraphicsState];
        CGContextRef cg=context.CGContext;
        CGContextSaveGState(cg);
        CGContextTranslateCTM(cg,0,h);
        CGContextScaleCTM(cg,scale,-scale);
        NSGraphicsContext.currentContext=[NSGraphicsContext graphicsContextWithCGContext:cg flipped:YES];
    }
}
void wm_end(void) {
    @autoreleasepool {
        CGContextRestoreGState(context.CGContext);
        [NSGraphicsContext restoreGraphicsState];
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
void wm_box(double x,double y,double w,double h,double r,uint32_t a,uint32_t b) {
    @autoreleasepool {
        NSBezierPath *p=[NSBezierPath bezierPathWithRoundedRect:NSMakeRect(x,y,w,h) xRadius:r yRadius:r];
        if (a==b) { [color(a) setFill]; [p fill]; }
        else [[[NSGradient alloc] initWithStartingColor:color(a) endingColor:color(b)] drawInBezierPath:p angle:90];
    }
}
void wm_text(double x,double y,double w,double size,uint64_t flags,uint32_t rgb,const uint8_t *s,size_t n) {
    @autoreleasepool {
        NSNumber *key=@(size*10+(flags>>2)*1000);
        NSFont *font=[fonts objectForKey:key];
        if (!font) {
            CGFloat weight=flags&8?NSFontWeightBold:flags&4?NSFontWeightSemibold:NSFontWeightMedium;
            font=[NSFont monospacedDigitSystemFontOfSize:size weight:weight];
            [fonts setObject:font forKey:key];
        }
        NSMutableParagraphStyle *p=[NSMutableParagraphStyle new];
        p.lineBreakMode=NSLineBreakByTruncatingTail;
        p.alignment=flags&1?NSTextAlignmentRight:flags&2?NSTextAlignmentCenter:NSTextAlignmentLeft;
        [decode(s,n) drawInRect:NSMakeRect(x,y-size*.63,w,size*1.5+3)
            withAttributes:@{NSFontAttributeName:font,NSForegroundColorAttributeName:color(rgb),NSParagraphStyleAttributeName:p}];
    }
}
void wm_line(double x,double y,double xx,double yy,double width,uint32_t rgb) {
    CGContextRef cg=context.CGContext;
    CGContextSetRGBStrokeColor(cg,(rgb>>16&255)/255.,(rgb>>8&255)/255.,(rgb&255)/255.,1);
    CGContextSetLineWidth(cg,width);
    CGContextSetLineCap(cg,kCGLineCapRound);
    CGContextMoveToPoint(cg,x,y);
    CGContextAddLineToPoint(cg,xx,yy);
    CGContextStrokePath(cg);
}
void wm_icon(double x,double y,const uint8_t *s,size_t n) {
    @autoreleasepool {
        NSString *path=decode(s,n);
        NSImage *icon=[icons objectForKey:path];
        if (!icon) {
            icon=[NSWorkspace.sharedWorkspace iconForFile:path];
            if (icon) [icons setObject:icon forKey:path];
        }
        [icon drawInRect:NSMakeRect(x,y,25,25) fromRect:NSZeroRect operation:NSCompositingOperationSourceOver
            fraction:1 respectFlipped:YES hints:nil];
    }
}
uint64_t wm_save(const uint8_t *s,size_t n) {
    @autoreleasepool {
        return [[image representationUsingType:NSBitmapImageFileTypePNG properties:@{}] writeToFile:decode(s,n) atomically:YES];
    }
}
