#!/bin/sh
# DABforge built from source, with the modified ODR-DabMux of this repository (and, if asked, the
# modified ODR-DabMod), installed as a systemd service and ready to go.
#
#   curl -fsSL https://raw.githubusercontent.com/ryanginn/DABforge/main/install-source.sh | sudo sh
#   sudo sh install-source.sh                    from a checkout: builds what is in it
#
# Options (after "sh -s --" when piped):
#   --repo URL          the git repository to build (default: https://github.com/ryanginn/DABforge)
#   --branch NAME       its branch (default: main)
#   --src DIR           build this checkout instead of cloning (default: the folder of this
#                       script when it lies in a checkout)
#   --port N            port of the web UI (default 9090)
#   --with-dabmod       also build ODR-DabMod (the modulator, with SoapySDR) into /usr/local/bin
#   --with-chromium     also install Chromium, for slide looks made of a web page
#   --mux-conf FILE     on the first install: take in an existing ODR-DabMux config ...
#   --compose FILE        ... with the docker-compose file of its encoders
#   --supervisor FILE         (or the Supervisor .conf that runs them),
#   --si-xml FILE         ... and the SI.xml of its programme guide (ODR-SPI-Generator)
#   --mux-id ID         the id the imported mux gets (default: main)
#   --uninstall         remove the program and the service, keep the config
#
# What it does: installs the build tools (apt), Rust (rustup) and Node.js when they are missing or
# too old, builds ODR-DabMux from odr-dabmux/, the web UI and DABforge, puts them in /opt/dabforge
# for the system user "dabforge", writes a first config with an administrator's password into
# /var/lib/dabforge (taking in an old setup if given) and starts the service. Run it again to
# update: the config stays. The update button of the web UI is off for a build from source.

set -eu

REPO=https://github.com/ryanginn/DABforge
BRANCH=main
SRC=
PORT=9090
DABMOD=
CHROMIUM=
MUXCONF=
COMPOSE=
SIXML=
MUXID=main
UNINSTALL=
DIR=/opt/dabforge
DATA=/var/lib/dabforge
SVC=dabforge
BUILD=/var/cache/dabforge-build
NODE_VERSION=22.12.0

