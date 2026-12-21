# CosmoDroid

**CosmoDroid**, Linux için **Waydroid (LXC konteyner) tabanlı olmayan**, **KVM donanım sanallaştırması** kullanan, **COSMIC masaüstü temalarına (`libcosmic`) doğal uyumlu** ve yerleşik mağaza/tek tıkla kurulum hedefleyen açık kaynaklı (GPL-3.0) bir Android emülatörüdür.

## Temel Mimari İlkeler

- **Gerçek Sanallaştırma (Waydroid Yok):** KVM + `QEMU 9.2+` (ve ileri fazda `crosvm`) üzerinde `VirtIO-GPU` (`Venus Vulkan` / `gfxstream` / `VirGL`) ile tam izolasyon ve yüksek grafik performansı.
- **COSMIC Native Arayüz:** Rust + `libcosmic` ile COSMIC masaüstü renk, vurgu, köşe yarıçapı ve buzlu cam temalarına anlık canlı uyum (GNOME, KDE ve diğer Wayland masaüstlerinde de bağımsız çalışır).
- **İlk Açılışta İmaj İndirme (`EROFS + CoW`):** Uygulama paketi hafif kalır; ilk açılışta SHA-256 doğrulamalı, salt-okunur `EROFS` Android imajı indirilir. Tüm çoklu örnekler aynı taban imajı paylaşıp yalnızca kendi Copy-on-Write `userdata` katmanını yazar.
- **Sıfır ADB Bağımlılığı (`virtio-vsock`):** Host ile Android içindeki hafif Rust `guest-agent` arasında uzunluk önekli MessagePack RPC protokolü.
- **Açık Kaynak Temizliği:** Repoda hiçbir kapalı kaynak ikili dosya (GApps, `libhoudini`, `libndk_translation`) barındırılmaz; varsayılan katman tamamen açık kaynak AOSP + `microG` olarak kurgulanır.

## Workspace Yapısı

| Crate | Sorumluluk |
| :--- | :--- |
| `cosmodroid-core` | Örnek ayarları, cihaz profilleri, imaj manifesti ve XDG dizin çözümleyici |
| `cosmodroid-proto` | Host <-> Android `virtio-vsock` MessagePack RPC çerçeveleme ve mesaj şemaları |
| `cosmodroid-doctor` | KVM, `vhost-vsock`, RAM, GPU/DRM/Vulkan, QEMU/`crosvm`, COSMIC ve PipeWire teşhis motoru |
| `cosmodroid-hypervisor` | `HypervisorBackend` soyutlaması ve QEMU 9.2+ başlatma argüman oluşturucusu |
| `cosmodroid-image` | İlk açılış imaj yöneticisi kontratı ve akış tabanlı SHA-256 doğrulayıcı |
| `cosmodroid-store` | Çok kaynaklı mağaza kontratı (Play Store Protobuf, F-Droid, yerel APK) ve Split-APK ABI seçici |
| `cosmodroid-input` | COSMIC uyumlu `.ron` Keymapper profil şeması (WASD, FPS fare kilidi, gamepad) |
| `cosmodroid-guest-agent` | Android içinde çalışacak hafif Rust RPC ajanı |
| `cosmodroid-daemon` | Unix-socket üzerinden VM yaşam döngüsü, imaj indirme ve olay akışı orkestratörü (`cosmodroid-daemon`) |
| `cosmodroid-ui` | `libcosmic` 1.0 tabanlı COSMIC native masaüstü uygulaması + QEMU `D-Bus`/`DMA-BUF` ekran köprüsü (`cosmodroid-ui`) |
| `cosmodroid-cli` | `cosmodroid` komut satırı arayüzü (`doctor`, `paths`, `config`, `daemon`, `image`, `instance`, `profiles`, `keymap-template`) |

## Hızlı Başlangıç

```bash
# Sisteminizin KVM, GPU/Vulkan, disk, grup izinleri, QEMU ve COSMIC hazırlığını kontrol edin:
cargo run -p cosmodroid-cli -- doctor

# Makine tarafından okunabilir JSON çıktısı (bug raporları için) veya CI katı modu:
cargo run -p cosmodroid-cli -- doctor --json
cargo run -p cosmodroid-cli -- doctor --strict

# Arka plan orkestratör daemon'unu başlatın (ayrı terminalde):
cargo run -p cosmodroid-daemon
cargo run -p cosmodroid-cli -- daemon status

# COSMIC native masaüstü arayüzünü (libcosmic) başlatın:
cargo run -p cosmodroid-ui

# Android EROFS imajlarını listeleyin, çekin (HTTP + zstd + SHA-256) veya doğrulayın:
cargo run -p cosmodroid-cli -- image list
cargo run -p cosmodroid-cli -- image pull aosp-15-x86_64

# Çoklu Android VM örneği oluşturun, QEMU komutunu önizleyin ve yaşam döngüsünü yönetin:
cargo run -p cosmodroid-cli -- instance create "Main Gaming" --profile asus-rog-phone-9
cargo run -p cosmodroid-cli -- instance dry-run "Main Gaming" --gpu venus
cargo run -p cosmodroid-cli -- instance start "Main Gaming"
cargo run -p cosmodroid-cli -- instance pause "Main Gaming"
cargo run -p cosmodroid-cli -- instance stop "Main Gaming"

# Tüm workspace testlerini ve linter kontrollerini çalıştırın (veya `just check`):
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

## Yol Haritası Durumu

- [x] **Faz 0:** Cargo monorepo iskeleti, paylaşılan modeller, `vsock` & daemon RPC protokolleri, `cosmodroid doctor` teşhis motoru ve CI hattı
- [x] **Faz 1:** Gerçek `QemuBackend` + `QMP` kontrol istemcisi, `qemu-img` `CoW` disk yöneticisi, HTTP/`zstd`/SHA-256 ilk açılış imaj indiricisi ve `cosmodroid-daemon` orkestratörü
- [x] **Faz 2:** `libcosmic` 1.0 COSMIC native arayüzü (canlı tema/buzlu cam, Kütüphane, Mağaza, gömülü Ekran & Yan Araç Çubuğu, canlı `doctor` Ayarlar) ve QEMU `org.qemu.Display1` (`D-Bus GL` / `DMA-BUF`) köprüsü
- [ ] **Faz 3:** Android içi Rust `guest-agent` ve `virtio-vsock` entegrasyonu
- [ ] **Faz 4:** Google Play Protobuf API, F-Droid ve tek tıkla Split-APK/OBB kurulumu
- [ ] **Faz 5:** Özel AOSP x86_64 `EROFS` imaj derleme hattı ve ilk açılış indiricisi
- [ ] **Faz 6:** Keymapper görsel editörü, Wayland FPS fare kilidi ve Gamepad desteği
- [ ] **Faz 7:** Çoklu Örnek Yöneticisi, Eco-Mode, Tek Uygulama Pencere Modu ve `crosvm` arka ucu
- [ ] **Faz 8:** Flatpak / `.deb` / `.rpm` / AUR paketleme ve v1.0 yayını

## Lisans

Bu proje **GNU General Public License v3.0 or later (`GPL-3.0-or-later`)** ile lisanslanmıştır. Ayrıntılar için [LICENSE](LICENSE) dosyasına bakın.
