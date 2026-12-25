Name:           easy-camera
Version:        %{app_version}
Release:        1%{?dist}
Summary:        easyCamera — webcam photo and video recorder
License:        GPL-3.0-or-later
URL:            https://example.invalid/easy-camera
Source0:        easy-camera
Source1:        easy-camera.desktop
Source2:        easy-camera.svg
Source3:        README.md
Source4:        locales.tar.gz
Source5:        LICENSE
AutoReqProv:    no

Requires:       gtk3
Requires:       libnotify
Requires:       gstreamer1
Requires:       gstreamer1-plugins-base
Requires:       gstreamer1-plugins-good
Requires:       gstreamer1-plugins-bad-free
Requires:       pipewire-pulseaudio

%global debug_package %{nil}

%description
easyCamera takes photos as WebP and records AV1/Opus WebM videos from a
webcam, with a GPU-rendered overlay, a media gallery and a settings dialog.

%prep
# The release binary and desktop assets are provided as sources by the Makefile.

%build

%install
install -Dm755 %{SOURCE0} %{buildroot}%{_bindir}/easy-camera
install -Dm644 %{SOURCE1} %{buildroot}%{_datadir}/applications/easy-camera.desktop
install -Dm644 %{SOURCE2} %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/easy-camera.svg
install -Dm644 %{SOURCE3} %{buildroot}%{_datadir}/doc/easy-camera/README.md
install -Dm644 %{SOURCE5} %{buildroot}%{_datadir}/licenses/easy-camera/LICENSE
mkdir -p %{buildroot}%{_datadir}/locale
tar -xzf %{SOURCE4} -C %{buildroot}%{_datadir}/locale

%files
%{_bindir}/easy-camera
%{_datadir}/applications/easy-camera.desktop
%{_datadir}/icons/hicolor/scalable/apps/easy-camera.svg
%{_datadir}/doc/easy-camera/README.md
%{_datadir}/licenses/easy-camera/LICENSE
%{_datadir}/locale/*/LC_MESSAGES/easy-camera.mo

%changelog
* Tue Dec 22 2026 easyCamera <noreply@example.com> - %{app_version}-1
- Initial package.
