<div align="center">

<img src="crates/cosmodroid-ui/resources/icons/cosmodroid.svg" alt="CosmoDroid Logo" width="112" height="112" />

# CosmoDroid

**Linux için yeni nesil, ışık hızında Android oyun ve uygulama platformu.**  
*Waydroid yok. Kernel yaması yok. Saf KVM gücü, Vulkan GPU hızlandırma ve COSMIC masaüstüne doğuştan uyum.*

[![Release](https://img.shields.io/github/v/release/whateverxxtr/cosmodroid?style=for-the-badge&color=3584e4&label=Sürüm)](https://github.com/whateverxxtr/cosmodroid/releases/latest)
[![License](https://img.shields.io/badge/Lisans-GPL--3.0-2ec27e?style=for-the-badge)](LICENSE)
[![Built with Rust](https://img.shields.io/badge/Rust%20%2B%20libcosmic-1.0-f66151?style=for-the-badge&logo=rust&logoColor=white)](https://github.com/pop-os/libcosmic)
[![Platform](https://img.shields.io/badge/Linux-Wayland%20%7C%20COSMIC%20%7C%20GNOME%20%7C%20KDE-9141ac?style=for-the-badge&logo=linux&logoColor=white)](#kurulum)

[🚀 Hemen Kur](#kurulum) · [✨ Neden CosmoDroid?](#neden-cosmodroid) · [⚔️ Karşılaştırma](#karsilastirma) · [🔄 Otomatik Güncelleme](#otomatik-guncelleme) · [🛠️ Geliştiriciler](#gelistiriciler)

</div>

---

## 🎯 Linux'ta BlueStacks Kalitesinde Android Deneyimi — Ama %100 Açık Kaynak

Linux kullanıcıları yıllarca ya çekirdek (kernel) uyumluluğuyla boğuşan konteyner çözümleriyle uğraştı ya da hantal, masaüstüne hiç uymayan emülatörlerle yetindi.

**CosmoDroid bu oyunu değiştiriyor.**  
Baştan sona **Rust** ve **COSMIC (`libcosmic` 1.0)** ile geliştirilen CosmoDroid, gerçek **KVM donanım sanallaştırması** ve **VirtIO-GPU Vulkan** hızlandırması sayesinde Android oyunlarını ve uygulamalarını sanki yerel bir Linux uygulamasıymış gibi çalıştırır — üstelik **tek tıkla mağaza kurulumu, yerleşik Keymapper, Gamepad desteği ve Çoklu Örnek (Multi-Instance)** gücüyle!

---

<a id="neden-cosmodroid"></a>
## ✨ Neden CosmoDroid?

| Özellik | Sana Ne Kazandırır? |
| :--- | :--- |
| ⚡ **Saf KVM + Vulkan GPU Gücü** | AMD & Intel'de **Mesa Venus (Zero-Copy DMA-BUF)**, NVIDIA'da **crosvm + gfxstream** ile takılmasız, yüksek FPS oyun performansı. Özel Linux kernel'ına gerek yok! |
| 🎮 **Pro Seviye Keymapper & Gamepad** | 10 parmak çakışmasız Multi-Touch motoru, **WASD**, **360° FPS fare kilidi** (`Wayland pointer-constraints`), MOBA skillshot, makrolar ve **Xbox / DualSense / Switch Pro** desteği. |
| 🎨 **COSMIC Masaüstünün Doğal Parçası** | Karanlık/aydınlık tema, vurgu rengi, köşe yarıçapı ve buzlu cam yüzeylerini anlık senkronize eder. GNOME ve KDE Plasma (Wayland) üzerinde de harika görünür. |
| 🛍️ **Tek Pencere BlueStacks Tarzı Mağaza & Gömülü Ekran** | Ayrı QEMU penceresi açılmadan Android doğrudan CosmoDroid içinde çalışır. Mağaza üst çubuğundan hesabını bağla veya hesapsız tek tıkla F-Droid / Aurora Store / `.xapk` kur ve doğrudan gömülü ekranda aç! |
| 🧩 **Çoklu Örnek, Eco-Mode & Sync** | Aynı anda birden fazla hesap/cihaz aç, arka plandakileri **Eco-Mode** ile soğut, **Multi-Instance Sync** ile tek elden kontrol et, tek tıkla **Snapshot** al veya bir uygulamayı bağımsız pencerede aç. |
| 🪶 **Hafif Paket, Şeffaf Mimari** | Kurulum dosyasına GB'larca `.iso` gömmez. İlk açılışta `SHA-256` doğrulamalı Android imajını indirir; tüm örnekler aynı tabanı paylaşır, disk alanını sömürmez. |
| 🔄 **GitHub'dan Tek Tıkla Güncelleme** | Yeni sürüm çıktığında uygulama sana haber verir; `SHA256SUMS` doğrulamasıyla indirip kendini atomik olarak günceller. |

---

<a id="karsilastirma"></a>
## ⚔️ Neden Waydroid veya Diğerleri Değil?

| Kriter | **CosmoDroid** | Waydroid (LXC) | Geleneksel Emülatörler |
| :--- | :---: | :---: | :---: |
| **Standart Linux Kernel ile Çalışır (Özel Kernel Yok)** | ✅ | ❌ *(binder/ashmem gerekir)* | ✅ |
| **NVIDIA GPU Hızlandırma (`crosvm + gfxstream`)** | ✅ | ⚠️ *(çoğunlukla yazılım)* | ⚠️ |
| **Gerçek Çoklu Örnek + Eco-Mode + Multi-Sync** | ✅ | ❌ | ⚠️ *(ağır / kapalı kaynak)* |
| **Yerleşik Görsel Keymapper + 360° FPS Fare Kilidi** | ✅ | ❌ | ⚠️ *(Linux desteği yok)* |
| **Yerleşik Google Play + F-Droid Mağaza & `.xapk`** | ✅ | ❌ | ⚠️ *(reklamlı)* |
| **COSMIC Desktop (`libcosmic`) Canlı Tema Uyumu** | ✅ | ❌ | ❌ |
| **%100 Açık Kaynak (`GPL-3.0`) & Reklamsız** | ✅ | ✅ | ❌ |

---

<a id="kurulum"></a>
## 🚀 Kurulum

### Sistem Gereksinimleri
- **64-bit Linux** (Pop!_OS / COSMIC, Ubuntu 24.04+, Fedora, Arch vb.)
- BIOS/UEFI'de açık donanım sanallaştırma (**Intel VT-x** veya **AMD-V**)
- Sanallaştırma motoru olarak `qemu-system-x86`, `qemu-utils` ve tek tıkla APK kurulumu için `adb` *(veya NVIDIA için `crosvm`)*

---

### Seçenek 1 — Pop!_OS / Ubuntu / Debian (`.deb` — En Kolay ⭐)

1. [**GitHub Releases**](https://github.com/whateverxxtr/cosmodroid/releases/latest) sayfasından `cosmodroid_1.1.0_amd64.deb` dosyasını indirin (veya terminalden tek komutla çekin):
   ```bash
   curl -fLO https://github.com/whateverxxtr/cosmodroid/releases/latest/download/cosmodroid_1.1.0_amd64.deb
   sudo apt install ./cosmodroid_1.1.0_amd64.deb qemu-system-x86 qemu-system-gui qemu-utils adb
   ```
2. Kullanıcı servisini ve KVM izinlerini tek seferde ayarlayın:
   ```bash
   cosmodroid setup --print-privileged-fix | bash
   pkill -f cosmodroid-daemon || true
   systemctl --user import-environment WAYLAND_DISPLAY DISPLAY XDG_RUNTIME_DIR
   systemctl --user daemon-reload && systemctl --user enable cosmodroid-daemon.service && systemctl --user restart cosmodroid-daemon.service
   ```
3. Uygulama menünüzden **CosmoDroid**'i açın *(veya terminalden `cosmodroid-ui` yazın)* — ilk açılışta **Bliss OS 16 FOSS (Android 13 + microG)** imajını tek tıkla indirip başka bir pencere açılmadan doğrudan CosmoDroid içinde çalıştırabilir, **Mağaza** sekmesinden uygulamaları kurup açabilirsiniz!

> **Not:** `kvm` / `render` grubuna yeni eklendiyseniz izinlerin geçerli olması için oturumu bir kez kapatıp açın.

---

### Seçenek 2 — Tüm Linux Dağıtımları (Taşınabilir `.zip` / `.tar.zst`)

Herhangi bir dağıtımda doğrudan çalışan ikili paket:

```bash
mkdir -p ~/.local/bin
curl -LO https://github.com/whateverxxtr/cosmodroid/releases/latest/download/cosmodroid-linux-x86_64.zip
unzip -o cosmodroid-linux-x86_64.zip 'bin/*' -d ~/.local/
chmod +x ~/.local/bin/cosmodroid*

# Masaüstü kısayolu, arka plan daemon'u ve KVM/udev izinlerini kur:
~/.local/bin/cosmodroid setup --apply-user --bin-dir ~/.local/bin
~/.local/bin/cosmodroid setup --print-privileged-fix | bash
systemctl --user daemon-reload && systemctl --user enable --now cosmodroid-daemon.service

# Başlat!
~/.local/bin/cosmodroid-ui
```

---

### Seçenek 3 — Arch Linux, Fedora & Flatpak

- **Arch Linux (AUR tarifi):**
  ```bash
  git clone https://github.com/whateverxxtr/cosmodroid.git
  cd cosmodroid/packaging/aur && makepkg -si
  ```
- **Fedora (RPM):**
  ```bash
  rpmbuild -ba packaging/rpm/cosmodroid.spec
  ```
- **Flatpak (COSMIC Store / Flathub uyumlu):**
  ```bash
  flatpak-builder --user --install --force-clean build-dir \
    packaging/flatpak/io.github.cosmodroid.CosmoDroid.yml
  ```

---

### Seçenek 4 — Kaynak Koddan Derleme (Rust 1.93+)

```bash
# Ubuntu / Pop!_OS için gerekli sistem kütüphaneleri:
sudo apt update && sudo apt install -y \
  build-essential pkg-config libxkbcommon-dev libwayland-dev \
  libdbus-1-dev libegl-dev libgbm-dev libfontconfig-dev libexpat1-dev \
  qemu-system-x86 qemu-utils

# Klonla, derle ve ~/.local/bin altına kur:
git clone https://github.com/whateverxxtr/cosmodroid.git
cd cosmodroid
cargo build --release --workspace --locked

mkdir -p ~/.local/bin
install -m755 target/release/cosmodroid target/release/cosmodroid-daemon \
  target/release/cosmodroid-ui target/release/cosmodroid-guest-agent ~/.local/bin/

~/.local/bin/cosmodroid setup --apply-user --bin-dir ~/.local/bin
~/.local/bin/cosmodroid-ui
```

---

## 🎉 İlk Açılışta Ne Olur?

1. **Kurulum Sihirbazı Açılır:** Donanımını (`/dev/kvm`, GPU sürücüsü, Vulkan/Venus veya `crosvm` desteği) otomatik tarar ve en hızlı yapılandırmayı seçer.
2. **Android İmajını Tek Tıkla İndirir:** İlk açılışta `SHA-256` doğrulamalı, salt-okunur Android `EROFS` imajını çeker (veya elindeki çevrimdışı paketi içe aktarır).
3. **Oyuna Başla:** Yerleşik **Mağaza** sekmesinden uygulamanı kur, istersen **Keymapper**'dan FPS/MOBA profilini tek tıkla aç ve tam ekranda oyna!

---

<a id="otomatik-guncelleme"></a>
## 🔄 Otomatik Güncelleme (GitHub Push → Anında Güncelleme)

GitHub'daki `main` dalına yapılan her değişiklik (kod, arayüz veya paketleme), **GitHub Actions** tarafından otomatik derlenip test edilir, sürüm numarası (`vX.Y.Z`) otomatik artırılır ve yeni **GitHub Release** olarak yayınlanır (`[skip release]` etiketiyle istenirse atlanabilir).

- **Arayüzden (Canlı Takip + Tek Tık):** CosmoDroid açılışta ve açık kaldığı sürece **her 5 dakikada bir** GitHub'ı sessizce denetler. Yeni sürüm yayınlandığında üst çubukta **`Güncelleme: vX.Y.Z`** düğmesi ve Kütüphane üstünde **`Şimdi Güncelle`** kartı belirir. Tıkladığında `SHA256SUMS` doğrulamasıyla paketi indirir, kurulu ikilileri atomik günceller, `cosmodroid-daemon`'u otomatik yeniler ve tek tıkla **`Yeni Sürümü Başlat`** düğmesini sunar.
- **Terminalden:**
  ```bash
  cosmodroid update check   # Yeni sürüm var mı kontrol et
  cosmodroid update apply   # SHA-256 doğrulamalı indir ve atomik güncelle
  ```

---

## 🧰 Faydalı Komutlar (Power User)

<details>
<summary><b>CLI kısayollarını görmek için tıklayın</b> (<code>doctor</code>, <code>bench</code>, <code>backup</code>, <code>instance</code>, <code>sync</code>, <code>store</code>, <code>keymap</code>)</summary>

```bash
# Sistem & GPU teşhisi ve performans kıyaslaması
cosmodroid doctor
cosmodroid bench --markdown

# Gizlilik maskeli hata raporu (.zip) ve taşınabilir profil yedeği
cosmodroid support-bundle
cosmodroid backup export --out ./cosmodroid-backup.zip
cosmodroid backup import ./cosmodroid-backup.zip

# Çoklu örnek, crosvm + NVIDIA gfxstream, Eco-Mode, Snapshot & Sync
cosmodroid instance create "Main Gaming" --profile asus-rog-phone-9 --group Main
cosmodroid instance clone "Main Gaming" "Farm Account"
cosmodroid instance configure "Farm Account" --hypervisor crosvm --gpu gfxstream --ram-mib 3072
cosmodroid instance eco "Farm Account" --on --fps 10 --policy throttle
cosmodroid instance snapshot create "Main Gaming" before-update
cosmodroid sync start "Main Gaming" "Farm Account" --jitter-ms 25

# Mağaza, .xapk kurulumu, Tek Pencere Modu ve Keymapper
cosmodroid store search "vlc"
cosmodroid store install "Main Gaming" org.videolan.vlc --source auto
cosmodroid app single-window "Main Gaming" org.fdroid.fdroid --pin-shortcut
cosmodroid keymap preset com.supercell.brawlstars --kind moba
cosmodroid gamepad list

# Kabuk otomatik tamamlama (bash / zsh / fish)
cosmodroid completions bash > ~/.local/share/bash-completion/completions/cosmodroid
```

</details>

---

<a id="gelistiriciler"></a>
## 🛠️ Geliştiriciler ve Mimari

CosmoDroid, sıfır `unsafe` (`unsafe_code = "forbid"`), sıfır ADB bağımlılığı (`virtio-vsock` + MessagePack RPC) ve modüler 12-crate Rust 2024 workspace mimarisi üzerine kuruludur.

<details>
<summary><b>Workspace crate yapısını ve test komutlarını görmek için tıklayın</b></summary>

| Crate | Sorumluluk |
| :--- | :--- |
| `cosmodroid-core` | Örnek ayarları, Eco-Mode, Sync, sanal sensörler, düzen presetleri, RAM bütçe koruması, cihaz profilleri, COSMIC `.desktop` kısayol üreteci ve XDG dizin çözümleyici |
| `cosmodroid-proto` | Host ↔ Android `virtio-vsock` ve UI/CLI ↔ Daemon MessagePack RPC çerçeveleme ve şemaları |
| `cosmodroid-doctor` | KVM, `vhost-vsock`, RAM, GPU/DRM/Vulkan, QEMU 9.2+ & `crosvm`/`gfxstream`, COSMIC ve PipeWire teşhis motoru |
| `cosmodroid-hypervisor` | `QemuBackend`, `CrosvmBackend`, `MultiHypervisorBackend`, `CoW` disk ve snapshot yöneticisi, `/proc` canlı telemetri |
| `cosmodroid-image` | İlk açılış `EROFS` imaj indiricisi, `Ed25519` imzalayıcı, çevrimdışı paketleyici ve modüler `microG`/overlay yöneticisi |
| `cosmodroid-store` | `Google Play` storefront + `FDFE` `Protobuf` Split-APK/OBB, `F-Droid` API, `.xapk`/`.apkm`/`.apks` çözücü ve ikon önbelleği |
| `cosmodroid-input` | 10-slot Multi-Touch sentezleyicisi, `KeymapperEngine`, Wayland `pointer-constraints` ve Linux Gamepad motoru |
| `cosmodroid-guest-agent` | Android içinde `AF_VSOCK` (port 5500) ile çalışan hafif Rust ajanı |
| `cosmodroid-daemon` | Çoklu örnek, Eco-Mode, Sync, snapshot, mağaza, keymapper ve self-updater orkestratörü |
| `cosmodroid-updater` | GitHub Releases `SHA256SUMS`/`Ed25519` self-updater, gizlilik maskeli tanı paketi, yedekleme, `setup` ve `bench` motoru |
| `cosmodroid-ui` | `libcosmic` 1.0 COSMIC native masaüstü uygulaması + `DMA-BUF` ekran köprüsü |
| `cosmodroid-cli` | `cosmodroid` komut satırı aracı |

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Ayrıntılı GPU test matrisi, paketleme ve sürüm yayınlama rehberi için [docs/TESTING_AND_RELEASE.md](docs/TESTING_AND_RELEASE.md) ve AOSP `EROFS` imaj derleme hattı için [docs/IMAGE_PIPELINE.md](docs/IMAGE_PIPELINE.md) belgelerine bakın.

</details>

---

## 📄 Lisans & Katkıda Bulunma

CosmoDroid, **GNU General Public License v3.0 or later (`GPL-3.0-or-later`)** lisansı altında özgür bir yazılımdır. Hata bildirimi, fikir paylaşımı veya Pull Request ile katkıda bulunmak için [Issues](https://github.com/whateverxxtr/cosmodroid/issues) sekmesine göz atabilirsin.  
Projeyi beğendiysen ⭐ **Star** vererek destek olabilirsin!
