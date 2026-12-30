Name:           cosmodroid
Version:        1.3.0
Release:        1%{?dist}
Summary:        COSMIC-native, KVM + VirtIO-GPU Android emulator for Linux
License:        GPL-3.0-or-later
URL:            https://github.com/whateverxxtr/cosmodroid
Source0:        %{url}/archive/refs/tags/v%{version}.tar.gz

BuildRequires:  cargo >= 1.85
BuildRequires:  rust >= 1.85
BuildRequires:  clang
BuildRequires:  pkg-config
BuildRequires:  libxkbcommon-devel
BuildRequires:  wayland-devel
BuildRequires:  systemd-rpm-macros

Recommends:     qemu-system-x86-core
Recommends:     qemu-img
Recommends:     android-tools
Recommends:     wl-clipboard
Recommends:     mesa-vulkan-drivers
Recommends:     pipewire

%description
CosmoDroid is an open-source (GPL-3.0-or-later) Android emulator and gaming
platform for Linux built with Rust and COSMIC Desktop (libcosmic 1.0). It uses
KVM + VirtIO-GPU (Venus/gfxstream) without LXC/Waydroid, downloads read-only
Android EROFS images on first launch, and includes a unified Google Play &
F-Droid store, Keymapper & Gamepad engine, Multi-Instance Manager with Eco-Mode
and Sync, and GitHub Releases self-updater.

%prep
%autosetup -n %{name}-%{version}

%build
COSMODROID_BUILD_VERSION="%{version}" cargo build --release --workspace --locked

%install
install -Dm755 target/release/cosmodroid %{buildroot}%{_bindir}/cosmodroid
install -Dm755 target/release/cosmodroid-daemon %{buildroot}%{_bindir}/cosmodroid-daemon
install -Dm755 target/release/cosmodroid-ui %{buildroot}%{_bindir}/cosmodroid-ui
install -Dm755 target/release/cosmodroid-guest-agent %{buildroot}%{_bindir}/cosmodroid-guest-agent

install -Dm644 packaging/desktop/io.github.cosmodroid.CosmoDroid.desktop \
  %{buildroot}%{_datadir}/applications/io.github.cosmodroid.CosmoDroid.desktop
install -Dm644 packaging/desktop/io.github.cosmodroid.CosmoDroid.metainfo.xml \
  %{buildroot}%{_metainfodir}/io.github.cosmodroid.CosmoDroid.metainfo.xml
install -Dm644 crates/cosmodroid-ui/resources/icons/cosmodroid.svg \
  %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/io.github.cosmodroid.CosmoDroid.svg
install -dm755 %{buildroot}%{_userunitdir}
sed 's|%h/.local/bin/cosmodroid-daemon|%{_bindir}/cosmodroid-daemon|g' \
  packaging/systemd/cosmodroid-daemon.service \
  > %{buildroot}%{_userunitdir}/cosmodroid-daemon.service
chmod 644 %{buildroot}%{_userunitdir}/cosmodroid-daemon.service
install -Dm644 packaging/udev/70-cosmodroid.rules \
  %{buildroot}%{_udevrulesdir}/70-cosmodroid.rules

install -dm755 %{buildroot}%{_datadir}/bash-completion/completions
install -dm755 %{buildroot}%{_datadir}/zsh/site-functions
install -dm755 %{buildroot}%{_datadir}/fish/vendor_completions.d
target/release/cosmodroid completions bash > %{buildroot}%{_datadir}/bash-completion/completions/cosmodroid
target/release/cosmodroid completions zsh  > %{buildroot}%{_datadir}/zsh/site-functions/_cosmodroid
target/release/cosmodroid completions fish > %{buildroot}%{_datadir}/fish/vendor_completions.d/cosmodroid.fish

%post
%udev_rules_update

%files
%license LICENSE
%doc README.md CHANGELOG.md
%{_bindir}/cosmodroid
%{_bindir}/cosmodroid-daemon
%{_bindir}/cosmodroid-ui
%{_bindir}/cosmodroid-guest-agent
%{_datadir}/applications/io.github.cosmodroid.CosmoDroid.desktop
%{_metainfodir}/io.github.cosmodroid.CosmoDroid.metainfo.xml
%{_datadir}/icons/hicolor/scalable/apps/io.github.cosmodroid.CosmoDroid.svg
%{_userunitdir}/cosmodroid-daemon.service
%{_udevrulesdir}/70-cosmodroid.rules
%{_datadir}/bash-completion/completions/cosmodroid
%{_datadir}/zsh/site-functions/_cosmodroid
%{_datadir}/fish/vendor_completions.d/cosmodroid.fish

%changelog
* Tue Dec 29 2026 CosmoDroid Contributors - 1.0.0-1
- CosmoDroid v1.0.0 release with COSMIC UI, KVM/VirtIO-GPU, Multi-Instance Manager, and GitHub self-updater
