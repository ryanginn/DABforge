#!/bin/sh
# shellcheck disable=SC1090,SC2016,SC2034,SC2329  # checks run by eval, stand-ins called by the functions under test
# Tests of the clock part of install.sh, without touching a clock: its functions are taken out of
# the script and run with systemctl and the container checks stood in for. Run it in a throwaway
# Debian container (it installs chrony there and writes /etc):
#   docker run --rm -v "$PWD":/src:ro debian:trixie-slim sh /src/tools/test-install-clock.sh
set -eu

SRC=${SRC:-/src/install.sh}
fails=0
ok() { printf 'ok    %s\n' "$1"; }
no() { printf 'FAIL  %s\n' "$1"; fails=$((fails + 1)); }
check() { if eval "$2"; then ok "$1"; else no "$1"; fi; }

apt-get update -qq >/dev/null 2>&1 && apt-get install -y -qq chrony >/dev/null 2>&1 || true

# the functions of the clock part, and the helpers they use
FN=$(mktemp)
sed -n '/^say()/,/^as_svc()/p' "$SRC" > "$FN"
sed -n '/^# ---------------------------------------------------------------- the system clock$/,/^case "\$ACTION" in$/p' "$SRC" | sed '$d' >> "$FN"
. "$FN"

# stand-ins: a host (not a container) that may set its clock; systemctl only noted
in_container() { return 1; }
can_set_time() { return 0; }
LOG=$(mktemp)
systemctl() {
    echo "systemctl $*" >> "$LOG"
    case "$*" in
        "cat chrony.service" | "is-active --quiet chrony" | daemon-reload | "enable "*) return 0 ;;
        *"systemd-timesyncd"*) return 0 ;;
        *) return 1 ;;
    esac
}
chronyc() { echo "chronyc $*" >> "$LOG"; return 0; }
ACTION=clock

# --- the verdict on chronyc tracking
good='Reference ID    : C0A80001 (192.168.0.1)
Stratum         : 3
System time     : 0.000312040 seconds slow of NTP time
Last offset     : -0.000021000 seconds
RMS offset      : 0.000456000 seconds
Leap status     : Normal'
check "a clock 0.3 ms off passes" 'printf "%s\n" "$good" | clock_verdict 3 >/dev/null'
check "15 ms off fails" '! printf "%s\n" "$good" | sed "s/0.000312040/0.015000000/" | clock_verdict 3 >/dev/null'
check "an RMS of 12 ms fails" '! printf "%s\n" "$good" | sed "s/0.000456000/0.012000000/" | clock_verdict 3 >/dev/null'
check "not synchronised fails" '! printf "%s\n" "$good" | sed "s/Normal/Not synchronised/" | clock_verdict 3 >/dev/null'
check "no source in use fails" '! printf "%s\n" "$good" | clock_verdict 0 >/dev/null'

# --- steps: only those while chronyd starts are allowed (it started 2 s after boot here)
journal='[    4.100000] host chronyd[300]: System clock wrong by 3.2 seconds
[    4.200000] host chronyd[300]: System clock was stepped by 3.200000 seconds
[  900.000000] host chronyd[300]: System clock was stepped by -0.700000 seconds'
check "a step while chronyd starts does not count, a later one does" '[ "$(printf "%s\n" "$journal" | late_steps 2000000)" = 1 ]'
check "no steps: none" '[ "$(printf "%s\n" "[ 4.0] x" | late_steps 2000000)" = 0 ]'

# --- the time services that run: another name of the same unit counts once
systemctl() {
    case "$*" in
        "is-active --quiet chrony" | "is-active --quiet chronyd") return 0 ;;
        "show -p Id --value chrony" | "show -p Id --value chronyd") echo chrony.service ;;
        *) return 1 ;;
    esac
}
check "chrony and its other name chronyd: one service" '[ "$(time_services)" = " chrony" ]'
systemctl() {
    case "$*" in
        "is-active --quiet chrony" | "is-active --quiet systemd-timesyncd") return 0 ;;
        "show -p Id --value chrony") echo chrony.service ;;
        "show -p Id --value systemd-timesyncd") echo systemd-timesyncd.service ;;
        *) return 1 ;;
    esac
}
check "chrony beside timesyncd: two" '[ "$(time_services)" = " chrony systemd-timesyncd" ]'
systemctl() {
    echo "systemctl $*" >> "$LOG"
    case "$*" in
        "cat chrony.service" | "is-active --quiet chrony" | daemon-reload | "enable "*) return 0 ;;
        *"systemd-timesyncd"*) return 0 ;;
        *) return 1 ;;
    esac
}

