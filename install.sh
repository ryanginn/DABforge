#!/bin/sh
# DABforge for Linux, installed as a service.
#
#   curl -fsSL https://raw.githubusercontent.com/techkrzysiek/dabforge/main/install.sh | sudo sh
#
# Run it again to repair or move to the latest version; the config stays.
#   ... | sudo sh -s -- --bridge      only the bridge for a transmitter site (dabforge-bridge)
#   ... | sudo sh -s -- --version 0.2.0   that version instead of the latest
#   ... | sudo sh -s -- --uninstall   remove the program and the service, keep the config
#   ... | sudo sh -s -- --purge       remove everything, the config too
#   ... | sudo sh -s -- --no-verify   install with an openssl too old to check the signature
#
# What it does: checks the system (64-bit Linux with systemd, a C library new enough),
# downloads the release (the signature of its manifest and the checksum of the program
# checked), puts the program in /opt/dabforge for the system user "dabforge", writes a
# first config with an administrator's password into /var/lib/dabforge and starts a
# systemd service. The program says in its web UI when a newer version is out; it
# installs one when you ask for it there (a restart interrupts the muxes for a few
# seconds), or run this script again.

set -eu

REPO=techkrzysiek/dabforge
DIR=/opt/dabforge
DATA=/var/lib/dabforge
SVC=dabforge
PORT=9090
# the key release manifests are signed with (KEY in crates/dabforge/src/update.rs)
PUBKEY='-----BEGIN PUBLIC KEY-----
MCowBQYDK2VwAyEAbc2UBzUiJt8QRysMj0n1IgXFzQtMkfRMVaoYJgk6heE=
-----END PUBLIC KEY-----'

say() { printf '%s\n' "$*"; }
step() { printf '\n==> %s\n' "$*"; }
warn() { printf 'WARNING: %s\n' "$*" >&2; }
die() { printf '\nERROR: %s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }
# a command as the service's user
as_svc() { if have runuser; then runuser -u $SVC -- "$@"; else su -s /bin/sh $SVC -c "$*"; fi; }

ACTION=install
WHAT=dabforge
VERIFY=1
WANT=
while [ $# -gt 0 ]; do
    case "$1" in
        --bridge) WHAT=dabforge-bridge ;;
        --uninstall) ACTION=uninstall ;;
        --purge) ACTION=purge ;;
        --no-verify) VERIFY=0 ;;
        --version) WANT=${2:-}; shift ;;
        -h | --help) sed -n '2,19p' "$0" 2>/dev/null || true; exit 0 ;;
        *) die "unknown option $1" ;;
    esac
    shift
done
UNIT=$WHAT

# ---------------------------------------------------------------- the system

[ "$(uname -s)" = Linux ] || die "DABforge runs on Linux (this is $(uname -s)). Elsewhere: the Docker image."
[ "$(id -u)" = 0 ] || die "run it as root: ... | sudo sh   (or su -c 'sh install.sh')"
case "$(uname -m)" in
    x86_64 | amd64) ARCH=x86_64 ;;
    aarch64 | arm64) ARCH=aarch64 ;;
    *) die "no build for $(uname -m): DABforge is built for x86_64 and aarch64" ;;
esac
# (a 64-bit kernel under a 32-bit system)
[ "$(getconf LONG_BIT 2>/dev/null || echo 64)" = 64 ] || die "this system is 32-bit (on a 64-bit kernel): DABforge needs a 64-bit system"
have systemctl && [ -d /run/systemd/system ] || die "no systemd here: use the Docker image, or start $DIR/$WHAT yourself"

# ---------------------------------------------------------------- removing

