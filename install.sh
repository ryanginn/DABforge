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
#   ... | sudo sh -s -- --clock       only keep the system clock in time (a host that runs the
#                                     Docker image): chrony, and containers start once it is in time
#   ... | sudo sh -s -- --check-clock only check the system clock: offset, sources, steps
#
# What it does: checks the system (64-bit Linux with systemd, a C library new enough),
# downloads the release (the signature of its manifest and the checksum of the program
# checked), puts the program in /opt/dabforge for the system user "dabforge", writes a
# first config with an administrator's password into /var/lib/dabforge and starts a
# systemd service. The program says in its web UI when a newer version is out; it
# installs one when you ask for it there (a restart interrupts the muxes for a few
# seconds), or run this script again.
#
# The clock: a mux writes the time of every frame from the system clock (taken when it starts,
# then counted on frame by frame), and the transmitters of a single-frequency network send each
# frame at that time by their own GPS. The script keeps the clock with chrony alone (other time
# services off), several sources, a step only in the first updates after chrony starts (at boot)
# and only slewing after that, and starts DABforge once the clock is in time. NTP sources: the
# distribution's pool, or yours in DABFORGE_NTP ("server a.example iburst; pool b.example iburst"
# or just "a.example b.example").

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
        --clock) ACTION=clock ;;
        --check-clock) ACTION=check-clock ;;
        -h | --help) sed -n '2,31p' "$0" 2>/dev/null || true; exit 0 ;;
        *) die "unknown option $1" ;;
    esac
    shift
done
UNIT=$WHAT

# ---------------------------------------------------------------- the system

[ "$(uname -s)" = Linux ] || die "DABforge runs on Linux (this is $(uname -s)). Elsewhere: the Docker image."
[ "$(id -u)" = 0 ] || [ "$ACTION" = check-clock ] || die "run it as root: ... | sudo sh   (or su -c 'sh install.sh')"

# ---------------------------------------------------------------- the system clock

# A container: its clock is the host's (setting it needs CAP_SYS_TIME, which containers do not
# have, and would move the host's clock anyway).
in_container() {
    if have systemd-detect-virt && systemd-detect-virt --container --quiet 2>/dev/null; then return 0; fi
    [ -f /.dockerenv ] || [ -f /run/.containerenv ] || grep -qa 'container=' /proc/1/environ 2>/dev/null
}

# This process may set the clock (CAP_SYS_TIME, bit 25 of the effective capabilities).
can_set_time() {
    caps=$(sed -n 's/^CapEff:[[:space:]]*//p' /proc/self/status 2>/dev/null)
    [ -n "$caps" ] && [ $(((0x$caps >> 25) & 1)) = 1 ]
}

# The time services there may be: one runs (chrony), the others are off.
TIME_UNITS="chrony chronyd systemd-timesyncd ntp ntpd ntpsec openntpd"

chrony_unit() {
    if systemctl cat chrony.service >/dev/null 2>&1; then echo chrony; else echo chronyd; fi
}

# Writes <file> with what comes on stdin, only when that differs from what is there: true when it
# wrote.
put_file() {
    new=$(cat)
    if [ -f "$1" ] && [ "$(cat "$1")" = "$new" ]; then return 1; fi
    mkdir -p "$(dirname "$1")"
    printf '%s\n' "$new" > "$1.new" && mv -f "$1.new" "$1"
}

# The sources asked for in DABFORGE_NTP, as chrony lines: "server a iburst; pool b iburst" as it
# is, bare names as "server <name> iburst".
ntp_lines() {
    printf '%s\n' "$DABFORGE_NTP" | tr ';' '\n' | while read -r a b; do
        [ -n "$a" ] || continue
        case "$a" in
            server | pool | peer) printf '%s %s\n' "$a" "$b" ;;
            *) for x in $a $b; do printf 'server %s iburst\n' "$x"; done ;;
        esac
    done
}

clock_setup() {
    step "The system clock"
    if in_container || ! can_set_time; then
        say "This is a container: its clock is the host's. Keep the host in time (this script with --clock there)."
        return 0
    fi
    if ! have chronyd; then
        if have apt-get; then
            apt-get update -qq >/dev/null 2>&1 || true
            apt-get install -y -qq chrony >/dev/null 2>&1 || warn "chrony could not be installed"
        elif have dnf; then
            dnf install -y -q chrony >/dev/null 2>&1 || warn "chrony could not be installed"
        elif have zypper; then
            zypper -q -n install chrony >/dev/null 2>&1 || warn "chrony could not be installed"
        fi
    fi
    if ! have chronyd || ! have chronyc; then
        warn "no chrony here: keep the clock in time yourself (one NTP service, after boot slewing only)"
        return 0
    fi
    # one time service: two that both set the clock pull against each other
    for u in $TIME_UNITS; do
        case "$u" in chrony | chronyd) continue ;; esac
        if systemctl is-active --quiet "$u" 2>/dev/null || systemctl is-enabled --quiet "$u" 2>/dev/null; then
            systemctl disable --now "$u" >/dev/null 2>&1 && say "$u: off (chrony keeps the time now)"
        fi
    done
    conf=
    for c in /etc/chrony/chrony.conf /etc/chrony.conf; do
        if [ -f "$c" ]; then
            conf=$c
            break
        fi
    done
    if [ -z "$conf" ]; then
        warn "no chrony.conf found: chrony left as it is"
        return 0
    fi
    settings='# DABforge (install.sh). A mux writes the time of every frame from this clock: a step
