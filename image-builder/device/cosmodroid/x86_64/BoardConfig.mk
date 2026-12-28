# CosmoDroid AOSP 15/16 x86_64 VirtIO Board Configuration
# License: GPL-3.0-or-later (Zero proprietary binaries; modular EROFS overlays)

TARGET_ARCH := x86_64
TARGET_ARCH_VARIANT := x86_64
TARGET_CPU_ABI := x86_64
TARGET_CPU_ABI_LIST := x86_64,x86
TARGET_2ND_ARCH := x86
TARGET_2ND_CPU_ABI := x86

# 16 KB ELF / memory page alignment readiness for API 35+ Google Play compliance
PRODUCT_MAX_PAGE_SIZE_SUPPORTED := 16384
PRODUCT_NO_BIONIC_PAGE_SIZE_MACRO := true

# Read-only EROFS base partitions shared across all CosmoDroid instances
BOARD_SYSTEMIMAGE_FILE_SYSTEM_TYPE := erofs
BOARD_VENDORIMAGE_FILE_SYSTEM_TYPE := erofs
BOARD_EROFS_COMPRESSOR := lz4hc,9
BOARD_EROFS_PCLUSTER_SIZE := 262144

# Per-instance Copy-on-Write userdata disk (backed by qcow2 with discard=unmap)
BOARD_USERDATAIMAGE_FILE_SYSTEM_TYPE := f2fs
TARGET_USERIMAGES_USE_F2FS := true
TARGET_USERIMAGES_USE_EXT4 := true

# VirtIO-GPU Vulkan (Venus) / gfxstream / VirGL graphics stack
TARGET_USES_VULKAN := true
BOARD_USE_DRM_HWCOMPOSER := true
BOARD_GPU_DRIVERS := virtio_gpu
BOARD_MESA3D_USES_MESON_BUILD := true
BOARD_MESA3D_GALLIUM_DRIVERS := virgl swrast
BOARD_MESA3D_VULKAN_DRIVERS := virtio swrast

# Direct-boot KVM guest kernel (no bootloader/ISO installer required)
BOARD_INCLUDE_RECOVERY_DTBO := false
TARGET_NO_BOOTLOADER := true
TARGET_NO_RECOVERY := true
BOARD_KERNEL_CMDLINE := console=ttyS0 androidboot.hardware=cosmodroid
