#!/bin/sh
# Stand-in for the Bitwarden CLI with made-up data. Used by the tests and the demo.
# Edits are kept in FAKE_BW_DIR (delete it to start over). FAKE_BW_EXTRA=1 adds
# logins that match the sample accounts in a QR export, for trying out saving.
dir="${FAKE_BW_DIR:-${TMPDIR:-/tmp}/authizi-fake-bw}"

# add ID NAME USERNAME TOTP_JSON
add() {
  [ -f "$dir/$1.json" ] || printf '{"id":"%s","revisionDate":"r1","type":1,"name":"%s","fields":[],"login":{"username":"%s","totp":%s,"password":"made-up","uris":[]}}' \
    "$1" "$2" "$3" "$4" > "$dir/$1.json"
}

seed() {
  mkdir -p "$dir"
  add 1 "Example Mail" someone@example.com '"JBSWY3DPEHPK3PXP"'
  add 2 "Example Bank" someone '"otpauth://totp/Bank?secret=GEZDGNBVGY3TQOJQ&digits=8&period=60"'
  add 3 "Broken Entry" "" '"not a key!"'
  add 4 "No 2FA Here" someone null
  if [ -n "$FAKE_BW_EXTRA" ]; then
    add 5 Test1 test1@example1.com null
    add 6 "Test2 work" test2@example2.com null
    add 7 "Test2 home" me@home.example null
    add 8 Test3 test3@example3.com '"GEZDGNBVGY3TQOJQ"'
  fi
}

case "$1" in
  unlock)
    if [ "$3" = "--passwordenv" ] && [ "$AUTHIZI_PASSWORD" != demo ]; then
      echo "Invalid master password." >&2
      exit 1
    fi
    printf fake-session
    exit ;;
  lock)
    mkdir -p "$dir" && echo locked >> "$dir/locks"
    exit ;;
esac
[ "$BW_SESSION" = fake-session ] || exit 1
seed

case "$1" in
  list)
    separator='['
    for file in "$dir"/*.json; do
      printf '%s' "$separator"
      cat "$file"
      separator=,
    done
    printf ']' ;;
  get) cat "$dir/$3.json" ;;
  edit) base64 -d > "$dir/$3.json" && cat "$dir/$3.json" ;;
  create)
    id="new-$$"
    base64 -d | sed "s/^{/{\"id\":\"$id\",\"revisionDate\":\"r1\",/" > "$dir/$id.json" && cat "$dir/$id.json" ;;
esac