# only in the first three updates after chronyd starts (at boot), after that only slewing.
makestep 1.0 3
# the clock of the board follows, so that a reboot starts close to the time
rtcsync'
    if [ -n "${DABFORGE_NTP:-}" ]; then
        sources=$(ntp_lines)
    elif grep -qE '^[[:space:]]*(pool|server)[[:space:]]' "$conf"; then
        sources=
    else
        sources='pool pool.ntp.org iburst maxsources 4'
    fi
    changed=0
    confdir=$(sed -n 's/^[[:space:]]*confdir[[:space:]][[:space:]]*\([^[:space:]]*\).*/\1/p' "$conf" | head -n 1)
    srcdir=$(sed -n 's/^[[:space:]]*sourcedir[[:space:]][[:space:]]*\(\/etc\/[^[:space:]]*\).*/\1/p' "$conf" | head -n 1)
    if [ -n "$confdir" ]; then
        if [ -n "$sources" ] && [ -z "$srcdir" ]; then
            printf '%s\n%s\n' "$settings" "$sources" | put_file "$confdir/dabforge.conf" && changed=1
        else
            printf '%s\n' "$settings" | put_file "$confdir/dabforge.conf" && changed=1
        fi
        if [ -n "$srcdir" ]; then
            if [ -n "$sources" ]; then
                printf '%s\n' "$sources" | put_file "$srcdir/dabforge.sources" && changed=1
            elif [ -f "$srcdir/dabforge.sources" ]; then
                rm -f "$srcdir/dabforge.sources" && changed=1
            fi
        fi
    else
        # no confdir: a block of its own at the end of chrony.conf, replaced when run again
        rest=$(sed '/^# >>> dabforge$/,/^# <<< dabforge$/d' "$conf")
        printf '%s\n# >>> dabforge\n%s\n%s\n# <<< dabforge\n' "$rest" "$settings" "$sources" | put_file "$conf" && changed=1
    fi
    unit=$(chrony_unit)
    systemctl enable "$unit" >/dev/null 2>&1 || true
    if ! systemctl is-active --quiet "$unit"; then
        systemctl start "$unit" && say "chrony started"
    elif [ "$changed" = 1 ]; then
        # not restarted: a restart would allow a step again (more than a second off) while a mux
        # may be running. The sources are read anew without one; the rest applies at the next start.
        chronyc reload sources >/dev/null 2>&1 || true
        say "chrony: settings written; sources read anew, the rest applies when chronyd starts next (at boot)"
    fi
    # what starts the mux waits until the clock is within 10 ms (two minutes at most, then it
    # starts anyway: a mux that does not start is worse than one a little off)
    chronyc_path=$(command -v chronyc)
    put_file /etc/systemd/system/dabforge-clock-wait.service <<EOF || true
# DABforge (install.sh): time-sync.target is reached once the system clock is in time
[Unit]
Description=Wait until the system clock is in time (DABforge)
After=$unit.service
Wants=$unit.service
Before=time-sync.target
Wants=time-sync.target

[Service]
Type=oneshot
ExecStart=$chronyc_path -n waitsync 120 0.01 0 1
RemainAfterExit=yes
TimeoutStartSec=150

[Install]
WantedBy=multi-user.target
EOF
    # Docker runs the image: its containers start once the clock is in time too
    if [ "$ACTION" = clock ] && systemctl cat docker.service >/dev/null 2>&1; then
        put_file /etc/systemd/system/docker.service.d/10-dabforge-clock.conf <<EOF && say "Docker starts its containers once the clock is in time (at boot)"
# DABforge (install.sh --clock): a mux in a container starts with the clock in time
[Unit]
After=time-sync.target
Wants=time-sync.target
EOF
    fi
    systemctl daemon-reload
    systemctl enable dabforge-clock-wait.service >/dev/null 2>&1 || true
}

