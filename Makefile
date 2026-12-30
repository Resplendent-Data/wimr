.PHONY: app run test screenshots check build
BLOOD ?= $(if $(wildcard target/blood-sdk/blood),$(CURDIR)/target/blood-sdk/blood,blood)
SNAP := TZ=UTC target/wimr --snapshot
.DEFAULT_GOAL := app

ifeq ($(shell uname -s),Linux)
NATIVE := blood/lib/libwimr.a
# GTK's generated headers live in platform-specific lib directories.
$(NATIVE): blood/native/linux.c blood/native/gtk.h blood/native/host.h
	mkdir -p blood/lib
	$(CC) -std=gnu11 -Wall -O2 -fPIC $$(pkg-config --cflags gtk+-3.0) -c $< -o blood/lib/linux.o
	$(AR) rcs $@ blood/lib/linux.o

.PHONY: linux-test
check: linux-test
linux-test:
	mkdir -p target
	$(CC) -std=gnu11 -Wall -O2 blood/native/linux_test.c $$(pkg-config --cflags --libs gtk+-3.0) -ldl -lm -o target/linux-test
	@dir=$$(mktemp -d) && trap 'rm -rf "$$dir"' EXIT && target/linux-test "$$dir"

app: build
	install -Dm755 target/wimr dist/wimr

run: app
	./dist/wimr

.PHONY: install
PREFIX ?= $(HOME)/.local
install: app
	install -Dm755 dist/wimr "$(DESTDIR)$(PREFIX)/bin/wimr"
	install -Dm644 linux/app.wimr.monitor.desktop "$(DESTDIR)$(PREFIX)/share/applications/app.wimr.monitor.desktop"
	install -Dm644 macos/WIMR.svg "$(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps/app.wimr.monitor.svg"

screenshots: build
	mkdir -p docs/screenshots
	$(SNAP) dark docs/screenshots/linux.png
else
APP := dist/WIMR.app
CONTENTS := $(APP)/Contents
ICONSET := target/WIMR.iconset

.PHONY: macos-test
check: macos-test
macos-test:
	mkdir -p target
	$(CC) -fobjc-arc -Wall -O2 blood/native/window_test.m -framework AppKit -framework IOSurface -framework QuartzCore -o target/window-test
	target/window-test

app: target/WIMR.icns build
	mkdir -p $(CONTENTS)/MacOS $(CONTENTS)/Resources
	cp macos/Info.plist $(CONTENTS)/
	cp target/WIMR.icns $(CONTENTS)/Resources/
	install -m 755 target/wimr $(CONTENTS)/MacOS/WIMR
	codesign --force --sign - $(APP)
	codesign --verify --strict $(APP)

target/WIMR.icns: macos/WIMR.svg
	mkdir -p $(ICONSET)
	sips -s format png $< --out target/WIMR.png >/dev/null
	@set -e; for n in 16 32 128 256 512; do \
		sips -Z $$n target/WIMR.png --out $(ICONSET)/icon_$${n}x$${n}.png >/dev/null; \
		sips -Z $$((n * 2)) target/WIMR.png --out $(ICONSET)/icon_$${n}x$${n}@2x.png >/dev/null; \
	done
	iconutil --convert icns $(ICONSET) -o $@

run: app
	open $(APP)

screenshots: build
	mkdir -p target/screenshots docs/screenshots
	$(SNAP) light target/screenshots/light.png
	$(SNAP) dark target/screenshots/dark.png
	$(SNAP) history target/screenshots/history.png
	$(SNAP) disk target/screenshots/disk.png
	swift macos/frame.swift $(addprefix target/screenshots/,light.png dark.png history.png disk.png)
endif

build: $(NATIVE)
	mkdir -p target
	cd blood && "$(BLOOD)" build -o ../target/wimr

check: $(NATIVE)
	cd blood && "$(BLOOD)" check
	cd blood && "$(BLOOD)" test
	cd blood && "$(BLOOD)" lint

test: check
	$(MAKE) build
	target/wimr --sample
