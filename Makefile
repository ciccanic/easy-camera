APP := easy-camera
VERSION := $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
ARCH ?= $(shell dpkg --print-architecture 2>/dev/null || uname -m)
PREFIX ?= /usr
DESTDIR ?=
BUILD_DIR := build
RELEASE_BIN := target/release/$(APP)

.PHONY: all build test locale install clean deb rpm snap appimage

all: build

build:
	cargo build --release

test:
	cargo test

locale:
	rm -rf $(BUILD_DIR)/locale
	for po in po/*.po; do \
		lang=$$(basename $$po .po); \
		mkdir -p $(BUILD_DIR)/locale/$$lang/LC_MESSAGES; \
		msgfmt --check --output-file $(BUILD_DIR)/locale/$$lang/LC_MESSAGES/$(APP).mo $$po; \
	done

install: build locale
	install -Dm755 $(RELEASE_BIN) $(DESTDIR)$(PREFIX)/bin/$(APP)
	install -Dm644 data/$(APP).desktop $(DESTDIR)$(PREFIX)/share/applications/$(APP).desktop
	install -Dm644 data/icons/$(APP).svg $(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps/$(APP).svg
	install -Dm644 README.md $(DESTDIR)$(PREFIX)/share/doc/$(APP)/README.md
	install -Dm644 LICENSE $(DESTDIR)$(PREFIX)/share/licenses/$(APP)/LICENSE
	cp -R $(BUILD_DIR)/locale/. $(DESTDIR)$(PREFIX)/share/locale/

# ---------------------------------------------------------------------------
# Debian package
# ---------------------------------------------------------------------------
deb: build locale
	rm -rf $(BUILD_DIR)/deb
	install -Dm755 $(RELEASE_BIN) $(BUILD_DIR)/deb/$(APP)_$(VERSION)_$(ARCH)/usr/bin/$(APP)
	install -Dm644 data/$(APP).desktop $(BUILD_DIR)/deb/$(APP)_$(VERSION)_$(ARCH)/usr/share/applications/$(APP).desktop
	install -Dm644 data/icons/$(APP).svg $(BUILD_DIR)/deb/$(APP)_$(VERSION)_$(ARCH)/usr/share/icons/hicolor/scalable/apps/$(APP).svg
	install -Dm644 README.md $(BUILD_DIR)/deb/$(APP)_$(VERSION)_$(ARCH)/usr/share/doc/$(APP)/README.md
	install -Dm644 LICENSE $(BUILD_DIR)/deb/$(APP)_$(VERSION)_$(ARCH)/usr/share/doc/$(APP)/LICENSE
	cp -R $(BUILD_DIR)/locale/. $(BUILD_DIR)/deb/$(APP)_$(VERSION)_$(ARCH)/usr/share/locale/
	mkdir -p $(BUILD_DIR)/deb/$(APP)_$(VERSION)_$(ARCH)/DEBIAN
	printf '%s\n' \
		'Package: $(APP)' \
		'Version: $(VERSION)' \
		'Section: video' \
		'Priority: optional' \
		'Architecture: $(ARCH)' \
		'Depends: libgtk-3-0, libnotify4, libgstreamer1.0-0, gstreamer1.0-plugins-base, gstreamer1.0-plugins-good, gstreamer1.0-plugins-bad, gstreamer1.0-gtk3, gstreamer1.0-gl, gstreamer1.0-pulseaudio | gstreamer1.0-alsa | gstreamer1.0-pipewire' \
		'Maintainer: easyCamera <noreply@example.com>' \
		'Description: easyCamera — webcam photo and video recorder' \
		' Capture photos as WebP and record AV1/Opus WebM videos from a webcam,' \
		' with a GPU-rendered overlay, a media gallery and a settings dialog.' \
		> $(BUILD_DIR)/deb/$(APP)_$(VERSION)_$(ARCH)/DEBIAN/control
	chmod 0644 $(BUILD_DIR)/deb/$(APP)_$(VERSION)_$(ARCH)/DEBIAN/control
	dpkg-deb --build --root-owner-group $(BUILD_DIR)/deb/$(APP)_$(VERSION)_$(ARCH) $(BUILD_DIR)/$(APP)_$(VERSION)_$(ARCH).deb

# ---------------------------------------------------------------------------
# RPM package
# ---------------------------------------------------------------------------
rpm: build locale
	rm -rf $(BUILD_DIR)/rpm
	mkdir -p $(BUILD_DIR)/rpm/SOURCES
	install -m755 $(RELEASE_BIN) $(BUILD_DIR)/rpm/SOURCES/$(APP)
	install -m644 data/$(APP).desktop $(BUILD_DIR)/rpm/SOURCES/$(APP).desktop
	install -m644 data/icons/$(APP).svg $(BUILD_DIR)/rpm/SOURCES/$(APP).svg
	install -m644 README.md $(BUILD_DIR)/rpm/SOURCES/README.md
	install -m644 LICENSE $(BUILD_DIR)/rpm/SOURCES/LICENSE
	tar -czf $(BUILD_DIR)/rpm/SOURCES/locales.tar.gz -C $(BUILD_DIR)/locale .
	rpmbuild -bb --define '_topdir $(CURDIR)/$(BUILD_DIR)/rpm' \
		--define 'app_version $(VERSION)' packaging/rpm/$(APP).spec
	cp "$$(find $(BUILD_DIR)/rpm/RPMS -name '*.rpm' -print -quit)" $(BUILD_DIR)/

# ---------------------------------------------------------------------------
# Snap package
# ---------------------------------------------------------------------------
snap:
	snapcraft pack

# ---------------------------------------------------------------------------
# AppImage
# ---------------------------------------------------------------------------
appimage: build locale
	packaging/appimage/build.sh

clean:
	rm -rf $(BUILD_DIR)
	cargo clean
