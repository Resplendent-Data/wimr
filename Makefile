.PHONY: app run test screenshots
TARGET := $(or $(CARGO_TARGET_DIR),target)
SNAP := TZ=UTC cargo run --quiet --locked --features tooling -- --scale 2

ifeq ($(shell uname -s),Linux)
app:
	cargo build --release --locked
	install -Dm755 "$(TARGET)/release/wimr" dist/wimr

run: app
	./dist/wimr

.PHONY: install
PREFIX ?= $(HOME)/.local
install: app
	install -Dm755 dist/wimr "$(DESTDIR)$(PREFIX)/bin/wimr"
	install -Dm644 linux/app.wimr.monitor.desktop "$(DESTDIR)$(PREFIX)/share/applications/app.wimr.monitor.desktop"
	install -Dm644 macos/WIMR.svg "$(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps/app.wimr.monitor.svg"

screenshots:
	mkdir -p docs/screenshots
	$(SNAP) --scene overview --theme dark --snap docs/screenshots/linux.png
else
APP := dist/WIMR.app
CONTENTS := $(APP)/Contents
ICONSET := target/WIMR.iconset

app: target/WIMR.icns
	cargo build --release --locked
	mkdir -p $(CONTENTS)/MacOS $(CONTENTS)/Resources
	cp macos/Info.plist $(CONTENTS)/
	cp target/WIMR.icns $(CONTENTS)/Resources/
	install -m 755 "$(TARGET)/release/wimr" $(CONTENTS)/MacOS/WIMR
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

screenshots:
	mkdir -p target/screenshots docs/screenshots
	$(SNAP) --scene overview --theme light --snap target/screenshots/light.png
	$(SNAP) --scene overview --theme dark --snap target/screenshots/dark.png
	$(SNAP) --scene history --theme dark --snap target/screenshots/history.png
	swift macos/frame.swift $(addprefix target/screenshots/,light.png dark.png history.png)
endif

test:
	cargo fmt --check
	cargo clippy --all-targets --locked -- -D warnings
	cargo test --locked