# The verdict on `chronyc -n tracking` (stdin), with the number of sources in use ($1): the leap
# status normal, the offset and its RMS under 10 ms. Prints what it sees; false when not right.
clock_verdict() {
    # numbers with a decimal point whatever the locale (else 0.0031 is read as 0)
    LC_ALL=C awk -v used="${1:-0}" '
        /^Reference ID/ { ref = $0; sub(/^Reference ID *: */, "", ref) }
        /^Leap status/ { leap = $0; sub(/^Leap status *: */, "", leap) }
        /^System time/ { off = $4 + 0; dir = $6 }
        /^RMS offset/ { rms = $4 + 0 }
        END {
            bad = 0
            printf "sources:       %d in use, reference %s\n", used, ref
            if (used < 1) { print "FAIL  no source is in use"; bad = 1 }
            if (leap != "Normal") { printf "FAIL  leap status: %s (not synchronised)\n", leap; bad = 1 }
            else print "synchronised:  yes"
            printf "offset:        %.3f ms %s of NTP time, RMS %.3f ms\n", off * 1000, dir, rms * 1000
            if (off >= 0.010 || rms >= 0.010) { print "FAIL  the offset or its RMS is 10 ms or more"; bad = 1 }
            exit bad
        }'
}

# Steps of the clock in `journalctl -o short-monotonic` lines of chronyd (stdin) later than two
# minutes after it started ($1, microseconds since boot): the steps it may make while it starts
# are the only ones there should be.
late_steps() {
    grep 'stepped by' | LC_ALL=C awk -v s="${1:-0}" '{ t = $0; sub(/^\[ */, "", t); sub(/\].*/, "", t); if (t * 1000000 > s + 120000000) n++ } END { print n + 0 }'
}

# Whether the clock is kept as a mux needs it: one time service (chrony), synchronised, the offset
# and its RMS under 10 ms, no step since the first two minutes after chronyd started. Prints what
# it sees; false when something is not right.
# The time services that run, each once: chronyd is another name of chrony.service on Debian.
time_services() {
    seen=
    for u in $TIME_UNITS; do
        systemctl is-active --quiet "$u" 2>/dev/null || continue
        id=$(systemctl show -p Id --value "$u" 2>/dev/null)
        id=${id%.service}
        case " $seen " in *" ${id:-$u} "*) ;; *) seen="$seen ${id:-$u}" ;; esac
    done
    printf '%s' "$seen"
}

clock_check() {
    step "Checking the system clock"
    if in_container; then
        say "This is a container: its clock is the host's. Check it there: install.sh --check-clock"
        return 0
    fi
    bad=0
    running=$(time_services)
    case "$running" in
        " chrony" | " chronyd") say "time service:  chrony" ;;
        "") say "FAIL  no time service runs"; bad=1 ;;
        *) say "FAIL  time services:$running (one only: chrony)"; bad=1 ;;
    esac
    if ! have chronyc; then
        say "FAIL  no chrony (install.sh --clock)"
        return 1
    fi
    tracking=$(chronyc -n tracking 2>/dev/null) || { say "FAIL  chronyd does not answer"; return 1; }
    printf '%s\n' "$tracking" | clock_verdict "$(chronyc -n sources 2>/dev/null | grep -c '^\^[*+]')" || bad=1
    unit=$(chrony_unit)
    start_us=$(systemctl show -p ActiveEnterTimestampMonotonic --value "$unit" 2>/dev/null)
    steps=$(journalctl -u "$unit" -b -o short-monotonic --no-pager 2>/dev/null | late_steps "$start_us")
    if [ "$steps" = 0 ]; then
        say "steps:         none since chronyd started"
    else
        say "FAIL  steps:   $steps since chronyd started (journalctl -u $unit | grep stepped)"
        bad=1
    fi
    if [ "$bad" = 0 ]; then say "PASS: the clock is kept as a mux needs it"; else say "The clock is not kept as a mux needs it: see above."; fi
    [ "$bad" = 0 ]
}

case "$ACTION" in
    clock)
        if ! in_container && ! { have systemctl && [ -d /run/systemd/system ]; }; then
            die "no systemd here: keep the clock in time with the tools of this system"
        fi
        clock_setup
        clock_check || true
        exit 0
        ;;
    check-clock)
        if clock_check; then exit 0; else exit 1; fi
        ;;
esac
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
    clock_setup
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
# the muxes take the time of their frames from the system clock when they start
After=network-online.target time-sync.target
Wants=network-online.target time-sync.target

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
    say "Clock:    sh install.sh --check-clock (offset under 10 ms, no steps)"
    if ! command -v chromium-headless-shell >/dev/null 2>&1 && ! command -v chromium >/dev/null 2>&1; then
        say "Looks:    slide looks made of a web page ($DATA/looks) need Chromium: apt install chromium-headless-shell"
    fi
else
    say "Status:   http://$ADDR:9101/"
    say "Settings: /etc/dabforge-bridge.env, then systemctl restart dabforge-bridge"
    say "Log:      journalctl -u dabforge-bridge -f"
fi
