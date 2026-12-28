#!/vendor/bin/sh
# CosmoDroid Guest Boot Helper:
# 1. Mounts attached read-only EROFS overlay drives (/dev/block/vdd..vdk)
# 2. Merges overlay subdirectories onto /system and /vendor via read-only overlayfs
# 3. Applies host-provided DeviceProfile & display properties from /proc/cmdline

set -eu

OVERLAY_ROOT="/mnt/cosmodroid/overlays"
mkdir -p "${OVERLAY_ROOT}"

MOUNTED_OVERLAYS=""
idx=0
for dev in /dev/block/vdd /dev/block/vde /dev/block/vdf /dev/block/vdg \
           /dev/block/vdh /dev/block/vdi /dev/block/vdj /dev/block/vdk; do
    if [ -b "${dev}" ]; then
        mnt="${OVERLAY_ROOT}/slot_${idx}"
        mkdir -p "${mnt}"
        if mount -t erofs -o ro "${dev}" "${mnt}" 2>/dev/null; then
            if [ -z "${MOUNTED_OVERLAYS}" ]; then
                MOUNTED_OVERLAYS="${mnt}"
            else
                MOUNTED_OVERLAYS="${MOUNTED_OVERLAYS} ${mnt}"
            fi
            idx=$((idx + 1))
        fi
    fi
done

merge_readonly_overlay_dir() {
    rel_path="$1"
    target_dir="/${rel_path}"
    [ -d "${target_dir}" ] || return 0

    lowers=""
    for ovl in ${MOUNTED_OVERLAYS}; do
        candidate="${ovl}/${rel_path}"
        if [ -d "${candidate}" ]; then
            if [ -z "${lowers}" ]; then
                lowers="${candidate}"
            else
                lowers="${lowers}:${candidate}"
            fi
        fi
    done

    if [ -n "${lowers}" ]; then
        mount -t overlay overlay -o "ro,lowerdir=${lowers}:${target_dir}" "${target_dir}" || true
    fi
}

if [ -n "${MOUNTED_OVERLAYS}" ]; then
    merge_readonly_overlay_dir "system/priv-app"
    merge_readonly_overlay_dir "system/app"
    merge_readonly_overlay_dir "system/etc/permissions"
    merge_readonly_overlay_dir "system/etc/sysconfig"
    merge_readonly_overlay_dir "vendor/lib64"
    merge_readonly_overlay_dir "vendor/lib"
    merge_readonly_overlay_dir "vendor/bin"
    merge_readonly_overlay_dir "vendor/etc/permissions"
fi

# Parse kernel cmdline tokens injected by cosmodroid-hypervisor
apply_prop() {
    prop_name="$1"
    prop_val="$2"
    [ -n "${prop_val}" ] || return 0
    if command -v setprop >/dev/null 2>&1; then
        setprop "${prop_name}" "${prop_val}" || true
    fi
}

if [ -r /proc/cmdline ]; then
    for token in $(cat /proc/cmdline); do
        case "${token}" in
            cosmodroid.brand=*)
                val="${token#cosmodroid.brand=}"
                apply_prop "persist.cosmodroid.brand" "${val}"
                apply_prop "ro.product.vendor.brand" "${val}"
                ;;
            cosmodroid.model=*)
                val="$(printf '%s' "${token#cosmodroid.model=}" | tr '_' ' ')"
                apply_prop "persist.cosmodroid.model" "${val}"
                apply_prop "ro.product.vendor.model" "${val}"
                ;;
            cosmodroid.manufacturer=*)
                val="$(printf '%s' "${token#cosmodroid.manufacturer=}" | tr '_' ' ')"
                apply_prop "persist.cosmodroid.manufacturer" "${val}"
                apply_prop "ro.product.vendor.manufacturer" "${val}"
                ;;
            cosmodroid.device=*)
                val="${token#cosmodroid.device=}"
                apply_prop "persist.cosmodroid.device" "${val}"
                apply_prop "ro.product.vendor.device" "${val}"
                ;;
            cosmodroid.dpi=*)
                val="${token#cosmodroid.dpi=}"
                apply_prop "ro.sf.lcd_density" "${val}"
                ;;
            cosmodroid.refresh_hz=*)
                val="${token#cosmodroid.refresh_hz=}"
                apply_prop "persist.cosmodroid.refresh_hz" "${val}"
                ;;
            androidboot.cosmodroid.overlays=*)
                val="${token#androidboot.cosmodroid.overlays=}"
                apply_prop "persist.cosmodroid.overlays" "${val}"
                ;;
        esac
    done
fi
