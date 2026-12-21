APP := dist/WIMR.app
CONTENTS := $(APP)/Contents
ICONSET := target/WIMR.iconset

.PHONY: app run test screenshots

app: target/WIMR.icns
	cargo build --release --locked
	mkdir -p $(CONTENTS)/MacOS $(CONTENTS)/Resources
	cp macos/Info.plist $(CONTENTS)/
	cp target/WIMR.icns $(CONTENTS)/Resources/
	install -m 755 target/release/wimr $(CONTENTS)/MacOS/WIMR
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

test:
	cargo fmt --check
	cargo clippy --all-targets --locked -- -D warnings
	cargo test --locked

SNAP := TZ=UTC cargo run --quiet --locked --features tooling -- --scale 2
screenshots:
	mkdir -p target/screenshots docs/screenshots
	$(SNAP) --scene overview --theme light --snap target/screenshots/light.png
	$(SNAP) --scene overview --theme dark --snap target/screenshots/dark.png
	$(SNAP) --scene history --theme dark --snap target/screenshots/history.png
	swift macos/frame.swift $(addprefix target/screenshots/,light.png dark.png history.png)
