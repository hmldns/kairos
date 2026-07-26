#!/usr/bin/env bash
# Hand keyboard focus straight back when a touch on kairos takes it.
#
# There is no window rule for this, and it is not for want of looking. `no_focus`
# does stop the theft, but it takes pointer input with it: Hyprland resolves
# "which window is under this point" through vectorToWindowUnified for *both*
# focus and pointer input, and that lookup skips windows carrying the rule. The
# dial goes dead under the finger. Measured on 0.54.3 — try it yourself with
#
#   hyprctl keyword windowrule 'no_focus on, match:class ^kairos$'
#   hyprctl reload      # undoes it
#
# So the only way to keep the dial live *and* keep your keyboard where it was is
# to let focus move and then put it back. That is what this does.
#
# Enable it by sourcing one line from kairos.conf; it is off by default because
# it is a running process rather than a declaration, and because it costs a
# frame of focus: kairos binds space and escape, so a keystroke that lands
# inside the bounce could pause or reset the timer. The window is a couple of
# milliseconds.
#
# Needs socat, which Omarchy already installs.
set -euo pipefail

sig=${HYPRLAND_INSTANCE_SIGNATURE:-}
sock="${XDG_RUNTIME_DIR:-/run/user/$UID}/hypr/${sig}/.socket2.sock"

if [ -z "$sig" ] || [ ! -S "$sock" ]; then
    echo "kairos-focus-bouncer: no Hyprland event socket at $sock" >&2
    exit 1
fi

# socket2 emits one event per line: `activewindow>><class>,<title>`. React only
# to kairos *gaining* focus, and bounce back to whatever held it before.
#
# The debounce is not politeness, it is a guard. `focuscurrentorlast` swaps with
# the previous window — and if kairos is the *only* thing there is to focus, the
# previous window is kairos, so the dispatch re-announces it and the bounce
# feeds itself. Ignoring anything that follows our own dispatch too closely
# turns that spin into a single wasted call.
last=0
socat -U - "UNIX-CONNECT:$sock" | while IFS= read -r line; do
    case "$line" in
    activewindow'>>'kairos,*)
        now=${EPOCHREALTIME/./}
        if [ $(((now - last) / 1000)) -lt 400 ]; then
            continue
        fi
        last=$now
        hyprctl dispatch focuscurrentorlast >/dev/null
        ;;
    esac
done
