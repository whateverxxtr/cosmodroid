# CosmoDroid

**CosmoDroid**, Linux için **Waydroid (LXC konteyner) tabanlı olmayan**, **KVM donanım sanallaştırması** kullanan, **COSMIC masaüstü temalarına (`libcosmic`) doğal uyumlu** ve yerleşik mağaza/tek tıkla kurulum hedefleyen açık kaynaklı (GPL-3.0) bir Android emülatörüdür.

## Temel Mimari İlkeler

- **Gerçek Sanallaştırma (Waydroid Yok):** KVM + `QEMU 9.2+` ve Rust tabanlı `crosvm` üzerinde `VirtIO-GPU` (`Venus Vulkan` / `gfxstream` / `VirGL`) ile tam izolasyon ve yüksek grafik performansı.
- **COSMIC Native Arayüz:** Rust + `libcosmic` ile COSMIC masaüstü renk, vurgu, köşe yarıçapı ve buzlu cam temalarına anlık canlı uyum (GNOME, KDE ve diğer Wayland masaüstlerinde de bağımsız çalışır).
- **İlk Açılışta İmaj İndirme (`EROFS + CoW`):** Uygulama paketi hafif kalır; ilk açılışta SHA-256 doğrulamalı, salt-okunur `EROFS` Android imajı indirilir. Tüm çoklu örnekler aynı taban imajı paylaşıp yalnızca kendi Copy-on-Write `userdata` katmanını yazar.
- **Sıfır ADB Bağımlılığı (`virtio-vsock`):** Host ile Android içindeki hafif Rust `guest-agent` arasında uzunluk önekli MessagePack RPC protokolü.
- **Açık Kaynak Temizliği:** Repoda hiçbir kapalı kaynak ikili dosya (GApps, `libhoudini`, `libndk_translation`) barındırılmaz; varsayılan katman tamamen açık kaynak AOSP + `microG` olarak kurgulanır.

## Workspace Yapısı

| Crate | Sorumluluk |
| :--- | :--- |
| `cosmodroid-core` | Örnek ayarları, Eco-Mode, Sync, sanal sensörler, düzen presetleri, RAM bütçe koruması, cihaz profilleri, COSMIC `.desktop` kısayol üreteci ve XDG dizin çözümleyici |
| `cosmodroid-proto` | Host <-> Android `virtio-vsock` ve UI/CLI <-> Daemon MessagePack RPC çerçeveleme ve mesaj şemaları |
| `cosmodroid-doctor` | KVM, `vhost-vsock`, RAM, GPU/DRM/Vulkan, QEMU 9.2+ & `crosvm`/`gfxstream`, COSMIC ve PipeWire teşhis motoru |
| `cosmodroid-hypervisor` | `HypervisorBackend` soyutlaması (`QemuBackend`, `CrosvmBackend`, `MultiHypervisorBackend`), `CoW` disk yöneticisi, disk snapshot yöneticisi ve Linux `/proc` canlı telemetri okuyucusu |
| `cosmodroid-image` | İlk açılış `EROFS` imaj indiricisi, deterministik `manifest.json`/`catalog.json` paketleyicisi, çevrimdışı All-in-One içe/dışa aktarıcı ve modüler `microG`/ARM overlay yöneticisi |
| `cosmodroid-store` | Çok kaynaklı mağaza motoru (`Google Play` storefront + `FDFE` `Protobuf` Split-APK/OBB, `F-Droid` API, `.xapk`/`.apkm`/`.apks` çözücü, uyumluluk rozetleri, ikon önbelleği ve SHA-256 indirici) |
| `cosmodroid-input` | 10-slot çakışmasız Multi-Touch sentezleyicisi, `KeymapperEngine` (WASD, 360° FPS fare kilidi, MOBA skillshot, makro), Wayland `pointer-constraints` denetleyicisi, Linux Gamepad motoru ve `.ron`/`.json` profil deposu |
| `cosmodroid-guest-agent` | Android içinde `AF_VSOCK` (port 5500) / Unix-socket ile çalışan hafif Rust ajanı (`pm`/`am`/`wm`/`input`, Split-APK + OBB kurucu, multi-touch, `VirtualDisplay`, Eco FPS limiti ve GPS/pil/uçak modu) |
| `cosmodroid-daemon` | Unix-socket + `AF_VSOCK` çoklu örnek (`QEMU` + `crosvm`), Eco-Mode, toplu grup işlemleri, oransal Multi-Instance Sync, disk snapshot, canlı telemetri/OOM koruması, imaj/overlay, mağaza, keymapper ve GitHub güncelleyici orkestratörü (`cosmodroid-daemon`) |
| `cosmodroid-updater` | GitHub Releases `SHA256SUMS` (+ opsiyonel `Ed25519`) atomik self-updater, gizlilik maskeli tanı paketi, taşınabilir `.zip` yedekleme/geri yükleme, `systemd`/`.desktop`/KVM kurulum yardımcısı ve yerleşik performans kıyaslama motoru |
| `cosmodroid-ui` | `libcosmic` 1.0 tabanlı COSMIC native masaüstü uygulaması (İlk Kurulum Sihirbazı, GitHub Güncelleyici, canlı Mağaza, Kütüphane, Örnekler, Modüler Overlay Yöneticisi, Görsel COSMIC Keymapper Editörü, Çoklu Örnek/Eco/Sync/Snapshot/Sensör Yöneticisi) + `DMA-BUF` ekran köprüsü (`cosmodroid-ui`) |
| `cosmodroid-cli` | `cosmodroid` komut satırı arayüzü (`doctor`, `setup`, `update`, `support-bundle`, `bench`, `backup`, `completions`, `paths`, `config`, `daemon`, `image`, `overlay`, `instance`, `sync`, `sensor`, `app`, `store`, `keymap`, `gamepad`, `profiles`, `keymap-template`) |

