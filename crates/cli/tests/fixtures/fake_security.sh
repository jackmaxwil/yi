#!/bin/sh
# Stands in for macOS's `security` and is as strict: a value on the command line, an add with no
# account, a line past 4095 bytes and a name that is there are each refused, and so is an item only
# another program may read, since the tool would ask the person at every read of it. One value, in $HOME/kept,
# under whatever name; a read prints it as macOS does, one that is not plain ASCII as bare hex.
no() { echo "security: $1" >&2; exit "$2"; }
echo "$1" >> "$HOME/security.calls"
[ -e "$HOME/locked" ] && no "the keychain is locked" 51
if [ -e "$HOME/asks" ]; then : > "$HOME/asked"; fi
waited=0
while [ -e "$HOME/asks" ] && [ $waited -lt 2400 ]; do sleep 0.05; waited=$((waited + 1)); done
if [ "$*" = "find-generic-password -s $3 -w" ]; then
    if [ -e "$HOME/slow" ]; then
        mkdir "$HOME/reading" 2>/dev/null || : > "$HOME/two"
        sleep 0.1
        rmdir "$HOME/reading" 2>/dev/null
    fi
    [ -e "$HOME/no-keychain" ] && no "SecKeychainSearchCopyNext: A default keychain could not be found." 50
    [ -e "$HOME/denied" ] && no "SecKeychainSearchCopyNext: User canceled the operation." 128
    [ -e "$HOME/kept" ] || no "SecKeychainSearchCopyNext: The specified item could not be found in the keychain." 44
    exec python3 -c 'import os; v = open(os.environ["HOME"] + "/kept", "rb").read(); print(v.decode() if all(31 < b < 127 for b in v) else v.hex())'
fi
[ "$*" = -i ] || no "The specified item could not be found in the keychain." 44
IFS= read -r line || no "no whole line" 1
[ "$(printf '%s' "$line" | wc -c)" -lt 4095 ] || no "$line: returned 1" 1
case "$line" in
    *" -T "*) no "the tool itself may not read this item" 2 ;;
    "add-generic-password -a yi -s yi.secret."*" -X "*) hex=1 ;;
    "add-generic-password -a yi -s yi.secret."*" -w "*) hex= ;;
    *) no "Usage: add-generic-password [-a account] [-s service] [-w password]" 2 ;;
esac
[ -e "$HOME/kept" ] && no "SecKeychainItemCreateFromContent (<default>): The specified item already exists in the keychain." 45
[ "$hex" ] || { printf '%s' "${line##* }" > "$HOME/kept"; exit 0; }
python3 -c 'import sys; sys.stdout.buffer.write(bytes.fromhex(sys.argv[1]))' "${line##* }" > "$HOME/kept"
