# CosmoDroid AOSP 15/16 x86_64 Product Definition
# Strips cellular/telephony bloat, enables desktop freeform windows & high-FPS SurfaceFlinger,
# and embeds the Rust cosmodroid-guest-agent (virtio-vsock port 5500).

$(call inherit-product, $(SRC_TARGET_DIR)/product/core_64_bit_only.mk)
$(call inherit-product, $(SRC_TARGET_DIR)/product/aosp_base.mk)

PRODUCT_NAME := cosmodroid_x86_64
PRODUCT_DEVICE := cosmodroid_x86_64
PRODUCT_BRAND := CosmoDroid
PRODUCT_MODEL := CosmoDroid VirtIO x86_64
PRODUCT_MANUFACTURER := CosmoDroid
PRODUCT_CHARACTERISTICS := tablet,nosdcard

# Desktop freeform windowing & multi-display support (for Phase 7 Single-App Window Mode)
PRODUCT_COPY_FILES += \
    frameworks/native/data/etc/android.software.freeform_window_management.xml:$(TARGET_COPY_OUT_VENDOR)/etc/permissions/android.software.freeform_window_management.xml \
    frameworks/native/data/etc/android.software.vulkan.deqp.level-2024-03-01.xml:$(TARGET_COPY_OUT_VENDOR)/etc/permissions/android.software.vulkan.deqp.level.xml \
    frameworks/native/data/etc/android.hardware.vulkan.version-1_3.xml:$(TARGET_COPY_OUT_VENDOR)/etc/permissions/android.hardware.vulkan.version.xml \
    $(LOCAL_PATH)/fstab.cosmodroid:$(TARGET_COPY_OUT_VENDOR)/etc/fstab.cosmodroid \
    $(LOCAL_PATH)/init.cosmodroid.rc:$(TARGET_COPY_OUT_VENDOR)/etc/init/init.cosmodroid.rc \
    $(LOCAL_PATH)/scripts/cosmodroid-mount-overlays.sh:$(TARGET_COPY_OUT_VENDOR)/bin/cosmodroid-mount-overlays.sh

# Embed static Rust guest agent (built from crates/cosmodroid-guest-agent)
PRODUCT_COPY_FILES += \
    $(LOCAL_PATH)/prebuilt/cosmodroid-guest-agent:$(TARGET_COPY_OUT_VENDOR)/bin/cosmodroid-guest-agent

# High-refresh-rate desktop rendering & VirtIO defaults
PRODUCT_VENDOR_PROPERTIES += \
    debug.sf.enable_gl_backpressure=1 \
    ro.surface_flinger.use_content_detection_for_refresh_rate=false \
    ro.surface_flinger.set_idle_timer_ms=0 \
    ro.hardware.vulkan=virtio \
    ro.hardware.egl=mesa \
    persist.sys.fflag.override.settings_enable_monitor_phantom_procs=false \
    ro.adb.secure=0