## Hızlı Başlangıç

```bash
# Sisteminizin KVM, GPU/Vulkan, disk, grup izinleri, QEMU/crosvm ve COSMIC hazırlığını kontrol edin:
cargo run -p cosmodroid-cli -- doctor

# Makine tarafından okunabilir JSON çıktısı (bug raporları için) veya CI katı modu:
cargo run -p cosmodroid-cli -- doctor --json
cargo run -p cosmodroid-cli -- doctor --strict

# Kullanıcı systemd servisi + COSMIC .desktop kurulumunu uygulayın ve sudo KVM/udev betiğini görün:
cargo run -p cosmodroid-cli -- setup --apply-user
cargo run -p cosmodroid-cli -- setup --print-privileged-fix

# GitHub deponuzu tanımlayın ve yeni sürümleri SHA-256 doğrulamalı olarak denetleyip atomik güncelleyin:
cargo run -p cosmodroid-cli -- update set-repo <KULLANICI>/<DEPO>
cargo run -p cosmodroid-cli -- update check
cargo run -p cosmodroid-cli -- update apply

# Gizlilik maskeli tanı paketi, taşınabilir yedek, performans kıyaslaması ve kabuk tamamlamaları:
cargo run -p cosmodroid-cli -- support-bundle
cargo run -p cosmodroid-cli -- bench --markdown
cargo run -p cosmodroid-cli -- backup export --out ./cosmodroid-backup.zip
cargo run -p cosmodroid-cli -- completions bash

# Arka plan orkestratör daemon'unu başlatın (ayrı terminalde):
cargo run -p cosmodroid-daemon
cargo run -p cosmodroid-cli -- daemon status

# COSMIC native masaüstü arayüzünü (libcosmic) başlatın:
cargo run -p cosmodroid-ui

# Android EROFS imajlarını listeleyin, çekin, Ed25519 ile doğrulayın, güncelleme denetleyin veya USB paketi dışa aktarın:
cargo run -p cosmodroid-cli -- image list
cargo run -p cosmodroid-cli -- image updates --channel stable
cargo run -p cosmodroid-cli -- image pull aosp-15-x86_64
cargo run -p cosmodroid-cli -- image import-offline ./cosmodroid-offline-bundle/ --public-key ./cosmodroid-release.pub
cargo run -p cosmodroid-cli -- image export-offline aosp-15-x86_64 --out ./usb-bundle --compress-zstd
cargo run -p cosmodroid-cli -- image prune

# Modüler salt-okunur EROFS eklentilerini (açık kaynak microG veya kullanıcı ARM çeviricisi) yönetin:
cargo run -p cosmodroid-cli -- overlay install microg-0.3.6 --kind microg --min-api 34 --max-api 36 --source ./microg.erofs.zst
cargo run -p cosmodroid-cli -- overlay list
cargo run -p cosmodroid-cli -- overlay verify --all

# Çoklu Android VM örneği oluşturun, crosvm'ye geçirin, Eco-Mode/Snapshot/Sync/Sensör kullanın:
cargo run -p cosmodroid-cli -- instance create "Main Gaming" --profile asus-rog-phone-9 --group Main
cargo run -p cosmodroid-cli -- instance clone "Main Gaming" "Farm Account"
cargo run -p cosmodroid-cli -- instance configure "Farm Account" --hypervisor crosvm --gpu gfxstream --ram-mib 3072 --group Farm
cargo run -p cosmodroid-cli -- instance dry-run "Farm Account" --hypervisor crosvm --gpu gfxstream
cargo run -p cosmodroid-cli -- instance eco "Farm Account" --on --fps 10 --policy throttle
cargo run -p cosmodroid-cli -- instance snapshot create "Main Gaming" before-patch --description "Güncelleme öncesi"
cargo run -p cosmodroid-cli -- instance telemetry
cargo run -p cosmodroid-cli -- instance layout --preset 2x2 --width 1920 --height 1080
cargo run -p cosmodroid-cli -- sync start "Main Gaming" "Farm Account" --jitter-ms 25
cargo run -p cosmodroid-cli -- sensor gps "Main Gaming" --preset istanbul
cargo run -p cosmodroid-cli -- sensor battery "Main Gaming" --level 45 --discharging

# Oyun bazlı Keymapper profilleri (FPS/MOBA/RPG) ve Linux Gamepad'leri yönetin:
cargo run -p cosmodroid-cli -- keymap preset com.supercell.brawlstars --kind moba
cargo run -p cosmodroid-cli -- keymap list
cargo run -p cosmodroid-cli -- keymap export com.supercell.brawlstars --out ./brawl.json --format json
cargo run -p cosmodroid-cli -- keymap import ./brawl.json
cargo run -p cosmodroid-cli -- gamepad list

# Google Play & F-Droid'de uygulama arayın, detay/güncelleme/oturum yönetin, tek tıkla kurun veya .xapk açın:
cargo run -p cosmodroid-cli -- store search "vlc"
cargo run -p cosmodroid-cli -- store details org.videolan.vlc
cargo run -p cosmodroid-cli -- store install "Main Gaming" org.videolan.vlc --source auto
cargo run -p cosmodroid-cli -- store updates "Main Gaming"
cargo run -p cosmodroid-cli -- store auth status
cargo run -p cosmodroid-cli -- store unpack ./game.xapk

# Çalışan örnekteki Android uygulamalarını (veya Tek Pencere VirtualDisplay modunu) yönetin:
cargo run -p cosmodroid-cli -- app list "Main Gaming"
cargo run -p cosmodroid-cli -- app install "Main Gaming" com.example.game base.apk split_x86_64.apk
cargo run -p cosmodroid-cli -- app launch "Main Gaming" com.example.game
cargo run -p cosmodroid-cli -- app single-window "Main Gaming" org.fdroid.fdroid --pin-shortcut
cargo run -p cosmodroid-cli -- app uninstall "Main Gaming" com.example.game
cargo run -p cosmodroid-cli -- app key "Main Gaming" back
cargo run -p cosmodroid-cli -- app clipboard "Main Gaming" "Selam COSMIC!"

# Tüm workspace testlerini ve linter kontrollerini çalıştırın (veya `just check`):
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

## Paketleme ve GitHub Sürüm Akışı

Flatpak (`packaging/flatpak/`), `.deb` (`packaging/deb/build-deb.sh`), Fedora `.rpm` (`packaging/rpm/cosmodroid.spec`), Arch AUR (`packaging/aur/PKGBUILD`), taşınabilir All-in-One paketleyici (`packaging/offline-bundle/build-offline-bundle.sh`) ve otomatik GitHub Releases CI (`.github/workflows/release.yml`) tarifleri için [docs/TESTING_AND_RELEASE.md](docs/TESTING_AND_RELEASE.md) rehberine bakın.

## Yol Haritası Durumu

- [x] **Faz 0:** Cargo monorepo iskeleti, paylaşılan modeller, `vsock` & daemon RPC protokolleri, `cosmodroid doctor` teşhis motoru ve CI hattı
- [x] **Faz 1:** Gerçek `QemuBackend` + `QMP` kontrol istemcisi, `qemu-img` `CoW` disk yöneticisi, HTTP/`zstd`/SHA-256 ilk açılış imaj indiricisi ve `cosmodroid-daemon` orkestratörü
- [x] **Faz 2:** `libcosmic` 1.0 COSMIC native arayüzü (canlı tema/buzlu cam, Kütüphane, Mağaza, gömülü Ekran & Yan Araç Çubuğu, canlı `doctor` Ayarlar) ve QEMU `org.qemu.Display1` (`D-Bus GL` / `DMA-BUF`) köprüsü
- [x] **Faz 3:** Android içi Rust `cosmodroid-guest-agent` (`AF_VSOCK` + Split-APK/OBB kurucu + `pm`/`am`/`wm`/`input`), `GuestClient`, COSMIC bildirim köprüsü ve `cosmodroid app` CLI/UI entegrasyonu
- [x] **Faz 4:** Çok kaynaklı Mağaza Motoru (`Google Play` storefront + `FDFE` `Protobuf` Split-APK/OBB, `F-Droid` API, `.xapk`/`.apkm`/`.apks` çözücü, uyumluluk veritabanı, ikon önbelleği, güncelleme denetimi, Play oturumu), canlı COSMIC Mağaza UI ve otomatik `.desktop` kısayol üretimi
- [x] **Faz 5:** Özel AOSP 15/16 `x86_64` `EROFS` imaj derleme hattı (`image-builder/`, `Ed25519` imzalama, 16 KB sayfa hazırlığı, gerçek `overlayfs` birleştirici, Docker/Podman tarifleri, artımlı güncellemeler), Çevrimdışı All-in-One içe/dışa aktarıcı, `CoW` klonlama/fabrika sıfırlama ve Modüler `microG`/Overlay Yöneticisi
- [x] **Faz 6:** 10-slot Multi-Touch sentezleyicisi, `KeymapperEngine` (WASD, 360° FPS fare kilidi, MOBA skillshot, makro, otomatik profil geçişi), Wayland `pointer-constraints` kontrolcüsü, Linux Gamepad motoru (Dokunmatik Eşleme & Doğal Passthrough), `cosmodroid keymap|gamepad` CLI ve görsel COSMIC Keymapper Editörü
- [x] **Faz 7:** `CrosvmBackend` (`gfxstream`/Venus) + `MultiHypervisorBackend` canlı `QEMU ↔ crosvm` geçişi, Çoklu Örnek Yöneticisi (gruplar, kademeli başlatma, profiller), Eco-Mode (FPS/ses/dondurma), oransal + jitter'lı Multi-Instance Sync, disk anlık görüntüleri (Snapshot), `/proc` canlı telemetri & OOM RAM bütçe koruması, sanal GPS/pil/uçak modu, COSMIC pencere düzenleri ve Tek Uygulama `VirtualDisplay` Pencere Modu
- [x] **Faz 8 (v1.0.0):** Flatpak (+ isteğe bağlı `Image` Runtime Extension), `.deb`, `.rpm`, Arch AUR, taşınabilir All-in-One paketleyici, COSMIC İlk Kurulum Sihirbazı, **GitHub Releases Self-Updater** (`SHA256SUMS` + opsiyonel `Ed25519`), gizlilik maskeli tanı paketi, taşınabilir yedekleme, yerleşik performans kıyaslaması, `bash`/`zsh`/`fish` tamamlamaları ve otomatik `.github/workflows/release.yml` CI hattı

## Lisans

Bu proje **GNU General Public License v3.0 or later (`GPL-3.0-or-later`)** ile lisanslanmıştır. Ayrıntılar için [LICENSE](LICENSE) dosyasına bakın.