if [ "$ACTION" != install ]; then
    step "Removing $WHAT"
    for u in dabforge dabforge-bridge; do
        [ "$ACTION" = purge ] || [ "$u" = "$UNIT" ] || continue
        systemctl disable --now "$u" >/dev/null 2>&1 || true
        rm -f "/etc/systemd/system/$u.service"
    done
    systemctl daemon-reload
    if [ "$ACTION" = purge ]; then
        rm -rf "$DIR" "$DATA" /etc/dabforge-bridge.env
        if id $SVC >/dev/null 2>&1; then userdel $SVC >/dev/null 2>&1 || true; fi
        say "DABforge is gone, with its config."
    else
        rm -f "$DIR/$WHAT" "$DIR/$WHAT.old"
        [ "$WHAT" != dabforge ] || rm -f "$DIR/odr-dabmux" "$DIR/odr-dabmux.old"
        say "$WHAT is removed. The config stays in $DATA (--purge removes it too)."
    fi
    exit 0
fi

# ---------------------------------------------------------------- download

fetch() { # fetch <url> <file>
    if have curl; then curl -fsSL --retry 3 -o "$2" "$1"; elif have wget; then wget -q -O "$2" "$1"; else die "neither curl nor wget is installed"; fi
}
have gzip || die "gzip is not installed"
have sha256sum || die "sha256sum is not installed (coreutils)"
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
if [ -n "$WANT" ]; then
    BASE=https://github.com/$REPO/releases/download/v${WANT#v}
else
    BASE=https://github.com/$REPO/releases/latest/download
fi
step "Downloading DABforge"
fetch "$BASE/latest.json" "$TMP/latest.json" || die "cannot download $BASE/latest.json (no internet, or no such version)"
# The manifest names the program and its checksum: without a good signature of the
# release key nothing is installed, as the program's own updates do (one who could
# swap the files of a release could also leave the signature out).
fetch "$BASE/latest.json.sig" "$TMP/latest.json.sig" 2>/dev/null ||
    die "the release manifest has no signature ($BASE/latest.json.sig): nothing installed"
printf '%s\n' "$PUBKEY" > "$TMP/key.pem"
if have openssl && openssl pkeyutl -verify -pubin -inkey "$TMP/key.pem" -rawin -in "$TMP/latest.json" -sigfile "$TMP/latest.json.sig" >/dev/null 2>&1; then
    say "Manifest signature: good"
elif have openssl && openssl pkeyutl -help 2>&1 | grep -q -- -rawin; then
    die "the release manifest is not signed with the release key: nothing installed"
elif [ "$VERIFY" = 0 ]; then
    warn "no openssl 3 here to check the signature: installing on the checksum alone (--no-verify)"
else
    die "openssl 3 is needed to check the signature of the release: install it, or run with --no-verify"
fi
flat=$(tr -d '\n\r' < "$TMP/latest.json")
NEW=$(printf '%s' "$flat" | sed -n 's/.*"version"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p')
GLIBC=$(printf '%s' "$flat" | sed -n 's/.*"glibc"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p')
entry=$(printf '%s' "$flat" | sed -n "s/.*\"$WHAT-linux-$ARCH\"[[:space:]]*:[[:space:]]*{\([^}]*\)}.*/\1/p")
URL=$(printf '%s' "$entry" | sed -n 's/.*"url"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p')
SHA=$(printf '%s' "$entry" | sed -n 's/.*"sha256"[[:space:]]*:[[:space:]]*"\([0-9a-f]*\)".*/\1/p')
[ -n "$URL" ] && [ -n "$SHA" ] || die "version $NEW has no $WHAT for linux-$ARCH"
case "$URL" in https://github.com/$REPO/*) ;; *) die "unexpected address of the program: $URL" ;; esac
# the C library the program was built against
if [ -n "$GLIBC" ]; then
    HAVE=$(getconf GNU_LIBC_VERSION 2>/dev/null | cut -d' ' -f2 || true)
    [ -n "$HAVE" ] || die "this system has no GNU C library (musl?): use the Docker image"
    older=$(printf '%s\n%s\n' "$HAVE" "$GLIBC" | sort -V | head -1)
    [ "$older" = "$GLIBC" ] || die "this system's C library is $HAVE, DABforge $NEW needs $GLIBC or newer (Debian 12, Ubuntu 24.04 and later): use the Docker image here"
