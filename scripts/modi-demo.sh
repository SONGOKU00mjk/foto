#!/bin/sh
# Rofi-compatible sample script mode (modi) for foto.
# ROFI_RETV: 0 = initial, 1 = selection changed (ROFI_INFO), 2 = custom input ($1).
case "${ROFI_RETV:-0}" in
0)
    printf '\000prompt\037Demo\n'
    printf 'Alpha\000icon\037firefox\000info\037alpha\n'
    printf 'Beta\000icon\037foot\000info\037beta\n'
    printf 'Gamma\000icon\037btop\000info\037gamma\n'
    ;;
1)
    printf '\000prompt\037Demo [%s]\n' "${ROFI_INFO:-?}"
    printf '\000keep-selection\037true\n'
    printf 'Alpha\000icon\037firefox\000info\037alpha\n'
    printf 'Beta\000icon\037foot\000info\037beta\n'
    printf 'Gamma\000icon\037btop\000info\037gamma\n'
    ;;
2)
    printf '\000prompt\037Demo result\n'
    printf 'echo:%s\000info\037custom\n' "$1"
    ;;
esac