# --- sources from DABFORGE_NTP
DABFORGE_NTP="a.example b.example"
check "bare names become servers" '[ "$(ntp_lines)" = "$(printf "server a.example iburst\nserver b.example iburst")" ]'
DABFORGE_NTP="pool p.example iburst; server s.example iburst"
check "chrony lines stay as they are" '[ "$(ntp_lines)" = "$(printf "pool p.example iburst\nserver s.example iburst")" ]'
unset DABFORGE_NTP

# --- writing only what changes
f=$(mktemp)
check "a file is written" 'echo one | put_file "$f"'
check "the same again is not" '! echo one | put_file "$f"'

# --- Debian's chrony: confdir and sourcedir
if [ -f /etc/chrony/chrony.conf ]; then
    clock_setup >/dev/null
    check "settings in conf.d" 'grep -qx "makestep 1.0 3" /etc/chrony/conf.d/dabforge.conf && grep -qx rtcsync /etc/chrony/conf.d/dabforge.conf'
    check "the distribution's pool stays, no sources of our own" '[ ! -e /etc/chrony/sources.d/dabforge.sources ]'
    check "timesyncd is switched off" 'grep -q "disable --now systemd-timesyncd" "$LOG"'
    check "the waiting unit is there and wanted by time-sync.target" 'grep -q "^Before=time-sync.target" /etc/systemd/system/dabforge-clock-wait.service && grep -q "waitsync 120 0.01" /etc/systemd/system/dabforge-clock-wait.service'
    check "chronyd is not restarted (a step could come with it)" '! grep -q "restart chrony" "$LOG"'
    before=$(cat /etc/chrony/conf.d/dabforge.conf /etc/systemd/system/dabforge-clock-wait.service | md5sum)
    clock_setup > "$LOG.out"
    check "run again: the same files" '[ "$(cat /etc/chrony/conf.d/dabforge.conf /etc/systemd/system/dabforge-clock-wait.service | md5sum)" = "$before" ]'
    check "run again: nothing to read anew" '! grep -q "sources read anew" "$LOG.out"'
    DABFORGE_NTP="ntp1.example ntp2.example" clock_setup >/dev/null
    check "own sources go to sources.d" 'grep -qx "server ntp1.example iburst" /etc/chrony/sources.d/dabforge.sources'
    clock_setup >/dev/null
    check "without them again: the file of own sources goes" '[ ! -e /etc/chrony/sources.d/dabforge.sources ]'

    # --- a host that runs the Docker image: its containers wait for the clock
    systemctl() {
        echo "systemctl $*" >> "$LOG"
        case "$*" in
            "cat chrony.service" | "is-active --quiet chrony" | "cat docker.service" | daemon-reload | "enable "*) return 0 ;;
            *) return 1 ;;
        esac
    }
    clock_setup >/dev/null
    check "Docker starts after time-sync.target" 'grep -qx "After=time-sync.target" /etc/systemd/system/docker.service.d/10-dabforge-clock.conf'

    # --- a chrony.conf without confdir (as on other distributions), and without sources
    mv /etc/chrony/chrony.conf /etc/chrony/chrony.conf.debian
    printf 'driftfile /var/lib/chrony/drift\n' > /etc/chrony.conf
    clock_setup >/dev/null
    check "a block of its own at the end" '[ "$(grep -c "^# >>> dabforge" /etc/chrony.conf)" = 1 ] && grep -qx "makestep 1.0 3" /etc/chrony.conf'
    check "no source anywhere: the public pool" 'grep -qx "pool pool.ntp.org iburst maxsources 4" /etc/chrony.conf'
    clock_setup >/dev/null
    check "run again: still one block" '[ "$(grep -c "^# >>> dabforge" /etc/chrony.conf)" = 1 ] && [ "$(grep -c "^makestep" /etc/chrony.conf)" = 1 ]'
    check "what was there stays" 'grep -qx "driftfile /var/lib/chrony/drift" /etc/chrony.conf'
else
    no "chrony could not be installed for the test"
fi

# --- in a container: nothing set, a word about the host
in_container() { return 0; }
check "a container: only a word" 'clock_setup | grep -q "the host"'

echo
if [ "$fails" = 0 ]; then echo "all passed"; else echo "$fails failed"; fi
[ "$fails" = 0 ]