say() { printf '%s\n' "$*"; }
step() { printf '\n==> %s\n' "$*"; }
warn() { printf 'WARNING: %s\n' "$*" >&2; }
die() { printf '\nERROR: %s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }
abspath() { case "$1" in /*) printf '%s' "$1" ;; *) printf '%s/%s' "$(pwd)" "$1" ;; esac; }

while [ $# -gt 0 ]; do
    case "$1" in
        --repo) REPO=$2; shift ;;
        --branch) BRANCH=$2; shift ;;
        --src) SRC=$(abspath "$2"); shift ;;
        --port) PORT=$2; shift ;;
        --with-dabmod) DABMOD=1 ;;
        --with-chromium) CHROMIUM=1 ;;
        --mux-conf) MUXCONF=$(abspath "$2"); shift ;;
        --compose|--supervisor) COMPOSE=$(abspath "$2"); shift ;;
        --si-xml) SIXML=$(abspath "$2"); shift ;;
        --mux-id) MUXID=$2; shift ;;
        --uninstall) UNINSTALL=1 ;;
        -h|--help) sed -n '2,28p' "$0" 2>/dev/null || true; exit 0 ;;
        *) die "unknown option: $1 (see --help)" ;;
    esac
    shift
done

[ "$(id -u)" = 0 ] || die "run it as root (sudo)"
[ "$(uname -s)" = Linux ] || die "Linux only"
have systemctl || die "systemd is needed"
have apt-get || die "this script installs with apt-get (Debian, Ubuntu, Raspberry Pi OS)"

if [ -n "$UNINSTALL" ]; then
    step "Removing DABforge (the config in $DATA stays)"
    systemctl disable --now dabforge >/dev/null 2>&1 || true
    rm -f /etc/systemd/system/dabforge.service
    systemctl daemon-reload
    rm -rf "$DIR"
    say "Removed. The config and media are still in $DATA."
    exit 0
fi

# ---------------------------------------------------------------- tools

step "Build tools"
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq build-essential automake autoconf libtool pkg-config git curl ca-certificates xz-utils python3 \
    libzmq3-dev libcurl4-openssl-dev libboost-dev libfaad-dev libopus-dev >/dev/null
# what the programs need to run
apt-get install -y -qq libzmq5 libfaad2 tzdata >/dev/null
apt-get install -y -qq libopus0 >/dev/null 2>&1 || true
apt-get install -y -qq libcurl4t64 >/dev/null 2>&1 || apt-get install -y -qq libcurl4 >/dev/null 2>&1 || warn "libcurl4 could not be installed"
if [ -n "$DABMOD" ]; then
    apt-get install -y -qq libfftw3-dev libsoapysdr-dev soapysdr-tools >/dev/null || die "the libraries of ODR-DabMod could not be installed"
fi
if [ -n "$CHROMIUM" ]; then
    apt-get install -y -qq chromium-headless-shell >/dev/null 2>&1 || apt-get install -y -qq chromium >/dev/null 2>&1 || warn "Chromium could not be installed"
fi

mkdir -p "$BUILD"
# Rust 1.85 or later
export CARGO_HOME="$BUILD/cargo" RUSTUP_HOME="$BUILD/rustup"
export PATH="$CARGO_HOME/bin:$PATH"
rust_ok() { have cargo && rustc --version 2>/dev/null | awk '{split($2,v,"."); exit !(v[1]>1 || (v[1]==1 && v[2]>=85))}'; }
if ! rust_ok; then
    step "Rust"
    curl -fsSL https://sh.rustup.rs | sh -s -- -y -q --profile minimal --default-toolchain stable --no-modify-path >/dev/null
    rust_ok || die "Rust could not be installed"
fi
# Node.js 20 or later, for the web UI
node_ok() { have node && node -v | awk -F'[v.]' '{exit !($2>=20)}'; }
if ! node_ok; then
    step "Node.js"
    case "$(uname -m)" in
        x86_64) NARCH=x64 ;;
        aarch64|arm64) NARCH=arm64 ;;
        *) die "no Node.js for $(uname -m) here" ;;
    esac
    curl -fsSL "https://nodejs.org/dist/v$NODE_VERSION/node-v$NODE_VERSION-linux-$NARCH.tar.xz" | tar -xJ -C "$BUILD"
    export PATH="$BUILD/node-v$NODE_VERSION-linux-$NARCH/bin:$PATH"
    node_ok || die "Node.js could not be installed"
fi

# ---------------------------------------------------------------- source

if [ -z "$SRC" ]; then
    here=$(cd "$(dirname "$0")" 2>/dev/null && pwd || true)
    if [ -n "$here" ] && [ -f "$here/Cargo.toml" ] && [ -d "$here/odr-dabmux" ]; then
        SRC=$here
    fi
fi
if [ -z "$SRC" ]; then
    step "Source: $REPO ($BRANCH)"
    SRC="$BUILD/src"
    if [ -d "$SRC/.git" ]; then
        git -C "$SRC" fetch -q --depth 1 origin "$BRANCH"
        git -C "$SRC" checkout -q -B "$BRANCH" FETCH_HEAD
    else
        rm -rf "$SRC"
        git clone -q --depth 1 --branch "$BRANCH" "$REPO" "$SRC"
    fi
else
    step "Source: $SRC"
fi
[ -f "$SRC/Cargo.toml" ] && [ -d "$SRC/odr-dabmux" ] || die "$SRC is no DABforge checkout"
JOBS=$(nproc 2>/dev/null || echo 2)

# ---------------------------------------------------------------- build

step "ODR-DabMux (modified: reconfiguration without a restart)"
( cd "$SRC/odr-dabmux" && ./bootstrap.sh >/dev/null 2>&1 && ./configure -q --disable-output-raw >/dev/null && make -s -j"$JOBS" >/dev/null && strip odr-dabmux ) \
    || die "ODR-DabMux did not build (see above; run make in $SRC/odr-dabmux to see why)"

if [ -n "$DABMOD" ]; then
    step "ODR-DabMod (modified: follows a reconfiguration of the mux)"
    ( cd "$SRC/odr-dabmod" && ./bootstrap.sh >/dev/null 2>&1 && ./configure -q --disable-native --disable-output-uhd >/dev/null && make -s -j"$JOBS" >/dev/null && strip odr-dabmod ) \
        || die "ODR-DabMod did not build"
    install -m 0755 "$SRC/odr-dabmod/odr-dabmod" /usr/local/bin/odr-dabmod
    say "$(/usr/local/bin/odr-dabmod --version 2>&1 | head -1)"
fi

step "Web UI"
( cd "$SRC/web" && npm ci --no-audit --no-fund --silent && npm run -s build >/dev/null ) || die "the web UI did not build"

step "DABforge (this takes a while the first time)"
( cd "$SRC" && cargo build -q --release -p dabforge ) || die "DABforge did not build"

# ---------------------------------------------------------------- install

step "Installing into $DIR"
id -u $SVC >/dev/null 2>&1 || useradd --system --home-dir "$DATA" --shell /usr/sbin/nologin $SVC
mkdir -p "$DIR" "$DATA"
systemctl stop dabforge >/dev/null 2>&1 || true
install -m 0755 "$SRC/target/release/dabforge" "$DIR/dabforge.new" && mv -f "$DIR/dabforge.new" "$DIR/dabforge"
install -m 0755 "$SRC/odr-dabmux/odr-dabmux" "$DIR/odr-dabmux.new" && mv -f "$DIR/odr-dabmux.new" "$DIR/odr-dabmux"
# the update button of the web UI would put a release of another repository in its place
# and the Version page of the web UI looks at the commits of that branch since this one
if [ "$SRC" = "$BUILD/src" ]; then
    FROM_REPO=$REPO; FROM_BRANCH=$BRANCH
else
    FROM_REPO=$(git -c safe.directory="*" -C "$SRC" remote get-url origin 2>/dev/null || echo "$REPO")
    FROM_BRANCH=$(git -c safe.directory="*" -C "$SRC" rev-parse --abbrev-ref HEAD 2>/dev/null || echo "$BRANCH")
fi
printf 'repo=%s\nbranch=%s\ncommit=%s\nbuilt=%s\n' "$FROM_REPO" "$FROM_BRANCH" "$(git -c safe.directory="*" -C "$SRC" rev-parse HEAD 2>/dev/null)" "$(date -u +%F)" > "$DIR/BUILT-FROM-SOURCE"
chown -R $SVC:$SVC "$DATA"
NEW=$("$DIR/dabforge" --version 2>/dev/null || echo DABforge)
say "$NEW, $("$DIR/odr-dabmux" --version 2>/dev/null | head -1 || echo 'ODR-DabMux')"

as_svc() { runuser -u $SVC -- "$@"; }
FIRST=
if [ ! -e "$DATA/dabforge.toml" ]; then
    FIRST=$(as_svc "$DIR/dabforge" init "$DATA/dabforge.toml" --listen "0.0.0.0:$PORT" 2>&1) || die "the first config could not be written: $FIRST"
    if [ -n "$MUXCONF" ]; then
        step "Taking in the old setup"
        for f in "$MUXCONF" ${COMPOSE:+"$COMPOSE"} ${SIXML:+"$SIXML"}; do
            [ -r "$f" ] || die "cannot read $f"
            cp "$f" "$DATA/import-$(basename "$f")"
        done
        chown $SVC:$SVC "$DATA"/import-*
        set -- import --mux-conf "$DATA/import-$(basename "$MUXCONF")" --mux-id "$MUXID" --into "$DATA/dabforge.toml" -o "$DATA/dabforge.toml"
        [ -z "$COMPOSE" ] || set -- "$@" --compose "$DATA/import-$(basename "$COMPOSE")"
        [ -z "$SIXML" ] || set -- "$@" --si-xml "$DATA/import-$(basename "$SIXML")"
        # the notes say what was not taken: look the stations over in the web UI
        as_svc "$DIR/dabforge" "$@" || warn "the import found problems (above): fix them in the web UI"
    fi
    chmod 0640 "$DATA/dabforge.toml"
elif [ -n "$MUXCONF" ]; then
    warn "a config is there already: take in the old setup in the web UI (Settings, Import) instead"
fi

cat > /etc/systemd/system/dabforge.service <<EOF
# DABforge built from source (install-source.sh): run that again to update.
[Unit]
Description=DABforge, DAB+ multiplexer
After=network-online.target time-sync.target
Wants=network-online.target time-sync.target

[Service]
User=$SVC
Group=$SVC
WorkingDirectory=$DATA
ExecStart=$DIR/dabforge run $DATA/dabforge.toml
Restart=always
RestartSec=2
AmbientCapabilities=CAP_NET_BIND_SERVICE
NoNewPrivileges=true
ProtectSystem=full
ProtectHome=true
PrivateTmp=true
LimitNOFILE=65536

[Install]
WantedBy=multi-user.target
EOF
systemctl daemon-reload
systemctl enable dabforge >/dev/null 2>&1
systemctl restart dabforge
sleep 2
systemctl is-active --quiet dabforge || die "the service did not start: journalctl -u dabforge -n 50"

ADDR=$(hostname -I 2>/dev/null | cut -d' ' -f1)
[ -n "$ADDR" ] || ADDR=localhost
step "$NEW is running"
say "Web UI:   http://$ADDR:$PORT/"
if [ -n "$FIRST" ]; then
    say ""
    printf '%s\n' "$FIRST" | sed -n '2,$p'
fi
say ""
say "Config:   $DATA/dabforge.toml (the web UI edits it)"
say "Import:   Settings, Import in the web UI: an ODR-DabMux mux.conf (and compose file or Supervisor .conf), an SI.xml"
say "Log:      journalctl -u dabforge -f"
say "Update:   run this script again"
[ -z "$DABMOD" ] || say "Modulator: /usr/local/bin/odr-dabmod (point it at an ETI or EDI output of a mux)"
say "Clock:    a single-frequency network needs the clock in time: sh install.sh --clock sets up chrony"
