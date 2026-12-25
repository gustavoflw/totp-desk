#!/bin/sh
# Stand-in for the Bitwarden CLI with made-up data. Used by the tests and the demo.
case "$1" in
  unlock)
    if [ "$3" = "--passwordenv" ] && [ "$TOTP_DESK_PASSWORD" != demo ]; then
      echo "Invalid master password." >&2
      exit 1
    fi
    printf fake-session ;;
  list)
    [ "$BW_SESSION" = fake-session ] || exit 1
    cat <<'JSON'
[{"name":"Example Mail","login":{"username":"someone@example.com","totp":"JBSWY3DPEHPK3PXP","password":"made-up"}},
 {"name":"Example Bank","login":{"username":"someone","totp":"otpauth://totp/Bank?secret=GEZDGNBVGY3TQOJQ&digits=8&period=60"}},
 {"name":"Broken Entry","login":{"username":"","totp":"not a key!"}},
 {"name":"No 2FA Here","login":{"username":"someone","totp":null}}]
JSON
    ;;
esac
