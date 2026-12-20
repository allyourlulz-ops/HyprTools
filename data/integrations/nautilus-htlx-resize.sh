#!/bin/sh
# Nautilus / Nemo / Caja script: resize the selected images with HTLX.
#
# Install as executable in one of:
#   ~/.local/share/nautilus/scripts/HTLX Resize Images
#   ~/.local/share/nemo/scripts/HTLX Resize Images
set -eu

# The file list arrives either in the environment (Nautilus) or on stdin.
if [ "${NAUTILUS_SCRIPT_SELECTED_FILE_PATHS:-}" != "" ]; then
    # shellcheck disable=SC2016
    printf '%s\n' "$NAUTILUS_SCRIPT_SELECTED_FILE_PATHS" | while IFS= read -r path; do
        [ -n "$path" ] && set -- "$@" "$path"
    done
elif [ "${1:-}" = "" ]; then
    # shellcheck disable=SC2046
    set -- $(cat)
fi

if [ "$#" -eq 0 ]; then
    echo "No files selected" >&2
    exit 1
fi

size=$(zenity --entry \
    --title="Resize images" \
    --text="Width, height or percent (for example 1600, 1600x900, 50%)" \
    --entry-text="50%") || exit 0

[ -n "$size" ] || exit 0

case "$size" in
    *%*) htlx image-resizer -p "${size%%%}" "$@" ;;
    *x*) htlx image-resizer -w "${size%%x*}" -h "${size##*x}" "$@" ;;
    *)   htlx image-resizer -w "$size" "$@" ;;
esac
