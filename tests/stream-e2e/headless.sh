#!/bin/bash
# Runs "$@" inside a private D-Bus session with its own headless mutter (virtual 1920x1080 monitor, Xwayland).
# Nothing appears on the real desktop and the real GNOME session is not touched (own D-Bus, own compositor).
# Exports WAYLAND_DISPLAY, DISPLAY and XAUTHORITY of that mutter to the command.
exec dbus-run-session -- bash -c '
  WL=fream-e2e-$$
  rm -f "$XDG_RUNTIME_DIR/$WL" "$XDG_RUNTIME_DIR/$WL.lock"
  before=$(ls /tmp/.X11-unix 2>/dev/null)
  mutter --headless --wayland-display=$WL --virtual-monitor 1920x1080 >/dev/null 2>&1 &
  MP=$!
  for i in $(seq 100); do [ -S "$XDG_RUNTIME_DIR/$WL" ] && break; sleep 0.1; done
  sleep 1
  after=$(ls /tmp/.X11-unix 2>/dev/null)
  XS=$(comm -13 <(echo "$before" | sort) <(echo "$after" | sort) | head -1)
  export WAYLAND_DISPLAY=$WL DISPLAY=":${XS#X}" GDK_BACKEND=wayland
  export XAUTHORITY=$(ls -t "$XDG_RUNTIME_DIR"/.mutter-Xwaylandauth.* 2>/dev/null | head -1)
  "$@"
  rc=$?
  kill $MP 2>/dev/null; wait $MP 2>/dev/null
  exit $rc
' bash "$@"