fi
say "DABforge $NEW for linux-$ARCH"
fetch "$URL" "$TMP/program.gz" || die "cannot download $URL"
[ "$(sha256sum "$TMP/program.gz" | cut -d' ' -f1)" = "$SHA" ] || die "the checksum of the program does not match: nothing installed"
gzip -dc "$TMP/program.gz" > "$TMP/program" || die "the download does not unpack"

# ---------------------------------------------------------------- install

step "Installing in $DIR"
if ! id $SVC >/dev/null 2>&1; then
    nologin=$(command -v nologin || echo /bin/false)
    useradd --system --user-group --home-dir "$DATA" --no-create-home --shell "$nologin" $SVC
fi
# The service's user owns the folder of the program (it replaces its own file when it
# updates) and its data. The program is moved in anew, never written through a link.
mkdir -p "$DIR" "$DATA"
[ ! -L "$DIR" ] && [ ! -L "$DATA" ] || die "$DIR or $DATA is a link: refusing to install through it"
rm -f "$DIR/$WHAT.new"
install -m 0755 "$TMP/program" "$DIR/$WHAT.new"
mv -f "$DIR/$WHAT.new" "$DIR/$WHAT"
chown -h $SVC:$SVC "$DIR" "$DIR/$WHAT" "$DATA"
chmod 0750 "$DATA"

if [ "$WHAT" = dabforge ]; then
    # ODR-DabMux, the multiplexer DABforge runs its muxes with: a program of its own beside it,
    # with two libraries of the system. Without it DABforge's own multiplexer runs the muxes.
    entry=$(printf '%s' "$flat" | sed -n "s/.*\"odr-dabmux-linux-$ARCH\"[[:space:]]*:[[:space:]]*{\([^}]*\)}.*/\1/p")
    OURL=$(printf '%s' "$entry" | sed -n 's/.*"url"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p')
    OSHA=$(printf '%s' "$entry" | sed -n 's/.*"sha256"[[:space:]]*:[[:space:]]*"\([0-9a-f]*\)".*/\1/p')
    if [ -n "$OURL" ] && [ -n "$OSHA" ]; then
        case "$OURL" in https://github.com/$REPO/*) ;; *) die "unexpected address of ODR-DabMux: $OURL" ;; esac
        step "ODR-DabMux"
        if have apt-get; then
            apt-get update -qq >/dev/null 2>&1 || true
            apt-get install -y -qq libzmq5 >/dev/null 2>&1 || warn "libzmq5 could not be installed"
            apt-get install -y -qq libcurl4t64 >/dev/null 2>&1 || apt-get install -y -qq libcurl4 >/dev/null 2>&1 || warn "libcurl4 could not be installed"
        else
            warn "no apt-get here: install libzmq5 and libcurl4 for ODR-DabMux yourself"
        fi
        fetch "$OURL" "$TMP/odr.gz" || die "cannot download $OURL"
        [ "$(sha256sum "$TMP/odr.gz" | cut -d' ' -f1)" = "$OSHA" ] || die "the checksum of ODR-DabMux does not match: nothing more installed"
        gzip -dc "$TMP/odr.gz" > "$TMP/odr" || die "the download of ODR-DabMux does not unpack"
        rm -f "$DIR/odr-dabmux.new"
        install -m 0755 "$TMP/odr" "$DIR/odr-dabmux.new"
        mv -f "$DIR/odr-dabmux.new" "$DIR/odr-dabmux"
        chown -h $SVC:$SVC "$DIR/odr-dabmux"
        if "$DIR/odr-dabmux" --version >/dev/null 2>&1; then
            say "ODR-DabMux $("$DIR/odr-dabmux" --version 2>/dev/null) makes the muxes"
        else
            warn "ODR-DabMux does not start here (a library missing?): DABforge's own multiplexer makes the muxes"
        fi
    fi
fi

if [ "$WHAT" = dabforge ]; then
    FIRST=
    if [ ! -e "$DATA/dabforge.toml" ]; then
        # a first config: the web UI and an administrator; the password is shown once, below
        FIRST=$(as_svc "$DIR/dabforge" init "$DATA/dabforge.toml" --listen "0.0.0.0:$PORT" 2>&1) || die "the first config could not be written: $FIRST"
        chmod 0640 "$DATA/dabforge.toml"
    fi
    cat > /etc/systemd/system/dabforge.service <<EOF
# DABforge (install.sh). The program updates itself in $DIR when asked to in its
# web UI and starts the new version in its own place.
[Unit]
Description=DABforge, DAB+ multiplexer
After=network-online.target
Wants=network-online.target

[Service]
User=$SVC
Group=$SVC
WorkingDirectory=$DATA
ExecStart=$DIR/dabforge run $DATA/dabforge.toml
Restart=always
RestartSec=2
# the web UI or an output on a port below 1024, when the config asks for one
AmbientCapabilities=CAP_NET_BIND_SERVICE
NoNewPrivileges=true
ProtectSystem=full
ProtectHome=true
PrivateTmp=true
LimitNOFILE=65536

[Install]
WantedBy=multi-user.target
EOF
else
    if [ ! -e /etc/dabforge-bridge.env ]; then
        cat > /etc/dabforge-bridge.env <<EOF
# The bridge at a transmitter (see docs/BRIDGE.md). After a change: systemctl restart dabforge-bridge
# where the multiplex comes from: udp://:9000, udp://@239.1.2.3:9000 or tcp://host:9000
BRIDGE_EDI=udp://:9000
# where the modulator connects: the address of the card it is on
BRIDGE_ZMQ=0.0.0.0:9100
# milliseconds of the multiplex kept here
BRIDGE_BUFFER_MS=3000
# the status page
BRIDGE_STATUS=0.0.0.0:9101
EOF
    fi
    cat > /etc/systemd/system/dabforge-bridge.service <<EOF
# DABforge bridge (install.sh): EDI in, ETI over ZeroMQ out. Settings: /etc/dabforge-bridge.env
[Unit]
Description=DABforge bridge, EDI to ZeroMQ
After=network-online.target
Wants=network-online.target

[Service]
User=$SVC
Group=$SVC
EnvironmentFile=/etc/dabforge-bridge.env
ExecStart=$DIR/dabforge-bridge
Restart=always
RestartSec=2
NoNewPrivileges=true
ProtectSystem=full
ProtectHome=true
PrivateTmp=true

[Install]
WantedBy=multi-user.target
EOF
fi
systemctl daemon-reload
systemctl enable "$UNIT" >/dev/null 2>&1
systemctl restart "$UNIT"

# ---------------------------------------------------------------- done

sleep 2
systemctl is-active --quiet "$UNIT" || die "the service did not start: journalctl -u $UNIT -n 50"
ADDR=$(hostname -I 2>/dev/null | cut -d' ' -f1)
[ -n "$ADDR" ] || ADDR=localhost
step "DABforge $NEW is running"
if [ "$WHAT" = dabforge ]; then
    say "Web UI:   http://$ADDR:$PORT/"
    if [ -n "${FIRST:-}" ]; then
        say ""
        printf '%s\n' "$FIRST" | sed -n '2,$p'
    fi
    say ""
    say "Config:   $DATA/dabforge.toml (the web UI edits it)"
    say "Log:      journalctl -u dabforge -f"
    if ! command -v chromium-headless-shell >/dev/null 2>&1 && ! command -v chromium >/dev/null 2>&1; then
        say "Looks:    slide looks made of a web page ($DATA/looks) need Chromium: apt install chromium-headless-shell"
    fi
else
    say "Status:   http://$ADDR:9101/"
    say "Settings: /etc/dabforge-bridge.env, then systemctl restart dabforge-bridge"
    say "Log:      journalctl -u dabforge-bridge -f"
fi
